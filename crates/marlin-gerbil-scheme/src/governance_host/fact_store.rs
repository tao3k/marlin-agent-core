// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! In-memory governance fact store and derivation index bridged into Scheme.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

use marlin_agent_app_server::{
    ui_grpc::MyGoBridgeHost, wire::marlin::projection::v1::GraphRecordView,
};
use marlin_agent_kernel::governance_sha256_bytes;

use crate::{GovernanceDerivationSpec, GovernancePolicyVectorRequest};

/// Projection record identifier published for the authoritative governance snapshot.
pub const GOVERNANCE_AUTHORITY_RECORD_ID: &str = "scheme:governance:authority-snapshot";
/// Projection record kind for the authoritative governance snapshot.
pub const GOVERNANCE_AUTHORITY_RECORD_KIND: &str = "scheme.governance.authority_snapshot";
/// Graph trajectory run identifier for governance authority events.
pub const GOVERNANCE_AUTHORITY_RUN_ID: &str = "scheme-governance-authority";
/// Graph trajectory node kind for governance authority events.
pub const GOVERNANCE_AUTHORITY_NODE_KIND: &str = "scheme_governance_authority";
/// Prefix identifying one-shot step-up re-arm approval gates owned by the governance host.
pub const GOVERNANCE_REARM_GATE_PREFIX: &str = "gov-rearm-epoch-";
/// Default durable Turso CAS key for the tamper-evident `MGV1` governance checkpoint.
pub const DEFAULT_GOVERNANCE_CHECKPOINT_KEY: &str = "checkpoint:governance-authority:v1";
/// Binary magic header for canonical `MGF1` runtime fact-graph checkpoints.
pub const GOVERNANCE_FACT_STORE_MAGIC: &[u8; 4] = b"MGF1";
/// Current schema version for canonical `MGF1` runtime fact-graph checkpoints.
pub const GOVERNANCE_FACT_STORE_VERSION: u32 = 2;
/// Maximum entries per `GovernanceFactStore` collection matching `MGF1` deserialization cap (SM30).
pub const MAX_FACT_STORE_ENTRIES: usize = 4096;

/// Typed governance trajectory node identifier published in snapshot events.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GovernanceNodeId(String);

