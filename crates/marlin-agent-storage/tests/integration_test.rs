// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

#[path = "integration/db_crash_reopen_gate.rs"]
mod db_crash_reopen_gate;
#[path = "integration/db_pressure_gate.rs"]
mod db_pressure_gate;
#[path = "integration/evidence_packet_gate.rs"]
mod evidence_packet_gate;
#[path = "integration/ifc_policy_pack_storage_gate.rs"]
mod ifc_policy_pack_storage_gate;
#[path = "integration/lean_proof_gate.rs"]
mod lean_proof_gate;
#[path = "integration/memory_topology_projection_gate.rs"]
mod memory_topology_projection_gate;
#[path = "integration/org_memory_storage_gate.rs"]
mod org_memory_storage_gate;
#[path = "integration/paths.rs"]
mod paths;
#[path = "integration/rfcdb_asp_report_gate.rs"]
mod rfcdb_asp_report_gate;
#[path = "integration/scenario_performance_contract_gate.rs"]
mod scenario_performance_contract_gate;
#[path = "integration/schema_development_baseline_gate.rs"]
mod schema_development_baseline_gate;
#[path = "integration/storage_keyset_pagination_gate.rs"]
mod storage_keyset_pagination_gate;
#[path = "integration/turso_070_fundamental_scenarios.rs"]
mod turso_070_fundamental_scenarios;
#[path = "integration/turso_optimization_scenarios.rs"]
mod turso_optimization_scenarios;
#[path = "integration/turso_sync_feature_gate.rs"]
mod turso_sync_feature_gate;

asp_rust::asp_rust_cargo_test_gate!(
    advice = allow,
    config = {
        asp_rust::default_asp_rust_config().with_cargo_test_advice_allow_explanation(
            "scope=marlin-agent-storage non-blocking Info advice only (Error and Warning remain fail-closed at 0); owner=storage-maintainers; finding_category=data-state-dto-advisory; why_safe_now=all Error, Warning, OWNER-GRAPH, DOCS, CFG, and ITER findings are zero and only 6 cross-crate persistence DTO stringly-kind fields remain; cleanup_trigger=promote to strict mode=deny once typed kind newtypes migrate across downstream crates",
        )
    }
);
