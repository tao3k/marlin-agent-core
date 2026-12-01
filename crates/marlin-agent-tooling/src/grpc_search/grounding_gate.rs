// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Difficulty-aware execution routing, deterministic verbatim critical-fact
//! grounding with raw-evidence pull-through, and Arm 2-centric break-even
//! campaign disposition evaluation.
//!
//! Designed strictly fail-closed (zero silent fallback coercions or `.unwrap_or*`):
//! - Deterministic metadata/AST lookups bypass neural inference completely
//!   ([`ExecutionRouteDecision::DeterministicM1Bypass`]).
//! - Local neural summaries are verified against immutable verbatim source spans
//!   via [`VerbatimEvidenceGrounder::verify_and_pull_raw`]; any missing critical
//!   fact or secondary recall deficit triggers [`GroundingVerdict::EscalateWithRawEvidence`]
//!   carrying exact verbatim source spans so Cloud escalation is never trapped
//!   inside a lossy local summary.
//! - [`evaluate_campaign_disposition`] anchors cost, latency, local compute share,
//!   and break-even shadow `\$/GPU-hr` directly against the Arm 2 frozen-context
//!   cloud baseline and emits benchmark-scoped defect wording.

use std::collections::{BTreeMap, BTreeSet};

use super::kontinuum_bridge::KontinuumBridgeError;

const MS_PER_HOUR: f64 = 3_600_000.0;

/// Coarse difficulty tier driving whether a task bypasses neural models, runs
/// locally with verbatim verification, or escalates directly to Cloud with raw
/// source evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskDifficultyClass {
    /// Deterministic metadata, symbol-table, or verbatim field retrieval that
    /// needs zero neural judgment.
    VerbatimMetadataLookup,
    /// Semantic synthesis over a shared frozen context that can run locally
    /// when guarded by deterministic critical-fact grounding.
    LocalSemanticSynthesis,
    /// High-stakes cross-module defect audit requiring raw source evidence.
    CrossModuleDeepAudit,
}

/// Explicit trust scope assigned to a local model variant after campaign
/// evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalModelTrustScope {
    /// Eligible for local synthesis within a verified task/latency/cost envelope
    /// when paired with deterministic critical-fact grounding.
    FullCandidateSynthesis,
    /// Restricted to source-verified candidate extraction only; never allowed
    /// to autonomously decide which facts may be dropped.
    SourceVerifiedExtractionOnly,
    /// Full execution path rejected; never route synthesis locally.
    Rejected,
}

/// Authoritative difficulty-aware route decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionRouteDecision {
    /// Serve directly from deterministic M1 / AST / Org source tables with zero
    /// GPU or cloud token spend.
    DeterministicM1Bypass,
    /// Execute local semantic synthesis, then verify via
    /// [`VerbatimEvidenceGrounder`].
    LocalVerifiedSynthesis,
    /// Restrict local model strictly to source-verified candidate extraction;
    /// callers must verify every candidate against raw source and never allow
    /// autonomous fact pruning.
    RestrictedSourceVerifiedExtraction,
    /// Escalate directly to Frontier/Cloud carrying immutable raw source spans.
    DirectCloudWithRawEvidence,
}

/// Deterministic 3-tier difficulty router enforcing model trust boundaries and
/// raw-evidence escalation whenever an unresolved critical-fact gap exists.
#[must_use]
pub fn select_difficulty_route(
    difficulty: TaskDifficultyClass,
    trust_scope: LocalModelTrustScope,
    has_unresolved_critical_gap: bool,
) -> ExecutionRouteDecision {
    match difficulty {
        TaskDifficultyClass::VerbatimMetadataLookup => {
            ExecutionRouteDecision::DeterministicM1Bypass
        }
        TaskDifficultyClass::CrossModuleDeepAudit => {
            ExecutionRouteDecision::DirectCloudWithRawEvidence
        }
        TaskDifficultyClass::LocalSemanticSynthesis => {
            if has_unresolved_critical_gap {
                return ExecutionRouteDecision::DirectCloudWithRawEvidence;
            }
            match trust_scope {
                LocalModelTrustScope::FullCandidateSynthesis => {
                    ExecutionRouteDecision::LocalVerifiedSynthesis
                }
                LocalModelTrustScope::SourceVerifiedExtractionOnly => {
                    ExecutionRouteDecision::RestrictedSourceVerifiedExtraction
                }
                LocalModelTrustScope::Rejected => {
                    ExecutionRouteDecision::DirectCloudWithRawEvidence
                }
            }
        }
    }
}

