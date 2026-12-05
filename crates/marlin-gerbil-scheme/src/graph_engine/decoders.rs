// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed Rust decoders for Scheme graph-engine proposals, receipts, and readiness outputs.

use std::collections::BTreeSet;

#[cfg(feature = "external-program")]
use gerbil_scheme::CollectionKind;
use gerbil_scheme::RootedSchemeObject;
use marlin_agent_graph::{
    DispatchRequestId, FencingEpoch, GovernedContextCapsule, GraphConvergenceNodeId,
    KvPrefixDigest, MarlinDispatchEnvelope, ReceiptReconciliationDecision, TaskActorId,
    WorkbenchTabEntry, WorkbenchTabKind, WorkbenchTabProjection, admit_governed_context_capsule,
    admit_marlin_dispatch,
};

use super::types::{
    GraphEngineDispatchProjection, GraphEngineGovernedContextProjection,
    GraphEngineProjectionError, MARLIN_GRAPH_ENGINE_ABI_VERSION, MAX_IDENTIFIER_BYTES,
    MAX_REASON_BYTES, MAX_WORKBENCH_TABS, parse_actor_status, parse_detour_mode,
    parse_disclosure_depth, parse_operation, parse_reconcile_reason, parse_scope_mode,
    parse_substrate, parse_tab_kind,
};
#[cfg(feature = "external-program")]
use super::types::{
    decode_bool, decode_optional_string, decode_string, decode_symbol, decode_u64, native,
};

struct DecodedDispatchSlots {
    version: u64,
    admitted: bool,
    request_id_raw: String,
    task_id_raw: String,
    op_sym: String,
    epoch_raw: u64,
    scope_sym: String,
    join_raw: Option<String>,
    substrate_sym: String,
    reason_raw: Option<String>,
}

struct DecodedReconcileSlots {
    version: u64,
    accepted: bool,
    epoch_raw: u64,
    status_sym: String,
    reason_sym: String,
}

struct DecodedWorkbenchTabSlot {
    kind_sym: String,
    id: String,
    title: String,
    raw_status: String,
    focused: bool,
    fencing_epoch: u64,
}

struct DecodedWorkbenchTabsSlots {
    version: u64,
    focused_raw: Option<String>,
    raw_tabs: Vec<DecodedWorkbenchTabSlot>,
}

struct DecodedGovernedContextSlots {
    version: u64,
    admitted: bool,
    task_id_raw: String,
    context_cut: u64,
    kv_digest_raw: String,
    depth_sym: String,
    has_active_defeater: bool,
    quarantined_raw: u64,
    sandbox_admitted: bool,
    cedar_handoff_valid: bool,
    detour_sym: String,
    auto_archive_enabled: bool,
    reason_raw: Option<String>,
}

fn ensure_abi_version(version: u64) -> Result<(), GraphEngineProjectionError> {
    if version != u64::from(MARLIN_GRAPH_ENGINE_ABI_VERSION) {
        return Err(GraphEngineProjectionError::Invalid(
            "unsupported graph-engine ABI version",
        ));
    }
    Ok(())
}

