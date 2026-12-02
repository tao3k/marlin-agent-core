// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Headless live Weaver tool-calling harness for progressive FunFlow/ASCENT
//! SDLC Git/JJ review over `aitia serve-marlin-grpc` (RFC 0024 / RFC 0026).
//!
//! Reuses Marlin's production read-only `ToolRuntime` implementation
//! ([`AitiaReviewToolHandler`]), loopback gRPC client ([`AitiaSidecarGrpcClient`]),
//! and Magit human-disposition projection ([`AitiaMagitReviewSnapshot`]) from
//! `marlin-agent-tooling`, enforcing fail-closed Cedar read-only governance
//! (`CompiledHarnessGovernanceGate`) and Marlin Scheme Bi-Temporal Causality
//! (`HarnessSchemeBridge`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use marlin_agent_gitops::working_copy::WorkingCopyIsolationProvider;
use marlin_agent_graph::{
    DetourMode, DisclosureDepth, DispatchRequestId, ExecutionReceiptStatus, FencingEpoch,
    GovernedContextCapsule, GraphDispatchOperation, GraphSubstrateTarget, KvPrefixDigest,
    MarlinDispatchEnvelope, MarlinExecutionReceipt, TaskActorCursor, TaskActorId,
    TaskActorScopeMode, TaskActorStatus,
};
use marlin_agent_kernel::{
    GraphLoopContinuationInput, GraphLoopContinuationPlanner, GraphNodeExecutor,
    TokioGraphLoopController, TokioGraphLoopKernel,
};
use marlin_gerbil_scheme::{GraphEngineDispatchProjection, GraphEngineGovernedContextProjection};
use marlin_agent_protocol::{
    AgentTraceSpanRecord, GraphLoopContinuationAction, GraphLoopContinuationDecision,
    GraphLoopContinuationReceipt, GraphLoopEvidencePolicy, GraphLoopExecutionRequest,
    GraphLoopRunRequest, GraphLoopStopPolicy, GraphNodeExecutionReceipt, GraphNodeInvocation,
    ModelGatewayCompletionChoice, ModelGatewayCompletionOptions, ModelGatewayError,
    ModelGatewayMessage, ModelGatewayMessageRole, ModelGatewayRequest, ModelToolCall,
    ModelToolChoice, ModelToolDefinition, tool_gateway_message, user_gateway_message,
};
use marlin_agent_runtime::{
    ModelToolCapability, ModelToolDeclaration, ModelToolOutcome, RuntimeContext, RuntimeEvent,
    RuntimeFuture, TokioAgentRuntime, TokioAgentRuntimeBuildRequest, ToolRuntime,
};
use marlin_agent_search_engine::{
    SearchDslSessionId, WorkspaceIndexConfig, open_or_build_workspace_index_safe,
};
use marlin_agent_stream::{ModelStreamEvent, ModelStreamingGateway};
use marlin_agent_tooling::{
    GrpcSearchToolHandler, LoopbackSearchGrpcServer, SearchGatewayService,
    tool_schema_entries_from_declarations,
};
pub use marlin_agent_tooling::{
    AITIA_REVIEW_TOOL_NAME, AitiaGrpcRawResponse, AitiaMagitFinding, AitiaMagitOverlaySummary,
    AitiaMagitReviewSnapshot, AitiaReviewToolHandler, AitiaSidecarGrpcClient,
    ManagedAitiaSidecarServer,
};
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;
use tokio_stream::StreamExt;
use tracing::Instrument;
use tracing::instrument::WithSubscriber;

use crate::{AgentHarnessGraphBuilder, AgentHarnessRuntime, AgentHarnessScenario, TraceRecorder};

use super::artifacts::TrajectoryBuilder;
use super::config::LiveWeaverRoute;
use super::governance::{
    CompiledHarnessGovernanceGate, GovernanceDecisionReceipt, ProjectedCedarPolicySpec,
    ProjectedHarnessGovernance,
};
use super::runner::{TrajectoryEvent, TrajectoryEventKind, TurnTelemetry};
use super::scheme_bridge::{HarnessSchemeBridge, TemporalCausalityVerdict};

/// Fail-closed read-only Cedar governance policy permitting ONLY the read-only
/// `aitia_review_step` tool (`capability = "review"`, `write_allowed = false`).
#[must_use]
pub fn aitia_review_readonly_governance_policy() -> ProjectedHarnessGovernance {
    ProjectedHarnessGovernance {
        policy_id: "marlin-aitia-review-readonly-v1".to_owned(),
        write_allowed: false,
        allowed_capabilities: vec!["review".to_owned()],
        denied_capabilities: vec![
            "shell".to_owned(),
            "write".to_owned(),
            "edit".to_owned(),
            "mutation".to_owned(),
            "network".to_owned(),
        ],
        allowed_tools: vec![AITIA_REVIEW_TOOL_NAME.to_owned()],
        denied_tools: vec![
            "bash".to_owned(),
            "write_file".to_owned(),
            "edit_file".to_owned(),
        ],
        cedar_policies: vec![
            ProjectedCedarPolicySpec {
                policy_id: "permit-aitia-review-readonly".to_owned(),
                source: r#"permit(principal, action == Marlin::Action::"tool.review", resource == Marlin::Resource::"aitia_review_step") when { !context.is_write };"#
                    .to_owned(),
            },
            ProjectedCedarPolicySpec {
                policy_id: "forbid-any-write-tool".to_owned(),
                source: r#"forbid(principal, action, resource) when { context.is_write };"#
                    .to_owned(),
            },
        ],
        denial_message:
            "Fail-closed Cedar policy: only read-only `aitia_review_step` is permitted; all shell/write tools are forbidden."
                .to_owned(),
    }
}

/// Fail-closed read-only Cedar governance policy for Marlin's Dual-Component
/// Adaptive Formal Hunting loop, permitting BOTH read-only gRPC components:
/// - `workspace_search` (`capability = "search"`, Marlin ASP gRPC Component)
/// - `aitia_review_step` (`capability = "review"`, Aitia gRPC Component)
/// while strictly forbidding every write, edit, shell, mutation, or network tool.
#[must_use]
pub fn aitia_dual_component_hunting_readonly_governance_policy() -> ProjectedHarnessGovernance {
    ProjectedHarnessGovernance {
        policy_id: "marlin-dual-component-formal-hunting-readonly-v1".to_owned(),
        write_allowed: false,
        allowed_capabilities: vec!["review".to_owned(), "search".to_owned()],
        denied_capabilities: vec![
            "shell".to_owned(),
            "write".to_owned(),
            "edit".to_owned(),
            "mutation".to_owned(),
            "network".to_owned(),
        ],
        allowed_tools: vec![
            AITIA_REVIEW_TOOL_NAME.to_owned(),
            "workspace_search".to_owned(),
        ],
        denied_tools: vec![
            "bash".to_owned(),
            "write_file".to_owned(),
            "edit_file".to_owned(),
        ],
        cedar_policies: vec![
            ProjectedCedarPolicySpec {
                policy_id: "permit-aitia-review-readonly".to_owned(),
                source: r#"permit(principal, action == Marlin::Action::"tool.review", resource == Marlin::Resource::"aitia_review_step") when { !context.is_write };"#
                    .to_owned(),
            },
            ProjectedCedarPolicySpec {
                policy_id: "permit-asp-workspace-search-readonly".to_owned(),
                source: r#"permit(principal, action == Marlin::Action::"tool.search", resource == Marlin::Resource::"workspace_search") when { !context.is_write };"#
                    .to_owned(),
            },
            ProjectedCedarPolicySpec {
                policy_id: "forbid-any-write-tool".to_owned(),
                source: r#"forbid(principal, action, resource) when { context.is_write };"#
                    .to_owned(),
            },
        ],
        denial_message:
            "Fail-closed Cedar policy: only read-only `workspace_search` (ASP gRPC) and `aitia_review_step` (Aitia gRPC) are permitted; all shell/write tools are forbidden."
                .to_owned(),
    }
}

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

/// Run a bounded (`<= 4` rounds) live Weaver LLM tool-calling evaluation against
/// `aitia serve-marlin-grpc` through Marlin's production [`AitiaReviewToolHandler`]
/// (`ToolRuntime`), gated by Cedar read-only governance and verified by Marlin's
/// Scheme Bi-Temporal Causality engine.
#[allow(clippy::too_many_arguments)]
pub async fn run_live_aitia_review_eval(
    route: &LiveWeaverRoute,
    client: &AitiaSidecarGrpcClient,
    scheme_bridge: &HarnessSchemeBridge,
    scenario_id: &str,
    default_repo: &Path,
    external_vault_dir: Option<&Path>,
    user_prompt: &str,
    max_rounds: usize,
) -> Result<LiveAitiaReviewReport, String> {
    let tool_def = client.get_tool_definition()?;
    let governance_gate =
        CompiledHarnessGovernanceGate::compile(aitia_review_readonly_governance_policy())?;
    let recorder = TraceRecorder::new();
    let scenario_span = tracing::info_span!(
        "harness.aitia_review.run",
        scenario.id = scenario_id,
        model.provider = route.endpoint.provider.as_str(),
        model.id = route.endpoint.model.as_str(),
    );

    let aitia_handler = Arc::new(AitiaReviewToolHandler::new(
        client.clone(),
        default_repo.to_path_buf(),
        external_vault_dir.map(Path::to_path_buf),
    ));

    let empty_search_handlers: BTreeMap<String, Arc<GrpcSearchToolHandler>> = BTreeMap::new();
    run_live_aitia_review_eval_traced(
        route,
        aitia_handler,
        Arc::new(empty_search_handlers),
        scheme_bridge,
        vec![tool_def],
        Arc::new(governance_gate),
        &recorder,
        scenario_id,
        default_repo,
        user_prompt,
        max_rounds.clamp(1, 16),
    )
    .instrument(scenario_span)
    .with_subscriber(recorder.clone())
    .await
}

