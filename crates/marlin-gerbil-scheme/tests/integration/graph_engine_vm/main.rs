// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Real embedded Gambit/Gerbil VM round-trip verification for all 4 `GraphEngine`
//! rooted-vector C-ABI schemas (dispatch, reconcile, workbench-tabs, governed-context).

mod helpers;
mod phase_bridge;
mod phase_core;
mod phase_fleet;
mod phase_mygo_ui;
mod phase_oracle;

use gerbil_scheme::{GerbilRuntime, PackageResolutionProgress};

#[test]
fn graph_engine_vm_round_trips_all_four_rooted_vectors_and_live_scheme_exports() {
    let runtime = GerbilRuntime::initialize().expect("initialize embedded Gerbil VM");
    let _ = runtime.set_package_resolution_progress(PackageResolutionProgress::Quiet);
    let Some(core) = phase_core::run_phases_1_to_3(&runtime) else {
        return;
    };
    phase_mygo_ui::run_phase_mygo_ui(&runtime, &core.scheme_dir_str);
    let fleet = phase_fleet::run_phases_4_to_6(&runtime, &core);
    let tmp_dir = phase_bridge::run_phase_7(&runtime, &core, fleet);
    phase_oracle::run_phases_8_and_9(&runtime, core, tmp_dir);
}
