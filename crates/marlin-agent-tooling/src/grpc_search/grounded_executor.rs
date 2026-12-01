// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! End-to-end production grounded consultation orchestrator bridging Marlin's
//! difficulty router, deterministic verbatim critical-fact grounder, live
//! Anthropic/DeepSeek Frontier adapter, Kontinuum Anti-LWW epoch-fenced
//! writeback, sound `M2 -> M1` oracle promotion, and dynamic `R*` compaction.
//!
//! Designed strictly fail-closed with zero `.unwrap_or*`, `.unwrap(`, or
//! `.expect(` calls:
//! - Deterministic metadata lookups ([`TaskDifficultyClass::VerbatimMetadataLookup`])
//!   serve directly from authoritative M1 answers with zero GPU or Cloud spend.
//! - Local synthesis turns verify verbatim critical facts and secondary recall
//!   via [`VerbatimEvidenceGrounder::verify_and_pull_raw`]; any omission or
//!   recall deficit pulls immutable [`RawEvidenceSpan`]s, escalates to live
//!   Frontier, and writes back strictly as epoch-fenced M2 (`oracle_verified = false`).
//! - High-stakes audits ([`TaskDifficultyClass::CrossModuleDeepAudit`]) or
//!   rejected local scopes route directly to Frontier carrying explicit verbatim
//!   raw source spans (failing closed if any requested module span is absent).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tokio::task::JoinSet;

use super::component_audit::{
    ComponentAuditCallRecord, DeltaTailUpdateOutcome, PartitionedAuditOutcome,
    PartitionedAuditRequest, partition_modules_by_dependency_edges, render_component_audit_prompt,
};
use super::consult_pipeline::{AsyncFrontierConsultPipeline, FrontierConsultReply};
use super::frontier_adapter::{
    AnthropicFrontierConsultClient, CompactionOutcome, EpochCompactionGovernor,
    FrontierUsageTelemetry, OraclePromotionRequest,
};
use super::grounding_gate::{
    ExecutionRouteDecision, FactCheckSpec, GroundingReport, GroundingVerdict,
    LocalModelTrustScope, RawEvidenceSpan, TaskDifficultyClass, VerbatimEvidenceGrounder,
    select_difficulty_route,
};
use super::kontinuum_bridge::{
    ClaimKind, FrontierWritebackResponse, KontinuumBridgeError, WritebackTier,
};
use super::peer_coordinator::{
    EpochIngestRequest, FindingId, PeerAdvisoryWritebackRequest, PeerSessionCoordinator,
};

/// Explicit telemetry counters for [`GroundedConsultationExecutor`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroundedExecutorMetrics {
    pub turns_executed: u64,
    pub m1_deterministic_bypasses: u64,
    pub local_grounded_accepts: u64,
    pub raw_evidence_escalations: u64,
    pub direct_cloud_audits: u64,
    pub writebacks_admitted: u64,
    pub writebacks_stale_rejected: u64,
    pub writebacks_conflict_preserved: u64,
}

/// Complete, fail-closed turn request for [`GroundedConsultationExecutor::execute_grounded_turn`].
#[derive(Clone, Debug)]
pub struct GroundedTurnRequest<'a> {
    pub difficulty: TaskDifficultyClass,
    pub trust_scope: LocalModelTrustScope,
    pub consult_epoch: u64,
    pub finding_id: &'a FindingId,
    pub claim_kind: &'a ClaimKind,
    pub target_key: &'a str,
    pub system_prompt: &'a str,
    pub task_question: &'a str,
    /// Required non-empty verbatim M1 answer when routed to
    /// [`ExecutionRouteDecision::DeterministicM1Bypass`].
    pub deterministic_m1_answer: Option<&'a str>,
    /// Required non-empty local model output when routed to local synthesis or
    /// restricted source-verified extraction.
    pub local_synthesis_output: Option<&'a str>,
    /// Deterministic critical & secondary fact specifications checked against
    /// local synthesis outputs.
    pub fact_specs: &'a [FactCheckSpec],
    /// Immutable authoritative source spans keyed by `module_id`.
    pub raw_catalog: &'a [RawEvidenceSpan],
    /// Explicit module IDs to pull from `raw_catalog` when routed directly to
    /// Cloud ([`ExecutionRouteDecision::DirectCloudWithRawEvidence`]).
    pub direct_cloud_module_ids: &'a [&'a str],
    /// Explicit caller-supplied secondary recall floor in `[0.0, 1.0]`.
    pub min_secondary_recall_ratio: f64,
}