impl GovernanceNodeId {
    /// Creates a new [`GovernanceNodeId`].
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Returns the underlying node identifier string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for GovernanceNodeId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for GovernanceNodeId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl std::fmt::Display for GovernanceNodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Typed identifier for a governance step-up approval gate.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GovernanceGateId(String);

impl GovernanceGateId {
    /// Creates a new [`GovernanceGateId`].
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Returns the underlying gate identifier string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for GovernanceGateId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for GovernanceGateId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl std::fmt::Display for GovernanceGateId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Typed payload for registering a bi-temporal derivation via [`GovernanceUiCommand::RegisterDerivation`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegisterDerivationPayload {
    pub derivation_id: String,
    pub policy_id: String,
    pub subject_premises: Vec<String>,
    pub parent_derivations: Vec<String>,
}

pub(super) fn constant_time_eq_32(lhs: &[u8], rhs: &[u8; 32]) -> bool {
    if lhs.len() != 32 {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= std::hint::black_box(lhs[i] ^ rhs[i]);
    }
    std::hint::black_box(diff) == 0
}

pub(super) fn ensure_fact_capacity(
    current_len: usize,
    cap: usize,
    already_present: bool,
    label: &str,
) -> Result<(), String> {
    if !already_present && current_len >= cap {
        return Err(format!(
            "governance fact-graph capacity limit reached for {label}: {current_len} >= {cap}"
        ));
    }
    Ok(())
}

/// Companion Turso CAS key storing the tamper-evident `MGF1` runtime fact-graph checkpoint.
pub fn fact_store_checkpoint_key(checkpoint_key: &str) -> String {
    format!("{checkpoint_key}:facts")
}

/// Shared registry merging multiple non-authorizing `GraphRecordView` records
/// (e.g. `scheme:fleet:audit-capsule` + `scheme:governance:authority-snapshot`)
/// before publishing to `MyGoBridgeHost::set_graph_projection_records`.
#[derive(Default)]
pub struct SharedProjectionRecords {
    records: Mutex<BTreeMap<String, GraphRecordView>>,
}

impl SharedProjectionRecords {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn upsert_and_publish(&self, host: &MyGoBridgeHost, record: GraphRecordView) {
        let all = {
            let mut guard = self
                .records
                .lock()
                .expect("projection records mutex poisoned");
            guard.insert(record.record_id.clone(), record);
            guard.values().cloned().collect::<Vec<_>>()
        };
        host.set_graph_projection_records(all);
    }
}

/// Strictly allowlisted UI commands for the Governance Authority Host.
///
/// Security invariant: re-arm is deliberately EXCLUDED so UI presentation events can
/// NEVER bypass one-shot `ApprovalGateService` + RFC 9470 verified human step-up.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GovernanceUiCommand {
    OperatorEStop {
        actor: String,
        reason: String,
    },
    EvaluateIncident,
    EvaluateClean,
    DelegateActor {
        parent: String,
        child: String,
    },
    RevokeActor {
        actor: String,
    },
    ContextFlow {
        entry: String,
        src_scope: String,
        target: String,
        dst_scope: String,
    },
    DeclassifyContext {
        entry: String,
    },
    RetractPremise {
        subject: String,
    },
    AddTaintEdge {
        src: String,
        dst: String,
        mark_source: bool,
        mark_sink: bool,
    },
    AddTaintSanitizer {
        node: String,
    },
    RegisterDerivation(RegisterDerivationPayload),
    CheckCedar {
        actor: String,
        action: String,
        resource: String,
        step_up_fresh: bool,
    },
}

/// Authoritative decision result emitted by live compiled-Cedar policy probes.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct CedarProbeResult {
    pub seq: u64,
    pub actor: String,
    pub action: String,
    pub resource: String,
    pub step_up_fresh: bool,
    pub decision: String,
    pub matched_policy_ids: Vec<String>,
}

fn parse_csv_tokens(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "-" || trimmed.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    trimmed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Parses declarative `scheme:governance-*` commands dispatched via `DispatchUiEvent`.
/// Any re-arm or privileged bypass attempt is rejected fail-closed (`None`).
pub fn parse_governance_ui_command(raw: &str) -> Option<GovernanceUiCommand> {
    let body = raw.trim().strip_prefix("scheme:")?.trim();
    let (cmd, arg) = match body.split_once(char::is_whitespace) {
        Some((head, tail)) => (head, tail.trim()),
        None => (body, ""),
    };
    let parts: Vec<&str> = arg.split_whitespace().collect();
    match cmd {
        "governance-estop" => {
            let (actor, reason) = if let Some((a, r)) = arg.split_once(':') {
                (a.trim().to_owned(), r.trim().to_owned())
            } else if !arg.is_empty() {
                ("operator".to_owned(), arg.to_owned())
            } else {
                ("operator".to_owned(), "ui-emergency-stop".to_owned())
            };
            Some(GovernanceUiCommand::OperatorEStop { actor, reason })
        }
        "governance-eval-incident" => Some(GovernanceUiCommand::EvaluateIncident),
        "governance-eval-clean" => Some(GovernanceUiCommand::EvaluateClean),
        "governance-delegate" if parts.len() == 2 => Some(GovernanceUiCommand::DelegateActor {
            parent: parts[0].to_owned(),
            child: parts[1].to_owned(),
        }),
        "governance-revoke" if parts.len() == 1 => Some(GovernanceUiCommand::RevokeActor {
            actor: parts[0].to_owned(),
        }),
        "governance-context-flow" if parts.len() == 4 => Some(GovernanceUiCommand::ContextFlow {
            entry: parts[0].to_owned(),
            src_scope: parts[1].to_owned(),
            target: parts[2].to_owned(),
            dst_scope: parts[3].to_owned(),
        }),
        "governance-declassify" if parts.len() == 1 => {
            Some(GovernanceUiCommand::DeclassifyContext {
                entry: parts[0].to_owned(),
            })
        }
        "governance-retract" if parts.len() == 1 => Some(GovernanceUiCommand::RetractPremise {
            subject: parts[0].to_owned(),
        }),
        "governance-taint-edge" if parts.len() >= 2 && parts.len() <= 3 => {
            let role = parts.get(2).copied().unwrap_or("");
            Some(GovernanceUiCommand::AddTaintEdge {
                src: parts[0].to_owned(),
                dst: parts[1].to_owned(),
                mark_source: matches!(role, "source" | "both"),
                mark_sink: matches!(role, "sink" | "both"),
            })
        }
        "governance-sanitize" if parts.len() == 1 => Some(GovernanceUiCommand::AddTaintSanitizer {
            node: parts[0].to_owned(),
        }),
        "governance-register-derivation" if parts.len() >= 3 && parts.len() <= 4 => {
            let subject_premises = parse_csv_tokens(parts[2]);
            if subject_premises.is_empty() {
                return None;
            }
            let parent_derivations = parts
                .get(3)
                .map(|p| parse_csv_tokens(p))
                .unwrap_or_default();
            Some(GovernanceUiCommand::RegisterDerivation(
                RegisterDerivationPayload {
                    derivation_id: parts[0].to_owned(),
                    policy_id: parts[1].to_owned(),
                    subject_premises,
                    parent_derivations,
                },
            ))
        }
        "governance-check-cedar" if parts.len() >= 3 && parts.len() <= 4 => {
            let step_up_fresh = parts
                .get(3)
                .map(|s| s.eq_ignore_ascii_case("true") || *s == "1" || *s == "stepup=true")
                .unwrap_or(false);
            Some(GovernanceUiCommand::CheckCedar {
                actor: parts[0].to_owned(),
                action: parts[1].to_owned(),
                resource: parts[2].to_owned(),
                step_up_fresh,
            })
        }
        _ => None,
    }
}

/// Live mutable runtime security fact graph driving real-time Linked-AOT/VM Scheme
/// `POO × ASCENT × Bi-Temporal TM × Cedar` incremental re-evaluation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GovernanceFactStore {
    pub delegation_edges: BTreeSet<(String, String)>,
    pub revoked_actors: BTreeSet<String>,
    pub taint_edges: BTreeSet<(String, String)>,
    pub taint_sources: BTreeSet<String>,
    pub taint_sinks: BTreeSet<String>,
    pub taint_sanitizers: BTreeSet<String>,
    pub context_entries: BTreeMap<String, String>,
    pub context_flows: BTreeSet<(String, String)>,
    pub target_scopes: BTreeMap<String, String>,
    pub declassified_entries: BTreeSet<String>,
    pub tripped_breakers: BTreeSet<String>,
    pub breaker_tools: BTreeSet<(String, String)>,
    pub retracted_subjects: BTreeSet<String>,
    pub derivations: BTreeMap<String, GovernanceDerivationSpec>,
}

impl GovernanceFactStore {
    pub fn reset_from_request(&mut self, req: &GovernancePolicyVectorRequest) {
        self.reset_identity_and_taint_facts(req);
        self.reset_context_and_derivation_facts(req);
    }

