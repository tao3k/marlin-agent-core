// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Live Quint -> ITF -> Rust Model-Based Testing (MBT) refinement suite for
//! `marlin_agent_kernel::governance_plane`.

#[path = "governance_plane_mbt/chatroom_suite.rs"]
mod chatroom_suite;
#[path = "governance_plane_mbt/coordinator_e2e.rs"]
mod coordinator_e2e;
#[path = "governance_plane_mbt/delegated_suite.rs"]
mod delegated_suite;
#[path = "governance_plane_mbt/itf_json.rs"]
mod itf_json;
#[path = "governance_plane_mbt/runner.rs"]
mod runner;
#[path = "governance_plane_mbt/tenant_sod_suite.rs"]
mod tenant_sod_suite;
