// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::{sync::atomic::Ordering, time::Duration};

use marlin_agent_app_server::{
    v1::{
        GetWorkbenchTabsRequest, WatchWorkbenchTabsRequest, WorkbenchTabKindProto,
        app_server_client::AppServerClient as V1AppServerClient,
    },
    wire::marlin::{
        projection::v1::{
            QueryProjectGraphRequest, SecretVisibility, WatchGraphTrajectoryRequest,
            projection_query_service_client::ProjectionQueryServiceClient,
        },
        ui::v1::{
            DispatchUiEventRequest, dispatch_ui_event_request,
            ui_workbench_service_client::UiWorkbenchServiceClient,
        },
    },
};

use super::harness::{
    spawn_mock_openai_http_server, spawn_scheme_host_with_http_llm, stop_scheme_host,
};

#[tokio::test]
async fn marlin_scheme_host_real_http_openai_llm_and_dispatch_ui_event_survive_os_restart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("scheme-host-http-llm-s28.db");
    let cp_key = "cas:fleet:scheme-host-http-s28";

    let (llm_url, llm_calls, llm_srv) = spawn_mock_openai_http_server(
        "sk-marlin-s28-test".to_owned(),
        "marlin-s28-test-model".to_owned(),
        "http-openai-s28-verified-output".to_owned(),
    )
    .await;

    // -------------------------------------------------------------------------
    // OS Process Boot #1: Real HTTP/1.1 OpenAI POST /v1/chat/completions ->
    // Turso CAS checkpoint -> DispatchUiEvent(RecordCommand) -> live HTTP/2
    // WatchWorkbenchTabs push (reopen sibling) -> SIGTERM
    // -------------------------------------------------------------------------
    let (child1, ep1, boot1, mut lines1) = spawn_scheme_host_with_http_llm(
        "gate-http-s28-1",
        &db_path,
        cp_key,
        &llm_url,
        "marlin-s28-test-model",
        "sk-marlin-s28-test",
    )
    .await;
    assert!(
        boot1.contains("mode=cold")
            && boot1.contains("active=1")
            && boot1.contains("archived=1")
            && boot1.contains("defeaters=1"),
        "unexpected cold boot line: {boot1}"
    );
    assert_eq!(
        llm_calls.load(Ordering::SeqCst),
        1,
        "cold boot must execute exactly 1 real HTTP OpenAI completion on CasMiss"
    );

    let mut watch_client = V1AppServerClient::connect(ep1.clone()).await.unwrap();
    let mut tab_stream = watch_client
        .watch_workbench_tabs(WatchWorkbenchTabsRequest {})
        .await
        .unwrap()
        .into_inner();
    let init_tabs = tokio::time::timeout(Duration::from_secs(5), tab_stream.message())
        .await
        .expect("initial watch timeout")
        .unwrap()
        .expect("initial tabs");
    assert_eq!(init_tabs.tabs.len(), 3);
    assert_eq!(
        init_tabs.tabs[2].kind,
        WorkbenchTabKindProto::ReadOnlyPeek as i32
    );

    let mut proj = ProjectionQueryServiceClient::connect(ep1.clone())
        .await
        .unwrap();
    // Security negative control: UI clients cannot elevate SecretVisibility::Allowed!
    assert!(
        proj.query_project_graph(QueryProjectGraphRequest {
            project_id: "default".to_owned(),
            session_id: None,
            surfaces: Vec::new(),
            secret_visibility: SecretVisibility::Allowed as i32,
            query: String::new(),
            page: None,
        })
        .await
        .is_err()
    );
    // Live read-only non-authorizing FleetAuditCapsule projection on cold boot!
    let cold_graph = proj
        .query_project_graph(QueryProjectGraphRequest {
            project_id: "default".to_owned(),
            session_id: None,
            surfaces: Vec::new(),
            secret_visibility: SecretVisibility::Denied as i32,
            query: String::new(),
            page: None,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(cold_graph.records.len(), 1);
    let cold_rec = &cold_graph.records[0];
    assert_eq!(cold_rec.kind, "scheme.fleet.audit_capsule");
    assert_eq!(
        cold_rec
            .facets
            .get("active_actor_count")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(
        cold_rec
            .facets
            .get("archived_actor_count")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(
        cold_rec
            .facets
            .get("total_active_defeaters")
            .map(String::as_str),
        Some("1")
    );
    assert_eq!(
        cold_rec
            .facets
            .get("favored_path_collapsed")
            .map(String::as_str),
        Some("false")
    );
    assert_eq!(
        cold_rec
            .facets
            .get("authenticates_evidence")
            .map(String::as_str),
        Some("false")
    );
    assert_eq!(
        cold_rec.facets.get("authorizes_effect").map(String::as_str),
        Some("false")
    );

    let mut traj_client = ProjectionQueryServiceClient::connect(ep1.clone())
        .await
        .unwrap();
    let mut traj_stream = traj_client
        .watch_graph_trajectory(WatchGraphTrajectoryRequest {
            session_id: "s29-traj".to_owned(),
            run_id: None,
            after_event_id: None,
        })
        .await
        .unwrap()
        .into_inner();
    let boot_traj = tokio::time::timeout(Duration::from_secs(5), traj_stream.message())
        .await
        .expect("initial trajectory timeout")
        .unwrap()
        .expect("initial boot trajectory event")
        .event
        .unwrap();
    assert_eq!(boot_traj.node_id, "fleet_boot_cold");

    let mut ui = UiWorkbenchServiceClient::connect(ep1.clone())
        .await
        .unwrap();

    // 1. Security negative control: UI command MUST NOT bypass one-shot ApprovalGateService!
    let _ = ui
        .dispatch_ui_event(DispatchUiEventRequest {
            session_id: "s28-ui".to_owned(),
            expected_generation: 0,
            event: Some(dispatch_ui_event_request::Event::RecordCommand(
                "scheme:task-human-approve def-turso-01".to_owned(),
            )),
        })
        .await
        .unwrap();

    // 2. Dispatch declarative `task-drill-l3` via gRPC DispatchUiEvent -> Scheme Fleet.
    let _ = ui
        .dispatch_ui_event(DispatchUiEventRequest {
            session_id: "s28-ui".to_owned(),
            expected_generation: 0,
            event: Some(dispatch_ui_event_request::Event::RecordCommand(
                "scheme:task-drill-l3".to_owned(),
            )),
        })
        .await
        .unwrap();
    let l3_line = tokio::time::timeout(Duration::from_secs(10), lines1.next_line())
        .await
        .expect("drill-l3 timeout")
        .expect("read drill-l3")
        .expect("stdout closed before drill-l3");
    assert!(
        l3_line.contains("FLEET_UI_ACTION action=task-drill-l3")
            && l3_line.contains("disclosure=L3")
            && l3_line.contains("defeaters=1"),
        "task-human-approve via UI must have been blocked (defeaters still 1); got: {l3_line}"
    );

    // 3. Dispatch `task-propose-branch` + `task-reopen fleet-host-sib` via gRPC DispatchUiEvent.
    let _ = ui
        .dispatch_ui_event(DispatchUiEventRequest {
            session_id: "s28-ui".to_owned(),
            expected_generation: 0,
            event: Some(dispatch_ui_event_request::Event::RecordCommand(
                "scheme:task-propose-branch B-s28:Verify HTTP LLM evidence".to_owned(),
            )),
        })
        .await
        .unwrap();
    let branch_line = tokio::time::timeout(Duration::from_secs(10), lines1.next_line())
        .await
        .expect("propose-branch timeout")
        .expect("read propose-branch")
        .expect("stdout closed before propose-branch");
    assert!(
        branch_line.contains("FLEET_UI_ACTION action=task-propose-branch")
            && branch_line.contains("active=1")
            && branch_line.contains("defeaters=1"),
        "unexpected propose-branch line: {branch_line}"
    );

    let _ = ui
        .dispatch_ui_event(DispatchUiEventRequest {
            session_id: "s28-ui".to_owned(),
            expected_generation: 0,
            event: Some(dispatch_ui_event_request::Event::RecordCommand(
                "scheme:task-reopen fleet-host-sib".to_owned(),
            )),
        })
        .await
        .unwrap();
    let reopen_line = tokio::time::timeout(Duration::from_secs(10), lines1.next_line())
        .await
        .expect("reopen timeout")
        .expect("read reopen")
        .expect("stdout closed before reopen");
    assert!(
        reopen_line.contains("FLEET_UI_ACTION action=task-reopen")
            && reopen_line.contains("active=2")
            && reopen_line.contains("archived=0")
            && reopen_line.contains("defeaters=1"),
        "unexpected reopen line: {reopen_line}"
    );

    // WatchWorkbenchTabs must immediately push `fleet-host-sib` promoted from ReadOnlyPeek -> ActiveTask!
    let mut saw_reopened_active = false;
    for _ in 0..8 {
        if let Some(ev) = tokio::time::timeout(Duration::from_secs(5), tab_stream.message())
            .await
            .expect("watch reopen timeout")
            .unwrap()
            && ev.tabs.iter().any(|t| {
                t.id == "fleet-host-sib" && t.kind == WorkbenchTabKindProto::ActiveTask as i32
            })
        {
            saw_reopened_active = true;
            break;
        }
    }
    assert!(
        saw_reopened_active,
        "WatchWorkbenchTabs must live-push fleet-host-sib as ActiveTask after task-reopen"
    );

    // Live WatchGraphTrajectory must stream the `task-reopen` Scheme Fleet transition!
    let mut saw_reopen_traj = false;
    for _ in 0..8 {
        if let Some(msg) = tokio::time::timeout(Duration::from_secs(5), traj_stream.message())
            .await
            .expect("trajectory reopen timeout")
            .unwrap()
            && let Some(ev) = msg.event
            && ev.node_id == "fleet_ui_action:task-reopen"
            && ev.metadata.get("active_actor_count").map(String::as_str) == Some("2")
            && ev.metadata.get("authorizes_effect").map(String::as_str) == Some("false")
        {
            saw_reopen_traj = true;
            break;
        }
    }
    assert!(
        saw_reopen_traj,
        "WatchGraphTrajectory must stream live fleet_ui_action:task-reopen event"
    );

    // QueryProjectGraph must immediately reflect the reopened sibling (active=2, archived=0, L3)!
    let live_graph = proj
        .query_project_graph(QueryProjectGraphRequest {
            project_id: "default".to_owned(),
            session_id: None,
            surfaces: Vec::new(),
            secret_visibility: SecretVisibility::Denied as i32,
            query: String::new(),
            page: None,
        })
        .await
        .unwrap()
        .into_inner();
    let live_rec = &live_graph.records[0];
    assert_eq!(
        live_rec
            .facets
            .get("active_actor_count")
            .map(String::as_str),
        Some("2")
    );
    assert_eq!(
        live_rec
            .facets
            .get("archived_actor_count")
            .map(String::as_str),
        Some("0")
    );
    assert_eq!(
        live_rec.facets.get("disclosure_level").map(String::as_str),
        Some("L3")
    );
    assert_eq!(
        live_rec.facets.get("authorizes_effect").map(String::as_str),
        Some("false")
    );

    drop(traj_stream);
    drop(traj_client);
    drop(proj);
    drop(tab_stream);
    drop(watch_client);
    drop(ui);
    stop_scheme_host(child1).await;

    // -------------------------------------------------------------------------
    // OS Process Boot #2: Brand-new OS Process restores `active=2 archived=0`
    // from disk Turso CAS with ZERO extra HTTP LLM calls and exposes the restored
    // FleetAuditCapsule via live HTTP/2 ProjectionQueryService!
    // -------------------------------------------------------------------------
    let (child2, ep2, boot2, _lines2) = spawn_scheme_host_with_http_llm(
        "gate-http-s28-2",
        &db_path,
        cp_key,
        &llm_url,
        "marlin-s28-test-model",
        "sk-marlin-s28-test",
    )
    .await;
    assert!(
        boot2.contains("mode=restored")
            && boot2.contains("active=2")
            && boot2.contains("archived=0")
            && boot2.contains("defeaters=1"),
        "restored boot must preserve reopened sibling active=2 archived=0; got: {boot2}"
    );
    assert_eq!(
        llm_calls.load(Ordering::SeqCst),
        1,
        "warm CAS restore must invoke ZERO additional HTTP LLM completions"
    );

    let mut v2 = V1AppServerClient::connect(ep2.clone()).await.unwrap();
    let tabs2 = v2
        .get_workbench_tabs(GetWorkbenchTabsRequest {})
        .await
        .unwrap()
        .into_inner();
    assert_eq!(tabs2.tabs.len(), 3);
    assert!(tabs2.tabs.iter().any(|t| {
        t.id == "fleet-host-parent" && t.kind == WorkbenchTabKindProto::ActiveTask as i32
    }));
    assert!(tabs2.tabs.iter().any(|t| {
        t.id == "fleet-host-sib" && t.kind == WorkbenchTabKindProto::ActiveTask as i32
    }));

    let mut proj2 = ProjectionQueryServiceClient::connect(ep2).await.unwrap();
    let restored_graph = proj2
        .query_project_graph(QueryProjectGraphRequest {
            project_id: "default".to_owned(),
            session_id: None,
            surfaces: Vec::new(),
            secret_visibility: SecretVisibility::Denied as i32,
            query: String::new(),
            page: None,
        })
        .await
        .unwrap()
        .into_inner();
    let r2 = &restored_graph.records[0];
    assert_eq!(r2.kind, "scheme.fleet.audit_capsule");
    assert_eq!(
        r2.facets.get("active_actor_count").map(String::as_str),
        Some("2")
    );
    assert_eq!(
        r2.facets.get("archived_actor_count").map(String::as_str),
        Some("0")
    );
    assert_eq!(
        r2.facets.get("authorizes_effect").map(String::as_str),
        Some("false")
    );

    drop(proj2);
    drop(v2);
    stop_scheme_host(child2).await;
    llm_srv.abort();
}

