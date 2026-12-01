// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Minimal HTTP/2 `tonic` gRPC transport (`marlin.search.v1.SearchGateway`) and
//! razor-thin `ToolRuntime` client replacing ad hoc cross-layer search glue.

mod client;
pub mod component_audit;
pub mod consult_pipeline;
mod frontier;
pub mod frontier_adapter;
pub mod grounded_executor;
pub mod grounding_gate;
mod index_handle;
pub mod kontinuum_bridge;
pub mod peer_coordinator;
pub mod proto;
mod service;
pub mod structural_drift;

pub use client::{
    GrpcSearchToolHandler, LoopbackSearchGrpcServer, declaration_from_tool_schema_entry,
    tool_schema_entries_from_declarations,
};
pub use component_audit::{
    AuditComponent, ComponentAuditCallRecord, DeltaTailUpdateOutcome, ModuleDependencyEdge,
    PartitionedAuditOutcome, PartitionedAuditRequest, partition_modules_by_dependency_edges,
    render_component_audit_prompt,
};
pub use consult_pipeline::{
    AsyncConsultDispatchRequest, AsyncFrontierConsultPipeline, ConsultDispatchOutcome,
    ConsultPipelineMetrics, FrontierConsultReply, FrontierConsultSettled,
    PendingFrontierConsultHandle, TtlWindowActionKind,
};
pub use frontier_adapter::{
    AnthropicFrontierConfig, AnthropicFrontierConsultClient, CompactionOutcome,
    DEFAULT_FRONTIER_MAX_TOKENS, DEFAULT_FRONTIER_PROVIDER, DEFAULT_FRONTIER_TIMEOUT,
    ENV_ANTHROPIC_API_KEY, ENV_ANTHROPIC_AUTH_TOKEN, ENV_ANTHROPIC_BASE_URL, ENV_ANTHROPIC_MODEL,
    ENV_MARLIN_FRONTIER_MAX_TOKENS, ENV_MARLIN_FRONTIER_PROVIDER, ENV_MARLIN_FRONTIER_TIMEOUT_MS,
    EpochCompactionGovernor, FrontierUsageTelemetry, GovernorMetrics, OraclePromotionRequest,
    OracleVerdict, render_distilled_packet_prompt,
};
pub use grounded_executor::{
    GroundedConsultationExecutor, GroundedExecutorMetrics, GroundedTurnOutcome,
    GroundedTurnRequest,
};
pub use grounding_gate::{
    Arm2ComparisonInput, Arm2ComparisonMetrics, CampaignDisposition, CampaignEnvelopePolicy,
    CampaignEvaluationResult, ExecutionRouteDecision, FactCheckSpec, GroundingReport,
    GroundingVerdict, LocalModelTrustScope, RawEvidenceSpan, TaskDifficultyClass,
    VerbatimEvidenceGrounder, evaluate_campaign_disposition, select_difficulty_route,
};
pub use index_handle::SearchGatewayIndexHandle;
pub use kontinuum_bridge::{
    ClaimKind, ConsultationAction, ConsultationCapability, ConsultationRouteRequest,
    ConsultationRouteResponse, CustodyStatsResponse, DEFAULT_MAX_RESPONSE_BYTES, DEFAULT_TIMEOUT,
    DistilledFrontierPacket, ENV_KONTINUUM_GRAPH_KV_MAX_RESPONSE_BYTES,
    ENV_KONTINUUM_GRAPH_KV_TIMEOUT_MS, ENV_KONTINUUM_GRAPH_KV_URL, EpochSnapshotResponse,
    FrontierWritebackRequest, FrontierWritebackResponse, KontinuumBridgeConfig,
    KontinuumBridgeError, KontinuumGraphKvHttpClient, KontinuumLoopbackEndpoint,
    LiveSessionFactBindingRequest, LiveSessionFactBindingResponse, PeerTaskClaimRequest,
    PeerTaskClaimResponse, ReconcileInvalidationsRequest, ReconcileReclaimResponse,
    SharedFeedbackConflict, SharedFeedbackEntry, SharedFeedbackResponse, TtlCoalescerStatsResponse,
    TtlEnqueueRequest, TtlKeepaliveAction, TtlKeepaliveRequest, TtlKeepaliveResponse,
    TtlWindowDecision, WritebackTier,
};
pub use peer_coordinator::{
    BridgeDriftMetrics, EpochCompactResponse, EpochIngestRequest, EpochIngestResponse,
    EpochRenderContextResponse, FindingId, LiveSessionId, OptimalEpochPeriodResponse,
    PeerAdvisoryWritebackRequest, PeerId, PeerSessionCoordinator, PeerTaskCommitResponse, TaskId,
};
pub use structural_drift::{
    WorkspaceDriftReconcileReport, WorkspaceStructuralDrift, WorkspaceStructuralSnapshot,
};
pub use proto::search_gateway_client::SearchGatewayClient;
pub use proto::search_gateway_server::SearchGatewayServer;
pub use proto::{
    EvidenceFrontier, GetToolSchemaRequest, GetToolSchemaResponse, ResetSessionRequest,
    ResetSessionResponse, SearchStepRequest, SearchStepResponse, ToolParameterEntry,
    ToolSchemaEntry,
};
pub use service::{
    AsyncSearchDslSessionFuture, AsyncSearchDslSessionRunner, SearchGatewayService,
    SessionConsultationRequest,
};
