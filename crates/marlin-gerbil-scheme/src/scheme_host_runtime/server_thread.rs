// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Background Tokio gRPC server thread paired with the Scheme host runtime.

use std::{
    env,
    io::{self, Write},
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, mpsc},
    time::Duration,
};

use marlin_agent_app_server::{
    AllowlistSandboxRunner, AppServer, OpenAiCompatibleHttpClient, RuntimeTask, StorageCasStore,
    TaskActorControlPlane, TaskActorPersistenceHandle, TokioAgentRuntime,
    ui_grpc::MyGoBridgeHost,
    wire::marlin::gate::v1::{GateKind, GraphHumanDecision, PendingGate},
};
use marlin_agent_storage::{
    AgentId, ArtifactPointerKey, ProjectId, SessionId, TursoAgentStorage, TursoAgentStorageConfig,
    TursoBatchTransactionMode, TursoOptimizationProfile,
};

use crate::{
    SchemeAtomicEffect, SchemeAtomicReceipt,
    governance_host::{
        CedarProbeRequest, ClaimedGateDecision, DEFAULT_GOVERNANCE_CHECKPOINT_KEY,
        DurableCheckpointTarget, GovernanceGateId, GovernanceHostController, GovernanceNodeId,
        GovernanceUiCommand, OperatorEStopRequest, SchemeProjectionApplyRequest,
        SharedProjectionRecords, default_clean_governance_request,
        default_incident_governance_request, parse_governance_ui_command,
    },
};

use super::effects::{
    AtomicEffectExecutionContext, MAX_CONCURRENT_SCHEME_EFFECTS, parse_scheme_ui_command,
    publish_fleet_audit_projection, run_one_atomic_effect, sync_boot_fleet_to_control_plane,
    sync_post_gate_fleet_to_control_plane, sync_ui_action_fleet_to_control_plane,
};
use super::fleet_vm::{EffectBatchRequest, FleetBootReport, FleetVmCommand, ShutdownWatcher};

pub(super) struct HostServerThreadConfig {
    pub(super) bind_addr: String,
    pub(super) expected_header: Option<Arc<str>>,
    pub(super) turso_path: Option<String>,
    pub(super) seed_gate_id: Option<String>,
    pub(super) governance_boot_mode: Option<String>,
    pub(super) governance_checkpoint_key_env: Option<String>,
    pub(super) loopback_llm_response: Option<Arc<str>>,
    pub(super) http_llm_client: Option<Arc<OpenAiCompatibleHttpClient>>,
    pub(super) sandbox_runner: Option<Arc<AllowlistSandboxRunner>>,
    pub(super) oracle_arc: Arc<dyn marlin_agent_graph::GraphEngineOracle + Send + Sync>,
    pub(super) fleet_tx: mpsc::SyncSender<FleetVmCommand>,
    pub(super) effect_rx: tokio::sync::mpsc::Receiver<EffectBatchRequest>,
    pub(super) fleet_checkpoint_key_srv: Option<String>,
    pub(super) projection_records: Arc<SharedProjectionRecords>,
    pub(super) governance_host: Arc<GovernanceHostController>,
    pub(super) projected_ui_surface: Option<crate::scheme_ui_keymap::ProjectedSchemeUiSurface>,
}

struct MountedHostStorage {
    task_actors: TaskActorControlPlane,
    persistence_handle: Option<TaskActorPersistenceHandle>,
    cas_store: Option<Arc<StorageCasStore<TursoAgentStorage>>>,
}

struct EffectWorkerDeps {
    cas: Option<Arc<StorageCasStore<TursoAgentStorage>>>,
    sandbox: Option<Arc<AllowlistSandboxRunner>>,
    governance_host: Arc<GovernanceHostController>,
    http_llm: Option<Arc<OpenAiCompatibleHttpClient>>,
    loopback_llm_response: Option<Arc<str>>,
}

