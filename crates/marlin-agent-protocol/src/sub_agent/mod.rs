// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Sub-agent source, activity, and typed spawn configuration protocol contracts.

mod config;
mod types;

pub use config::{SubAgentSpawnConfig, SubAgentSpawnConfigError, SubAgentSpawnConfigSet};
pub use types::{
    SubAgentActivity, SubAgentActivityKind, SubAgentConfigSurface, SubAgentContextPolicy,
    SubAgentContextVisibility, SubAgentPerformanceBudget, SubAgentPermissionSet,
    SubAgentSearchReceipt, SubAgentSource, SubAgentSpawnPolicy, SubAgentSpawnProfile,
    SubAgentSpawnProfileId, SubAgentSpawnStrategy, SubAgentType,
};
