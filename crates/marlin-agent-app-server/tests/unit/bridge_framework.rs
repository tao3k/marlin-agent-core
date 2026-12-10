// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `marlin_agent_app_server::mygo_host::bridge_framework`.

use std::{
    collections::HashMap,
    fs,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use marlin_agent_app_server::{
    TaskActorControlPlane,
    mygo_host::bridge_framework::{
        BridgeCommandOutcome, BridgeRegistry, PackageBridge, SchemeBridgeBackend,
        SchemeCommandResult, SwrCache,
    },
    wire::marlin::projection::v1::{GraphRecordView, GraphVisibleSurface},
};
use marlin_agent_runtime::{
    DispatchRequestId, ExecutionReceiptStatus, MarlinExecutionReceipt, TaskActorId, TaskActorStatus,
};

struct EchoPackageBridge {
    cache: SwrCache<String, String>,
    loads: Arc<AtomicUsize>,
}

impl EchoPackageBridge {
    fn new() -> Self {
        Self {
            cache: SwrCache::new(Duration::from_secs(30)),
            loads: Arc::new(AtomicUsize::new(0)),
        }
    }
}

#[tonic::async_trait]
impl PackageBridge for EchoPackageBridge {
    fn namespace(&self) -> &str {
        "demo"
    }

    fn owner_id(&self) -> &str {
        "marlin.demo"
    }

    async fn query(
        &self,
        verb: &str,
        arg: Option<&str>,
        _raw_query: &str,
    ) -> Result<Vec<GraphRecordView>, String> {
        let key = format!("{verb}@{}", arg.unwrap_or(""));
        let force = verb.ends_with('!');
        let calls = Arc::clone(&self.loads);
        let bg_calls = Arc::clone(&self.loads);
        let val = self
            .cache
            .get_or_load(
                key.clone(),
                force,
                || async move {
                    let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                    Ok(format!("v{n}"))
                },
                move |_| async move {
                    let n = bg_calls.fetch_add(1, Ordering::SeqCst) + 1;
                    Ok(format!("v{n}"))
                },
            )
            .await?;
        Ok(vec![GraphRecordView {
            record_id: format!("demo:{key}"),
            surface: GraphVisibleSurface::Workspace as i32,
            kind: "demo.item".to_owned(),
            title: val,
            summary: arg.unwrap_or("").to_owned(),
            source_path: None,
            start_line: None,
            end_line: None,
            facets: HashMap::new(),
        }])
    }

    async fn execute_command(
        &self,
        raw_command: &str,
    ) -> Result<Option<BridgeCommandOutcome>, String> {
        if raw_command == "demo.ping" {
            return Ok(Some(BridgeCommandOutcome {
                ok: true,
                summary: "pong".to_owned(),
                owner_id: self.owner_id().to_owned(),
                trajectory: None,
            }));
        }
        Ok(None)
    }
}

#[tokio::test]
async fn unified_registry_routes_queries_commands_and_swr_cache() {
    let reg = BridgeRegistry::new();
    let demo = Arc::new(EchoPackageBridge::new());
    reg.register(demo.clone());
    assert_eq!(reg.namespaces(), vec!["demo".to_owned()]);

    let r1 = reg
        .dispatch_query("demo:status@/repo")
        .await
        .expect("handled")
        .expect("ok");
    assert_eq!(r1[0].title, "v1");

    let r2 = reg
        .dispatch_query("demo:status@/repo")
        .await
        .expect("handled")
        .expect("ok");
    assert_eq!(r2[0].title, "v1");
    assert_eq!(demo.cache.metrics().cache_hits, 1);

    let out = reg
        .dispatch_command("demo.ping")
        .await
        .expect("ok")
        .expect("handled");
    assert!(out.ok);
    assert_eq!(out.summary, "pong");
    assert_eq!(out.owner_id, "marlin.demo");

    assert!(reg.dispatch_query("unknown:foo").await.is_none());
    assert!(
        reg.dispatch_command("unknown.bar")
            .await
            .expect("ok")
            .is_none()
    );
}

struct MockOrgTaskBackend;

impl SchemeBridgeBackend for MockOrgTaskBackend {
    fn namespaces(&self) -> Vec<String> {
        vec!["org".to_owned()]
    }

    fn dispatch_query(
        &self,
        _namespace: &str,
        _verb: &str,
        _arg: Option<&str>,
        _payload: marlin_agent_app_server::mygo_host::SchemeBridgeQueryPayload,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<GraphRecordView>, String>> + Send + 'static>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn dispatch_command(
        &self,
        request: marlin_agent_app_server::mygo_host::bridge_framework::SchemeBridgeCommandRequest<
            '_,
        >,
    ) -> Pin<Box<dyn Future<Output = Result<SchemeCommandResult, String>> + Send + 'static>> {
        let act = request.action.to_owned();
        let target = request.arg.unwrap_or("roadmap.org").to_owned();
        Box::pin(async move {
            let updated = if act == "dispatch-task" {
                "#+title: Demo\n* IN_PROGRESS Ship N1\n:PROPERTIES:\n:TASK_ID: task-n1\n:WORKTREE: wt/task-n1\n:TASK_STATUS: running\n:END:\n"
            } else {
                "#+title: Demo\n* DONE Ship N1\n:PROPERTIES:\n:TASK_ID: task-n1\n:WORKTREE: wt/task-n1\n:TASK_STATUS: done\n:END:\n"
            };
            Ok(SchemeCommandResult {
                ok: true,
                summary: format!("mock {act}"),
                updated_content: Some(updated.to_owned()),
                target_path: Some(target),
            })
        })
    }
}