struct WatcherDeps {
    runtime: TokioAgentRuntime,
    host: MyGoBridgeHost,
    task_actors: TaskActorControlPlane,
    fleet_tx: mpsc::SyncSender<FleetVmCommand>,
    projection_records: Arc<SharedProjectionRecords>,
    governance_host: Arc<GovernanceHostController>,
    cas_store: Option<Arc<StorageCasStore<TursoAgentStorage>>>,
    governance_checkpoint_key: Option<String>,
    fleet_enabled: bool,
}

async fn recv_vm_reply<T: Send + 'static>(
    runtime: &TokioAgentRuntime,
    rx: mpsc::Receiver<T>,
    label: &str,
) -> Result<T, String> {
    runtime
        .spawn_blocking(move || rx.recv())
        .join()
        .await
        .map_err(|err| format!("join {label}: {err}"))?
        .map_err(|_| format!("gambit vm thread dropped {label} reply"))
}

async fn mount_host_storage(
    turso_path: Option<String>,
    oracle_arc: Arc<dyn marlin_agent_graph::GraphEngineOracle + Send + Sync>,
) -> Result<MountedHostStorage, String> {
    let Some(path) = turso_path else {
        return Ok(MountedHostStorage {
            task_actors: TaskActorControlPlane::new().with_oracle(oracle_arc),
            persistence_handle: None,
            cas_store: None,
        });
    };
    let storage = TursoAgentStorage::open_local(TursoAgentStorageConfig {
        path: PathBuf::from(path),
        optimization_profile: TursoOptimizationProfile::AsyncIoOnlyCompatibility,
        batch_transaction_mode: TursoBatchTransactionMode::Immediate,
    })
    .await
    .map_err(|err| format!("open turso storage: {err}"))?;
    let project = ProjectId::new("default").map_err(|err| format!("project id: {err}"))?;
    let pointer = ArtifactPointerKey::new("pointer:graph-engine:scheme-host-actors")
        .map_err(|err| format!("pointer key: {err}"))?;
    let agent = AgentId::new("marlin-scheme-host").map_err(|err| format!("agent id: {err}"))?;
    let session =
        SessionId::new("session:marlin-scheme-host").map_err(|err| format!("session id: {err}"))?;
    let cas_store = Some(Arc::new(StorageCasStore::new(
        storage.clone(),
        project.clone(),
        session,
        agent.clone(),
    )));
    let task_actors = TaskActorControlPlane::rehydrate_or_new(&storage, &project, &pointer)
        .await
        .map_err(|err| format!("rehydrate control plane: {err}"))?
        .with_oracle(oracle_arc);
    let persistence_handle =
        Some(task_actors.spawn_storage_persistence_loop(storage, project, pointer, agent));
    Ok(MountedHostStorage {
        task_actors,
        persistence_handle,
        cas_store,
    })
}

fn atomic_effect_id(effect: &SchemeAtomicEffect) -> String {
    match effect {
        SchemeAtomicEffect::CasGet(payload) => payload.effect_id.clone(),
        SchemeAtomicEffect::CasPut(payload) => payload.effect_id.clone(),
        SchemeAtomicEffect::SandboxRun { effect_id, .. }
        | SchemeAtomicEffect::LlmComplete { effect_id, .. } => effect_id.clone(),
    }
}

async fn run_effect_worker_loop(
    mut effect_rx: tokio::sync::mpsc::Receiver<EffectBatchRequest>,
    deps: EffectWorkerDeps,
) {
    let semaphore = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_SCHEME_EFFECTS));
    while let Some(batch) = effect_rx.recv().await {
        let receipts = execute_effect_batch(batch.effects, &deps, &semaphore).await;
        let _ = batch.reply.send(receipts);
    }
}