/// Settled execution outcome from [`GroundedConsultationExecutor::execute_grounded_turn`].
#[derive(Clone, Debug, PartialEq)]
pub enum GroundedTurnOutcome {
    /// Served directly from deterministic M1 tables with zero GPU or Cloud API calls.
    ServedByDeterministicM1 {
        route: ExecutionRouteDecision,
        answer: String,
    },
    /// Local output passed 100% critical-fact and secondary-recall grounding;
    /// zero Cloud API calls needed.
    AcceptedLocalGrounded {
        route: ExecutionRouteDecision,
        local_output: String,
        report: GroundingReport,
    },
    /// Local output omitted a critical fact or fell below secondary recall floor;
    /// immutable raw source spans were pulled, audited by live Frontier, and
    /// written back to Kontinuum under Anti-LWW epoch fencing as M2 advisory.
    EscalatedWithRawEvidence {
        route: ExecutionRouteDecision,
        report: GroundingReport,
        pulled_modules: Vec<String>,
        reply: FrontierConsultReply,
        usage: FrontierUsageTelemetry,
        writeback: FrontierWritebackResponse,
    },
    /// High-stakes audit or rejected local scope escalated directly to Frontier
    /// carrying explicit verbatim raw source spans, with Anti-LWW M2 writeback.
    DirectCloudAudited {
        route: ExecutionRouteDecision,
        pulled_modules: Vec<String>,
        reply: FrontierConsultReply,
        usage: FrontierUsageTelemetry,
        writeback: FrontierWritebackResponse,
    },
}

/// Production end-to-end grounded consultation orchestrator wired onto
/// [`super::SearchGatewayService`].
#[derive(Clone, Debug)]
pub struct GroundedConsultationExecutor {
    coordinator: PeerSessionCoordinator,
    pipeline: AsyncFrontierConsultPipeline,
    governor: EpochCompactionGovernor,
    grounder: VerbatimEvidenceGrounder,
    frontier: AnthropicFrontierConsultClient,
    metrics: Arc<Mutex<GroundedExecutorMetrics>>,
}

impl GroundedConsultationExecutor {
    #[must_use]
    pub fn new(
        coordinator: PeerSessionCoordinator,
        pipeline: AsyncFrontierConsultPipeline,
        governor: EpochCompactionGovernor,
        grounder: VerbatimEvidenceGrounder,
        frontier: AnthropicFrontierConsultClient,
    ) -> Self {
        Self {
            coordinator,
            pipeline,
            governor,
            grounder,
            frontier,
            metrics: Arc::new(Mutex::new(GroundedExecutorMetrics::default())),
        }
    }

    #[must_use]
    pub fn coordinator(&self) -> &PeerSessionCoordinator {
        &self.coordinator
    }

    #[must_use]
    pub fn pipeline(&self) -> &AsyncFrontierConsultPipeline {
        &self.pipeline
    }

    #[must_use]
    pub fn governor(&self) -> &EpochCompactionGovernor {
        &self.governor
    }

    #[must_use]
    pub fn grounder(&self) -> &VerbatimEvidenceGrounder {
        &self.grounder
    }

    #[must_use]
    pub fn frontier(&self) -> &AnthropicFrontierConsultClient {
        &self.frontier
    }

    pub fn metrics(&self) -> Result<GroundedExecutorMetrics, KontinuumBridgeError> {
        let guard = self.metrics.lock().map_err(|_| {
            KontinuumBridgeError::Protocol("grounded executor mutex poisoned".to_owned())
        })?;
        Ok(guard.clone())
    }

