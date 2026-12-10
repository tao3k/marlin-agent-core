// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Razor-thin Scheme->Rust projection decoders and native Tokio effect runners
//! for Marlin's Graph-KV policy (`scheme/policy/graph-kv-routing.ss`).
//!
//! Architectural boundary (zero policy duplication in Rust):
//! - ALL routing, verbatim grounding, Open-EDB connected-component partitioning,
//!   bounded global-coupling fallback trigger evaluation, and Arm 2 break-even
//!   disposition logic live exclusively in Marlin Gerbil Scheme
//!   (`scheme/policy/graph-kv-routing.ss`).
//! - This module owns ONLY:
//!   1. Zero-JSON `RootedSchemeObject` vector decoders projecting Scheme-decided
//!      values into bounded Rust types (`decode_projected_*`).
//!   2. Native Tokio concurrent I/O effects (`GraphKvEffectExecutor`,
//!      `PipelinedEffectPool`): parallel `tokio::task::JoinSet` Frontier HTTP
//!      dispatch, non-blocking pipelined raw-evidence escalations, and
//!      epoch-fenced Anti-LWW writebacks (`oracle_verified = false`) to
//!      Kontinuum `/v1/graph-kv/*`.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::time::Instant;

use gerbil_scheme::{
    CollectionKind, IdentifierBuffer, IdentifierKind, ObjectKind, RootedSchemeObject, SchemeScalar,
};
use tokio::task::JoinSet;

use crate::ToolingProjectionError;

use super::frontier_adapter::{
    AnthropicFrontierConsultClient, FrontierConsultReply, FrontierUsageTelemetry,
};
use super::kontinuum_bridge::{
    ClaimKind, FrontierWritebackResponse, KontinuumBridgeError, WritebackTier,
};
use super::peer_coordinator::{FindingId, PeerAdvisoryWritebackRequest, PeerSessionCoordinator};

const MAX_PROJECTED_COMPONENTS: usize = 64;
const MAX_PROJECTED_ITEMS: usize = 256;
const MAX_PROJECTED_STRING_BYTES: usize = 262_144;

fn native<T>(result: Result<T, impl Display>) -> Result<T, ToolingProjectionError> {
    result.map_err(|error| ToolingProjectionError::Native(error.to_string()))
}

fn decode_symbol(value: RootedSchemeObject<'_>) -> Result<String, ToolingProjectionError> {
    if native(value.as_ref().kind())? != ObjectKind::Symbol {
        return Err(ToolingProjectionError::Invalid("expected a symbol"));
    }
    let mut buffer = IdentifierBuffer::default();
    native(value.as_ref().copy_identifier_names(&mut buffer))?;
    let Some((IdentifierKind::Symbol, name)) = buffer.get(0) else {
        return Err(ToolingProjectionError::Invalid("invalid symbol"));
    };
    if buffer.len() != 1 || name.is_empty() || name.len() > 96 {
        return Err(ToolingProjectionError::Invalid("symbol length"));
    }
    Ok(name.to_owned())
}

fn decode_string(value: RootedSchemeObject<'_>) -> Result<String, ToolingProjectionError> {
    let value = native(value.into_string())?;
    if native(value.len().into_result())? > MAX_PROJECTED_STRING_BYTES {
        return Err(ToolingProjectionError::Invalid(
            "projected string exceeds ceiling",
        ));
    }
    native(value.to_string().into_result())
}

fn decode_bool(value: RootedSchemeObject<'_>) -> Result<bool, ToolingProjectionError> {
    match native(value.as_ref().scalar())? {
        SchemeScalar::Boolean(flag) => Ok(flag),
        _ => Err(ToolingProjectionError::Invalid("expected boolean")),
    }
}

fn decode_non_negative_u32(value: RootedSchemeObject<'_>) -> Result<u32, ToolingProjectionError> {
    match native(value.as_ref().scalar())? {
        SchemeScalar::Fixnum(v) if v >= 0 => {
            u32::try_from(v).map_err(|_| ToolingProjectionError::Invalid("fixnum overflow"))
        }
        _ => Err(ToolingProjectionError::Invalid(
            "expected non-negative fixnum",
        )),
    }
}