async fn execute_effect_batch(
    effects: Vec<SchemeAtomicEffect>,
    deps: &EffectWorkerDeps,
    semaphore: &Arc<tokio::sync::Semaphore>,
) -> Vec<SchemeAtomicReceipt> {
    let count = effects.len();
    let mut join_set = tokio::task::JoinSet::new();
    let mut task_meta: std::collections::HashMap<tokio::task::Id, (usize, String)> =
        std::collections::HashMap::with_capacity(count);
    for (idx, eff) in effects.into_iter().enumerate() {
        let effect_id = atomic_effect_id(&eff);
        let ctx = AtomicEffectExecutionContext {
            cas: deps.cas.clone(),
            sandbox: deps.sandbox.clone(),
            governance_host: Arc::clone(&deps.governance_host),
            http_llm: deps.http_llm.clone(),
            loopback_llm_response: deps.loopback_llm_response.clone(),
        };
        let sem = Arc::clone(semaphore);
        let eff_id_for_join = effect_id.clone();
        let abort_handle = join_set.spawn(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                return (
                    idx,
                    SchemeAtomicReceipt::EffectError {
                        effect_id,
                        message: "atomic effect concurrency semaphore closed".to_owned(),
                    },
                );
            };
            (idx, run_one_atomic_effect(ctx, eff).await)
        });
        task_meta.insert(abort_handle.id(), (idx, eff_id_for_join));
    }
    collect_ordered_effect_receipts(count, &mut join_set, &mut task_meta).await
}

async fn collect_ordered_effect_receipts(
    count: usize,
    join_set: &mut tokio::task::JoinSet<(usize, SchemeAtomicReceipt)>,
    task_meta: &mut std::collections::HashMap<tokio::task::Id, (usize, String)>,
) -> Vec<SchemeAtomicReceipt> {
    let mut ordered: Vec<Option<SchemeAtomicReceipt>> = (0..count).map(|_| None).collect();
    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok((idx, receipt)) => {
                if let Some(slot) = ordered.get_mut(idx) {
                    *slot = Some(receipt);
                }
            }
            Err(err) => {
                if let Some((idx, caller_effect_id)) = task_meta.remove(&err.id())
                    && let Some(slot) = ordered.get_mut(idx)
                {
                    *slot = Some(SchemeAtomicReceipt::EffectError {
                        effect_id: caller_effect_id,
                        message: format!("atomic effect task panicked: {err}"),
                    });
                }
            }
        }
    }
    ordered
        .into_iter()
        .enumerate()
        .map(|(idx, slot)| {
            slot.unwrap_or_else(|| SchemeAtomicReceipt::EffectError {
                effect_id: format!("effect-missing-{idx}"),
                message: "atomic effect task did not yield a receipt".to_owned(),
            })
        })
        .collect()
}

async fn bootstrap_fleet_on_vm(
    runtime: &TokioAgentRuntime,
    fleet_tx: &mpsc::SyncSender<FleetVmCommand>,
    task_actors: &TaskActorControlPlane,
    cp_key: String,
) -> Result<FleetBootReport, String> {
    let (boot_tx, boot_rx) = mpsc::sync_channel(1);
    fleet_tx
        .send(FleetVmCommand::Bootstrap {
            checkpoint_key: cp_key,
            reply: boot_tx,
        })
        .map_err(|_| "send fleet bootstrap to gambit vm thread".to_owned())?;
    let report = recv_vm_reply(runtime, boot_rx, "fleet bootstrap").await??;
    sync_boot_fleet_to_control_plane(task_actors, &report.capsule)?;
    println!(
        "FLEET_BOOT mode={} active={} archived={} defeaters={} inbox={}",
        report.mode,
        report.capsule.active_actor_count,
        report.capsule.archived_actor_count,
        report.capsule.total_active_defeaters,
        report.capsule.total_human_inbox_items
    );
    io::stdout()
        .flush()
        .map_err(|err| format!("flush fleet boot line: {err}"))?;
    Ok(report)
}