    /// Executes one full difficulty-routed, verbatim-grounded consultation turn:
    /// route -> deterministic M1 bypass OR local verify -> raw-evidence pull ->
    /// live Frontier consultation -> Anti-LWW epoch-fenced M2 writeback.
    pub async fn execute_grounded_turn(
        &self,
        req: &GroundedTurnRequest<'_>,
    ) -> Result<GroundedTurnOutcome, KontinuumBridgeError> {
        if req.target_key.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "GroundedTurnRequest.target_key must be non-empty".to_owned(),
            ));
        }
        if req.task_question.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "GroundedTurnRequest.task_question must be non-empty".to_owned(),
            ));
        }
        if req.system_prompt.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "GroundedTurnRequest.system_prompt must be non-empty".to_owned(),
            ));
        }

        let route = select_difficulty_route(req.difficulty, req.trust_scope, false);
        match route {
            ExecutionRouteDecision::DeterministicM1Bypass => {
                let answer = req
                    .deterministic_m1_answer
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        KontinuumBridgeError::Protocol(
                            "DeterministicM1Bypass requires non-empty deterministic_m1_answer"
                                .to_owned(),
                        )
                    })?
                    .to_owned();
                let mut m = self.metrics.lock().map_err(|_| {
                    KontinuumBridgeError::Protocol("grounded executor mutex poisoned".to_owned())
                })?;
                m.turns_executed = m.turns_executed.saturating_add(1);
                m.m1_deterministic_bypasses = m.m1_deterministic_bypasses.saturating_add(1);
                Ok(GroundedTurnOutcome::ServedByDeterministicM1 { route, answer })
            }
            ExecutionRouteDecision::LocalVerifiedSynthesis
            | ExecutionRouteDecision::RestrictedSourceVerifiedExtraction => {
                let local_output = req
                    .local_synthesis_output
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        KontinuumBridgeError::Protocol(
                            "local synthesis route requires non-empty local_synthesis_output"
                                .to_owned(),
                        )
                    })?;
                let verdict = self.grounder.verify_and_pull_raw(
                    local_output,
                    req.fact_specs,
                    req.raw_catalog,
                    req.min_secondary_recall_ratio,
                )?;
                match verdict {
                    GroundingVerdict::Grounded { report } => {
                        let mut m = self.metrics.lock().map_err(|_| {
                            KontinuumBridgeError::Protocol(
                                "grounded executor mutex poisoned".to_owned(),
                            )
                        })?;
                        m.turns_executed = m.turns_executed.saturating_add(1);
                        m.local_grounded_accepts = m.local_grounded_accepts.saturating_add(1);
                        Ok(GroundedTurnOutcome::AcceptedLocalGrounded {
                            route,
                            local_output: local_output.to_owned(),
                            report,
                        })
                    }
                    verdict_esc @ GroundingVerdict::EscalateWithRawEvidence { .. } => {
                        let prompt = self.grounder.render_escalation_prompt(
                            local_output,
                            &verdict_esc,
                            req.task_question,
                        )?;
                        let (report, pulled_modules) = match verdict_esc {
                            GroundingVerdict::EscalateWithRawEvidence {
                                report,
                                raw_source_spans,
                                ..
                            } => (
                                report,
                                raw_source_spans
                                    .into_iter()
                                    .map(|s| s.module_id)
                                    .collect::<Vec<_>>(),
                            ),
                            GroundingVerdict::Grounded { .. } => {
                                return Err(KontinuumBridgeError::Protocol(
                                    "unexpected Grounded verdict in escalation branch".to_owned(),
                                ));
                            }
                        };
                        let (reply, usage) = self
                            .frontier
                            .consult_packet(req.system_prompt, &prompt)
                            .await?;
                        // Frontier models never self-certify M1: enforce oracle_verified = false.
                        let writeback = self
                            .coordinator
                            .writeback_advisory(&PeerAdvisoryWritebackRequest {
                                consult_epoch: req.consult_epoch,
                                finding_id: req.finding_id,
                                claim_kind: req.claim_kind,
                                target_key: req.target_key,
                                value: &reply.finding_value,
                                oracle_verified: false,
                                provider: &reply.provider,
                            })
                            .await?;
                        self.record_cloud_turn_metrics(false, &writeback)?;
                        Ok(GroundedTurnOutcome::EscalatedWithRawEvidence {
                            route,
                            report,
                            pulled_modules,
                            reply,
                            usage,
                            writeback,
                        })
                    }
                }
            }
            ExecutionRouteDecision::DirectCloudWithRawEvidence => {
                let spans = pull_direct_raw_spans(req.direct_cloud_module_ids, req.raw_catalog)?;
                let prompt = render_direct_cloud_prompt(&spans, req.task_question)?;
                let pulled_modules = spans.into_iter().map(|s| s.module_id).collect::<Vec<_>>();
                let (reply, usage) = self
                    .frontier
                    .consult_packet(req.system_prompt, &prompt)
                    .await?;
                let writeback = self
                    .coordinator
                    .writeback_advisory(&PeerAdvisoryWritebackRequest {
                        consult_epoch: req.consult_epoch,
                        finding_id: req.finding_id,
                        claim_kind: req.claim_kind,
                        target_key: req.target_key,
                        value: &reply.finding_value,
                        oracle_verified: false,
                        provider: &reply.provider,
                    })
                    .await?;
                self.record_cloud_turn_metrics(true, &writeback)?;
                Ok(GroundedTurnOutcome::DirectCloudAudited {
                    route,
                    pulled_modules,
                    reply,
                    usage,
                    writeback,
                })
            }
        }
    }

    /// Promotes an advisory finding from M2 to M1 ONLY under a verified local
    /// deterministic oracle digest via [`EpochCompactionGovernor`].
    pub async fn promote_finding_with_oracle(
        &self,
        req: &OraclePromotionRequest<'_>,
    ) -> Result<FrontierWritebackResponse, KontinuumBridgeError> {
        self.governor.promote_advisory_with_oracle(req).await
    }

    /// Records a scoped structural Org delta and triggers dynamic `R*` backbone
    /// compaction on Kontinuum when accumulated deltas reach `R*`.
    pub async fn record_structural_delta_and_compact(
        &self,
        peers: u32,
        backbone_tokens: u32,
        delta_scope_tokens: u32,
        next_backbone: &str,
    ) -> Result<CompactionOutcome, KontinuumBridgeError> {
        self.governor
            .record_delta_and_maybe_compact(peers, backbone_tokens, delta_scope_tokens, next_backbone)
            .await
    }

    /// Executes an `R*`-governed prefix-stable Org update:
    /// - When `delta_tail_count + 1 < R*`, appends ONLY `scoped_delta_payload`
    ///   via `ingest_epoch_tasks(replace_backbone: false)` so immutable
    ///   `frozen_l0_l1` COW prefix slabs stay 100% byte-identical (0-ULP
    ///   dense-causal KV hit), then renders the updated context via
    ///   `render_epoch_context`.
    /// - When `delta_tail_count + 1 >= R*`, folds deltas into `compacted_backbone`
    ///   via `compact_epoch_backbone`, advancing the authoritative epoch counter.
    pub async fn apply_delta_tail_or_compact(
        &self,
        peers: u32,
        backbone_tokens: u32,
        delta_scope_tokens: u32,
        scoped_delta_payload: &str,
        compacted_backbone: &str,
    ) -> Result<DeltaTailUpdateOutcome, KontinuumBridgeError> {
        if scoped_delta_payload.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "scoped_delta_payload must be non-empty".to_owned(),
            ));
        }
        if compacted_backbone.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "compacted_backbone must be non-empty".to_owned(),
            ));
        }
        let optimal_period = self
            .coordinator
            .optimal_epoch_period(peers, backbone_tokens, delta_scope_tokens)
            .await?
            .optimal_period;
        let before = self.coordinator.render_epoch_context().await?;
        let next_delta_count = u32::try_from(before.delta_tail_count.saturating_add(1))
            .map_err(|_| {
                KontinuumBridgeError::Protocol("delta_tail_count overflowed u32".to_owned())
            })?;

        if next_delta_count < optimal_period {
            self.coordinator
                .ingest_epoch_tasks(&EpochIngestRequest {
                    progressive_org: scoped_delta_payload,
                    ready_tasks: &[],
                    replace_backbone: false,
                })
                .await?;
            let rendered = self.coordinator.render_epoch_context().await?;
            Ok(DeltaTailUpdateOutcome::AppendedDeltaTail {
                optimal_period,
                rendered,
            })
        } else {
            let compacted = self
                .coordinator
                .compact_epoch_backbone(compacted_backbone)
                .await?;
            let rendered = self.coordinator.render_epoch_context().await?;
            Ok(DeltaTailUpdateOutcome::CompactedBackbone {
                optimal_period,
                compacted,
                rendered,
            })
        }
    }

    /// Partitions `req.target_modules` along Marlin Open EDB dependency edges
    /// into disjoint connected components and executes bounded, concurrent
    /// component-scoped Frontier audits via official `tokio::task::JoinSet`,
    /// recording exact per-request wall-clock telemetry and writing back every
    /// component's finding under Anti-LWW epoch fencing (`oracle_verified = false`).
    pub async fn execute_component_partitioned_audit(
        &self,
        req: &PartitionedAuditRequest<'_>,
    ) -> Result<PartitionedAuditOutcome, KontinuumBridgeError> {
        if req.finding_id_prefix.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "PartitionedAuditRequest.finding_id_prefix must be non-empty".to_owned(),
            ));
        }
        if req.system_prompt.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "PartitionedAuditRequest.system_prompt must be non-empty".to_owned(),
            ));
        }
        if req.component_question.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "PartitionedAuditRequest.component_question must be non-empty".to_owned(),
            ));
        }
        if req.max_parallel_wall_sla_ms == 0 {
            return Err(KontinuumBridgeError::Protocol(
                "PartitionedAuditRequest.max_parallel_wall_sla_ms must be positive".to_owned(),
            ));
        }

        let components =
            partition_modules_by_dependency_edges(req.target_modules, req.dependency_edges)?;

        // Resolve ALL immutable raw spans BEFORE spawning any concurrent request (fail closed!).
        let mut prepared: Vec<(String, Vec<String>, String, FindingId)> =
            Vec::with_capacity(components.len());
        for comp in components {
            let id_refs: Vec<&str> = comp.module_ids.iter().map(String::as_str).collect();
            let spans = pull_direct_raw_spans(&id_refs, req.raw_catalog)?;
            let prompt = render_component_audit_prompt(&comp, &spans, req.component_question)?;
            let fid = FindingId::try_new(format!(
                "{}-{}",
                req.finding_id_prefix.trim(),
                comp.component_id
            ))?;
            prepared.push((comp.component_id, comp.module_ids, prompt, fid));
        }

        let total_started = Instant::now();
        let mut join_set: JoinSet<Result<ComponentAuditCallRecord, KontinuumBridgeError>> =
            JoinSet::new();

        for (comp_id, mod_ids, prompt, fid) in prepared {
            let frontier = self.frontier.clone();
            let coordinator = self.coordinator.clone();
            let system_prompt = req.system_prompt.to_owned();
            let claim_kind = req.claim_kind.clone();
            let consult_epoch = req.consult_epoch;
            let target_key = format!("component_audit::{comp_id}");

            join_set.spawn(async move {
                let call_started = Instant::now();
                let (reply, usage) = frontier.consult_packet(&system_prompt, &prompt).await?;
                let writeback = coordinator
                    .writeback_advisory(&PeerAdvisoryWritebackRequest {
                        consult_epoch,
                        finding_id: &fid,
                        claim_kind: &claim_kind,
                        target_key: &target_key,
                        value: &reply.finding_value,
                        oracle_verified: false,
                        provider: &reply.provider,
                    })
                    .await?;
                let request_wall_ms =
                    u64::try_from(call_started.elapsed().as_millis()).map_err(|_| {
                        KontinuumBridgeError::Protocol(
                            "component request wall_ms overflowed u64".to_owned(),
                        )
                    })?;
                Ok(ComponentAuditCallRecord {
                    component_id: comp_id,
                    module_ids: mod_ids,
                    request_wall_ms,
                    usage,
                    reply,
                    writeback,
                })
            });
        }

        let mut records: Vec<ComponentAuditCallRecord> = Vec::with_capacity(join_set.len());
        while let Some(joined) = join_set.join_next().await {
            let rec = joined.map_err(|e| {
                KontinuumBridgeError::Io(format!("component audit task join failed: {e}"))
            })??;
            self.record_cloud_turn_metrics(true, &rec.writeback)?;
            records.push(rec);
        }

        let total_parallel_wall_ms =
            u64::try_from(total_started.elapsed().as_millis()).map_err(|_| {
                KontinuumBridgeError::Protocol("parallel wall_ms overflowed u64".to_owned())
            })?;
        records.sort_by(|a, b| a.component_id.cmp(&b.component_id));

        let mut sum_component_wall_ms: u64 = 0;
        let mut max_component_wall_ms: u64 = 0;
        let mut total_input_tokens: u64 = 0;
        let mut total_output_tokens: u64 = 0;
        for rec in &records {
            sum_component_wall_ms = sum_component_wall_ms.saturating_add(rec.request_wall_ms);
            if rec.request_wall_ms > max_component_wall_ms {
                max_component_wall_ms = rec.request_wall_ms;
            }
            total_input_tokens = total_input_tokens.saturating_add(rec.usage.input_tokens);
            total_output_tokens = total_output_tokens.saturating_add(rec.usage.output_tokens);
        }

        let parallel_speedup_ratio = if total_parallel_wall_ms > 0 {
            sum_component_wall_ms as f64 / total_parallel_wall_ms as f64
        } else {
            1.0
        };
        let within_wall_sla = total_parallel_wall_ms <= req.max_parallel_wall_sla_ms;

        Ok(PartitionedAuditOutcome {
            components: records,
            total_parallel_wall_ms,
            sum_component_wall_ms,
            max_component_wall_ms,
            parallel_speedup_ratio,
            within_wall_sla,
            total_input_tokens,
            total_output_tokens,
        })
    }

    fn record_cloud_turn_metrics(
        &self,
        direct_cloud: bool,
        writeback: &FrontierWritebackResponse,
    ) -> Result<(), KontinuumBridgeError> {
        let mut m = self.metrics.lock().map_err(|_| {
            KontinuumBridgeError::Protocol("grounded executor mutex poisoned".to_owned())
        })?;
        m.turns_executed = m.turns_executed.saturating_add(1);
        if direct_cloud {
            m.direct_cloud_audits = m.direct_cloud_audits.saturating_add(1);
        } else {
            m.raw_evidence_escalations = m.raw_evidence_escalations.saturating_add(1);
        }
        match writeback.tier {
            WritebackTier::M2FrontierAdvisory | WritebackTier::M1VerifiedPromoted => {
                m.writebacks_admitted = m.writebacks_admitted.saturating_add(1);
            }
            WritebackTier::RejectedStaleEpoch => {
                m.writebacks_stale_rejected = m.writebacks_stale_rejected.saturating_add(1);
            }
            WritebackTier::EpistemicConflict => {
                m.writebacks_conflict_preserved = m.writebacks_conflict_preserved.saturating_add(1);
            }
        }
        Ok(())
    }
}

