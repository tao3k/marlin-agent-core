// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thin, domain-agnostic rooted-vector C-ABI codecs for Scheme-emitted 4-primitive
//! atomic effects, raw receipts, and `FleetAuditCapsuleProjection`.

mod codec;
mod drivers;
mod types;

pub use codec::{
    decode_fleet_audit_capsule_vector, decode_scheme_atomic_effect_vector,
    encode_scheme_atomic_receipt_vector,
};
pub use drivers::{
    FleetDispatchRequest, FleetSessionOpenRequest, SchemeFleetDispatchStep,
    SchemeFleetLinkedDriver, SchemeFleetLinkedExports, SchemeFleetQuiescentSummary,
    SchemeFleetSessionDriver,
};
pub use types::{
    AtomicEffectAbiError, FleetAuditCapsuleProjection, FleetAutoArchiveMode, FleetTaskId,
    MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_ID, MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_VERSION,
    MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_AUDIT_CAPSULE_SYMBOL,
    MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_DISPATCH_SYMBOL,
    MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_OPEN_SYMBOL, MARLIN_GRAPH_ENGINE_STEP_DRIVER_SYMBOL,
    MARLIN_GRAPH_ENGINE_STEP_FLEET_SYMBOL, SchemeAtomicEffect, SchemeAtomicReceipt,
    SchemeCasGetEffect, SchemeCasPutEffect, marlin_graph_engine_atomic_fleet_abi_contract,
    marlin_graph_engine_atomic_fleet_readiness_plan,
};