async fn initialize_governance_authority(
    runtime: &TokioAgentRuntime,
    host: &MyGoBridgeHost,
    governance_host: &GovernanceHostController,
    fleet_tx: &mpsc::SyncSender<FleetVmCommand>,
    cas_store: Option<&StorageCasStore<TursoAgentStorage>>,
    governance_checkpoint_key: Option<&str>,
    governance_boot_mode: Option<&str>,
) -> Result<(), String> {
    let restored = if let (Some(cas), Some(cp_key)) = (cas_store, governance_checkpoint_key) {
        match governance_host.restore_from_cas(host, cas, cp_key).await? {
            Some((snap, restore_mode)) => {
                print_governance_boot_line(restore_mode, &snap)?;
                true
            }
            None => false,
        }
    } else {
        false
    };
    if restored {
        return Ok(());
    }
    let Some(mode) = governance_boot_mode else {
        return Ok(());
    };
    if mode == "armed" {
        if let (Some(cas), Some(cp_key)) = (cas_store, governance_checkpoint_key) {
            governance_host.persist_to_cas(cas, cp_key).await?;
        }
        let _ = governance_host.publish_snapshot(
            host,
            &GovernanceNodeId::new("governance_boot_armed"),
            "governance host armed",
        );
        return Ok(());
    }
    let req = match mode {
        "incident" => default_incident_governance_request(2, 1),
        _ => default_clean_governance_request(1, 1),
    };
    governance_host.seed_fact_store(&req);
    let (gov_tx, gov_rx) = mpsc::sync_channel(1);
    fleet_tx
        .send(FleetVmCommand::EvaluateGovernance {
            req: Box::new(req),
            reply: gov_tx,
        })
        .map_err(|_| "send governance boot eval to gambit vm thread".to_owned())?;
    let proj = recv_vm_reply(runtime, gov_rx, "governance boot eval").await??;
    let snap = governance_host
        .apply_scheme_projection_durable(
            host,
            DurableCheckpointTarget {
                cas: cas_store,
                checkpoint_key: governance_checkpoint_key,
            },
            SchemeProjectionApplyRequest {
                projection: &proj,
                node_id: GovernanceNodeId::new(format!("governance_boot_{mode}")),
                note: &format!("live scheme governance boot ({mode})"),
            },
        )
        .await?;
    print_governance_boot_line(mode, &snap)
}

fn print_governance_boot_line(
    mode: &str,
    snap: &marlin_agent_kernel::GovernanceGateSnapshot,
) -> Result<(), String> {
    println!(
        "GOVERNANCE_HOST_BOOT mode={mode} admitted={} tripped={} trip_epoch={} rev_epoch={} fenced={} retracted={} cedar={}",
        snap.admitted,
        snap.breaker.tripped,
        snap.breaker.trip_epoch.get(),
        snap.revocation_epoch.get(),
        snap.fenced_actors.len(),
        snap.retracted_conclusions.len(),
        snap.cedar_policies.len(),
    );
    io::stdout()
        .flush()
        .map_err(|err| format!("flush governance boot line: {err}"))
}

