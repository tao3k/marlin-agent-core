// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use gerbil_scheme::GerbilRuntime;
use marlin_agent_app_server::{
    AppServer, RegisterTaskActorRequest, TaskActorControlPlane,
    ui_grpc::MyGoBridgeHost,
    v1::{
        BindGovernedContextRequest, DetourModeProto, DisclosureDepthProto,
        DispatchTaskActorRequest, ExecutionReceiptStatusProto, GetWorkbenchTabsRequest,
        GraphDispatchOperationProto, GraphSubstrateTargetProto, ReconcileTaskReceiptRequest,
        RegisterTaskActorRequest as V1RegisterTaskActorRequest, TaskActorScopeModeProto,
        TaskActorStatusProto, WatchWorkbenchTabsRequest, WorkbenchTabKindProto,
        app_server_client::AppServerClient as V1AppServerClient,
    },
    wire::marlin::{
        primitives::v1::TargetKind,
        gate::v1::{
            GateKind, GraphHumanDecision, PendingGate, SubmitGraphHumanDecisionRequest,
            approval_gate_service_client::ApprovalGateServiceClient,
        },
        ui::v1::{OpenWorkbenchRequest, ui_workbench_service_client::UiWorkbenchServiceClient},
    },
};
use marlin_agent_graph::{
    DetourMode, DisclosureDepth, DispatchRequestId, ExecutionReceiptStatus, FencingEpoch,
    GovernedContextCapsule, GovernedContextRejection, GraphConvergenceNodeId,
    GraphDispatchOperation, GraphDispatchRejection, GraphSubstrateTarget, KvPrefixDigest,
    MarlinDispatchEnvelope, MarlinExecutionReceipt, ReceiptReconciliationReason, TaskActorId,
    TaskActorScopeMode, TaskActorStatus, WorkbenchTabKind,
};
use marlin_gerbil_scheme::{
    GraphEngineRootedOracle, GraphEngineRootedProcedures, graph_engine_oracle_channel,
};

use super::phase_core::CorePhaseContext;

