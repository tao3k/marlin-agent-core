// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Rooted Gerbil Scheme C-ABI projection for Marlin's Session-free `GraphEngine`
//! `TaskActor` dispatch, anti-split-brain receipt reconciliation, and Workbench tabs.

use std::collections::BTreeSet;
use std::fmt::{self, Display};

#[cfg(feature = "external-program")]
use gerbil_scheme::{IdentifierBuffer, ObjectKind};
use gerbil_scheme::{
    CollectionKind, GerbilRuntime, IdentifierKind, RootedSchemeObject, SchemeScalar,
};
use marlin_agent_graph::{
    AdmittedGovernedContext, AdmittedMarlinDispatch, DetourMode, DisclosureDepth,
    DispatchRequestId, ExecutionReceiptStatus, FencingEpoch, GovernedContextCapsule,
    GovernedContextRejection, GraphConvergenceNodeId, GraphDispatchOperation,
    GraphDispatchRejection, GraphSubstrateTarget, KvPrefixDigest, MarlinDispatchEnvelope,
    MarlinExecutionReceipt, ReceiptReconciliationDecision, ReceiptReconciliationReason,
    TaskActorCursor, TaskActorId, TaskActorScopeMode, TaskActorStatus, WorkbenchActiveTaskInput,
    WorkbenchTabEntry, WorkbenchTabKind, WorkbenchTabProjection, admit_governed_context_capsule,
    admit_marlin_dispatch,
};

use crate::{
    GerbilSchemeAbiSymbol, GerbilSchemeCAbiContract, GerbilSchemeCAbiId,
    GerbilSchemeCAbiReadinessPlan,
};

/// Native ABI id for Marlin's rooted `GraphEngine` projection boundary.
pub const MARLIN_GRAPH_ENGINE_ABI_ID: &str = "marlin.agent.graph-engine.native-projection";

/// Native ABI version expected for `GraphEngine` rooted vector payloads.
pub const MARLIN_GRAPH_ENGINE_ABI_VERSION: u32 = 1;

/// C-ABI symbol projecting a `MarlinDispatchEnvelope` rooted vector.
pub const MARLIN_GRAPH_ENGINE_DISPATCH_SYMBOL: &str = "marlin_graph_engine_dispatch_vector";

/// C-ABI symbol reconciling a `MarlinExecutionReceipt` rooted vector.
pub const MARLIN_GRAPH_ENGINE_RECONCILE_SYMBOL: &str =
    "marlin_graph_engine_reconcile_receipt_vector";

/// C-ABI symbol projecting a `WorkbenchTabProjection` rooted vector.
pub const MARLIN_GRAPH_ENGINE_WORKBENCH_TABS_SYMBOL: &str =
    "marlin_graph_engine_workbench_tabs_vector";

/// C-ABI symbol projecting a governed `ai-agentic-context` + Design 165 detour capsule vector.
pub const MARLIN_GRAPH_ENGINE_GOVERNED_CONTEXT_SYMBOL: &str =
    "marlin_graph_engine_governed_context_vector";

const MAX_IDENTIFIER_BYTES: usize = 256;
const MAX_REASON_BYTES: usize = 512;
const MAX_WORKBENCH_TABS: usize = 256;

/// Native ABI contract declared by `scheme/c-abi/graph-engine.ss`.
pub fn marlin_graph_engine_abi_contract() -> GerbilSchemeCAbiContract {
    GerbilSchemeCAbiContract::new(
        GerbilSchemeCAbiId::new(MARLIN_GRAPH_ENGINE_ABI_ID),
        MARLIN_GRAPH_ENGINE_ABI_VERSION,
    )
    .with_exported_symbols([
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_DISPATCH_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_RECONCILE_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_WORKBENCH_TABS_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_GOVERNED_CONTEXT_SYMBOL),
    ])
}

/// Readiness plan verified before invoking `scheme/c-abi/graph-engine.ss`.
pub fn marlin_graph_engine_readiness_plan() -> GerbilSchemeCAbiReadinessPlan {
    GerbilSchemeCAbiReadinessPlan::new(
        GerbilSchemeCAbiId::new(MARLIN_GRAPH_ENGINE_ABI_ID),
        MARLIN_GRAPH_ENGINE_ABI_VERSION,
    )
    .with_exported_symbols([
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_DISPATCH_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_RECONCILE_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_WORKBENCH_TABS_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_GOVERNED_CONTEXT_SYMBOL),
    ])
}

/// Decoded dispatch projection returned by `marlin_graph_engine_dispatch_vector`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GraphEngineDispatchProjection {
    /// Admitted by both Scheme validation and Rust's `admit_marlin_dispatch` gate.
    Admitted(AdmittedMarlinDispatch),
    /// Rejected fail-closed by Scheme validation with a structured reason.
    Rejected { reason: String },
}

/// Decoded governed-context projection returned by `marlin_graph_engine_governed_context_vector`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GraphEngineGovernedContextProjection {
    /// Admitted by both Scheme governance assembly and Rust's `admit_governed_context_capsule` gate.
    Admitted(AdmittedGovernedContext),
    /// Rejected fail-closed by Scheme governance checks with a structured reason.
    Rejected { reason: String },
}

/// Decode or admission rejection on the rooted `GraphEngine` C-ABI boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GraphEngineProjectionError {
    /// Native Gambit/Gerbil rooted-object extraction error.
    Native(String),
    /// Malformed vector arity, type, or invariant violation.
    Invalid(&'static str),
    /// Scheme marked a dispatch admitted, but Rust's readiness gate rejected it.
    DispatchGate(GraphDispatchRejection),
    /// Scheme marked a governed context capsule admitted, but Rust's governance gate rejected it.
    GovernedContextGate(GovernedContextRejection),
}

