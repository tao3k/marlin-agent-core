// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

#[path = "unit/aot_runtime/mod.rs"]
mod aot_runtime;

#[path = "unit/dependency_boundary.rs"]
mod dependency_boundary;

#[path = "unit/deck_runtime_policy.rs"]
mod deck_runtime_policy;

#[path = "unit/working_copy_policy.rs"]
mod working_copy_policy;

#[path = "unit/agent_policy_routing_abi/mod.rs"]
mod agent_policy_routing_abi;

#[path = "unit/loop_case_driver/mod.rs"]
mod loop_case_driver;

#[path = "unit/scheme_types/mod.rs"]
mod scheme_types;

#[path = "unit/scheme_package.rs"]
mod scheme_package;

#[cfg(feature = "app-server-host")]
#[path = "unit/sm30_stepup_host_confinement.rs"]
mod sm30_stepup_host_confinement;

#[path = "unit/atomic_effect_abi.rs"]
mod atomic_effect_abi;

#[path = "unit/graph_engine.rs"]
mod graph_engine;

#[cfg(feature = "app-server-host")]
#[path = "unit/governance_host.rs"]
mod governance_host;

#[cfg(all(feature = "app-server-host", not(feature = "external-program")))]
#[path = "unit/scheme_bridge_actor.rs"]
mod scheme_bridge_actor;

#[cfg(feature = "app-server-host")]
#[path = "unit/scheme_host_runtime.rs"]
mod scheme_host_runtime;

#[path = "unit/policy.rs"]
mod policy;

#[path = "unit/sm42_actor_boot_and_aot_confinement.rs"]
mod sm42_actor_boot_and_aot_confinement;