fn decode_string_vector(
    value: RootedSchemeObject<'_>,
) -> Result<Vec<String>, ToolingProjectionError> {
    let items = native(value.into_collection(CollectionKind::Vector))?;
    if items.len() > MAX_PROJECTED_ITEMS {
        return Err(ToolingProjectionError::Invalid(
            "projected string vector exceeds ceiling",
        ));
    }
    let mut out = Vec::with_capacity(items.len());
    for i in 0..items.len() {
        let s = decode_string(native(items.element(i))?)?;
        if s.trim().is_empty() {
            return Err(ToolingProjectionError::Invalid(
                "projected string element is blank",
            ));
        }
        out.push(s);
    }
    Ok(out)
}

fn require_version_1(value: RootedSchemeObject<'_>) -> Result<(), ToolingProjectionError> {
    if decode_non_negative_u32(value)? != 1 {
        return Err(ToolingProjectionError::Invalid(
            "unsupported Graph-KV projection ABI version",
        ));
    }
    Ok(())
}

// ===========================================================================
// 1. Zero-JSON Scheme -> Rust Projection Types & Decoders
// ===========================================================================

/// Scheme-decided execution route projected from
/// `marlin-graph-kv-project-route-vector`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectedExecutionRoute {
    DeterministicM1Bypass,
    LocalVerifiedSynthesis,
    RestrictedSourceVerifiedExtraction,
    DirectCloudWithRawEvidence,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedRouteDecision {
    pub route: ProjectedExecutionRoute,
    pub requires_verbatim_verification: bool,
    pub requires_raw_evidence: bool,
    pub allow_silent_drop: bool,
    pub rationale: String,
}

/// Decodes the 6-slot vector returned by `marlin-graph-kv-project-route-vector`.
pub fn decode_projected_route(
    value: RootedSchemeObject<'_>,
) -> Result<ProjectedRouteDecision, ToolingProjectionError> {
    let vec = native(value.into_collection(CollectionKind::Vector))?;
    if vec.len() != 6 {
        return Err(ToolingProjectionError::Invalid(
            "route projection arity must be 6",
        ));
    }
    require_version_1(native(vec.element(0))?)?;
    let route = match decode_symbol(native(vec.element(1))?)?.as_str() {
        "deterministic-m1-bypass" => ProjectedExecutionRoute::DeterministicM1Bypass,
        "local-verified-synthesis" => ProjectedExecutionRoute::LocalVerifiedSynthesis,
        "restricted-source-verified-extraction" => {
            ProjectedExecutionRoute::RestrictedSourceVerifiedExtraction
        }
        "direct-cloud-with-raw-evidence" => ProjectedExecutionRoute::DirectCloudWithRawEvidence,
        _ => {
            return Err(ToolingProjectionError::Invalid(
                "unknown projected execution route",
            ));
        }
    };
    let requires_verbatim_verification = decode_bool(native(vec.element(2))?)?;
    let requires_raw_evidence = decode_bool(native(vec.element(3))?)?;
    let allow_silent_drop = decode_bool(native(vec.element(4))?)?;
    if allow_silent_drop {
        return Err(ToolingProjectionError::Invalid(
            "silent fact dropping is forbidden across the ABI boundary",
        ));
    }
    let rationale = decode_string(native(vec.element(5))?)?;
    Ok(ProjectedRouteDecision {
        route,
        requires_verbatim_verification,
        requires_raw_evidence,
        allow_silent_drop,
        rationale,
    })
}