/// Single deterministic fact expectation grounded to a concrete source module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactCheckSpec {
    pub key: String,
    pub expected_value: String,
    pub module_id: String,
    pub is_critical: bool,
}

impl FactCheckSpec {
    pub fn try_new(
        key: impl Into<String>,
        expected_value: impl Into<String>,
        module_id: impl Into<String>,
        is_critical: bool,
    ) -> Result<Self, KontinuumBridgeError> {
        let key = key.into();
        let expected_value = expected_value.into();
        let module_id = module_id.into();
        if key.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "FactCheckSpec.key must be non-empty".to_owned(),
            ));
        }
        if expected_value.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "FactCheckSpec.expected_value must be non-empty".to_owned(),
            ));
        }
        if module_id.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "FactCheckSpec.module_id must be non-empty".to_owned(),
            ));
        }
        Ok(Self {
            key,
            expected_value,
            module_id,
            is_critical,
        })
    }
}

/// Immutable verbatim evidence span pulled from authoritative source storage
/// whenever a local summary omits or distorts a grounded fact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawEvidenceSpan {
    pub module_id: String,
    pub source_path: String,
    pub verbatim_text: String,
}

impl RawEvidenceSpan {
    pub fn try_new(
        module_id: impl Into<String>,
        source_path: impl Into<String>,
        verbatim_text: impl Into<String>,
    ) -> Result<Self, KontinuumBridgeError> {
        let module_id = module_id.into();
        let source_path = source_path.into();
        let verbatim_text = verbatim_text.into();
        if module_id.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "RawEvidenceSpan.module_id must be non-empty".to_owned(),
            ));
        }
        if source_path.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "RawEvidenceSpan.source_path must be non-empty".to_owned(),
            ));
        }
        if verbatim_text.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "RawEvidenceSpan.verbatim_text must be non-empty".to_owned(),
            ));
        }
        Ok(Self {
            module_id,
            source_path,
            verbatim_text,
        })
    }
}

/// Deterministic grounding report separating critical facts (`100%` required)
/// from secondary facts (explicit caller-supplied threshold).
#[derive(Clone, Debug, PartialEq)]
pub struct GroundingReport {
    pub critical_total: usize,
    pub critical_matched: usize,
    pub missing_critical_keys: Vec<String>,
    pub missing_critical_modules: Vec<String>,
    pub secondary_total: usize,
    pub secondary_matched: usize,
    pub missing_secondary_keys: Vec<String>,
    pub missing_secondary_modules: Vec<String>,
    pub secondary_recall_ratio: f64,
}

/// Result of verifying a local summary against expected facts and immutable
/// raw source spans.
#[derive(Clone, Debug, PartialEq)]
pub enum GroundingVerdict {
    /// All critical facts matched verbatim and secondary recall met the policy
    /// floor.
    Grounded { report: GroundingReport },
    /// Missing/altered critical fact or secondary recall deficit detected.
    /// Carries exact verbatim raw source spans for every affected module so
    /// Cloud escalation can audit primary evidence directly.
    EscalateWithRawEvidence {
        report: GroundingReport,
        raw_source_spans: Vec<RawEvidenceSpan>,
        reason: String,
    },
}

