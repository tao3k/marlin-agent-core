// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use marlin_agent_graph::{
    DetourMode, DisclosureDepth, ExecutionReceiptStatus, GraphDispatchOperation,
    GraphSubstrateTarget, TaskActorScopeMode, TaskActorStatus,
};
use marlin_gerbil_scheme::{
    MARLIN_GRAPH_ENGINE_ABI_ID, MARLIN_GRAPH_ENGINE_ABI_VERSION,
    MARLIN_GRAPH_ENGINE_DISPATCH_SYMBOL, MARLIN_GRAPH_ENGINE_GOVERNED_CONTEXT_SYMBOL,
    MARLIN_GRAPH_ENGINE_RECONCILE_SYMBOL, MARLIN_GRAPH_ENGINE_WORKBENCH_TABS_SYMBOL,
    actor_status_symbol, detour_mode_symbol, disclosure_depth_symbol,
    marlin_graph_engine_abi_contract, marlin_graph_engine_readiness_plan, operation_symbol,
    parse_actor_status, parse_detour_mode, parse_disclosure_depth, parse_operation,
    parse_scope_mode, parse_substrate, receipt_status_symbol, scope_mode_symbol, substrate_symbol,
};

#[test]
fn graph_engine_abi_contract_and_readiness_plan_match_exported_symbols() {
    let contract = marlin_graph_engine_abi_contract();
    let plan = marlin_graph_engine_readiness_plan();
    assert_eq!(contract.abi_id.as_str(), MARLIN_GRAPH_ENGINE_ABI_ID);
    assert_eq!(contract.version, MARLIN_GRAPH_ENGINE_ABI_VERSION);
    assert_eq!(plan.abi_id, contract.abi_id);
    assert_eq!(plan.version, contract.version);
    assert_eq!(plan.exported_symbols.len(), 4);
    assert_eq!(
        plan.exported_symbols[0].as_str(),
        MARLIN_GRAPH_ENGINE_DISPATCH_SYMBOL
    );
    assert_eq!(
        plan.exported_symbols[1].as_str(),
        MARLIN_GRAPH_ENGINE_RECONCILE_SYMBOL
    );
    assert_eq!(
        plan.exported_symbols[2].as_str(),
        MARLIN_GRAPH_ENGINE_WORKBENCH_TABS_SYMBOL
    );
    assert_eq!(
        plan.exported_symbols[3].as_str(),
        MARLIN_GRAPH_ENGINE_GOVERNED_CONTEXT_SYMBOL
    );
}

#[test]
fn symbol_tables_round_trip_between_rust_and_scheme_names() {
    for depth in [
        DisclosureDepth::L0,
        DisclosureDepth::L1,
        DisclosureDepth::L2,
        DisclosureDepth::L3,
    ] {
        assert_eq!(
            parse_disclosure_depth(disclosure_depth_symbol(depth)).unwrap(),
            depth
        );
    }
    for mode in [
        DetourMode::Mainline,
        DetourMode::BlockerActive,
        DetourMode::SideQuestActive,
    ] {
        assert_eq!(parse_detour_mode(detour_mode_symbol(mode)).unwrap(), mode);
    }
    for op in [
        GraphDispatchOperation::ExecuteFrontier,
        GraphDispatchOperation::ApplySteering,
        GraphDispatchOperation::ConvergeApex,
        GraphDispatchOperation::CommitSettlement,
    ] {
        assert_eq!(parse_operation(operation_symbol(op)).unwrap(), op);
    }
    for scope in [TaskActorScopeMode::Project, TaskActorScopeMode::Detached] {
        assert_eq!(parse_scope_mode(scope_mode_symbol(scope)).unwrap(), scope);
    }
    for substrate in [
        GraphSubstrateTarget::PureMemory,
        GraphSubstrateTarget::SqliteTurso,
    ] {
        assert_eq!(
            parse_substrate(substrate_symbol(substrate)).unwrap(),
            substrate
        );
    }
    for status in [
        TaskActorStatus::OpenFocus,
        TaskActorStatus::Running,
        TaskActorStatus::WaitingSteering,
        TaskActorStatus::Settled,
        TaskActorStatus::Failed,
        TaskActorStatus::Aborted,
    ] {
        assert_eq!(
            parse_actor_status(actor_status_symbol(status)).unwrap(),
            status
        );
    }
    assert_eq!(receipt_status_symbol(ExecutionReceiptStatus::Ok), "ok");
    assert_eq!(
        receipt_status_symbol(ExecutionReceiptStatus::Settled),
        "settled"
    );
    assert_eq!(
        receipt_status_symbol(ExecutionReceiptStatus::Failed),
        "failed"
    );
    assert_eq!(
        receipt_status_symbol(ExecutionReceiptStatus::Rejected),
        "rejected"
    );
}