/// Scheme-decided grounding verdict projected from
/// `marlin-graph-kv-project-grounding-vector`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectedGroundingOutcome {
    AcceptLocal,
    EscalateWithRawEvidence,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedRawSpan {
    pub span_id: String,
    pub raw_text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedGroundingDecision {
    pub outcome: ProjectedGroundingOutcome,
    pub critical_recalled: u32,
    pub critical_total: u32,
    pub secondary_recalled: u32,
    pub secondary_total: u32,
    pub missing_critical_ids: Vec<String>,
    pub missing_secondary_ids: Vec<String>,
    pub pulled_spans: Vec<ProjectedRawSpan>,
    pub escalation_prompt: String,
}

/// Decodes the 10-slot vector returned by `marlin-graph-kv-project-grounding-vector`.
pub fn decode_projected_grounding(
    value: RootedSchemeObject<'_>,
) -> Result<ProjectedGroundingDecision, ToolingProjectionError> {
    let vec = native(value.into_collection(CollectionKind::Vector))?;
    if vec.len() != 10 {
        return Err(ToolingProjectionError::Invalid(
            "grounding projection arity must be 10",
        ));
    }
    require_version_1(native(vec.element(0))?)?;
    let outcome = match decode_symbol(native(vec.element(1))?)?.as_str() {
        "accept-local" => ProjectedGroundingOutcome::AcceptLocal,
        "escalate-with-raw-evidence" => ProjectedGroundingOutcome::EscalateWithRawEvidence,
        _ => {
            return Err(ToolingProjectionError::Invalid(
                "unknown grounding decision symbol",
            ));
        }
    };
    let critical_recalled = decode_non_negative_u32(native(vec.element(2))?)?;
    let critical_total = decode_non_negative_u32(native(vec.element(3))?)?;
    let secondary_recalled = decode_non_negative_u32(native(vec.element(4))?)?;
    let secondary_total = decode_non_negative_u32(native(vec.element(5))?)?;
    let missing_critical_ids = decode_string_vector(native(vec.element(6))?)?;
    let missing_secondary_ids = decode_string_vector(native(vec.element(7))?)?;

    let spans_vec = native(native(vec.element(8))?.into_collection(CollectionKind::Vector))?;
    if spans_vec.len() > MAX_PROJECTED_ITEMS {
        return Err(ToolingProjectionError::Invalid(
            "pulled spans exceed ceiling",
        ));
    }
    let mut pulled_spans = Vec::with_capacity(spans_vec.len());
    for i in 0..spans_vec.len() {
        let pair = native(native(spans_vec.element(i))?.into_collection(CollectionKind::Vector))?;
        if pair.len() != 2 {
            return Err(ToolingProjectionError::Invalid(
                "pulled span arity must be 2",
            ));
        }
        let span_id = decode_string(native(pair.element(0))?)?;
        let raw_text = decode_string(native(pair.element(1))?)?;
        if span_id.trim().is_empty() || raw_text.trim().is_empty() {
            return Err(ToolingProjectionError::Invalid(
                "pulled span must be non-blank",
            ));
        }
        pulled_spans.push(ProjectedRawSpan { span_id, raw_text });
    }
    let escalation_prompt = decode_string(native(vec.element(9))?)?;
    if outcome == ProjectedGroundingOutcome::EscalateWithRawEvidence
        && (pulled_spans.is_empty() || escalation_prompt.trim().is_empty())
    {
        return Err(ToolingProjectionError::Invalid(
            "grounding escalation must carry immutable pulled raw spans and prompt",
        ));
    }
    Ok(ProjectedGroundingDecision {
        outcome,
        critical_recalled,
        critical_total,
        secondary_recalled,
        secondary_total,
        missing_critical_ids,
        missing_secondary_ids,
        pulled_spans,
        escalation_prompt,
    })
}

/// One EDB-connected audit component projected from
/// `marlin-graph-kv-project-audit-plan-vector`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedEdge {
    pub from: String,
    pub relation: String,
    pub to: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedAuditComponent {
    pub component_index: u32,
    pub module_ids: Vec<String>,
    pub internal_edges: Vec<ProjectedEdge>,
}

/// Complete Scheme-decided partitioned audit + fallback plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedAuditPlan {
    pub components: Vec<ProjectedAuditComponent>,
    pub fallback_trigger: bool,
    pub fallback_reason: String,
    pub cross_component_edges_dropped: u32,
}

