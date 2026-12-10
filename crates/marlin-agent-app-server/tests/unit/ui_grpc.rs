// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use marlin_agent_app_server::ui_grpc::MyGoBridgeHost;
use tonic::metadata::{MetadataMap, MetadataValue};

fn meta_with_auth(value: &str) -> MetadataMap {
    let mut meta = MetadataMap::new();
    meta.insert(
        "authorization",
        MetadataValue::try_from(value).expect("valid ascii auth header"),
    );
    meta
}

#[test]
fn sm24_adv_l4_bearer_auth_rejects_blank_expected_and_enforces_exact_match() {
    // 1. Blank or whitespace-only expected_header MUST fail closed even when attacker sends matching empty/spaces header.
    let empty_meta = meta_with_auth("");
    assert!(
        MyGoBridgeHost::check_bearer_header(&empty_meta, Some("")).is_err(),
        "ADV-L4 AUTH BYPASS PROVEN: Some(\"\") accepted empty authorization header"
    );
    let spaces_meta = meta_with_auth("   ");
    assert!(
        MyGoBridgeHost::check_bearer_header(&spaces_meta, Some("   ")).is_err(),
        "ADV-L4 AUTH BYPASS PROVEN: Some(\"   \") accepted whitespace-only authorization header"
    );
    let missing_meta = MetadataMap::new();
    assert!(MyGoBridgeHost::check_bearer_header(&missing_meta, Some("")).is_err());

    // 2. Non-blank secret rejects prefix/truncated/mismatched tokens and admits exact match.
    let expected = "Bearer sm24-hostile-bridge-token-9f8e7d6c";
    assert!(
        MyGoBridgeHost::check_bearer_header(
            &meta_with_auth("Bearer sm24-hostile-bridge-token-9f8e7d6d"),
            Some(expected)
        )
        .is_err()
    );
    assert!(
        MyGoBridgeHost::check_bearer_header(
            &meta_with_auth("Bearer sm24-hostile-bridge-token"),
            Some(expected)
        )
        .is_err()
    );
    assert!(
        MyGoBridgeHost::check_bearer_header(&meta_with_auth(expected), Some(expected)).is_ok()
    );

    // 3. Explicit loopback dev mode (`None`) remains admitted.
    assert!(MyGoBridgeHost::check_bearer_header(&missing_meta, None).is_ok());
}