impl Display for GraphEngineProjectionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Native(message) => {
                write!(
                    formatter,
                    "graph-engine native projection failed: {message}"
                )
            }
            Self::Invalid(message) => {
                write!(formatter, "invalid graph-engine projection: {message}")
            }
            Self::DispatchGate(rejection) => {
                write!(
                    formatter,
                    "graph-engine dispatch gate rejected: {rejection}"
                )
            }
            Self::GovernedContextGate(rejection) => {
                write!(
                    formatter,
                    "graph-engine governed context gate rejected: {rejection}"
                )
            }
        }
    }
}

impl std::error::Error for GraphEngineProjectionError {}

fn native<T>(result: Result<T, impl Display>) -> Result<T, GraphEngineProjectionError> {
    result.map_err(|error| GraphEngineProjectionError::Native(error.to_string()))
}

#[cfg(feature = "external-program")]
fn decode_bool(value: RootedSchemeObject<'_>) -> Result<bool, GraphEngineProjectionError> {
    match native(value.as_ref().scalar())? {
        SchemeScalar::Boolean(flag) => Ok(flag),
        _ => Err(GraphEngineProjectionError::Invalid("expected boolean")),
    }
}

#[cfg(feature = "external-program")]
fn decode_u64(value: RootedSchemeObject<'_>) -> Result<u64, GraphEngineProjectionError> {
    match native(value.as_ref().scalar())? {
        SchemeScalar::Fixnum(number) if number >= 0 => Ok(number as u64),
        _ => Err(GraphEngineProjectionError::Invalid(
            "expected non-negative fixnum",
        )),
    }
}

#[cfg(feature = "external-program")]
fn decode_symbol(value: RootedSchemeObject<'_>) -> Result<String, GraphEngineProjectionError> {
    if native(value.as_ref().kind())? != ObjectKind::Symbol {
        return Err(GraphEngineProjectionError::Invalid("expected symbol"));
    }
    let mut buffer = IdentifierBuffer::default();
    native(value.as_ref().copy_identifier_names(&mut buffer))?;
    let Some((IdentifierKind::Symbol, name)) = buffer.get(0) else {
        return Err(GraphEngineProjectionError::Invalid("invalid symbol"));
    };
    if buffer.len() != 1 || name.is_empty() || name.len() > MAX_IDENTIFIER_BYTES {
        return Err(GraphEngineProjectionError::Invalid("invalid symbol length"));
    }
    Ok(name.to_owned())
}

#[cfg(feature = "external-program")]
fn decode_string(
    value: RootedSchemeObject<'_>,
    max_bytes: usize,
) -> Result<String, GraphEngineProjectionError> {
    let string_obj = native(value.into_string())?;
    if native(string_obj.len().into_result())? > max_bytes {
        return Err(GraphEngineProjectionError::Invalid(
            "string exceeds byte limit",
        ));
    }
    let text = native(string_obj.to_string().into_result())?;
    if text.len() > max_bytes {
        return Err(GraphEngineProjectionError::Invalid(
            "string exceeds byte limit",
        ));
    }
    Ok(text)
}

#[cfg(feature = "external-program")]
fn decode_optional_string(
    value: RootedSchemeObject<'_>,
    max_bytes: usize,
) -> Result<Option<String>, GraphEngineProjectionError> {
    match native(value.as_ref().kind())? {
        ObjectKind::Boolean
            if matches!(
                native(value.as_ref().scalar())?,
                SchemeScalar::Boolean(false)
            ) =>
        {
            Ok(None)
        }
        ObjectKind::String => Ok(Some(decode_string(value, max_bytes)?)),
        _ => Err(GraphEngineProjectionError::Invalid(
            "expected #f or string value",
        )),
    }
}

fn parse_operation(name: &str) -> Result<GraphDispatchOperation, GraphEngineProjectionError> {
    match name {
        "execute-frontier" => Ok(GraphDispatchOperation::ExecuteFrontier),
        "apply-steering" => Ok(GraphDispatchOperation::ApplySteering),
        "converge-apex" => Ok(GraphDispatchOperation::ConvergeApex),
        "commit-settlement" => Ok(GraphDispatchOperation::CommitSettlement),
        _ => Err(GraphEngineProjectionError::Invalid(
            "unknown dispatch operation",
        )),
    }
}

fn parse_scope_mode(name: &str) -> Result<TaskActorScopeMode, GraphEngineProjectionError> {
    match name {
        "project" => Ok(TaskActorScopeMode::Project),
        "detached" => Ok(TaskActorScopeMode::Detached),
        _ => Err(GraphEngineProjectionError::Invalid("unknown scope mode")),
    }
}

fn parse_substrate(name: &str) -> Result<GraphSubstrateTarget, GraphEngineProjectionError> {
    match name {
        "pure-memory" => Ok(GraphSubstrateTarget::PureMemory),
        "sqlite-turso" => Ok(GraphSubstrateTarget::SqliteTurso),
        _ => Err(GraphEngineProjectionError::Invalid(
            "unknown substrate target",
        )),
    }
}

fn parse_actor_status(name: &str) -> Result<TaskActorStatus, GraphEngineProjectionError> {
    match name {
        "open-focus" => Ok(TaskActorStatus::OpenFocus),
        "running" => Ok(TaskActorStatus::Running),
        "waiting-steering" => Ok(TaskActorStatus::WaitingSteering),
        "settled" => Ok(TaskActorStatus::Settled),
        "failed" => Ok(TaskActorStatus::Failed),
        "aborted" => Ok(TaskActorStatus::Aborted),
        _ => Err(GraphEngineProjectionError::Invalid("unknown actor status")),
    }
}

