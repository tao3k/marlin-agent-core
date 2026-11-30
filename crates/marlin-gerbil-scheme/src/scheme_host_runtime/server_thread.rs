// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Background Tokio gRPC server thread paired with the Scheme host runtime.

use std::{
    env,
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, mpsc},
    time::Duration,
};

use marlin_agent_app_server::{
    AllowlistSandboxRunner, AppServer, OpenAiCompatibleHttpClient, StorageCasStore,
    TaskActorControlPlane, TaskActorPersistenceHandle,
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
    DEFAULT_GOVERNANCE_CHECKPOINT_KEY, GovernanceHostController, GovernanceUiCommand,
    SharedProjectionRecords, default_clean_governance_request,
    default_incident_governance_request, parse_governance_ui_command,
    },
};

use super::effects::{
    MAX_CONCURRENT_SCHEME_EFFECTS, parse_scheme_ui_command, publish_fleet_audit_projection,
    run_one_atomic_effect,
    sync_boot_fleet_to_control_plane, sync_post_gate_fleet_to_control_plane,
    sync_ui_action_fleet_to_control_plane,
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

pub(super) fn spawn_tokio_host_server_thread(
    cfg: HostServerThreadConfig,
) -> std::thread::JoinHandle<Result<(), String>> {
    let HostServerThreadConfig {
        bind_addr,
        expected_header,
        turso_path,
        seed_gate_id,
        governance_boot_mode,
        governance_checkpoint_key_env,
        loopback_llm_response,
        http_llm_client,
        sandbox_runner,
        oracle_arc,
        fleet_tx,
        mut effect_rx,
        fleet_checkpoint_key_srv,
        projection_records,
        governance_host,
        projected_ui_surface,
    } = cfg;
    let server_thread = std::thread::spawn(move || -> Result<(), String> {
        let worker_threads = std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(4)
            .max(4);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(worker_threads)
            .enable_all()
            .build()
            .map_err(|err| format!("build tokio runtime: {err}"))?;
        let result = rt.block_on(async move {
            let mut persistence_handle: Option<TaskActorPersistenceHandle> = None;
            let mut cas_store: Option<Arc<StorageCasStore<TursoAgentStorage>>> = None;
            let task_actors = if let Some(path) = turso_path {
                let storage = TursoAgentStorage::open_local(TursoAgentStorageConfig {
                    path: PathBuf::from(path),
                    optimization_profile: TursoOptimizationProfile::AsyncIoOnlyCompatibility,
                    batch_transaction_mode: TursoBatchTransactionMode::Immediate,
                })
                .await
                .map_err(|err| format!("open turso storage: {err}"))?;
                let project =
                    ProjectId::new("default").map_err(|err| format!("project id: {err}"))?;
                let pointer = ArtifactPointerKey::new("pointer:graph-engine:scheme-host-actors")
                    .map_err(|err| format!("pointer key: {err}"))?;
                let agent =
                    AgentId::new("marlin-scheme-host").map_err(|err| format!("agent id: {err}"))?;
                let session = SessionId::new("session:marlin-scheme-host")
                    .map_err(|err| format!("session id: {err}"))?;
                cas_store = Some(Arc::new(StorageCasStore::new(
                    storage.clone(),
                    project.clone(),
                    session,
                    agent.clone(),
                )));
                let plane = TaskActorControlPlane::rehydrate_or_new(&storage, &project, &pointer)
                    .await
                    .map_err(|err| format!("rehydrate control plane: {err}"))?
                    .with_oracle(oracle_arc);
                persistence_handle =
                    Some(plane.spawn_storage_persistence_loop(storage, project, pointer, agent));
                plane
            } else {
                TaskActorControlPlane::new().with_oracle(oracle_arc)
            };

            // Spawn thin Tokio atomic-effect worker serving CasGet/CasPut/SandboxRun/LlmComplete for the Gambit VM thread.
            let cas_for_worker = cas_store.clone();
            let sandbox_for_worker = sandbox_runner.clone();
            let gov_for_worker = Arc::clone(&governance_host);
            let http_llm_for_worker = http_llm_client.clone();
            let llm_for_worker = loopback_llm_response.clone();
            let effect_worker = tokio::spawn(async move {
                let semaphore = Arc::new(tokio::sync::Semaphore::new(
                    MAX_CONCURRENT_SCHEME_EFFECTS,
                ));
                while let Some(batch) = effect_rx.recv().await {
                    let count = batch.effects.len();
                    let mut join_set = tokio::task::JoinSet::new();
                    let mut task_meta: std::collections::HashMap<tokio::task::Id, (usize, String)> =
                        std::collections::HashMap::with_capacity(count);
                    for (idx, eff) in batch.effects.into_iter().enumerate() {
                        let effect_id = match &eff {
                            SchemeAtomicEffect::CasGet { effect_id, .. }
                            | SchemeAtomicEffect::CasPut { effect_id, .. }
                            | SchemeAtomicEffect::SandboxRun { effect_id, .. }
                            | SchemeAtomicEffect::LlmComplete { effect_id, .. } => {
                                effect_id.clone()
                            }
                        };
                        let cas = cas_for_worker.clone();
                        let sbx = sandbox_for_worker.clone();
                        let gov = Arc::clone(&gov_for_worker);
                        let http_llm = http_llm_for_worker.clone();
                        let llm = llm_for_worker.clone();
                        let sem = Arc::clone(&semaphore);
                        let eff_id_for_join = effect_id.clone();
                        let abort_handle = join_set.spawn(async move {
                            let Ok(_permit) = sem.acquire_owned().await else {
                                return (
                                    idx,
                                    SchemeAtomicReceipt::EffectError {
                                        effect_id,
                                        message: "atomic effect concurrency semaphore closed"
                                            .to_owned(),
                                    },
                                );
                            };
                            (
                                idx,
                                run_one_atomic_effect(cas, sbx, gov, http_llm, llm, eff).await,
                            )
                        });
                        task_meta.insert(abort_handle.id(), (idx, eff_id_for_join));
                    }
                    let mut ordered: Vec<Option<SchemeAtomicReceipt>> =
                        (0..count).map(|_| None).collect();
                    while let Some(joined) = join_set.join_next().await {
                        match joined {
                            Ok((idx, r)) => {
                                if let Some(slot) = ordered.get_mut(idx) {
                                    *slot = Some(r);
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
                    let receipts: Vec<SchemeAtomicReceipt> = ordered
                        .into_iter()
                        .enumerate()
                        .map(|(idx, slot)| {
                            slot.unwrap_or_else(|| SchemeAtomicReceipt::EffectError {
                                effect_id: format!("effect-missing-{idx}"),
                                message: "atomic effect task did not yield a receipt".to_owned(),
                            })
                        })
                        .collect();
                    let _ = batch.reply.send(receipts);
                }
            });

            let mut initial_fleet_report: Option<FleetBootReport> = None;
            if let Some(cp_key) = fleet_checkpoint_key_srv.clone() {
                let (boot_tx, boot_rx) = mpsc::sync_channel(1);
                fleet_tx
                    .send(FleetVmCommand::Bootstrap {
                        checkpoint_key: cp_key,
                        reply: boot_tx,
                    })
                    .map_err(|_| "send fleet bootstrap to gambit vm thread".to_owned())?;
                let report = tokio::task::spawn_blocking(move || boot_rx.recv())
                    .await
                    .map_err(|err| format!("join fleet bootstrap wait: {err}"))?
                    .map_err(|_| "gambit vm thread dropped fleet bootstrap reply".to_owned())??;
                sync_boot_fleet_to_control_plane(&task_actors, &report.capsule)?;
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
                initial_fleet_report = Some(report);
            }

            let app_auth = expected_header.clone();
            let bridge_auth = expected_header;
            let mut host = MyGoBridgeHost::new_default_trust(move |meta| {
                MyGoBridgeHost::check_bearer_header(meta, bridge_auth.as_deref())
            })
            .with_task_actors(task_actors.clone());
            if let Some(surface) = projected_ui_surface {
                host = host
                    .with_scheme_ui_surface(
                        surface.commands,
                        surface.keymap,
                        surface.transients,
                    )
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
                    &projection_records,
                    &format!("fleet_boot_{}", report.mode),
                    "scheme_fleet_boot",
                    boot_disc,
                    &report.capsule,
                );
            }

            // Determine durable Turso CAS checkpoint key for Governance Authority.
            // Enabled whenever `MARLIN_SCHEME_GOVERNANCE_CHECKPOINT_KEY` is explicitly set,
            // OR automatically when both Turso storage and `MARLIN_SCHEME_GOVERNANCE_MODE` are active.
            let governance_checkpoint_key: Option<String> = if cas_store.is_some() {
                governance_checkpoint_key_env.clone().or_else(|| {
                    governance_boot_mode
                        .as_ref()
                        .map(|_| DEFAULT_GOVERNANCE_CHECKPOINT_KEY.to_owned())
                })
            } else {
                None
            };

            // Initialize and publish authoritative Governance Authority state.
            // Anti-Restart-Reset invariant: if Turso CAS already holds a durable governance
            // checkpoint, restore it FIRST and NEVER let a cold `clean` boot wipe a tripped
            // E-Stop latch, monotonic epoch floor, or ASCENT/Cedar fences!
            let restored_from_cas = if let (Some(cas), Some(cp_key)) =
                (cas_store.as_ref(), governance_checkpoint_key.as_deref())
            {
                match governance_host.restore_from_cas(&host, cas, cp_key).await? {
                    Some((snap, restore_mode)) => {
                        println!(
                            "GOVERNANCE_HOST_BOOT mode={restore_mode} admitted={} tripped={} trip_epoch={} rev_epoch={} fenced={} retracted={} cedar={}",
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
                            .map_err(|err| format!("flush restored governance boot line: {err}"))?;
                        true
                    }
                    None => false,
                }
            } else {
                false
            };

            if !restored_from_cas
                && let Some(mode) = governance_boot_mode.as_deref()
            {
                if mode == "armed" {
                    if let (Some(cas), Some(cp_key)) =
                        (cas_store.as_ref(), governance_checkpoint_key.as_deref())
                    {
                        governance_host.persist_to_cas(cas, cp_key).await?;
                    }
                    let _ = governance_host.publish_snapshot(
                        &host,
                        "governance_boot_armed",
                        "governance host armed",
                    );
                } else {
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
                        .map_err(|_| {
                            "send governance boot eval to gambit vm thread".to_owned()
                        })?;
                    let proj = tokio::task::spawn_blocking(move || gov_rx.recv())
                        .await
                        .map_err(|err| format!("join governance boot eval: {err}"))?
                        .map_err(|_| "gambit vm thread dropped governance boot reply".to_owned())??;
                    let snap = governance_host
                        .apply_scheme_projection_durable(
                            &host,
                            cas_store.as_deref(),
                            governance_checkpoint_key.as_deref(),
                            &proj,
                            &format!("governance_boot_{mode}"),
                            &format!("live scheme governance boot ({mode})"),
                        )
                        .await?;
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
                        .map_err(|err| format!("flush governance boot line: {err}"))?;
                }
            }

            if let Some(gate_id) = seed_gate_id {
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

            let gate_watcher = {
                let mut gate_rx = host.subscribe_claimed_graph_decisions();
                let mut stop_rx = watcher_stop_tx.subscribe();
                let fleet_tx_gate = fleet_tx.clone();
                let actors_for_gate = task_actors.clone();
                let host_for_gate = host.clone();
                let records_for_gate = Arc::clone(&projection_records);
                let gov_for_gate = Arc::clone(&governance_host);
                let cas_for_gate = cas_store.clone();
                let cp_key_for_gate = governance_checkpoint_key.clone();
                let fleet_enabled = fleet_checkpoint_key_srv.is_some();
                Some(tokio::spawn(async move {
                    loop {
                        let ev = tokio::select! {
                            _ = stop_rx.recv() => break,
                            res = gate_rx.recv() => match res {
                                Ok(ev) => ev,
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            }
                        };
                        if gov_for_gate
                            .handle_claimed_gate_decision_durable(
                                &host_for_gate,
                                cas_for_gate.as_deref(),
                                cp_key_for_gate.as_deref(),
                                &ev.gate_id,
                                ev.decision,
                                ev.note.as_deref(),
                            )
                            .await
                        {
                            continue;
                        }
                        if !fleet_enabled {
                            continue;
                        }
                        if ev.decision == GraphHumanDecision::Approve as i32 {
                            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
                            let gate_id = ev.gate_id.clone();
                            if fleet_tx_gate
                                .send(FleetVmCommand::HumanGateApproved {
                                    gate_id: ev.gate_id,
                                    note: ev.note,
                                    reply: reply_tx,
                                })
                                .is_ok()
                                && let Ok(Ok(Ok(capsule))) =
                                    tokio::task::spawn_blocking(move || reply_rx.recv()).await
                            {
                                let _ = sync_post_gate_fleet_to_control_plane(
                                    &actors_for_gate,
                                    &gate_id,
                                    &capsule,
                                );
                                publish_fleet_audit_projection(
                                    &host_for_gate,
                                    &records_for_gate,
                                    &format!("fleet_human_gate:{gate_id}"),
                                    "scheme_human_gate_approved",
                                    "L3",
                                    &capsule,
                                );
                            }
                        } else if ev.decision == GraphHumanDecision::Reject as i32 {
                            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
                            let gate_id = ev.gate_id.clone();
                            if fleet_tx_gate
                                .send(FleetVmCommand::HumanGateRejected {
                                    gate_id: ev.gate_id,
                                    reply: reply_tx,
                                })
                                .is_ok()
                                && let Ok(Ok(Ok(capsule))) =
                                    tokio::task::spawn_blocking(move || reply_rx.recv()).await
                            {
                                publish_fleet_audit_projection(
                                    &host_for_gate,
                                    &records_for_gate,
                                    &format!("fleet_human_gate_rejected:{gate_id}"),
                                    "scheme_human_gate_rejected",
                                    "L3",
                                    &capsule,
                                );
                            }
                        }
                    }
                }))
            };

            let ui_cmd_watcher = {
                let mut ui_cmd_rx = host.subscribe_dispatched_ui_commands();
                let mut stop_rx = watcher_stop_tx.subscribe();
                let fleet_tx_ui = fleet_tx.clone();
                let actors_for_ui = task_actors.clone();
                let host_for_ui = host.clone();
                let records_for_ui = Arc::clone(&projection_records);
                let gov_for_ui = Arc::clone(&governance_host);
                let cas_for_ui = cas_store.clone();
                let cp_key_for_ui = governance_checkpoint_key.clone();
                let fleet_enabled = fleet_checkpoint_key_srv.is_some();
                Some(tokio::spawn(async move {
                    loop {
                        let ev = tokio::select! {
                            _ = stop_rx.recv() => break,
                            res = ui_cmd_rx.recv() => match res {
                                Ok(ev) => ev,
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            }
                        };
                        if let Some(gov_cmd) = parse_governance_ui_command(&ev.command)
                        {
                            match gov_cmd {
                                GovernanceUiCommand::OperatorEStop { actor, reason } => {
                                    let _ = gov_for_ui
                                        .apply_operator_estop_durable(
                                            &host_for_ui,
                                            cas_for_ui.as_deref(),
                                            cp_key_for_ui.as_deref(),
                                            &actor,
                                            &reason,
                                        )
                                        .await;
                                }
                                GovernanceUiCommand::CheckCedar {
                                    actor,
                                    action,
                                    resource,
                                    step_up_fresh,
                                } => {
                                    let _ = gov_for_ui.evaluate_cedar_probe(
                                        &host_for_ui,
                                        &actor,
                                        &action,
                                        &resource,
                                        step_up_fresh,
                                    );
                                }
                                dynamic_cmd => {
                                    if let Ok(Some((req, node_id, note))) =
                                        gov_for_ui.mutate_facts_and_build_request(&dynamic_cmd)
                                    {
                                        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
                                        if fleet_tx_ui
                                            .send(FleetVmCommand::EvaluateGovernance {
                                                req: Box::new(req),
                                                reply: reply_tx,
                                            })
                                            .is_ok()
                                            && let Ok(Ok(Ok(proj))) =
                                                tokio::task::spawn_blocking(move || reply_rx.recv())
                                                    .await
                                        {
                                            let _ = gov_for_ui
                                                .apply_scheme_projection_durable(
                                                    &host_for_ui,
                                                    cas_for_ui.as_deref(),
                                                    cp_key_for_ui.as_deref(),
                                                    &proj,
                                                    &node_id,
                                                    &note,
                                                )
                                                .await;
                                        }
                                    }
                                }
                            }
                            continue;
                        }
                        if !fleet_enabled {
                            continue;
                        }
                        if let Some((action_sym, arg)) = parse_scheme_ui_command(&ev.command) {
                            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
                            let arg_clone = arg.clone();
                            if fleet_tx_ui
                                .send(FleetVmCommand::UiAction {
                                    action_sym: action_sym.to_owned(),
                                    arg,
                                    reply: reply_tx,
                                })
                                .is_ok()
                                && let Ok(Ok(Ok((step, capsule)))) =
                                    tokio::task::spawn_blocking(move || reply_rx.recv()).await
                            {
                                let _ = sync_ui_action_fleet_to_control_plane(
                                    &actors_for_ui,
                                    action_sym,
                                    arg_clone.as_deref(),
                                    &step,
                                    &capsule,
                                );
                                publish_fleet_audit_projection(
                                    &host_for_ui,
                                    &records_for_ui,
                                    &format!("fleet_ui_action:{action_sym}"),
                                    "scheme_ui_action",
                                    &step.disclosure_level,
                                    &capsule,
                                );
                            }
                        }
                    }
                }))
            };

            let app = AppServer::control_plane_only(move |meta| {
                MyGoBridgeHost::check_bearer_header(meta, app_auth.as_deref())
            })
            .with_task_actors(task_actors);

            let listener = tokio::net::TcpListener::bind(&bind_addr)
                .await
                .map_err(|err| format!("bind {bind_addr}: {err}"))?;
            let local_addr = listener
                .local_addr()
                .map_err(|err| format!("local_addr: {err}"))?;

            // Install OS signal handler BEFORE advertising READY to eliminate startup races.
            let shutdown = ShutdownWatcher::install()?;
            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
            let mut srv_task = tokio::spawn(async move {
                app.serve_with_ui_on_shutdown(host, listener, async move {
                    let _ = stop_rx.await;
                })
                .await
            });

            println!("READY {local_addr}");
            io::stdout()
                .flush()
                .map_err(|err| format!("flush stdout: {err}"))?;

            tokio::select! {
                _ = shutdown.wait() => {
                    let _ = stop_tx.send(());
                    if tokio::time::timeout(Duration::from_secs(2), &mut srv_task)
                        .await
                        .is_err()
                    {
                        srv_task.abort();
                        let _ = srv_task.await;
                    }
                }
                res = &mut srv_task => {
                    match res {
                        Ok(Ok(())) => {}
                        Ok(Err(err)) => return Err(format!("serve HTTP/2: {err}")),
                        Err(err) => return Err(format!("server task join: {err}")),
                    }
                }
            }

            let _ = watcher_stop_tx.send(());
            if let Some(watcher) = gate_watcher {
                let _ = tokio::time::timeout(Duration::from_secs(2), watcher).await;
            }
            if let Some(watcher) = ui_cmd_watcher {
                let _ = tokio::time::timeout(Duration::from_secs(2), watcher).await;
            }
            drop(fleet_tx);

            if let Some(handle) = persistence_handle {
                handle
                    .flush_and_stop()
                    .await
                    .map_err(|err| format!("flush persistence: {err}"))?;
            }
            effect_worker.abort();
            let _ = effect_worker.await;
            Ok(())
        });
        rt.shutdown_timeout(Duration::from_secs(2));
        result
    });


    server_thread
}