fn admit_decoded_dispatch(
    slots: DecodedDispatchSlots,
) -> Result<GraphEngineDispatchProjection, GraphEngineProjectionError> {
    ensure_abi_version(slots.version)?;
    if !slots.admitted {
        return Ok(GraphEngineDispatchProjection::Rejected {
            reason: slots
                .reason_raw
                .unwrap_or_else(|| "dispatch-rejected".to_owned()),
        });
    }

    let request_id = DispatchRequestId::new(slots.request_id_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty request_id"))?;
    let task_id = TaskActorId::new(slots.task_id_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty task_id"))?;
    let operation = parse_operation(&slots.op_sym)?;
    let fencing_epoch =
        FencingEpoch::new(slots.epoch_raw).map_err(GraphEngineProjectionError::DispatchGate)?;
    let scope_mode = parse_scope_mode(&slots.scope_sym)?;
    let join_node_id = slots
        .join_raw
        .map(|raw| {
            GraphConvergenceNodeId::new(raw)
                .map_err(|_| GraphEngineProjectionError::Invalid("empty join_node_id"))
        })
        .transpose()?;
    let substrate_target = parse_substrate(&slots.substrate_sym)?;

    let envelope = MarlinDispatchEnvelope {
        request_id,
        task_id,
        operation,
        fencing_epoch,
        scope_mode,
        join_node_id,
        substrate_target,
    };
    let admitted_witness =
        admit_marlin_dispatch(envelope).map_err(GraphEngineProjectionError::DispatchGate)?;
    Ok(GraphEngineDispatchProjection::Admitted(admitted_witness))
}

fn build_reconcile_decision(
    slots: DecodedReconcileSlots,
) -> Result<ReceiptReconciliationDecision, GraphEngineProjectionError> {
    ensure_abi_version(slots.version)?;
    let next_epoch =
        FencingEpoch::new(slots.epoch_raw).map_err(GraphEngineProjectionError::DispatchGate)?;
    let next_status = parse_actor_status(&slots.status_sym)?;
    let reason = parse_reconcile_reason(&slots.reason_sym)?;
    Ok(ReceiptReconciliationDecision {
        accepted: slots.accepted,
        next_epoch,
        next_status,
        reason,
    })
}

fn validate_workbench_tabs(
    slots: DecodedWorkbenchTabsSlots,
) -> Result<WorkbenchTabProjection, GraphEngineProjectionError> {
    ensure_abi_version(slots.version)?;
    let focused_task_id = slots
        .focused_raw
        .map(|raw| {
            TaskActorId::new(raw)
                .map_err(|_| GraphEngineProjectionError::Invalid("empty focused_task_id"))
        })
        .transpose()?;
    if slots.raw_tabs.is_empty() || slots.raw_tabs.len() > MAX_WORKBENCH_TABS {
        return Err(GraphEngineProjectionError::Invalid(
            "workbench tab count out of bounds",
        ));
    }

    let mut tabs = Vec::with_capacity(slots.raw_tabs.len());
    let mut active_ids = BTreeSet::new();
    let mut peek_ids = BTreeSet::new();

    for entry in slots.raw_tabs {
        let kind = parse_tab_kind(&entry.kind_sym)?;
        let status_label = match kind {
            WorkbenchTabKind::ActiveTask => format!("{:?}", parse_actor_status(&entry.raw_status)?),
            WorkbenchTabKind::PinnedIndex | WorkbenchTabKind::ReadOnlyPeek => entry.raw_status,
        };
        match kind {
            WorkbenchTabKind::PinnedIndex => {}
            WorkbenchTabKind::ActiveTask => {
                if !active_ids.insert(entry.id.clone()) {
                    return Err(GraphEngineProjectionError::Invalid(
                        "duplicate active task tab",
                    ));
                }
            }
            WorkbenchTabKind::ReadOnlyPeek => {
                if active_ids.contains(&entry.id) || !peek_ids.insert(entry.id.clone()) {
                    return Err(GraphEngineProjectionError::Invalid(
                        "read-only peek overlaps active task or duplicates peek",
                    ));
                }
            }
        }
        tabs.push(WorkbenchTabEntry {
            kind,
            id: entry.id,
            title: entry.title,
            status_label,
            focused: entry.focused,
            fencing_epoch: entry.fencing_epoch,
        });
    }

    if tabs[0].kind != WorkbenchTabKind::PinnedIndex {
        return Err(GraphEngineProjectionError::Invalid(
            "slot 0 must be pinned-index",
        ));
    }
    Ok(WorkbenchTabProjection {
        focused_task_id,
        tabs,
    })
}

fn admit_decoded_governed_context(
    slots: DecodedGovernedContextSlots,
) -> Result<GraphEngineGovernedContextProjection, GraphEngineProjectionError> {
    ensure_abi_version(slots.version)?;
    if !slots.admitted {
        return Ok(GraphEngineGovernedContextProjection::Rejected {
            reason: slots
                .reason_raw
                .unwrap_or_else(|| "governed-context-rejected".to_owned()),
        });
    }

    let task_id = TaskActorId::new(slots.task_id_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty task_id"))?;
    let kv_prefix_digest = KvPrefixDigest::new(slots.kv_digest_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty kv_prefix_digest"))?;
    let disclosure_depth = parse_disclosure_depth(&slots.depth_sym)?;
    let quarantined_memory_count = u32::try_from(slots.quarantined_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("quarantined count overflow"))?;
    let detour_mode = parse_detour_mode(&slots.detour_sym)?;

    let capsule = GovernedContextCapsule {
        task_id,
        context_cut: slots.context_cut,
        kv_prefix_digest,
        disclosure_depth,
        has_active_defeater: slots.has_active_defeater,
        quarantined_memory_count,
        sandbox_admitted: slots.sandbox_admitted,
        cedar_handoff_valid: slots.cedar_handoff_valid,
        detour_mode,
        auto_archive_enabled: slots.auto_archive_enabled,
    };
    let witness = admit_governed_context_capsule(capsule)
        .map_err(GraphEngineProjectionError::GovernedContextGate)?;
    Ok(GraphEngineGovernedContextProjection::Admitted(witness))
}

#[cfg(not(feature = "external-program"))]
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum SchemeFalseOrString {
    Text(String),
    Flag(bool),
}

#[cfg(not(feature = "external-program"))]
impl SchemeFalseOrString {
    fn into_optional_bounded(
        self,
        max_bytes: usize,
    ) -> Result<Option<String>, GraphEngineProjectionError> {
        match self {
            Self::Flag(false) => Ok(None),
            Self::Flag(true) => Err(GraphEngineProjectionError::Invalid(
                "expected #f or string value",
            )),
            Self::Text(s) if s.len() <= max_bytes => Ok(Some(s)),
            Self::Text(_) => Err(GraphEngineProjectionError::Invalid(
                "string exceeds byte limit",
            )),
        }
    }
}

#[cfg(not(feature = "external-program"))]
#[derive(serde::Deserialize)]
struct RawDispatchVector(
    u64,
    bool,
    String,
    String,
    String,
    u64,
    String,
    SchemeFalseOrString,
    String,
    SchemeFalseOrString,
);

#[cfg(not(feature = "external-program"))]
#[derive(serde::Deserialize)]
struct RawReconcileVector(u64, bool, u64, String, String);

#[cfg(not(feature = "external-program"))]
#[derive(serde::Deserialize)]
struct RawWorkbenchTabEntry(String, String, String, String, bool, u64);

#[cfg(not(feature = "external-program"))]
#[derive(serde::Deserialize)]
struct RawWorkbenchTabsVector(u64, SchemeFalseOrString, Vec<RawWorkbenchTabEntry>);

#[cfg(not(feature = "external-program"))]
#[derive(serde::Deserialize)]
struct RawGovernedContextVector(
    u64,
    bool,
    String,
    u64,
    String,
    String,
    bool,
    u64,
    bool,
    bool,
    String,
    bool,
    SchemeFalseOrString,
);

#[cfg(not(feature = "external-program"))]
fn read_dispatch_slots(
    value: RootedSchemeObject<'_>,
) -> Result<DecodedDispatchSlots, GraphEngineProjectionError> {
    let RawDispatchVector(
        version,
        admitted,
        request_id_raw,
        task_id_raw,
        op_sym,
        epoch_raw,
        scope_sym,
        join_raw,
        substrate_sym,
        reason_raw,
    ) = crate::scheme_types::project_rooted_scheme_object(value)
        .map_err(|_| GraphEngineProjectionError::Invalid("dispatch vector projection failed"))?;
    if request_id_raw.len() > MAX_IDENTIFIER_BYTES || task_id_raw.len() > MAX_IDENTIFIER_BYTES {
        return Err(GraphEngineProjectionError::Invalid(
            "string exceeds byte limit",
        ));
    }
    Ok(DecodedDispatchSlots {
        version,
        admitted,
        request_id_raw,
        task_id_raw,
        op_sym,
        epoch_raw,
        scope_sym,
        join_raw: join_raw.into_optional_bounded(MAX_IDENTIFIER_BYTES)?,
        substrate_sym,
        reason_raw: reason_raw.into_optional_bounded(MAX_REASON_BYTES)?,
    })
}

#[cfg(not(feature = "external-program"))]
fn read_reconcile_slots(
    value: RootedSchemeObject<'_>,
) -> Result<DecodedReconcileSlots, GraphEngineProjectionError> {
    let RawReconcileVector(version, accepted, epoch_raw, status_sym, reason_sym) =
        crate::scheme_types::project_rooted_scheme_object(value).map_err(|_| {
            GraphEngineProjectionError::Invalid("reconcile vector projection failed")
        })?;
    Ok(DecodedReconcileSlots {
        version,
        accepted,
        epoch_raw,
        status_sym,
        reason_sym,
    })
}

#[cfg(not(feature = "external-program"))]
fn read_workbench_tabs_slots(
    value: RootedSchemeObject<'_>,
) -> Result<DecodedWorkbenchTabsSlots, GraphEngineProjectionError> {
    let RawWorkbenchTabsVector(version, focused_raw, raw_tabs) =
        crate::scheme_types::project_rooted_scheme_object(value).map_err(|_| {
            GraphEngineProjectionError::Invalid("workbench tabs vector projection failed")
        })?;
    let mut decoded_tabs = Vec::with_capacity(raw_tabs.len());
    for RawWorkbenchTabEntry(kind_sym, id, title, raw_status, focused, fencing_epoch) in raw_tabs {
        if id.len() > MAX_IDENTIFIER_BYTES
            || title.len() > MAX_IDENTIFIER_BYTES
            || raw_status.len() > MAX_IDENTIFIER_BYTES
        {
            return Err(GraphEngineProjectionError::Invalid(
                "string exceeds byte limit",
            ));
        }
        decoded_tabs.push(DecodedWorkbenchTabSlot {
            kind_sym,
            id,
            title,
            raw_status,
            focused,
            fencing_epoch,
        });
    }
    Ok(DecodedWorkbenchTabsSlots {
        version,
        focused_raw: focused_raw.into_optional_bounded(MAX_IDENTIFIER_BYTES)?,
        raw_tabs: decoded_tabs,
    })
}

#[cfg(not(feature = "external-program"))]
fn read_governed_context_slots(
    value: RootedSchemeObject<'_>,
) -> Result<DecodedGovernedContextSlots, GraphEngineProjectionError> {
    let RawGovernedContextVector(
        version,
        admitted,
        task_id_raw,
        context_cut,
        kv_digest_raw,
        depth_sym,
        has_active_defeater,
        quarantined_raw,
        sandbox_admitted,
        cedar_handoff_valid,
        detour_sym,
        auto_archive_enabled,
        reason_raw,
    ) = crate::scheme_types::project_rooted_scheme_object(value).map_err(|_| {
        GraphEngineProjectionError::Invalid("governed context vector projection failed")
    })?;
    if task_id_raw.len() > MAX_IDENTIFIER_BYTES || kv_digest_raw.len() > MAX_IDENTIFIER_BYTES {
        return Err(GraphEngineProjectionError::Invalid(
            "string exceeds byte limit",
        ));
    }
    Ok(DecodedGovernedContextSlots {
        version,
        admitted,
        task_id_raw,
        context_cut,
        kv_digest_raw,
        depth_sym,
        has_active_defeater,
        quarantined_raw,
        sandbox_admitted,
        cedar_handoff_valid,
        detour_sym,
        auto_archive_enabled,
        reason_raw: reason_raw.into_optional_bounded(MAX_REASON_BYTES)?,
    })
}

#[cfg(feature = "external-program")]
fn read_dispatch_slots(
    value: RootedSchemeObject<'_>,
) -> Result<DecodedDispatchSlots, GraphEngineProjectionError> {
    let items = native(value.into_collection(CollectionKind::Vector))?;
    if items.len() != 10 {
        return Err(GraphEngineProjectionError::Invalid(
            "dispatch vector must have 10 slots",
        ));
    }
    Ok(DecodedDispatchSlots {
        version: decode_u64(native(items.element(0))?)?,
        admitted: decode_bool(native(items.element(1))?)?,
        request_id_raw: decode_string(native(items.element(2))?, MAX_IDENTIFIER_BYTES)?,
        task_id_raw: decode_string(native(items.element(3))?, MAX_IDENTIFIER_BYTES)?,
        op_sym: decode_symbol(native(items.element(4))?)?,
        epoch_raw: decode_u64(native(items.element(5))?)?,
        scope_sym: decode_symbol(native(items.element(6))?)?,
        join_raw: decode_optional_string(native(items.element(7))?, MAX_IDENTIFIER_BYTES)?,
        substrate_sym: decode_symbol(native(items.element(8))?)?,
        reason_raw: decode_optional_string(native(items.element(9))?, MAX_REASON_BYTES)?,
    })
}

#[cfg(feature = "external-program")]
fn read_reconcile_slots(
    value: RootedSchemeObject<'_>,
) -> Result<DecodedReconcileSlots, GraphEngineProjectionError> {
    let items = native(value.into_collection(CollectionKind::Vector))?;
    if items.len() != 5 {
        return Err(GraphEngineProjectionError::Invalid(
            "reconcile vector must have 5 slots",
        ));
    }
    Ok(DecodedReconcileSlots {
        version: decode_u64(native(items.element(0))?)?,
        accepted: decode_bool(native(items.element(1))?)?,
        epoch_raw: decode_u64(native(items.element(2))?)?,
        status_sym: decode_symbol(native(items.element(3))?)?,
        reason_sym: decode_symbol(native(items.element(4))?)?,
    })
}

#[cfg(feature = "external-program")]
fn read_workbench_tabs_slots(
    value: RootedSchemeObject<'_>,
) -> Result<DecodedWorkbenchTabsSlots, GraphEngineProjectionError> {
    let items = native(value.into_collection(CollectionKind::Vector))?;
    if items.len() != 3 {
        return Err(GraphEngineProjectionError::Invalid(
            "workbench tabs vector must have 3 slots",
        ));
    }
    let version = decode_u64(native(items.element(0))?)?;
    let focused_raw = decode_optional_string(native(items.element(1))?, MAX_IDENTIFIER_BYTES)?;
    let raw_tabs = native(native(items.element(2))?.into_collection(CollectionKind::Vector))?;
    let mut decoded_tabs = Vec::with_capacity(raw_tabs.len());
    for index in 0..raw_tabs.len() {
        let entry_vec =
            native(native(raw_tabs.element(index))?.into_collection(CollectionKind::Vector))?;
        if entry_vec.len() != 6 {
            return Err(GraphEngineProjectionError::Invalid(
                "workbench tab entry must have 6 slots",
            ));
        }
        decoded_tabs.push(DecodedWorkbenchTabSlot {
            kind_sym: decode_symbol(native(entry_vec.element(0))?)?,
            id: decode_string(native(entry_vec.element(1))?, MAX_IDENTIFIER_BYTES)?,
            title: decode_string(native(entry_vec.element(2))?, MAX_IDENTIFIER_BYTES)?,
            raw_status: decode_symbol(native(entry_vec.element(3))?)?,
            focused: decode_bool(native(entry_vec.element(4))?)?,
            fencing_epoch: decode_u64(native(entry_vec.element(5))?)?,
        });
    }
    Ok(DecodedWorkbenchTabsSlots {
        version,
        focused_raw,
        raw_tabs: decoded_tabs,
    })
}

#[cfg(feature = "external-program")]
fn read_governed_context_slots(
    value: RootedSchemeObject<'_>,
) -> Result<DecodedGovernedContextSlots, GraphEngineProjectionError> {
    let items = native(value.into_collection(CollectionKind::Vector))?;
    if items.len() != 13 {
        return Err(GraphEngineProjectionError::Invalid(
            "governed context vector must have 13 slots",
        ));
    }
    Ok(DecodedGovernedContextSlots {
        version: decode_u64(native(items.element(0))?)?,
        admitted: decode_bool(native(items.element(1))?)?,
        task_id_raw: decode_string(native(items.element(2))?, MAX_IDENTIFIER_BYTES)?,
        context_cut: decode_u64(native(items.element(3))?)?,
        kv_digest_raw: decode_string(native(items.element(4))?, MAX_IDENTIFIER_BYTES)?,
        depth_sym: decode_symbol(native(items.element(5))?)?,
        has_active_defeater: decode_bool(native(items.element(6))?)?,
        quarantined_raw: decode_u64(native(items.element(7))?)?,
        sandbox_admitted: decode_bool(native(items.element(8))?)?,
        cedar_handoff_valid: decode_bool(native(items.element(9))?)?,
        detour_sym: decode_symbol(native(items.element(10))?)?,
        auto_archive_enabled: decode_bool(native(items.element(11))?)?,
        reason_raw: decode_optional_string(native(items.element(12))?, MAX_REASON_BYTES)?,
    })
}

/// Decodes the 10-slot rooted Scheme vector produced by `marlin_graph_engine_dispatch_vector`
/// and passes admitted envelopes through Rust's fail-closed `admit_marlin_dispatch` gate.
pub fn decode_graph_engine_dispatch_vector(
    value: RootedSchemeObject<'_>,
) -> Result<GraphEngineDispatchProjection, GraphEngineProjectionError> {
    let slots = read_dispatch_slots(value)?;
    admit_decoded_dispatch(slots)
}

/// Decodes the 5-slot rooted Scheme vector produced by `marlin_graph_engine_reconcile_receipt_vector`.
pub fn decode_graph_engine_reconcile_vector(
    value: RootedSchemeObject<'_>,
) -> Result<ReceiptReconciliationDecision, GraphEngineProjectionError> {
    let slots = read_reconcile_slots(value)?;
    build_reconcile_decision(slots)
}

/// Decodes the 3-slot rooted Scheme vector produced by `marlin_graph_engine_workbench_tabs_vector`,
/// verifying slot 0 is `PinnedIndex` and read-only peeks are strictly disjoint from active tasks.
pub fn decode_graph_engine_workbench_tabs_vector(
    value: RootedSchemeObject<'_>,
) -> Result<WorkbenchTabProjection, GraphEngineProjectionError> {
    let slots = read_workbench_tabs_slots(value)?;
    validate_workbench_tabs(slots)
}

/// Decodes the 13-slot rooted Scheme vector produced by `marlin_graph_engine_governed_context_vector`
/// and passes admitted capsules through Rust's fail-closed `admit_governed_context_capsule` gate.
pub fn decode_graph_engine_governed_context_vector(
    value: RootedSchemeObject<'_>,
) -> Result<GraphEngineGovernedContextProjection, GraphEngineProjectionError> {
    let slots = read_governed_context_slots(value)?;
    admit_decoded_governed_context(slots)
}
