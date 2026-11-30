// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Authoritative Rust admission gate bridging Gerbil Scheme's Governance Authority
//! Plane (`scheme/policy/governance.ss`) into `ExecutionCircuitBreaker`
//! and `LoopProgramRuntimeSideEffectExecutor`.

mod checkpoint;
mod codec;
mod gate;
mod gate_effects;
mod types;

pub use checkpoint::GovernanceDurableCheckpoint;
pub use codec::governance_sha256_bytes;
pub use gate::GovernanceAdmissionGate;
pub use types::{
    CedarPolicyId, DerivationId, GOVERNANCE_ADMISSION_SCHEMA_VERSION,
    GOVERNANCE_DURABLE_CHECKPOINT_MAGIC, GOVERNANCE_DURABLE_CHECKPOINT_VERSION,
    GovernanceAdmissionError, GovernanceGateSnapshot, GovernanceProofDigest,
    GovernanceProofEnvelope, GovernanceProofEpoch, GovernanceProofSyncReceipt, GovernedSubjectName,
    SynthesizedCedarPolicy,
};

#[cfg(test)]
use std::{collections::BTreeMap, sync::Arc};
#[cfg(test)]
use codec::sha256_bytes;
#[cfg(test)]
use crate::execution_breaker::{ExecutionCircuitBreaker, ToolIfcContext};
#[cfg(test)]
use crate::governance_cedar::{CedarEvaluationDecision, CedarEvaluationRequest};

#[cfg(test)]
#[path = "../../tests/unit/inline/governance_admission.rs"]
mod durable_checkpoint_tests;
