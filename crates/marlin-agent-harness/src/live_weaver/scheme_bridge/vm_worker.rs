// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Process-wide dedicated `"marlin-harness-scheme-vm"` thread worker and export cache.

use std::sync::{Arc, OnceLock, RwLock, mpsc};

use gerbil_scheme::{GerbilRuntime, RootedSchemeObject};
use marlin_agent_gitops::working_copy::WorkingCopyIsolationProvider;
use marlin_agent_graph::{
    GovernedContextCapsule, MarlinDispatchEnvelope, MarlinExecutionReceipt,
    ReceiptReconciliationDecision, TaskActorCursor,
};
use marlin_agent_runtime::ModelToolDeclaration;
use marlin_agent_search_engine::{
    HelmIndexPolicyProjection, SearchDslExecutionRequest, SearchDslSessionExecutionRequest,
    SearchDslSessionId, SearchDslStructuredResult, SearchPlanProjectionError, WorkspaceSearchIndex,
    execute_package_search_dsl_session_structured, project_helm_index_policy,
};
use marlin_gerbil_scheme::{
    GraphEngineDispatchProjection, GraphEngineGovernedContextProjection,
};

use super::vm_ops::{
    analyze_trajectory_on_vm, project_governed_context_on_vm, project_graph_engine_dispatch_on_vm,
    project_harness_suite_on_vm, project_tooling_on_vm, reconcile_graph_engine_receipt_on_vm,
    select_working_copy_provider_on_vm, solve_org_context_on_vm,
};
use super::types::{
    OrgContextEvidenceFact, OrgContextSessionProjection, ProjectedHarnessSuite,
    TemporalCausalityVerdict,
};
use crate::live_weaver::runner::TrajectoryEvent;

pub(super) enum SchemeVmCommand {
    ProjectTooling {
        scheme_dir: String,
        reply: mpsc::SyncSender<Result<Vec<ModelToolDeclaration>, String>>,
    },
    ProjectHelmIndexPolicy {
        scheme_dir: String,
        reply: mpsc::SyncSender<Result<HelmIndexPolicyProjection, String>>,
    },
    ProjectHarnessSuite {
        scheme_dir: String,
        suite_selector: Option<String>,
        reply: mpsc::SyncSender<Result<ProjectedHarnessSuite, String>>,
    },
    AnalyzeTrajectory {
        scheme_dir: String,
        scenario_id: String,
        write_allowed: bool,
        events: Vec<TrajectoryEvent>,
        reply: mpsc::SyncSender<Result<TemporalCausalityVerdict, String>>,
    },
    ExecuteSearchDslSession {
        scheme_dir: String,
        index: Arc<RwLock<WorkspaceSearchIndex>>,
        query: String,
        output_limit: usize,
        session_id: SearchDslSessionId,
        reply: mpsc::SyncSender<Result<SearchDslStructuredResult, SearchPlanProjectionError>>,
    },
    ProjectGraphEngineDispatch {
        scheme_dir: String,
        envelope: MarlinDispatchEnvelope,
        reply: mpsc::SyncSender<Result<GraphEngineDispatchProjection, String>>,
    },
    ReconcileGraphEngineReceipt {
        scheme_dir: String,
        cursor: TaskActorCursor,
        receipt: MarlinExecutionReceipt,
        reply: mpsc::SyncSender<Result<ReceiptReconciliationDecision, String>>,
    },
    ProjectGovernedContext {
        scheme_dir: String,
        capsule: GovernedContextCapsule,
        reply: mpsc::SyncSender<Result<GraphEngineGovernedContextProjection, String>>,
    },
    SelectWorkingCopyProvider {
        scheme_dir: String,
        git_worktree_available: bool,
        worktrunk_available: bool,
        prefer_worktrunk: bool,
        reply: mpsc::SyncSender<Result<Option<WorkingCopyIsolationProvider>, String>>,
    },
    SolveOrgContext {
        scheme_dir: String,
        entry_path: String,
        entry_org_text: String,
        evidence: Vec<OrgContextEvidenceFact>,
        focus_ids: Vec<String>,
        case_signals: Vec<String>,
        cut: usize,
        reply: mpsc::SyncSender<Result<OrgContextSessionProjection, String>>,
    },
}