/// Deterministic verifier guarding local synthesis outputs against silent fact
/// omission or alteration, backed by immutable raw-evidence pull-through.
#[derive(Clone, Debug, Default)]
pub struct VerbatimEvidenceGrounder;

impl VerbatimEvidenceGrounder {
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// Verifies `local_output` against `specs` and pulls verbatim
    /// [`RawEvidenceSpan`]s from `raw_catalog` for every module with a missing
    /// fact whenever escalation is required.
    ///
    /// Fails closed if `specs` is empty, `min_secondary_recall_ratio` is not
    /// in `[0.0, 1.0]`, any spec/span has empty fields, `raw_catalog` contains
    /// duplicate module IDs, or an affected module lacks a raw source span in
    /// `raw_catalog`.
    pub fn verify_and_pull_raw(
        &self,
        local_output: &str,
        specs: &[FactCheckSpec],
        raw_catalog: &[RawEvidenceSpan],
        min_secondary_recall_ratio: f64,
    ) -> Result<GroundingVerdict, KontinuumBridgeError> {
        if specs.is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "verify_and_pull_raw requires at least one FactCheckSpec".to_owned(),
            ));
        }
        if !min_secondary_recall_ratio.is_finite()
            || !(0.0..=1.0).contains(&min_secondary_recall_ratio)
        {
            return Err(KontinuumBridgeError::Protocol(format!(
                "min_secondary_recall_ratio must be finite in [0.0, 1.0], got {min_secondary_recall_ratio}"
            )));
        }

        let mut catalog_by_module: BTreeMap<&str, &RawEvidenceSpan> = BTreeMap::new();
        for span in raw_catalog {
            if span.module_id.trim().is_empty()
                || span.source_path.trim().is_empty()
                || span.verbatim_text.trim().is_empty()
            {
                return Err(KontinuumBridgeError::Protocol(
                    "RawEvidenceSpan fields must all be non-empty".to_owned(),
                ));
            }
            if catalog_by_module
                .insert(span.module_id.as_str(), span)
                .is_some()
            {
                return Err(KontinuumBridgeError::Protocol(format!(
                    "duplicate RawEvidenceSpan for module '{}'",
                    span.module_id
                )));
            }
        }

        let mut critical_total: usize = 0;
        let mut critical_matched: usize = 0;
        let mut missing_critical_keys: Vec<String> = Vec::new();
        let mut missing_critical_module_set: BTreeSet<String> = BTreeSet::new();

        let mut secondary_total: usize = 0;
        let mut secondary_matched: usize = 0;
        let mut missing_secondary_keys: Vec<String> = Vec::new();
        let mut missing_secondary_module_set: BTreeSet<String> = BTreeSet::new();

        for spec in specs {
            if spec.key.trim().is_empty()
                || spec.expected_value.trim().is_empty()
                || spec.module_id.trim().is_empty()
            {
                return Err(KontinuumBridgeError::Protocol(
                    "FactCheckSpec fields must all be non-empty".to_owned(),
                ));
            }
            let matched = local_output.contains(spec.expected_value.as_str());
            if spec.is_critical {
                critical_total = critical_total.saturating_add(1);
                if matched {
                    critical_matched = critical_matched.saturating_add(1);
                } else {
                    missing_critical_keys.push(spec.key.clone());
                    missing_critical_module_set.insert(spec.module_id.clone());
                }
            } else {
                secondary_total = secondary_total.saturating_add(1);
                if matched {
                    secondary_matched = secondary_matched.saturating_add(1);
                } else {
                    missing_secondary_keys.push(spec.key.clone());
                    missing_secondary_module_set.insert(spec.module_id.clone());
                }
            }
        }

        let secondary_recall_ratio = if secondary_total == 0 {
            1.0
        } else {
            secondary_matched as f64 / secondary_total as f64
        };

        let missing_critical_modules: Vec<String> =
            missing_critical_module_set.iter().cloned().collect();
        let missing_secondary_modules: Vec<String> =
            missing_secondary_module_set.iter().cloned().collect();

        let report = GroundingReport {
            critical_total,
            critical_matched,
            missing_critical_keys,
            missing_critical_modules,
            secondary_total,
            secondary_matched,
            missing_secondary_keys,
            missing_secondary_modules,
            secondary_recall_ratio,
        };

        let missing_critical_count = report.critical_total - report.critical_matched;
        let secondary_below_floor = report.secondary_recall_ratio < min_secondary_recall_ratio;

        if missing_critical_count == 0 && !secondary_below_floor {
            return Ok(GroundingVerdict::Grounded { report });
        }

        // Pull verbatim raw evidence for EVERY affected module (critical + missing secondary)
        // so Cloud is never blind to omitted facts. Fail closed if any affected module is
        // missing from immutable source storage.
        let mut pull_modules: BTreeSet<&str> = BTreeSet::new();
        for m in &report.missing_critical_modules {
            pull_modules.insert(m.as_str());
        }
        for m in &report.missing_secondary_modules {
            pull_modules.insert(m.as_str());
        }

        let mut raw_source_spans: Vec<RawEvidenceSpan> = Vec::with_capacity(pull_modules.len());
        for module_id in pull_modules {
            let span = catalog_by_module.get(module_id).ok_or_else(|| {
                KontinuumBridgeError::Protocol(format!(
                    "immutable raw evidence span missing for escalated module '{module_id}'"
                ))
            })?;
            raw_source_spans.push((*span).clone());
        }

        let mut reasons: Vec<String> = Vec::new();
        if missing_critical_count > 0 {
            reasons.push(format!(
                "missing {missing_critical_count}/{} critical facts ({})",
                report.critical_total,
                report.missing_critical_keys.join(", ")
            ));
        }
        if secondary_below_floor {
            reasons.push(format!(
                "secondary recall {:.1}% below policy floor {:.1}%",
                report.secondary_recall_ratio * 100.0,
                min_secondary_recall_ratio * 100.0
            ));
        }

        Ok(GroundingVerdict::EscalateWithRawEvidence {
            report,
            raw_source_spans,
            reason: reasons.join("; "),
        })
    }

    /// Renders a deterministic Cloud escalation prompt that attaches immutable
    /// verbatim `RAW_EVIDENCE_SPANS` alongside the incomplete local summary.
    /// Fails closed if `verdict` is not [`GroundingVerdict::EscalateWithRawEvidence`]
    /// or if `task_question` is empty.
    pub fn render_escalation_prompt(
        &self,
        local_summary: &str,
        verdict: &GroundingVerdict,
        task_question: &str,
    ) -> Result<String, KontinuumBridgeError> {
        if task_question.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "task_question must be non-empty".to_owned(),
            ));
        }
        let (reason, spans) = match verdict {
            GroundingVerdict::EscalateWithRawEvidence {
                reason,
                raw_source_spans,
                ..
            } => (reason, raw_source_spans),
            GroundingVerdict::Grounded { .. } => {
                return Err(KontinuumBridgeError::Protocol(
                    "render_escalation_prompt requires GroundingVerdict::EscalateWithRawEvidence"
                        .to_owned(),
                ));
            }
        };
        if spans.is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "escalation verdict must carry at least one RawEvidenceSpan".to_owned(),
            ));
        }

        let mut rendered = String::new();
        rendered.push_str("ESCALATION_REASON: ");
        rendered.push_str(reason);
        rendered.push_str("\nLOCAL_SUMMARY_UNVERIFIED:\n");
        rendered.push_str(local_summary.trim());
        rendered.push_str("\nAUTHORITATIVE_RAW_EVIDENCE_SPANS:\n");
        for span in spans {
            rendered.push_str("--- MODULE: ");
            rendered.push_str(&span.module_id);
            rendered.push_str(" (SOURCE: ");
            rendered.push_str(&span.source_path);
            rendered.push_str(") ---\n");
            rendered.push_str(span.verbatim_text.trim());
            rendered.push('\n');
        }
        rendered.push_str("TASK_QUESTION: ");
        rendered.push_str(task_question.trim());
        Ok(rendered)
    }
}

