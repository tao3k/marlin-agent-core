// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

#[path = "unit/harness/mod.rs"]
mod harness;
#[path = "unit/policy.rs"]
mod policy;
#[cfg(feature = "live-weaver")]
#[path = "unit/r3_confinement.rs"]
mod r3_confinement;
#[cfg(feature = "live-weaver")]
#[path = "unit/sticky_config.rs"]
mod sticky_config;
#[path = "unit/runtime_repair_loop.rs"]
mod runtime_repair_loop;