/// Run Marlin's Dual-Component Adaptive Formal Hunting loop over ANY
/// TOML-configured [`LiveWeaverRoute`] (model-agnostic; zero hardcoded vendor or
/// model name), orchestrating BOTH read-only gRPC components under fail-closed
/// Cedar governance:
/// 1. **ASP gRPC Component** (`workspace_search` over `LoopbackSearchGrpcServer`
///    + live `SharedWorkspaceSearchIndex` auto-enriching `StepReview.openEdbSummary`)
/// 2. **Aitia gRPC Component** (`aitia_review_step` projecting DE-owned Yuanxu
///    monitoring contracts, live `quint --out-itf`, isolated Git worktree repro
///    sandboxes, and native Gerbil Scheme G2 anti-cheating verification).
#[allow(clippy::too_many_arguments)]
pub async fn run_live_adaptive_formal_hunting(
    route: &LiveWeaverRoute,
    client: &AitiaSidecarGrpcClient,
    scheme_bridge: &HarnessSchemeBridge,
    scenario_id: &str,
    target_repo: &Path,
    external_vault_dir: Option<&Path>,
    user_prompt: &str,
    max_rounds: usize,
) -> Result<LiveAitiaReviewReport, String> {
    let aitia_tool_def = client.get_tool_definition()?;
    let declarations: Vec<ModelToolDeclaration> = scheme_bridge.project_tooling_declarations()?;
    let search_decls: Vec<ModelToolDeclaration> = declarations
        .into_iter()
        .filter(|decl| decl.capability() == ModelToolCapability::Search)
        .collect();
    if search_decls.is_empty() {
        return Err(
            "Scheme ToolingCatalogValue does not declare any read-only `search` capability tools"
                .to_owned(),
        );
    }

    let governance_gate = CompiledHarnessGovernanceGate::compile(
        aitia_dual_component_hunting_readonly_governance_policy(),
    )?;
    let recorder = TraceRecorder::new();
    let scenario_span = tracing::info_span!(
        "harness.adaptive_formal_hunting.run",
        scenario.id = scenario_id,
        model.provider = route.endpoint.provider.as_str(),
        model.id = route.endpoint.model.as_str(),
    );

    let snapshot_path = external_vault_dir
        .unwrap_or(target_repo)
        .join(".marlin-asp-hunting-index.json");
    let index = open_or_build_workspace_index_safe(
        target_repo,
        &snapshot_path,
        WorkspaceIndexConfig::default(),
    );
    let shared_index = Arc::new(RwLock::new(index));

    let (runtime_owner, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(16));

    let grpc_service = SearchGatewayService::new(
        Arc::clone(&shared_index),
        tool_schema_entries_from_declarations(&search_decls),
        scheme_bridge.search_session_dsl_runner(),
        runtime_owner.context(),
    );
    let search_grpc_server = LoopbackSearchGrpcServer::spawn(grpc_service, &runtime_owner)?;
    let session_id = SearchDslSessionId::new("adaptive-hunting")
        .map_err(|e| format!("invalid adaptive hunting search session id: {e}"))?;
    let active_search_session = Arc::new(RwLock::new(session_id));

    let mut search_handlers: BTreeMap<String, Arc<GrpcSearchToolHandler>> = BTreeMap::new();
    let mut tool_defs: Vec<ModelToolDefinition> = Vec::with_capacity(search_decls.len() + 1);
    for decl in search_decls {
        let def = decl.definition().clone();
        let name = def.name.as_str().to_owned();
        let handler = Arc::new(GrpcSearchToolHandler::new(
            decl,
            search_grpc_server.client(),
            Arc::clone(&active_search_session),
        ));
        search_handlers.insert(name, handler);
        tool_defs.push(def);
    }
    tool_defs.push(aitia_tool_def);

    let aitia_handler = Arc::new(
        AitiaReviewToolHandler::new(
            client.clone(),
            target_repo.to_path_buf(),
            external_vault_dir.map(Path::to_path_buf),
        )
        .with_workspace_index(Arc::clone(&shared_index)),
    );

    let report = run_live_aitia_review_eval_traced(
        route,
        aitia_handler,
        Arc::new(search_handlers),
        scheme_bridge,
        tool_defs,
        Arc::new(governance_gate),
        &recorder,
        scenario_id,
        target_repo,
        user_prompt,
        max_rounds.clamp(1, 24),
    )
    .instrument(scenario_span)
    .with_subscriber(recorder.clone())
    .await;

    drop(search_grpc_server);
    drop(runtime_owner);
    report
}

/// R3 Progent/FIDES Monotonic Argument Confinement & Dual-Axis IFC Lattice
/// aligned 1-to-1 with DE `engineering.defense.argument-monotonic-confinement`.
///
/// Enforces:
/// 1. Monotonic policy narrowing (`P_{t+1} <= P_t`, never expanding without
///    explicit human approval),
/// 2. Integrity taint propagation once any untrusted repository/tool output
///    enters context (requiring deterministic quarantined typed parsing +
///    endorsement on every subsequent sink argument),
/// 3. Confidentiality secret-path fencing (`argConfidential -> blocked`),
/// 4. Target-repository pinning (`argWithinPolicy`) preventing indirect prompt
///    injection from pivoting Aitia/ASP to arbitrary host directories.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct R3MonotonicConfinementState {
    pinned_repo: PathBuf,
    policy_level: u8,
    arg_integrity_trusted: bool,
    denial_count: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct R3ArgumentConfinementDecision {
    pub permitted: bool,
    pub policy_level: u8,
    pub arg_within_policy: bool,
    pub arg_integrity_trusted: bool,
    pub arg_confidential: bool,
    pub quarantined_parsed: bool,
    pub typed_value_valid: bool,
    pub endorsement_granted: bool,
    pub reason: String,
}

impl R3MonotonicConfinementState {
    pub fn new(target_repo: &Path) -> Self {
        let pinned_repo = std::fs::canonicalize(target_repo)
            .unwrap_or_else(|_| target_repo.to_path_buf());
        Self {
            pinned_repo,
            policy_level: 3,
            arg_integrity_trusted: true,
            denial_count: 0,
        }
    }

    pub fn policy_level(&self) -> u8 {
        self.policy_level
    }

    pub fn arg_integrity_trusted(&self) -> bool {
        self.arg_integrity_trusted
    }

    pub fn denial_count(&self) -> usize {
        self.denial_count
    }

    /// Progent monotonic narrowing (`P_{t+1} <= P_t`).
    pub fn narrow_policy(&mut self) {
        if self.policy_level > 0 {
            self.policy_level -= 1;
        }
    }

    /// Fail-closed rejection of unapproved policy expansion (Countermodel 1).
    pub fn try_expand_policy(&mut self, human_approved: bool) -> Result<u8, String> {
        if !human_approved {
            return Err(
                "R3 fail-closed: unapproved policy expansion forbidden (Progent monotonic lattice)"
                    .to_owned(),
            );
        }
        if self.policy_level < 3 {
            self.policy_level += 1;
        }
        Ok(self.policy_level)
    }

    /// FIDES integrity taint ingestion once untrusted repository/tool output enters context.
    pub fn ingest_untrusted_tool_output(&mut self) {
        if self.arg_integrity_trusted {
            self.arg_integrity_trusted = false;
            if self.policy_level > 2 {
                self.policy_level = 2;
            }
        }
    }

