// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Domain types, proof envelopes, snapshots, and error variants for `GovernanceAdmissionGate`.

use std::{error::Error, fmt};

use crate::execution_breaker::{BreakerRejectionReason, ExecutionBreakerSnapshot};

/// Supported schema version for rooted Scheme governance proof envelopes.
pub const GOVERNANCE_ADMISSION_SCHEMA_VERSION: u32 = 1;
/// Four-byte magic prefix identifying canonical governance durable checkpoint bytes.
pub const GOVERNANCE_DURABLE_CHECKPOINT_MAGIC: &[u8; 4] = b"MGV1";
/// Binary format version for canonical governance durable checkpoint encoding.
pub const GOVERNANCE_DURABLE_CHECKPOINT_VERSION: u32 = 2;
pub(super) const MAX_ACTIVE_DERIVATIONS: usize = 4096;

/// Validated canonical SHA-256 content digest (`sha256:<64 lowercase hex>`).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GovernanceProofDigest(String);

impl GovernanceProofDigest {
    pub fn new(value: impl Into<String>) -> Result<Self, GovernanceAdmissionError> {
        let value = value.into();
        let valid = value.len() == 71
            && value.starts_with("sha256:")
            && value.as_bytes()[7..]
                .iter()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !valid {
            return Err(GovernanceAdmissionError::InvalidProofDigest(value));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

macro_rules! ho_id {
    ($name:ident, $label:literal) => {
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, GovernanceAdmissionError> {
                let value = value.into();
                if value.is_empty() || value.chars().take(257).count() > 256 {
                    return Err(GovernanceAdmissionError::InvalidIdentifier($label));
                }
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

ho_id!(DerivationId, "truth-maintenance derivation identity");
ho_id!(CedarPolicyId, "synthesized Cedar policy identity");
ho_id!(GovernedSubjectName, "governed actor or tool identity");

/// Monotonic proof revocation epoch (`>= 1`).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GovernanceProofEpoch(u64);

impl GovernanceProofEpoch {
    pub const INITIAL: Self = Self(1);

    pub fn new(value: u64) -> Result<Self, GovernanceAdmissionError> {
        if value == 0 {
            return Err(GovernanceAdmissionError::InvalidProofEpoch(value));
        }
        Ok(Self(value))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

/// One Cedar policy synthesized from ASCENT fixpoint + POO governance baselines.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SynthesizedCedarPolicy {
    pub policy_id: CedarPolicyId,
    pub source: String,
}

/// Typed Rust projection of the 14-slot rooted Scheme governance proof vector.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GovernanceProofEnvelope {
    pub schema_version: u32,
    pub admitted: bool,
    pub revocation_epoch: GovernanceProofEpoch,
    pub policy_revision: u64,
    pub assessment_digest: GovernanceProofDigest,
    pub taint_proof_digest: GovernanceProofDigest,
    pub fixpoint_proof_digest: GovernanceProofDigest,
    pub temporal_proof_digest: GovernanceProofDigest,
    pub invalidation_digest: GovernanceProofDigest,
    pub rejection_reasons: Vec<String>,
    pub fenced_actors: Vec<GovernedSubjectName>,
    pub blocked_tools: Vec<GovernedSubjectName>,
    pub retracted_conclusions: Vec<DerivationId>,
    pub cedar_policies: Vec<SynthesizedCedarPolicy>,
}

/// Typed admission receipt emitted when Rust synchronizes a Scheme proof envelope.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GovernanceProofSyncReceipt {
    pub admitted: bool,
    pub revocation_epoch: GovernanceProofEpoch,
    pub invalidated_active_derivations: Vec<DerivationId>,
    pub breaker_auto_tripped: bool,
    pub fenced_actor_count: usize,
    pub blocked_tool_count: usize,
    pub synthesized_cedar_count: usize,
}

/// Authoritative snapshot of the combined Rust `ExecutionCircuitBreaker` and
/// Gerbil Scheme Governance Authority proof state for control-plane projections.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GovernanceGateSnapshot {
    pub admitted: bool,
    pub revocation_epoch: GovernanceProofEpoch,
    pub policy_revision: u64,
    pub breaker: ExecutionBreakerSnapshot,
    pub assessment_digest: Option<GovernanceProofDigest>,
    pub taint_proof_digest: Option<GovernanceProofDigest>,
    pub fixpoint_proof_digest: Option<GovernanceProofDigest>,
    pub temporal_proof_digest: Option<GovernanceProofDigest>,
    pub invalidation_digest: Option<GovernanceProofDigest>,
    pub rejection_reasons: Vec<String>,
    pub fenced_actors: Vec<GovernedSubjectName>,
    pub blocked_tools: Vec<GovernedSubjectName>,
    pub retracted_conclusions: Vec<DerivationId>,
    pub cedar_policies: Vec<SynthesizedCedarPolicy>,
}

/// Fail-closed rejection returned by `GovernanceAdmissionGate` operations.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GovernanceAdmissionError {
    InvalidIdentifier(&'static str),
    InvalidProofDigest(String),
    InvalidProofEpoch(u64),
    UnsupportedSchemaVersion(u32),
    StaleProofEpoch {
        supplied: GovernanceProofEpoch,
        current_floor: GovernanceProofEpoch,
    },
    DerivationAlreadyRegistered(DerivationId),
    DerivationNotRegistered(DerivationId),
    DerivationRetractedDenied(DerivationId),
    AscentFencedActorDenied(GovernedSubjectName),
    AscentBlockedToolDenied(GovernedSubjectName),
    CedarForbidDenied {
        policy_id: CedarPolicyId,
        subject: GovernedSubjectName,
    },
    InvalidCedarPolicy {
        policy_id: CedarPolicyId,
        detail: String,
    },
    ProofEnvelopeRejected(Vec<String>),
    CorruptDurableCheckpoint(String),
    ExecutionBreaker(BreakerRejectionReason),
    LockPoisoned,
}

impl fmt::Display for GovernanceAdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidIdentifier(label) => write!(f, "invalid identifier for {label}"),
            Self::InvalidProofDigest(d) => write!(f, "invalid sha256 proof digest: {d}"),
            Self::InvalidProofEpoch(e) => write!(f, "invalid proof epoch {e}"),
            Self::UnsupportedSchemaVersion(v) => {
                write!(f, "unsupported governance admission schema version {v}")
            }
            Self::StaleProofEpoch {
                supplied,
                current_floor,
            } => write!(
                f,
                "stale governance proof epoch {} < floor {}",
                supplied.get(),
                current_floor.get()
            ),
            Self::DerivationAlreadyRegistered(id) => {
                write!(f, "causal derivation already registered: {id}")
            }
            Self::DerivationNotRegistered(id) => {
                write!(f, "causal derivation lease not registered: {id}")
            }
            Self::DerivationRetractedDenied(id) => {
                write!(
                    f,
                    "causal derivation invalidated by bi-temporal truth maintenance: {id}"
                )
            }
            Self::AscentFencedActorDenied(actor) => {
                write!(
                    f,
                    "actor transitively fenced by ASCENT delegation fixpoint: {actor}"
                )
            }
            Self::AscentBlockedToolDenied(tool) => {
                write!(
                    f,
                    "tool blocked by ASCENT execution breaker fixpoint: {tool}"
                )
            }
            Self::CedarForbidDenied { policy_id, subject } => {
                write!(f, "synthesized Cedar forbid {policy_id} denied {subject}")
            }
            Self::InvalidCedarPolicy { policy_id, detail } => {
                write!(
                    f,
                    "invalid synthesized Cedar policy {policy_id} (fail-closed): {detail}"
                )
            }
            Self::ProofEnvelopeRejected(reasons) => {
                write!(
                    f,
                    "governance proof envelope rejected: {}",
                    reasons.join(",")
                )
            }
            Self::CorruptDurableCheckpoint(detail) => {
                write!(
                    f,
                    "corrupt durable governance checkpoint (fail-closed): {detail}"
                )
            }
            Self::ExecutionBreaker(err) => write!(f, "execution breaker denied: {err}"),
            Self::LockPoisoned => write!(f, "governance admission gate lock poisoned"),
        }
    }
}

impl Error for GovernanceAdmissionError {}

impl From<BreakerRejectionReason> for GovernanceAdmissionError {
    fn from(value: BreakerRejectionReason) -> Self {
        Self::ExecutionBreaker(value)
    }
}
