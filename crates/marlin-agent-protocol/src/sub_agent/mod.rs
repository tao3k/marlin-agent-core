// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Sub-agent source, activity, and typed spawn configuration protocol contracts.

mod config;
mod sandbox_fanout;
mod types;

pub use config::{SubAgentSpawnConfig, SubAgentSpawnConfigError, SubAgentSpawnConfigSet};
pub use sandbox_fanout::{
    LinearTokenSavingsReceipt, SANDBOX_FANOUT_ADMISSION_SCHEMA_ID, SandboxClosureDigest,
    SandboxFanoutContractError, SandboxFanoutDispatch, SandboxFanoutPlanId, SandboxScheduleMode,
    SandboxWorkerEffectSpec, SubAgentWorkerId, SubAgentWorkerReceipt,
};
pub use types::{
    SubAgentActivity, SubAgentActivityKind, SubAgentConfigSurface, SubAgentContextPolicy,
    SubAgentContextVisibility, SubAgentPerformanceBudget, SubAgentPermissionSet,
    SubAgentSearchReceipt, SubAgentSource, SubAgentSpawnPolicy, SubAgentSpawnProfile,
    SubAgentSpawnProfileId, SubAgentSpawnStrategy, SubAgentType,
};