fn parse_reconcile_reason(
    name: &str,
) -> Result<ReceiptReconciliationReason, GraphEngineProjectionError> {
    match name {
        "accepted" => Ok(ReceiptReconciliationReason::Accepted),
        "awaiting-steering-convergence" => {
            Ok(ReceiptReconciliationReason::AwaitingSteeringConvergence)
        }
        "settled" => Ok(ReceiptReconciliationReason::Settled),
        "execution-failed" => Ok(ReceiptReconciliationReason::ExecutionFailed),
        "task-id-mismatch" => Ok(ReceiptReconciliationReason::TaskIdMismatch),
        "actor-already-terminal" => Ok(ReceiptReconciliationReason::ActorAlreadyTerminal),
        "stale-fencing-epoch" => Ok(ReceiptReconciliationReason::StaleFencingEpoch),
        "future-fencing-epoch" => Ok(ReceiptReconciliationReason::FutureFencingEpoch),
        "cannot-settle-with-pending-steering" => {
            Ok(ReceiptReconciliationReason::CannotSettleWithPendingSteering)
        }
        _ => Err(GraphEngineProjectionError::Invalid(
            "unknown reconciliation reason",
        )),
    }
}

fn parse_tab_kind(name: &str) -> Result<WorkbenchTabKind, GraphEngineProjectionError> {
    match name {
        "pinned-index" => Ok(WorkbenchTabKind::PinnedIndex),
        "active-task" => Ok(WorkbenchTabKind::ActiveTask),
        "read-only-peek" => Ok(WorkbenchTabKind::ReadOnlyPeek),
        _ => Err(GraphEngineProjectionError::Invalid(
            "unknown workbench tab kind",
        )),
    }
}

fn parse_disclosure_depth(name: &str) -> Result<DisclosureDepth, GraphEngineProjectionError> {
    match name {
        "L0" => Ok(DisclosureDepth::L0),
        "L1" => Ok(DisclosureDepth::L1),
        "L2" => Ok(DisclosureDepth::L2),
        "L3" => Ok(DisclosureDepth::L3),
        _ => Err(GraphEngineProjectionError::Invalid(
            "unknown disclosure depth",
        )),
    }
}

fn parse_detour_mode(name: &str) -> Result<DetourMode, GraphEngineProjectionError> {
    match name {
        "mainline" => Ok(DetourMode::Mainline),
        "blocker-active" => Ok(DetourMode::BlockerActive),
        "side-quest-active" => Ok(DetourMode::SideQuestActive),
        _ => Err(GraphEngineProjectionError::Invalid("unknown detour mode")),
    }
}

fn disclosure_depth_symbol(depth: DisclosureDepth) -> &'static str {
    match depth {
        DisclosureDepth::L0 => "L0",
        DisclosureDepth::L1 => "L1",
        DisclosureDepth::L2 => "L2",
        DisclosureDepth::L3 => "L3",
    }
}

fn detour_mode_symbol(mode: DetourMode) -> &'static str {
    match mode {
        DetourMode::Mainline => "mainline",
        DetourMode::BlockerActive => "blocker-active",
        DetourMode::SideQuestActive => "side-quest-active",
    }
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

/// Linked native C-ABI function pointers exported by `scheme/c-abi/graph-engine.ss`.
#[derive(Clone, Copy, Debug)]
pub struct GraphEngineLinkedExports {
    /// Exported symbol `marlin_graph_engine_dispatch_vector`.
    pub dispatch_vector: unsafe extern "C" fn(i64) -> i64,
    /// Exported symbol `marlin_graph_engine_reconcile_receipt_vector`.
    pub reconcile_receipt_vector: unsafe extern "C" fn(i64) -> i64,
    /// Exported symbol `marlin_graph_engine_workbench_tabs_vector`.
    pub workbench_tabs_vector: unsafe extern "C" fn(i64) -> i64,
    /// Exported symbol `marlin_graph_engine_governed_context_vector`.
    pub governed_context_vector: unsafe extern "C" fn(i64) -> i64,
}

/// Active-task row encoded into `marlin_graph_engine_workbench_tabs_vector`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GraphEngineWorkbenchTaskRow {
    /// Active task metadata.
    pub task: WorkbenchActiveTaskInput,
    /// Scope isolation mode for the active task.
    pub scope_mode: TaskActorScopeMode,
}

fn operation_symbol(operation: GraphDispatchOperation) -> &'static str {
    match operation {
        GraphDispatchOperation::ExecuteFrontier => "execute-frontier",
        GraphDispatchOperation::ApplySteering => "apply-steering",
        GraphDispatchOperation::ConvergeApex => "converge-apex",
        GraphDispatchOperation::CommitSettlement => "commit-settlement",
    }
}

fn scope_mode_symbol(scope_mode: TaskActorScopeMode) -> &'static str {
    match scope_mode {
        TaskActorScopeMode::Project => "project",
        TaskActorScopeMode::Detached => "detached",
    }
}

fn substrate_symbol(substrate: GraphSubstrateTarget) -> &'static str {
    match substrate {
        GraphSubstrateTarget::PureMemory => "pure-memory",
        GraphSubstrateTarget::SqliteTurso => "sqlite-turso",
    }
}

fn actor_status_symbol(status: TaskActorStatus) -> &'static str {
    match status {
        TaskActorStatus::OpenFocus => "open-focus",
        TaskActorStatus::Running => "running",
        TaskActorStatus::WaitingSteering => "waiting-steering",
        TaskActorStatus::Settled => "settled",
        TaskActorStatus::Failed => "failed",
        TaskActorStatus::Aborted => "aborted",
    }
}

fn receipt_status_symbol(status: ExecutionReceiptStatus) -> &'static str {
    match status {
        ExecutionReceiptStatus::Ok => "ok",
        ExecutionReceiptStatus::Settled => "settled",
        ExecutionReceiptStatus::Failed => "failed",
        ExecutionReceiptStatus::Rejected => "rejected",
    }
}

fn encode_u64<'vm>(
    runtime: &'vm GerbilRuntime,
    value: u64,
) -> Result<RootedSchemeObject<'vm>, GraphEngineProjectionError> {
    let fixnum = isize::try_from(value)
        .map_err(|_| GraphEngineProjectionError::Invalid("u64 overflows fixnum"))?;
    native(runtime.scalar_object(SchemeScalar::Fixnum(fixnum)))
}