/// Caller-supplied campaign comparison input anchored directly to **Arm 2**
/// (Frozen Org All-Cloud baseline).
#[derive(Clone, Debug, PartialEq)]
pub struct Arm2ComparisonInput {
    pub model_version: String,
    pub task_class: String,
    pub arm2_api_usd: f64,
    pub arm2_wall_ms: f64,
    pub candidate_api_usd: f64,
    pub candidate_local_gpu_ms: f64,
    pub candidate_wall_ms: f64,
    pub assumed_shadow_usd_per_gpu_hr: f64,
    pub critical_facts_matched: usize,
    pub critical_facts_total: usize,
    pub secondary_facts_matched: usize,
    pub secondary_facts_total: usize,
    pub benchmark_defects_detected: usize,
    pub benchmark_defects_total: usize,
    pub benchmark_decoys_falsely_flagged: usize,
    pub benchmark_decoys_total: usize,
    pub raw_evidence_pull_through_enabled: bool,
}

/// Explicit, zero-hardcoding policy envelope for campaign admission.
#[derive(Clone, Debug, PartialEq)]
pub struct CampaignEnvelopePolicy {
    pub min_secondary_recall_ratio: f64,
    pub max_wall_delta_ms_vs_arm2: f64,
    pub require_zero_missed_critical_facts: bool,
    pub require_raw_evidence_pull_through: bool,
    pub require_all_benchmark_defects_detected: bool,
    pub max_benchmark_decoy_false_positives: usize,
}

