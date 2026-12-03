// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed telemetry, report, and shared Graph-Loop state definitions for Aitia hunting.

use std::collections::BTreeMap;

use marlin_agent_graph::{DispatchRequestId, TaskActorCursor};
use marlin_agent_protocol::{AgentTraceSpanRecord, ModelGatewayMessage, ModelToolCall};
use marlin_agent_tooling::AitiaMagitReviewSnapshot;
use serde_json::Value;

use super::org_driver::OrgWorkgraphDriver;
use super::r3_confinement::R3MonotonicConfinementState;
use super::sticky_config::StickyDeSessionConfig;
use crate::live_weaver::artifacts::TrajectoryBuilder;
use crate::live_weaver::governance::GovernanceDecisionReceipt;
use crate::live_weaver::runner::{TrajectoryEvent, TurnTelemetry};
use crate::live_weaver::scheme_bridge::TemporalCausalityVerdict;


/// Per-call telemetry recorded for one tool invocation (`aitia_review_step` or
/// `workspace_search`) executed through Marlin's read-only dual-component runtime.
#[derive(Clone, Debug)]
pub struct AitiaReviewCallTelemetry {
    pub round: usize,
    pub call_id: String,
    pub tool_name: String,
    pub arguments: Value,
    pub elapsed_ms: u64,
    pub output_bytes: usize,
    pub status: &'static str,
    pub governance: GovernanceDecisionReceipt,
    pub cas_hit: bool,
    pub rule_packs_applied: Vec<String>,
    pub compact_choices: bool,
    pub quint_overlay_executed: bool,
    pub quint_overlay_passed: bool,
    pub quint_countermodel_verified: bool,
    pub quint_passing_tests: usize,
    pub quint_archived_path: Option<String>,
    pub itf_counterexample_captured: bool,
    pub itf_trace_digest: Option<String>,
    pub lean_overlay_executed: bool,
    pub lean_overlay_passed: bool,
    pub lean_proof_clean: bool,
    pub lean_countermodel_verified: bool,
    pub lean_theorem_count: usize,
    pub lean_archived_path: Option<String>,
    pub plan_format: String,
    pub plan_validated: bool,
    pub plan_acyclic: bool,
    pub choice_status: String,
    pub world_count: usize,
    pub recommended_models_count: usize,
    pub confirmed_repro_witnesses: Vec<String>,
    pub unconfirmed_repro_witnesses: Vec<String>,
    pub failed_repro_patches: Vec<String>,
    pub g2_dirty_repro_patches: Vec<String>,
    pub de_activation_mode: Option<String>,
    pub de_enabled_modules: Vec<String>,
    pub de_required_asp_lenses: Vec<String>,
    pub dynamic_dag_admitted: Option<bool>,
    pub dynamic_dag_waves: usize,
    pub dynamic_dag_findings: Vec<String>,
    pub quint_de_library_mounted: bool,
    pub quint_imported_de_modules: Vec<String>,
    pub shadow_import_only_counterexample: bool,
    pub lean_de_library_mounted: bool,
    pub lean_imported_de_modules: Vec<String>,
    pub trace_conformance_verified_count: usize,
    pub trace_conformance_kernel_confined: bool,
    pub trace_conformance_itf_value_aligned: bool,
    pub dsl_grammar_emitted: bool,
    pub action_authorized: bool,
    pub magit_snapshot: Option<AitiaMagitReviewSnapshot>,
}

/// Complete typed report for a live Weaver LLM tool-calling eval driven by
/// `agentic-ai-lab`'s Scheme `GraphEngine` (`marlin-agent-core/scheme/graph-engine`)
/// bridged into Marlin's `TokioGraphLoopController` + `TokioGraphLoopKernel`.
#[derive(Clone, Debug)]
pub struct LiveAitiaReviewReport {
    pub scenario_id: String,
    pub rounds_used: usize,
    pub graph_loop_iterations: usize,
    pub graph_engine_admitted_dispatches: usize,
    pub graph_engine_reconciled_receipts: usize,
    pub final_fencing_epoch: u64,
    pub working_copy_provider: Option<String>,
    pub governed_context_admitted: bool,
    pub r3_confinement_denials: usize,
    pub r3_final_policy_level: u8,
    pub org_workgraph_digest: Option<String>,
    pub org_discharged_obligations: Vec<String>,
    pub org_unsatisfied_obligations: Vec<String>,
    pub org_progressive_solves: usize,
    pub org_triggered_facets: Vec<String>,
    pub org_writeback_path: Option<String>,
    pub org_writeback_done_count: usize,
    pub evidence_graph_nodes: usize,
    pub evidence_graph_edges: usize,
    pub wall_ms: u64,
    pub turns: Vec<TurnTelemetry>,
    pub tool_calls: Vec<AitiaReviewCallTelemetry>,
    pub governance_receipts: Vec<GovernanceDecisionReceipt>,
    pub trajectory: Vec<TrajectoryEvent>,
    pub temporal_causality: TemporalCausalityVerdict,
    pub telemetry_spans: Vec<AgentTraceSpanRecord>,
    pub final_answer: String,
    pub aborted_reason: Option<String>,
}

