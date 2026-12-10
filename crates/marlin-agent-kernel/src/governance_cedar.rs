// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Zero-dependency Cedar policy compiler & authoritative fail-closed evaluator for
//! policies dynamically synthesized by Gerbil Scheme (`scheme/policy/governance.ss`).
//!
//! Enforces true Cedar authorization semantics:
//! - Structured parsing of `permit` / `forbid` scopes (`principal`, `action`, `resource`)
//!   with `==`, `in`, set membership `in [...]`, and `when { ... }` / `unless { ... }`
//!   condition blocks supporting `==`, `!=`, bare boolean `context.<k>`, and `!context.<k>`.
//! - Fail-closed rejection on malformed policy syntax or missing context keys in conditions.
//! - Deterministic Cedar precedence: **any matching `forbid` overrides every `permit`**;
//!   otherwise a matching `permit` yields `Allow`, and no match yields `ImplicitDeny`.

use std::collections::BTreeMap;

use crate::governance_admission::{
    CedarPolicyId, GovernanceAdmissionError, GovernedSubjectName, SynthesizedCedarPolicy,
};

/// Effect polarity of a compiled Cedar policy statement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CedarEffect {
    Permit,
    Forbid,
}

/// Validated Cedar entity namespace/type name (e.g. `Marlin::Actor`, `Marlin::Role`).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CedarEntityType(String);

impl CedarEntityType {
    /// Creates a new Cedar entity type label.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Returns the raw Cedar entity type string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for CedarEntityType {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for CedarEntityType {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// Typed Cedar entity reference pairing an entity type with its unique identifier.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CedarEntityRef {
    pub entity_type: CedarEntityType,
    pub entity_id: String,
}

impl CedarEntityRef {
    pub fn new(entity_type: impl Into<CedarEntityType>, entity_id: impl Into<String>) -> Self {
        Self {
            entity_type: entity_type.into(),
            entity_id: entity_id.into(),
        }
    }

    pub fn actor(id: impl Into<String>) -> Self {
        Self::new("Marlin::Actor", id)
    }

    pub fn role(id: impl Into<String>) -> Self {
        Self::new("Marlin::Role", id)
    }

    pub fn action(id: impl Into<String>) -> Self {
        Self::new("Marlin::Action", id)
    }

    pub fn resource(id: impl Into<String>) -> Self {
        Self::new("Marlin::Resource", id)
    }

    pub fn scope(id: impl Into<String>) -> Self {
        Self::new("Marlin::Scope", id)
    }
}

/// Scope predicate matching a Cedar principal, action, or resource clause.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CedarScopeMatcher {
    Any,
    Eq(CedarEntityRef),
    In(CedarEntityRef),
    InSet(Vec<CedarEntityRef>),
}

impl CedarScopeMatcher {
    fn matches(&self, target: &CedarEntityRef, groups: &[CedarEntityRef]) -> bool {
        match self {
            Self::Any => true,
            Self::Eq(expected) => target == expected,
            Self::In(group) => target == group || groups.iter().any(|g| g == group),
            Self::InSet(set) => set
                .iter()
                .any(|item| target == item || groups.iter().any(|g| g == item)),
        }
    }
}

/// Typed scalar value bound in a Cedar evaluation `context` map.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CedarContextValue {
    Bool(bool),
    Str(String),
}

/// Comparison operator inside a Cedar `when` or `unless` condition clause.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CedarConditionOp {
    Eq,
    NotEq,
}

/// Single `context.<key> <op> <expected>` predicate within a Cedar condition block.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CedarWhenCondition {
    pub key: String,
    pub op: CedarConditionOp,
    pub expected: CedarContextValue,
}

impl CedarWhenCondition {
    /// Evaluates one condition predicate against `context`.
    /// Missing context keys return `None` so both `when` and `unless` fail closed.
    fn eval(&self, context: &BTreeMap<String, CedarContextValue>) -> Option<bool> {
        let actual = context.get(&self.key)?;
        Some(match self.op {
            CedarConditionOp::Eq => actual == &self.expected,
            CedarConditionOp::NotEq => actual != &self.expected,
        })
    }
}

fn eval_condition_block(
    conditions: &[CedarWhenCondition],
    context: &BTreeMap<String, CedarContextValue>,
) -> Option<bool> {
    let mut all_true = true;
    for cond in conditions {
        if !cond.eval(context)? {
            all_true = false;
        }
    }
    Some(all_true)
}