#[tokio::test]
async fn org_dispatch_and_complete_sync_live_task_actor_control_plane() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("roadmap.org"),
        "#+title: Demo\n* TODO Ship N1\n",
    )
    .expect("write");

    let cp = TaskActorControlPlane::new();
    let reg = BridgeRegistry::new();
    reg.register_scheme_backend_with_task_actors(
        dir.path().to_path_buf(),
        Arc::new(MockOrgTaskBackend),
        Some(cp.clone()),
    );

    let disp = reg
        .dispatch_command("org.dispatch-task roadmap.org\t2\ttask-n1")
        .await
        .expect("ok")
        .expect("handled");
    assert!(disp.ok);
    assert!(disp.summary.contains("[TaskActor task-n1 running"));
    let tid = TaskActorId::new("task-n1").expect("tid");
    assert_eq!(
        cp.snapshot()
            .actors
            .get(&tid)
            .expect("registered")
            .cursor
            .status,
        TaskActorStatus::Running
    );

    let comp = reg
        .dispatch_command("org.complete-task roadmap.org\t2\tdone")
        .await
        .expect("ok")
        .expect("handled");
    assert!(comp.ok);
    assert!(comp.summary.contains("[TaskActor task-n1 Settled"));
    assert_eq!(
        cp.snapshot()
            .actors
            .get(&tid)
            .expect("settled")
            .cursor
            .status,
        TaskActorStatus::Settled
    );
}

#[tokio::test]
async fn external_task_actor_settlement_auto_syncs_org_file_on_disk() {
    let dir = tempfile::tempdir().expect("tempdir");
    let org_file = dir.path().join("roadmap.org");
    fs::write(&org_file, "#+title: Demo\n* TODO Ship Reverse\n").expect("write");

    let cp = TaskActorControlPlane::new();
    let reg = BridgeRegistry::new();
    reg.register_scheme_backend_with_task_actors(
        dir.path().to_path_buf(),
        Arc::new(MockOrgTaskBackend),
        Some(cp.clone()),
    );

    let disp = reg
        .dispatch_command("org.dispatch-task roadmap.org\t2\ttask-n1")
        .await
        .expect("ok")
        .expect("handled");
    assert!(disp.ok);

    let tid = TaskActorId::new("task-n1").expect("tid");
    let epoch = cp
        .snapshot()
        .actors
        .get(&tid)
        .expect("actor")
        .cursor
        .fencing_epoch;
    cp.reconcile_receipt(&MarlinExecutionReceipt {
        request_id: DispatchRequestId::new("ext-settle-1").expect("req"),
        task_id: tid,
        fencing_epoch: epoch,
        status: ExecutionReceiptStatus::Settled,
    })
    .expect("reconcile");

    let mut synced = false;
    for _ in 0..40 {
        if let Ok(text) = fs::read_to_string(&org_file)
            && text.contains("* DONE Ship N1")
            && text.contains(":TASK_STATUS: done")
        {
            synced = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        synced,
        "expected external settlement to auto-sync roadmap.org"
    );
}

#[tokio::test]
async fn org_tasks_query_and_restart_hydration_restore_live_bindings() {
    let dir = tempfile::tempdir().expect("tempdir");
    let org_file = dir.path().join("roadmap.org");
    fs::write(
        &org_file,
        "#+title: Demo\n* IN_PROGRESS Hydrated Task\n:PROPERTIES:\n:TASK_ID: task-n1\n:TASK_STATUS: running\n:END:\n",
    )
    .expect("write");

    // Simulate a fresh daemon restart with an empty TaskActorControlPlane.
    let cp = TaskActorControlPlane::new();
    let reg = BridgeRegistry::new();
    reg.register_scheme_backend_with_task_actors(
        dir.path().to_path_buf(),
        Arc::new(MockOrgTaskBackend),
        Some(cp.clone()),
    );

    // Querying `org:tasks` auto-hydrates IN_PROGRESS :TASK_ID: bindings and projects live records.
    let tasks = reg
        .dispatch_query("org:tasks")
        .await
        .expect("handled")
        .expect("ok");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].kind, "org.task_actor");
    assert_eq!(
        tasks[0].facets.get("task_id").map(String::as_str),
        Some("task-n1")
    );
    assert_eq!(
        tasks[0].facets.get("status").map(String::as_str),
        Some("Running")
    );

    // Settling the hydrated actor externally still auto-syncs DONE back to disk.
    let tid = TaskActorId::new("task-n1").expect("tid");
    let epoch = cp
        .snapshot()
        .actors
        .get(&tid)
        .expect("hydrated actor")
        .cursor
        .fencing_epoch;
    cp.reconcile_receipt(&MarlinExecutionReceipt {
        request_id: DispatchRequestId::new("hydrated-settle-1").expect("req"),
        task_id: tid,
        fencing_epoch: epoch,
        status: ExecutionReceiptStatus::Settled,
    })
    .expect("reconcile");

    let mut synced = false;
    for _ in 0..40 {
        if let Ok(text) = fs::read_to_string(&org_file)
            && text.contains("* DONE Ship N1")
        {
            synced = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        synced,
        "expected hydrated TaskActor settlement to auto-sync roadmap.org"
    );
}