async fn run_gate_watcher_loop(
    deps: WatcherDeps,
    mut stop_rx: tokio::sync::broadcast::Receiver<()>,
) {
    let mut gate_rx = deps.host.subscribe_claimed_graph_decisions();
    loop {
        let ev = tokio::select! {
            _ = stop_rx.recv() => break,
            res = gate_rx.recv() => match res {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        };
        let target = DurableCheckpointTarget {
            cas: deps.cas_store.as_deref(),
            checkpoint_key: deps.governance_checkpoint_key.as_deref(),
        };
        if deps
            .governance_host
            .handle_claimed_gate_decision_durable(
                &deps.host,
                target,
                ClaimedGateDecision {
                    gate_id: GovernanceGateId::new(ev.gate_id.clone()),
                    decision: ev.decision,
                    note: ev.note.as_deref(),
                },
            )
            .await
        {
            continue;
        }
        if !deps.fleet_enabled {
            continue;
        }
        forward_fleet_gate_decision(&deps, ev.gate_id, ev.decision, ev.note).await;
    }
}

async fn forward_fleet_gate_decision(
    deps: &WatcherDeps,
    gate_id: String,
    decision: i32,
    note: Option<String>,
) {
    if decision == GraphHumanDecision::Approve as i32 {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let gate_id_copy = gate_id.clone();
        if deps
            .fleet_tx
            .send(FleetVmCommand::HumanGateApproved {
                gate_id,
                note,
                reply: reply_tx,
            })
            .is_ok()
            && let Ok(Ok(capsule)) =
                recv_vm_reply(&deps.runtime, reply_rx, "human gate approve").await
        {
            let _ =
                sync_post_gate_fleet_to_control_plane(&deps.task_actors, &gate_id_copy, &capsule);
            publish_fleet_audit_projection(
                &deps.host,
                &deps.projection_records,
                &format!("fleet_human_gate:{gate_id_copy}"),
                "scheme_human_gate_approved",
                "L3",
                &capsule,
            );
        }
    } else if decision == GraphHumanDecision::Reject as i32 {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let gate_id_copy = gate_id.clone();
        if deps
            .fleet_tx
            .send(FleetVmCommand::HumanGateRejected {
                gate_id,
                reply: reply_tx,
            })
            .is_ok()
            && let Ok(Ok(capsule)) =
                recv_vm_reply(&deps.runtime, reply_rx, "human gate reject").await
        {
            publish_fleet_audit_projection(
                &deps.host,
                &deps.projection_records,
                &format!("fleet_human_gate_rejected:{gate_id_copy}"),
                "scheme_human_gate_rejected",
                "L3",
                &capsule,
            );
        }
    }
}

async fn run_ui_cmd_watcher_loop(
    deps: WatcherDeps,
    mut stop_rx: tokio::sync::broadcast::Receiver<()>,
) {
    let mut ui_cmd_rx = deps.host.subscribe_dispatched_ui_commands();
    loop {
        let ev = tokio::select! {
            _ = stop_rx.recv() => break,
            res = ui_cmd_rx.recv() => match res {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        };
        if let Some(gov_cmd) = parse_governance_ui_command(&ev.command) {
            handle_governance_ui_command(&deps, gov_cmd).await;
            continue;
        }
        if !deps.fleet_enabled {
            continue;
        }
        if let Some(parsed) = parse_scheme_ui_command(&ev.command) {
            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
            let arg_clone = parsed.arg.clone();
            if deps
                .fleet_tx
                .send(FleetVmCommand::UiAction {
                    action_sym: parsed.action.to_owned(),
                    arg: parsed.arg,
                    reply: reply_tx,
                })
                .is_ok()
                && let Ok(Ok((step, capsule))) =
                    recv_vm_reply(&deps.runtime, reply_rx, "ui action").await
            {
                let _ = sync_ui_action_fleet_to_control_plane(
                    &deps.task_actors,
                    parsed.action,
                    arg_clone.as_deref(),
                    &step,
                    &capsule,
                );
                publish_fleet_audit_projection(
                    &deps.host,
                    &deps.projection_records,
                    &format!("fleet_ui_action:{}", parsed.action),
                    "scheme_ui_action",
                    &step.disclosure_level,
                    &capsule,
                );
            }
        }
    }
}

async fn handle_governance_ui_command(deps: &WatcherDeps, gov_cmd: GovernanceUiCommand) {
    let target = DurableCheckpointTarget {
        cas: deps.cas_store.as_deref(),
        checkpoint_key: deps.governance_checkpoint_key.as_deref(),
    };
    match gov_cmd {
        GovernanceUiCommand::OperatorEStop { actor, reason } => {
            let _ = deps
                .governance_host
                .apply_operator_estop_durable(
                    &deps.host,
                    target,
                    OperatorEStopRequest {
                        actor: &actor,
                        reason: &reason,
                    },
                )
                .await;
        }
        GovernanceUiCommand::CheckCedar {
            actor,
            action,
            resource,
            step_up_fresh,
        } => {
            let _ = deps.governance_host.evaluate_cedar_probe(
                &deps.host,
                CedarProbeRequest {
                    actor: &actor,
                    action: &action,
                    resource: &resource,
                    step_up_fresh,
                },
            );
        }
        dynamic_cmd => {
            if let Ok(Some(mutation)) = deps
                .governance_host
                .mutate_facts_and_build_request(&dynamic_cmd)
            {
                let (reply_tx, reply_rx) = mpsc::sync_channel(1);
                if deps
                    .fleet_tx
                    .send(FleetVmCommand::EvaluateGovernance {
                        req: Box::new(mutation.request),
                        reply: reply_tx,
                    })
                    .is_ok()
                    && let Ok(Ok(proj)) =
                        recv_vm_reply(&deps.runtime, reply_rx, "governance eval").await
                {
                    let _ = deps
                        .governance_host
                        .apply_scheme_projection_durable(
                            &deps.host,
                            target,
                            SchemeProjectionApplyRequest {
                                projection: &proj,
                                node_id: mutation.node_id,
                                note: &mutation.note,
                            },
                        )
                        .await;
                }
            }
        }
    }
}

async fn run_host_server_async(cfg: HostServerThreadConfig) -> Result<(), String> {
    let (agent_runtime, _events) = TokioAgentRuntime::new(64);
    let mounted = mount_host_storage(cfg.turso_path, cfg.oracle_arc).await?;

    let effect_worker = agent_runtime.spawn(run_effect_worker_loop(
        cfg.effect_rx,
        EffectWorkerDeps {
            cas: mounted.cas_store.clone(),
            sandbox: cfg.sandbox_runner,
            governance_host: Arc::clone(&cfg.governance_host),
            http_llm: cfg.http_llm_client,
            loopback_llm_response: cfg.loopback_llm_response,
        },
    ));

    let initial_fleet_report = if let Some(cp_key) = cfg.fleet_checkpoint_key_srv.clone() {
        Some(
            bootstrap_fleet_on_vm(&agent_runtime, &cfg.fleet_tx, &mounted.task_actors, cp_key)
                .await?,
        )
    } else {
        None
    };

    let app_auth = cfg.expected_header.clone();
    let bridge_auth = cfg.expected_header;
    let mut host = MyGoBridgeHost::new_default_trust(move |meta| {
        MyGoBridgeHost::check_bearer_header(meta, bridge_auth.as_deref())
    })
    .with_task_actors(mounted.task_actors.clone());
    if let Some(surface) = cfg.projected_ui_surface {
        host = host
            .with_scheme_ui_surface(surface.commands, surface.keymap, surface.transients)
            .with_scheme_mode_records(surface.mode_records);
    }
    let magit_root = env::var("MARLIN_BRIDGE_WORKSPACE_ROOT")
        .ok()
        .map(|s| PathBuf::from(s.trim()))
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| env::current_dir().ok());
    if let Some(root) = magit_root {
        host = host.with_magit_workspace(root);
    }

    if let Some(report) = &initial_fleet_report {
        let boot_disc = if report.mode == "restored" {
            "L3"
        } else {
            "L1"
        };
        publish_fleet_audit_projection(
            &host,
            &cfg.projection_records,
            &format!("fleet_boot_{}", report.mode),
            "scheme_fleet_boot",
            boot_disc,
            &report.capsule,
        );
    }

    let governance_checkpoint_key: Option<String> = if mounted.cas_store.is_some() {
        cfg.governance_checkpoint_key_env.clone().or_else(|| {
            cfg.governance_boot_mode
                .as_ref()
                .map(|_| DEFAULT_GOVERNANCE_CHECKPOINT_KEY.to_owned())
        })
    } else {
        None
    };

    initialize_governance_authority(
        &agent_runtime,
        &host,
        &cfg.governance_host,
        &cfg.fleet_tx,
        mounted.cas_store.as_deref(),
        governance_checkpoint_key.as_deref(),
        cfg.governance_boot_mode.as_deref(),
    )
    .await?;

    if let Some(gate_id) = cfg.seed_gate_id {
        host.enqueue_pending_gate(PendingGate {
            gate_id,
            kind: GateKind::GraphHumanGate as i32,
            turn: None,
            call_id: None,
            tool_or_node_name: "scheme-host-human-gate".to_owned(),
            prompt: "Approve Scheme-governed GraphEngine action?".to_owned(),
            details_heading: "Marlin Scheme Authority Host Gate".to_owned(),
            choices: Vec::new(),
            card: None,
            created_at_unix_ms: 1,
            expires_at_unix_ms: None,
        });
    }

    let (watcher_stop_tx, _) = tokio::sync::broadcast::channel::<()>(4);
    let fleet_enabled = cfg.fleet_checkpoint_key_srv.is_some();
    let gate_watcher = agent_runtime.spawn(run_gate_watcher_loop(
        WatcherDeps {
            runtime: agent_runtime.clone(),
            host: host.clone(),
            task_actors: mounted.task_actors.clone(),
            fleet_tx: cfg.fleet_tx.clone(),
            projection_records: Arc::clone(&cfg.projection_records),
            governance_host: Arc::clone(&cfg.governance_host),
            cas_store: mounted.cas_store.clone(),
            governance_checkpoint_key: governance_checkpoint_key.clone(),
            fleet_enabled,
        },
        watcher_stop_tx.subscribe(),
    ));
    let ui_cmd_watcher = agent_runtime.spawn(run_ui_cmd_watcher_loop(
        WatcherDeps {
            runtime: agent_runtime.clone(),
            host: host.clone(),
            task_actors: mounted.task_actors.clone(),
            fleet_tx: cfg.fleet_tx.clone(),
            projection_records: Arc::clone(&cfg.projection_records),
            governance_host: Arc::clone(&cfg.governance_host),
            cas_store: mounted.cas_store.clone(),
            governance_checkpoint_key,
            fleet_enabled,
        },
        watcher_stop_tx.subscribe(),
    ));

    let app = AppServer::control_plane_only(move |meta| {
        MyGoBridgeHost::check_bearer_header(meta, app_auth.as_deref())
    })
    .with_task_actors(mounted.task_actors);

    let listener = tokio::net::TcpListener::bind(&cfg.bind_addr)
        .await
        .map_err(|err| format!("bind {}: {err}", cfg.bind_addr))?;
    let local_addr = listener
        .local_addr()
        .map_err(|err| format!("local_addr: {err}"))?;

    let shutdown = ShutdownWatcher::install()?;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (srv_done_tx, mut srv_done_rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
    let srv_task: RuntimeTask<()> = agent_runtime.spawn(async move {
        let outcome = app
            .serve_with_ui_on_shutdown(host, listener, async move {
                let _ = stop_rx.await;
            })
            .await
            .map_err(|err| format!("serve HTTP/2: {err}"));
        let _ = srv_done_tx.send(outcome);
    });

    println!("READY {local_addr}");
    io::stdout()
        .flush()
        .map_err(|err| format!("flush stdout: {err}"))?;

    tokio::select! {
        _ = shutdown.wait() => {
            let _ = stop_tx.send(());
            if tokio::time::timeout(Duration::from_secs(2), &mut srv_done_rx)
                .await
                .is_err()
            {
                srv_task.abort();
            }
            let _ = srv_task.join().await;
        }
        res = &mut srv_done_rx => {
            let _ = srv_task.join().await;
            match res {
                Ok(Ok(())) => {}
                Ok(Err(err)) => return Err(err),
                Err(err) => return Err(format!("server task join: {err}")),
            }
        }
    }

    let _ = watcher_stop_tx.send(());
    let _ = tokio::time::timeout(Duration::from_secs(2), gate_watcher.join()).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), ui_cmd_watcher.join()).await;
    drop(cfg.fleet_tx);

    if let Some(handle) = mounted.persistence_handle {
        handle
            .flush_and_stop()
            .await
            .map_err(|err| format!("flush persistence: {err}"))?;
    }
    effect_worker.abort();
    let _ = effect_worker.join().await;
    Ok(())
}

pub(super) fn spawn_tokio_host_server_thread(
    cfg: HostServerThreadConfig,
) -> std::thread::JoinHandle<Result<(), String>> {
    std::thread::spawn(move || -> Result<(), String> {
        let worker_threads = std::thread::available_parallelism()
            .map(NonZeroUsize::get)
            .unwrap_or(4)
            .max(4);
        let worker_threads = NonZeroUsize::new(worker_threads);
        let rt = TokioAgentRuntime::build_multi_thread_tokio_runtime(worker_threads)
            .map_err(|err| format!("build tokio runtime: {err}"))?;
        let result = rt.block_on(run_host_server_async(cfg));
        rt.shutdown_timeout(Duration::from_secs(2));
        result
    })
}