impl CampaignEnvelopePolicy {
    pub fn validate(&self) -> Result<(), KontinuumBridgeError> {
        if !self.min_secondary_recall_ratio.is_finite()
            || !(0.0..=1.0).contains(&self.min_secondary_recall_ratio)
        {
            return Err(KontinuumBridgeError::Protocol(format!(
                "min_secondary_recall_ratio must be finite in [0.0, 1.0], got {}",
                self.min_secondary_recall_ratio
            )));
        }
        if !self.max_wall_delta_ms_vs_arm2.is_finite() {
            return Err(KontinuumBridgeError::Protocol(format!(
                "max_wall_delta_ms_vs_arm2 must be finite, got {}",
                self.max_wall_delta_ms_vs_arm2
            )));
        }
        Ok(())
    }
}

/// Exact Arm 2-anchored economics, latency, quality, and break-even metrics.
#[derive(Clone, Debug, PartialEq)]
pub struct Arm2ComparisonMetrics {
    pub local_compute_usd: f64,
    pub candidate_total_usd: f64,
    pub cost_delta_pct_vs_arm2: f64,
    pub cost_ratio_arm2_over_candidate: Option<f64>,
    pub local_cost_share_pct: f64,
    pub wall_delta_ms_vs_arm2: f64,
    pub wall_delta_pct_vs_arm2: f64,
    pub breakeven_usd_per_gpu_hr: Option<f64>,
    pub critical_recall_ratio: f64,
    pub secondary_recall_ratio: f64,
    pub decoy_false_positive_ratio: Option<f64>,
    pub benchmark_defect_summary: String,
}

/// Explicit campaign governance disposition.
#[derive(Clone, Debug, PartialEq)]
pub enum CampaignDisposition {
    /// Reject full execution path due to quality/grounding gate failure.
    RejectFullPath {
        restricted_scope: String,
        reasons: Vec<String>,
    },
    /// Quality passed, but Arm 2 (Frozen Org Cloud) dominates on cost or latency
    /// at the configured shadow GPU-hour rate and latency budget.
    PreferCloudArm2 { reasons: Vec<String> },
    /// Candidate admitted conditionally strictly within the verified envelope.
    ConditionalAdopt {
        task_class: String,
        model_version: String,
        max_breakeven_usd_per_gpu_hr: Option<f64>,
        conditions: Vec<String>,
    },
}

