// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Governance host controller coordinating Scheme policy evaluation and Rust enforcement.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use marlin_agent_app_server::ui_grpc::MyGoBridgeHost;

use marlin_agent_kernel::{
    CedarContextValue, CedarEntityRef, CedarEvaluationDecision, CedarEvaluationRequest,
    ExecutionCircuitBreaker, GovernanceAdmissionGate, GovernedSubjectName, ToolBudgetUnits,
    ToolIfcContext,
    infer_actor_roles,
};

use crate::{GovernanceDerivationSpec, GovernancePolicyVectorRequest};

use super::fact_store::{
    CedarProbeResult, GovernanceFactStore, GovernanceUiCommand, MAX_FACT_STORE_ENTRIES,
    SharedProjectionRecords, ensure_fact_capacity,
};
use super::policy_bridge::{
    HostGovernanceMeta, default_clean_governance_request, default_incident_governance_request,
};

/// Thread-safe Rust control-plane controller synchronizing live Gambit Scheme
/// Governance Authority projections with `ExecutionCircuitBreaker`,
/// `ApprovalGateService` one-shot Step-Up Re-Arm gates, and `ProjectionQueryService`.
pub struct GovernanceHostController {
    pub(super) gate: Arc<GovernanceAdmissionGate>,
    pub(super) records: Arc<SharedProjectionRecords>,
    pub(super) meta: Mutex<HostGovernanceMeta>,
}