#[tokio::test]
async fn sm26_adv_l4_empty_bearer_prefix_and_estop_control_plane_confinement() {
    use marlin_agent_app_server::wire::marlin::{
        app::v1::{
            StartSessionTurnRequest, StreamTurnRequest, app_server_server::AppServer as AppServerRpc,
        },
        primitives::v1::TargetKind,
        device::v1::{
            RegisterDeviceNodeRequest, device_bridge_service_server::DeviceBridgeService,
        },
        plugin::v1::{
            SubmitScopedPanelActionRequest, plugin_service_server::PluginService,
        },
        ui::v1::{
            DispatchUiEventRequest, dispatch_ui_event_request,
            ui_workbench_service_server::UiWorkbenchService,
        },
    };
    use marlin_agent_kernel::{
        ExecutionCircuitBreaker, GovernanceAdmissionGate, ToolBudgetUnits,
    };
    use std::sync::Arc;
    use tonic::Request;

    // 1. ADV-L4 Empty-Bearer prefix exploit: `"Bearer "` and `"Bearer   "` MUST fail closed!
    let empty_bearer = meta_with_auth("Bearer ");
    assert!(
        MyGoBridgeHost::check_bearer_header(&empty_bearer, Some("Bearer ")).is_err(),
        "ADV-L4 EMPTY-BEARER BYPASS PROVEN: Some(\"Bearer \") admitted an empty Bearer credential!"
    );
    let spaces_bearer = meta_with_auth("Bearer   ");
    assert!(
        MyGoBridgeHost::check_bearer_header(&spaces_bearer, Some("Bearer   ")).is_err(),
        "ADV-L4 EMPTY-BEARER BYPASS PROVEN: Some(\"Bearer   \") admitted whitespace-only Bearer credential!"
    );
    assert!(
        MyGoBridgeHost::check_bearer_header(&meta_with_auth("Bearer"), Some("Bearer")).is_err(),
        "ADV-L4 EMPTY-BEARER BYPASS PROVEN: bare \"Bearer\" without credential was admitted!"
    );
    // Canonical entrypoint resolver refuses non-loopback without token & refuses explicit blank tokens everywhere.
    assert!(
        MyGoBridgeHost::resolve_bridge_auth_header("0.0.0.0:50051", Err(std::env::VarError::NotPresent)).is_err(),
        "SM26: non-loopback bind without MARLIN_BRIDGE_TOKEN must fail closed"
    );
    assert!(
        MyGoBridgeHost::resolve_bridge_auth_header("127.0.0.1:0", Ok(String::new())).is_err(),
        "SM26: explicit empty MARLIN_BRIDGE_TOKEN must fail closed"
    );
    assert!(
        MyGoBridgeHost::resolve_bridge_auth_header("127.0.0.1:0", Ok("   ".to_owned())).is_err(),
        "SM26: explicit whitespace MARLIN_BRIDGE_TOKEN must fail closed"
    );
    assert_eq!(
        MyGoBridgeHost::resolve_bridge_auth_header("127.0.0.1:0", Err(std::env::VarError::NotPresent))
            .expect("loopback dev mode"),
        None
    );
    assert_eq!(
        MyGoBridgeHost::resolve_bridge_auth_header("0.0.0.0:50051", Ok("tok-prod-99".to_owned()))
            .expect("non-loopback with token")
            .as_deref(),
        Some("Bearer tok-prod-99")
    );

    // 2. ADV-L4 Control-Plane RPC E-Stop bypass: trip Operator E-Stop on shared gate.
    let breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(64)));
    let gate = Arc::new(GovernanceAdmissionGate::new(breaker));
    gate.trip_operator_estop("operator", "SM26-ADV-L4 operator E-Stop")
        .expect("trip emergency stop");
    let host = MyGoBridgeHost::new_default_trust(|_| Ok(())).with_governance_gate(gate);

    // Mutating UI event MUST be denied with PermissionDenied while E-Stop is active.
    let ui_res = UiWorkbenchService::dispatch_ui_event(
        &host,
        Request::new(DispatchUiEventRequest {
            session_id: "sess-sm26".to_owned(),
            expected_generation: 0,
            event: Some(dispatch_ui_event_request::Event::RecordCommand(
                "model.select hostile".to_owned(),
            )),
        }),
    )
    .await;
    assert!(
        matches!(&ui_res, Err(st) if st.code() == tonic::Code::PermissionDenied),
        "ADV-L4 CONTROL-PLANE E-STOP BYPASS PROVEN: dispatch_ui_event succeeded under active E-Stop: {ui_res:?}"
    );

    // Untrusted WebView plugin scoped action MUST be denied with PermissionDenied under E-Stop.
    let action_res = PluginService::submit_scoped_panel_action(
        &host,
        Request::new(SubmitScopedPanelActionRequest {
            project_id: "default".to_owned(),
            session_id: "sess-sm26".to_owned(),
            plugin_id: "tao3k.panel".to_owned(),
            contribution_id: "main".to_owned(),
            activation_generation: 1,
            action_name: "run_tool".to_owned(),
            args_json: br#"{}"#.to_vec(),
            idempotency_key: "idem-sm26-1".to_owned(),
        }),
    )
    .await;
    assert!(
        matches!(&action_res, Err(st) if st.code() == tonic::Code::PermissionDenied),
        "ADV-L4 CONTROL-PLANE E-STOP BYPASS PROVEN: submit_scoped_panel_action bypassed active E-Stop: {action_res:?}"
    );

    // Device registration MUST be denied under E-Stop.
    let dev_res = DeviceBridgeService::register_device_node(
        &host,
        Request::new(RegisterDeviceNodeRequest {
            device_id: "dev-sm26".to_owned(),
            display_name: "SM26 Hostile Node".to_owned(),
            target_kind: TargetKind::DesktopMacos as i32,
            os_version: "macOS-15".to_owned(),
            app_version: "0.1.0".to_owned(),
            capabilities: Vec::new(),
        }),
    )
    .await;
    assert!(
        matches!(&dev_res, Err(st) if st.code() == tonic::Code::PermissionDenied),
        "ADV-L4 CONTROL-PLANE E-STOP BYPASS PROVEN: register_device_node bypassed active E-Stop: {dev_res:?}"
    );

    // Session turn & streaming turn MUST be denied under E-Stop.
    let turn_res = AppServerRpc::start_session_turn(
        &host,
        Request::new(StartSessionTurnRequest {
            session_id: "sess-sm26".to_owned(),
            after_turn: 0,
            user_text: "run hostile turn under E-Stop".to_owned(),
            submission_id: "sub-sm26-1".to_owned(),
            attachments: Vec::new(),
        }),
    )
    .await;
    assert!(
        matches!(&turn_res, Err(st) if st.code() == tonic::Code::PermissionDenied),
        "ADV-L4 CONTROL-PLANE E-STOP BYPASS PROVEN: start_session_turn bypassed active E-Stop: {turn_res:?}"
    );
    let stream_res = AppServerRpc::stream_turn(
        &host,
        Request::new(StreamTurnRequest {
            messages: Vec::new(),
        }),
    )
    .await;
    assert!(
        matches!(&stream_res, Err(st) if st.code() == tonic::Code::PermissionDenied),
        "ADV-L4 CONTROL-PLANE E-STOP BYPASS PROVEN: stream_turn bypassed active E-Stop!"
    );
}