fn encode_optional_str<'vm>(
    runtime: &'vm GerbilRuntime,
    value: Option<&str>,
) -> Result<RootedSchemeObject<'vm>, GraphEngineProjectionError> {
    match value {
        Some(text) => Ok(native(runtime.string_from_utf8(text))?.into_object()),
        None => native(runtime.scalar_object(SchemeScalar::Boolean(false))),
    }
}

/// Encodes a `MarlinDispatchEnvelope` into the 7-slot rooted vector expected by
/// `marlin_graph_engine_dispatch_vector`.
pub fn encode_graph_engine_dispatch_request<'vm>(
    runtime: &'vm GerbilRuntime,
    envelope: &MarlinDispatchEnvelope,
) -> Result<RootedSchemeObject<'vm>, GraphEngineProjectionError> {
    let request_id = native(runtime.string_from_utf8(envelope.request_id.as_str()))?.into_object();
    let task_id = native(runtime.string_from_utf8(envelope.task_id.as_str()))?.into_object();
    let op = native(
        runtime.intern_identifier(IdentifierKind::Symbol, operation_symbol(envelope.operation)),
    )?;
    let epoch = encode_u64(runtime, envelope.fencing_epoch.value())?;
    let scope = native(runtime.intern_identifier(
        IdentifierKind::Symbol,
        scope_mode_symbol(envelope.scope_mode),
    ))?;
    let join = encode_optional_str(
        runtime,
        envelope.join_node_id.as_ref().map(|id| id.as_str()),
    )?;
    let substrate = native(runtime.intern_identifier(
        IdentifierKind::Symbol,
        substrate_symbol(envelope.substrate_target),
    ))?;
    Ok(native(runtime.collection_from_objects(
        CollectionKind::Vector,
        &[
            &request_id,
            &task_id,
            &op,
            &epoch,
            &scope,
            &join,
            &substrate,
        ],
    ))?
    .into_object())
}

/// Encodes a `(TaskActorCursor, MarlinExecutionReceipt)` pair into the 8-slot rooted vector
/// expected by `marlin_graph_engine_reconcile_receipt_vector`.
pub fn encode_graph_engine_reconcile_request<'vm>(
    runtime: &'vm GerbilRuntime,
    cursor: &TaskActorCursor,
    receipt: &MarlinExecutionReceipt,
) -> Result<RootedSchemeObject<'vm>, GraphEngineProjectionError> {
    let actor_task_id = native(runtime.string_from_utf8(cursor.task_id.as_str()))?.into_object();
    let actor_epoch = encode_u64(runtime, cursor.fencing_epoch.value())?;
    let actor_status = native(
        runtime.intern_identifier(IdentifierKind::Symbol, actor_status_symbol(cursor.status)),
    )?;
    let pending_steering = encode_u64(runtime, u64::from(cursor.pending_steering_branches))?;
    let receipt_req_id =
        native(runtime.string_from_utf8(receipt.request_id.as_str()))?.into_object();
    let receipt_task_id = native(runtime.string_from_utf8(receipt.task_id.as_str()))?.into_object();
    let receipt_epoch = encode_u64(runtime, receipt.fencing_epoch.value())?;
    let receipt_status = native(runtime.intern_identifier(
        IdentifierKind::Symbol,
        receipt_status_symbol(receipt.status),
    ))?;
    Ok(native(runtime.collection_from_objects(
        CollectionKind::Vector,
        &[
            &actor_task_id,
            &actor_epoch,
            &actor_status,
            &pending_steering,
            &receipt_req_id,
            &receipt_task_id,
            &receipt_epoch,
            &receipt_status,
        ],
    ))?
    .into_object())
}

/// Encodes Workbench tab inputs into the 3-slot rooted vector expected by
/// `marlin_graph_engine_workbench_tabs_vector`.
pub fn encode_graph_engine_workbench_tabs_request<'vm>(
    runtime: &'vm GerbilRuntime,
    focused_task_id: Option<&TaskActorId>,
    active_tasks: &[GraphEngineWorkbenchTaskRow],
    peek_task_ids: &[TaskActorId],
) -> Result<RootedSchemeObject<'vm>, GraphEngineProjectionError> {
    let focused = encode_optional_str(runtime, focused_task_id.map(|id| id.as_str()))?;
    let mut active_rows = Vec::with_capacity(active_tasks.len());
    for row in active_tasks {
        let tid = native(runtime.string_from_utf8(row.task.task_id.as_str()))?.into_object();
        let title = native(runtime.string_from_utf8(&row.task.title))?.into_object();
        let status = native(
            runtime.intern_identifier(IdentifierKind::Symbol, actor_status_symbol(row.task.status)),
        )?;
        let scope = native(
            runtime.intern_identifier(IdentifierKind::Symbol, scope_mode_symbol(row.scope_mode)),
        )?;
        let epoch = encode_u64(runtime, row.task.fencing_epoch.value())?;
        let vec = native(runtime.collection_from_objects(
            CollectionKind::Vector,
            &[&tid, &title, &status, &scope, &epoch],
        ))?
        .into_object();
        active_rows.push(vec);
    }
    let active_refs: Vec<&RootedSchemeObject<'vm>> = active_rows.iter().collect();
    let active_vec = native(runtime.collection_from_objects(CollectionKind::Vector, &active_refs))?
        .into_object();

    let mut peek_objs = Vec::with_capacity(peek_task_ids.len());
    for peek_id in peek_task_ids {
        peek_objs.push(native(runtime.string_from_utf8(peek_id.as_str()))?.into_object());
    }
    let peek_refs: Vec<&RootedSchemeObject<'vm>> = peek_objs.iter().collect();
    let peek_vec =
        native(runtime.collection_from_objects(CollectionKind::Vector, &peek_refs))?.into_object();

    Ok(native(
        runtime
            .collection_from_objects(CollectionKind::Vector, &[&focused, &active_vec, &peek_vec]),
    )?
    .into_object())
}