impl GovernanceHostController {
    pub fn new(budget_limit: u32, records: Arc<SharedProjectionRecords>) -> Self {
        let breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(
            budget_limit.max(1),
        )));
        Self {
            gate: Arc::new(GovernanceAdmissionGate::new(breaker)),
            records,
            meta: Mutex::new(HostGovernanceMeta {
                active_rearm_gate_id: None,
                rearm_gate_seq: 0,
                policy_revision_seq: 1,
                cedar_probe_seq: 0,
                last_cedar_probe: None,
                last_event_note: "initialized".to_owned(),
                facts: GovernanceFactStore::default(),
            }),
        }
    }

    pub fn gate(&self) -> Arc<GovernanceAdmissionGate> {
        Arc::clone(&self.gate)
    }

    pub fn active_rearm_gate_id(&self) -> Option<String> {
        self.meta
            .lock()
            .ok()
            .and_then(|m| m.active_rearm_gate_id.clone())
    }

    /// Synchronizes the internal dynamic fact graph from a baseline evaluation request.
    pub fn seed_fact_store(&self, req: &GovernancePolicyVectorRequest) {
        let mut meta = self.meta.lock().expect("host governance meta poisoned");
        meta.facts.reset_from_request(req);
        drop(meta);
        self.sync_gate_resource_scopes();
    }

    pub(super) fn sync_gate_resource_scopes(&self) {
        let scopes = {
            let meta = self.meta.lock().expect("host governance meta poisoned");
            meta.facts
                .target_scopes
                .iter()
                .filter_map(|(target, scope)| {
                    GovernedSubjectName::new(target.clone())
                        .ok()
                        .map(|name| (name, scope.clone()))
                })
                .collect::<BTreeMap<_, _>>()
        };
        let _ = self.gate.replace_resource_scopes(scopes);
    }

    /// Applies one dynamic runtime governance mutation to the live fact store and returns
    /// a freshly timestamped `(GovernancePolicyVectorRequest, node_id, event_note)`
    /// ready for immediate Linked-AOT/VM Scheme evaluation.
    pub fn mutate_facts_and_build_request(
        &self,
        cmd: &GovernanceUiCommand,
    ) -> Result<Option<(GovernancePolicyVectorRequest, String, String)>, String> {
        let (epoch, rev) = self.next_evaluation_coords()?;
        let mut meta = self.meta.lock().expect("host governance meta poisoned");
        let (node_id, note) = match cmd {
            GovernanceUiCommand::EvaluateIncident => {
                let req = default_incident_governance_request(epoch, rev);
                meta.facts.reset_from_request(&req);
                return Ok(Some((
                    req,
                    "governance_eval_incident".to_owned(),
                    "live scheme governance incident evaluated".to_owned(),
                )));
            }
            GovernanceUiCommand::EvaluateClean => {
                let req = default_clean_governance_request(epoch, rev);
                meta.facts.reset_from_request(&req);
                return Ok(Some((
                    req,
                    "governance_eval_clean".to_owned(),
                    "live scheme governance clean baseline evaluated".to_owned(),
                )));
            }
            GovernanceUiCommand::DelegateActor { parent, child } => {
                let pair = (parent.clone(), child.clone());
                ensure_fact_capacity(
                    meta.facts.delegation_edges.len(),
                    MAX_FACT_STORE_ENTRIES,
                    meta.facts.delegation_edges.contains(&pair),
                    "delegation_edges",
                )?;
                meta.facts.delegation_edges.insert(pair);
                (
                    format!("governance_delegate:{parent}->{child}"),
                    format!("delegated {parent} -> {child} (live ASCENT re-eval)"),
                )
            }
            GovernanceUiCommand::RevokeActor { actor } => {
                ensure_fact_capacity(
                    meta.facts.revoked_actors.len(),
                    MAX_FACT_STORE_ENTRIES,
                    meta.facts.revoked_actors.contains(actor),
                    "revoked_actors",
                )?;
                meta.facts.revoked_actors.insert(actor.clone());
                (
                    format!("governance_revoke:{actor}"),
                    format!("revoked {actor} (live ASCENT transitive closure)"),
                )
            }
            GovernanceUiCommand::ContextFlow {
                entry,
                src_scope,
                target,
                dst_scope,
            } => {
                let flow_pair = (entry.clone(), target.clone());
                ensure_fact_capacity(
                    meta.facts.context_entries.len(),
                    MAX_FACT_STORE_ENTRIES,
                    meta.facts.context_entries.contains_key(entry),
                    "context_entries",
                )?;
                ensure_fact_capacity(
                    meta.facts.context_flows.len(),
                    MAX_FACT_STORE_ENTRIES,
                    meta.facts.context_flows.contains(&flow_pair),
                    "context_flows",
                )?;
                ensure_fact_capacity(
                    meta.facts.target_scopes.len(),
                    MAX_FACT_STORE_ENTRIES,
                    meta.facts.target_scopes.contains_key(target),
                    "target_scopes",
                )?;
                meta.facts
                    .context_entries
                    .insert(entry.clone(), src_scope.clone());
                meta.facts.context_flows.insert(flow_pair);
                meta.facts
                    .target_scopes
                    .insert(target.clone(), dst_scope.clone());
                (
                    format!("governance_context_flow:{entry}->{target}"),
                    format!("context flow {entry}({src_scope}) -> {target}({dst_scope})"),
                )
            }
            GovernanceUiCommand::DeclassifyContext { entry } => {
                ensure_fact_capacity(
                    meta.facts.declassified_entries.len(),
                    MAX_FACT_STORE_ENTRIES,
                    meta.facts.declassified_entries.contains(entry),
                    "declassified_entries",
                )?;
                meta.facts.declassified_entries.insert(entry.clone());
                (
                    format!("governance_declassify:{entry}"),
                    format!("declassified shared context entry {entry}"),
                )
            }
            GovernanceUiCommand::RetractPremise { subject } => {
                ensure_fact_capacity(
                    meta.facts.retracted_subjects.len(),
                    MAX_FACT_STORE_ENTRIES,
                    meta.facts.retracted_subjects.contains(subject),
                    "retracted_subjects",
                )?;
                meta.facts.retracted_subjects.insert(subject.clone());
                (
                    format!("governance_retract:{subject}"),
                    format!("retracted bi-temporal premise {subject}"),
                )
            }
            GovernanceUiCommand::AddTaintEdge {
                src,
                dst,
                mark_source,
                mark_sink,
            } => {
                let edge = (src.clone(), dst.clone());
                ensure_fact_capacity(
                    meta.facts.taint_edges.len(),
                    MAX_FACT_STORE_ENTRIES,
                    meta.facts.taint_edges.contains(&edge),
                    "taint_edges",
                )?;
                if *mark_source {
                    ensure_fact_capacity(
                        meta.facts.taint_sources.len(),
                        MAX_FACT_STORE_ENTRIES,
                        meta.facts.taint_sources.contains(src),
                        "taint_sources",
                    )?;
                }
                if *mark_sink {
                    ensure_fact_capacity(
                        meta.facts.taint_sinks.len(),
                        MAX_FACT_STORE_ENTRIES,
                        meta.facts.taint_sinks.contains(dst),
                        "taint_sinks",
                    )?;
                }
                meta.facts.taint_edges.insert(edge);
                if *mark_source {
                    meta.facts.taint_sources.insert(src.clone());
                }
                if *mark_sink {
                    meta.facts.taint_sinks.insert(dst.clone());
                }
                (
                    format!("governance_taint_edge:{src}->{dst}"),
                    format!("recorded CaMeL taint edge {src} -> {dst}"),
                )
            }
            GovernanceUiCommand::AddTaintSanitizer { node } => {
                ensure_fact_capacity(
                    meta.facts.taint_sanitizers.len(),
                    MAX_FACT_STORE_ENTRIES,
                    meta.facts.taint_sanitizers.contains(node),
                    "taint_sanitizers",
                )?;
                meta.facts.taint_sanitizers.insert(node.clone());
                (
                    format!("governance_sanitize:{node}"),
                    format!("registered CaMeL sanitizer {node}"),
                )
            }
            GovernanceUiCommand::RegisterDerivation {
                derivation_id,
                policy_id,
                subject_premises,
                parent_derivations,
            } => {
                ensure_fact_capacity(
                    meta.facts.derivations.len(),
                    MAX_FACT_STORE_ENTRIES,
                    meta.facts.derivations.contains_key(derivation_id),
                    "derivations",
                )?;
                meta.facts.derivations.insert(
                    derivation_id.clone(),
                    GovernanceDerivationSpec {
                        derivation_id: derivation_id.clone(),
                        policy_id: policy_id.clone(),
                        subject_premises: subject_premises.clone(),
                        parent_derivations: parent_derivations.clone(),
                    },
                );
                (
                    format!("governance_register_derivation:{derivation_id}"),
                    format!("registered bi-temporal derivation {derivation_id} ({policy_id})"),
                )
            }
            GovernanceUiCommand::OperatorEStop { .. } | GovernanceUiCommand::CheckCedar { .. } => {
                return Ok(None);
            }
        };
        let req = meta.facts.to_vector_request(epoch, rev);
        Ok(Some((req, node_id, note)))
    }

    /// Allocates strictly advancing `(revocation_epoch, policy_revision)` coordinates
    /// for the next live Gambit Scheme VM evaluation.
    pub fn next_evaluation_coords(&self) -> Result<(u64, u64), String> {
        let epoch = self
            .gate
            .next_revocation_epoch()
            .map_err(|e| format!("next revocation epoch: {e}"))?;
        let rev = {
            let mut meta = self.meta.lock().expect("host governance meta poisoned");
            meta.policy_revision_seq = meta.policy_revision_seq.saturating_add(1);
            meta.policy_revision_seq
        };
        Ok((epoch, rev))
    }

    /// Evaluates a live compiled-Cedar authorization probe directly against the
    /// synchronized `GovernanceAdmissionGate` policies (`forbid`-overrides-`permit`),
    /// records the structured decision on the host, and publishes it over gRPC.
    pub fn evaluate_cedar_probe(
        &self,
        host: &MyGoBridgeHost,
        actor: &str,
        action: &str,
        resource: &str,
        step_up_fresh: bool,
    ) -> Result<CedarProbeResult, String> {
        let mut principal_roles = infer_actor_roles(actor);
        if principal_roles.is_empty() && step_up_fresh {
            principal_roles.push(CedarEntityRef::role("VerifiedHuman"));
        }
        let (resource_groups, declassified_resource, tainted_resource) = {
            let meta = self.meta.lock().expect("host governance meta poisoned");
            let mut groups = Vec::new();
            if let Some(scope) = meta.facts.target_scopes.get(resource) {
                groups.push(CedarEntityRef::scope(scope.clone()));
            }
            let declassified = meta.facts.declassified_entries.contains(resource)
                || meta.facts.context_flows.iter().any(|(entry, target)| {
                    target == resource && meta.facts.declassified_entries.contains(entry)
                });
            let tainted = meta.facts.taint_sinks.contains(resource)
                && !meta.facts.taint_sanitizers.contains(resource);
            (groups, declassified, tainted)
        };
        let mut context = BTreeMap::new();
        context.insert(
            "step_up_fresh".to_owned(),
            CedarContextValue::Bool(step_up_fresh),
        );
        context.insert(
            "declassified".to_owned(),
            CedarContextValue::Bool(declassified_resource),
        );
        context.insert(
            "tainted".to_owned(),
            CedarContextValue::Bool(tainted_resource),
        );
        let req = CedarEvaluationRequest {
            principal: CedarEntityRef::actor(actor),
            principal_roles,
            action: CedarEntityRef::action(action),
            resource: CedarEntityRef::resource(resource),
            resource_groups,
            context,
        };
        let eval = self
            .gate
            .evaluate_cedar_request(&req)
            .map_err(|e| format!("evaluate compiled Cedar probe: {e}"))?;
        let (decision, matched_policy_ids) = match eval {
            CedarEvaluationDecision::Allow { matching_permits } => (
                "allow".to_owned(),
                matching_permits
                    .into_iter()
                    .map(|p| p.as_str().to_owned())
                    .collect(),
            ),
            CedarEvaluationDecision::Deny { matching_forbids } => (
                "deny".to_owned(),
                matching_forbids
                    .into_iter()
                    .map(|p| p.as_str().to_owned())
                    .collect(),
            ),
            CedarEvaluationDecision::ImplicitDeny => ("implicit_deny".to_owned(), Vec::new()),
        };
        let result = {
            let mut meta = self.meta.lock().expect("host governance meta poisoned");
            meta.cedar_probe_seq = meta.cedar_probe_seq.saturating_add(1);
            let probe = CedarProbeResult {
                seq: meta.cedar_probe_seq,
                actor: actor.to_owned(),
                action: action.to_owned(),
                resource: resource.to_owned(),
                step_up_fresh,
                decision: decision.clone(),
                matched_policy_ids: matched_policy_ids.clone(),
            };
            meta.last_cedar_probe = Some(probe.clone());
            probe
        };
        let note = format!(
            "cedar probe #{}: ({actor}, {action}, {resource}, step_up={step_up_fresh}) -> {decision}",
            result.seq
        );
        let _ =
            self.publish_snapshot(host, &format!("governance_cedar_probe:{decision}"), &note)?;
        Ok(result)
    }

    /// Gates a real OS `SandboxRun` atomic effect through `GovernanceAdmissionGate`,
    /// enforcing ASCENT fencing, breaker blocks, pinpoint Cedar forbids, AND registered
    /// `Marlin::Scope::"..."` `unless`-clause policies on the target program/resource.
    pub fn authorize_sandbox_effect(&self, actor: &str, program: &str) -> Result<(), String> {
        self.authorize_sandbox_effect_on_resource(actor, program, program)
    }

    /// Resource-explicit variant of `authorize_sandbox_effect` for callers passing a
    /// target resource identity distinct from the executable program name.
    pub fn authorize_sandbox_effect_on_resource(
        &self,
        actor: &str,
        program: &str,
        resource: &str,
    ) -> Result<(), String> {
        let actor_id = GovernedSubjectName::new(if actor.trim().is_empty() {
            "scheme-sandbox-worker"
        } else {
            actor.trim()
        })
        .map_err(|e| format!("invalid sandbox actor: {e}"))?;
        let tool_id = GovernedSubjectName::new(if program.trim().is_empty() {
            "os-shell"
        } else {
            program.trim()
        })
        .map_err(|e| format!("invalid sandbox tool: {e}"))?;
        let resource_id = GovernedSubjectName::new(if resource.trim().is_empty() {
            tool_id.as_str()
        } else {
            resource.trim()
        })
        .map_err(|e| format!("invalid sandbox resource: {e}"))?;
        self.gate
            .authorize_side_effect_on_resource(
                None,
                &actor_id,
                &tool_id,
                &resource_id,
                &ToolIfcContext::clean_trusted(),
            )
            .map(|_| ())
            .map_err(|e| format!("governance denied sandbox execution: {e}"))
    }

    /// Gates an external `LlmComplete` atomic effect through `GovernanceAdmissionGate`,
    /// failing closed under active Operator E-Stop, ASCENT fences, or Cedar forbids (SM30).
    pub fn authorize_llm_effect(&self, actor: &str, tool: &str) -> Result<(), String> {
        let actor_id = GovernedSubjectName::new(if actor.trim().is_empty() {
            "scheme-llm-worker"
        } else {
            actor.trim()
        })
        .map_err(|e| format!("invalid llm actor: {e}"))?;
        let tool_id = GovernedSubjectName::new(if tool.trim().is_empty() {
            "llm-complete"
        } else {
            tool.trim()
        })
        .map_err(|e| format!("invalid llm tool: {e}"))?;
        self.gate
            .authorize_side_effect_on_resource(
                None,
                &actor_id,
                &tool_id,
                &tool_id,
                &ToolIfcContext::clean_trusted(),
            )
            .map(|_| ())
            .map_err(|e| format!("governance denied llm completion: {e}"))
    }
}