pub(super) fn run_phases_8_and_9<'vm>(
    runtime: &'vm GerbilRuntime,
    core: CorePhaseContext<'vm>,
    tmp_dir: tempfile::TempDir,
) {
    let CorePhaseContext {
        scheme_dispatch,
        scheme_reconcile,
        scheme_tabs,
        scheme_governed,
        rt_tokio,
        ..
    } = core;
    // Phase 8 (Round S18): Live Embedded Gerbil Scheme `GraphEngineRootedOracle`
    // Fail-Closed Cross-Check on `TaskActorControlPlane` + Real Disk Turso WAL
    // Boot #5 -> Boot #6 Cold Restart!
    // -------------------------------------------------------------------------
    let live_oracle = GraphEngineRootedOracle::new(
        runtime,
        GraphEngineRootedProcedures {
            dispatch_proc: scheme_dispatch,
            reconcile_proc: scheme_reconcile,
            workbench_tabs_proc: scheme_tabs,
            governed_context_proc: scheme_governed,
        },
    );
    let oracle_project = marlin_agent_storage::ProjectId::new("proj-oracle-s18").unwrap();
    let oracle_pointer =
        marlin_agent_storage::ArtifactPointerKey::new("ptr:s18:oracle-control-plane").unwrap();
    let oracle_agent = marlin_agent_storage::AgentId::new("agent-oracle-s18").unwrap();
    let oracle_task_id = TaskActorId::new("task-oracle-s18").unwrap();

    let turso_cfg_s18 = marlin_agent_storage::TursoAgentStorageConfig {
        path: tmp_dir.path().join("gerbil-vm-oracle-s18.db"),
        optimization_profile: marlin_agent_storage::TursoOptimizationProfile::AsyncIoWithMvcc,
        batch_transaction_mode: marlin_agent_storage::TursoBatchTransactionMode::Concurrent,
    };
    let storage_s18_1 = rt_tokio
        .block_on(marlin_agent_storage::TursoAgentStorage::open_local(
            turso_cfg_s18.clone(),
        ))
        .expect("open turso oracle boot #5");
    let plane_s18_1 = rt_tokio
        .block_on(TaskActorControlPlane::rehydrate_or_new(
            &storage_s18_1,
            &oracle_project,
            &oracle_pointer,
        ))
        .expect("rehydrate empty s18 plane");
    let persist_s18_1 = rt_tokio.block_on(async {
        plane_s18_1.spawn_storage_persistence_loop(
            storage_s18_1.clone(),
            oracle_project.clone(),
            oracle_pointer.clone(),
            oracle_agent.clone(),
        )
    });
    plane_s18_1
        .register_actor(RegisterTaskActorRequest {
            task_id: oracle_task_id.clone(),
            title: "S18 Live Scheme Oracle Actor".to_owned(),
            scope_mode: TaskActorScopeMode::Project,
        })
        .expect("register s18 actor");

    // 1. Live Scheme Oracle admits valid ApplySteering & rejects steering without join_node_id.
    let valid_s18_steer = MarlinDispatchEnvelope {
        request_id: DispatchRequestId::new("req-s18-steer").unwrap(),
        task_id: oracle_task_id.clone(),
        operation: GraphDispatchOperation::ApplySteering,
        fencing_epoch: FencingEpoch::new(1).unwrap(),
        scope_mode: TaskActorScopeMode::Project,
        join_node_id: Some(GraphConvergenceNodeId::new("join-s18").unwrap()),
        substrate_target: GraphSubstrateTarget::SqliteTurso,
    };
    plane_s18_1
        .registry()
        .admit_dispatch_with_oracle(&live_oracle, valid_s18_steer)
        .expect("live Scheme oracle admits valid steering");

    let bad_s18_steer = MarlinDispatchEnvelope {
        request_id: DispatchRequestId::new("req-s18-bad-steer").unwrap(),
        task_id: oracle_task_id.clone(),
        operation: GraphDispatchOperation::ApplySteering,
        fencing_epoch: FencingEpoch::new(1).unwrap(),
        scope_mode: TaskActorScopeMode::Project,
        join_node_id: None,
        substrate_target: GraphSubstrateTarget::SqliteTurso,
    };
    assert!(matches!(
        plane_s18_1
            .registry()
            .admit_dispatch_with_oracle(&live_oracle, bad_s18_steer),
        Err(
            marlin_agent_runtime::TaskActorRuntimeError::DispatchRejected(
                GraphDispatchRejection::SteeringRequiresJoinNode
            )
        )
    ));

    // 2. Live Scheme Oracle reconciles execution receipt fail-closed (epoch 1 -> 2, WaitingSteering).
    let s18_receipt = MarlinExecutionReceipt {
        request_id: DispatchRequestId::new("req-s18-steer").unwrap(),
        task_id: oracle_task_id.clone(),
        fencing_epoch: FencingEpoch::new(1).unwrap(),
        status: ExecutionReceiptStatus::Ok,
    };
    let s18_decision = plane_s18_1
        .registry()
        .reconcile_receipt_with_oracle(&live_oracle, &s18_receipt)
        .expect("live Scheme oracle reconciles receipt");
    assert!(s18_decision.accepted);
    assert_eq!(s18_decision.next_epoch, FencingEpoch::new(2).unwrap());
    assert_eq!(s18_decision.next_status, TaskActorStatus::WaitingSteering);
    assert_eq!(
        s18_decision.reason,
        ReceiptReconciliationReason::AwaitingSteeringConvergence
    );

    // 3. Live Scheme Oracle admits valid L3 blocker governed context & rejects auto_archive=true.
    let valid_s18_ctx = GovernedContextCapsule {
        task_id: oracle_task_id.clone(),
        context_cut: 3,
        kv_prefix_digest: KvPrefixDigest::new("sha256:s18-oracle-kv").unwrap(),
        disclosure_depth: DisclosureDepth::L3,
        has_active_defeater: true,
        quarantined_memory_count: 1,
        sandbox_admitted: true,
        cedar_handoff_valid: true,
        detour_mode: DetourMode::BlockerActive,
        auto_archive_enabled: false,
    };
    plane_s18_1
        .registry()
        .bind_governed_context_with_oracle(&live_oracle, valid_s18_ctx.clone())
        .expect("live Scheme oracle admits valid L3 blocker context");

    let mut invalid_s18_ctx = valid_s18_ctx;
    invalid_s18_ctx.auto_archive_enabled = true;
    assert!(matches!(
        plane_s18_1
            .registry()
            .bind_governed_context_with_oracle(&live_oracle, invalid_s18_ctx),
        Err(
            marlin_agent_runtime::TaskActorRuntimeError::GovernedContextRejected(
                GovernedContextRejection::BlockerDetourMustDisableAutoArchive
            )
        )
    ));

    // 4. Live Scheme Oracle cross-checks pinned-Index Workbench tabs & survives Turso Boot #6!
    let tabs_s18_1 = plane_s18_1
        .registry()
        .project_workbench_tabs_with_oracle(&live_oracle)
        .expect("live Scheme oracle projects workbench tabs");
    assert_eq!(tabs_s18_1.tabs.len(), 2);
    assert_eq!(tabs_s18_1.tabs[0].kind, WorkbenchTabKind::PinnedIndex);
    assert_eq!(tabs_s18_1.tabs[1].id, "task-oracle-s18");
    assert_eq!(tabs_s18_1.tabs[1].fencing_epoch, 2);

    rt_tokio
        .block_on(persist_s18_1.flush_and_stop())
        .expect("flush s18 plane to turso WAL");
    drop(plane_s18_1);
    drop(storage_s18_1);

    // Boot #6 Cold Restart: Reopen disk Turso WAL -> rehydrate -> re-verify against live Scheme Oracle!
    let storage_s18_2 = rt_tokio
        .block_on(marlin_agent_storage::TursoAgentStorage::open_local(
            turso_cfg_s18,
        ))
        .expect("open turso oracle boot #6");
    let plane_s18_2 = rt_tokio
        .block_on(TaskActorControlPlane::rehydrate_or_new(
            &storage_s18_2,
            &oracle_project,
            &oracle_pointer,
        ))
        .expect("rehydrate s18 plane boot #6");
    let tabs_s18_2 = plane_s18_2
        .registry()
        .project_workbench_tabs_with_oracle(&live_oracle)
        .expect("boot #6 live Scheme oracle cross-check");
    assert_eq!(tabs_s18_2, tabs_s18_1);

    // -------------------------------------------------------------------------
    // Phase 9 (Round S19): Multi-Threaded Tokio Host Thread <-> Send+Sync
    // `GraphEngineOracleHandle` <-> VM-Owner Thread `GraphEngineRootedOracle`
    // + `TaskActorControlPlane::with_oracle` + `MyGoBridgeHost` + Turso WAL Boot #7!
    // -------------------------------------------------------------------------
    let (oracle_handle, oracle_server) = graph_engine_oracle_channel(32);
    let s19_db_path = tmp_dir.path().join("gerbil-vm-mt-oracle-s19.db");

    let mt_host_thread = std::thread::spawn(move || {
        let mt_rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("multi-thread tokio runtime");
        mt_rt.block_on(async move {
            let cfg = marlin_agent_storage::TursoAgentStorageConfig {
                path: s19_db_path,
                optimization_profile:
                    marlin_agent_storage::TursoOptimizationProfile::AsyncIoWithMvcc,
                batch_transaction_mode: marlin_agent_storage::TursoBatchTransactionMode::Concurrent,
            };
            let proj = marlin_agent_storage::ProjectId::new("proj-mt-s19").unwrap();
            let ptr = marlin_agent_storage::ArtifactPointerKey::new("ptr:s19:mt-oracle").unwrap();
            let agent = marlin_agent_storage::AgentId::new("agent-mt-s19").unwrap();
            let tid = TaskActorId::new("task-s19-mt").unwrap();
            let oracle_arc: Arc<dyn marlin_agent_graph::GraphEngineOracle + Send + Sync> =
                Arc::new(oracle_handle);

            // Boot #6b on separate OS thread with `TaskActorControlPlane::with_oracle`
            let storage1 = marlin_agent_storage::TursoAgentStorage::open_local(cfg.clone())
                .await
                .expect("open s19 turso #1");
            let plane1 = TaskActorControlPlane::rehydrate_or_new(&storage1, &proj, &ptr)
                .await
                .expect("rehydrate empty s19 plane")
                .with_oracle(Arc::clone(&oracle_arc));
            let persist1 = plane1.spawn_storage_persistence_loop(
                storage1.clone(),
                proj.clone(),
                ptr.clone(),
                agent.clone(),
            );
            let host1 = MyGoBridgeHost::new(
                marlin_agent_runtime::plugin::ReleaseTrust::new(BTreeMap::new()),
                |_meta| Ok(()),
            )
            .with_task_actors(plane1.clone());
            host1.enqueue_pending_gate(PendingGate {
                gate_id: "gate-s21-live".to_owned(),
                kind: GateKind::GraphHumanGate as i32,
                turn: None,
                call_id: None,
                tool_or_node_name: tid.as_str().to_owned(),
                prompt: "Approve S21 live HTTP/2 Scheme Oracle steering?".to_owned(),
                details_heading: "S21 Live Scheme Oracle Gate".to_owned(),
                choices: Vec::new(),
                card: None,
                created_at_unix_ms: 21,
                expires_at_unix_ms: None,
            });
            let app1 =
                AppServer::control_plane_only(|_meta| Ok(())).with_task_actors(plane1.clone());
            let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr1 = listener1.local_addr().unwrap();
            let srv1 = tokio::spawn(async move {
                let _ = app1.serve_with_ui_on(host1, listener1).await;
            });
            let ep1 = format!("http://{addr1}");

            // Drive ALL 5 real HTTP/2 TaskActor RPCs + live WatchWorkbenchTabs stream + co-hosted
            // UI/Gate services against the LIVE embedded Gerbil Scheme VM Oracle on the main thread!
            let mut v1_client1 = V1AppServerClient::connect(ep1.clone()).await.unwrap();
            let mut watch_client1 = V1AppServerClient::connect(ep1.clone()).await.unwrap();
            let mut tab_stream = watch_client1
                .watch_workbench_tabs(WatchWorkbenchTabsRequest {})
                .await
                .unwrap()
                .into_inner();
            let initial_watch = tokio::time::timeout(Duration::from_secs(5), tab_stream.message())
                .await
                .expect("watch initial timeout")
                .unwrap()
                .expect("watch initial tabs");
            assert_eq!(initial_watch.tabs.len(), 1);
            assert_eq!(
                initial_watch.tabs[0].kind,
                WorkbenchTabKindProto::PinnedIndex as i32
            );

            let reg = v1_client1
                .register_task_actor(V1RegisterTaskActorRequest {
                    task_id: tid.as_str().to_owned(),
                    title: "S21 Live HTTP/2 Scheme Oracle Actor".to_owned(),
                    scope_mode: TaskActorScopeModeProto::Project as i32,
                })
                .await
                .unwrap()
                .into_inner()
                .cursor
                .unwrap();
            assert_eq!(reg.task_id, "task-s19-mt");
            assert_eq!(reg.fencing_epoch, 1);

            let after_reg_watch =
                tokio::time::timeout(Duration::from_secs(5), tab_stream.message())
                    .await
                    .expect("watch after register timeout")
                    .unwrap()
                    .expect("watch after register tabs");
            assert_eq!(after_reg_watch.tabs.len(), 2);
            assert_eq!(after_reg_watch.tabs[1].id, "task-s19-mt");
            assert_eq!(after_reg_watch.tabs[1].fencing_epoch, 1);

            // Real HTTP/2 DispatchTaskActor: valid ApplySteering admitted by live Scheme VM!
            let disp_ok = v1_client1
                .dispatch_task_actor(DispatchTaskActorRequest {
                    request_id: "req-s21-ok".to_owned(),
                    task_id: tid.as_str().to_owned(),
                    operation: GraphDispatchOperationProto::ApplySteering as i32,
                    fencing_epoch: 1,
                    scope_mode: TaskActorScopeModeProto::Project as i32,
                    join_node_id: Some("join-s21".to_owned()),
                    substrate_target: GraphSubstrateTargetProto::SqliteTurso as i32,
                })
                .await
                .unwrap()
                .into_inner();
            assert_eq!(disp_ok.request_id, "req-s21-ok");
            assert_eq!(disp_ok.fencing_epoch, 1);

            // Real HTTP/2 DispatchTaskActor: missing join_node_id rejected fail-closed by Scheme!
            let disp_err = v1_client1
                .dispatch_task_actor(DispatchTaskActorRequest {
                    request_id: "req-s21-bad".to_owned(),
                    task_id: tid.as_str().to_owned(),
                    operation: GraphDispatchOperationProto::ApplySteering as i32,
                    fencing_epoch: 1,
                    scope_mode: TaskActorScopeModeProto::Project as i32,
                    join_node_id: None,
                    substrate_target: GraphSubstrateTargetProto::SqliteTurso as i32,
                })
                .await
                .unwrap_err();
            assert!(disp_err.message().contains("join"));

            // Real HTTP/2 ReconcileTaskReceipt: live Scheme VM bumps epoch 1 -> 2, WaitingSteering!
            let rec = v1_client1
                .reconcile_task_receipt(ReconcileTaskReceiptRequest {
                    request_id: "req-s21-ok".to_owned(),
                    task_id: tid.as_str().to_owned(),
                    fencing_epoch: 1,
                    status: ExecutionReceiptStatusProto::Ok as i32,
                })
                .await
                .unwrap()
                .into_inner();
            assert!(rec.accepted);
            assert_eq!(rec.next_epoch, 2);
            assert_eq!(
                rec.next_status,
                TaskActorStatusProto::WaitingSteering as i32
            );

            // Live HTTP/2 WatchWorkbenchTabs stream receives the epoch 1 -> 2 mutation!
            let mut saw_epoch2 = false;
            for _ in 0..4 {
                if let Some(update) =
                    tokio::time::timeout(Duration::from_secs(5), tab_stream.message())
                        .await
                        .expect("watch update timeout")
                        .unwrap()
                    && update
                        .tabs
                        .iter()
                        .any(|t| t.id == "task-s19-mt" && t.fencing_epoch == 2)
                {
                    saw_epoch2 = true;
                    break;
                }
            }
            assert!(saw_epoch2, "WatchWorkbenchTabs must stream epoch 2 update");
            drop(tab_stream);

            // Real HTTP/2 BindGovernedContext: valid L3 Blocker admitted; auto_archive=true rejected!
            let ctx_ok = v1_client1
                .bind_governed_context(BindGovernedContextRequest {
                    task_id: tid.as_str().to_owned(),
                    context_cut: 4,
                    kv_prefix_digest: "sha256:s21-live-http2-kv".to_owned(),
                    disclosure_depth: DisclosureDepthProto::L3 as i32,
                    has_active_defeater: true,
                    quarantined_memory_count: 1,
                    sandbox_admitted: true,
                    cedar_handoff_valid: true,
                    detour_mode: DetourModeProto::BlockerActive as i32,
                    auto_archive_enabled: false,
                })
                .await
                .unwrap()
                .into_inner();
            assert_eq!(ctx_ok.context_cut, 4);
            assert!(!ctx_ok.auto_archive_enabled);

            assert!(
                v1_client1
                    .bind_governed_context(BindGovernedContextRequest {
                        task_id: tid.as_str().to_owned(),
                        context_cut: 4,
                        kv_prefix_digest: "sha256:s21-live-http2-kv".to_owned(),
                        disclosure_depth: DisclosureDepthProto::L3 as i32,
                        has_active_defeater: true,
                        quarantined_memory_count: 1,
                        sandbox_admitted: true,
                        cedar_handoff_valid: true,
                        detour_mode: DetourModeProto::BlockerActive as i32,
                        auto_archive_enabled: true,
                    })
                    .await
                    .is_err()
            );

            // Real HTTP/2 GetWorkbenchTabs: live Scheme VM cross-checks tabs fail-closed!
            let tabs1 = v1_client1
                .get_workbench_tabs(GetWorkbenchTabsRequest {})
                .await
                .unwrap()
                .into_inner();
            assert_eq!(tabs1.tabs.len(), 2);
            assert_eq!(
                tabs1.tabs[0].kind,
                WorkbenchTabKindProto::PinnedIndex as i32
            );
            assert_eq!(tabs1.tabs[1].id, "task-s19-mt");
            assert_eq!(tabs1.tabs[1].fencing_epoch, 2);
            assert_eq!(tabs1.tabs[1].status_label, "WaitingSteering");

            // Co-hosted UiWorkbenchService + one-shot ApprovalGateService on the EXACT SAME port!
            let mut ui_client1 = UiWorkbenchServiceClient::connect(ep1.clone())
                .await
                .unwrap();
            let wb1 = ui_client1
                .open_workbench(OpenWorkbenchRequest {
                    session_id: "s21-cohost".to_owned(),
                    client_target_kind: TargetKind::DesktopMacos as i32,
                    preferred_profile: None,
                })
                .await
                .unwrap()
                .into_inner()
                .workbench
                .unwrap();
            assert!(wb1.slots.iter().any(|s| {
                s.slot_id == "approval.gate"
                    && s.fallback_renderer == "host.gate"
                    && !s.allow_untrusted_plugin
            }));
            let mut gate_client1 = ApprovalGateServiceClient::connect(ep1).await.unwrap();
            let gate_claim = gate_client1
                .submit_graph_human_decision(SubmitGraphHumanDecisionRequest {
                    turn: None,
                    gate_id: "gate-s21-live".to_owned(),
                    decision: GraphHumanDecision::Approve as i32,
                    idempotency_key: "idem-s21-1".to_owned(),
                    note: None,
                })
                .await
                .unwrap()
                .into_inner()
                .receipt
                .unwrap();
            assert!(gate_claim.claimed);

            persist1.flush_and_stop().await.expect("flush s21 boot #1");
            srv1.abort();
            let _ = srv1.await;
            drop(plane1);
            drop(storage1);

            // Boot #7 Cold Restart -> fresh live HTTP/2 AppServer with live Scheme Oracle -> GetWorkbenchTabs!
            let storage2 = marlin_agent_storage::TursoAgentStorage::open_local(cfg)
                .await
                .expect("open s21 turso #2");
            let plane2 = TaskActorControlPlane::rehydrate_or_new(&storage2, &proj, &ptr)
                .await
                .expect("rehydrate s21 boot #2")
                .with_oracle(oracle_arc);
            let host2 = MyGoBridgeHost::new(
                marlin_agent_runtime::plugin::ReleaseTrust::new(BTreeMap::new()),
                |_meta| Ok(()),
            )
            .with_task_actors(plane2.clone());
            let app2 = AppServer::control_plane_only(|_meta| Ok(())).with_task_actors(plane2);
            let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr2 = listener2.local_addr().unwrap();
            let srv2 = tokio::spawn(async move {
                let _ = app2.serve_with_ui_on(host2, listener2).await;
            });
            let mut v1_client2 = V1AppServerClient::connect(format!("http://{addr2}"))
                .await
                .unwrap();
            let tabs2 = v1_client2
                .get_workbench_tabs(GetWorkbenchTabsRequest {})
                .await
                .unwrap()
                .into_inner();
            assert_eq!(tabs2, tabs1);
            srv2.abort();
            let _ = srv2.await;
        });
    });

    oracle_server.serve_until_closed(&live_oracle);
    mt_host_thread
        .join()
        .expect("multi-threaded host thread completed cleanly");

    // Verify fail-closed behavior once server half is dropped.
    let (closed_handle, closed_server) = graph_engine_oracle_channel(4);
    drop(closed_server);
    let closed_err = marlin_agent_graph::GraphEngineOracle::project_workbench_tabs(
        &closed_handle,
        None,
        &[],
        &[],
    )
    .expect_err("closed oracle channel must fail closed");
    assert!(closed_err.contains("closed"));
}
