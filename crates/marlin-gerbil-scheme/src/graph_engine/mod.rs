// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Rooted Gerbil Scheme C-ABI projection for Marlin's Session-free `GraphEngine`
//! `TaskActor` dispatch, anti-split-brain receipt reconciliation, and Workbench tabs.

mod bridge;
mod decoders;
mod oracle;
mod types;

pub use bridge::{
    GraphEngineLinkedBridge, GraphEngineWorkbenchTabsRequest, encode_graph_engine_dispatch_request,
    encode_graph_engine_governed_context_request, encode_graph_engine_reconcile_request,
    encode_graph_engine_workbench_tabs_request, invoke_linked_graph_engine_dispatch,
    invoke_linked_graph_engine_governed_context, invoke_linked_graph_engine_reconcile,
    invoke_linked_graph_engine_workbench_tabs,
};
pub use decoders::{
    decode_graph_engine_dispatch_vector, decode_graph_engine_governed_context_vector,
    decode_graph_engine_reconcile_vector, decode_graph_engine_workbench_tabs_vector,
};
pub use oracle::{
    GraphEngineOracleHandle, GraphEngineOracleServer, GraphEngineRootedOracle,
    GraphEngineRootedProcedures, graph_engine_oracle_channel,
};
pub use types::{
    GraphEngineDispatchProjection, GraphEngineGovernedContextProjection, GraphEngineLinkedExports,
    GraphEngineProjectionError, GraphEngineWorkbenchTaskRow, MARLIN_GRAPH_ENGINE_ABI_ID,
    MARLIN_GRAPH_ENGINE_ABI_VERSION, MARLIN_GRAPH_ENGINE_DISPATCH_SYMBOL,
    MARLIN_GRAPH_ENGINE_GOVERNED_CONTEXT_SYMBOL, MARLIN_GRAPH_ENGINE_RECONCILE_SYMBOL,
    MARLIN_GRAPH_ENGINE_WORKBENCH_TABS_SYMBOL, marlin_graph_engine_abi_contract,
    marlin_graph_engine_readiness_plan,
};
#[doc(hidden)]
pub use types::{
    actor_status_symbol, detour_mode_symbol, disclosure_depth_symbol, operation_symbol,
    parse_actor_status, parse_detour_mode, parse_disclosure_depth, parse_operation,
    parse_scope_mode, parse_substrate, receipt_status_symbol, scope_mode_symbol, substrate_symbol,
};
