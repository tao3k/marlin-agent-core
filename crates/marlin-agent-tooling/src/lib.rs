// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Native Scheme tooling projection and minimal HTTP/2 `tonic` gRPC search
//! gateway connecting declared capabilities to Marlin's `ModelToolCatalog`.

pub mod aitia_review_tool;
#[cfg(feature = "grpc")]
mod brute_search;
#[cfg(feature = "grpc")]
pub mod grpc_search;
mod projection;
mod sandbox_fanout_projection;
#[cfg(feature = "grpc")]
mod search_scheduler;

pub use aitia_review_tool::{
    AITIA_REVIEW_CAPABILITY_ID, AITIA_REVIEW_TOOL_NAME, AitiaGrpcRawResponse, AitiaMagitFinding,
    AitiaMagitOverlaySummary, AitiaMagitReviewSnapshot, AitiaReviewCapabilityBinder,
    AitiaReviewToolHandler, AitiaSidecarGrpcClient, ManagedAitiaSidecarServer,
    OPEN_EDB_REVIEW_SUMMARY_SCHEMA, OpenEdbReviewSummary, OpenEdbSignalEvidence,
    aitia_review_capability_id, extract_open_edb_review_summary_from_index,
    summarize_open_edb_review_signals,
};
#[cfg(feature = "grpc")]
pub use grpc_search::{
    AsyncSearchDslSessionFuture, AsyncSearchDslSessionRunner, GrpcSearchToolHandler,
    LoopbackSearchGrpcServer, SearchGatewayClient, SearchGatewayIndexHandle, SearchGatewayServer,
    SearchGatewayService, declaration_from_tool_schema_entry,
    tool_schema_entries_from_declarations,
};
#[cfg(feature = "grpc")]
pub use projection::{
    GrpcSearchCapabilityBinder, catalog_from_declarations_with_grpc_search,
    default_grpc_capability_registry,
};
pub use projection::{
    SharedWorkspaceSearchIndex, ToolingProjectionError, catalog_from_declarations_with_registry,
    decode_tooling, project_linked, register_aitia_review_capability,
    register_aitia_review_capability_with_index, register_sandbox_fanout_capability,
};
pub use sandbox_fanout_projection::{
    decode_sandbox_fanout_dispatch, project_sandbox_fanout_linked,
};
#[cfg(feature = "grpc")]
pub use search_scheduler::{
    CacheDependencyProfile, FencedCacheLookup, QueryCacheKey, SearchQueryTier,
    SearchSchedulerMetrics,
};
