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
    MAX_REASON_BYTES, MAX_WORKBENCH_TABS,
    parse_actor_status, parse_detour_mode, parse_disclosure_depth, parse_operation,
    parse_reconcile_reason, parse_scope_mode, parse_substrate, parse_tab_kind,
};
#[cfg(feature = "external-program")]
use super::types::{
    decode_bool, decode_optional_string, decode_string, decode_symbol, decode_u64, native,
};

#[cfg(not(feature = "external-program"))]
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum SchemeFalseOrString {
    Text(String),
    Flag(bool),
}

#[cfg(not(feature = "external-program"))]
impl SchemeFalseOrString {
    fn into_optional_bounded(self, max_bytes: usize) -> Result<Option<String>, GraphEngineProjectionError> {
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

/// Decodes the 10-slot rooted Scheme vector produced by `marlin_graph_engine_dispatch_vector`
/// and passes admitted envelopes through Rust's fail-closed `admit_marlin_dispatch` gate.
#[cfg(not(feature = "external-program"))]
pub fn decode_graph_engine_dispatch_vector(
    value: RootedSchemeObject<'_>,
) -> Result<GraphEngineDispatchProjection, GraphEngineProjectionError> {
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
    if version != u64::from(MARLIN_GRAPH_ENGINE_ABI_VERSION) {
        return Err(GraphEngineProjectionError::Invalid(
            "unsupported graph-engine ABI version",
        ));
    }
    if request_id_raw.len() > MAX_IDENTIFIER_BYTES || task_id_raw.len() > MAX_IDENTIFIER_BYTES {
        return Err(GraphEngineProjectionError::Invalid(
            "string exceeds byte limit",
        ));
    }
    let join_raw = join_raw.into_optional_bounded(MAX_IDENTIFIER_BYTES)?;
    let reason_raw = reason_raw.into_optional_bounded(MAX_REASON_BYTES)?;

    if !admitted {
        return Ok(GraphEngineDispatchProjection::Rejected {
            reason: reason_raw.unwrap_or_else(|| "dispatch-rejected".to_owned()),
        });
    }

    let request_id = DispatchRequestId::new(request_id_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty request_id"))?;
    let task_id = TaskActorId::new(task_id_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty task_id"))?;
    let operation = parse_operation(&op_sym)?;
    let fencing_epoch =
        FencingEpoch::new(epoch_raw).map_err(GraphEngineProjectionError::DispatchGate)?;
    let scope_mode = parse_scope_mode(&scope_sym)?;
    let join_node_id = match join_raw {
        Some(raw) => Some(
            GraphConvergenceNodeId::new(raw)
                .map_err(|_| GraphEngineProjectionError::Invalid("empty join_node_id"))?,
        ),
        None => None,
    };
    let substrate_target = parse_substrate(&substrate_sym)?;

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

/// Decodes the 10-slot rooted Scheme vector produced by `marlin_graph_engine_dispatch_vector`
/// and passes admitted envelopes through Rust's fail-closed `admit_marlin_dispatch` gate.
#[cfg(feature = "external-program")]
pub fn decode_graph_engine_dispatch_vector(
    value: RootedSchemeObject<'_>,
) -> Result<GraphEngineDispatchProjection, GraphEngineProjectionError> {
    let items = native(value.into_collection(CollectionKind::Vector))?;
    if items.len() != 10 {
        return Err(GraphEngineProjectionError::Invalid(
            "dispatch vector must have 10 slots",
        ));
    }
    let version = decode_u64(native(items.element(0))?)?;
    if version != u64::from(MARLIN_GRAPH_ENGINE_ABI_VERSION) {
        return Err(GraphEngineProjectionError::Invalid(
            "unsupported graph-engine ABI version",
        ));
    }
    let admitted = decode_bool(native(items.element(1))?)?;
    let request_id_raw = decode_string(native(items.element(2))?, MAX_IDENTIFIER_BYTES)?;
    let task_id_raw = decode_string(native(items.element(3))?, MAX_IDENTIFIER_BYTES)?;
    let op_sym = decode_symbol(native(items.element(4))?)?;
    let epoch_raw = decode_u64(native(items.element(5))?)?;
    let scope_sym = decode_symbol(native(items.element(6))?)?;
    let join_raw = decode_optional_string(native(items.element(7))?, MAX_IDENTIFIER_BYTES)?;
    let substrate_sym = decode_symbol(native(items.element(8))?)?;
    let reason_raw = decode_optional_string(native(items.element(9))?, MAX_REASON_BYTES)?;

    if !admitted {
        return Ok(GraphEngineDispatchProjection::Rejected {
            reason: reason_raw.unwrap_or_else(|| "dispatch-rejected".to_owned()),
        });
    }

    let request_id = DispatchRequestId::new(request_id_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty request_id"))?;
    let task_id = TaskActorId::new(task_id_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty task_id"))?;
    let operation = parse_operation(&op_sym)?;
    let fencing_epoch =
        FencingEpoch::new(epoch_raw).map_err(GraphEngineProjectionError::DispatchGate)?;
    let scope_mode = parse_scope_mode(&scope_sym)?;
    let join_node_id = match join_raw {
        Some(raw) => Some(
            GraphConvergenceNodeId::new(raw)
                .map_err(|_| GraphEngineProjectionError::Invalid("empty join_node_id"))?,
        ),
        None => None,
    };
    let substrate_target = parse_substrate(&substrate_sym)?;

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

/// Decodes the 5-slot rooted Scheme vector produced by `marlin_graph_engine_reconcile_receipt_vector`.
#[cfg(not(feature = "external-program"))]
pub fn decode_graph_engine_reconcile_vector(
    value: RootedSchemeObject<'_>,
) -> Result<ReceiptReconciliationDecision, GraphEngineProjectionError> {
    let RawReconcileVector(version, accepted, epoch_raw, status_sym, reason_sym) =
        crate::scheme_types::project_rooted_scheme_object(value)
            .map_err(|_| GraphEngineProjectionError::Invalid("reconcile vector projection failed"))?;
    if version != u64::from(MARLIN_GRAPH_ENGINE_ABI_VERSION) {
        return Err(GraphEngineProjectionError::Invalid(
            "unsupported graph-engine ABI version",
        ));
    }
    let next_epoch =
        FencingEpoch::new(epoch_raw).map_err(GraphEngineProjectionError::DispatchGate)?;
    let next_status = parse_actor_status(&status_sym)?;
    let reason = parse_reconcile_reason(&reason_sym)?;

    Ok(ReceiptReconciliationDecision {
        accepted,
        next_epoch,
        next_status,
        reason,
    })
}

/// Decodes the 5-slot rooted Scheme vector produced by `marlin_graph_engine_reconcile_receipt_vector`.
#[cfg(feature = "external-program")]
pub fn decode_graph_engine_reconcile_vector(
    value: RootedSchemeObject<'_>,
) -> Result<ReceiptReconciliationDecision, GraphEngineProjectionError> {
    let items = native(value.into_collection(CollectionKind::Vector))?;
    if items.len() != 5 {
        return Err(GraphEngineProjectionError::Invalid(
            "reconcile vector must have 5 slots",
        ));
    }
    let version = decode_u64(native(items.element(0))?)?;
    if version != u64::from(MARLIN_GRAPH_ENGINE_ABI_VERSION) {
        return Err(GraphEngineProjectionError::Invalid(
            "unsupported graph-engine ABI version",
        ));
    }
    let accepted = decode_bool(native(items.element(1))?)?;
    let next_epoch = FencingEpoch::new(decode_u64(native(items.element(2))?)?)
        .map_err(GraphEngineProjectionError::DispatchGate)?;
    let next_status = parse_actor_status(&decode_symbol(native(items.element(3))?)?)?;
    let reason = parse_reconcile_reason(&decode_symbol(native(items.element(4))?)?)?;

    Ok(ReceiptReconciliationDecision {
        accepted,
        next_epoch,
        next_status,
        reason,
    })
}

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

/// Decodes the 3-slot rooted Scheme vector produced by `marlin_graph_engine_workbench_tabs_vector`,
/// verifying slot 0 is `PinnedIndex` and read-only peeks are strictly disjoint from active tasks.
#[cfg(not(feature = "external-program"))]
pub fn decode_graph_engine_workbench_tabs_vector(
    value: RootedSchemeObject<'_>,
) -> Result<WorkbenchTabProjection, GraphEngineProjectionError> {
    let RawWorkbenchTabsVector(version, focused_raw, raw_tabs) =
        crate::scheme_types::project_rooted_scheme_object(value).map_err(|_| {
            GraphEngineProjectionError::Invalid("workbench tabs vector projection failed")
        })?;
    if version != u64::from(MARLIN_GRAPH_ENGINE_ABI_VERSION) {
        return Err(GraphEngineProjectionError::Invalid(
            "unsupported graph-engine ABI version",
        ));
    }
    let focused_task_id = match focused_raw.into_optional_bounded(MAX_IDENTIFIER_BYTES)? {
        Some(raw) => Some(
            TaskActorId::new(raw)
                .map_err(|_| GraphEngineProjectionError::Invalid("empty focused_task_id"))?,
        ),
        None => None,
    };
    if raw_tabs.is_empty() || raw_tabs.len() > MAX_WORKBENCH_TABS {
        return Err(GraphEngineProjectionError::Invalid(
            "workbench tab count out of bounds",
        ));
    }

    let mut tabs = Vec::with_capacity(raw_tabs.len());
    let mut active_ids = BTreeSet::new();
    let mut peek_ids = BTreeSet::new();

    for RawWorkbenchTabEntry(kind_sym, id, title, raw_status, focused, fencing_epoch) in raw_tabs {
        if id.len() > MAX_IDENTIFIER_BYTES
            || title.len() > MAX_IDENTIFIER_BYTES
            || raw_status.len() > MAX_IDENTIFIER_BYTES
        {
            return Err(GraphEngineProjectionError::Invalid(
                "string exceeds byte limit",
            ));
        }
        let kind = parse_tab_kind(&kind_sym)?;
        let status_label = match kind {
            WorkbenchTabKind::ActiveTask => format!("{:?}", parse_actor_status(&raw_status)?),
            WorkbenchTabKind::PinnedIndex | WorkbenchTabKind::ReadOnlyPeek => raw_status,
        };
        match kind {
            WorkbenchTabKind::PinnedIndex => {}
            WorkbenchTabKind::ActiveTask => {
                if !active_ids.insert(id.clone()) {
                    return Err(GraphEngineProjectionError::Invalid(
                        "duplicate active task tab",
                    ));
                }
            }
            WorkbenchTabKind::ReadOnlyPeek => {
                if active_ids.contains(&id) || !peek_ids.insert(id.clone()) {
                    return Err(GraphEngineProjectionError::Invalid(
                        "read-only peek overlaps active task or duplicates peek",
                    ));
                }
            }
        }
        tabs.push(WorkbenchTabEntry {
            kind,
            id,
            title,
            status_label,
            focused,
            fencing_epoch,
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

/// Decodes the 3-slot rooted Scheme vector produced by `marlin_graph_engine_workbench_tabs_vector`,
/// verifying slot 0 is `PinnedIndex` and read-only peeks are strictly disjoint from active tasks.
#[cfg(feature = "external-program")]
pub fn decode_graph_engine_workbench_tabs_vector(
    value: RootedSchemeObject<'_>,
) -> Result<WorkbenchTabProjection, GraphEngineProjectionError> {
    let items = native(value.into_collection(CollectionKind::Vector))?;
    if items.len() != 3 {
        return Err(GraphEngineProjectionError::Invalid(
            "workbench tabs vector must have 3 slots",
        ));
    }
    let version = decode_u64(native(items.element(0))?)?;
    if version != u64::from(MARLIN_GRAPH_ENGINE_ABI_VERSION) {
        return Err(GraphEngineProjectionError::Invalid(
            "unsupported graph-engine ABI version",
        ));
    }
    let focused_raw = decode_optional_string(native(items.element(1))?, MAX_IDENTIFIER_BYTES)?;
    let focused_task_id = match focused_raw {
        Some(raw) => Some(
            TaskActorId::new(raw)
                .map_err(|_| GraphEngineProjectionError::Invalid("empty focused_task_id"))?,
        ),
        None => None,
    };
    let raw_tabs = native(native(items.element(2))?.into_collection(CollectionKind::Vector))?;
    if raw_tabs.is_empty() || raw_tabs.len() > MAX_WORKBENCH_TABS {
        return Err(GraphEngineProjectionError::Invalid(
            "workbench tab count out of bounds",
        ));
    }

    let mut tabs = Vec::with_capacity(raw_tabs.len());
    let mut active_ids = BTreeSet::new();
    let mut peek_ids = BTreeSet::new();

    for index in 0..raw_tabs.len() {
        let entry_vec =
            native(native(raw_tabs.element(index))?.into_collection(CollectionKind::Vector))?;
        if entry_vec.len() != 6 {
            return Err(GraphEngineProjectionError::Invalid(
                "workbench tab entry must have 6 slots",
            ));
        }
        let kind = parse_tab_kind(&decode_symbol(native(entry_vec.element(0))?)?)?;
        let id = decode_string(native(entry_vec.element(1))?, MAX_IDENTIFIER_BYTES)?;
        let title = decode_string(native(entry_vec.element(2))?, MAX_IDENTIFIER_BYTES)?;
        let raw_status = decode_symbol(native(entry_vec.element(3))?)?;
        let status_label = match kind {
            WorkbenchTabKind::ActiveTask => format!("{:?}", parse_actor_status(&raw_status)?),
            WorkbenchTabKind::PinnedIndex | WorkbenchTabKind::ReadOnlyPeek => raw_status,
        };
        let focused = decode_bool(native(entry_vec.element(4))?)?;
        let fencing_epoch = decode_u64(native(entry_vec.element(5))?)?;

        match kind {
            WorkbenchTabKind::PinnedIndex => {}
            WorkbenchTabKind::ActiveTask => {
                if !active_ids.insert(id.clone()) {
                    return Err(GraphEngineProjectionError::Invalid(
                        "duplicate active task tab",
                    ));
                }
            }
            WorkbenchTabKind::ReadOnlyPeek => {
                if active_ids.contains(&id) || !peek_ids.insert(id.clone()) {
                    return Err(GraphEngineProjectionError::Invalid(
                        "read-only peek overlaps active task or duplicates peek",
                    ));
                }
            }
        }

        tabs.push(WorkbenchTabEntry {
            kind,
            id,
            title,
            status_label,
            focused,
            fencing_epoch,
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

/// Decodes the 13-slot rooted Scheme vector produced by `marlin_graph_engine_governed_context_vector`
/// and passes admitted capsules through Rust's fail-closed `admit_governed_context_capsule` gate.
#[cfg(not(feature = "external-program"))]
pub fn decode_graph_engine_governed_context_vector(
    value: RootedSchemeObject<'_>,
) -> Result<GraphEngineGovernedContextProjection, GraphEngineProjectionError> {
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
    if version != u64::from(MARLIN_GRAPH_ENGINE_ABI_VERSION) {
        return Err(GraphEngineProjectionError::Invalid(
            "unsupported graph-engine ABI version",
        ));
    }
    if task_id_raw.len() > MAX_IDENTIFIER_BYTES || kv_digest_raw.len() > MAX_IDENTIFIER_BYTES {
        return Err(GraphEngineProjectionError::Invalid(
            "string exceeds byte limit",
        ));
    }
    let reason_raw = reason_raw.into_optional_bounded(MAX_REASON_BYTES)?;

    if !admitted {
        return Ok(GraphEngineGovernedContextProjection::Rejected {
            reason: reason_raw.unwrap_or_else(|| "governed-context-rejected".to_owned()),
        });
    }

    let task_id = TaskActorId::new(task_id_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty task_id"))?;
    let kv_prefix_digest = KvPrefixDigest::new(kv_digest_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty kv_prefix_digest"))?;
    let disclosure_depth = parse_disclosure_depth(&depth_sym)?;
    let quarantined_memory_count = u32::try_from(quarantined_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("quarantined count overflow"))?;
    let detour_mode = parse_detour_mode(&detour_sym)?;

    let capsule = GovernedContextCapsule {
        task_id,
        context_cut,
        kv_prefix_digest,
        disclosure_depth,
        has_active_defeater,
        quarantined_memory_count,
        sandbox_admitted,
        cedar_handoff_valid,
        detour_mode,
        auto_archive_enabled,
    };
    let witness = admit_governed_context_capsule(capsule)
        .map_err(GraphEngineProjectionError::GovernedContextGate)?;
    Ok(GraphEngineGovernedContextProjection::Admitted(witness))
}

/// Decodes the 13-slot rooted Scheme vector produced by `marlin_graph_engine_governed_context_vector`
/// and passes admitted capsules through Rust's fail-closed `admit_governed_context_capsule` gate.
#[cfg(feature = "external-program")]
pub fn decode_graph_engine_governed_context_vector(
    value: RootedSchemeObject<'_>,
) -> Result<GraphEngineGovernedContextProjection, GraphEngineProjectionError> {
    let items = native(value.into_collection(CollectionKind::Vector))?;
    if items.len() != 13 {
        return Err(GraphEngineProjectionError::Invalid(
            "governed context vector must have 13 slots",
        ));
    }
    let version = decode_u64(native(items.element(0))?)?;
    if version != u64::from(MARLIN_GRAPH_ENGINE_ABI_VERSION) {
        return Err(GraphEngineProjectionError::Invalid(
            "unsupported graph-engine ABI version",
        ));
    }
    let admitted = decode_bool(native(items.element(1))?)?;
    let task_id_raw = decode_string(native(items.element(2))?, MAX_IDENTIFIER_BYTES)?;
    let context_cut = decode_u64(native(items.element(3))?)?;
    let kv_digest_raw = decode_string(native(items.element(4))?, MAX_IDENTIFIER_BYTES)?;
    let depth_sym = decode_symbol(native(items.element(5))?)?;
    let has_active_defeater = decode_bool(native(items.element(6))?)?;
    let quarantined_raw = decode_u64(native(items.element(7))?)?;
    let sandbox_admitted = decode_bool(native(items.element(8))?)?;
    let cedar_handoff_valid = decode_bool(native(items.element(9))?)?;
    let detour_sym = decode_symbol(native(items.element(10))?)?;
    let auto_archive_enabled = decode_bool(native(items.element(11))?)?;
    let reason_raw = decode_optional_string(native(items.element(12))?, MAX_REASON_BYTES)?;

    if !admitted {
        return Ok(GraphEngineGovernedContextProjection::Rejected {
            reason: reason_raw.unwrap_or_else(|| "governed-context-rejected".to_owned()),
        });
    }

    let task_id = TaskActorId::new(task_id_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty task_id"))?;
    let kv_prefix_digest = KvPrefixDigest::new(kv_digest_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("empty kv_prefix_digest"))?;
    let disclosure_depth = parse_disclosure_depth(&depth_sym)?;
    let quarantined_memory_count = u32::try_from(quarantined_raw)
        .map_err(|_| GraphEngineProjectionError::Invalid("quarantined count overflow"))?;
    let detour_mode = parse_detour_mode(&detour_sym)?;

    let capsule = GovernedContextCapsule {
        task_id,
        context_cut,
        kv_prefix_digest,
        disclosure_depth,
        has_active_defeater,
        quarantined_memory_count,
        sandbox_admitted,
        cedar_handoff_valid,
        detour_mode,
        auto_archive_enabled,
    };
    let witness = admit_governed_context_capsule(capsule)
        .map_err(GraphEngineProjectionError::GovernedContextGate)?;
    Ok(GraphEngineGovernedContextProjection::Admitted(witness))
}
