// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use marlin_agent_runtime::{TokioAgentRuntime, TokioAgentRuntimeBuildRequest};
use marlin_agent_search_engine::{
    SearchDslSessionRunner, SearchPlanProjectionError, WorkspaceIndexConfig, WorkspaceSearchIndex,
};
use marlin_agent_tooling::grpc_search::{
    AsyncConsultDispatchRequest, AsyncFrontierConsultPipeline, ClaimKind, ConsultDispatchOutcome,
    ConsultationCapability, EvidenceFrontier, FindingId, FrontierConsultReply,
    KontinuumBridgeError, KontinuumGraphKvHttpClient, PeerSessionCoordinator, SearchGatewayService,
    TtlWindowActionKind, WritebackTier,
};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn sample_frontier(epoch: u64, conflict_count: u32, status: &str) -> EvidenceFrontier {
    EvidenceFrontier {
        epoch,
        total_m1_claims: 4,
        conflict_count,
        epistemic_status: status.to_owned(),
        open_frontiers: Vec::new(),
        ambiguous_branches: Vec::new(),
        ..Default::default()
    }
}

#[tokio::test]
async fn consult_pipeline_routes_bypass_local_ttl_wait_and_async_overlap_writeback() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let index = Arc::new(RwLock::new(WorkspaceSearchIndex::build_with_config(
        tmp.path(),
        WorkspaceIndexConfig::default(),
    )));
    let (rt, _ev) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let runner: SearchDslSessionRunner =
        Arc::new(|_, _: &str, _, _: &_| Err(SearchPlanProjectionError::Invalid("not invoked")));
    let uncfg = SearchGatewayService::new(
        Arc::clone(&index),
        Vec::new(),
        Arc::clone(&runner),
        rt.context(),
    );
    assert!(matches!(
        uncfg.consult_pipeline(),
        Err(KontinuumBridgeError::Protocol(_))
    ));

    let server = MockServer::start().await;
    // 1. Clean structural local -> bypass_m1
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "route",
            "capability": "structural_local",
            "epoch": 3
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "bypass_m1",
            "epoch": 3
        })))
        .expect(1)
        .mount(&server)
        .await;

    // 2. Deep code audit before distillation -> local_accumulate
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "route",
            "capability": "deep_code_audit",
            "distilled_ready": false
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "local_accumulate",
            "epoch": 3
        })))
        .expect(1)
        .mount(&server)
        .await;

    // 3. Deep code audit distilled -> consult_frontier (used twice: first TTL wait, second urgent flush)
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "route",
            "capability": "deep_code_audit",
            "distilled_ready": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "consult_frontier",
            "epoch": 3,
            "distilled_packet": {
                "consult_epoch": 3,
                "backbone_hash": "sha256:bb-3",
                "m1_citations": ["claim-1"],
                "open_frontiers": [],
                "focus_slices": ["src/allocator.rs"],
                "raw_bytes": 16000,
                "distilled_bytes": 240
            }
        })))
        .expect(2)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "ttl_enqueue",
            "request_id": "req-wait",
            "urgent": false
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "enqueue_wait",
            "flushed_count": 0,
            "cold_writes_added": 0,
            "warm_hits_added": 0,
            "cache_expires_at": 0
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "ttl_enqueue",
            "request_id": "req-urgent",
            "urgent": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "flush_cold_window",
            "flushed_count": 2,
            "cold_writes_added": 1,
            "warm_hits_added": 1,
            "cache_expires_at": 301000
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "writeback",
            "consult_epoch": 3,
            "finding_id": "find-async-1"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "m2_frontier_advisory",
            "epoch": 3
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = KontinuumGraphKvHttpClient::new(&server.uri()).expect("client");
    let svc = SearchGatewayService::new(index, Vec::new(), runner, rt.context())
        .with_kontinuum_bridge(client);
    let pipe = svc.consult_pipeline().expect("pipeline");
    let coord = svc.peer_coordinator().expect("coordinator");
    let frontier = sample_frontier(3, 0, "converged");
    let focus = vec!["src/allocator.rs".to_owned()];

    // Case 1: BypassM1
    let o1 = pipe
        .route_coalesce_and_spawn(
            &AsyncConsultDispatchRequest {
                request_id: "req-bypass",
                frontier: &frontier,
                capability: ConsultationCapability::StructuralLocal,
                requires_repo_context: true,
                distilled_ready: true,
                focus_slices: &focus,
                raw_bytes: 16000,
                now_ms: 1000,
                urgent: false,
            },
            |_| async { panic!("bypass must never invoke Frontier") },
        )
        .await
        .expect("bypass outcome");
    assert!(matches!(o1, ConsultDispatchOutcome::BypassedM1 { epoch: 3 }));

    // Case 2: LocalAccumulate
    let o2 = pipe
        .route_coalesce_and_spawn(
            &AsyncConsultDispatchRequest {
                request_id: "req-local",
                frontier: &frontier,
                capability: ConsultationCapability::DeepCodeAudit,
                requires_repo_context: true,
                distilled_ready: false,
                focus_slices: &focus,
                raw_bytes: 16000,
                now_ms: 1000,
                urgent: false,
            },
            |_| async { panic!("local_accumulate must never invoke Frontier") },
        )
        .await
        .expect("local outcome");
    assert!(matches!(
        o2,
        ConsultDispatchOutcome::RequiresLocalDistillation { epoch: 3 }
    ));

    // Case 3: CoalescedInTtlWindow
    let o3 = pipe
        .route_coalesce_and_spawn(
            &AsyncConsultDispatchRequest {
                request_id: "req-wait",
                frontier: &frontier,
                capability: ConsultationCapability::DeepCodeAudit,
                requires_repo_context: true,
                distilled_ready: true,
                focus_slices: &focus,
                raw_bytes: 16000,
                now_ms: 1000,
                urgent: false,
            },
            |_| async { panic!("enqueue_wait must coalesce without calling Frontier") },
        )
        .await
        .expect("ttl wait outcome");
    assert!(matches!(
        o3,
        ConsultDispatchOutcome::CoalescedInTtlWindow { epoch: 3, .. }
    ));

    // Case 4: Async non-blocking dispatch overlapping with concurrent local Metal work
    let started = Instant::now();
    let o4 = pipe
        .route_coalesce_and_spawn(
            &AsyncConsultDispatchRequest {
                request_id: "req-urgent",
                frontier: &frontier,
                capability: ConsultationCapability::DeepCodeAudit,
                requires_repo_context: true,
                distilled_ready: true,
                focus_slices: &focus,
                raw_bytes: 16000,
                now_ms: 1000,
                urgent: true,
            },
            |pkt| async move {
                assert_eq!(pkt.consult_epoch, 3);
                tokio::time::sleep(Duration::from_millis(60)).await;
                Ok(FrontierConsultReply {
                    finding_value: "Keep gpu_inflight == 0 fence across COW reclaim".to_owned(),
                    provider: "deepseek".to_owned(),
                    oracle_verified: false,
                })
            },
        )
        .await
        .expect("async dispatch outcome");

    let handle = match o4 {
        ConsultDispatchOutcome::DispatchedAsync(h) => h,
        _ => panic!("expected DispatchedAsync"),
    };
    assert_eq!(handle.consult_epoch(), 3);
    assert_eq!(handle.ttl_action(), TtlWindowActionKind::FlushColdWindow);
    assert_eq!(handle.flushed_count(), 2);

    // Simulate concurrent local Metal peer wave overlapping with the 60ms remote call
    tokio::time::sleep(Duration::from_millis(60)).await;
    let fid = FindingId::try_new("find-async-1").expect("fid");
    let kind = ClaimKind::try_new("concurrency-audit").expect("kind");
    let settled = handle
        .await_and_writeback(&coord, &fid, &kind, "fn:alloc_slab")
        .await
        .expect("settled writeback");
    let elapsed = started.elapsed();
    // Overlapped 60ms remote + 60ms local must finish well under serial 120ms (+mock overhead)
    assert!(
        elapsed < Duration::from_millis(115),
        "expected async overlap (<115ms), got {elapsed:?}"
    );
    assert_eq!(settled.writeback.tier, WritebackTier::M2FrontierAdvisory);

    let metrics = pipe.metrics().expect("metrics");
    assert_eq!(metrics.routed_total, 4);
    assert_eq!(metrics.bypassed_m1, 1);
    assert_eq!(metrics.local_accumulate, 1);
    assert_eq!(metrics.ttl_enqueued_wait, 1);
    assert_eq!(metrics.ttl_flushed_cold, 1);
    assert_eq!(metrics.async_consults_dispatched, 1);
    assert_eq!(metrics.writebacks_admitted, 1);
}

