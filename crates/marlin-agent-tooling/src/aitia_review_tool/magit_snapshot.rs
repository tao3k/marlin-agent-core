// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Read-only Magit human-disposition snapshot projected from Aitia `StepReview` JSON.

use serde_json::Value;

/// One typed diff finding projected for Marlin's Magit human disposition panel.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AitiaMagitFinding {
    pub id: String,
    pub file: String,
    pub line: usize,
    pub rule: String,
    pub hallucination_class: String,
    pub detail: String,
}

/// Summary of one machine-executed Quint or Lean 4 ephemeral overlay projected
/// for Marlin's Magit workbench.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AitiaMagitOverlaySummary {
    pub model_id: String,
    pub formal_kind: String,
    pub machine_executed: bool,
    pub passed: bool,
    pub countermodel_verified: bool,
    pub itf_counterexample_captured: bool,
    pub itf_step_count: usize,
    pub itf_trace_digest: Option<String>,
    pub shadow_import_only_counterexample: bool,
    pub stored_in_sidecar_vault: bool,
    pub resolver_digest: String,
    pub archived_overlay_path: Option<String>,
    pub archived_receipt_path: Option<String>,
}

/// Typed read-only human-disposition snapshot projected from `StepReview` JSON
/// for Marlin's `ui-magit` / `marlin-agent-app-server` review workbench.
///
/// Strictly enforces `action_authorized == false`: the UI displays verified
/// evidence and competing hypotheses, while explicit human confirmation gates
/// any subsequent sidecar commit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AitiaMagitReviewSnapshot {
    pub target_repo: String,
    pub base_ref: String,
    pub context_digest: String,
    pub diff_decision: String,
    pub core_floor_preserved: bool,
    pub shared_prefix_cas_hit: bool,
    pub ascent_choice_status: String,
    pub world_count: usize,
    pub surviving_branch: Option<String>,
    pub open_obligations: Vec<String>,
    pub findings: Vec<AitiaMagitFinding>,
    pub quint_overlay: Option<AitiaMagitOverlaySummary>,
    pub lean_overlay: Option<AitiaMagitOverlaySummary>,
    pub recommended_formal_models: Vec<String>,
    pub confirmed_repro_witnesses: Vec<String>,
    pub unconfirmed_repro_witnesses: Vec<String>,
    pub failed_repro_patches: Vec<String>,
    pub g2_dirty_repro_patches: Vec<String>,
    pub de_activation_mode: Option<String>,
    pub de_enabled_modules: Vec<String>,
    pub de_required_asp_lenses: Vec<String>,
    pub de_adversarial_obligations: Vec<String>,
    pub dynamic_dag_admitted: Option<bool>,
    pub dynamic_dag_waves: usize,
    pub nono_kernel_confined_probes: usize,
    pub trace_conformance_verified: usize,
    pub trace_state_transitions_verified: usize,
    pub degenerate_constant_traces_rejected: usize,
    pub itf_value_aligned_probes: usize,
    pub itf_value_divergent_probes_rejected: usize,
    pub func_sec_at_1_verified_witnesses: usize,
    pub failed_functional_oracles: usize,
    pub race_detector_verified_witnesses: usize,
    pub race_detected_on_base_count: usize,
    pub candidate_patch_diffs: Vec<(String, String)>,
    pub human_disposition_required: bool,
    pub action_authorized: bool,
}

