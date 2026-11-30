// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::sync::{Arc, RwLock};

use marlin_agent_runtime::{TokioAgentRuntime, TokioAgentRuntimeBuildRequest};
use marlin_agent_search_engine::{
    SearchDslSessionRunner, SearchPlanProjectionError, WorkspaceIndexConfig, WorkspaceSearchIndex,
};
use marlin_agent_tooling::grpc_search::{
    ClaimKind, EpochIngestRequest, FindingId, KontinuumBridgeError, KontinuumGraphKvHttpClient,
    LiveSessionId, LoopbackSearchGrpcServer, PeerAdvisoryWritebackRequest, PeerId,
    PeerSessionCoordinator, SearchGatewayIndexHandle, SearchGatewayService, SearchStepRequest,
    TaskId, WritebackTier,
};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn peer_coordinator_validates_domain_ids_and_enforces_cas_and_writeback() {
    assert!(PeerId::try_new("   ").is_err());
    assert!(TaskId::try_new("").is_err());
    assert!(LiveSessionId::try_new("\t").is_err());
    assert!(FindingId::try_new("").is_err());

    let tmp = tempfile::tempdir().expect("tempdir");
    let index = Arc::new(RwLock::new(WorkspaceSearchIndex::build_with_config(
        tmp.path(),
        WorkspaceIndexConfig::default(),
    )));
    let (rt, _ev) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let runner: SearchDslSessionRunner =
        Arc::new(|_, _: &str, _, _: &_| Err(SearchPlanProjectionError::Invalid("not invoked")));
    let uncfg =
        SearchGatewayService::new(Arc::clone(&index), Vec::new(), Arc::clone(&runner), rt.context());
    assert!(matches!(
        uncfg.peer_coordinator(),
        Err(KontinuumBridgeError::Protocol(_))
    ));

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({
            "action": "ingest",
            "ready_tasks": ["task-cas-1"],
            "replace_backbone": false
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "epoch": 5,
            "frozen_l0_l1_hash": "hash-epoch-5",
            "delta_tail_count": 1,
            "registered_tasks": ["task-cas-1"]
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({
            "action": "claim",
            "task_id": "task-cas-1",
            "peer_id": "peer-0",
            "expected_epoch": 5
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "claimed": true,
            "epoch": 6,
            "owner": "peer-0"
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({
            "action": "commit",
            "task_id": "task-cas-1",
            "peer_id": "peer-0",
            "held_epoch": 6
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "committed": true
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "writeback",
            "finding_id": "find-cas-1",
            "consult_epoch": 5
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "m2_frontier_advisory",
            "epoch": 5
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = KontinuumGraphKvHttpClient::new(&server.uri()).expect("client");
    let svc = SearchGatewayService::new(index, Vec::new(), runner, rt.context())
        .with_kontinuum_bridge(client);
    let coord = svc.peer_coordinator().expect("coordinator");

    let task = TaskId::try_new("task-cas-1").expect("task id");
    let peer = PeerId::try_new("peer-0").expect("peer id");
    let ingest = coord
        .ingest_epoch_tasks(&EpochIngestRequest {
            progressive_org: "* Shared Org Delta",
            ready_tasks: std::slice::from_ref(&task),
            replace_backbone: false,
        })
        .await
        .expect("ingest");
    assert_eq!(ingest.epoch, 5);
    assert_eq!(ingest.registered_tasks, vec!["task-cas-1".to_owned()]);

    let claim = coord
        .claim_task_cas(&task, &peer, ingest.epoch)
        .await
        .expect("claim");
    assert!(claim.claimed);
    assert_eq!(claim.owner, "peer-0");
    let held_epoch = u64::try_from(claim.epoch).expect("non-negative held_epoch");
    assert_eq!(held_epoch, 6);

    let commit = coord
        .commit_task_done(&task, &peer, held_epoch)
        .await
        .expect("commit");
    assert!(commit.committed);

    let finding = FindingId::try_new("find-cas-1").expect("finding id");
    let kind = ClaimKind::try_new("audit-finding").expect("claim kind");
    let wb = coord
        .writeback_advisory(&PeerAdvisoryWritebackRequest {
            consult_epoch: 5,
            finding_id: &finding,
            claim_kind: &kind,
            target_key: "fn:reclaim_slab",
            value: "keep gpu_inflight == 0 fence",
            oracle_verified: false,
            provider: "deepseek",
        })
        .await
        .expect("writeback");
    assert_eq!(wb.tier, WritebackTier::M2FrontierAdvisory);
}

#[tokio::test]
async fn search_step_auto_reconciles_structural_drift_and_fails_closed_preserving_baseline() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_dir = tmp.path().join("src");
    std::fs::create_dir_all(&src_dir).expect("create src");
    let alloc_path = src_dir.join("allocator.rs");
    std::fs::write(
        &alloc_path,
        "pub fn alloc_cow_slab(pages: usize) -> usize { pages }\n",
    )
    .expect("write allocator.rs");

    let index = Arc::new(RwLock::new(WorkspaceSearchIndex::build_with_config(
        tmp.path(),
        WorkspaceIndexConfig::default(),
    )));
    let handle = SearchGatewayIndexHandle::with_sync_debounce(
        Some(tmp.path().to_path_buf()),
        Some(index),
        std::time::Duration::ZERO,
    );
    let (rt, _ev) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let runner: SearchDslSessionRunner =
        Arc::new(|_, _: &str, _, _: &_| Err(SearchPlanProjectionError::Invalid("L0-only test")));

    let server = MockServer::start().await;
    // First reconcile attempt fails with 503 -> must fail closed WITHOUT advancing baseline.
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/reconcile"))
        .and(body_partial_json(json!({
            "action": "reconcile",
            "structural_drifted": ["src/allocator.rs"]
        })))
        .respond_with(ResponseTemplate::new(503).set_body_string("temporary overload"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    // Second reconcile attempt succeeds -> retries exact pending drift automatically!
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/reconcile"))
        .and(body_partial_json(json!({
            "action": "reconcile",
            "structural_drifted": ["src/allocator.rs"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "invalidated_sessions": ["sess-alloc"],
            "reclaimed_sessions": ["sess-alloc"],
            "deferred_gpu_sessions": [],
            "freed_slabs": 5,
            "live_sessions_scheduled_release": ["live-metal-sess-alloc"]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = KontinuumGraphKvHttpClient::new(&server.uri()).expect("client");
    let svc = SearchGatewayService::with_index_handle(handle, Vec::new(), runner, rt.context())
        .with_kontinuum_bridge(client);
    let grpc = LoopbackSearchGrpcServer::spawn(svc.clone(), &rt).expect("spawn loopback gRPC");
    let mut rpc = grpc.client();

    // 1. Initial search_step establishes baseline with zero reconcile RPCs.
    rpc.search_step(SearchStepRequest {
        session_id: "auto-sync-sess".to_owned(),
        tool_name: "workspace_search".to_owned(),
        query: "(file-outline \"src/allocator.rs\")".to_owned(),
        output_limit: 4096,
    })
    .await
    .expect("initial search_step");
    assert_eq!(svc.bridge_drift_metrics().expect("m0").sync_checks, 0);

    // 2. Comment-only edit -> auto sync skips Kontinuum reconcile (0 HTTP calls).
    std::fs::write(
        &alloc_path,
        "// comment-only change\n\npub fn alloc_cow_slab(pages: usize) -> usize { pages }\n",
    )
    .expect("write comment edit");
    rpc.search_step(SearchStepRequest {
        session_id: "auto-sync-sess".to_owned(),
        tool_name: "workspace_search".to_owned(),
        query: "(file-outline \"src/allocator.rs\")".to_owned(),
        output_limit: 4096,
    })
    .await
    .expect("comment-edit search_step");
    let m1 = svc.bridge_drift_metrics().expect("m1");
    assert_eq!(m1.sync_checks, 1);
    assert_eq!(m1.comment_only_skips, 1);
    assert_eq!(m1.structural_reconciles_pushed, 0);

    // 3. Structural AST edit while Kontinuum returns 503 -> fails closed & keeps old baseline.
    std::fs::write(
        &alloc_path,
        "// comment-only change\npub fn alloc_cow_slab(pages: usize) -> usize { pages }\npub fn phase4_reclaim_fence() -> bool { true }\n",
    )
    .expect("write structural edit");
    let status = rpc
        .search_step(SearchStepRequest {
            session_id: "auto-sync-sess".to_owned(),
            tool_name: "workspace_search".to_owned(),
            query: "(file-outline \"src/allocator.rs\")".to_owned(),
            output_limit: 4096,
        })
        .await
        .expect_err("must fail closed when Kontinuum reconcile fails");
    assert_eq!(status.code(), tonic::Code::Unavailable);
    let m2 = svc.bridge_drift_metrics().expect("m2");
    assert_eq!(m2.reconcile_errors, 1);
    assert!(m2.last_error.is_some());

    // 4. Next search_step retries the preserved pending drift and succeeds!
    rpc.search_step(SearchStepRequest {
        session_id: "auto-sync-sess".to_owned(),
        tool_name: "workspace_search".to_owned(),
        query: "(file-outline \"src/allocator.rs\")".to_owned(),
        output_limit: 4096,
    })
    .await
    .expect("retry search_step must succeed once Kontinuum recovers");
    let m3 = svc.bridge_drift_metrics().expect("m3");
    assert_eq!(m3.structural_reconciles_pushed, 1);
    assert_eq!(m3.total_slabs_freed, 5);
}

#[tokio::test]
#[ignore = "requires live Kontinuum server URL in KONTINUUM_LIVE_BRIDGE_URL"]
async fn live_multi_peer_concurrent_cas_cow_and_drift_reclaim() {
    let base_url = std::env::var("KONTINUUM_LIVE_BRIDGE_URL")
        .expect("set KONTINUUM_LIVE_BRIDGE_URL=http://127.0.0.1:<port>");
    let client = KontinuumGraphKvHttpClient::new(&base_url).expect("loopback client");
    let coord = PeerSessionCoordinator::new(client.clone());

    let snap = coord.current_epoch().await.expect("GET /v1/graph-kv/epoch");
    let race_task = TaskId::try_new("p4-rust-race-task").expect("task id");
    let ingested = coord
        .ingest_epoch_tasks(&EpochIngestRequest {
            progressive_org: "#+TITLE: Phase 4 Live Rust Multi-Peer Shared Org\n",
            ready_tasks: std::slice::from_ref(&race_task),
            replace_backbone: false,
        })
        .await
        .expect("POST /v1/graph-kv/epoch action=ingest");
    assert_eq!(ingested.epoch, snap.epoch);
    assert!(
        ingested
            .registered_tasks
            .iter()
            .any(|t| t == "p4-rust-race-task")
    );

    let p0 = PeerId::try_new("rust-peer-0").expect("p0");
    let p1 = PeerId::try_new("rust-peer-1").expect("p1");
    let p2 = PeerId::try_new("rust-peer-2").expect("p2");
    let p3 = PeerId::try_new("rust-peer-3").expect("p3");

    // 4 concurrent Rust peers racing via CAS on the same registered task at the same epoch.
    let (r0, r1, r2, r3) = tokio::join!(
        coord.claim_task_cas(&race_task, &p0, ingested.epoch),
        coord.claim_task_cas(&race_task, &p1, ingested.epoch),
        coord.claim_task_cas(&race_task, &p2, ingested.epoch),
        coord.claim_task_cas(&race_task, &p3, ingested.epoch),
    );
    let results = [
        r0.expect("r0"),
        r1.expect("r1"),
        r2.expect("r2"),
        r3.expect("r3"),
    ];
    let winners: Vec<_> = results.iter().filter(|r| r.claimed).collect();
    assert_eq!(
        winners.len(),
        1,
        "CAS must admit exactly 1 winning peer: {results:?}"
    );
    let winner = winners[0];
    let winner_peer = PeerId::try_new(&winner.owner).expect("winner peer id");
    let loser_peer = if winner_peer == p0 { &p1 } else { &p0 };
    let held_epoch = u64::try_from(winner.epoch).expect("non-negative held_epoch");
    assert!(
        !coord
            .commit_task_done(&race_task, loser_peer, held_epoch)
            .await
            .expect("non-owner commit")
            .committed,
        "non-owner commit must be rejected"
    );
    assert!(
        !coord
            .commit_task_done(&race_task, &winner_peer, ingested.epoch)
            .await
            .expect("stale epoch commit")
            .committed,
        "stale epoch commit must be rejected"
    );
    assert!(
        coord
            .commit_task_done(&race_task, &winner_peer, held_epoch)
            .await
            .expect("winner commit")
            .committed,
        "winning peer with held_epoch must commit"
    );
    assert!(
        !coord
            .commit_task_done(&race_task, &winner_peer, held_epoch)
            .await
            .expect("duplicate commit")
            .committed,
        "duplicate commit after completion must be rejected"
    );

    // Bind 4 live peer sessions: peer-0 depends on src/allocator.rs, peers 1..3 on src/parser.rs.
    let s0 = LiveSessionId::try_new("p4-live-peer-0").expect("s0");
    let s1 = LiveSessionId::try_new("p4-live-peer-1").expect("s1");
    let s2 = LiveSessionId::try_new("p4-live-peer-2").expect("s2");
    let s3 = LiveSessionId::try_new("p4-live-peer-3").expect("s3");
    let alloc_keys = vec!["src/allocator.rs".to_owned()];
    let parser_keys = vec!["src/parser.rs".to_owned()];
    let (b0, b1, b2, b3) = tokio::join!(
        coord.bind_live_session_facts(&s0, &alloc_keys),
        coord.bind_live_session_facts(&s1, &parser_keys),
        coord.bind_live_session_facts(&s2, &parser_keys),
        coord.bind_live_session_facts(&s3, &parser_keys),
    );
    assert_eq!(b0.expect("b0").bound_fact_count, 1);
    assert_eq!(b1.expect("b1").bound_fact_count, 1);
    assert_eq!(b2.expect("b2").bound_fact_count, 1);
    assert_eq!(b3.expect("b3").bound_fact_count, 1);

    // Peer 0 writes back a Frontier advisory; peers 1..3 inherit it via shared Org context.
    let fid = FindingId::try_new("p4-live-advisory-0").expect("fid");
    let ckind = ClaimKind::try_new("audit-finding").expect("ckind");
    let wb = coord
        .writeback_advisory(&PeerAdvisoryWritebackRequest {
            consult_epoch: snap.epoch,
            finding_id: &fid,
            claim_kind: &ckind,
            target_key: "fn:reclaim_slab",
            value: "Verified multi-peer advisory inheritance across 4 Rust peers",
            oracle_verified: false,
            provider: "deepseek",
        })
        .await
        .expect("writeback");
    assert_eq!(wb.tier, WritebackTier::M2FrontierAdvisory);
    let shared = coord
        .read_shared_advisories()
        .await
        .expect("shared advisories");
    assert!(
        shared
            .advisory_findings
            .iter()
            .any(|f| f.finding_id == "p4-live-advisory-0")
    );

    // Real workspace structural edit on src/allocator.rs via SearchGatewayService schedules release
    // ONLY for p4-live-peer-0 while sparing p4-live-peer-1..3!
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_dir = tmp.path().join("src");
    std::fs::create_dir_all(&src_dir).expect("create src");
    let alloc_file = src_dir.join("allocator.rs");
    std::fs::write(&alloc_file, "pub fn alloc_slab() -> usize { 1 }\n").expect("write alloc");
    std::fs::write(
        src_dir.join("parser.rs"),
        "pub fn parse_org() -> bool { true }\n",
    )
    .expect("write parser");
    let index = Arc::new(RwLock::new(WorkspaceSearchIndex::build_with_config(
        tmp.path(),
        WorkspaceIndexConfig::default(),
    )));
    let handle =
        SearchGatewayIndexHandle::from_index_with_workspace(tmp.path().to_path_buf(), index);
    let (rt, _ev) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let runner: SearchDslSessionRunner =
        Arc::new(|_, _: &str, _, _: &_| Err(SearchPlanProjectionError::Invalid("not invoked")));
    let svc = SearchGatewayService::with_index_handle(handle, Vec::new(), runner, rt.context())
        .with_kontinuum_bridge(client);
    svc.snapshot_workspace_structural_baseline()
        .expect("baseline");

    std::fs::write(
        &alloc_file,
        "pub fn alloc_slab() -> usize { 1 }\npub fn release_slab_v2() -> bool { true }\n",
    )
    .expect("edit alloc");
    let report = svc
        .sync_and_reconcile_structural_drift(tmp.path())
        .await
        .expect("reconcile");
    let rec = report.reclaim.expect("structural edit must reconcile");
    assert!(
        rec.live_sessions_scheduled_release
            .contains(&"p4-live-peer-0".to_owned())
    );
    assert!(
        !rec.live_sessions_scheduled_release
            .contains(&"p4-live-peer-1".to_owned())
    );
    assert!(
        !rec.live_sessions_scheduled_release
            .contains(&"p4-live-peer-2".to_owned())
    );
    assert!(
        !rec.live_sessions_scheduled_release
            .contains(&"p4-live-peer-3".to_owned())
    );
}