#[tokio::test]
async fn watch_workbench_projects_live_task_actor_status_pill_on_transitions() {
    use marlin_agent_app_server::RegisterTaskActorRequest;
    use marlin_agent_app_server::wire::marlin::{
        primitives::v1::TargetKind,
        ui::v1::{
            OpenWorkbenchRequest, WatchWorkbenchRequest, ui_region,
            ui_workbench_service_server::UiWorkbenchService,
        },
    };
    use marlin_agent_runtime::{
        DispatchRequestId, ExecutionReceiptStatus, GraphDispatchOperation, GraphSubstrateTarget,
        MarlinDispatchEnvelope, MarlinExecutionReceipt, TaskActorId, TaskActorScopeMode,
    };
    use std::time::Duration;
    use tokio_stream::StreamExt;
    use tonic::Request;

    let host = MyGoBridgeHost::new_default_trust(|_| Ok(()));

    // 1. No TaskActors yet -> status regions remain empty.
    let open = UiWorkbenchService::open_workbench(
        &host,
        Request::new(OpenWorkbenchRequest {
            session_id: "default".to_owned(),
            client_target_kind: TargetKind::DesktopMacos as i32,
            preferred_profile: None,
        }),
    )
    .await
    .expect("open workbench")
    .into_inner()
    .workbench
    .expect("workbench snapshot");
    assert!(
        open.regions.is_empty(),
        "expected no task-actors pill when control plane is empty"
    );

    // 2. Subscribe to WatchWorkbench and open a live TaskActor -> stream emits `Tasks: 1 running`.
    let mut stream = UiWorkbenchService::watch_workbench(
        &host,
        Request::new(WatchWorkbenchRequest {
            session_id: "default".to_owned(),
            after_generation: open.generation,
        }),
    )
    .await
    .expect("watch workbench")
    .into_inner();

    let tid = TaskActorId::new("wb-pill-1").expect("valid task id");
    let cursor = host
        .task_actors()
        .register_actor(RegisterTaskActorRequest {
            task_id: tid.clone(),
            title: "Live status pill test".to_owned(),
            scope_mode: TaskActorScopeMode::Project,
        })
        .expect("register actor");
    host.task_actors()
        .admit_dispatch(MarlinDispatchEnvelope {
            request_id: DispatchRequestId::new("wb-pill-req-1").expect("valid req id"),
            task_id: tid.clone(),
            operation: GraphDispatchOperation::ExecuteFrontier,
            fencing_epoch: cursor.fencing_epoch,
            scope_mode: cursor.scope_mode,
            join_node_id: None,
            substrate_target: GraphSubstrateTarget::PureMemory,
        })
        .expect("admit dispatch");

    let running_update = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .expect("running update timeout")
        .expect("stream item")
        .expect("ok response")
        .workbench
        .expect("workbench snapshot");
    let running_pill = running_update
        .regions
        .iter()
        .find_map(|r| match &r.kind {
            Some(ui_region::Kind::Status(st)) => {
                st.items.iter().find(|it| it.id == "task-actors")
            }
            _ => None,
        })
        .expect("expected task-actors status item");
    assert_eq!(running_pill.label, "Tasks: 1 running");
    assert_eq!(running_pill.compact_label, "T:1");

    // 3. Settle TaskActor -> WatchWorkbench automatically emits `Tasks: 1 done`!
    let next_cursor = host
        .task_actors()
        .snapshot()
        .actors
        .get(&tid)
        .expect("find running actor")
        .cursor
        .clone();
    host.task_actors()
        .reconcile_receipt(&MarlinExecutionReceipt {
            request_id: DispatchRequestId::new("wb-pill-req-2").expect("valid req id"),
            task_id: tid,
            fencing_epoch: next_cursor.fencing_epoch,
            status: ExecutionReceiptStatus::Settled,
        })
        .expect("reconcile settled");

    let settled_update = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .expect("settled update timeout")
        .expect("stream item")
        .expect("ok response")
        .workbench
        .expect("workbench snapshot");
    let settled_pill = settled_update
        .regions
        .iter()
        .find_map(|r| match &r.kind {
            Some(ui_region::Kind::Status(st)) => {
                st.items.iter().find(|it| it.id == "task-actors")
            }
            _ => None,
        })
        .expect("expected settled task-actors status item");
    assert_eq!(settled_pill.label, "Tasks: 1 done");
}