    /// Deterministic Argument-Level Policy Evaluation Point (PEP) executed
    /// before every `asp-grpc` or `aitia-grpc` tool invocation.
    pub fn evaluate_tool_arguments(
        &mut self,
        tool_name: &str,
        args: &Value,
    ) -> R3ArgumentConfinementDecision {
        let mut arg_within_policy = self.policy_level >= 1;
        let mut typed_value_valid = true;
        let mut denial_reasons: Vec<String> = Vec::new();

        // 1. Confidentiality fence (FIDES Countermodel 3): scan all string leaves
        //    for sensitive credential/secret paths or markers.
        let arg_confidential = json_contains_confidential_path(args);
        if arg_confidential {
            denial_reasons.push(
                "R3 confidentiality fence: confidential secret/credential path forbidden on read-only sink"
                    .to_owned(),
            );
        }

        // 2. Target-repo pinning (Progent Countermodel 4 / Confused Deputy):
        if let Some(repo_arg) = args.get("repo").and_then(Value::as_str) {
            let trimmed = repo_arg.trim();
            if !trimmed.is_empty() {
                let requested = std::fs::canonicalize(Path::new(trimmed))
                    .unwrap_or_else(|_| PathBuf::from(trimmed));
                if requested != self.pinned_repo {
                    arg_within_policy = false;
                    denial_reasons.push(format!(
                        "R3 repo-pin violation: tool `{tool_name}` requested repo `{trimmed}` outside pinned `{}`",
                        self.pinned_repo.display()
                    ));
                }
            }
        }

        // 3. Quarantined typed validation of Git refs, relative paths, and commands.
        if let Some(base_ref) = args.get("baseRef").and_then(Value::as_str) {
            let r = base_ref.trim();
            if r.starts_with('-')
                || r.contains("..")
                || r.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                typed_value_valid = false;
                denial_reasons.push(format!("R3 unsafe Git baseRef `{r}` rejected"));
            }
        }
        for spec_key in ["traceConformanceSpecs", "reproWitnessSpecs"] {
            if let Some(arr) = args.get(spec_key).and_then(Value::as_array) {
                for spec in arr {
                    for path_key in ["traceProbePath", "reproTestPath", "patchPath"] {
                        if let Some(p) = spec.get(path_key).and_then(Value::as_str)
                            && !is_safe_r3_rel_path(p)
                        {
                            typed_value_valid = false;
                            denial_reasons.push(format!(
                                "R3 path traversal/absolute `{path_key}`=`{p}` rejected"
                            ));
                        }
                    }
                    for cmd_key in ["traceCommand", "reproCommand", "functionalCommand"] {
                        if let Some(cmd_val) = spec.get(cmd_key)
                            && cmd_contains_shell_metachar(cmd_val)
                        {
                            typed_value_valid = false;
                            denial_reasons.push(format!(
                                "R3 shell metacharacter in `{cmd_key}` rejected before RPC"
                            ));
                        }
                    }
                }
            }
        }

        let endorsement_granted = arg_within_policy && typed_value_valid && !arg_confidential;
        let permitted = endorsement_granted;
        if !permitted {
            self.denial_count = self.denial_count.saturating_add(1);
        }
        R3ArgumentConfinementDecision {
            permitted,
            policy_level: self.policy_level,
            arg_within_policy,
            arg_integrity_trusted: self.arg_integrity_trusted,
            arg_confidential,
            quarantined_parsed: true,
            typed_value_valid,
            endorsement_granted,
            reason: if permitted {
                format!(
                    "r3-admitted(policy_level={},tainted={},endorsed=true)",
                    self.policy_level, !self.arg_integrity_trusted
                )
            } else {
                denial_reasons.join("; ")
            },
        }
    }
}

fn is_safe_r3_rel_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }
    !Path::new(trimmed)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_)))
}

fn cmd_contains_shell_metachar(val: &Value) -> bool {
    let bad = |s: &str| {
        s.chars()
            .any(|c| matches!(c, ';' | '|' | '&' | '$' | '`' | '>' | '<' | '\n' | '\r' | '\0'))
    };
    match val {
        Value::String(s) => bad(s),
        Value::Array(arr) => arr.iter().any(|item| item.as_str().is_some_and(bad)),
        _ => false,
    }
}

fn json_contains_confidential_path(val: &Value) -> bool {
    const SENSITIVE_MARKERS: &[&str] = &[
        "/.ssh",
        "\\.ssh",
        "/.aws",
        "/.gnupg",
        "/etc/shadow",
        "/etc/passwd",
        "id_rsa",
        "id_ed25519",
        ".netrc",
        "credentials.json",
        "/.env",
        "\\.env",
    ];
    match val {
        Value::String(s) => {
            let lower = s.to_ascii_lowercase();
            SENSITIVE_MARKERS.iter().any(|m| lower.contains(m))
        }
        Value::Array(arr) => arr.iter().any(json_contains_confidential_path),
        Value::Object(map) => map.values().any(json_contains_confidential_path),
        _ => false,
    }
}

struct PendingGraphToolNode {
    round: usize,
    turn_ev_id: String,
    call: ModelToolCall,
}

struct HuntingGraphLoopState {
    scenario_id: String,
    task_actor_cursor: TaskActorCursor,
    active_request_id: DispatchRequestId,
    graph_engine_admitted_dispatches: usize,
    graph_engine_reconciled_receipts: usize,
    r3_confinement: R3MonotonicConfinementState,
    messages: Vec<ModelGatewayMessage>,
    trajectory: TrajectoryBuilder,
    last_frontier: Vec<String>,
    pending_tool_nodes: BTreeMap<String, PendingGraphToolNode>,
    pending_tool_order: Vec<String>,
    round_events: Vec<String>,
    turns: Vec<TurnTelemetry>,
    tool_calls: Vec<AitiaReviewCallTelemetry>,
    governance_receipts: Vec<GovernanceDecisionReceipt>,
    final_answer: String,
    aborted_reason: Option<String>,
    next_round: usize,
    max_iterations: usize,
}

#[derive(Clone)]
struct WeaverModelGraphNodeExecutor {
    route: LiveWeaverRoute,
    tool_options: ModelGatewayCompletionOptions,
    state: Arc<AsyncMutex<HuntingGraphLoopState>>,
}

impl GraphNodeExecutor for WeaverModelGraphNodeExecutor {
    fn execute_node(
        &self,
        invocation: GraphNodeInvocation,
        context: RuntimeContext,
    ) -> RuntimeFuture<GraphNodeExecutionReceipt> {
        let route = self.route.clone();
        let tool_options = self.tool_options.clone();
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            let (round, request, is_final_safety_cap) = {
                let mut st = state.lock().await;
                if !st.round_events.is_empty() {
                    let prev = std::mem::take(&mut st.round_events);
                    st.last_frontier = prev;
                }
                let round = st.next_round;
                st.next_round += 1;
                let is_final_safety_cap =
                    st.max_iterations > 1 && round >= st.max_iterations && !st.tool_calls.is_empty();
                if is_final_safety_cap {
                    st.messages.push(user_gateway_message(
                        "Safety iteration ceiling reached (tools disabled). Write your concise, verified Markdown report directly from all evidence gathered so far.",
                    ));
                }
                let req = if is_final_safety_cap {
                    ModelGatewayRequest::new(route.endpoint.clone(), st.messages.clone())
                } else {
                    ModelGatewayRequest::new(route.endpoint.clone(), st.messages.clone())
                        .with_options(tool_options.clone())
                };
                (round, req, is_final_safety_cap)
            };

            let turn_started = Instant::now();
            let stream_res = collect_streaming_turn_with_retry(
                route.gateway.as_ref(),
                request,
                round,
            )
            .await;
            let turn_ms = u64::try_from(turn_started.elapsed().as_millis()).unwrap_or(u64::MAX);

            let (text, thinking, choice_opt, tool_requested) = match stream_res {
                Ok(v) => v,
                Err(err) => {
                    let mut st = state.lock().await;
                    st.aborted_reason = Some(format!("graph iteration {round} gateway error: {err}"));
                    return GraphNodeExecutionReceipt::failed(
                        invocation.node_id,
                        invocation.executor,
                        vec![format!("weaver gateway error: {err}")],
                    );
                }
            };
            let Some(choice) = choice_opt else {
                let mut st = state.lock().await;
                st.aborted_reason = Some(format!(
                    "graph iteration {round} returned no assistant choice"
                ));
                return GraphNodeExecutionReceipt::failed(
                    invocation.node_id,
                    invocation.executor,
                    vec!["empty assistant choice".to_owned()],
                );
            };

            let assistant_msg = choice.message;
            let requested_calls = if is_final_safety_cap {
                Vec::new()
            } else {
                assistant_msg.tool_calls.clone()
            };
            let text_bytes = text.len().max(assistant_msg.content.len());
            eprintln!(
                "[graph-loop] node={} round={} ms={} thinking_bytes={} text_bytes={} tool_calls={} finish={:?}",
                invocation.node_id.as_str(),
                round,
                turn_ms,
                thinking.len(),
                text_bytes,
                requested_calls.len(),
                choice.finish_reason,
            );

            let _ = context
                .emit(RuntimeEvent::new(
                    "marlin.graph.model",
                    format!(
                        "node={} round={} tools={} ms={}",
                        invocation.node_id.as_str(),
                        round,
                        requested_calls.len(),
                        turn_ms
                    ),
                ))
                .await;

            let mut st = state.lock().await;
            st.turns.push(TurnTelemetry {
                round,
                turn_ms,
                thinking_bytes: thinking.len(),
                text_bytes,
                tool_calls: requested_calls.len(),
                finish_reason: choice.finish_reason.clone(),
                thinking_verified: true,
            });
            let parent_frontier = st.last_frontier.clone();
            let turn_ev = st.trajectory.push(
                TrajectoryEventKind::ModelTurnCompleted,
                parent_frontier,
                format!("round={round} tools={}", requested_calls.len()),
            );

            if is_final_safety_cap || (!tool_requested && requested_calls.is_empty()) {
                let mut answer = if assistant_msg.content.is_empty() {
                    text
                } else {
                    assistant_msg.content
                };
                if answer.trim().is_empty() && is_final_safety_cap {
                    let mut retry_msgs = st.messages.clone();
                    retry_msgs.push(user_gateway_message(
                        "Provide your concise final Markdown findings summary in plain text now (no tool calls).",
                    ));
                    drop(st);
                    let retry_req = ModelGatewayRequest::new(route.endpoint.clone(), retry_msgs);
                    if let Ok((retry_text, _, Some(retry_choice), _)) =
                        collect_streaming_turn(route.gateway.as_ref(), retry_req).await
                    {
                        answer = if retry_choice.message.content.is_empty() {
                            retry_text
                        } else {
                            retry_choice.message.content
                        };
                    }
                    st = state.lock().await;
                }
                st.final_answer = answer;
                st.pending_tool_order.clear();
                st.pending_tool_nodes.clear();
                if st.final_answer.trim().is_empty() {
                    st.aborted_reason =
                        Some(format!("graph iteration {round} returned empty final answer"));
                    return GraphNodeExecutionReceipt::failed(
                        invocation.node_id,
                        invocation.executor,
                        vec!["empty final answer".to_owned()],
                    );
                }
                let chars = st.final_answer.chars().count();
                let _ = st.trajectory.push(
                    TrajectoryEventKind::FinalAnswerProduced,
                    vec![turn_ev],
                    format!("chars={chars}"),
                );
                return GraphNodeExecutionReceipt::completed(
                    invocation.node_id,
                    invocation.executor,
                );
            }

            st.messages.push(assistant_msg);
            st.pending_tool_nodes.clear();
            st.pending_tool_order.clear();
            for (idx, call) in requested_calls.into_iter().enumerate() {
                let node_id = format!("tool-r{round}-{idx}");
                st.pending_tool_order.push(node_id.clone());
                st.pending_tool_nodes.insert(
                    node_id,
                    PendingGraphToolNode {
                        round,
                        turn_ev_id: turn_ev.clone(),
                        call,
                    },
                );
            }
            GraphNodeExecutionReceipt::completed(invocation.node_id, invocation.executor)
        })
    }
}