/// Invokes the linked `marlin_graph_engine_dispatch_vector` C-ABI symbol and decodes the result.
///
/// # Safety
/// `export` must belong to `runtime`'s initialized linked programme and return a fresh strong root.
pub unsafe fn invoke_linked_graph_engine_dispatch(
    runtime: &GerbilRuntime,
    export: unsafe extern "C" fn(i64) -> i64,
    envelope: &MarlinDispatchEnvelope,
) -> Result<GraphEngineDispatchProjection, GraphEngineProjectionError> {
    let procedure = native(unsafe { runtime.bind_object_export(export) })?;
    let input = encode_graph_engine_dispatch_request(runtime, envelope)?;
    let output = native(procedure.call(&input).into_result())?;
    decode_graph_engine_dispatch_vector(output)
}

/// Invokes the linked `marlin_graph_engine_reconcile_receipt_vector` C-ABI symbol and decodes the result.
///
/// # Safety
/// `export` must belong to `runtime`'s initialized linked programme and return a fresh strong root.
pub unsafe fn invoke_linked_graph_engine_reconcile(
    runtime: &GerbilRuntime,
    export: unsafe extern "C" fn(i64) -> i64,
    cursor: &TaskActorCursor,
    receipt: &MarlinExecutionReceipt,
) -> Result<ReceiptReconciliationDecision, GraphEngineProjectionError> {
    let procedure = native(unsafe { runtime.bind_object_export(export) })?;
    let input = encode_graph_engine_reconcile_request(runtime, cursor, receipt)?;
    let output = native(procedure.call(&input).into_result())?;
    decode_graph_engine_reconcile_vector(output)
}

/// Invokes the linked `marlin_graph_engine_workbench_tabs_vector` C-ABI symbol and decodes the result.
///
/// # Safety
/// `export` must belong to `runtime`'s initialized linked programme and return a fresh strong root.
pub unsafe fn invoke_linked_graph_engine_workbench_tabs(
    runtime: &GerbilRuntime,
    export: unsafe extern "C" fn(i64) -> i64,
    focused_task_id: Option<&TaskActorId>,
    active_tasks: &[GraphEngineWorkbenchTaskRow],
    peek_task_ids: &[TaskActorId],
) -> Result<WorkbenchTabProjection, GraphEngineProjectionError> {
    let procedure = native(unsafe { runtime.bind_object_export(export) })?;
    let input = encode_graph_engine_workbench_tabs_request(
        runtime,
        focused_task_id,
        active_tasks,
        peek_task_ids,
    )?;
    let output = native(procedure.call(&input).into_result())?;
    decode_graph_engine_workbench_tabs_vector(output)
}

/// Encodes a `GovernedContextCapsule` into the 10-slot rooted vector expected by
/// `marlin_graph_engine_governed_context_vector`.
pub fn encode_graph_engine_governed_context_request<'vm>(
    runtime: &'vm GerbilRuntime,
    capsule: &GovernedContextCapsule,
) -> Result<RootedSchemeObject<'vm>, GraphEngineProjectionError> {
    let task_id = native(runtime.string_from_utf8(capsule.task_id.as_str()))?.into_object();
    let context_cut = encode_u64(runtime, capsule.context_cut)?;
    let kv_digest =
        native(runtime.string_from_utf8(capsule.kv_prefix_digest.as_str()))?.into_object();
    let depth = native(runtime.intern_identifier(
        IdentifierKind::Symbol,
        disclosure_depth_symbol(capsule.disclosure_depth),
    ))?;
    let defeater =
        native(runtime.scalar_object(SchemeScalar::Boolean(capsule.has_active_defeater)))?;
    let quarantined = encode_u64(runtime, u64::from(capsule.quarantined_memory_count))?;
    let sandbox = native(runtime.scalar_object(SchemeScalar::Boolean(capsule.sandbox_admitted)))?;
    let cedar = native(runtime.scalar_object(SchemeScalar::Boolean(capsule.cedar_handoff_valid)))?;
    let detour = native(runtime.intern_identifier(
        IdentifierKind::Symbol,
        detour_mode_symbol(capsule.detour_mode),
    ))?;
    let auto_archive =
        native(runtime.scalar_object(SchemeScalar::Boolean(capsule.auto_archive_enabled)))?;
    Ok(native(runtime.collection_from_objects(
        CollectionKind::Vector,
        &[
            &task_id,
            &context_cut,
            &kv_digest,
            &depth,
            &defeater,
            &quarantined,
            &sandbox,
            &cedar,
            &detour,
            &auto_archive,
        ],
    ))?
    .into_object())
}

/// Invokes the linked `marlin_graph_engine_governed_context_vector` C-ABI symbol and decodes it.
///
/// # Safety
/// `export` must belong to `runtime`'s initialized linked programme and return a fresh strong root.
pub unsafe fn invoke_linked_graph_engine_governed_context(
    runtime: &GerbilRuntime,
    export: unsafe extern "C" fn(i64) -> i64,
    capsule: &GovernedContextCapsule,
) -> Result<GraphEngineGovernedContextProjection, GraphEngineProjectionError> {
    let procedure = native(unsafe { runtime.bind_object_export(export) })?;
    let input = encode_graph_engine_governed_context_request(runtime, capsule)?;
    let output = native(procedure.call(&input).into_result())?;
    decode_graph_engine_governed_context_vector(output)
}

/// Borrowed bridge binding a live `GerbilRuntime` with `scheme/c-abi/graph-engine.ss` exports.
pub struct GraphEngineLinkedBridge<'vm> {
    runtime: &'vm GerbilRuntime,
    exports: GraphEngineLinkedExports,
}

impl<'vm> GraphEngineLinkedBridge<'vm> {
    /// Creates a bridge over a live `GerbilRuntime` and its linked `GraphEngine` C-ABI symbols.
    ///
    /// # Safety
    /// All symbols in `exports` must belong to `runtime`'s initialized linked programme.
    pub unsafe fn new(runtime: &'vm GerbilRuntime, exports: GraphEngineLinkedExports) -> Self {
        Self { runtime, exports }
    }