#[tokio::test]
async fn consult_pipeline_fails_closed_on_stale_epoch_conflict_and_unknown_ttl_action() {
    let server = MockServer::start().await;
    // Unknown TTL action must fail closed with Protocol error (zero silent fallback).
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({ "action": "route", "epoch": 1 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "consult_frontier",
            "epoch": 1,
            "distilled_packet": {
                "consult_epoch": 1,
                "backbone_hash": "sha256:bb-1",
                "m1_citations": [],
                "open_frontiers": [],
                "focus_slices": [],
                "raw_bytes": 1000,
                "distilled_bytes": 100
            }
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({ "action": "ttl_enqueue", "request_id": "bad-ttl" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "invented_unknown_action",
            "flushed_count": 0,
            "cache_expires_at": 0
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({ "action": "ttl_enqueue", "request_id": "stale-wb" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "flush_warm_hit",
            "flushed_count": 1,
            "cache_expires_at": 500000
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "writeback",
            "finding_id": "find-stale"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "rejected_stale_epoch",
            "epoch": 2
        })))
        .mount(&server)
        .await;

    let client = KontinuumGraphKvHttpClient::new(&server.uri()).expect("client");
    let pipe = AsyncFrontierConsultPipeline::new(client.clone());
    let coord = PeerSessionCoordinator::new(client);
    let frontier = sample_frontier(1, 0, "converged");

    let err = pipe
        .route_coalesce_and_spawn(
            &AsyncConsultDispatchRequest {
                request_id: "bad-ttl",
                frontier: &frontier,
                capability: ConsultationCapability::AdversarialRedTeam,
                requires_repo_context: true,
                distilled_ready: true,
                focus_slices: &[],
                raw_bytes: 1000,
                now_ms: 10,
                urgent: true,
            },
            |_| async { panic!("unknown ttl action must fail closed") },
        )
        .await;
    assert!(matches!(err, Err(KontinuumBridgeError::Protocol(_))));

    // Stale-epoch rejection tracking on mid-flight epoch rollover
    let disp = pipe
        .route_coalesce_and_spawn(
            &AsyncConsultDispatchRequest {
                request_id: "stale-wb",
                frontier: &frontier,
                capability: ConsultationCapability::AdversarialRedTeam,
                requires_repo_context: true,
                distilled_ready: true,
                focus_slices: &[],
                raw_bytes: 1000,
                now_ms: 10,
                urgent: false,
            },
            |_| async {
                Ok(FrontierConsultReply {
                    finding_value: "stale epoch finding".to_owned(),
                    provider: "deepseek".to_owned(),
                    oracle_verified: false,
                })
            },
        )
        .await
        .expect("warm flush");
    let handle = match disp {
        ConsultDispatchOutcome::DispatchedAsync(h) => h,
        _ => panic!("expected DispatchedAsync"),
    };
    let fid = FindingId::try_new("find-stale").expect("fid");
    let kind = ClaimKind::try_new("audit").expect("kind");
    let settled = handle
        .await_and_writeback(&coord, &fid, &kind, "fn:stale")
        .await
        .expect("stale writeback settled");
    assert_eq!(settled.writeback.tier, WritebackTier::RejectedStaleEpoch);
    assert_eq!(pipe.metrics().expect("m").writebacks_stale_rejected, 1);
    assert_eq!(pipe.metrics().expect("m").ttl_flushed_warm, 1);
}

#[tokio::test]
#[ignore = "requires live Kontinuum server URL in KONTINUUM_LIVE_BRIDGE_URL"]
async fn live_async_consult_pipeline_overlaps_with_kontinuum_and_enforces_anti_lww() {
    let base_url = std::env::var("KONTINUUM_LIVE_BRIDGE_URL")
        .expect("set KONTINUUM_LIVE_BRIDGE_URL=http://127.0.0.1:<port>");
    let client = KontinuumGraphKvHttpClient::new(&base_url).expect("loopback client");
    let pipe = AsyncFrontierConsultPipeline::new(client.clone());
    let coord = PeerSessionCoordinator::new(client);

    let snap = coord.current_epoch().await.expect("GET /v1/graph-kv/epoch");
    let frontier = sample_frontier(snap.epoch, 0, "converged");
    let focus = vec!["src/allocator.rs".to_owned()];

    // 1. Non-urgent first distilled escalation coalesces in TTL window (enqueue_wait)
    let wait_res = pipe
        .route_coalesce_and_spawn(
            &AsyncConsultDispatchRequest {
                request_id: "p5-live-coalesce-1",
                frontier: &frontier,
                capability: ConsultationCapability::DeepCodeAudit,
                requires_repo_context: true,
                distilled_ready: true,
                focus_slices: &focus,
                raw_bytes: 24_000,
                now_ms: 10_000,
                urgent: false,
            },
            |_| async { panic!("first non-urgent call must wait in TTL coalescer") },
        )
        .await
        .expect("ttl wait");
    assert!(matches!(
        wait_res,
        ConsultDispatchOutcome::CoalescedInTtlWindow { .. }
    ));

    // 2. Urgent distilled escalation flushes coalesced window and dispatches async consultation
    let disp = pipe
        .route_coalesce_and_spawn(
            &AsyncConsultDispatchRequest {
                request_id: "p5-live-urgent-2",
                frontier: &frontier,
                capability: ConsultationCapability::DeepCodeAudit,
                requires_repo_context: true,
                distilled_ready: true,
                focus_slices: &focus,
                raw_bytes: 24_000,
                now_ms: 10_100,
                urgent: true,
            },
            |pkt| async move {
                assert_eq!(pkt.consult_epoch, snap.epoch);
                tokio::time::sleep(Duration::from_millis(25)).await;
                Ok(FrontierConsultReply {
                    finding_value: "Phase 5 overlapped Frontier advisory".to_owned(),
                    provider: "deepseek-flash".to_owned(),
                    oracle_verified: false,
                })
            },
        )
        .await
        .expect("urgent flush");
    let handle = match disp {
        ConsultDispatchOutcome::DispatchedAsync(h) => h,
        _ => panic!("expected DispatchedAsync on urgent TTL flush"),
    };
    assert_eq!(handle.ttl_action(), TtlWindowActionKind::FlushColdWindow);
    assert!(handle.flushed_count() >= 2);

    // Overlap with live epoch read on Kontinuum while background consult runs
    let mid_epoch = coord.current_epoch().await.expect("mid-flight epoch read");
    assert_eq!(mid_epoch.epoch, snap.epoch);

    let fid = FindingId::try_new("p5-live-async-advisory").expect("fid");
    let kind = ClaimKind::try_new("concurrency-audit").expect("kind");
    let settled = handle
        .await_and_writeback(&coord, &fid, &kind, "fn:alloc_slab")
        .await
        .expect("settled live writeback");
    assert_eq!(settled.writeback.tier, WritebackTier::M2FrontierAdvisory);

    let shared = coord.read_shared_advisories().await.expect("shared read");
    assert!(
        shared
            .advisory_findings
            .iter()
            .any(|f| f.finding_id == "p5-live-async-advisory")
    );
}