fn pull_direct_raw_spans(
    module_ids: &[&str],
    raw_catalog: &[RawEvidenceSpan],
) -> Result<Vec<RawEvidenceSpan>, KontinuumBridgeError> {
    if module_ids.is_empty() {
        return Err(KontinuumBridgeError::Protocol(
            "DirectCloudWithRawEvidence requires at least one direct_cloud_module_id".to_owned(),
        ));
    }
    let mut catalog: BTreeMap<&str, &RawEvidenceSpan> = BTreeMap::new();
    for span in raw_catalog {
        if span.module_id.trim().is_empty()
            || span.source_path.trim().is_empty()
            || span.verbatim_text.trim().is_empty()
        {
            return Err(KontinuumBridgeError::Protocol(
                "RawEvidenceSpan fields must all be non-empty".to_owned(),
            ));
        }
        if catalog.insert(span.module_id.as_str(), span).is_some() {
            return Err(KontinuumBridgeError::Protocol(format!(
                "duplicate RawEvidenceSpan for module '{}'",
                span.module_id
            )));
        }
    }

    let mut unique_ids: BTreeSet<&str> = BTreeSet::new();
    for &raw_id in module_ids {
        let trimmed = raw_id.trim();
        if trimmed.is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "direct_cloud_module_ids must not contain empty entries".to_owned(),
            ));
        }
        unique_ids.insert(trimmed);
    }

    let mut out = Vec::with_capacity(unique_ids.len());
    for module_id in unique_ids {
        let span = catalog.get(module_id).ok_or_else(|| {
            KontinuumBridgeError::Protocol(format!(
                "immutable raw evidence span missing for direct cloud module '{module_id}'"
            ))
        })?;
        out.push((*span).clone());
    }
    Ok(out)
}

fn render_direct_cloud_prompt(
    spans: &[RawEvidenceSpan],
    task_question: &str,
) -> Result<String, KontinuumBridgeError> {
    if spans.is_empty() {
        return Err(KontinuumBridgeError::Protocol(
            "render_direct_cloud_prompt requires non-empty spans".to_owned(),
        ));
    }
    if task_question.trim().is_empty() {
        return Err(KontinuumBridgeError::Protocol(
            "task_question must be non-empty".to_owned(),
        ));
    }
    let mut out = String::from("DIRECT_CLOUD_AUTHORITATIVE_RAW_EVIDENCE_SPANS:\n");
    for span in spans {
        out.push_str("--- MODULE: ");
        out.push_str(&span.module_id);
        out.push_str(" (SOURCE: ");
        out.push_str(&span.source_path);
        out.push_str(") ---\n");
        out.push_str(span.verbatim_text.trim());
        out.push('\n');
    }
    out.push_str("TASK_QUESTION: ");
    out.push_str(task_question.trim());
    Ok(out)
}
