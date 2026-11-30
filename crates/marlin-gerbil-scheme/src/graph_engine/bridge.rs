// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Native Gerbil Scheme graph-engine bridge executing Scheme planning and readiness checks.

use gerbil_scheme::{
    CollectionKind, GerbilRuntime, IdentifierKind, RootedSchemeObject, SchemeScalar,
};
use marlin_agent_graph::{
    AdmittedGovernedContext, AdmittedMarlinDispatch, GovernedContextCapsule,
    GovernedContextRejection, GraphDispatchRejection, MarlinDispatchEnvelope,
    MarlinExecutionReceipt, ReceiptReconciliationDecision, TaskActorCursor, TaskActorId,
    TaskActorScopeMode, WorkbenchTabProjection,
};

use super::decoders::{
    decode_graph_engine_dispatch_vector, decode_graph_engine_governed_context_vector,
    decode_graph_engine_reconcile_vector, decode_graph_engine_workbench_tabs_vector,
};
use super::types::{
    GraphEngineDispatchProjection, GraphEngineGovernedContextProjection, GraphEngineLinkedExports,
    GraphEngineProjectionError, GraphEngineWorkbenchTaskRow, actor_status_symbol,
    detour_mode_symbol, disclosure_depth_symbol, native, operation_symbol, receipt_status_symbol,
    scope_mode_symbol, substrate_symbol,
};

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