    /// Projects and gates a `MarlinDispatchEnvelope` across the rooted Scheme C-ABI.
    pub fn project_dispatch(
        &self,
        envelope: &MarlinDispatchEnvelope,
    ) -> Result<GraphEngineDispatchProjection, GraphEngineProjectionError> {
        // SAFETY: `self.exports` were validated against `self.runtime` at construction.
        unsafe {
            invoke_linked_graph_engine_dispatch(
                self.runtime,
                self.exports.dispatch_vector,
                envelope,
            )
        }
    }

    /// Reconciles an execution receipt against a `TaskActorCursor` across the rooted Scheme C-ABI.
    pub fn reconcile_receipt(
        &self,
        cursor: &TaskActorCursor,
        receipt: &MarlinExecutionReceipt,
    ) -> Result<ReceiptReconciliationDecision, GraphEngineProjectionError> {
        // SAFETY: `self.exports` were validated against `self.runtime` at construction.
        unsafe {
            invoke_linked_graph_engine_reconcile(
                self.runtime,
                self.exports.reconcile_receipt_vector,
                cursor,
                receipt,
            )
        }
    }

    /// Projects pinned-Index Workbench tabs across the rooted Scheme C-ABI.
    pub fn project_workbench_tabs(
        &self,
        focused_task_id: Option<&TaskActorId>,
        active_tasks: &[GraphEngineWorkbenchTaskRow],
        peek_task_ids: &[TaskActorId],
    ) -> Result<WorkbenchTabProjection, GraphEngineProjectionError> {
        // SAFETY: `self.exports` were validated against `self.runtime` at construction.
        unsafe {
            invoke_linked_graph_engine_workbench_tabs(
                self.runtime,
                self.exports.workbench_tabs_vector,
                focused_task_id,
                active_tasks,
                peek_task_ids,
            )
        }
    }

    /// Projects and gates a governed `ai-agentic-context` + Design 165 capsule across C-ABI.
    pub fn project_governed_context(
        &self,
        capsule: &GovernedContextCapsule,
    ) -> Result<GraphEngineGovernedContextProjection, GraphEngineProjectionError> {
        // SAFETY: `self.exports` were validated against `self.runtime` at construction.
        unsafe {
            invoke_linked_graph_engine_governed_context(
                self.runtime,
                self.exports.governed_context_vector,
                capsule,
            )
        }
    }
}

fn map_dispatch_oracle_projection(
    proj: GraphEngineDispatchProjection,
) -> Result<Result<AdmittedMarlinDispatch, GraphDispatchRejection>, String> {
    match proj {
        GraphEngineDispatchProjection::Admitted(admitted) => Ok(Ok(admitted)),
        GraphEngineDispatchProjection::Rejected { reason } => match reason.as_str() {
            "invalid-fencing-epoch" => Ok(Err(GraphDispatchRejection::InvalidFencingEpoch)),
            "steering-requires-join-node-id" => {
                Ok(Err(GraphDispatchRejection::SteeringRequiresJoinNode))
            }
            "detached-scope-cannot-commit-project-settlement" => Ok(Err(
                GraphDispatchRejection::DetachedScopeCannotCommitProjectSettlement,
            )),
            _ => Err(format!("scheme dispatch rejected: {reason}")),
        },
    }
}

fn map_governed_context_oracle_projection(
    proj: GraphEngineGovernedContextProjection,
) -> Result<Result<AdmittedGovernedContext, GovernedContextRejection>, String> {
    match proj {
        GraphEngineGovernedContextProjection::Admitted(admitted) => Ok(Ok(admitted)),
        GraphEngineGovernedContextProjection::Rejected { reason } => match reason.as_str() {
            "invalid-context-cut" => Ok(Err(GovernedContextRejection::InvalidContextCut)),
            "active-defeater-requires-l3-disclosure" => Ok(Err(
                GovernedContextRejection::ActiveDefeaterRequiresL3Disclosure,
            )),
            "sandbox-lethal-trifecta-denied" => {
                Ok(Err(GovernedContextRejection::SandboxLethalTrifectaDenied))
            }
            "invalid-cedar-policy-handoff" => {
                Ok(Err(GovernedContextRejection::InvalidCedarHandoff))
            }
            "blocker-detour-must-disable-auto-archive" => Ok(Err(
                GovernedContextRejection::BlockerDetourMustDisableAutoArchive,
            )),
            _ => Err(format!("scheme governed context rejected: {reason}")),
        },
    }
}

impl<'vm> marlin_agent_graph::GraphEngineOracle for GraphEngineLinkedBridge<'vm> {
    fn project_dispatch(
        &self,
        envelope: &MarlinDispatchEnvelope,
    ) -> Result<Result<AdmittedMarlinDispatch, GraphDispatchRejection>, String> {
        let proj = self.project_dispatch(envelope).map_err(|e| e.to_string())?;
        map_dispatch_oracle_projection(proj)
    }

    fn reconcile_receipt(
        &self,
        cursor: &TaskActorCursor,
        receipt: &MarlinExecutionReceipt,
    ) -> Result<ReceiptReconciliationDecision, String> {
        self.reconcile_receipt(cursor, receipt)
            .map_err(|e| e.to_string())
    }

    fn project_workbench_tabs(
        &self,
        focused_task_id: Option<&TaskActorId>,
        active_tasks: &[marlin_agent_graph::WorkbenchActiveTaskInput],
        peek_task_ids: &[TaskActorId],
    ) -> Result<WorkbenchTabProjection, String> {
        let rows: Vec<GraphEngineWorkbenchTaskRow> = active_tasks
            .iter()
            .map(|row| GraphEngineWorkbenchTaskRow {
                task: row.clone(),
                scope_mode: TaskActorScopeMode::Project,
            })
            .collect();
        self.project_workbench_tabs(focused_task_id, &rows, peek_task_ids)
            .map_err(|e| e.to_string())
    }

