// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use marlin_gerbil_scheme::{
    AtomicEffectAbiError, MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_ID,
    MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_VERSION,
    MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_AUDIT_CAPSULE_SYMBOL,
    MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_DISPATCH_SYMBOL,
    MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_OPEN_SYMBOL, MARLIN_GRAPH_ENGINE_STEP_DRIVER_SYMBOL,
    MARLIN_GRAPH_ENGINE_STEP_FLEET_SYMBOL, marlin_graph_engine_atomic_fleet_abi_contract,
    marlin_graph_engine_atomic_fleet_readiness_plan,
};

#[test]
fn linked_atomic_effect_c_abi_symbols_match_scheme_exports() {
    let contract = marlin_graph_engine_atomic_fleet_abi_contract();
    let plan = marlin_graph_engine_atomic_fleet_readiness_plan();
    assert_eq!(
        contract.abi_id.as_str(),
        MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_ID
    );
    assert_eq!(
        contract.version,
        MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_VERSION
    );
    assert_eq!(plan.abi_id, contract.abi_id);
    assert_eq!(plan.version, contract.version);
    assert_eq!(plan.exported_symbols.len(), 5);
    assert_eq!(
        plan.exported_symbols[0].as_str(),
        MARLIN_GRAPH_ENGINE_STEP_DRIVER_SYMBOL
    );
    assert_eq!(
        plan.exported_symbols[1].as_str(),
        MARLIN_GRAPH_ENGINE_STEP_FLEET_SYMBOL
    );
    assert_eq!(
        plan.exported_symbols[2].as_str(),
        MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_OPEN_SYMBOL
    );
    assert_eq!(
        plan.exported_symbols[3].as_str(),
        MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_DISPATCH_SYMBOL
    );
    assert_eq!(
        plan.exported_symbols[4].as_str(),
        MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_AUDIT_CAPSULE_SYMBOL
    );
    let err = AtomicEffectAbiError("bounded test error".to_owned());
    assert_eq!(err.to_string(), "bounded test error");
}