/// Decodes the 6-slot vector returned by `marlin-graph-kv-project-audit-plan-vector`.
pub fn decode_projected_audit_plan(
    value: RootedSchemeObject<'_>,
) -> Result<ProjectedAuditPlan, ToolingProjectionError> {
    let vec = native(value.into_collection(CollectionKind::Vector))?;
    if vec.len() != 6 {
        return Err(ToolingProjectionError::Invalid(
            "audit plan projection arity must be 6",
        ));
    }
    require_version_1(native(vec.element(0))?)?;
    let declared_count = decode_non_negative_u32(native(vec.element(1))?)? as usize;
    let comps_vec = native(native(vec.element(2))?.into_collection(CollectionKind::Vector))?;
    if comps_vec.len() != declared_count
        || comps_vec.is_empty()
        || comps_vec.len() > MAX_PROJECTED_COMPONENTS
    {
        return Err(ToolingProjectionError::Invalid(
            "invalid projected component count",
        ));
    }
    let mut components = Vec::with_capacity(comps_vec.len());
    for i in 0..comps_vec.len() {
        let entry = native(native(comps_vec.element(i))?.into_collection(CollectionKind::Vector))?;
        if entry.len() != 3 {
            return Err(ToolingProjectionError::Invalid(
                "component entry arity must be 3",
            ));
        }
        let component_index = decode_non_negative_u32(native(entry.element(0))?)?;
        let module_ids = decode_string_vector(native(entry.element(1))?)?;
        if module_ids.is_empty() {
            return Err(ToolingProjectionError::Invalid(
                "component module_ids cannot be empty",
            ));
        }
        let edges_vec = native(native(entry.element(2))?.into_collection(CollectionKind::Vector))?;
        if edges_vec.len() > MAX_PROJECTED_ITEMS {
            return Err(ToolingProjectionError::Invalid(
                "component edge count exceeds ceiling",
            ));
        }
        let mut internal_edges = Vec::with_capacity(edges_vec.len());
        for j in 0..edges_vec.len() {
            let e = native(native(edges_vec.element(j))?.into_collection(CollectionKind::Vector))?;
            if e.len() != 3 {
                return Err(ToolingProjectionError::Invalid(
                    "edge triple arity must be 3",
                ));
            }
            internal_edges.push(ProjectedEdge {
                from: decode_string(native(e.element(0))?)?,
                relation: decode_string(native(e.element(1))?)?,
                to: decode_string(native(e.element(2))?)?,
            });
        }
        components.push(ProjectedAuditComponent {
            component_index,
            module_ids,
            internal_edges,
        });
    }
    let fallback_trigger = decode_bool(native(vec.element(3))?)?;
    let fallback_reason = decode_symbol(native(vec.element(4))?)?;
    let cross_component_edges_dropped = decode_non_negative_u32(native(vec.element(5))?)?;
    Ok(ProjectedAuditPlan {
        components,
        fallback_trigger,
        fallback_reason,
        cross_component_edges_dropped,
    })
}

