// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unified Package Bridge framework (`PackageBridge`, `BridgeRegistry`,
//! `SwrCache`, and `UnifiedSchemeBridge`) for `marlin-agent-app-server`.

mod dired_babel;
mod org_task_sync;
mod registry;
mod scheme_bridge;

pub use registry::{
    BridgeCommandOutcome, BridgeMetrics, BridgeMetricsSnapshot, BridgeRegistry,
    MAX_SWR_CACHE_ENTRIES, PackageBridge, SchemeBridgeBackend, SchemeBridgeCommandRequest,
    SchemeBridgeQueryPayload, SchemeCommandResult, SchemeModesBridge, SwrCache,
};
pub use scheme_bridge::UnifiedSchemeBridge;