/// Combined Arm 2 metrics and governance disposition.
#[derive(Clone, Debug, PartialEq)]
pub struct CampaignEvaluationResult {
    pub metrics: Arm2ComparisonMetrics,
    pub disposition: CampaignDisposition,
}

fn validate_finite_non_negative(name: &str, v: f64) -> Result<(), KontinuumBridgeError> {
    if !v.is_finite() || v < 0.0 {
        return Err(KontinuumBridgeError::Protocol(format!(
            "{name} must be finite and >= 0.0, got {v}"
        )));
    }
    Ok(())
}

fn validate_finite_positive(name: &str, v: f64) -> Result<(), KontinuumBridgeError> {
    if !v.is_finite() || v <= 0.0 {
        return Err(KontinuumBridgeError::Protocol(format!(
            "{name} must be finite and > 0.0, got {v}"
        )));
    }
    Ok(())
}

/// Evaluates a candidate hybrid execution arm strictly against **Arm 2**
/// (Frozen Org All-Cloud baseline) and returns exact break-even GPU-hour rate,
/// local compute share, latency delta, benchmark-scoped defect summary, and
/// fail-closed campaign disposition.
pub fn evaluate_campaign_disposition(
    input: &Arm2ComparisonInput,
    policy: &CampaignEnvelopePolicy,
) -> Result<CampaignEvaluationResult, KontinuumBridgeError> {
    policy.validate()?;

    if input.model_version.trim().is_empty() {
        return Err(KontinuumBridgeError::Protocol(
            "model_version must be non-empty".to_owned(),
        ));
    }
    if input.task_class.trim().is_empty() {
        return Err(KontinuumBridgeError::Protocol(
            "task_class must be non-empty".to_owned(),
        ));
    }
    validate_finite_positive("arm2_api_usd", input.arm2_api_usd)?;
    validate_finite_positive("arm2_wall_ms", input.arm2_wall_ms)?;
    validate_finite_non_negative("candidate_api_usd", input.candidate_api_usd)?;
    validate_finite_non_negative("candidate_local_gpu_ms", input.candidate_local_gpu_ms)?;
    validate_finite_positive("candidate_wall_ms", input.candidate_wall_ms)?;
    validate_finite_non_negative(
        "assumed_shadow_usd_per_gpu_hr",
        input.assumed_shadow_usd_per_gpu_hr,
    )?;

    if input.critical_facts_total == 0 {
        return Err(KontinuumBridgeError::Protocol(
            "critical_facts_total must be > 0".to_owned(),
        ));
    }
    if input.critical_facts_matched > input.critical_facts_total {
        return Err(KontinuumBridgeError::Protocol(
            "critical_facts_matched cannot exceed critical_facts_total".to_owned(),
        ));
    }
    if input.secondary_facts_matched > input.secondary_facts_total {
        return Err(KontinuumBridgeError::Protocol(
            "secondary_facts_matched cannot exceed secondary_facts_total".to_owned(),
        ));
    }
    if input.benchmark_defects_detected > input.benchmark_defects_total {
        return Err(KontinuumBridgeError::Protocol(
            "benchmark_defects_detected cannot exceed benchmark_defects_total".to_owned(),
        ));
    }
    if input.benchmark_decoys_falsely_flagged > input.benchmark_decoys_total {
        return Err(KontinuumBridgeError::Protocol(
            "benchmark_decoys_falsely_flagged cannot exceed benchmark_decoys_total".to_owned(),
        ));
    }

    let local_gpu_hours = input.candidate_local_gpu_ms / MS_PER_HOUR;
    let local_compute_usd = local_gpu_hours * input.assumed_shadow_usd_per_gpu_hr;
    let candidate_total_usd = input.candidate_api_usd + local_compute_usd;
    let cost_delta_pct_vs_arm2 =
        ((candidate_total_usd - input.arm2_api_usd) / input.arm2_api_usd) * 100.0;
    let cost_ratio_arm2_over_candidate = if candidate_total_usd > 0.0 {
        Some(input.arm2_api_usd / candidate_total_usd)
    } else {
        None
    };
    let local_cost_share_pct = if candidate_total_usd > 0.0 {
        (local_compute_usd / candidate_total_usd) * 100.0
    } else {
        0.0
    };
    let wall_delta_ms_vs_arm2 = input.candidate_wall_ms - input.arm2_wall_ms;
    let wall_delta_pct_vs_arm2 = (wall_delta_ms_vs_arm2 / input.arm2_wall_ms) * 100.0;
    let breakeven_usd_per_gpu_hr = if local_gpu_hours > 0.0 {
        Some((input.arm2_api_usd - input.candidate_api_usd) / local_gpu_hours)
    } else {
        None
    };

    let critical_recall_ratio =
        input.critical_facts_matched as f64 / input.critical_facts_total as f64;
    let secondary_recall_ratio = if input.secondary_facts_total == 0 {
        1.0
    } else {
        input.secondary_facts_matched as f64 / input.secondary_facts_total as f64
    };
    let missed_defects = input.benchmark_defects_total - input.benchmark_defects_detected;
    let decoy_false_positive_ratio = if input.benchmark_decoys_total == 0 {
        None
    } else {
        Some(input.benchmark_decoys_falsely_flagged as f64 / input.benchmark_decoys_total as f64)
    };
    let benchmark_defect_summary = if input.benchmark_decoys_total == 0 {
        format!(
            "{}/{} detected ({missed_defects} missed in benchmark suite; does not generalize to universal FN rate)",
            input.benchmark_defects_detected, input.benchmark_defects_total
        )
    } else {
        format!(
            "{}/{} defects detected ({missed_defects} missed), {}/{} red-herring decoys falsely flagged in benchmark suite; does not generalize to universal FN/FP rates",
            input.benchmark_defects_detected,
            input.benchmark_defects_total,
            input.benchmark_decoys_falsely_flagged,
            input.benchmark_decoys_total
        )
    };

    let metrics = Arm2ComparisonMetrics {
        local_compute_usd,
        candidate_total_usd,
        cost_delta_pct_vs_arm2,
        cost_ratio_arm2_over_candidate,
        local_cost_share_pct,
        wall_delta_ms_vs_arm2,
        wall_delta_pct_vs_arm2,
        breakeven_usd_per_gpu_hr,
        critical_recall_ratio,
        secondary_recall_ratio,
        decoy_false_positive_ratio,
        benchmark_defect_summary,
    };

    // 1. Non-negotiable Quality & Grounding Gates (checked BEFORE economics!)
    let mut quality_failures: Vec<String> = Vec::new();
    let missed_critical = input.critical_facts_total - input.critical_facts_matched;
    if policy.require_zero_missed_critical_facts && missed_critical > 0 {
        quality_failures.push(format!(
            "missed {missed_critical}/{} critical facts (100% critical recall required)",
            input.critical_facts_total
        ));
    }
    if secondary_recall_ratio < policy.min_secondary_recall_ratio {
        quality_failures.push(format!(
            "secondary recall {:.2}% below policy threshold {:.2}%",
            secondary_recall_ratio * 100.0,
            policy.min_secondary_recall_ratio * 100.0
        ));
    }
    if policy.require_all_benchmark_defects_detected && missed_defects > 0 {
        quality_failures.push(format!(
            "missed {missed_defects}/{} planted defects in benchmark suite",
            input.benchmark_defects_total
        ));
    }
    if input.benchmark_decoys_falsely_flagged > policy.max_benchmark_decoy_false_positives {
        quality_failures.push(format!(
            "falsely flagged {}/{} clean red-herring decoys in benchmark suite (max allowed {})",
            input.benchmark_decoys_falsely_flagged,
            input.benchmark_decoys_total,
            policy.max_benchmark_decoy_false_positives
        ));
    }
    if policy.require_raw_evidence_pull_through && !input.raw_evidence_pull_through_enabled {
        quality_failures.push(
            "raw-evidence pull-through disabled; cloud escalation would be trapped in lossy local summary"
                .to_owned(),
        );
    }

    if !quality_failures.is_empty() {
        return Ok(CampaignEvaluationResult {
            metrics,
            disposition: CampaignDisposition::RejectFullPath {
                restricted_scope: "source-verified candidate extraction only; never allowed to autonomously drop facts"
                    .to_owned(),
                reasons: quality_failures,
            },
        });
    }

    // 2. Arm 2-Centric Economics & Latency Envelope Gates
    let mut envelope_failures: Vec<String> = Vec::new();
    if candidate_total_usd > input.arm2_api_usd {
        match breakeven_usd_per_gpu_hr {
            Some(be) => envelope_failures.push(format!(
                "total cost ${candidate_total_usd:.6} exceeds Arm 2 ${:.6} at assumed shadow rate ${:.2}/GPU-hr (break-even vs Arm 2 is ${be:.3}/GPU-hr)",
                input.arm2_api_usd, input.assumed_shadow_usd_per_gpu_hr
            )),
            None => envelope_failures.push(format!(
                "total cost ${candidate_total_usd:.6} exceeds Arm 2 ${:.6} with zero local GPU compute",
                input.arm2_api_usd
            )),
        }
    }
    if wall_delta_ms_vs_arm2 > policy.max_wall_delta_ms_vs_arm2 {
        envelope_failures.push(format!(
            "wall-clock delta {wall_delta_ms_vs_arm2:+.1} ms vs Arm 2 exceeds latency budget {:+.1} ms",
            policy.max_wall_delta_ms_vs_arm2
        ));
    }

    if !envelope_failures.is_empty() {
        return Ok(CampaignEvaluationResult {
            metrics,
            disposition: CampaignDisposition::PreferCloudArm2 {
                reasons: envelope_failures,
            },
        });
    }

    let mut conditions = vec![
        format!("task_class={}", input.task_class),
        format!("model_version={}", input.model_version),
        format!(
            "critical_facts={}/{} (100% verbatim grounded)",
            input.critical_facts_matched, input.critical_facts_total
        ),
        "raw_evidence_pull_through=enabled".to_owned(),
        format!(
            "wall_delta_ms_vs_arm2={wall_delta_ms_vs_arm2:+.1}ms <= budget {:+.1}ms",
            policy.max_wall_delta_ms_vs_arm2
        ),
    ];
    if let Some(be) = breakeven_usd_per_gpu_hr {
        conditions.push(format!(
            "shadow_gpu_rate=${:.2}/GPU-hr <= breakeven ${be:.3}/GPU-hr vs Arm 2",
            input.assumed_shadow_usd_per_gpu_hr
        ));
    }
    if input.benchmark_decoys_total > 0 {
        conditions.push(format!(
            "benchmark_decoy_fp={}/{} <= max {}",
            input.benchmark_decoys_falsely_flagged,
            input.benchmark_decoys_total,
            policy.max_benchmark_decoy_false_positives
        ));
    }

    Ok(CampaignEvaluationResult {
        metrics,
        disposition: CampaignDisposition::ConditionalAdopt {
            task_class: input.task_class.clone(),
            model_version: input.model_version.clone(),
            max_breakeven_usd_per_gpu_hr: breakeven_usd_per_gpu_hr,
            conditions,
        },
    })
}