/// Parsed and validated Cedar policy AST ready for deterministic evaluation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompiledCedarPolicy {
    pub policy_id: CedarPolicyId,
    pub effect: CedarEffect,
    pub principal: CedarScopeMatcher,
    pub action: CedarScopeMatcher,
    pub resource: CedarScopeMatcher,
    pub when_clauses: Vec<CedarWhenCondition>,
    pub unless_clauses: Vec<Vec<CedarWhenCondition>>,
}

impl CompiledCedarPolicy {
    fn unless_block_waives(
        &self,
        block: &[CedarWhenCondition],
        context: &BTreeMap<String, CedarContextValue>,
    ) -> bool {
        match self.effect {
            // `forbid ... unless { B }` stays active unless the exemption `B` is explicitly
            // proven true (`Some(true)`). Missing context keys (`None`) fail closed.
            CedarEffect::Forbid => eval_condition_block(block, context) == Some(true),
            // `permit ... unless { B }` fails closed on missing context keys (`None`),
            // matching only when `B` is explicitly proven false (`Some(false)`).
            CedarEffect::Permit => eval_condition_block(block, context) != Some(false),
        }
    }

    /// Evaluates whether this compiled policy's scope and condition blocks match `req`.
    pub fn matches(&self, req: &CedarEvaluationRequest) -> bool {
        let scopes_match = self.principal.matches(&req.principal, &req.principal_roles)
            && self.action.matches(&req.action, &[])
            && self.resource.matches(&req.resource, &req.resource_groups);
        if !scopes_match {
            return false;
        }
        if !self.when_clauses.is_empty()
            && eval_condition_block(&self.when_clauses, &req.context) != Some(true)
        {
            return false;
        }
        self.unless_clauses
            .iter()
            .all(|block| !self.unless_block_waives(block, &req.context))
    }
}

/// Information-flow taint and declassification state carried by a Cedar side-effect evaluation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CedarIfcClassification {
    Clean,
    CleanDeclassified,
    Tainted,
    TaintedDeclassified,
}

impl CedarIfcClassification {
    fn as_flags(self) -> (bool, bool) {
        match self {
            Self::Clean => (false, false),
            Self::CleanDeclassified => (false, true),
            Self::Tainted => (true, false),
            Self::TaintedDeclassified => (true, true),
        }
    }
}

/// Structured side-effect inputs used to construct a [`CedarEvaluationRequest`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CedarSideEffectRequest<'a> {
    pub actor: &'a GovernedSubjectName,
    pub tool: &'a GovernedSubjectName,
    pub resource: &'a GovernedSubjectName,
    pub ifc: CedarIfcClassification,
}

/// Structured Cedar authorization query evaluated against compiled policies.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CedarEvaluationRequest {
    pub principal: CedarEntityRef,
    pub principal_roles: Vec<CedarEntityRef>,
    pub action: CedarEntityRef,
    pub resource: CedarEntityRef,
    pub resource_groups: Vec<CedarEntityRef>,
    pub context: BTreeMap<String, CedarContextValue>,
}

impl CedarEvaluationRequest {
    /// Builds a side-effect authorization request with actor role inference and IFC context.
    pub fn for_side_effect(request: CedarSideEffectRequest<'_>) -> Self {
        let (tainted, declassified) = request.ifc.as_flags();
        let mut context = BTreeMap::new();
        context.insert("tainted".to_owned(), CedarContextValue::Bool(tainted));
        context.insert(
            "declassified".to_owned(),
            CedarContextValue::Bool(declassified),
        );
        context.insert("step_up_fresh".to_owned(), CedarContextValue::Bool(false));
        Self {
            principal: CedarEntityRef::actor(request.actor.as_str()),
            principal_roles: infer_actor_roles(request.actor.as_str()),
            action: CedarEntityRef::action(request.tool.as_str()),
            resource: CedarEntityRef::resource(request.resource.as_str()),
            resource_groups: Vec::new(),
            context,
        }
    }
    pub fn with_resource_scope(mut self, scope: impl Into<String>) -> Self {
        let group = CedarEntityRef::scope(scope);
        if !self.resource_groups.contains(&group) {
            self.resource_groups.push(group);
        }
        self
    }
}

/// Classifies agent-like runtime identities into `Marlin::Role::"Agent"` so baseline
/// Cedar role `forbid` rules automatically prevent privilege escalation.
pub fn infer_actor_roles(actor: &str) -> Vec<CedarEntityRef> {
    let lower = actor.trim().to_ascii_lowercase();
    if lower.starts_with("agent")
        || lower.starts_with("bot")
        || lower.starts_with("llm")
        || lower.starts_with("worker")
        || lower.starts_with("scheme-sandbox")
    {
        vec![CedarEntityRef::role("Agent")]
    } else {
        Vec::new()
    }
}