// ===========================================================================
// 2. Thin Native Tokio Effect Executor (Parallel Audit + Pipelined Escalation)
// ===========================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentEffectRecord {
    pub component_index: u32,
    pub module_ids: Vec<String>,
    pub reply: FrontierConsultReply,
    pub usage: FrontierUsageTelemetry,
    pub writeback: FrontierWritebackResponse,
    pub call_wall_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalFallbackEffectRecord {
    pub reason: String,
    pub reply: FrontierConsultReply,
    pub usage: FrontierUsageTelemetry,
    pub writeback: FrontierWritebackResponse,
    pub call_wall_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditPlanExecutionReceipt {
    pub consult_epoch: u64,
    pub component_records: Vec<ComponentEffectRecord>,
    pub fallback_record: Option<GlobalFallbackEffectRecord>,
    pub parallel_wall_ms: u64,
    pub sum_component_wall_ms: u64,
}

#[derive(Clone, Debug)]
pub struct AuditPlanExecutionRequest<'a> {
    pub plan: &'a ProjectedAuditPlan,
    pub consult_epoch: u64,
    pub system_prompt: &'a str,
    pub audit_question: &'a str,
    pub raw_spans_by_module: &'a BTreeMap<String, String>,
    pub fallback_module_ids: &'a [String],
    pub fallback_question: &'a str,
    pub finding_prefix: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipelinedEscalationReceipt {
    pub turn_id: String,
    pub consult_epoch: u64,
    pub reply: FrontierConsultReply,
    pub usage: FrontierUsageTelemetry,
    pub writeback: FrontierWritebackResponse,
    pub call_wall_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipelinedDrainSummary {
    pub receipts: Vec<PipelinedEscalationReceipt>,
    pub sum_call_wall_ms: u64,
    pub blocking_drain_wait_ms: u64,
    pub hidden_behind_local_ms: u64,
    pub stale_epoch_fenced_count: usize,
}

fn render_component_prompt(
    comp: &ProjectedAuditComponent,
    spans: &BTreeMap<String, String>,
    question: &str,
) -> Result<String, KontinuumBridgeError> {
    let mut out = String::new();
    out.push_str(&format!(
        "COMPONENT_INDEX: {}\nMODULES: {}\n",
        comp.component_index,
        comp.module_ids.join(", ")
    ));
    if !comp.internal_edges.is_empty() {
        out.push_str("EDB_EDGES:\n");
        for edge in &comp.internal_edges {
            out.push_str(&format!(
                "  {} --[{}]--> {}\n",
                edge.from, edge.relation, edge.to
            ));
        }
    }
    out.push_str("RAW_SPANS:\n");
    for mod_id in &comp.module_ids {
        let raw = spans.get(mod_id).ok_or_else(|| {
            KontinuumBridgeError::Protocol(format!(
                "missing immutable raw span for projected module '{mod_id}'"
            ))
        })?;
        out.push_str(&format!("--- {mod_id} ---\n{raw}\n"));
    }
    out.push_str("QUESTION: ");
    out.push_str(question.trim());
    Ok(out)
}

/// Thin native Tokio effect executor driven exclusively by Scheme-projected
/// plans. Performs ZERO routing, BFS, grounding, or fallback policy decisions.
#[derive(Clone, Debug)]
pub struct GraphKvEffectExecutor {
    coordinator: PeerSessionCoordinator,
    frontier: AnthropicFrontierConsultClient,
}

impl GraphKvEffectExecutor {
    #[must_use]
    pub fn new(
        coordinator: PeerSessionCoordinator,
        frontier: AnthropicFrontierConsultClient,
    ) -> Self {
        Self {
            coordinator,
            frontier,
        }
    }

    /// Executes a Scheme-projected [`ProjectedAuditPlan`]:
    /// 1. Dispatches all projected components concurrently via `tokio::task::JoinSet`.
    /// 2. Writes every advisory finding (`oracle_verified = false`) to Kontinuum.
    /// 3. Executes the bounded global-coupling fallback ONLY when Scheme set
    ///    `plan.fallback_trigger == true`.
    pub async fn execute_projected_audit_plan(
        &self,
        req: &AuditPlanExecutionRequest<'_>,
    ) -> Result<AuditPlanExecutionReceipt, KontinuumBridgeError> {
        if req.plan.components.is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "projected audit plan contains no components".to_owned(),
            ));
        }
        if req.audit_question.trim().is_empty() || req.finding_prefix.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "audit_question and finding_prefix must be non-empty".to_owned(),
            ));
        }

        let parallel_started = Instant::now();
        let mut join_set = JoinSet::new();

        for comp in &req.plan.components {
            let prompt =
                render_component_prompt(comp, req.raw_spans_by_module, req.audit_question)?;
            let frontier = self.frontier.clone();
            let coordinator = self.coordinator.clone();
            let system_prompt = req.system_prompt.to_owned();
            let consult_epoch = req.consult_epoch;
            let comp_idx = comp.component_index;
            let module_ids = comp.module_ids.clone();
            let finding_id = FindingId::try_new(format!("{}-comp-{comp_idx}", req.finding_prefix))?;
            let claim_kind = ClaimKind::try_new("audit_finding")?;
            let target_key = format!("audit-comp:{comp_idx}");

            join_set.spawn(async move {
                let call_started = Instant::now();
                let (reply, usage) = frontier.consult_packet(&system_prompt, &prompt).await?;
                let call_wall_ms =
                    u64::try_from(call_started.elapsed().as_millis()).map_err(|_| {
                        KontinuumBridgeError::Protocol("component wall_ms overflow".to_owned())
                    })?;
                let writeback = coordinator
                    .writeback_advisory(&PeerAdvisoryWritebackRequest {
                        consult_epoch,
                        finding_id: &finding_id,
                        claim_kind: &claim_kind,
                        target_key: &target_key,
                        value: &reply.finding_value,
                        oracle_verified: false,
                        provider: &reply.provider,
                    })
                    .await?;
                Ok::<ComponentEffectRecord, KontinuumBridgeError>(ComponentEffectRecord {
                    component_index: comp_idx,
                    module_ids,
                    reply,
                    usage,
                    writeback,
                    call_wall_ms,
                })
            });
        }

        let mut component_records = Vec::with_capacity(req.plan.components.len());
        while let Some(joined) = join_set.join_next().await {
            let record = joined.map_err(|e| {
                KontinuumBridgeError::Io(format!("component audit task join failed: {e}"))
            })??;
            component_records.push(record);
        }
        component_records.sort_by_key(|r| r.component_index);

        let parallel_wall_ms = u64::try_from(parallel_started.elapsed().as_millis())
            .map_err(|_| KontinuumBridgeError::Protocol("parallel wall_ms overflow".to_owned()))?;
        let sum_component_wall_ms = component_records
            .iter()
            .fold(0u64, |acc, r| acc.saturating_add(r.call_wall_ms));

        let fallback_record = if req.plan.fallback_trigger {
            if req.fallback_module_ids.is_empty() || req.fallback_question.trim().is_empty() {
                return Err(KontinuumBridgeError::Protocol(
                    "Scheme fallback_trigger=true requires non-empty fallback_module_ids and question"
                        .to_owned(),
                ));
            }
            let mut fb_prompt = format!(
                "GLOBAL_COUPLING_FALLBACK\nREASON: {}\nMODULES: {}\nRAW_SPANS:\n",
                req.plan.fallback_reason,
                req.fallback_module_ids.join(", ")
            );
            for mod_id in req.fallback_module_ids {
                let raw = req.raw_spans_by_module.get(mod_id).ok_or_else(|| {
                    KontinuumBridgeError::Protocol(format!(
                        "missing raw span for fallback module '{mod_id}'"
                    ))
                })?;
                fb_prompt.push_str(&format!("--- {mod_id} ---\n{raw}\n"));
            }
            fb_prompt.push_str("QUESTION: ");
            fb_prompt.push_str(req.fallback_question.trim());

            let fb_started = Instant::now();
            let (reply, usage) = self
                .frontier
                .consult_packet(req.system_prompt, &fb_prompt)
                .await?;
            let call_wall_ms = u64::try_from(fb_started.elapsed().as_millis()).map_err(|_| {
                KontinuumBridgeError::Protocol("fallback wall_ms overflow".to_owned())
            })?;
            let finding_id = FindingId::try_new(format!("{}-global-fallback", req.finding_prefix))?;
            let claim_kind = ClaimKind::try_new("audit_finding")?;
            let writeback = self
                .coordinator
                .writeback_advisory(&PeerAdvisoryWritebackRequest {
                    consult_epoch: req.consult_epoch,
                    finding_id: &finding_id,
                    claim_kind: &claim_kind,
                    target_key: "audit-global-fallback",
                    value: &reply.finding_value,
                    oracle_verified: false,
                    provider: &reply.provider,
                })
                .await?;
            Some(GlobalFallbackEffectRecord {
                reason: req.plan.fallback_reason.clone(),
                reply,
                usage,
                writeback,
                call_wall_ms,
            })
        } else {
            None
        };

        Ok(AuditPlanExecutionReceipt {
            consult_epoch: req.consult_epoch,
            component_records,
            fallback_record,
            parallel_wall_ms,
            sum_component_wall_ms,
        })
    }

    /// Creates a non-blocking [`PipelinedEffectPool`] for overlapping
    /// Scheme-decided raw-evidence escalations behind subsequent local waves.
    #[must_use]
    pub fn new_pipelined_pool(&self) -> PipelinedEffectPool {
        PipelinedEffectPool {
            coordinator: self.coordinator.clone(),
            frontier: self.frontier.clone(),
            in_flight: JoinSet::new(),
        }
    }
}