    fn project_governed_context(
        &self,
        capsule: &GovernedContextCapsule,
    ) -> Result<Result<AdmittedGovernedContext, GovernedContextRejection>, String> {
        let proj = self
            .project_governed_context(capsule)
            .map_err(|e| e.to_string())?;
        map_governed_context_oracle_projection(proj)
    }
}

/// Borrowed `GraphEngineOracle` backed by 4 live resolved `RootedSchemeObject<'vm>` procedures
/// (e.g., resolved via `GerbilRuntime::resolve_package_export` on
/// `:marlin-agent-core/graph-engine/funcs`).
pub struct GraphEngineRootedOracle<'vm> {
    runtime: &'vm GerbilRuntime,
    dispatch_proc: RootedSchemeObject<'vm>,
    reconcile_proc: RootedSchemeObject<'vm>,
    workbench_tabs_proc: RootedSchemeObject<'vm>,
    governed_context_proc: RootedSchemeObject<'vm>,
}

impl<'vm> GraphEngineRootedOracle<'vm> {
    /// Creates an authoritative live-VM `GraphEngineOracle` over 4 rooted Scheme procedures.
    pub fn new(
        runtime: &'vm GerbilRuntime,
        dispatch_proc: RootedSchemeObject<'vm>,
        reconcile_proc: RootedSchemeObject<'vm>,
        workbench_tabs_proc: RootedSchemeObject<'vm>,
        governed_context_proc: RootedSchemeObject<'vm>,
    ) -> Self {
        Self {
            runtime,
            dispatch_proc,
            reconcile_proc,
            workbench_tabs_proc,
            governed_context_proc,
        }
    }
}

impl<'vm> marlin_agent_graph::GraphEngineOracle for GraphEngineRootedOracle<'vm> {
    fn project_dispatch(
        &self,
        envelope: &MarlinDispatchEnvelope,
    ) -> Result<Result<AdmittedMarlinDispatch, GraphDispatchRejection>, String> {
        let input = encode_graph_engine_dispatch_request(self.runtime, envelope)
            .map_err(|e| e.to_string())?;
        let output = self
            .runtime
            .call_rooted(&self.dispatch_proc, &input)
            .map_err(|e| e.to_string())?;
        let proj = decode_graph_engine_dispatch_vector(output).map_err(|e| e.to_string())?;
        map_dispatch_oracle_projection(proj)
    }

    fn reconcile_receipt(
        &self,
        cursor: &TaskActorCursor,
        receipt: &MarlinExecutionReceipt,
    ) -> Result<ReceiptReconciliationDecision, String> {
        let input = encode_graph_engine_reconcile_request(self.runtime, cursor, receipt)
            .map_err(|e| e.to_string())?;
        let output = self
            .runtime
            .call_rooted(&self.reconcile_proc, &input)
            .map_err(|e| e.to_string())?;
        decode_graph_engine_reconcile_vector(output).map_err(|e| e.to_string())
    }

    fn project_workbench_tabs(
        &self,
        focused_task_id: Option<&TaskActorId>,
        active_tasks: &[marlin_agent_graph::WorkbenchActiveTaskInput],
        peek_task_ids: &[TaskActorId],
    ) -> Result<WorkbenchTabProjection, String> {
        let rows: Vec<GraphEngineWorkbenchTaskRow> = active_tasks
            .iter()
            .map(|row| GraphEngineWorkbenchTaskRow {
                task: row.clone(),
                scope_mode: TaskActorScopeMode::Project,
            })
            .collect();
        let input = encode_graph_engine_workbench_tabs_request(
            self.runtime,
            focused_task_id,
            &rows,
            peek_task_ids,
        )
        .map_err(|e| e.to_string())?;
        let output = self
            .runtime
            .call_rooted(&self.workbench_tabs_proc, &input)
            .map_err(|e| e.to_string())?;
        decode_graph_engine_workbench_tabs_vector(output).map_err(|e| e.to_string())
    }

    fn project_governed_context(
        &self,
        capsule: &GovernedContextCapsule,
    ) -> Result<Result<AdmittedGovernedContext, GovernedContextRejection>, String> {
        let input = encode_graph_engine_governed_context_request(self.runtime, capsule)
            .map_err(|e| e.to_string())?;
        let output = self
            .runtime
            .call_rooted(&self.governed_context_proc, &input)
            .map_err(|e| e.to_string())?;
        let proj =
            decode_graph_engine_governed_context_vector(output).map_err(|e| e.to_string())?;
        map_governed_context_oracle_projection(proj)
    }
}

enum GraphEngineOracleCommand {
    ProjectDispatch {
        envelope: MarlinDispatchEnvelope,
        reply: std::sync::mpsc::SyncSender<
            Result<Result<AdmittedMarlinDispatch, GraphDispatchRejection>, String>,
        >,
    },
    ReconcileReceipt {
        cursor: TaskActorCursor,
        receipt: MarlinExecutionReceipt,
        reply: std::sync::mpsc::SyncSender<Result<ReceiptReconciliationDecision, String>>,
    },
    ProjectWorkbenchTabs {
        focused_task_id: Option<TaskActorId>,
        active_tasks: Vec<marlin_agent_graph::WorkbenchActiveTaskInput>,
        peek_task_ids: Vec<TaskActorId>,
        reply: std::sync::mpsc::SyncSender<Result<WorkbenchTabProjection, String>>,
    },
    ProjectGovernedContext {
        capsule: GovernedContextCapsule,
        reply: std::sync::mpsc::SyncSender<
            Result<Result<AdmittedGovernedContext, GovernedContextRejection>, String>,
        >,
    },
}

/// Thread-safe (`Send + Sync + 'static`) handle implementing `GraphEngineOracle` by forwarding
/// requests over a bounded synchronous channel to the Gambit/Gerbil VM-owner thread.
/// Fails closed if the VM server has disconnected.
#[derive(Clone, Debug)]
pub struct GraphEngineOracleHandle {
    tx: std::sync::Arc<std::sync::Mutex<std::sync::mpsc::SyncSender<GraphEngineOracleCommand>>>,
}

