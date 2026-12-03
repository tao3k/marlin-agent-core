// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Public entrypoints and Graph-Loop orchestration setup for Aitia review & hunting.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::Instant;

use marlin_agent_gitops::working_copy::WorkingCopyIsolationProvider;
use marlin_agent_graph::{
    DetourMode, DisclosureDepth, DispatchRequestId, FencingEpoch, GovernedContextCapsule,
    GraphDispatchOperation, GraphSubstrateTarget, KvPrefixDigest, MarlinDispatchEnvelope,
    TaskActorCursor, TaskActorId, TaskActorScopeMode, TaskActorStatus,
};
use marlin_agent_kernel::{TokioGraphLoopController, TokioGraphLoopKernel};
use marlin_agent_protocol::{
    GraphLoopEvidencePolicy, GraphLoopExecutionRequest, GraphLoopRunRequest, GraphLoopStopPolicy,
    ModelEndpoint, ModelGatewayCompletionOptions, ModelToolChoice, ModelToolDefinition,
    user_gateway_message,
};
use marlin_agent_runtime::{
    ModelToolCapability, ModelToolDeclaration, TokioAgentRuntime, TokioAgentRuntimeBuildRequest,
};
use marlin_agent_search_engine::{
    SearchDslSessionId, WorkspaceIndexConfig, WorkspaceSearchIndex,
    open_or_build_workspace_index_safe,
};
use marlin_agent_stream::ModelStreamingGateway;
use marlin_agent_tooling::{
    AitiaReviewToolHandler, AitiaSidecarGrpcClient, GrpcSearchToolHandler,
    LoopbackSearchGrpcServer, SearchGatewayService, tool_schema_entries_from_declarations,
};
use marlin_gerbil_scheme::{
    GraphEngineDispatchProjection, GraphEngineGovernedContextProjection,
};
use tokio::sync::Mutex as AsyncMutex;
use tracing::Instrument;
use tracing::instrument::WithSubscriber;

use crate::live_weaver::artifacts::TrajectoryBuilder;
use crate::live_weaver::config::LiveWeaverRoute;
use crate::live_weaver::governance::CompiledHarnessGovernanceGate;
use crate::live_weaver::runner::TrajectoryEventKind;
use crate::live_weaver::scheme_bridge::HarnessSchemeBridge;
use crate::{AgentHarnessGraphBuilder, AgentHarnessRuntime, AgentHarnessScenario, TraceRecorder};

use super::model_executor::WeaverModelGraphNodeExecutor;
use super::org_driver::OrgWorkgraphDriver;
use super::planner::AdaptiveFormalHuntingGraphPlanner;
use super::policy::{
    aitia_dual_component_hunting_readonly_governance_policy,
    aitia_review_readonly_governance_policy,
};
use super::r3_confinement::R3MonotonicConfinementState;
use super::tool_executor::GovernedComponentToolGraphNodeExecutor;
use super::types::{HuntingGraphLoopState, LiveAitiaReviewReport};

/// Run a bounded live Weaver LLM tool-calling evaluation against
/// `aitia serve-marlin-grpc` through Marlin's production [`AitiaReviewToolHandler`].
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
    run_live_aitia_review_eval_traced(
        route.endpoint.clone(),
        Arc::clone(&route.gateway),
        aitia_handler,
        Arc::new(BTreeMap::new()),
        scheme_bridge,
        vec![tool_def],
        Arc::new(governance_gate),
        &recorder,
        scenario_id,
        default_repo,
        user_prompt,
        None,
        max_rounds.clamp(1, 16),
    )
    .instrument(scenario_span)
    .with_subscriber(recorder.clone())
    .await
}

/// Run Marlin's declarative `.org` + Scheme `OrgContextSession` progressive
/// formal verification workflow (ZERO hardcoded coaching prompts in Rust).
#[allow(clippy::too_many_arguments)]
pub async fn run_live_org_driven_formal_verification(
    route: &LiveWeaverRoute,
    client: &AitiaSidecarGrpcClient,
    scheme_bridge: &HarnessSchemeBridge,
    scenario_id: &str,
    target_repo: &Path,
    external_vault_dir: Option<&Path>,
    workgraph_org_path: &Path,
    max_rounds: usize,
) -> Result<LiveAitiaReviewReport, String> {
    run_org_driven_formal_verification_with_gateway(
        route.endpoint.clone(),
        Arc::clone(&route.gateway),
        client,
        scheme_bridge,
        scenario_id,
        target_repo,
        external_vault_dir,
        workgraph_org_path,
        max_rounds,
    )
    .await
}

