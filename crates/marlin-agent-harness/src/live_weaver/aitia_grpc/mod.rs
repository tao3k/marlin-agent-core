// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Headless live Weaver tool-calling harness for progressive FunFlow/ASCENT
//! SDLC Git/JJ review over `aitia serve-marlin-grpc` (RFC 0024 / RFC 0026).

mod entrypoint;
mod model_executor;
mod org_driver;
mod planner;
mod policy;
mod r3_confinement;
mod sticky_config;
mod tool_executor;
mod types;

pub use entrypoint::{
    run_adaptive_formal_hunting_with_gateway, run_live_adaptive_formal_hunting,
    run_live_aitia_review_eval, run_live_org_driven_formal_verification,
    run_org_driven_formal_verification_with_gateway,
};
pub use marlin_agent_tooling::{
    AITIA_REVIEW_TOOL_NAME, AitiaGrpcRawResponse, AitiaMagitFinding, AitiaMagitOverlaySummary,
    AitiaMagitReviewSnapshot, AitiaReviewToolHandler, AitiaSidecarGrpcClient,
    ManagedAitiaSidecarServer,
};
pub use policy::{
    aitia_dual_component_hunting_readonly_governance_policy,
    aitia_review_readonly_governance_policy,
};
pub use r3_confinement::{R3ArgumentConfinementDecision, R3MonotonicConfinementState};
pub use sticky_config::{StickyDeSessionConfig, StickyInjectionReport};
pub use types::{AitiaReviewCallTelemetry, LiveAitiaReviewReport};
