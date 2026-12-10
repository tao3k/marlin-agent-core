// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Production-grade Marlin MyGo Authority Host daemon module.

pub mod bridge_framework;
pub mod config;
pub mod fs_bridge;
pub mod magit_bridge;
mod runner;
mod session_host;

pub use bridge_framework::{
    BridgeCommandOutcome, BridgeMetrics, BridgeMetricsSnapshot, BridgeRegistry, PackageBridge,
    SchemeBridgeBackend, SchemeBridgeCommandRequest, SchemeBridgeQueryPayload, SchemeCommandResult,
    SchemeModesBridge, SwrCache, UnifiedSchemeBridge,
};
pub use fs_bridge::{FsPackageBridge, query_fs_records};
pub use magit_bridge::{WorkspaceMagitBridge, parse_magit_ui_command};
pub use runner::{
    SchemeUiSurfaceBundle, run_mygo_host_cli, run_mygo_host_with_ready_hook,
    run_mygo_host_with_scheme_surface, run_ui_command_router_loop,
};
pub use session_host::{
    DeterministicLocalGateway, HostSessionLookupRequest, MAX_RESIDENT_SESSIONS, MyGoHostError,
    ResidentSessionTable, lookup_host_session,
};