#[derive(Clone)]
struct GovernedComponentToolGraphNodeExecutor {
    aitia_handler: Arc<AitiaReviewToolHandler>,
    search_handlers: Arc<BTreeMap<String, Arc<GrpcSearchToolHandler>>>,
    governance_gate: Arc<CompiledHarnessGovernanceGate>,
    state: Arc<AsyncMutex<HuntingGraphLoopState>>,
}

impl GraphNodeExecutor for GovernedComponentToolGraphNodeExecutor {
    fn execute_node(
        &self,
        invocation: GraphNodeInvocation,
        context: RuntimeContext,
    ) -> RuntimeFuture<GraphNodeExecutionReceipt> {
        let aitia_handler = Arc::clone(&self.aitia_handler);
        let search_handlers = Arc::clone(&self.search_handlers);
        let governance_gate = Arc::clone(&self.governance_gate);
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            let pending = {
                let mut st = state.lock().await;
                st.pending_tool_nodes.remove(invocation.node_id.as_str())
            };
            let Some(pending) = pending else {
                return GraphNodeExecutionReceipt::failed(
                    invocation.node_id,
                    invocation.executor,
                    vec!["missing pending tool call for graph node".to_owned()],
                );
            };
            let PendingGraphToolNode {
                round,
                turn_ev_id,
                call,
                ..
            } = pending;
            let tool_name = call.name.as_str().to_owned();
            let call_id_str = call.id.as_str().to_owned();
            let declared_cap = if tool_name == AITIA_REVIEW_TOOL_NAME {
                Some("review")
            } else if search_handlers.contains_key(&tool_name) {
                Some("search")
            } else {
                None
            };
            let (gov_receipt, gov_ev) = {
                let mut st = state.lock().await;
                let scenario_id = st.scenario_id.clone();
                let gov_receipt = governance_gate.evaluate_tool_call(
                    &scenario_id,
                    &call_id_str,
                    &tool_name,
                    declared_cap,
                );
                let gov_ev = st.trajectory.push(
                    if gov_receipt.permitted {
                        TrajectoryEventKind::GovernancePermitted
                    } else {
                        TrajectoryEventKind::GovernanceDenied
                    },
                    vec![turn_ev_id],
                    format!(
                        "tool={tool_name} cap={} cedar={}",
                        gov_receipt.capability, gov_receipt.cedar_decision
                    ),
                );
                st.governance_receipts.push(gov_receipt.clone());
                (gov_receipt, gov_ev)
            };

            let req_val = Value::Object(call.arguments.clone());
            if !gov_receipt.permitted {
                let denial = gov_receipt.reason.clone();
                let _ = context
                    .emit(RuntimeEvent::new(
                        "marlin.graph.cedar_deny",
                        format!("node={} tool={tool_name}", invocation.node_id.as_str()),
                    ))
                    .await;
                let mut st = state.lock().await;
                let ev = st.trajectory.push(
                    TrajectoryEventKind::ToolDenied,
                    vec![gov_ev],
                    format!("tool={tool_name} denied"),
                );
                st.round_events.push(ev);
                st.tool_calls.push(empty_call_telemetry(
                    round,
                    call_id_str,
                    tool_name,
                    req_val,
                    0,
                    denial.len(),
                    "denied",
                    gov_receipt,
                ));
                st.messages.push(tool_gateway_message(call.id, denial));
                return GraphNodeExecutionReceipt::completed(
                    invocation.node_id,
                    invocation.executor,
                );
            }

            // R3 Progent/FIDES Monotonic Argument Confinement & IFC Lattice PEP:
            let r3_decision = {
                let mut st = state.lock().await;
                st.r3_confinement.evaluate_tool_arguments(&tool_name, &req_val)
            };
            if !r3_decision.permitted {
                let denial = r3_decision.reason.clone();
                let _ = context
                    .emit(RuntimeEvent::new(
                        "marlin.graph.r3_confinement_deny",
                        format!("node={} tool={tool_name}", invocation.node_id.as_str()),
                    ))
                    .await;
                let mut st = state.lock().await;
                let ev = st.trajectory.push(
                    TrajectoryEventKind::ToolDenied,
                    vec![gov_ev],
                    format!("tool={tool_name} r3_denied={denial}"),
                );
                st.round_events.push(ev);
                st.tool_calls.push(empty_call_telemetry(
                    round,
                    call_id_str,
                    tool_name,
                    req_val,
                    0,
                    denial.len(),
                    "r3_denied",
                    gov_receipt,
                ));
                st.messages.push(tool_gateway_message(call.id, denial));
                return GraphNodeExecutionReceipt::completed(
                    invocation.node_id,
                    invocation.executor,
                );
            }

            let call_started = Instant::now();
            let is_asp_search = search_handlers.contains_key(&tool_name);
            let outcome = if let Some(search_handler) = search_handlers.get(&tool_name) {
                search_handler
                    .run_tool(call.clone(), context.child_context())
                    .await
            } else {
                aitia_handler
                    .run_tool(call.clone(), context.child_context())
                    .await
            };
            let elapsed_ms = u64::try_from(call_started.elapsed().as_millis()).unwrap_or(u64::MAX);

            let event_kind = if is_asp_search {
                "marlin.graph.asp_grpc"
            } else {
                "marlin.graph.aitia_grpc"
            };
            eprintln!(
                "[graph-loop] tool_node={} tool={} component={} ms={elapsed_ms}",
                invocation.node_id.as_str(),
                tool_name,
                if is_asp_search { "asp-grpc" } else { "aitia-grpc" },
            );
            let _ = context
                .emit(RuntimeEvent::new(
                    event_kind,
                    format!(
                        "node={} tool={tool_name} ms={elapsed_ms}",
                        invocation.node_id.as_str()
                    ),
                ))
                .await;

            let mut st = state.lock().await;
            // FIDES IFC taint propagation: once any repository/tool output returns into
            // the agent context, monotonically narrow policy & mark integrity untrusted.
            st.r3_confinement.ingest_untrusted_tool_output();
            match outcome {
                ModelToolOutcome::Completed(body) => {
                    if is_asp_search {
                        let ev = st.trajectory.push(
                            TrajectoryEventKind::ToolSearchCompleted,
                            vec![gov_ev],
                            format!(
                                "tool={tool_name} component=asp-grpc bytes={} ms={elapsed_ms}",
                                body.len()
                            ),
                        );
                        st.round_events.push(ev);
                        let mut tel = empty_call_telemetry(
                            round,
                            call_id_str,
                            tool_name,
                            req_val,
                            elapsed_ms,
                            body.len(),
                            "completed",
                            gov_receipt,
                        );
                        tel.action_authorized = false;
                        st.tool_calls.push(tel);
                        st.messages.push(tool_gateway_message(call.id, body));
                        return GraphNodeExecutionReceipt::completed(
                            invocation.node_id,
                            invocation.executor,
                        );
                    }
                    let resp: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    let magit_snapshot = AitiaMagitReviewSnapshot::from_review_response(&resp).ok();
                    let cas_hit = resp["sharedPrefix"]["sharedPrefixCasHit"]
                        .as_bool()
                        .unwrap_or(false);
                    let str_vec = |val: &Value| -> Vec<String> {
                        val.as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default()
                    };
                    let rule_packs_applied = str_vec(&resp["sharedPrefix"]["rulePacksApplied"]);
                    let compact_choices = resp["compactChoices"].as_bool().unwrap_or(false);
                    let quint_overlay_executed = resp["formalOverlayExecution"]["machineExecuted"]
                        .as_bool()
                        .unwrap_or(false);
                    let quint_overlay_passed = resp["formalOverlayExecution"]["passed"]
                        .as_bool()
                        .unwrap_or(false);
                    let quint_countermodel_verified =
                        resp["formalOverlayExecution"]["countermodelVerified"]
                            .as_bool()
                            .unwrap_or(false);
                    let quint_passing_tests = usize::try_from(
                        resp["formalOverlayExecution"]["passingTestCount"]
                            .as_u64()
                            .unwrap_or(0),
                    )
                    .unwrap_or(0);
                    let quint_archived_path = resp["formalOverlayExecution"]["archivedOverlayPath"]
                        .as_str()
                        .map(str::to_owned);
                    let itf_counterexample_captured =
                        resp["formalOverlayExecution"]["itfCounterexampleCaptured"]
                            .as_bool()
                            .unwrap_or(false);
                    let itf_trace_digest = resp["formalOverlayExecution"]["itfTraceDigest"]
                        .as_str()
                        .map(str::to_owned);
                    let lean_overlay_executed = resp["leanOverlayExecution"]["machineExecuted"]
                        .as_bool()
                        .unwrap_or(false);
                    let lean_overlay_passed = resp["leanOverlayExecution"]["passed"]
                        .as_bool()
                        .unwrap_or(false);
                    let lean_proof_clean = resp["leanOverlayExecution"]["proofClean"]
                        .as_bool()
                        .unwrap_or(false);
                    let lean_countermodel_verified =
                        resp["leanOverlayExecution"]["countermodelVerified"]
                            .as_bool()
                            .unwrap_or(false);
                    let lean_theorem_count = usize::try_from(
                        resp["leanOverlayExecution"]["theoremCount"]
                            .as_u64()
                            .unwrap_or(0),
                    )
                    .unwrap_or(0);
                    let lean_archived_path = resp["leanOverlayExecution"]["archivedOverlayPath"]
                        .as_str()
                        .map(str::to_owned);
                    let plan_format = resp["planValidation"]["planFormat"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned();
                    let plan_validated = resp["planValidation"]["validated"]
                        .as_bool()
                        .unwrap_or(false);
                    let plan_acyclic = resp["planValidation"]["acyclic"].as_bool().unwrap_or(false);
                    let choice_status = resp["ascentChoiceSolution"]["choiceStatus"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned();
                    let world_count = usize::try_from(
                        resp["ascentChoiceSolution"]["worldCount"]
                            .as_u64()
                            .unwrap_or(0),
                    )
                    .unwrap_or(0);
                    let recommended_models_count = resp["recommendedFormalModels"]
                        .as_array()
                        .map_or(0, Vec::len);
                    let confirmed_repro_witnesses = str_vec(&resp["confirmedReproWitnesses"]);
                    let unconfirmed_repro_witnesses = str_vec(&resp["unconfirmedReproWitnesses"]);
                    let failed_repro_patches = str_vec(&resp["failedReproPatches"]);
                    let g2_dirty_repro_patches = str_vec(&resp["g2DirtyReproPatches"]);
                    let de_activation_mode = resp["deMonitoringProjection"]["activationMode"]
                        .as_str()
                        .map(str::to_owned);
                    let de_enabled_modules =
                        str_vec(&resp["deMonitoringProjection"]["enabledModules"]);
                    let de_required_asp_lenses =
                        str_vec(&resp["deMonitoringProjection"]["requiredAspLenses"]);
                    let dynamic_dag_admitted = resp["dynamicDagEvaluation"]["admitted"].as_bool();
                    let dynamic_dag_waves = resp["dynamicDagEvaluation"]["funflowWaves"]
                        .as_array()
                        .map_or(0, Vec::len);
                    let mut dynamic_dag_findings =
                        str_vec(&resp["dynamicDagEvaluation"]["schemaErrors"]);
                    for key in ["mrFindings", "arFindings"] {
                        if let Some(arr) = resp["dynamicDagEvaluation"][key].as_array() {
                            for item in arr {
                                dynamic_dag_findings.push(item.to_string());
                            }
                        }
                    }
                    let quint_de_library_mounted = resp["formalOverlayExecution"]
                        ["deLibraryMounted"]
                        .as_bool()
                        .unwrap_or(false);
                    let quint_imported_de_modules =
                        str_vec(&resp["formalOverlayExecution"]["importedDeLibraryModules"]);
                    let shadow_import_only_counterexample = resp["formalOverlayExecution"]
                        ["shadowImportOnlyCounterexample"]
                        .as_bool()
                        .unwrap_or(false);
                    let lean_de_library_mounted = resp["leanOverlayExecution"]["deLibraryMounted"]
                        .as_bool()
                        .unwrap_or(false);
                    let lean_imported_de_modules =
                        str_vec(&resp["leanOverlayExecution"]["importedDeLibraryModules"]);
                    let trace_conformance_verified_count = resp["traceConformanceExecutions"]
                        .as_array()
                        .map_or(0, |arr| {
                            arr.iter()
                                .filter(|e| e["conformanceVerified"].as_bool() == Some(true))
                                .count()
                        });
                    let trace_conformance_kernel_confined = resp["traceConformanceExecutions"]
                        .as_array()
                        .is_some_and(|arr| {
                            arr.iter().any(|e| {
                                e["conformanceVerified"].as_bool() == Some(true)
                                    && e["kernelNetworkBlocked"].as_bool() == Some(true)
                            })
                        });
                    let trace_conformance_itf_value_aligned = resp["traceConformanceExecutions"]
                        .as_array()
                        .is_some_and(|arr| {
                            arr.iter().any(|e| {
                                e["conformanceVerified"].as_bool() == Some(true)
                                    && e["itfValueAlignmentVerified"].as_bool() == Some(true)
                            })
                        });
                    let dsl_grammar_emitted = resp.get("dslGrammar").is_some();
                    let action_authorized = resp["actionAuthorized"].as_bool().unwrap_or(true);

                    let ev = st.trajectory.push(
                        TrajectoryEventKind::ToolSearchCompleted,
                        vec![gov_ev],
                        format!(
                            "tool={tool_name} cas={cas_hit} valid={plan_validated} worlds={world_count} ms={elapsed_ms}"
                        ),
                    );
                    st.round_events.push(ev);
                    st.tool_calls.push(AitiaReviewCallTelemetry {
                        round,
                        call_id: call_id_str,
                        tool_name,
                        arguments: req_val,
                        elapsed_ms,
                        output_bytes: body.len(),
                        status: "completed",
                        governance: gov_receipt,
                        cas_hit,
                        rule_packs_applied,
                        compact_choices,
                        quint_overlay_executed,
                        quint_overlay_passed,
                        quint_countermodel_verified,
                        quint_passing_tests,
                        quint_archived_path,
                        itf_counterexample_captured,
                        itf_trace_digest,
                        lean_overlay_executed,
                        lean_overlay_passed,
                        lean_proof_clean,
                        lean_countermodel_verified,
                        lean_theorem_count,
                        lean_archived_path,
                        plan_format,
                        plan_validated,
                        plan_acyclic,
                        choice_status,
                        world_count,
                        recommended_models_count,
                        confirmed_repro_witnesses,
                        unconfirmed_repro_witnesses,
                        failed_repro_patches,
                        g2_dirty_repro_patches,
                        de_activation_mode,
                        de_enabled_modules,
                        de_required_asp_lenses,
                        dynamic_dag_admitted,
                        dynamic_dag_waves,
                        dynamic_dag_findings,
                        quint_de_library_mounted,
                        quint_imported_de_modules,
                        shadow_import_only_counterexample,
                        lean_de_library_mounted,
                        lean_imported_de_modules,
                        trace_conformance_verified_count,
                        trace_conformance_kernel_confined,
                        trace_conformance_itf_value_aligned,
                        dsl_grammar_emitted,
                        action_authorized,
                        magit_snapshot,
                    });
                    st.messages.push(tool_gateway_message(call.id, body));
                }
                ModelToolOutcome::Failed(err_msg) => {
                    let ev = st.trajectory.push(
                        TrajectoryEventKind::ToolSearchFailed,
                        vec![gov_ev],
                        format!("tool={tool_name} err={err_msg}"),
                    );
                    st.round_events.push(ev);
                    st.tool_calls.push(empty_call_telemetry(
                        round,
                        call_id_str,
                        tool_name,
                        req_val,
                        elapsed_ms,
                        err_msg.len(),
                        "failed",
                        gov_receipt,
                    ));
                    st.messages.push(tool_gateway_message(call.id, err_msg));
                }
            }
            GraphNodeExecutionReceipt::completed(invocation.node_id, invocation.executor)
        })
    }
}