/// Generic entry point driving Marlin's `.org` + Scheme `OrgContextSession`
/// progressive formal verification loop over any [`ModelStreamingGateway`].
#[allow(clippy::too_many_arguments)]
pub async fn run_org_driven_formal_verification_with_gateway<G: ModelStreamingGateway>(
    endpoint: ModelEndpoint,
    gateway: Arc<G>,
    client: &AitiaSidecarGrpcClient,
    scheme_bridge: &HarnessSchemeBridge,
    scenario_id: &str,
    target_repo: &Path,
    external_vault_dir: Option<&Path>,
    workgraph_org_path: &Path,
    max_rounds: usize,
) -> Result<LiveAitiaReviewReport, String> {
    let mut org_driver =
        OrgWorkgraphDriver::from_org_file(workgraph_org_path, target_repo, external_vault_dir)?;
    let initial_org_context = org_driver.solve_and_render(scheme_bridge)?;
    run_dual_component_with_gateway(
        endpoint,
        gateway,
        client,
        scheme_bridge,
        scenario_id,
        target_repo,
        external_vault_dir,
        &initial_org_context,
        Some(org_driver),
        max_rounds,
    )
    .await
}

/// Run Marlin's Dual-Component Adaptive Formal Hunting loop over any
/// TOML-configured [`LiveWeaverRoute`].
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
    run_adaptive_formal_hunting_with_gateway(
        route.endpoint.clone(),
        Arc::clone(&route.gateway),
        client,
        scheme_bridge,
        scenario_id,
        target_repo,
        external_vault_dir,
        user_prompt,
        max_rounds,
    )
    .await
}