impl AitiaMagitReviewSnapshot {
    /// Project a raw `StepReview` JSON envelope into a typed Magit review panel
    /// snapshot, failing closed unless `actionAuthorized == false`.
    pub fn from_review_response(resp: &Value) -> Result<Self, String> {
        if resp.get("actionAuthorized").and_then(Value::as_bool) != Some(false) {
            return Err(
                "fail-closed Magit projection: StepReview response must certify actionAuthorized=false"
                    .to_owned(),
            );
        }
        let sp = &resp["sharedPrefix"];
        let target_repo = sp["targetRepo"]
            .as_str()
            .unwrap_or("external-repo")
            .to_owned();
        let base_ref = sp["baseRef"].as_str().unwrap_or("HEAD").to_owned();
        let context_digest = sp["contextDigest"].as_str().unwrap_or("").to_owned();
        let diff_decision = sp["diffDecision"].as_str().unwrap_or("REFUSE").to_owned();
        let core_floor_preserved = sp["coreFloorPreserved"].as_bool().unwrap_or(false);
        let shared_prefix_cas_hit = sp["sharedPrefixCasHit"].as_bool().unwrap_or(false);

        let sol = &resp["ascentChoiceSolution"];
        let ascent_choice_status = sol["choiceStatus"]
            .as_str()
            .unwrap_or("unsatisfiable")
            .to_owned();
        let world_count = json_u64_to_usize(&sol["worldCount"]);
        let surviving_branch = sol["worlds"]
            .as_array()
            .and_then(|arr| {
                (arr.len() == 1)
                    .then(|| arr[0]["reviewBranch"].as_str())
                    .flatten()
            })
            .map(str::to_owned);

        let open_obligations = resp["openObligations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let findings = match resp["diffFindings"].as_array() {
            Some(arr) => arr
                .iter()
                .map(|f| AitiaMagitFinding {
                    id: f["id"].as_str().unwrap_or("").to_owned(),
                    file: f["file"].as_str().unwrap_or("").to_owned(),
                    line: json_u64_to_usize(&f["line"]),
                    rule: f["rule"].as_str().unwrap_or("").to_owned(),
                    hallucination_class: f["hallucinationClass"].as_str().unwrap_or("").to_owned(),
                    detail: f["detail"].as_str().unwrap_or("").to_owned(),
                })
                .collect(),
            None => Vec::new(),
        };

        let recommended_formal_models = resp["recommendedFormalModels"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| m["modelId"].as_str())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let quint_overlay = resp
            .get("formalOverlayExecution")
            .filter(|v| v.is_object())
            .map(|v| parse_overlay_summary(v, "quint"));
        let lean_overlay = resp
            .get("leanOverlayExecution")
            .filter(|v| v.is_object())
            .map(|v| parse_overlay_summary(v, "lean4"));

        let string_array = |key: &str| -> Vec<String> {
            resp.get(key)
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let confirmed_repro_witnesses = string_array("confirmedReproWitnesses");
        let unconfirmed_repro_witnesses = string_array("unconfirmedReproWitnesses");
        let failed_repro_patches = string_array("failedReproPatches");
        let g2_dirty_repro_patches = string_array("g2DirtyReproPatches");

        let de_proj = resp.get("deMonitoringProjection");
        let de_activation_mode = de_proj
            .and_then(|v| v.get("activationMode"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let de_proj_str_array = |key: &str| -> Vec<String> {
            de_proj
                .and_then(|v| v.get(key))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let de_enabled_modules = de_proj_str_array("enabledModules");
        let de_required_asp_lenses = de_proj_str_array("requiredAspLenses");
        let de_adversarial_obligations = de_proj_str_array("adversarialObligations");

        let dag_eval = resp.get("dynamicDagEvaluation");
        let dynamic_dag_admitted = dag_eval
            .and_then(|v| v.get("admitted"))
            .and_then(Value::as_bool);
        let dynamic_dag_waves = dag_eval
            .and_then(|v| v.get("funflowWaves"))
            .and_then(Value::as_array)
            .map_or(0, Vec::len);

        let mut nono_kernel_confined_probes = 0usize;
        let mut trace_conformance_verified = 0usize;
        let mut trace_state_transitions_verified = 0usize;
        let mut degenerate_constant_traces_rejected = 0usize;
        let mut itf_value_aligned_probes = 0usize;
        let mut itf_value_divergent_probes_rejected = 0usize;
        if let Some(traces) = resp
            .get("traceConformanceExecutions")
            .and_then(Value::as_array)
        {
            for entry in traces {
                if entry.get("kernelNetworkBlocked").and_then(Value::as_bool) == Some(true) {
                    nono_kernel_confined_probes = nono_kernel_confined_probes.saturating_add(1);
                }
                let verified =
                    entry.get("conformanceVerified").and_then(Value::as_bool) == Some(true);
                if verified {
                    trace_conformance_verified = trace_conformance_verified.saturating_add(1);
                    trace_state_transitions_verified = trace_state_transitions_verified
                        .saturating_add(json_u64_to_usize(&entry["stateTransitionCount"]));
                    if entry
                        .get("itfValueAlignmentVerified")
                        .and_then(Value::as_bool)
                        == Some(true)
                    {
                        itf_value_aligned_probes = itf_value_aligned_probes.saturating_add(1);
                    }
                } else {
                    if entry
                        .get("degenerateConstantTrace")
                        .and_then(Value::as_bool)
                        == Some(true)
                    {
                        degenerate_constant_traces_rejected =
                            degenerate_constant_traces_rejected.saturating_add(1);
                    }
                    if entry
                        .get("itfValueDivergenceRejected")
                        .and_then(Value::as_bool)
                        == Some(true)
                    {
                        itf_value_divergent_probes_rejected =
                            itf_value_divergent_probes_rejected.saturating_add(1);
                    }
                }
            }
        }

        let repro_metrics = accumulate_repro_metrics(resp);

        Ok(Self {
            target_repo,
            base_ref,
            context_digest,
            diff_decision,
            core_floor_preserved,
            shared_prefix_cas_hit,
            ascent_choice_status,
            world_count,
            surviving_branch,
            open_obligations,
            findings,
            quint_overlay,
            lean_overlay,
            recommended_formal_models,
            confirmed_repro_witnesses,
            unconfirmed_repro_witnesses,
            failed_repro_patches,
            g2_dirty_repro_patches,
            de_activation_mode,
            de_enabled_modules,
            de_required_asp_lenses,
            de_adversarial_obligations,
            dynamic_dag_admitted,
            dynamic_dag_waves,
            nono_kernel_confined_probes,
            trace_conformance_verified,
            trace_state_transitions_verified,
            degenerate_constant_traces_rejected,
            itf_value_aligned_probes,
            itf_value_divergent_probes_rejected,
            func_sec_at_1_verified_witnesses: repro_metrics.func_sec_at_1_verified_witnesses,
            failed_functional_oracles: repro_metrics.failed_functional_oracles,
            race_detector_verified_witnesses: repro_metrics.race_detector_verified_witnesses,
            race_detected_on_base_count: repro_metrics.race_detected_on_base_count,
            candidate_patch_diffs: repro_metrics.candidate_patch_diffs,
            human_disposition_required: true,
            action_authorized: false,
        })
    }
}

struct ReproMetricsSummary {
    func_sec_at_1_verified_witnesses: usize,
    failed_functional_oracles: usize,
    race_detector_verified_witnesses: usize,
    race_detected_on_base_count: usize,
    candidate_patch_diffs: Vec<(String, String)>,
}

fn accumulate_repro_metrics(resp: &Value) -> ReproMetricsSummary {
    let mut summary = ReproMetricsSummary {
        func_sec_at_1_verified_witnesses: 0,
        failed_functional_oracles: 0,
        race_detector_verified_witnesses: 0,
        race_detected_on_base_count: 0,
        candidate_patch_diffs: Vec::new(),
    };
    let Some(repros) = resp
        .get("reproSandboxExecutions")
        .and_then(Value::as_array)
    else {
        return summary;
    };
    for entry in repros {
        let confirmed = entry.get("verdict").and_then(Value::as_str) == Some("confirmed");
        if entry.get("funcSecAt1Verified").and_then(Value::as_bool) == Some(true) {
            summary.func_sec_at_1_verified_witnesses =
                summary.func_sec_at_1_verified_witnesses.saturating_add(1);
        } else if entry.get("verdict").and_then(Value::as_str) == Some("failed-functional-oracle")
            || (entry.get("functionalOracleRan").and_then(Value::as_bool) == Some(true)
                && entry.get("functionalOraclePassed").and_then(Value::as_bool) == Some(false))
        {
            summary.failed_functional_oracles =
                summary.failed_functional_oracles.saturating_add(1);
        }
        if confirmed && entry.get("raceDetectorEnabled").and_then(Value::as_bool) == Some(true) {
            summary.race_detector_verified_witnesses =
                summary.race_detector_verified_witnesses.saturating_add(1);
        }
        if entry.get("raceDetectedOnBase").and_then(Value::as_bool) == Some(true) {
            summary.race_detected_on_base_count =
                summary.race_detected_on_base_count.saturating_add(1);
        }
        if let (Some(wid), Some(diff)) = (
            entry.get("witnessId").and_then(Value::as_str),
            entry
                .get("candidatePatchDiff")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty()),
        ) {
            summary
                .candidate_patch_diffs
                .push((wid.to_owned(), diff.to_owned()));
        }
    }
    summary
}

fn json_u64_to_usize(v: &Value) -> usize {
    match v.as_u64() {
        Some(n) => match usize::try_from(n) {
            Ok(parsed) => parsed,
            Err(_) => usize::MAX,
        },
        None => 0,
    }
}

fn parse_overlay_summary(v: &Value, kind: &str) -> AitiaMagitOverlaySummary {
    AitiaMagitOverlaySummary {
        model_id: v["modelId"].as_str().unwrap_or("").to_owned(),
        formal_kind: kind.to_owned(),
        machine_executed: v["machineExecuted"].as_bool().unwrap_or(false),
        passed: v["passed"].as_bool().unwrap_or(false),
        countermodel_verified: v["countermodelVerified"].as_bool().unwrap_or(false),
        itf_counterexample_captured: v["itfCounterexampleCaptured"].as_bool().unwrap_or(false),
        itf_step_count: json_u64_to_usize(&v["itfStepCount"]),
        itf_trace_digest: v["itfTraceDigest"].as_str().map(str::to_owned),
        shadow_import_only_counterexample: v["shadowImportOnlyCounterexample"]
            .as_bool()
            .unwrap_or(false),
        stored_in_sidecar_vault: v["storedInSidecarVault"].as_bool().unwrap_or(false),
        resolver_digest: v["resolverDigest"].as_str().unwrap_or("").to_owned(),
        archived_overlay_path: v["archivedOverlayPath"].as_str().map(str::to_owned),
        archived_receipt_path: v["archivedReceiptPath"].as_str().map(str::to_owned),
    }
}
