// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::sync::{Arc, RwLock};

use marlin_agent_runtime::{TokioAgentRuntime, TokioAgentRuntimeBuildRequest};
use marlin_agent_search_engine::{
    SearchDslSessionId, SearchDslSessionRunner, SearchPlanProjectionError, WorkspaceIndexConfig,
    WorkspaceSearchIndex,
};
use marlin_agent_tooling::grpc_search::{
    ClaimKind, ConsultationAction, ConsultationCapability, ConsultationRouteRequest,
    EvidenceFrontier, FrontierWritebackRequest, KontinuumBridgeConfig, KontinuumBridgeError,
    KontinuumGraphKvHttpClient, KontinuumLoopbackEndpoint, LiveSessionFactBindingRequest,
    LoopbackSearchGrpcServer, PeerTaskClaimRequest, ReconcileInvalidationsRequest,
    SearchGatewayService, SearchStepRequest, SessionConsultationRequest, WritebackTier,
};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn loopback_endpoint_rejects_remote_and_injection() {
    assert!(KontinuumLoopbackEndpoint::parse("http://127.0.0.1:8080").is_ok());
    assert!(KontinuumLoopbackEndpoint::parse("http://localhost:19001/").is_ok());
    assert!(KontinuumLoopbackEndpoint::parse("http://[::1]:8080").is_ok());
    assert!(KontinuumLoopbackEndpoint::parse("http://127.0.0.1").is_err());
    assert!(KontinuumLoopbackEndpoint::parse("http://example.com:8080").is_err());
    assert!(KontinuumLoopbackEndpoint::parse("http://0.0.0.0:8080").is_err());
    assert!(KontinuumLoopbackEndpoint::parse("http://user@127.0.0.1:8080").is_err());
    assert!(KontinuumLoopbackEndpoint::parse("https://127.0.0.1:8080").is_err());
    assert!(KontinuumLoopbackEndpoint::parse("http://127.0.0.1:8080/v1").is_err());
    assert!(KontinuumLoopbackEndpoint::parse("http://127.0.0.1:8080\r\nX: y").is_err());
}