/// Generic entry point driving Marlin's full 8-layer Adaptive Formal Hunting
/// Graph Loop against any [`ModelStreamingGateway`].
#[allow(clippy::too_many_arguments)]
pub async fn run_adaptive_formal_hunting_with_gateway<G: ModelStreamingGateway>(
    endpoint: ModelEndpoint,
    gateway: Arc<G>,
    client: &AitiaSidecarGrpcClient,
    scheme_bridge: &HarnessSchemeBridge,
    scenario_id: &str,
    target_repo: &Path,
    external_vault_dir: Option<&Path>,
    user_prompt: &str,
    max_rounds: usize,
) -> Result<LiveAitiaReviewReport, String> {
    run_dual_component_with_gateway(
        endpoint,
        gateway,
        client,
        scheme_bridge,
        scenario_id,
        target_repo,
        external_vault_dir,
        user_prompt,
        None,
        max_rounds,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_dual_component_with_gateway<G: ModelStreamingGateway>(
    endpoint: ModelEndpoint,
    gateway: Arc<G>,
    client: &AitiaSidecarGrpcClient,
    scheme_bridge: &HarnessSchemeBridge,
    scenario_id: &str,
    target_repo: &Path,
    external_vault_dir: Option<&Path>,
    initial_user_context: &str,
    org_driver: Option<OrgWorkgraphDriver>,
    max_rounds: usize,
) -> Result<LiveAitiaReviewReport, String> {
    let aitia_tool_def = client.get_tool_definition()?;
    let governance_gate = CompiledHarnessGovernanceGate::compile(
        aitia_dual_component_hunting_readonly_governance_policy(),
    )?;
    let recorder = TraceRecorder::new();
    let scenario_span = tracing::info_span!(
        "harness.adaptive_formal_hunting.run",
        scenario.id = scenario_id,
        model.provider = endpoint.provider.as_str(),
        model.id = endpoint.model.as_str(),
    );
    let (search_server, runtime_owner, shared_index, search_handlers, mut tool_defs) =
        spawn_hunting_asp_search_server(scheme_bridge, target_repo, external_vault_dir)?;
    tool_defs.push(aitia_tool_def);

    let aitia_handler = Arc::new(
        AitiaReviewToolHandler::new(
            client.clone(),
            target_repo.to_path_buf(),
            external_vault_dir.map(Path::to_path_buf),
        )
        .with_workspace_index(shared_index),
    );
    let report = run_live_aitia_review_eval_traced(
        endpoint,
        gateway,
        aitia_handler,
        Arc::new(search_handlers),
        scheme_bridge,
        tool_defs,
        Arc::new(governance_gate),
        &recorder,
        scenario_id,
        target_repo,
        initial_user_context,
        org_driver,
        max_rounds.clamp(1, 24),
    )
    .instrument(scenario_span)
    .with_subscriber(recorder.clone())
    .await;

    drop(search_server);
    drop(runtime_owner);
    report
}

type AspHuntingComponents = (
    LoopbackSearchGrpcServer,
    TokioAgentRuntime,
    Arc<RwLock<WorkspaceSearchIndex>>,
    BTreeMap<String, Arc<GrpcSearchToolHandler>>,
    Vec<ModelToolDefinition>,
);

fn spawn_hunting_asp_search_server(
    scheme_bridge: &HarnessSchemeBridge,
    target_repo: &Path,
    external_vault_dir: Option<&Path>,
) -> Result<AspHuntingComponents, String> {
    let search_decls: Vec<ModelToolDeclaration> = scheme_bridge
        .project_tooling_declarations()?
        .into_iter()
        .filter(|decl| decl.capability() == ModelToolCapability::Search)
        .collect();
    if search_decls.is_empty() {
        return Err(
            "Scheme ToolingCatalogValue does not declare any read-only `search` capability tools"
                .to_owned(),
        );
    }
    let snapshot_path = external_vault_dir
        .unwrap_or(target_repo)
        .join(".marlin-asp-hunting-index.json");
    let shared_index = Arc::new(RwLock::new(open_or_build_workspace_index_safe(
        target_repo,
        &snapshot_path,
        WorkspaceIndexConfig::default(),
    )));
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

    let mut search_handlers = BTreeMap::new();
    let mut tool_defs = Vec::with_capacity(search_decls.len() + 1);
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
    Ok((
        search_grpc_server,
        runtime_owner,
        shared_index,
        search_handlers,
        tool_defs,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn run_live_aitia_review_eval_traced<G: ModelStreamingGateway>(
    endpoint: ModelEndpoint,
    gateway: Arc<G>,
    aitia_handler: Arc<AitiaReviewToolHandler>,
    search_handlers: Arc<BTreeMap<String, Arc<GrpcSearchToolHandler>>>,
    scheme_bridge: &HarnessSchemeBridge,
    tool_defs: Vec<ModelToolDefinition>,
    governance_gate: Arc<CompiledHarnessGovernanceGate>,
    recorder: &TraceRecorder,
    scenario_id: &str,
    target_repo: &Path,
    user_prompt: &str,
    org_driver: Option<OrgWorkgraphDriver>,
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
        sticky_de_config: super::sticky_config::StickyDeSessionConfig::default(),
        org_driver,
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
        final_answer_emitted: false,
        aborted_reason: None,
        next_round: 1,
        max_iterations,
    }));

    let model_executor = WeaverModelGraphNodeExecutor {
        endpoint,
        gateway,
        tool_options,
        scheme_bridge: scheme_bridge.clone(),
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
    if !st.final_answer_emitted && !st.final_answer.trim().is_empty() {
        let chars = st.final_answer.chars().count();
        let parents = st.last_frontier.clone();
        let final_ev = st.trajectory.push(
            TrajectoryEventKind::FinalAnswerProduced,
            parents,
            format!("chars={chars}"),
        );
        st.last_frontier = vec![final_ev];
        st.final_answer_emitted = true;
    }
    let trajectory_events = std::mem::replace(&mut st.trajectory, TrajectoryBuilder::new(started))
        .into_events();
    let temporal_causality =
        scheme_bridge.analyze_trajectory(scenario_id, false, trajectory_events.clone())?;

    let (
        org_workgraph_digest,
        org_discharged_obligations,
        org_unsatisfied_obligations,
        org_progressive_solves,
        org_triggered_facets,
        org_writeback_path,
        org_writeback_done_count,
    ) = st.org_driver.as_ref().map_or(
        (None, Vec::new(), Vec::new(), 0, Vec::new(), None, 0),
        OrgWorkgraphDriver::summary,
    );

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
        org_workgraph_digest,
        org_discharged_obligations,
        org_unsatisfied_obligations,
        org_progressive_solves,
        org_triggered_facets,
        org_writeback_path,
        org_writeback_done_count,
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