    fn reset_identity_and_taint_facts(&mut self, req: &GovernancePolicyVectorRequest) {
        self.delegation_edges = req.delegation_edges.iter().cloned().collect();
        self.revoked_actors = req.revoked_actors.iter().cloned().collect();
        self.taint_edges = req.taint_edges.iter().cloned().collect();
        self.taint_sources = req.taint_sources.iter().cloned().collect();
        self.taint_sinks = req.taint_sinks.iter().cloned().collect();
        self.taint_sanitizers = req.taint_sanitizers.iter().cloned().collect();
    }

    fn reset_context_and_derivation_facts(&mut self, req: &GovernancePolicyVectorRequest) {
        self.context_entries = req.context_entries.iter().cloned().collect();
        self.context_flows = req.context_flows.iter().cloned().collect();
        self.target_scopes = req.target_scopes.iter().cloned().collect();
        self.declassified_entries = req.declassified_entries.iter().cloned().collect();
        self.tripped_breakers = req.tripped_breakers.iter().cloned().collect();
        self.breaker_tools = req.breaker_tools.iter().cloned().collect();
        self.retracted_subjects = req.retracted_subjects.iter().cloned().collect();
        self.derivations = req
            .derivation_specs
            .iter()
            .map(|d| (d.derivation_id.clone(), d.clone()))
            .collect();
    }

    pub fn to_vector_request(
        &self,
        revocation_epoch: u64,
        policy_revision: u64,
    ) -> GovernancePolicyVectorRequest {
        GovernancePolicyVectorRequest {
            delegation_edges: self.delegation_edges.iter().cloned().collect(),
            revoked_actors: self.revoked_actors.iter().cloned().collect(),
            taint_edges: self.taint_edges.iter().cloned().collect(),
            taint_sources: self.taint_sources.iter().cloned().collect(),
            taint_sinks: self.taint_sinks.iter().cloned().collect(),
            taint_sanitizers: self.taint_sanitizers.iter().cloned().collect(),
            context_entries: self
                .context_entries
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            context_flows: self.context_flows.iter().cloned().collect(),
            target_scopes: self
                .target_scopes
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            declassified_entries: self.declassified_entries.iter().cloned().collect(),
            tripped_breakers: self.tripped_breakers.iter().cloned().collect(),
            breaker_tools: self.breaker_tools.iter().cloned().collect(),
            retracted_subjects: self.retracted_subjects.iter().cloned().collect(),
            revocation_epoch,
            policy_revision,
            derivation_specs: self.derivations.values().cloned().collect(),
        }
    }

