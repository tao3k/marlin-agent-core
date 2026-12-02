// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Production read-only `ToolRuntime` handler, loopback gRPC client, and Magit
//! workbench review projection for `aitia serve-marlin-grpc` (RFC 0024 / RFC 0026).

mod constants;
mod focus_signals;
mod grpc_client;
mod magit_snapshot;
mod open_edb;
mod tool_handler;

pub use constants::{
    AITIA_REVIEW_CAPABILITY_ID, AITIA_REVIEW_TOOL_NAME, OPEN_EDB_REVIEW_SUMMARY_SCHEMA,
    aitia_review_capability_id,
};
pub use grpc_client::{AitiaGrpcRawResponse, AitiaSidecarGrpcClient, ManagedAitiaSidecarServer};
pub use magit_snapshot::{
    AitiaMagitFinding, AitiaMagitOverlaySummary, AitiaMagitReviewSnapshot,
};
pub use open_edb::{
    OpenEdbReviewSummary, OpenEdbSignalEvidence, extract_open_edb_review_summary_from_index,
    summarize_open_edb_review_signals,
};
pub use tool_handler::{AitiaReviewCapabilityBinder, AitiaReviewToolHandler};