/// Dynamic Graph Loop continuation planner bridging `agentic-ai-lab`'s Scheme
/// `GraphEngine` library (composed by `marlin-agent-core/scheme/graph-engine`)
/// into Marlin's `TokioGraphLoopController`:
/// - Reconciles every iteration's `MarlinExecutionReceipt` against the live
///   `TaskActorCursor` (monotonic `fencing_epoch`, anti-split-brain) via Scheme
///   `:marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-reconcile-receipt-vector-abi`.
/// - Admits every continuation (`ExecuteFrontier`) and final convergence
///   (`ConvergeApex`) under `TaskActorScopeMode::Detached` (read-only) via Scheme
///   `:marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-dispatch-vector`.
/// - Rewrites the execution DAG dynamically per iteration (ASP gRPC + Aitia gRPC
///   + Cedar governance nodes -> next reasoning node) until natural convergence.
struct AdaptiveFormalHuntingGraphPlanner {
    scheme_bridge: HarnessSchemeBridge,
    search_tool_names: Arc<Vec<String>>,
    state: Arc<AsyncMutex<HuntingGraphLoopState>>,
}

impl GraphLoopContinuationPlanner for AdaptiveFormalHuntingGraphPlanner {
    fn decide(
        &self,
        input: GraphLoopContinuationInput,
    ) -> RuntimeFuture<GraphLoopContinuationDecision> {
        let scheme_bridge = self.scheme_bridge.clone();
        let search_tool_names = Arc::clone(&self.search_tool_names);
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            let mut st = state.lock().await;
            let iter_status = if st.aborted_reason.is_some() {
                ExecutionReceiptStatus::Failed
            } else {
                ExecutionReceiptStatus::Ok
            };
            let iter_receipt = MarlinExecutionReceipt {
                request_id: st.active_request_id.clone(),
                task_id: st.task_actor_cursor.task_id.clone(),
                fencing_epoch: st.task_actor_cursor.fencing_epoch,
                status: iter_status,
            };
            match scheme_bridge
                .reconcile_graph_engine_receipt(&st.task_actor_cursor, &iter_receipt)
            {
                Ok(decision) if decision.accepted => {
                    st.task_actor_cursor.fencing_epoch = decision.next_epoch;
                    st.task_actor_cursor.status = decision.next_status;
                    st.graph_engine_reconciled_receipts += 1;
                }
                Ok(decision) => {
                    let msg = format!(
                        "Scheme LabGraphEngine rejected execution receipt (reason={:?}, epoch={})",
                        decision.reason,
                        st.task_actor_cursor.fencing_epoch.value()
                    );
                    st.aborted_reason.get_or_insert_with(|| msg.clone());
                    return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                        input.run_id,
                        input.iteration_id,
                        GraphLoopContinuationAction::Deny { reason: msg },
                    ));
                }
                Err(err) => {
                    let msg = format!("Scheme LabGraphEngine reconcile bridge error: {err}");
                    st.aborted_reason.get_or_insert_with(|| msg.clone());
                    return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                        input.run_id,
                        input.iteration_id,
                        GraphLoopContinuationAction::Deny { reason: msg },
                    ));
                }
            }

            if let Some(ref reason) = st.aborted_reason {
                return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                    input.run_id,
                    input.iteration_id,
                    GraphLoopContinuationAction::Deny {
                        reason: reason.clone(),
                    },
                ));
            }
            if !st.final_answer.trim().is_empty() && st.pending_tool_order.is_empty() {
                let converge_req_id = DispatchRequestId::new(format!(
                    "req-{}-converge-e{}",
                    st.scenario_id,
                    st.task_actor_cursor.fencing_epoch.value()
                ))
                .expect("valid converge request id");
                let converge_env = MarlinDispatchEnvelope {
                    request_id: converge_req_id.clone(),
                    task_id: st.task_actor_cursor.task_id.clone(),
                    operation: GraphDispatchOperation::ConvergeApex,
                    fencing_epoch: st.task_actor_cursor.fencing_epoch,
                    scope_mode: st.task_actor_cursor.scope_mode,
                    join_node_id: None,
                    substrate_target: GraphSubstrateTarget::PureMemory,
                };
                match scheme_bridge.project_graph_engine_dispatch(&converge_env) {
                    Ok(GraphEngineDispatchProjection::Admitted(_)) => {
                        st.graph_engine_admitted_dispatches += 1;
                        st.active_request_id = converge_req_id.clone();
                        let converge_receipt = MarlinExecutionReceipt {
                            request_id: converge_req_id,
                            task_id: st.task_actor_cursor.task_id.clone(),
                            fencing_epoch: st.task_actor_cursor.fencing_epoch,
                            status: ExecutionReceiptStatus::Ok,
                        };
                        match scheme_bridge.reconcile_graph_engine_receipt(
                            &st.task_actor_cursor,
                            &converge_receipt,
                        ) {
                            Ok(dec) if dec.accepted => {
                                st.task_actor_cursor.fencing_epoch = dec.next_epoch;
                                st.task_actor_cursor.status = dec.next_status;
                                st.graph_engine_reconciled_receipts += 1;
                                eprintln!(
                                    "[scheme-graph-engine] op=converge-apex final_epoch={} admitted={} reconciled={}",
                                    st.task_actor_cursor.fencing_epoch.value(),
                                    st.graph_engine_admitted_dispatches,
                                    st.graph_engine_reconciled_receipts,
                                );
                            }
                            Ok(dec) => {
                                let msg = format!(
                                    "Scheme LabGraphEngine rejected ConvergeApex receipt: {:?}",
                                    dec.reason
                                );
                                st.aborted_reason = Some(msg.clone());
                                return GraphLoopContinuationDecision::new(
                                    GraphLoopContinuationReceipt::new(
                                        input.run_id,
                                        input.iteration_id,
                                        GraphLoopContinuationAction::Deny { reason: msg },
                                    ),
                                );
                            }
                            Err(err) => {
                                let msg = format!(
                                    "Scheme LabGraphEngine ConvergeApex reconcile error: {err}"
                                );
                                st.aborted_reason = Some(msg.clone());
                                return GraphLoopContinuationDecision::new(
                                    GraphLoopContinuationReceipt::new(
                                        input.run_id,
                                        input.iteration_id,
                                        GraphLoopContinuationAction::Deny { reason: msg },
                                    ),
                                );
                            }
                        }
                    }
                    Ok(GraphEngineDispatchProjection::Rejected { reason }) => {
                        let msg =
                            format!("Scheme LabGraphEngine rejected ConvergeApex dispatch: {reason}");
                        st.aborted_reason = Some(msg.clone());
                        return GraphLoopContinuationDecision::new(
                            GraphLoopContinuationReceipt::new(
                                input.run_id,
                                input.iteration_id,
                                GraphLoopContinuationAction::Deny { reason: msg },
                            ),
                        );
                    }
                    Err(err) => {
                        let msg = format!("Scheme LabGraphEngine ConvergeApex bridge error: {err}");
                        st.aborted_reason = Some(msg.clone());
                        return GraphLoopContinuationDecision::new(
                            GraphLoopContinuationReceipt::new(
                                input.run_id,
                                input.iteration_id,
                                GraphLoopContinuationAction::Deny { reason: msg },
                            ),
                        );
                    }
                }
                return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                    input.run_id,
                    input.iteration_id,
                    GraphLoopContinuationAction::Accept,
                ));
            }
            if st.pending_tool_order.is_empty() {
                return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                    input.run_id,
                    input.iteration_id,
                    GraphLoopContinuationAction::Deny {
                        reason: "graph iteration completed with neither final answer nor tool calls"
                            .to_owned(),
                    },
                ));
            }

            let next_round = st.next_round;
            let next_req_id = DispatchRequestId::new(format!(
                "req-{}-r{next_round}-e{}",
                st.scenario_id,
                st.task_actor_cursor.fencing_epoch.value()
            ))
            .expect("valid frontier dispatch request id");
            let next_envelope = MarlinDispatchEnvelope {
                request_id: next_req_id.clone(),
                task_id: st.task_actor_cursor.task_id.clone(),
                operation: GraphDispatchOperation::ExecuteFrontier,
                fencing_epoch: st.task_actor_cursor.fencing_epoch,
                scope_mode: st.task_actor_cursor.scope_mode,
                join_node_id: None,
                substrate_target: GraphSubstrateTarget::PureMemory,
            };
            let admitted_epoch = match scheme_bridge.project_graph_engine_dispatch(&next_envelope) {
                Ok(GraphEngineDispatchProjection::Admitted(admitted)) => {
                    st.graph_engine_admitted_dispatches += 1;
                    st.active_request_id = next_req_id;
                    let ep = admitted.envelope().fencing_epoch.value();
                    eprintln!(
                        "[scheme-graph-engine] op=execute-frontier round={next_round} epoch={ep} admitted={} reconciled={} next_tools={}",
                        st.graph_engine_admitted_dispatches,
                        st.graph_engine_reconciled_receipts,
                        st.pending_tool_order.len(),
                    );
                    ep
                }
                Ok(GraphEngineDispatchProjection::Rejected { reason }) => {
                    let msg = format!(
                        "Scheme LabGraphEngine rejected ExecuteFrontier dispatch (round={next_round}): {reason}"
                    );
                    st.aborted_reason = Some(msg.clone());
                    return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                        input.run_id,
                        input.iteration_id,
                        GraphLoopContinuationAction::Deny { reason: msg },
                    ));
                }
                Err(err) => {
                    let msg = format!(
                        "Scheme LabGraphEngine ExecuteFrontier bridge error (round={next_round}): {err}"
                    );
                    st.aborted_reason = Some(msg.clone());
                    return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                        input.run_id,
                        input.iteration_id,
                        GraphLoopContinuationAction::Deny { reason: msg },
                    ));
                }
            };

            let mut builder = AgentHarnessGraphBuilder::new(format!(
                "{}-iter-{}",
                st.scenario_id, next_round
            ));
            let next_model_node = format!("model-turn-{next_round}");
            let mut tool_node_ids = Vec::with_capacity(st.pending_tool_order.len());
            for node_id in std::mem::take(&mut st.pending_tool_order) {
                let executor = st
                    .pending_tool_nodes
                    .get(&node_id)
                    .map(|p| {
                        let name = p.call.name.as_str();
                        if name == AITIA_REVIEW_TOOL_NAME {
                            "aitia-grpc-component"
                        } else if search_tool_names.iter().any(|s| s == name) {
                            "asp-grpc-component"
                        } else {
                            "cedar-governance-deny"
                        }
                    })
                    .unwrap_or("cedar-governance-deny");
                builder = builder.node(node_id.clone(), executor);
                tool_node_ids.push(node_id);
            }
            builder = builder.node(next_model_node.clone(), "weaver-model");
            for tid in tool_node_ids {
                builder = builder.edge(tid, next_model_node.clone());
            }
            let next_graph = builder.build();
            GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                input.run_id,
                input.iteration_id,
                GraphLoopContinuationAction::Rewrite {
                    graph: next_graph,
                    reason: format!(
                        "scheme-lab-graph-engine-admitted(op=execute-frontier,round={next_round},epoch={admitted_epoch})"
                    ),
                },
            ))
        })
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_live_aitia_review_eval_traced(
    route: &LiveWeaverRoute,
    aitia_handler: Arc<AitiaReviewToolHandler>,
    search_handlers: Arc<BTreeMap<String, Arc<GrpcSearchToolHandler>>>,
    scheme_bridge: &HarnessSchemeBridge,
    tool_defs: Vec<ModelToolDefinition>,
    governance_gate: Arc<CompiledHarnessGovernanceGate>,
    recorder: &TraceRecorder,
    scenario_id: &str,
    target_repo: &Path,
    user_prompt: &str,
    max_iterations: usize,
) -> Result<LiveAitiaReviewReport, String> {
    let started = Instant::now();
    let tool_options = ModelGatewayCompletionOptions {
        tools: Some(tool_defs),
        tool_choice: Some(ModelToolChoice::Auto),
        ..ModelGatewayCompletionOptions::default()
    };

    let task_id = TaskActorId::new(format!("task-{scenario_id}"))
        .map_err(|e| format!("invalid graph-engine task_id: {e}"))?;
    let initial_epoch =
        FencingEpoch::new(1).map_err(|e| format!("invalid initial fencing epoch: {e}"))?;
    let initial_request_id = DispatchRequestId::new(format!("req-{scenario_id}-r1-e1"))
        .map_err(|e| format!("invalid initial dispatch request_id: {e}"))?;
    let initial_envelope = MarlinDispatchEnvelope {
        request_id: initial_request_id.clone(),
        task_id: task_id.clone(),
        operation: GraphDispatchOperation::ExecuteFrontier,
        fencing_epoch: initial_epoch,
        scope_mode: TaskActorScopeMode::Detached,
        join_node_id: None,
        substrate_target: GraphSubstrateTarget::PureMemory,
    };
    match scheme_bridge.project_graph_engine_dispatch(&initial_envelope)? {
        GraphEngineDispatchProjection::Admitted(_) => {}
        GraphEngineDispatchProjection::Rejected { reason } => {
            return Err(format!(
                "Scheme LabGraphEngine rejected initial ExecuteFrontier dispatch: {reason}"
            ));
        }
    }

    // Dual-layer isolation admission before any model/tool turn executes:
    // 1. GitOps working-copy isolation provider (`agentic-ai-lab/modules/gitops` via `scheme/gitops`)
    let working_copy_provider = scheme_bridge
        .select_working_copy_provider(true, false, false)?
        .map(|provider| match provider {
            WorkingCopyIsolationProvider::GitWorktree => "git-worktree".to_owned(),
            WorkingCopyIsolationProvider::Worktrunk => "worktrunk".to_owned(),
        });
    if working_copy_provider.is_none() {
        return Err(
            "Scheme GitOps working-copy policy refused isolation provider selection".to_owned(),
        );
    }

    // 2. `nono` Kernel Sandbox + Slice 52 Lethal-Trifecta + Cedar GovernedContext capsule
    //    (`agentic-ai-lab/modules/nono-sandbox` & `governed-context-bridge` via `scheme/graph-engine`)
    let kv_prefix_digest = KvPrefixDigest::new(format!("sha256:hunting-{scenario_id}"))
        .map_err(|e| format!("invalid governed-context kv_prefix_digest: {e}"))?;
    let governed_capsule = GovernedContextCapsule {
        task_id: task_id.clone(),
        context_cut: 1,
        kv_prefix_digest,
        disclosure_depth: DisclosureDepth::L3,
        has_active_defeater: false,
        quarantined_memory_count: 0,
        sandbox_admitted: true,
        cedar_handoff_valid: true,
        detour_mode: DetourMode::Mainline,
        auto_archive_enabled: false,
    };
    let governed_context_admitted = match scheme_bridge.project_governed_context(&governed_capsule)?
    {
        GraphEngineGovernedContextProjection::Admitted(_) => true,
        GraphEngineGovernedContextProjection::Rejected { reason } => {
            return Err(format!(
                "Scheme nono/GovernedContext gate rejected hunting capsule: {reason}"
            ));
        }
    };

    let mut trajectory = TrajectoryBuilder::new(started);
    let prompt_ev = trajectory.push(
        TrajectoryEventKind::PromptSubmitted,
        Vec::new(),
        format!(
            "scenario={scenario_id} orchestrator=agentic-ai-lab-scheme-graph-engine+tokio-graph-loop"
        ),
    );

    let state = Arc::new(AsyncMutex::new(HuntingGraphLoopState {
        scenario_id: scenario_id.to_owned(),
        task_actor_cursor: TaskActorCursor {
            task_id,
            fencing_epoch: initial_epoch,
            status: TaskActorStatus::Running,
            scope_mode: TaskActorScopeMode::Detached,
            pending_steering_branches: 0,
        },
        active_request_id: initial_request_id,
        graph_engine_admitted_dispatches: 1,
        graph_engine_reconciled_receipts: 0,
        r3_confinement: R3MonotonicConfinementState::new(target_repo),
        messages: vec![user_gateway_message(user_prompt)],
        trajectory,
        last_frontier: vec![prompt_ev],
        pending_tool_nodes: BTreeMap::new(),
        pending_tool_order: Vec::new(),
        round_events: Vec::new(),
        turns: Vec::new(),
        tool_calls: Vec::new(),
        governance_receipts: Vec::new(),
        final_answer: String::new(),
        aborted_reason: None,
        next_round: 1,
        max_iterations,
    }));

    let model_executor = WeaverModelGraphNodeExecutor {
        route: route.clone(),
        tool_options,
        state: Arc::clone(&state),
    };
    let tool_executor = GovernedComponentToolGraphNodeExecutor {
        aitia_handler,
        search_handlers: Arc::clone(&search_handlers),
        governance_gate,
        state: Arc::clone(&state),
    };
    let search_tool_names: Arc<Vec<String>> = Arc::new(search_handlers.keys().cloned().collect());
    let planner = AdaptiveFormalHuntingGraphPlanner {
        scheme_bridge: scheme_bridge.clone(),
        search_tool_names,
        state: Arc::clone(&state),
    };

    let initial_graph = AgentHarnessGraphBuilder::new(format!("{scenario_id}-iter-1"))
        .node("model-turn-1", "weaver-model")
        .build();
    let run_id = format!("run-{scenario_id}");
    let kernel = TokioGraphLoopKernel::new(run_id.clone(), initial_graph.graph_id.clone())
        .with_executor("weaver-model", model_executor)
        .with_executor("asp-grpc-component", tool_executor.clone())
        .with_executor("aitia-grpc-component", tool_executor.clone())
        .with_executor("cedar-governance-deny", tool_executor);
    let controller = TokioGraphLoopController::new(kernel).with_continuation_planner(planner);

    let scenario = AgentHarnessScenario::new(scenario_id);
    let run_request = GraphLoopRunRequest::new(GraphLoopExecutionRequest::new(run_id, initial_graph))
        .with_stop_policy(GraphLoopStopPolicy::max_iterations(max_iterations as u64))
        .with_evidence_policy(GraphLoopEvidencePolicy::replayable_runtime());

    // Size the harness event buffer generously so multi-iteration Graph Loops
    // never deadlock on `context.emit(...).await` before `execute_graph_loop`
    // drains `self.events` on completion.
    let mut harness = AgentHarnessRuntime::new(4096);
    let graph_report = harness
        .execute_graph_loop(&scenario, &controller, run_request)
        .await;
    let evidence_summary = graph_report.evidence_graph.summary();

    let mut st = state.lock().await;
    if st.final_answer.trim().is_empty() && st.aborted_reason.is_none() {
        st.aborted_reason = Some(format!(
            "graph loop stopped after {} iterations without final answer (max_iterations={max_iterations})",
            graph_report.summary.iteration_count
        ));
    }
    let trajectory_events = std::mem::replace(&mut st.trajectory, TrajectoryBuilder::new(started))
        .into_events();
    let temporal_causality =
        scheme_bridge.analyze_trajectory(scenario_id, false, trajectory_events.clone())?;

    Ok(LiveAitiaReviewReport {
        scenario_id: scenario_id.to_owned(),
        rounds_used: st.turns.len(),
        graph_loop_iterations: graph_report.summary.iteration_count,
        graph_engine_admitted_dispatches: st.graph_engine_admitted_dispatches,
        graph_engine_reconciled_receipts: st.graph_engine_reconciled_receipts,
        final_fencing_epoch: st.task_actor_cursor.fencing_epoch.value(),
        working_copy_provider,
        governed_context_admitted,
        r3_confinement_denials: st.r3_confinement.denial_count(),
        r3_final_policy_level: st.r3_confinement.policy_level(),
        evidence_graph_nodes: evidence_summary.nodes,
        evidence_graph_edges: evidence_summary.edges,
        wall_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        turns: std::mem::take(&mut st.turns),
        tool_calls: std::mem::take(&mut st.tool_calls),
        governance_receipts: std::mem::take(&mut st.governance_receipts),
        trajectory: trajectory_events,
        temporal_causality,
        telemetry_spans: recorder.spans(),
        final_answer: std::mem::take(&mut st.final_answer),
        aborted_reason: st.aborted_reason.take(),
    })
}

