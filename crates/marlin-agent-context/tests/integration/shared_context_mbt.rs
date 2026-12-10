// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Live Quint -> ITF -> Rust Model-Based Testing (MBT) refinement suite for
//! `marlin_agent_context::shared_scope::SharedContextGovernanceLedger`.

#[path = "shared_context_mbt/itf_json.rs"]
mod itf_json;
#[path = "shared_context_mbt/overlay_suite.rs"]
mod overlay_suite;
#[path = "shared_context_mbt/runner.rs"]
mod runner;
#[path = "shared_context_mbt/upstream_suite.rs"]
mod upstream_suite;
