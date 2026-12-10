// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thin typed FFI wire/effect contracts for Declarative NONO Sandbox SubAgent
//! Fan-Out (RFC 40.186).
//!
//! Ownership boundary:
//! - Gerbil Scheme (`(sandbox +nono +fanout)` + `(agent-tooling +sandbox)`) owns
//!   closure freezing, Lethal-Trifecta policy, capability attenuation, and
//!   schedule-mode validation before emitting a rooted Scheme vector.
//! - Marlin's Context Engine (`marlin-agent-graph::GovernedContextCapsule` +
//!   `TaskActorRuntimeRegistry`) owns SharedContext state (`kv_prefix_digest`,
//!   `context_cut`, `FencingEpoch`, `DisclosureDepth`).
//! - This module defines ONLY the minimal typed structs crossing the FFI and
//!   native OS process effect boundaries.

use std::error::Error;
use std::fmt::{self, Display, Formatter};

use serde::{Deserialize, Serialize};

/// Canonical schema identifier emitted by Scheme `(sandbox +fanout)`.
pub const SANDBOX_FANOUT_ADMISSION_SCHEMA_ID: &str =
    "agentic-ai-lab.agent-sandbox-fanout-admission.v1";

macro_rules! define_nonempty_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, SandboxFanoutContractError> {
                let raw = value.into();
                if raw.trim().is_empty() {
                    return Err(SandboxFanoutContractError::EmptyIdentifier {
                        kind: stringify!($name),
                    });
                }
                Ok(Self(raw))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = SandboxFanoutContractError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl Display for $name {
            fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

define_nonempty_id!(
    SandboxClosureDigest,
    "Content-addressed digest of a Scheme-frozen declarative NONO sandbox closure."
);
define_nonempty_id!(
    SandboxFanoutPlanId,
    "Identifier for one Scheme-admitted sandbox fan-out dispatch."
);
define_nonempty_id!(
    SubAgentWorkerId,
    "Identifier for one attenuated SubAgent worker in a fan-out batch."
);

/// Minimal contract errors for thin Rust FFI decoding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SandboxFanoutContractError {
    EmptyIdentifier { kind: &'static str },
}

impl Display for SandboxFanoutContractError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyIdentifier { kind } => write!(f, "empty identifier for {kind}"),
        }
    }
}

impl Error for SandboxFanoutContractError {}

/// Scheduling mode selected by Scheme (`MAR-SBF-R03` / `MAR-SBF-R04`).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxScheduleMode {
    ParallelMatrix,
    SerializedPinned,
}

/// One Scheme-admitted OS process effect specification.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SandboxWorkerEffectSpec {
    pub scenario_id: String,
    pub worker_id: SubAgentWorkerId,
    pub command: String,
    pub args: Vec<String>,
    pub scratch_dir: String,
    pub timeout_ms: u64,
    pub cpu_pin_core: Option<u32>,
}

/// One Scheme-admitted fan-out dispatch projected across rooted C-ABI into Rust.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SandboxFanoutDispatch {
    pub plan_id: SandboxFanoutPlanId,
    pub closure_digest: SandboxClosureDigest,
    pub kv_prefix_digest: String,
    pub acl_epoch: u64,
    pub schedule_mode: SandboxScheduleMode,
    pub max_concurrency: usize,
    pub base_prefix_tokens: u64,
    pub workers: Vec<SandboxWorkerEffectSpec>,
}

/// Native OS effect receipt produced by one SubAgent worker.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SubAgentWorkerReceipt {
    pub worker_id: SubAgentWorkerId,
    pub scenario_id: String,
    pub exit_code: Option<i32>,
    pub passed: bool,
    pub timed_out: bool,
    pub aborted_estop: bool,
    pub summary: String,
    pub defeater_detail: Option<String>,
    pub cpu_pin_core: Option<u32>,
    pub duration_ms: u64,
    pub delta_input_tokens: u64,
}

/// Deterministic integer linear token-savings accounting (`N * P` vs `P + sum(delta_i)`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LinearTokenSavingsReceipt {
    pub worker_count: u64,
    pub base_prefix_tokens: u64,
    pub total_delta_input_tokens: u64,
    pub naive_input_tokens: u64,
    pub shared_input_tokens: u64,
    pub tokens_saved: u64,
    pub savings_basis_points: u64,
}

impl LinearTokenSavingsReceipt {
    pub fn compute(worker_count: u64, base_prefix_tokens: u64, total_delta_input_tokens: u64) -> Self {
        let naive_input_tokens = worker_count.saturating_mul(base_prefix_tokens);
        let shared_input_tokens = base_prefix_tokens.saturating_add(total_delta_input_tokens);
        let tokens_saved = naive_input_tokens.saturating_sub(shared_input_tokens);
        let savings_basis_points = if naive_input_tokens == 0 {
            0
        } else {
            tokens_saved
                .saturating_mul(10_000)
                .checked_div(naive_input_tokens)
                .unwrap_or(0)
        };
        Self {
            worker_count,
            base_prefix_tokens,
            total_delta_input_tokens,
            naive_input_tokens,
            shared_input_tokens,
            tokens_saved,
            savings_basis_points,
        }
    }
}