#[tokio::test]
async fn roundtrip_marlin_evidence_frontier_and_reconcile_over_wiremock() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({
            "action": "claim",
            "task_id": "task-99",
            "peer_id": "peer-alpha",
            "expected_epoch": 2
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "claimed": true,
            "epoch": 3,
            "owner": "peer-alpha"
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "route",
            "capability": "deep_code_audit",
            "epistemic_status": "converged-evidence",
            "total_m1_claims": 4
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "consult_frontier",
            "capability": "deep_code_audit",
            "epoch": 2,
            "distilled_packet": {
                "consult_epoch": 2,
                "backbone_hash": "deadbeef01234567",
                "m1_citations": ["m1-a"],
                "open_frontiers": [],
                "focus_slices": ["fn check_fence()"],
                "raw_bytes": 20000,
                "distilled_bytes": 120
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "writeback",
            "consult_epoch": 2,
            "finding_id": "audit-1"
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"tier": "m2_frontier_advisory", "epoch": 2})),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/reconcile"))
        .and(body_partial_json(json!({
            "action": "bind_live_session",
            "session_id": "live-metal-sess-alloc",
            "fact_keys": ["claim-alloc-sig", "src/allocator.rs"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "session_id": "live-metal-sess-alloc",
            "bound_fact_count": 2
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/reconcile"))
        .and(body_partial_json(json!({
            "action": "reconcile",
            "invalidated_claims": ["claim-alloc-sig"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "invalidated_sessions": ["sess-alloc"],
            "reclaimed_sessions": ["sess-alloc"],
            "deferred_gpu_sessions": [],
            "freed_slabs": 2,
            "live_sessions_scheduled_release": ["live-metal-sess-alloc"]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = KontinuumGraphKvHttpClient::new(&server.uri()).expect("create client");
    let claim = client
        .claim_peer_task(&PeerTaskClaimRequest {
            task_id: "task-99",
            peer_id: "peer-alpha",
            expected_epoch: 2,
        })
        .await
        .expect("claim");
    assert!(claim.claimed);
    assert_eq!(claim.epoch, 3);
    assert_eq!(claim.owner, "peer-alpha");

    let frontier = EvidenceFrontier {
        step: 3,
        teaching_kit_active: false,
        compact_mode: true,
        epoch: 2,
        total_m1_claims: 4,
        newly_harvested: 1,
        conflict_count: 0,
        epistemic_status: "converged-evidence".to_owned(),
        workspace_layers: "rust,scheme".to_owned(),
        covered_layers: vec!["crates/".to_owned()],
        open_frontiers: vec![],
        ambiguous_branches: vec![],
        next_dag_templates: vec![],
    };
    let focus_slices = vec!["fn check_fence()".to_owned()];
    let route = client
        .route_evidence_frontier(&ConsultationRouteRequest {
            frontier: &frontier,
            capability: ConsultationCapability::DeepCodeAudit,
            requires_repo_context: true,
            distilled_ready: true,
            focus_slices: &focus_slices,
            raw_bytes: 20_000,
        })
        .await
        .expect("route");
    assert_eq!(route.action, ConsultationAction::ConsultFrontier);
    assert_eq!(route.epoch, 2);
    let pkt = route.distilled_packet.expect("distilled packet");
    assert_eq!(pkt.raw_bytes, 20_000);
    assert_eq!(pkt.distilled_bytes, 120);

    let claim_kind = ClaimKind::try_new("audit-finding").expect("valid claim kind");
    let wb = client
        .writeback_frontier_feedback(&FrontierWritebackRequest {
            consult_epoch: 2,
            finding_id: "audit-1",
            claim_kind: &claim_kind,
            target_key: "fn:alloc_slab",
            value: "check-gpu-fence",
            oracle_verified: false,
            provider: "deepseek",
        })
        .await
        .expect("writeback");
    assert_eq!(wb.tier, WritebackTier::M2FrontierAdvisory);
    assert_eq!(wb.epoch, 2);

    let bind_keys = vec![
        "claim-alloc-sig".to_owned(),
        "src/allocator.rs".to_owned(),
    ];
    let bound = client
        .bind_live_session(&LiveSessionFactBindingRequest {
            session_id: "live-metal-sess-alloc",
            fact_keys: &bind_keys,
        })
        .await
        .expect("bind live session");
    assert_eq!(bound.bound_fact_count, 2);

    let inv_claims = vec!["claim-alloc-sig".to_owned()];
    let drifted = vec!["src/allocator.rs".to_owned()];
    let rec = client
        .reconcile_invalidations(&ReconcileInvalidationsRequest {
            invalidated_claims: &inv_claims,
            structural_drifted: &drifted,
            neg_expansions: &[],
            kv_rejected: &[],
        })
        .await
        .expect("reconcile");
    assert_eq!(rec.reclaimed_sessions, vec!["sess-alloc".to_owned()]);
    assert_eq!(rec.freed_slabs, 2);
    assert_eq!(
        rec.live_sessions_scheduled_release,
        vec!["live-metal-sess-alloc".to_owned()]
    );
}

#[tokio::test]
async fn rejects_malformed_schema_and_oversized_response_fail_closed() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"claimed": false})))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/graph-kv/epoch"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(format!("\"{}\"", "x".repeat(2048))),
        )
        .expect(1)
        .mount(&server)
        .await;

    let cfg = KontinuumBridgeConfig::new(&server.uri())
        .expect("config")
        .with_max_response_bytes(128);
    let client = KontinuumGraphKvHttpClient::from_config(cfg).expect("client");

    let schema_err = client
        .claim_peer_task(&PeerTaskClaimRequest {
            task_id: "t1",
            peer_id: "p1",
            expected_epoch: 1,
        })
        .await
        .expect_err("missing required wire fields must fail closed");
    assert!(matches!(schema_err, KontinuumBridgeError::Protocol(_)));

    let size_err = client
        .get_epoch()
        .await
        .expect_err("oversized body must fail closed");
    assert!(matches!(size_err, KontinuumBridgeError::Protocol(_)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_gateway_service_bridges_live_grpc_frontier_and_reconcile_to_kontinuum() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src_dir = dir.path().join("src");
    std::fs::create_dir_all(&src_dir).expect("mkdir src");
    std::fs::write(
        src_dir.join("allocator.rs"),
        "pub fn alloc_slab(cap: usize) -> usize { cap }\n",
    )
    .expect("write allocator.rs");

    let shared_index = Arc::new(RwLock::new(WorkspaceSearchIndex::build_with_config(
        dir.path(),
        WorkspaceIndexConfig::default(),
    )));
    let (rt, _ev) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let unused_dsl: SearchDslSessionRunner = Arc::new(|_, _: &str, _, _: &_| {
        Err(SearchPlanProjectionError::Invalid("L0-only test"))
    });

    // 1. Unconfigured bridge MUST fail closed (never silently fabricate routing!)
    let unconfigured = SearchGatewayService::new(
        Arc::clone(&shared_index),
        Vec::new(),
        Arc::clone(&unused_dsl),
        rt.context(),
    );
    let sess_a = SearchDslSessionId::new("sess-a").expect("valid session id");
    let uncfg_err = unconfigured
        .consult_session_frontier(&SessionConsultationRequest {
            session_id: &sess_a,
            capability: ConsultationCapability::DeepCodeAudit,
            requires_repo_context: true,
            distilled_ready: true,
            focus_slices: &[],
            raw_bytes: 1000,
        })
        .await
        .expect_err("unconfigured bridge must fail closed");
    assert!(matches!(uncfg_err, KontinuumBridgeError::Protocol(_)));

    // 2. Wiremock Kontinuum gateway receiving live gRPC-generated EvidenceFrontier + reconcile
    let mock_kontinuum = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "route",
            "capability": "deep_code_audit",
            "epoch": 1
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "consult_frontier",
            "capability": "deep_code_audit",
            "epoch": 1,
            "distilled_packet": {
                "consult_epoch": 1,
                "backbone_hash": "0123456789abcdef",
                "m1_citations": [],
                "open_frontiers": [],
                "focus_slices": ["pub fn alloc_slab(cap: usize) -> usize"],
                "raw_bytes": 4096,
                "distilled_bytes": 64
            }
        })))
        .expect(1)
        .mount(&mock_kontinuum)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/reconcile"))
        .and(body_partial_json(json!({
            "action": "reconcile",
            "structural_drifted": ["src/allocator.rs"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "invalidated_sessions": [],
            "reclaimed_sessions": [],
            "deferred_gpu_sessions": [],
            "freed_slabs": 0,
            "live_sessions_scheduled_release": ["live-metal-alloc"]
        })))
        .expect(1)
        .mount(&mock_kontinuum)
        .await;

    let bridge = KontinuumGraphKvHttpClient::new(&mock_kontinuum.uri()).expect("bridge client");
    let service = SearchGatewayService::new(
        shared_index,
        Vec::new(),
        unused_dsl,
        rt.context(),
    )
    .with_kontinuum_bridge(bridge);

    let live_session_id =
        SearchDslSessionId::new("sess-live-grpc").expect("valid live gRPC session id");

    // Unknown session before first SearchStep MUST fail closed!
    let missing_err = service
        .consult_session_frontier(&SessionConsultationRequest {
            session_id: &live_session_id,
            capability: ConsultationCapability::DeepCodeAudit,
            requires_repo_context: true,
            distilled_ready: true,
            focus_slices: &[],
            raw_bytes: 4096,
        })
        .await
        .expect_err("unknown session must fail closed");
    assert!(matches!(missing_err, KontinuumBridgeError::Protocol(_)));

    // Execute real tonic gRPC SearchStep -> populates live EvidenceFrontier on service
    let grpc_server =
        LoopbackSearchGrpcServer::spawn(service.clone(), &rt).expect("spawn loopback gRPC");
    let mut grpc_client = grpc_server.client();
    let step_resp = grpc_client
        .search_step(SearchStepRequest {
            session_id: live_session_id.as_str().to_owned(),
            tool_name: "workspace_search".to_owned(),
            query: "(read-file \"src/allocator.rs\" cursor: 1 max-lines: 20)".to_owned(),
            output_limit: 8192,
        })
        .await
        .expect("real tonic gRPC SearchStep")
        .into_inner();
    assert!(step_resp.rendered_text.contains("alloc_slab"));
    let live_frontier = service
        .session_frontier(&live_session_id)
        .expect("recorded EvidenceFrontier");
    assert_eq!(live_frontier.step, 1);

    // Forward real gRPC-produced EvidenceFrontier directly to Kontinuum /v1/graph-kv/consult
    let slices = vec!["pub fn alloc_slab(cap: usize) -> usize".to_owned()];
    let decision = service
        .consult_session_frontier(&SessionConsultationRequest {
            session_id: &live_session_id,
            capability: ConsultationCapability::DeepCodeAudit,
            requires_repo_context: true,
            distilled_ready: true,
            focus_slices: &slices,
            raw_bytes: 4096,
        })
        .await
        .expect("consult live gRPC frontier");
    assert_eq!(decision.action, ConsultationAction::ConsultFrontier);

    // Push structural drift directly to Kontinuum /v1/graph-kv/reconcile
    let drifted = vec!["src/allocator.rs".to_owned()];
    let rec = service
        .reconcile_kontinuum_invalidations(&ReconcileInvalidationsRequest {
            invalidated_claims: &[],
            structural_drifted: &drifted,
            neg_expansions: &[],
            kv_rejected: &[],
        })
        .await
        .expect("reconcile invalidations");
    assert_eq!(
        rec.live_sessions_scheduled_release,
        vec!["live-metal-alloc".to_owned()]
    );
}