/// VM-thread receiver half paired with `GraphEngineOracleHandle`.
/// Drive `serve_until_closed` or `try_serve_one` strictly on the thread that owns `GerbilRuntime`.
pub struct GraphEngineOracleServer {
    rx: std::sync::mpsc::Receiver<GraphEngineOracleCommand>,
}

/// Creates a bounded cross-thread channel bridging multi-threaded Tokio hosts (e.g.
/// `TaskActorControlPlane::with_oracle`) to a single-threaded live Gambit/Gerbil VM oracle.
pub fn graph_engine_oracle_channel(
    bound: usize,
) -> (GraphEngineOracleHandle, GraphEngineOracleServer) {
    let (tx, rx) = std::sync::mpsc::sync_channel(bound.max(1));
    (
        GraphEngineOracleHandle {
            tx: std::sync::Arc::new(std::sync::Mutex::new(tx)),
        },
        GraphEngineOracleServer { rx },
    )
}

impl GraphEngineOracleHandle {
    fn dispatch_cmd<R>(
        &self,
        build: impl FnOnce(std::sync::mpsc::SyncSender<Result<R, String>>) -> GraphEngineOracleCommand,
    ) -> Result<R, String> {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        let cmd = build(reply_tx);
        {
            let sender = self
                .tx
                .lock()
                .map_err(|_| "scheme graph-engine oracle mutex poisoned".to_owned())?;
            sender
                .send(cmd)
                .map_err(|_| "scheme graph-engine oracle channel closed".to_owned())?;
        }
        reply_rx
            .recv()
            .map_err(|_| "scheme graph-engine oracle server dropped reply".to_owned())?
    }
}

impl marlin_agent_graph::GraphEngineOracle for GraphEngineOracleHandle {
    fn project_dispatch(
        &self,
        envelope: &MarlinDispatchEnvelope,
    ) -> Result<Result<AdmittedMarlinDispatch, GraphDispatchRejection>, String> {
        self.dispatch_cmd(|reply| GraphEngineOracleCommand::ProjectDispatch {
            envelope: envelope.clone(),
            reply,
        })
    }

    fn reconcile_receipt(
        &self,
        cursor: &TaskActorCursor,
        receipt: &MarlinExecutionReceipt,
    ) -> Result<ReceiptReconciliationDecision, String> {
        self.dispatch_cmd(|reply| GraphEngineOracleCommand::ReconcileReceipt {
            cursor: cursor.clone(),
            receipt: receipt.clone(),
            reply,
        })
    }

    fn project_workbench_tabs(
        &self,
        focused_task_id: Option<&TaskActorId>,
        active_tasks: &[marlin_agent_graph::WorkbenchActiveTaskInput],
        peek_task_ids: &[TaskActorId],
    ) -> Result<WorkbenchTabProjection, String> {
        self.dispatch_cmd(|reply| GraphEngineOracleCommand::ProjectWorkbenchTabs {
            focused_task_id: focused_task_id.cloned(),
            active_tasks: active_tasks.to_vec(),
            peek_task_ids: peek_task_ids.to_vec(),
            reply,
        })
    }

    fn project_governed_context(
        &self,
        capsule: &GovernedContextCapsule,
    ) -> Result<Result<AdmittedGovernedContext, GovernedContextRejection>, String> {
        self.dispatch_cmd(|reply| GraphEngineOracleCommand::ProjectGovernedContext {
            capsule: capsule.clone(),
            reply,
        })
    }
}

impl GraphEngineOracleServer {
    fn handle_command<O: marlin_agent_graph::GraphEngineOracle + ?Sized>(
        oracle: &O,
        cmd: GraphEngineOracleCommand,
    ) {
        match cmd {
            GraphEngineOracleCommand::ProjectDispatch { envelope, reply } => {
                let _ = reply.send(oracle.project_dispatch(&envelope));
            }
            GraphEngineOracleCommand::ReconcileReceipt {
                cursor,
                receipt,
                reply,
            } => {
                let _ = reply.send(oracle.reconcile_receipt(&cursor, &receipt));
            }
            GraphEngineOracleCommand::ProjectWorkbenchTabs {
                focused_task_id,
                active_tasks,
                peek_task_ids,
                reply,
            } => {
                let _ = reply.send(oracle.project_workbench_tabs(
                    focused_task_id.as_ref(),
                    &active_tasks,
                    &peek_task_ids,
                ));
            }
            GraphEngineOracleCommand::ProjectGovernedContext { capsule, reply } => {
                let _ = reply.send(oracle.project_governed_context(&capsule));
            }
        }
    }

    /// Processes a single queued oracle request if one is ready; returns `true` when handled.
    pub fn try_serve_one<O: marlin_agent_graph::GraphEngineOracle + ?Sized>(
        &self,
        oracle: &O,
    ) -> bool {
        match self.rx.try_recv() {
            Ok(cmd) => {
                Self::handle_command(oracle, cmd);
                true
            }
            Err(_) => false,
        }
    }

    /// Waits up to `timeout` for the next oracle request and handles it when present.
    pub fn serve_next_timeout<O: marlin_agent_graph::GraphEngineOracle + ?Sized>(
        &self,
        oracle: &O,
        timeout: std::time::Duration,
    ) -> Result<(), std::sync::mpsc::RecvTimeoutError> {
        let cmd = self.rx.recv_timeout(timeout)?;
        Self::handle_command(oracle, cmd);
        Ok(())
    }

    /// Serves all incoming oracle requests on the VM-owner thread until all handles are dropped.
    pub fn serve_until_closed<O: marlin_agent_graph::GraphEngineOracle + ?Sized>(
        &self,
        oracle: &O,
    ) {
        while let Ok(cmd) = self.rx.recv() {
            Self::handle_command(oracle, cmd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
