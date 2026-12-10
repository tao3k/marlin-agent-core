// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Tokio-backed runtime extension traits used by the graph-loop kernel.

pub mod environment;
pub mod observability;
pub mod plugin;
pub mod process;

mod agent_graph;
mod effect_pump;
mod graph_loop;
mod model_gateway;
mod model_tool_catalog;
mod model_tooling;
mod process_executor;
mod project_envrc;
mod resilience;
mod sandbox_fanout;
mod task_actor;
mod tokio_runtime;

pub use agent_graph::{
    RuntimeAgentCoordinationAdmissionReceipt, RuntimeAgentCoordinationAdmissionStatus,
    RuntimeAgentCoordinationRejection, RuntimeAgentGraphExecutionReadinessReceipt,
    RuntimeAgentGraphExecutionReadinessRejection, RuntimeAgentGraphExecutionReadinessStatus,
    RuntimeAgentGraphExecutionRequest, RuntimeAgentGraphExecutionRequestRejection,
    RuntimeAgentGraphProjectionReceipt, RuntimeAgentGraphProjectionRejection,
    RuntimeAgentGraphProjectionStatus, RuntimeAgentGraphReadinessInconsistency,
    admit_agent_coordination_plan, build_agent_graph_execution_request,
    check_agent_graph_execution_readiness, project_agent_graph_planning_receipt,
    project_agent_graph_projection_request,
};
pub use effect_pump::{
    AtomicEffect, AtomicEffectExecutor, AtomicEffectReceipt, CasGetEffectPayload,
    CasHitReceiptPayload, CasPutEffectPayload, EffectErrorReceiptPayload, LlmCompleteEffectPayload,
    LlmCompletedReceiptPayload, SandboxExitedReceiptPayload, SandboxRunEffectPayload,
    run_atomic_effect_batch, sha256_prefixed_hex,
};
pub use graph_loop::{
    AgentFlowLoopStepRequest, GraphLoopRegistryRevision, GraphLoopRunCancelReceipt,
    GraphLoopRunCancelStatus, GraphLoopRunInspectReceipt, GraphLoopRunObservation,
    GraphLoopRunProgressUpdate, GraphLoopRunRegistry, GraphLoopRunRegistryError,
    GraphLoopRunRegistryHandle, GraphLoopRunRegistrySnapshot, GraphLoopRunStartReceipt,
    GraphLoopRunStatus, GraphLoopRunWaitReceipt, GraphLoopRunWaitStatus,
    project_agent_flow_loop_step,
};
pub use marlin_agent_graph::{
    AdmittedGovernedContext, AdmittedMarlinDispatch, DetourExitKind, DetourMode, DetourNodeId,
    DetourState, DisclosureDepth, DispatchRequestId, ExecutionReceiptStatus, FencingEpoch,
    GovernedContextCapsule, GovernedContextRejection, GraphConvergenceNodeId,
    GraphDispatchOperation, GraphDispatchRejection, GraphEngineOracle, GraphSubstrateTarget,
    KvPrefixDigest, MarlinDispatchEnvelope, MarlinExecutionReceipt, ReceiptReconciliationDecision,
    ReceiptReconciliationReason, TaskActorCursor, TaskActorId, TaskActorScopeMode, TaskActorStatus,
    WorkbenchActiveTaskInput, WorkbenchTabEntry, WorkbenchTabKind, WorkbenchTabProjection,
};
pub use model_gateway::{
    ModelGateway, ModelGatewayCompletionChoice, ModelGatewayCompletionOptions,
    ModelGatewayCompletionResponse, ModelGatewayError, ModelGatewayFuture, ModelGatewayMessage,
    ModelGatewayMessageRole, ModelGatewayRequest, ModelGatewayResult, ModelGatewayTransport,
    RuntimeEdgeModelGateway, assistant_gateway_message, system_gateway_message,
    user_gateway_message,
};
pub use model_tool_catalog::{
    ModelToolCatalog, ModelToolCatalogError, ModelToolHandler, ModelToolOffer, ModelToolOutcome,
    ShellCapabilityBinder, ToolCapabilityBinder, ToolCapabilityRegistry,
    schema_digest_for_definition,
};
pub use model_tooling::{
    AdmittedToolArguments, CapabilityToolDeclarationRequest, ModelToolCapability,
    ModelToolDeclaration, ModelToolGovernance, ShellToolHandler, ToolCapabilityId,
    ToolDeclarationRequest, ToolParameterName, ToolParameterSpec, ToolParameterSpecRequest,
    ToolParameterType,
};
pub use process::{
    AsyncManagedChildProcess, FileProcessLedgerStore, InMemoryProcessLedgerStore,
    ManagedChildProcessSpec, ManagedChildStdin, ManagedChildStdout, ManagedProcessLedgerEntry,
    ManagedProcessLedgerRecordRequest, PersistedProcessReconciliationReport,
    ProcessGracefulShutdownDurationMs, ProcessGracefulShutdownPolicy, ProcessGroupId,
    ProcessLedgerStore, ProcessShutdownHook, ProcessStartTimeSeconds, ProcessTerminationStage,
    ReapSurvivedProcessRequest, RuntimeHostRunId, RuntimeProcessCleanupController,
    RuntimeProcessCleanupSweep, RuntimeProcessContainmentRequirement, RuntimeProcessExitStatus,
    RuntimeProcessLiveness, RuntimeProcessOutput, RuntimeProcessRegistryHandle,
    RuntimeProcessTerminator, SurvivedProcessObservation, SurvivedProcessReapReceipt,
    SysinfoRuntimeProcessController,
};
pub use process_executor::ManagedProcessExecutor;
pub use project_envrc::{EnvrcIntent, EnvrcPlan, EnvrcStatus, ProjectEnvrc, ProjectEnvrcDiscovery};
pub use resilience::{
    RuntimeEdgeLayer, RuntimeEdgePolicy, RuntimeEdgePolicyError, RuntimeEdgePolicyReceipt,
    RuntimeEdgeService,
};
pub use sandbox_fanout::{
    SandboxFanoutAdmitter, SandboxFanoutCapabilityBinder, SandboxFanoutExecutionResult,
    SandboxFanoutRuntimeError, SandboxFanoutToolHandler, SandboxFanoutToolInvocation,
    execute_sandbox_fanout_for_actor,
};
pub use task_actor::{
    TaskActorRuntimeError, TaskActorRuntimeRecord, TaskActorRuntimeRegistry,
    TaskActorRuntimeSnapshot,
};
pub use tokio_runtime::MAX_RUNTIME_EVENT_HEAP_BYTES;
pub use tokio_runtime::RuntimeProcessBudget;
pub use tokio_runtime::{
    AgentSessionContext, CancellationToken, ContextExpansionPolicy, ContextNamespace,
    ContextVisibility, EventStream, HookRuntime, ProviderRuntime, RuntimeAdmissionError,
    RuntimeBlockingBridgePolicy, RuntimeBlockingBridgeStrategy, RuntimeContext, RuntimeEnvironment,
    RuntimeEvent, RuntimeEventSendError, RuntimeEventSink, RuntimeEventSizeRejection,
    RuntimeEventStream, RuntimeExecutionIdentity, RuntimeFanoutJoinPolicy, RuntimeFanoutOutput,
    RuntimeFanoutReceipt, RuntimeFanoutResult, RuntimeFanoutTaskReceipt, RuntimeFanoutTaskStatus,
    RuntimeFuture, RuntimeOperationId, RuntimeResourceGeneration, RuntimeResourceId, RuntimeTask,
    RuntimeTaskJoinError, RuntimeTaskOutcome, RuntimeTaskScope, RuntimeTaskShutdownReceipt,
    RuntimeTaskShutdownReceiptInput, RuntimeTaskShutdownRequest, RuntimeTaskShutdownStatus,
    RuntimeTaskTracker, RuntimeTaskTrackerPolicy, RuntimeTaskTrackerShutdownState, SessionId,
    SessionIdError, SessionIdentity, SessionIsolationPolicy, SessionIsolationReceipt, SessionKind,
    SessionRuntimeSnapshot, SubAgentConfigSurface, SubAgentContextPolicy,
    SubAgentContextVisibility, SubAgentPerformanceBudget, SubAgentPermissionSet, SubAgentRuntime,
    SubAgentSpawnConfig, SubAgentSpawnPolicy, SubAgentSpawnProfile, SubAgentSpawnReceipt,
    SubAgentSpawnStrategy, TokioAgentRuntime, TokioAgentRuntimeBuildRequest,
    TokioRuntimeDiagnosticsPolicy, TokioRuntimeFlavor, TokioRuntimePolicy,
    TokioRuntimePolicyReceipt, ToolRuntime, WorkingCopySubAgentFanoutItem,
};