#[tokio::test]
#[ignore = "requires live Kontinuum server URL in KONTINUUM_LIVE_BRIDGE_URL"]
async fn live_kontinuum_serve_wire_contract_roundtrip() {
    let base_url = std::env::var("KONTINUUM_LIVE_BRIDGE_URL")
        .expect("KONTINUUM_LIVE_BRIDGE_URL must be set when running live wire-contract test");
    let client = KontinuumGraphKvHttpClient::new(&base_url).expect("loopback live client");

    let initial = client.get_epoch().await.expect("GET /v1/graph-kv/epoch");
    assert_eq!(initial.custody.live_c11_blocks, 0);

    // Claiming an unregistered task MUST cleanly return claimed=false with matching schema
    let claim = client
        .claim_peer_task(&PeerTaskClaimRequest {
            task_id: "unregistered-live-wire-task",
            peer_id: "marlin-rust-peer",
            expected_epoch: initial.epoch,
        })
        .await
        .expect("POST /v1/graph-kv/epoch claim");
    assert!(!claim.claimed);
    assert_eq!(claim.epoch, -1);

    let frontier = EvidenceFrontier {
        step: 1,
        epoch: initial.epoch,
        total_m1_claims: 1,
        ambiguous_branches: Vec::new(),
        conflict_count: 0,
        open_frontiers: Vec::new(),
        epistemic_status: "converged-evidence".to_owned(),
        ..Default::default()
    };
    let slices = vec!["fn alloc_slab(cap: usize) -> SlabId".to_owned()];
    let route = client
        .route_evidence_frontier(&ConsultationRouteRequest {
            frontier: &frontier,
            capability: ConsultationCapability::DeepCodeAudit,
            requires_repo_context: true,
            distilled_ready: true,
            focus_slices: &slices,
            raw_bytes: 2048,
        })
        .await
        .expect("POST /v1/graph-kv/consult route");
    assert_eq!(route.action, ConsultationAction::ConsultFrontier);
    let pkt = route
        .distilled_packet
        .expect("consult_frontier must include distilled_packet");
    assert_eq!(pkt.consult_epoch, initial.epoch);

    let claim_kind = ClaimKind::try_new("audit-finding").expect("valid claim kind");
    let wb = client
        .writeback_frontier_feedback(&FrontierWritebackRequest {
            consult_epoch: pkt.consult_epoch,
            finding_id: "live-wire-audit-1",
            claim_kind: &claim_kind,
            target_key: "fn:alloc_slab",
            value: "Verified live cross-process Rust->Kontinuum wire schema",
            oracle_verified: false,
            provider: "deepseek",
        })
        .await
        .expect("POST /v1/graph-kv/consult writeback");
    assert_eq!(wb.tier, WritebackTier::M2FrontierAdvisory);

    let fb = client
        .read_shared_feedback()
        .await
        .expect("GET /v1/graph-kv/consult");
    assert!(!fb.advisory_findings.is_empty());

    let fact_keys = vec!["claim-live-wire".to_owned(), "src/allocator.rs".to_owned()];
    let bound = client
        .bind_live_session(&LiveSessionFactBindingRequest {
            session_id: "rust-live-sess-1",
            fact_keys: &fact_keys,
        })
        .await
        .expect("POST /v1/graph-kv/reconcile bind_live_session");
    assert_eq!(bound.session_id, "rust-live-sess-1");
    assert_eq!(bound.bound_fact_count, 2);

    let after_bind = client.get_epoch().await.expect("GET /v1/graph-kv/epoch after bind");
    assert!(after_bind.custody.live_bound_sessions >= 1);

    let drifted = vec!["src/allocator.rs".to_owned()];
    let rec = client
        .reconcile_invalidations(&ReconcileInvalidationsRequest {
            invalidated_claims: &[],
            structural_drifted: &drifted,
            neg_expansions: &[],
            kv_rejected: &[],
        })
        .await
        .expect("POST /v1/graph-kv/reconcile");
    assert_eq!(
        rec.live_sessions_scheduled_release,
        vec!["rust-live-sess-1".to_owned()]
    );
}
