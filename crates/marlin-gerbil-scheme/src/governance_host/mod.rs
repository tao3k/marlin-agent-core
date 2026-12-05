// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Authoritative Governance Authority Host Controller for `marlin-scheme-host`.

mod controller;
mod fact_store;
mod lifecycle;
mod policy_bridge;

pub use controller::{
    CedarProbeRequest, GovernanceEvaluationCoords, GovernanceHostController,
    GovernanceMutationRequest,
};
pub use fact_store::{
    CedarProbeResult, DEFAULT_GOVERNANCE_CHECKPOINT_KEY, GOVERNANCE_AUTHORITY_NODE_KIND,
    GOVERNANCE_AUTHORITY_RECORD_ID, GOVERNANCE_AUTHORITY_RECORD_KIND, GOVERNANCE_AUTHORITY_RUN_ID,
    GOVERNANCE_FACT_STORE_MAGIC, GOVERNANCE_FACT_STORE_VERSION, GOVERNANCE_REARM_GATE_PREFIX,
    GovernanceFactStore, GovernanceGateId, GovernanceNodeId, GovernanceUiCommand,
    MAX_FACT_STORE_ENTRIES, RegisterDerivationPayload, SharedProjectionRecords,
    fact_store_checkpoint_key, parse_governance_ui_command,
};
pub use lifecycle::{
    ClaimedGateDecision, DurableCheckpointTarget, OperatorEStopRequest,
    SchemeProjectionApplyRequest,
};
pub use policy_bridge::{
    default_clean_governance_request, default_incident_governance_request, is_verified_mfa_acr,
    parse_verified_step_up_actor, projection_to_kernel_envelope,
};