    /// Serializes the full deterministic runtime fact graph into canonical `MGF1` v2 binary
    /// bytes sealed with a trailing 32-byte FIPS 180-4 SHA-256 integrity digest.
    pub fn to_canonical_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(512);
        buf.extend_from_slice(GOVERNANCE_FACT_STORE_MAGIC);
        put_u32(&mut buf, GOVERNANCE_FACT_STORE_VERSION);
        self.encode_fact_sets(&mut buf);
        self.encode_derivations(&mut buf);
        let mac = governance_sha256_bytes(&buf);
        buf.extend_from_slice(&mac);
        buf
    }

    fn encode_fact_sets(&self, buf: &mut Vec<u8>) {
        put_pair_set(buf, &self.delegation_edges);
        put_str_set(buf, &self.revoked_actors);
        put_pair_set(buf, &self.taint_edges);
        put_str_set(buf, &self.taint_sources);
        put_str_set(buf, &self.taint_sinks);
        put_str_set(buf, &self.taint_sanitizers);
        put_str_map(buf, &self.context_entries);
        put_pair_set(buf, &self.context_flows);
        put_str_map(buf, &self.target_scopes);
        put_str_set(buf, &self.declassified_entries);
        put_str_set(buf, &self.tripped_breakers);
        put_pair_set(buf, &self.breaker_tools);
        put_str_set(buf, &self.retracted_subjects);
    }

    fn encode_derivations(&self, buf: &mut Vec<u8>) {
        put_u32(buf, self.derivations.len() as u32);
        for spec in self.derivations.values() {
            put_str(buf, &spec.derivation_id);
            put_str(buf, &spec.policy_id);
            put_str_vec(buf, &spec.subject_premises);
            put_str_vec(buf, &spec.parent_derivations);
        }
    }

    /// Validates magic `MGF1`, schema version (`1` or `2`), exact SHA-256 digest, bounds, and exact EOF.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, String> {
        let (mut cur, version) = validate_fact_checkpoint_envelope(bytes)?;
        let store = decode_fact_store_body(&mut cur, version)?;
        if !cur.is_eof() {
            return Err("unexpected trailing bytes in fact-graph checkpoint".to_owned());
        }
        Ok(store)
    }
}

fn validate_fact_checkpoint_envelope(bytes: &[u8]) -> Result<(FactCursor<'_>, u32), String> {
    if bytes.len() < 4 + 4 + 32 {
        return Err("fact-graph checkpoint truncated below minimum size".to_owned());
    }
    let (body, tag) = bytes.split_at(bytes.len() - 32);
    let expected = governance_sha256_bytes(body);
    if !constant_time_eq_32(tag, &expected) {
        return Err("fact-graph SHA-256 integrity verification mismatch".to_owned());
    }
    let mut cur = FactCursor::new(body);
    let magic = cur.read_exact(4)?;
    if magic != GOVERNANCE_FACT_STORE_MAGIC {
        return Err("invalid fact-graph checkpoint magic header".to_owned());
    }
    let version = cur.read_u32()?;
    if version != 1 && version != GOVERNANCE_FACT_STORE_VERSION {
        return Err(format!(
            "unsupported fact-graph checkpoint version {version}"
        ));
    }
    Ok((cur, version))
}

fn decode_fact_store_body(
    cur: &mut FactCursor<'_>,
    version: u32,
) -> Result<GovernanceFactStore, String> {
    let delegation_edges = cur.read_pair_set(4096)?;
    let revoked_actors = cur.read_str_set(4096)?;
    let taint_edges = cur.read_pair_set(4096)?;
    let taint_sources = cur.read_str_set(4096)?;
    let taint_sinks = cur.read_str_set(4096)?;
    let taint_sanitizers = cur.read_str_set(4096)?;
    let context_entries = cur.read_str_map(4096)?;
    let context_flows = cur.read_pair_set(4096)?;
    let target_scopes = cur.read_str_map(4096)?;
    let declassified_entries = cur.read_str_set(4096)?;
    let tripped_breakers = cur.read_str_set(1024)?;
    let breaker_tools = cur.read_pair_set(4096)?;
    let retracted_subjects = cur.read_str_set(4096)?;
    let derivations = if version >= 2 {
        decode_fact_derivations(cur)?
    } else {
        BTreeMap::new()
    };
    Ok(GovernanceFactStore {
        delegation_edges,
        revoked_actors,
        taint_edges,
        taint_sources,
        taint_sinks,
        taint_sanitizers,
        context_entries,
        context_flows,
        target_scopes,
        declassified_entries,
        tripped_breakers,
        breaker_tools,
        retracted_subjects,
        derivations,
    })
}