#[derive(Default)]
pub(super) struct CachedVmExports<'a> {
    tooling: Option<(String, RootedSchemeObject<'a>)>,
    harness_suite: Option<(String, RootedSchemeObject<'a>)>,
    harness_trajectory: Option<(String, RootedSchemeObject<'a>)>,
    graph_engine_dispatch: Option<(String, RootedSchemeObject<'a>)>,
    graph_engine_reconcile: Option<(String, RootedSchemeObject<'a>)>,
    graph_engine_governed_context: Option<(String, RootedSchemeObject<'a>)>,
    gitops_working_copy: Option<(String, RootedSchemeObject<'a>)>,
    org_context_session: Option<(String, RootedSchemeObject<'a>)>,
}

pub(super) fn harness_scheme_vm_sender() -> &'static mpsc::Sender<SchemeVmCommand> {
    static WORKER: OnceLock<mpsc::Sender<SchemeVmCommand>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<SchemeVmCommand>();
        std::thread::Builder::new()
            .name("marlin-harness-scheme-vm".to_owned())
            .spawn(move || {
                let runtime = GerbilRuntime::initialize();
                let mut exports = CachedVmExports::default();
                while let Ok(cmd) = rx.recv() {
                    match &runtime {
                        Err(err) => {
                            let msg = format!("Gerbil Scheme VM init failed: {err}");
                            match cmd {
                                SchemeVmCommand::ProjectTooling { reply, .. } => {
                                    let _ = reply.send(Err(msg));
                                }
                                SchemeVmCommand::ProjectHelmIndexPolicy { reply, .. } => {
                                    let _ = reply.send(Err(msg));
                                }
                                SchemeVmCommand::ProjectHarnessSuite { reply, .. } => {
                                    let _ = reply.send(Err(msg));
                                }
                                SchemeVmCommand::AnalyzeTrajectory { reply, .. } => {
                                    let _ = reply.send(Err(msg));
                                }
                                SchemeVmCommand::ExecuteSearchDslSession { reply, .. } => {
                                    let _ = reply.send(Err(SearchPlanProjectionError::Native(msg)));
                                }
                                SchemeVmCommand::ProjectGraphEngineDispatch { reply, .. } => {
                                    let _ = reply.send(Err(msg));
                                }
                                SchemeVmCommand::ReconcileGraphEngineReceipt { reply, .. } => {
                                    let _ = reply.send(Err(msg));
                                }
                                SchemeVmCommand::ProjectGovernedContext { reply, .. } => {
                                    let _ = reply.send(Err(msg));
                                }
                                SchemeVmCommand::SelectWorkingCopyProvider { reply, .. } => {
                                    let _ = reply.send(Err(msg));
                                }
                                SchemeVmCommand::SolveOrgContext { reply, .. } => {
                                    let _ = reply.send(Err(msg));
                                }
                            }
                        }
                        Ok(rt) => handle_vm_command(rt, cmd, &mut exports),
                    }
                }
            })
            .expect("spawn marlin-harness-scheme-vm thread");
        tx
    })
}

fn handle_vm_command<'a>(
    rt: &'a GerbilRuntime,
    cmd: SchemeVmCommand,
    exports: &mut CachedVmExports<'a>,
) {
    match cmd {
        SchemeVmCommand::ProjectTooling { scheme_dir, reply } => {
            let outcome = project_tooling_on_vm(rt, &scheme_dir, &mut exports.tooling);
            let _ = reply.send(outcome);
        }
        SchemeVmCommand::ProjectHelmIndexPolicy { scheme_dir, reply } => {
            let outcome = project_helm_index_policy(rt, &scheme_dir).map_err(|e| e.to_string());
            let _ = reply.send(outcome);
        }
        SchemeVmCommand::ProjectHarnessSuite {
            scheme_dir,
            suite_selector,
            reply,
        } => {
            let outcome = project_harness_suite_on_vm(
                rt,
                &scheme_dir,
                suite_selector.as_deref(),
                &mut exports.harness_suite,
            );
            let _ = reply.send(outcome);
        }
        SchemeVmCommand::AnalyzeTrajectory {
            scheme_dir,
            scenario_id,
            write_allowed,
            events,
            reply,
        } => {
            let outcome = analyze_trajectory_on_vm(
                rt,
                &scheme_dir,
                &scenario_id,
                write_allowed,
                &events,
                &mut exports.harness_trajectory,
            );
            let _ = reply.send(outcome);
        }
        SchemeVmCommand::ExecuteSearchDslSession {
            scheme_dir,
            index,
            query,
            output_limit,
            session_id,
            reply,
        } => {
            let outcome = match index.read() {
                Ok(guard) => {
                    let req = SearchDslSessionExecutionRequest {
                        execution: SearchDslExecutionRequest {
                            index: &guard,
                            query: &query,
                            output_limit,
                        },
                        session_id: &session_id,
                    };
                    execute_package_search_dsl_session_structured(rt, &scheme_dir, &req)
                }
                Err(_) => Err(SearchPlanProjectionError::Invalid(
                    "resident search index lock poisoned",
                )),
            };
            let _ = reply.send(outcome);
        }
        SchemeVmCommand::ProjectGraphEngineDispatch {
            scheme_dir,
            envelope,
            reply,
        } => {
            let outcome = project_graph_engine_dispatch_on_vm(
                rt,
                &scheme_dir,
                &envelope,
                &mut exports.graph_engine_dispatch,
            );
            let _ = reply.send(outcome);
        }
        SchemeVmCommand::ReconcileGraphEngineReceipt {
            scheme_dir,
            cursor,
            receipt,
            reply,
        } => {
            let outcome = reconcile_graph_engine_receipt_on_vm(
                rt,
                &scheme_dir,
                &cursor,
                &receipt,
                &mut exports.graph_engine_reconcile,
            );
            let _ = reply.send(outcome);
        }
        SchemeVmCommand::ProjectGovernedContext {
            scheme_dir,
            capsule,
            reply,
        } => {
            let outcome = project_governed_context_on_vm(
                rt,
                &scheme_dir,
                &capsule,
                &mut exports.graph_engine_governed_context,
            );
            let _ = reply.send(outcome);
        }
        SchemeVmCommand::SelectWorkingCopyProvider {
            scheme_dir,
            git_worktree_available,
            worktrunk_available,
            prefer_worktrunk,
            reply,
        } => {
            let outcome = select_working_copy_provider_on_vm(
                rt,
                &scheme_dir,
                git_worktree_available,
                worktrunk_available,
                prefer_worktrunk,
                &mut exports.gitops_working_copy,
            );
            let _ = reply.send(outcome);
        }
        SchemeVmCommand::SolveOrgContext {
            scheme_dir,
            entry_path,
            entry_org_text,
            evidence,
            focus_ids,
            case_signals,
            cut,
            reply,
        } => {
            let outcome = solve_org_context_on_vm(
                rt,
                &scheme_dir,
                &entry_path,
                &entry_org_text,
                &evidence,
                &focus_ids,
                &case_signals,
                cut,
                &mut exports.org_context_session,
            );
            let _ = reply.send(outcome);
        }
    }
}