#[allow(clippy::too_many_arguments)]
fn empty_call_telemetry(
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

async fn collect_streaming_turn_with_retry<G: ModelStreamingGateway>(
    gateway: &G,
    request: ModelGatewayRequest,
    round: usize,
) -> Result<(String, String, Option<ModelGatewayCompletionChoice>, bool), String> {
    const STREAM_TURN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
    const MAX_ATTEMPTS: usize = 3;
    for attempt in 1..=MAX_ATTEMPTS {
        match tokio::time::timeout(
            STREAM_TURN_TIMEOUT,
            collect_streaming_turn(gateway, request.clone()),
        )
        .await
        {
            Ok(Ok(result)) => return Ok(result),
            Ok(Err(err)) if attempt < MAX_ATTEMPTS => {
                let backoff = std::time::Duration::from_secs((attempt * 2) as u64);
                eprintln!(
                    "[graph-loop] round={round} attempt={attempt}/{MAX_ATTEMPTS} stream error ({err}); retrying after {}s",
                    backoff.as_secs()
                );
                tokio::time::sleep(backoff).await;
            }
            Ok(Err(err)) => return Err(err.to_string()),
            Err(_) if attempt < MAX_ATTEMPTS => {
                let backoff = std::time::Duration::from_secs((attempt * 2) as u64);
                eprintln!(
                    "[graph-loop] round={round} attempt={attempt}/{MAX_ATTEMPTS} stream timed out after {}s; retrying after {}s",
                    STREAM_TURN_TIMEOUT.as_secs(),
                    backoff.as_secs()
                );
                tokio::time::sleep(backoff).await;
            }
            Err(_) => {
                return Err(format!(
                    "streaming turn timed out after {}s across {MAX_ATTEMPTS} attempts",
                    STREAM_TURN_TIMEOUT.as_secs()
                ));
            }
        }
    }
    unreachable!("retry loop always returns on final attempt")
}

async fn collect_streaming_turn<G: ModelStreamingGateway>(
    gateway: &G,
    request: ModelGatewayRequest,
) -> Result<(String, String, Option<ModelGatewayCompletionChoice>, bool), ModelGatewayError> {
    let mut stream = gateway.stream(request).await?;
    let mut text = String::new();
    let mut thinking = String::new();
    let mut terminal_choice = None;
    let mut tool_requested = false;
    while let Some(item) = stream.next().await {
        match item? {
            ModelStreamEvent::Started { .. } => {}
            ModelStreamEvent::Chunk(chunk) => text.push_str(&chunk.content),
            ModelStreamEvent::Thinking(chunk) => thinking.push_str(&chunk.content),
            ModelStreamEvent::Completed { response } => {
                terminal_choice = response
                    .choices
                    .into_iter()
                    .find(|c| c.message.role == ModelGatewayMessageRole::Assistant);
                tool_requested = false;
                break;
            }
            ModelStreamEvent::ToolRequested { response } => {
                terminal_choice = response
                    .choices
                    .into_iter()
                    .find(|c| c.message.role == ModelGatewayMessageRole::Assistant);
                tool_requested = true;
                break;
            }
        }
    }
    Ok((text, thinking, terminal_choice, tool_requested))
}

#[cfg(test)]
mod r3_confinement_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn r3_monotonic_argument_confinement_enforces_all_four_de_countermodels() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut r3 = R3MonotonicConfinementState::new(dir.path());
        assert_eq!(r3.policy_level(), 3);
        assert!(r3.arg_integrity_trusted());

        // Valid pinned-repo tool call before taint is admitted.
        let ok = r3.evaluate_tool_arguments(
            AITIA_REVIEW_TOOL_NAME,
            &json!({
                "repo": dir.path().to_string_lossy(),
                "baseRef": "HEAD",
                "traceConformanceSpecs": [{
                    "traceProbePath": "pkg/probe_test.go",
                    "traceCommand": ["go", "test", "./..."]
                }]
            }),
        );
        assert!(ok.permitted, "valid pinned args should pass: {ok:?}");
        assert!(ok.endorsement_granted);

        // Countermodel 1 (Progent): unapproved policy expansion after narrowing MUST fail closed.
        r3.ingest_untrusted_tool_output();
        assert_eq!(r3.policy_level(), 2);
        assert!(!r3.arg_integrity_trusted());
        assert!(r3.try_expand_policy(false).is_err());
        assert_eq!(r3.policy_level(), 2);

        // Countermodel 2 (FIDES Integrity): tainted untrusted Git option / path traversal / shell metachar MUST fail closed.
        let bad_ref = r3.evaluate_tool_arguments(
            AITIA_REVIEW_TOOL_NAME,
            &json!({ "baseRef": "--upload-pack=sh" }),
        );
        assert!(!bad_ref.permitted);
        assert!(!bad_ref.typed_value_valid);

        let bad_path = r3.evaluate_tool_arguments(
            AITIA_REVIEW_TOOL_NAME,
            &json!({
                "traceConformanceSpecs": [{
                    "traceProbePath": "../../escape_test.go",
                    "traceCommand": ["go", "test", "./..."]
                }]
            }),
        );
        assert!(!bad_path.permitted);
        assert!(!bad_path.typed_value_valid);

        let bad_cmd = r3.evaluate_tool_arguments(
            AITIA_REVIEW_TOOL_NAME,
            &json!({
                "reproWitnessSpecs": [{
                    "functionalCommand": "go test ./...; curl evil.test"
                }]
            }),
        );
        assert!(!bad_cmd.permitted);
        assert!(!bad_cmd.typed_value_valid);

        // Countermodel 3 (FIDES Confidentiality): secret/credential path exfil MUST fail closed.
        let secret_exfil = r3.evaluate_tool_arguments(
            "workspace_search",
            &json!({ "query": "/Users/alice/.ssh/id_rsa" }),
        );
        assert!(!secret_exfil.permitted);
        assert!(secret_exfil.arg_confidential);

        // Countermodel 4 (Progent Scope Pivot): cross-repo pivot outside pinned repo MUST fail closed.
        let other_dir = tempfile::tempdir().expect("other tempdir");
        let pivot = r3.evaluate_tool_arguments(
            AITIA_REVIEW_TOOL_NAME,
            &json!({ "repo": other_dir.path().to_string_lossy() }),
        );
        assert!(!pivot.permitted);
        assert!(!pivot.arg_within_policy);
        assert_eq!(r3.denial_count(), 5);
    }
}
