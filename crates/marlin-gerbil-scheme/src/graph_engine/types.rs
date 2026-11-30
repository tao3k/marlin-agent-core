// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Domain types and errors for the Gerbil Scheme graph-engine bridge.

use std::fmt::{self, Display};

#[cfg(feature = "external-program")]
use gerbil_scheme::{IdentifierBuffer, ObjectKind};
#[cfg(feature = "external-program")]
use gerbil_scheme::{IdentifierKind, RootedSchemeObject, SchemeScalar};
use marlin_agent_graph::{
    AdmittedGovernedContext, AdmittedMarlinDispatch, DetourMode, DisclosureDepth,
    ExecutionReceiptStatus, GovernedContextRejection, GraphDispatchOperation,
    GraphDispatchRejection, GraphSubstrateTarget, ReceiptReconciliationReason, TaskActorScopeMode,
    TaskActorStatus, WorkbenchActiveTaskInput, WorkbenchTabKind,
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

pub(super) const MAX_IDENTIFIER_BYTES: usize = 256;
pub(super) const MAX_REASON_BYTES: usize = 512;
pub(super) const MAX_WORKBENCH_TABS: usize = 256;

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

pub(super) fn native<T>(result: Result<T, impl Display>) -> Result<T, GraphEngineProjectionError> {
    result.map_err(|error| GraphEngineProjectionError::Native(error.to_string()))
}

#[cfg(feature = "external-program")]
pub(super) fn decode_bool(
    value: RootedSchemeObject<'_>,
) -> Result<bool, GraphEngineProjectionError> {
    match native(value.as_ref().scalar())? {
        SchemeScalar::Boolean(flag) => Ok(flag),
        _ => Err(GraphEngineProjectionError::Invalid("expected boolean")),
    }
}

#[cfg(feature = "external-program")]
pub(super) fn decode_u64(value: RootedSchemeObject<'_>) -> Result<u64, GraphEngineProjectionError> {
    match native(value.as_ref().scalar())? {
        SchemeScalar::Fixnum(number) if number >= 0 => Ok(number as u64),
        _ => Err(GraphEngineProjectionError::Invalid(
            "expected non-negative fixnum",
        )),
    }
}

#[cfg(feature = "external-program")]
pub(super) fn decode_symbol(
    value: RootedSchemeObject<'_>,
) -> Result<String, GraphEngineProjectionError> {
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
pub(super) fn decode_string(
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
pub(super) fn decode_optional_string(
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

#[doc(hidden)]
pub fn parse_operation(name: &str) -> Result<GraphDispatchOperation, GraphEngineProjectionError> {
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

#[doc(hidden)]
pub fn parse_scope_mode(name: &str) -> Result<TaskActorScopeMode, GraphEngineProjectionError> {
    match name {
        "project" => Ok(TaskActorScopeMode::Project),
        "detached" => Ok(TaskActorScopeMode::Detached),
        _ => Err(GraphEngineProjectionError::Invalid("unknown scope mode")),
    }
}

#[doc(hidden)]
pub fn parse_substrate(name: &str) -> Result<GraphSubstrateTarget, GraphEngineProjectionError> {
    match name {
        "pure-memory" => Ok(GraphSubstrateTarget::PureMemory),
        "sqlite-turso" => Ok(GraphSubstrateTarget::SqliteTurso),
        _ => Err(GraphEngineProjectionError::Invalid(
            "unknown substrate target",
        )),
    }
}

#[doc(hidden)]
pub fn parse_actor_status(name: &str) -> Result<TaskActorStatus, GraphEngineProjectionError> {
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

pub(super) fn parse_reconcile_reason(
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

pub(super) fn parse_tab_kind(name: &str) -> Result<WorkbenchTabKind, GraphEngineProjectionError> {
    match name {
        "pinned-index" => Ok(WorkbenchTabKind::PinnedIndex),
        "active-task" => Ok(WorkbenchTabKind::ActiveTask),
        "read-only-peek" => Ok(WorkbenchTabKind::ReadOnlyPeek),
        _ => Err(GraphEngineProjectionError::Invalid(
            "unknown workbench tab kind",
        )),
    }
}

#[doc(hidden)]
pub fn parse_disclosure_depth(name: &str) -> Result<DisclosureDepth, GraphEngineProjectionError> {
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

#[doc(hidden)]
pub fn parse_detour_mode(name: &str) -> Result<DetourMode, GraphEngineProjectionError> {
    match name {
        "mainline" => Ok(DetourMode::Mainline),
        "blocker-active" => Ok(DetourMode::BlockerActive),
        "side-quest-active" => Ok(DetourMode::SideQuestActive),
        _ => Err(GraphEngineProjectionError::Invalid("unknown detour mode")),
    }
}

#[doc(hidden)]
pub fn disclosure_depth_symbol(depth: DisclosureDepth) -> &'static str {
    match depth {
        DisclosureDepth::L0 => "L0",
        DisclosureDepth::L1 => "L1",
        DisclosureDepth::L2 => "L2",
        DisclosureDepth::L3 => "L3",
    }
}

#[doc(hidden)]
pub fn detour_mode_symbol(mode: DetourMode) -> &'static str {
    match mode {
        DetourMode::Mainline => "mainline",
        DetourMode::BlockerActive => "blocker-active",
        DetourMode::SideQuestActive => "side-quest-active",
    }
}

/// Statically linked C-ABI function pointers exported by the compiled graph-engine archive.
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

#[doc(hidden)]
pub fn operation_symbol(operation: GraphDispatchOperation) -> &'static str {
    match operation {
        GraphDispatchOperation::ExecuteFrontier => "execute-frontier",
        GraphDispatchOperation::ApplySteering => "apply-steering",
        GraphDispatchOperation::ConvergeApex => "converge-apex",
        GraphDispatchOperation::CommitSettlement => "commit-settlement",
    }
}

#[doc(hidden)]
pub fn scope_mode_symbol(scope_mode: TaskActorScopeMode) -> &'static str {
    match scope_mode {
        TaskActorScopeMode::Project => "project",
        TaskActorScopeMode::Detached => "detached",
    }
}

#[doc(hidden)]
pub fn substrate_symbol(substrate: GraphSubstrateTarget) -> &'static str {
    match substrate {
        GraphSubstrateTarget::PureMemory => "pure-memory",
        GraphSubstrateTarget::SqliteTurso => "sqlite-turso",
    }
}

#[doc(hidden)]
pub fn actor_status_symbol(status: TaskActorStatus) -> &'static str {
    match status {
        TaskActorStatus::OpenFocus => "open-focus",
        TaskActorStatus::Running => "running",
        TaskActorStatus::WaitingSteering => "waiting-steering",
        TaskActorStatus::Settled => "settled",
        TaskActorStatus::Failed => "failed",
        TaskActorStatus::Aborted => "aborted",
    }
}

#[doc(hidden)]
pub fn receipt_status_symbol(status: ExecutionReceiptStatus) -> &'static str {
    match status {
        ExecutionReceiptStatus::Ok => "ok",
        ExecutionReceiptStatus::Settled => "settled",
        ExecutionReceiptStatus::Failed => "failed",
        ExecutionReceiptStatus::Rejected => "rejected",
    }
}