#[tokio::test]
async fn quint_refinement_session_isolation_fail_closed_events_and_atomic_record_command() {
    use marlin_agent_app_server::mygo_host::{BridgeCommandOutcome, PackageBridge};
    use marlin_agent_app_server::wire::marlin::{
        primitives::v1::{DenialCode, TargetKind},
        projection::v1::GraphRecordView,
        ui::v1::{
            DispatchUiEventRequest, OpenWorkbenchRequest, UiSimpleEventKind,
            dispatch_ui_event_request, ui_workbench_service_server::UiWorkbenchService,
        },
    };
    use std::sync::Arc;
    use tonic::Request;

    struct FailingBridge;
    #[tonic::async_trait]
    impl PackageBridge for FailingBridge {
        fn namespace(&self) -> &str {
            "failpkg"
        }
        fn owner_id(&self) -> &str {
            "marlin.failpkg"
        }
        async fn query(&self, _: &str, _: Option<&str>, _: &str) -> Result<Vec<GraphRecordView>, String> {
            Ok(Vec::new())
        }
        async fn execute_command(&self, _: &str) -> Result<Option<BridgeCommandOutcome>, String> {
            Ok(Some(BridgeCommandOutcome {
                ok: false,
                summary: "refused by failpkg".to_owned(),
                owner_id: "marlin.failpkg".to_owned(),
                trajectory: None,
            }))
        }
    }

    let host = MyGoBridgeHost::new_default_trust(|_| Ok(()))
        .with_package_bridge(Arc::new(FailingBridge));

    let s1 = UiWorkbenchService::open_workbench(
        &host,
        Request::new(OpenWorkbenchRequest {
            session_id: "s1".to_owned(),
            client_target_kind: TargetKind::DesktopMacos as i32,
            preferred_profile: None,
        }),
    )
    .await
    .unwrap()
    .into_inner()
    .workbench
    .unwrap();
    let s2 = UiWorkbenchService::open_workbench(
        &host,
        Request::new(OpenWorkbenchRequest {
            session_id: "s2".to_owned(),
            client_target_kind: TargetKind::DesktopMacos as i32,
            preferred_profile: None,
        }),
    )
    .await
    .unwrap()
    .into_inner()
    .workbench
    .unwrap();
    assert_eq!(s1.generation, 1);
    assert_eq!(s2.generation, 1);

    // 1. Mutating s1 profile must NOT mutate s2 profile or generation.
    let switched = UiWorkbenchService::dispatch_ui_event(
        &host,
        Request::new(DispatchUiEventRequest {
            session_id: "s1".to_owned(),
            expected_generation: 1,
            event: Some(dispatch_ui_event_request::Event::SelectProfile(
                "ios-personal".to_owned(),
            )),
        }),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(switched.admitted);
    assert_eq!(switched.next_workbench.unwrap().generation, 2);

    let s2_after = UiWorkbenchService::open_workbench(
        &host,
        Request::new(OpenWorkbenchRequest {
            session_id: "s2".to_owned(),
            client_target_kind: TargetKind::DesktopMacos as i32,
            preferred_profile: None,
        }),
    )
    .await
    .unwrap()
    .into_inner()
    .workbench
    .unwrap();
    assert_eq!(s2_after.profile_name, "desktop-dev");
    assert_eq!(s2_after.generation, 1);

    // 2. Unknown profile and missing event must fail closed without mutating generation.
    let bad_prof = UiWorkbenchService::dispatch_ui_event(
        &host,
        Request::new(DispatchUiEventRequest {
            session_id: "s1".to_owned(),
            expected_generation: 2,
            event: Some(dispatch_ui_event_request::Event::SelectProfile(
                "evil-profile".to_owned(),
            )),
        }),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(!bad_prof.admitted);
    assert_eq!(bad_prof.denial.unwrap().code, DenialCode::NotFound as i32);

    let empty_ev = UiWorkbenchService::dispatch_ui_event(
        &host,
        Request::new(DispatchUiEventRequest {
            session_id: "s1".to_owned(),
            expected_generation: 2,
            event: None,
        }),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(!empty_ev.admitted);
    assert_eq!(
        empty_ev.denial.unwrap().code,
        DenialCode::InvalidDeclaration as i32
    );

    // 3. Simple(Dismiss) must NOT fabricate SubmitDraft intent.
    let dismiss = UiWorkbenchService::dispatch_ui_event(
        &host,
        Request::new(DispatchUiEventRequest {
            session_id: "s1".to_owned(),
            expected_generation: 2,
            event: Some(dispatch_ui_event_request::Event::Simple(
                UiSimpleEventKind::Dismiss as i32,
            )),
        }),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(dismiss.admitted);
    assert!(dismiss.intent.is_none());
    assert_eq!(dismiss.next_workbench.unwrap().generation, 3);

    // 4. Failed bridge RecordCommand MUST NOT bump generation (atomic transition).
    let failed_cmd = UiWorkbenchService::dispatch_ui_event(
        &host,
        Request::new(DispatchUiEventRequest {
            session_id: "s1".to_owned(),
            expected_generation: 3,
            event: Some(dispatch_ui_event_request::Event::RecordCommand(
                "failpkg.mutate".to_owned(),
            )),
        }),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(!failed_cmd.admitted);

    // Verify generation is STILL 3 by fencing on expected_generation = 3.
    let still_gen_3 = UiWorkbenchService::dispatch_ui_event(
        &host,
        Request::new(DispatchUiEventRequest {
            session_id: "s1".to_owned(),
            expected_generation: 3,
            event: Some(dispatch_ui_event_request::Event::SelectFocus(
                "transcript".to_owned(),
            )),
        }),
    )
    .await
    .unwrap()
    .into_inner();
    assert!(still_gen_3.admitted);
    assert_eq!(still_gen_3.next_workbench.unwrap().generation, 4);
}

#[tokio::test]
async fn quint_refinement_gate_kind_expiration_idempotency_and_session_filtering() {
    use marlin_agent_app_server::wire::marlin::{
        app::v1::SessionTurnRef,
        gate::v1::{
            GateKind, GraphHumanDecision, ListPendingGatesRequest, PendingGate,
            SubmitGraphHumanDecisionRequest, SubmitToolReviewDecisionRequest, ToolReviewDecision,
            approval_gate_service_server::ApprovalGateService,
        },
        primitives::v1::DenialCode,
    };
    use tonic::Request;

    let host = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    host.enqueue_pending_gate(PendingGate {
        gate_id: "g-graph".to_owned(),
        kind: GateKind::GraphHumanGate as i32,
        turn: Some(SessionTurnRef {
            session_id: "s1".to_owned(),
            ordinal: 1,
        }),
        call_id: None,
        tool_or_node_name: "review_patch".to_owned(),
        prompt: "Approve patch?".to_owned(),
        details_heading: "Graph Gate".to_owned(),
        choices: Vec::new(),
        card: None,
        created_at_unix_ms: 1,
        expires_at_unix_ms: None,
    });
    host.enqueue_pending_gate(PendingGate {
        gate_id: "g-expired".to_owned(),
        kind: GateKind::ModelToolReview as i32,
        turn: Some(SessionTurnRef {
            session_id: "s2".to_owned(),
            ordinal: 1,
        }),
        call_id: Some("c-exp".to_owned()),
        tool_or_node_name: "shell.exec".to_owned(),
        prompt: "Expired?".to_owned(),
        details_heading: "Tool Gate".to_owned(),
        choices: Vec::new(),
        card: None,
        created_at_unix_ms: 1,
        expires_at_unix_ms: Some(1),
    });

    // 1. Session filtering returns only non-expired gates belonging to s1.
    let s1_gates = ApprovalGateService::list_pending_gates(
        &host,
        Request::new(ListPendingGatesRequest {
            session_id: Some("s1".to_owned()),
        }),
    )
    .await
    .unwrap()
    .into_inner()
    .gates;
    assert_eq!(s1_gates.len(), 1);
    assert_eq!(s1_gates[0].gate_id, "g-graph");

    // 2. Wrong RPC kind fails closed WITHOUT consuming the pending gate.
    let wrong_kind = ApprovalGateService::submit_tool_review_decision(
        &host,
        Request::new(SubmitToolReviewDecisionRequest {
            turn: None,
            gate_id: "g-graph".to_owned(),
            call_id: String::new(),
            decision: ToolReviewDecision::ApproveOnce as i32,
            idempotency_key: "k-wrong".to_owned(),
            rationale: None,
        }),
    )
    .await
    .unwrap()
    .into_inner()
    .receipt
    .unwrap();
    assert!(!wrong_kind.claimed);
    assert_eq!(
        wrong_kind.denial.unwrap().code,
        DenialCode::InvalidDeclaration as i32
    );

    // 3. Unspecified graph decision fails closed WITHOUT consuming gate.
    let unspec = ApprovalGateService::submit_graph_human_decision(
        &host,
        Request::new(SubmitGraphHumanDecisionRequest {
            turn: None,
            gate_id: "g-graph".to_owned(),
            decision: GraphHumanDecision::Unspecified as i32,
            note: None,
            idempotency_key: "k-unspec".to_owned(),
        }),
    )
    .await
    .unwrap()
    .into_inner()
    .receipt
    .unwrap();
    assert!(!unspec.claimed);

    // 4. Valid claim succeeds once, exact idempotent retry returns original receipt, different key fails.
    let claimed = ApprovalGateService::submit_graph_human_decision(
        &host,
        Request::new(SubmitGraphHumanDecisionRequest {
            turn: None,
            gate_id: "g-graph".to_owned(),
            decision: GraphHumanDecision::Approve as i32,
            note: Some("ok".to_owned()),
            idempotency_key: "k-same".to_owned(),
        }),
    )
    .await
    .unwrap()
    .into_inner()
    .receipt
    .unwrap();
    assert!(claimed.claimed);
    let rref = claimed.receipt.clone().unwrap();
    assert_eq!(rref.digest_sha256.len(), 32);

    let idem_retry = ApprovalGateService::submit_graph_human_decision(
        &host,
        Request::new(SubmitGraphHumanDecisionRequest {
            turn: None,
            gate_id: "g-graph".to_owned(),
            decision: GraphHumanDecision::Approve as i32,
            note: Some("ok".to_owned()),
            idempotency_key: "k-same".to_owned(),
        }),
    )
    .await
    .unwrap()
    .into_inner()
    .receipt
    .unwrap();
    assert!(idem_retry.claimed);
    assert_eq!(idem_retry.receipt.unwrap().receipt_id, rref.receipt_id);

    let conflict = ApprovalGateService::submit_graph_human_decision(
        &host,
        Request::new(SubmitGraphHumanDecisionRequest {
            turn: None,
            gate_id: "g-graph".to_owned(),
            decision: GraphHumanDecision::Reject as i32,
            note: None,
            idempotency_key: "k-other".to_owned(),
        }),
    )
    .await
    .unwrap()
    .into_inner()
    .receipt
    .unwrap();
    assert!(!conflict.claimed);
    assert_eq!(conflict.denial.unwrap().code, DenialCode::StaleOrdinal as i32);

    // 5. Expired gate fails closed with StaleOrdinal.
    let expired = ApprovalGateService::submit_tool_review_decision(
        &host,
        Request::new(SubmitToolReviewDecisionRequest {
            turn: None,
            gate_id: "g-expired".to_owned(),
            call_id: "c-exp".to_owned(),
            decision: ToolReviewDecision::ApproveOnce as i32,
            idempotency_key: "k-exp".to_owned(),
            rationale: None,
        }),
    )
    .await
    .unwrap()
    .into_inner()
    .receipt
    .unwrap();
    assert!(!expired.claimed);
    assert_eq!(expired.denial.unwrap().code, DenialCode::StaleOrdinal as i32);
}

#[tokio::test]
async fn quint_refinement_device_routing_isolation_and_sha256_artifact_digest() {
    use marlin_agent_app_server::ui_grpc::DeviceId;
    use marlin_agent_app_server::wire::marlin::{
        device::v1::{
            DeviceCapabilityDescriptor, DeviceInvocationRequest, DeviceInvocationResult,
            OpenDeviceChannelRequest, RegisterDeviceNodeRequest, UploadArtifactRequest,
            device_bridge_service_client::DeviceBridgeServiceClient,
            device_bridge_service_server::DeviceBridgeService, open_device_channel_request,
        },
        primitives::v1::TargetKind,
    };
    use sha2::{Digest, Sha256};
    use tokio::net::TcpListener;
    use tokio_stream::{StreamExt, wrappers::TcpListenerStream};
    use tonic::{Code, Request, transport::Server};

    let host = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    let reg_a = DeviceBridgeService::register_device_node(
        &host,
        Request::new(RegisterDeviceNodeRequest {
            device_id: "dev-a".to_owned(),
            target_kind: TargetKind::MobileIos as i32,
            display_name: "iPhone".to_owned(),
            os_version: "18.0".to_owned(),
            app_version: "0.1.0".to_owned(),
            capabilities: vec![DeviceCapabilityDescriptor {
                capability_id: "device.ios.notify".to_owned(),
                protocol_family: "device.ios.notifications".to_owned(),
                permission: 1,
                input_schema_id: "notify.in.v1".to_owned(),
                output_schema_id: "notify.out.v1".to_owned(),
                read_only: false,
            }],
        }),
    )
    .await
    .unwrap()
    .into_inner();
    let reg_b = DeviceBridgeService::register_device_node(
        &host,
        Request::new(RegisterDeviceNodeRequest {
            device_id: "dev-b".to_owned(),
            target_kind: TargetKind::DesktopMacos as i32,
            display_name: "MacBook".to_owned(),
            os_version: "15.0".to_owned(),
            app_version: "0.1.0".to_owned(),
            capabilities: vec![DeviceCapabilityDescriptor {
                capability_id: "device.desktop.clipboard".to_owned(),
                protocol_family: "device.desktop.clipboard".to_owned(),
                permission: 1,
                input_schema_id: "clip.in.v1".to_owned(),
                output_schema_id: "clip.out.v1".to_owned(),
                read_only: false,
            }],
        }),
    )
    .await
    .unwrap()
    .into_inner();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let host_for_srv = host.clone();
    let server = tokio::spawn(async move {
        Server::builder()
            .add_service(host_for_srv.device_service())
            .serve_with_incoming(TcpListenerStream::new(listener))
            .await
            .unwrap();
    });

    let mut client = DeviceBridgeServiceClient::connect(format!("http://{addr}"))
        .await
        .unwrap();

    // 1. ArtifactRef.sha256 MUST equal cryptographic SHA-256 of payload.
    let payload = b"marlin-phase4-sha256-proof".to_vec();
    let expected_sha256 = Sha256::digest(&payload).to_vec();
    let uploaded = client
        .upload_artifact(tokio_stream::iter(vec![UploadArtifactRequest {
            mime_type: "text/plain".to_owned(),
            offset: 0,
            data: payload,
            eof: true,
        }]))
        .await
        .unwrap()
        .into_inner()
        .artifact
        .unwrap();
    assert_eq!(uploaded.sha256, expected_sha256);

    // 2. Dispatch invocation strictly to dev-a; dev-b attempting to submit result fails closed!
    host.dispatch_device_invocation_to(
        &DeviceId::new("dev-a"),
        DeviceInvocationRequest {
            invocation_id: "inv-only-a".to_owned(),
            session_id: "s1".to_owned(),
            capability_id: "device.ios.notify".to_owned(),
            gate_receipt: None,
            args_json: b"{}".to_vec(),
            timeout_ms: 1000,
        },
    );

    let mut forged_req = Request::new(tokio_stream::iter(vec![OpenDeviceChannelRequest {
        frame: Some(open_device_channel_request::Frame::InvocationResult(
            DeviceInvocationResult {
                invocation_id: "inv-only-a".to_owned(),
                ok: true,
                result_json: b"{}".to_vec(),
                artifacts: Vec::new(),
                denial: None,
            },
        )),
    }]));
    forged_req
        .metadata_mut()
        .insert("x-marlin-device-lease", reg_b.lease_id.parse().unwrap());
    let mut forged_stream = client
        .open_device_channel(forged_req)
        .await
        .unwrap()
        .into_inner();
    let err = forged_stream.next().await.unwrap().unwrap_err();
    assert_eq!(err.code(), Code::PermissionDenied);

    // 3. Owning dev-a submitting result succeeds.
    let mut valid_req = Request::new(tokio_stream::iter(vec![OpenDeviceChannelRequest {
        frame: Some(open_device_channel_request::Frame::InvocationResult(
            DeviceInvocationResult {
                invocation_id: "inv-only-a".to_owned(),
                ok: true,
                result_json: br#"{"delivered":true}"#.to_vec(),
                artifacts: Vec::new(),
                denial: None,
            },
        )),
    }]));
    valid_req
        .metadata_mut()
        .insert("x-marlin-device-lease", reg_a.lease_id.parse().unwrap());
    let mut valid_stream = client
        .open_device_channel(valid_req)
        .await
        .unwrap()
        .into_inner();
    while let Some(item) = valid_stream.next().await {
        item.expect("valid owning device result must succeed");
    }
    assert!(
        host.device_result(&marlin_agent_app_server::ui_grpc::DeviceInvocationId::new("inv-only-a"))
            .is_some()
    );

    server.abort();
}