pub(super) struct PendingGraphToolNode {
    pub(super) round: usize,
    pub(super) turn_ev_id: String,
    pub(super) call: ModelToolCall,
}

pub(super) struct HuntingGraphLoopState {
    pub(super) scenario_id: String,
    pub(super) task_actor_cursor: TaskActorCursor,
    pub(super) active_request_id: DispatchRequestId,
    pub(super) graph_engine_admitted_dispatches: usize,
    pub(super) graph_engine_reconciled_receipts: usize,
    pub(super) r3_confinement: R3MonotonicConfinementState,
    pub(super) sticky_de_config: StickyDeSessionConfig,
    pub(super) org_driver: Option<OrgWorkgraphDriver>,
    pub(super) messages: Vec<ModelGatewayMessage>,
    pub(super) trajectory: TrajectoryBuilder,
    pub(super) last_frontier: Vec<String>,
    pub(super) pending_tool_nodes: BTreeMap<String, PendingGraphToolNode>,
    pub(super) pending_tool_order: Vec<String>,
    pub(super) round_events: Vec<String>,
    pub(super) turns: Vec<TurnTelemetry>,
    pub(super) tool_calls: Vec<AitiaReviewCallTelemetry>,
    pub(super) governance_receipts: Vec<GovernanceDecisionReceipt>,
    pub(super) final_answer: String,
    pub(super) final_answer_emitted: bool,
    pub(super) aborted_reason: Option<String>,
    pub(super) next_round: usize,
    pub(super) max_iterations: usize,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn empty_call_telemetry(
    round: usize,
    call_id: String,
    tool_name: String,
    arguments: Value,
    elapsed_ms: u64,
    output_bytes: usize,
    status: &'static str,
    governance: GovernanceDecisionReceipt,
) -> AitiaReviewCallTelemetry {
    AitiaReviewCallTelemetry {
        round,
        call_id,
        tool_name,
        arguments,
        elapsed_ms,
        output_bytes,
        status,
        governance,
        cas_hit: false,
        rule_packs_applied: Vec::new(),
        compact_choices: false,
        quint_overlay_executed: false,
        quint_overlay_passed: false,
        quint_countermodel_verified: false,
        quint_passing_tests: 0,
        quint_archived_path: None,
        itf_counterexample_captured: false,
        itf_trace_digest: None,
        lean_overlay_executed: false,
        lean_overlay_passed: false,
        lean_proof_clean: false,
        lean_countermodel_verified: false,
        lean_theorem_count: 0,
        lean_archived_path: None,
        plan_format: String::new(),
        plan_validated: false,
        plan_acyclic: false,
        choice_status: String::new(),
        world_count: 0,
        recommended_models_count: 0,
        confirmed_repro_witnesses: Vec::new(),
        unconfirmed_repro_witnesses: Vec::new(),
        failed_repro_patches: Vec::new(),
        g2_dirty_repro_patches: Vec::new(),
        de_activation_mode: None,
        de_enabled_modules: Vec::new(),
        de_required_asp_lenses: Vec::new(),
        dynamic_dag_admitted: None,
        dynamic_dag_waves: 0,
        dynamic_dag_findings: Vec::new(),
        quint_de_library_mounted: false,
        quint_imported_de_modules: Vec::new(),
        shadow_import_only_counterexample: false,
        lean_de_library_mounted: false,
        lean_imported_de_modules: Vec::new(),
        trace_conformance_verified_count: 0,
        trace_conformance_kernel_confined: false,
        trace_conformance_itf_value_aligned: false,
        dsl_grammar_emitted: false,
        action_authorized: false,
        magit_snapshot: None,
    }
}

pub(super) fn parse_aitia_review_telemetry(
    round: usize,
    call_id: String,
    tool_name: String,
    arguments: Value,
    elapsed_ms: u64,
    output_bytes: usize,
    governance: GovernanceDecisionReceipt,
    resp: &Value,
) -> (AitiaReviewCallTelemetry, String) {
    let magit_snapshot = AitiaMagitReviewSnapshot::from_review_response(resp).ok();
    let cas_hit = resp["sharedPrefix"]["sharedPrefixCasHit"].as_bool().unwrap_or(false);
    let rule_packs_applied = json_string_vec(&resp["sharedPrefix"]["rulePacksApplied"]);
    let compact_choices = resp["compactChoices"].as_bool().unwrap_or(false);
    let quint = &resp["formalOverlayExecution"];
    let lean = &resp["leanOverlayExecution"];
    let plan = &resp["planValidation"];
    let ascent = &resp["ascentChoiceSolution"];
    let dag = &resp["dynamicDagEvaluation"];
    let de_proj = &resp["deMonitoringProjection"];

    let plan_validated = plan["validated"].as_bool().unwrap_or(false);
    let world_count = json_usize(&ascent["worldCount"]);
    let summary = format!(
        "tool={tool_name} cas={cas_hit} valid={plan_validated} worlds={world_count} ms={elapsed_ms}"
    );
    let telemetry = AitiaReviewCallTelemetry {
        round,
        call_id,
        tool_name,
        arguments,
        elapsed_ms,
        output_bytes,
        status: "completed",
        governance,
        cas_hit,
        rule_packs_applied,
        compact_choices,
        quint_overlay_executed: quint["machineExecuted"].as_bool().unwrap_or(false),
        quint_overlay_passed: quint["passed"].as_bool().unwrap_or(false),
        quint_countermodel_verified: quint["countermodelVerified"].as_bool().unwrap_or(false),
        quint_passing_tests: json_usize(&quint["passingTestCount"]),
        quint_archived_path: quint["archivedOverlayPath"].as_str().map(str::to_owned),
        itf_counterexample_captured: quint["itfCounterexampleCaptured"].as_bool().unwrap_or(false),
        itf_trace_digest: quint["itfTraceDigest"].as_str().map(str::to_owned),
        lean_overlay_executed: lean["machineExecuted"].as_bool().unwrap_or(false),
        lean_overlay_passed: lean["passed"].as_bool().unwrap_or(false),
        lean_proof_clean: lean["proofClean"].as_bool().unwrap_or(false),
        lean_countermodel_verified: lean["countermodelVerified"].as_bool().unwrap_or(false),
        lean_theorem_count: json_usize(&lean["theoremCount"]),
        lean_archived_path: lean["archivedOverlayPath"].as_str().map(str::to_owned),
        plan_format: plan["planFormat"].as_str().unwrap_or("").to_owned(),
        plan_validated,
        plan_acyclic: plan["acyclic"].as_bool().unwrap_or(false),
        choice_status: ascent["choiceStatus"].as_str().unwrap_or("").to_owned(),
        world_count,
        recommended_models_count: resp["recommendedFormalModels"].as_array().map_or(0, Vec::len),
        confirmed_repro_witnesses: json_string_vec(&resp["confirmedReproWitnesses"]),
        unconfirmed_repro_witnesses: json_string_vec(&resp["unconfirmedReproWitnesses"]),
        failed_repro_patches: json_string_vec(&resp["failedReproPatches"]),
        g2_dirty_repro_patches: json_string_vec(&resp["g2DirtyReproPatches"]),
        de_activation_mode: de_proj["activationMode"].as_str().map(str::to_owned),
        de_enabled_modules: json_string_vec(&de_proj["enabledModules"]),
        de_required_asp_lenses: json_string_vec(&de_proj["requiredAspLenses"]),
        dynamic_dag_admitted: dag["admitted"].as_bool(),
        dynamic_dag_waves: dag["funflowWaves"].as_array().map_or(0, Vec::len),
        dynamic_dag_findings: collect_dag_findings(dag),
        quint_de_library_mounted: quint["deLibraryMounted"].as_bool().unwrap_or(false),
        quint_imported_de_modules: json_string_vec(&quint["importedDeLibraryModules"]),
        shadow_import_only_counterexample: quint["shadowImportOnlyCounterexample"]
            .as_bool()
            .unwrap_or(false),
        lean_de_library_mounted: lean["deLibraryMounted"].as_bool().unwrap_or(false),
        lean_imported_de_modules: json_string_vec(&lean["importedDeLibraryModules"]),
        trace_conformance_verified_count: count_verified_traces(&resp["traceConformanceExecutions"]),
        trace_conformance_kernel_confined: any_trace_flag(
            &resp["traceConformanceExecutions"],
            "kernelNetworkBlocked",
        ),
        trace_conformance_itf_value_aligned: any_trace_flag(
            &resp["traceConformanceExecutions"],
            "itfValueAlignmentVerified",
        ),
        dsl_grammar_emitted: resp.get("dslGrammar").is_some(),
        action_authorized: resp["actionAuthorized"].as_bool().unwrap_or(true),
        magit_snapshot,
    };
    (telemetry, summary)
}

fn json_string_vec(val: &Value) -> Vec<String> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn json_usize(val: &Value) -> usize {
    usize::try_from(val.as_u64().unwrap_or(0)).unwrap_or(0)
}

fn collect_dag_findings(dag: &Value) -> Vec<String> {
    let mut findings = json_string_vec(&dag["schemaErrors"]);
    for key in ["mrFindings", "arFindings"] {
        if let Some(arr) = dag[key].as_array() {
            findings.extend(arr.iter().map(ToString::to_string));
        }
    }
    findings
}

fn count_verified_traces(val: &Value) -> usize {
    val.as_array().map_or(0, |arr| {
        arr.iter()
            .filter(|e| e["conformanceVerified"].as_bool() == Some(true))
            .count()
    })
}

fn any_trace_flag(val: &Value, flag_key: &str) -> bool {
    val.as_array().is_some_and(|arr| {
        arr.iter().any(|e| {
            e["conformanceVerified"].as_bool() == Some(true)
                && e[flag_key].as_bool() == Some(true)
        })
    })
}