fn decode_fact_derivations(
    cur: &mut FactCursor<'_>,
) -> Result<BTreeMap<String, GovernanceDerivationSpec>, String> {
    let count = cur.read_u32()? as usize;
    if count > 4096 {
        return Err(format!("excessive fact-graph derivation count {count}"));
    }
    let mut map = BTreeMap::new();
    for _ in 0..count {
        let derivation_id = cur.read_str()?;
        let policy_id = cur.read_str()?;
        let subject_premises = cur.read_str_vec(256)?;
        let parent_derivations = cur.read_str_vec(256)?;
        map.insert(
            derivation_id.clone(),
            GovernanceDerivationSpec {
                derivation_id,
                policy_id,
                subject_premises,
                parent_derivations,
            },
        );
    }
    Ok(map)
}

fn put_str_vec(buf: &mut Vec<u8>, items: &[String]) {
    put_u32(buf, items.len() as u32);
    for item in items {
        put_str(buf, item);
    }
}

fn put_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn put_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    put_u32(buf, bytes.len() as u32);
    buf.extend_from_slice(bytes);
}

fn put_str_set(buf: &mut Vec<u8>, set: &BTreeSet<String>) {
    put_u32(buf, set.len() as u32);
    for item in set {
        put_str(buf, item);
    }
}

fn put_pair_set(buf: &mut Vec<u8>, set: &BTreeSet<(String, String)>) {
    put_u32(buf, set.len() as u32);
    for (a, b) in set {
        put_str(buf, a);
        put_str(buf, b);
    }
}

fn put_str_map(buf: &mut Vec<u8>, map: &BTreeMap<String, String>) {
    put_u32(buf, map.len() as u32);
    for (k, v) in map {
        put_str(buf, k);
        put_str(buf, v);
    }
}

struct FactCursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> FactCursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn is_eof(&self) -> bool {
        self.pos == self.data.len()
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "integer overflow in fact-graph cursor".to_owned())?;
        if end > self.data.len() {
            return Err("unexpected EOF in fact-graph checkpoint".to_owned());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let b = self.read_exact(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_str(&mut self) -> Result<String, String> {
        let len = self.read_u32()? as usize;
        if len > 65_536 {
            return Err(format!("excessive fact-graph string length {len}"));
        }
        let bytes = self.read_exact(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|e| format!("invalid utf8 in fact-graph checkpoint: {e}"))
    }

    fn read_str_vec(&mut self, max_items: usize) -> Result<Vec<String>, String> {
        let count = self.read_u32()? as usize;
        if count > max_items {
            return Err(format!(
                "excessive fact-graph vec count {count} > {max_items}"
            ));
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(self.read_str()?);
        }
        Ok(out)
    }

    fn read_str_set(&mut self, max_items: usize) -> Result<BTreeSet<String>, String> {
        let count = self.read_u32()? as usize;
        if count > max_items {
            return Err(format!(
                "excessive fact-graph set count {count} > {max_items}"
            ));
        }
        let mut out = BTreeSet::new();
        for _ in 0..count {
            out.insert(self.read_str()?);
        }
        Ok(out)
    }

    fn read_pair_set(&mut self, max_items: usize) -> Result<BTreeSet<(String, String)>, String> {
        let count = self.read_u32()? as usize;
        if count > max_items {
            return Err(format!(
                "excessive fact-graph pair count {count} > {max_items}"
            ));
        }
        let mut out = BTreeSet::new();
        for _ in 0..count {
            let a = self.read_str()?;
            let b = self.read_str()?;
            out.insert((a, b));
        }
        Ok(out)
    }

    fn read_str_map(&mut self, max_items: usize) -> Result<BTreeMap<String, String>, String> {
        let count = self.read_u32()? as usize;
        if count > max_items {
            return Err(format!(
                "excessive fact-graph map count {count} > {max_items}"
            ));
        }
        let mut out = BTreeMap::new();
        for _ in 0..count {
            let k = self.read_str()?;
            let v = self.read_str()?;
            out.insert(k, v);
        }
        Ok(out)
    }
}
