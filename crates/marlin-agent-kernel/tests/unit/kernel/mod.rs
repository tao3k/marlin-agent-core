// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

mod adapters;
mod c_abi;
mod controller;
mod driver;
#[path = "../inline/governance_admission.rs"]
mod governance_admission;
mod loop_machine;
mod loop_program_execution;
mod loop_program_handoff;
mod loop_program_handoff_executor;
mod loop_program_side_effects;
mod sm29_governance_antirollback;
mod sm38_defense_pillar_confinement;
mod support;