/// Outcome of evaluating a [`CedarEvaluationRequest`] under forbid-overrides-permit semantics.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CedarEvaluationDecision {
    Allow {
        matching_permits: Vec<CedarPolicyId>,
    },
    Deny {
        matching_forbids: Vec<CedarPolicyId>,
    },
    ImplicitDeny,
}

/// Evaluates compiled Cedar policies under strict Cedar semantics:
/// any matching `forbid` overrides every `permit`.
pub fn evaluate_compiled_cedar_policies(
    policies: &[CompiledCedarPolicy],
    req: &CedarEvaluationRequest,
) -> CedarEvaluationDecision {
    let mut forbids = Vec::new();
    let mut permits = Vec::new();
    for policy in policies {
        if policy.matches(req) {
            match policy.effect {
                CedarEffect::Forbid => forbids.push(policy.policy_id.clone()),
                CedarEffect::Permit => permits.push(policy.policy_id.clone()),
            }
        }
    }
    if !forbids.is_empty() {
        CedarEvaluationDecision::Deny {
            matching_forbids: forbids,
        }
    } else if !permits.is_empty() {
        CedarEvaluationDecision::Allow {
            matching_permits: permits,
        }
    } else {
        CedarEvaluationDecision::ImplicitDeny
    }
}

/// Compiles one Scheme-synthesized Cedar policy into a verified `CompiledCedarPolicy`.
/// Any syntax error, trailing token, or malformed entity ref fails closed.
pub fn compile_cedar_policy(
    policy: &SynthesizedCedarPolicy,
) -> Result<CompiledCedarPolicy, GovernanceAdmissionError> {
    let mut parser = CedarParser::new(&policy.source);
    parser.parse_policy(&policy.policy_id).map_err(|detail| {
        GovernanceAdmissionError::InvalidCedarPolicy {
            policy_id: policy.policy_id.clone(),
            detail,
        }
    })
}