/// Non-blocking Tokio pool spawning Scheme-decided raw-evidence escalations
/// asynchronously while the caller proceeds with local GPU waves, then
/// fencing writebacks by `consult_epoch` at Kontinuum Anti-LWW admission.
pub struct PipelinedEffectPool {
    coordinator: PeerSessionCoordinator,
    frontier: AnthropicFrontierConsultClient,
    in_flight: JoinSet<Result<PipelinedEscalationReceipt, KontinuumBridgeError>>,
}

impl PipelinedEffectPool {
    /// Spawns a background raw-evidence escalation ONLY when Scheme returned
    /// [`ProjectedGroundingOutcome::EscalateWithRawEvidence`]. Returns `false`
    /// without spawning when Scheme accepted the local output.
    pub fn spawn_if_escalated(
        &mut self,
        turn_id: impl Into<String>,
        consult_epoch: u64,
        system_prompt: impl Into<String>,
        decision: &ProjectedGroundingDecision,
    ) -> Result<bool, KontinuumBridgeError> {
        if decision.outcome == ProjectedGroundingOutcome::AcceptLocal {
            return Ok(false);
        }
        let turn_id = turn_id.into();
        if turn_id.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "turn_id must be non-empty".to_owned(),
            ));
        }
        if decision.escalation_prompt.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "escalation_prompt must be non-empty".to_owned(),
            ));
        }
        let frontier = self.frontier.clone();
        let coordinator = self.coordinator.clone();
        let system_prompt = system_prompt.into();
        let user_prompt = decision.escalation_prompt.clone();
        let finding_id = FindingId::try_new(format!("esc-{turn_id}"))?;
        let claim_kind = ClaimKind::try_new("advisory")?;
        let target_key = format!("grounded-turn:{turn_id}");

        self.in_flight.spawn(async move {
            let started = Instant::now();
            let (reply, usage) = frontier
                .consult_packet(&system_prompt, &user_prompt)
                .await?;
            let call_wall_ms = u64::try_from(started.elapsed().as_millis()).map_err(|_| {
                KontinuumBridgeError::Protocol("escalation wall_ms overflow".to_owned())
            })?;
            let writeback = coordinator
                .writeback_advisory(&PeerAdvisoryWritebackRequest {
                    consult_epoch,
                    finding_id: &finding_id,
                    claim_kind: &claim_kind,
                    target_key: &target_key,
                    value: &reply.finding_value,
                    oracle_verified: false,
                    provider: &reply.provider,
                })
                .await?;
            Ok(PipelinedEscalationReceipt {
                turn_id,
                consult_epoch,
                reply,
                usage,
                writeback,
                call_wall_ms,
            })
        });
        Ok(true)
    }

    #[must_use]
    pub fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }

    /// Drains all in-flight pipelined escalations and directly measures
    /// `blocking_drain_wait_ms` vs `sum_call_wall_ms` (`hidden_behind_local_ms`).
    pub async fn drain(&mut self) -> Result<PipelinedDrainSummary, KontinuumBridgeError> {
        let drain_started = Instant::now();
        let mut receipts = Vec::with_capacity(self.in_flight.len());
        while let Some(joined) = self.in_flight.join_next().await {
            let receipt = joined.map_err(|e| {
                KontinuumBridgeError::Io(format!("pipelined escalation task failed: {e}"))
            })??;
            receipts.push(receipt);
        }
        receipts.sort_by(|a, b| a.turn_id.cmp(&b.turn_id));
        let blocking_drain_wait_ms = u64::try_from(drain_started.elapsed().as_millis())
            .map_err(|_| KontinuumBridgeError::Protocol("drain wall_ms overflow".to_owned()))?;
        let sum_call_wall_ms = receipts
            .iter()
            .fold(0u64, |acc, r| acc.saturating_add(r.call_wall_ms));
        let hidden_behind_local_ms = sum_call_wall_ms.saturating_sub(blocking_drain_wait_ms);
        let stale_epoch_fenced_count = receipts
            .iter()
            .filter(|r| r.writeback.tier == WritebackTier::RejectedStaleEpoch)
            .count();
        Ok(PipelinedDrainSummary {
            receipts,
            sum_call_wall_ms,
            blocking_drain_wait_ms,
            hidden_behind_local_ms,
            stale_epoch_fenced_count,
        })
    }
}
