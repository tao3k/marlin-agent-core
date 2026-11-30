// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Rooted VM oracle and thread-safe cross-thread channel for `GraphEngineOracle`.

use gerbil_scheme::{GerbilRuntime, RootedSchemeObject};
use marlin_agent_graph::{
    AdmittedGovernedContext, AdmittedMarlinDispatch, GovernedContextCapsule,
    GovernedContextRejection, GraphDispatchRejection, MarlinDispatchEnvelope,
    MarlinExecutionReceipt, ReceiptReconciliationDecision, TaskActorCursor, TaskActorId,
    TaskActorScopeMode, WorkbenchTabProjection,
};

use super::bridge::{
    encode_graph_engine_dispatch_request, encode_graph_engine_governed_context_request,
    encode_graph_engine_reconcile_request, encode_graph_engine_workbench_tabs_request,
    map_dispatch_oracle_projection, map_governed_context_oracle_projection,
};
use super::decoders::{
    decode_graph_engine_dispatch_vector, decode_graph_engine_governed_context_vector,
    decode_graph_engine_reconcile_vector, decode_graph_engine_workbench_tabs_vector,
};
use super::types::GraphEngineWorkbenchTaskRow;

/// Bundle of the 4 rooted Scheme procedures required by [`GraphEngineRootedOracle`].
pub struct GraphEngineRootedProcedures<'vm> {
    pub dispatch_proc: RootedSchemeObject<'vm>,
    pub reconcile_proc: RootedSchemeObject<'vm>,
    pub workbench_tabs_proc: RootedSchemeObject<'vm>,
    pub governed_context_proc: RootedSchemeObject<'vm>,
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
    pub fn new(runtime: &'vm GerbilRuntime, procedures: GraphEngineRootedProcedures<'vm>) -> Self {
        Self {
            runtime,
            dispatch_proc: procedures.dispatch_proc,
            reconcile_proc: procedures.reconcile_proc,
            workbench_tabs_proc: procedures.workbench_tabs_proc,
            governed_context_proc: procedures.governed_context_proc,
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