struct CedarParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> CedarParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_line_comment(&mut self) {
        let rest = &self.bytes[self.pos..];
        let advance = rest
            .iter()
            .position(|&byte| byte == b'\n')
            .unwrap_or(rest.len());
        self.pos += advance;
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            if self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            } else if self.bytes[self.pos..].starts_with(b"//") {
                self.skip_line_comment();
            } else {
                break;
            }
        }
    }

    fn consume_literal(&mut self, lit: &str) -> bool {
        self.skip_ws();
        if self.src[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            true
        } else {
            false
        }
    }

    fn expect_literal(&mut self, lit: &str) -> Result<(), String> {
        if self.consume_literal(lit) {
            Ok(())
        } else {
            Err(format!("expected `{lit}` at byte {}", self.pos))
        }
    }

    fn peek_ident(&mut self) -> Option<&'a str> {
        self.skip_ws();
        let start = self.pos;
        if start >= self.bytes.len() {
            return None;
        }
        let b0 = self.bytes[start];
        if !(b0.is_ascii_alphabetic() || b0 == b'_') {
            return None;
        }
        let mut end = start + 1;
        while end < self.bytes.len() {
            let b = self.bytes[end];
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
                end += 1;
            } else {
                break;
            }
        }
        Some(&self.src[start..end])
    }

    fn read_ident(&mut self) -> Result<&'a str, String> {
        let Some(ident) = self.peek_ident() else {
            return Err(format!("expected identifier at byte {}", self.pos));
        };
        self.pos += ident.len();
        Ok(ident)
    }

    fn read_quoted_string(&mut self) -> Result<String, String> {
        self.skip_ws();
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(format!("expected quoted string at byte {}", self.pos));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let ch = self.bytes[self.pos];
            self.pos += 1;
            match ch {
                b'"' => return Ok(out),
                b'\\' => {
                    let Some(&esc) = self.bytes.get(self.pos) else {
                        return Err("unterminated escape sequence".to_owned());
                    };
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        other => return Err(format!("unsupported escape \\{}", other as char)),
                    }
                }
                _ => {
                    let start = self.pos - 1;
                    let mut end = self.pos;
                    while end < self.bytes.len()
                        && self.bytes[end] != b'"'
                        && self.bytes[end] != b'\\'
                    {
                        end += 1;
                    }
                    let chunk = std::str::from_utf8(&self.bytes[start..end])
                        .map_err(|e| format!("invalid utf8 in Cedar string: {e}"))?;
                    out.push_str(chunk);
                    self.pos = end;
                }
            }
        }
        Err("unterminated Cedar string literal".to_owned())
    }

    fn read_entity_ref(&mut self) -> Result<CedarEntityRef, String> {
        let mut segments = Vec::new();
        segments.push(self.read_ident()?.to_owned());
        loop {
            self.expect_literal("::")?;
            self.skip_ws();
            if self.bytes.get(self.pos) == Some(&b'"') {
                let entity_id = self.read_quoted_string()?;
                if entity_id.is_empty() {
                    return Err("empty Cedar entity identifier".to_owned());
                }
                return Ok(CedarEntityRef {
                    entity_type: CedarEntityType::new(segments.join("::")),
                    entity_id,
                });
            }
            segments.push(self.read_ident()?.to_owned());
        }
    }

    fn parse_scope_clause(&mut self, expected_var: &str) -> Result<CedarScopeMatcher, String> {
        let var = self.read_ident()?;
        if var != expected_var {
            return Err(format!(
                "expected scope variable `{expected_var}`, found `{var}`"
            ));
        }
        if self.consume_literal("==") {
            return Ok(CedarScopeMatcher::Eq(self.read_entity_ref()?));
        }
        if self.peek_ident() == Some("in") {
            let _ = self.read_ident()?;
            if self.consume_literal("[") {
                let mut set = Vec::new();
                if !self.consume_literal("]") {
                    loop {
                        set.push(self.read_entity_ref()?);
                        if self.consume_literal(",") {
                            if self.consume_literal("]") {
                                break;
                            }
                            continue;
                        }
                        self.expect_literal("]")?;
                        break;
                    }
                }
                if set.is_empty() {
                    return Err("empty Cedar `in [...]` entity set".to_owned());
                }
                return Ok(CedarScopeMatcher::InSet(set));
            }
            return Ok(CedarScopeMatcher::In(self.read_entity_ref()?));
        }
        Ok(CedarScopeMatcher::Any)
    }

    fn parse_condition_block(&mut self) -> Result<Vec<CedarWhenCondition>, String> {
        self.expect_literal("{")?;
        let mut conditions = Vec::new();
        loop {
            let negated = self.consume_literal("!");
            let root = self.read_ident()?;
            if root != "context" {
                return Err(format!(
                    "unsupported Cedar condition root `{root}` (expected `context`)"
                ));
            }
            self.expect_literal(".")?;
            let key = self.read_ident()?.to_owned();
            let (op, expected) = if negated {
                (CedarConditionOp::Eq, CedarContextValue::Bool(false))
            } else if self.consume_literal("==") {
                (CedarConditionOp::Eq, self.read_context_literal()?)
            } else if self.consume_literal("!=") {
                (CedarConditionOp::NotEq, self.read_context_literal()?)
            } else {
                (CedarConditionOp::Eq, CedarContextValue::Bool(true))
            };
            conditions.push(CedarWhenCondition { key, op, expected });
            if !self.consume_literal("&&") {
                break;
            }
        }
        self.expect_literal("}")?;
        Ok(conditions)
    }

    fn read_context_literal(&mut self) -> Result<CedarContextValue, String> {
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'"') {
            Ok(CedarContextValue::Str(self.read_quoted_string()?))
        } else {
            match self.read_ident()? {
                "true" => Ok(CedarContextValue::Bool(true)),
                "false" => Ok(CedarContextValue::Bool(false)),
                other => Err(format!(
                    "unsupported Cedar literal `{other}` in condition block"
                )),
            }
        }
    }

    fn parse_policy(&mut self, policy_id: &CedarPolicyId) -> Result<CompiledCedarPolicy, String> {
        let effect = match self.read_ident()? {
            "permit" => CedarEffect::Permit,
            "forbid" => CedarEffect::Forbid,
            other => return Err(format!("expected `permit` or `forbid`, found `{other}`")),
        };
        self.expect_literal("(")?;
        let principal = self.parse_scope_clause("principal")?;
        self.expect_literal(",")?;
        let action = self.parse_scope_clause("action")?;
        self.expect_literal(",")?;
        let resource = self.parse_scope_clause("resource")?;
        self.expect_literal(")")?;

        let mut when_clauses = Vec::new();
        let mut unless_clauses = Vec::new();
        loop {
            match self.peek_ident() {
                Some("when") => {
                    let _ = self.read_ident()?;
                    when_clauses.extend(self.parse_condition_block()?);
                }
                Some("unless") => {
                    let _ = self.read_ident()?;
                    unless_clauses.push(self.parse_condition_block()?);
                }
                _ => break,
            }
        }
        self.expect_literal(";")?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(format!("unexpected trailing tokens at byte {}", self.pos));
        }
        Ok(CompiledCedarPolicy {
            policy_id: policy_id.clone(),
            effect,
            principal,
            action,
            resource,
            when_clauses,
            unless_clauses,
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/inline/governance_cedar.rs"]
mod tests;
