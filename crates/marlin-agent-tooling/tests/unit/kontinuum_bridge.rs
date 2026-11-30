// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use marlin_agent_tooling::grpc_search::{
    ClaimKind, ConsultationAction, ConsultationCapability, ConsultationRouteRequest,
    EvidenceFrontier, FrontierWritebackRequest, KontinuumBridgeConfig, KontinuumBridgeError,
    KontinuumGraphKvHttpClient, KontinuumLoopbackEndpoint, PeerTaskClaimRequest,
    ReconcileInvalidationsRequest, WritebackTier,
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
            "action": "reconcile",
            "invalidated_claims": ["claim-alloc-sig"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "invalidated_sessions": ["sess-alloc"],
            "reclaimed_sessions": ["sess-alloc"],
            "deferred_gpu_sessions": [],
            "freed_slabs": 2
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
}

#[tokio::test]
async fn rejects_malformed_schema_and_oversized_response_fail_closed() {
    let server = MockServer::start().await;

    // Missing required `epoch` and `owner` fields MUST fail deserialization (never unwrap_or default!)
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
