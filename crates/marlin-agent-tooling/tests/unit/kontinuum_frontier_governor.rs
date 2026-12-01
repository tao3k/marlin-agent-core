// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use marlin_agent_runtime::{TokioAgentRuntime, TokioAgentRuntimeBuildRequest};
use marlin_agent_search_engine::{
    SearchDslSessionRunner, SearchPlanProjectionError, WorkspaceIndexConfig, WorkspaceSearchIndex,
};
use marlin_agent_tooling::grpc_search::{
    AnthropicFrontierConfig, AnthropicFrontierConsultClient, AsyncConsultDispatchRequest,
    ClaimKind, CompactionOutcome, ConsultDispatchOutcome, ConsultationCapability,
    DistilledFrontierPacket, ENV_ANTHROPIC_API_KEY, ENV_ANTHROPIC_AUTH_TOKEN,
    ENV_ANTHROPIC_BASE_URL, ENV_ANTHROPIC_MODEL, ENV_MARLIN_FRONTIER_MAX_TOKENS,
    ENV_MARLIN_FRONTIER_PROVIDER, EvidenceFrontier, FindingId, KontinuumBridgeError,
    KontinuumGraphKvHttpClient, OraclePromotionRequest, OracleVerdict, SearchGatewayService,
    TtlWindowActionKind, WritebackTier, render_distilled_packet_prompt,
};
use serde_json::json;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn env_lookup(entries: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |key: &str| map.get(key).cloned()
}

#[test]
fn anthropic_frontier_config_env_validation_fails_closed() {
    // Missing URL
    assert!(matches!(
        AnthropicFrontierConfig::from_env_reader(env_lookup(&[
            (ENV_ANTHROPIC_API_KEY, "sk-test"),
            (ENV_ANTHROPIC_MODEL, "deepseek-flash"),
        ])),
        Err(KontinuumBridgeError::InvalidEndpoint(_))
    ));

    // Non-loopback plain HTTP must fail closed
    assert!(matches!(
        AnthropicFrontierConfig::from_env_reader(env_lookup(&[
            (ENV_ANTHROPIC_BASE_URL, "http://api.example.com/anthropic"),
            (ENV_ANTHROPIC_API_KEY, "sk-test"),
            (ENV_ANTHROPIC_MODEL, "deepseek-flash"),
        ])),
        Err(KontinuumBridgeError::InvalidEndpoint(_))
    ));

    // Embedded credentials in URL must fail closed
    assert!(matches!(
        AnthropicFrontierConfig::from_env_reader(env_lookup(&[
            (ENV_ANTHROPIC_BASE_URL, "https://user:pass@api.example.com/anthropic"),
            (ENV_ANTHROPIC_API_KEY, "sk-test"),
            (ENV_ANTHROPIC_MODEL, "deepseek-flash"),
        ])),
        Err(KontinuumBridgeError::InvalidEndpoint(_))
    ));

    // Missing API key and auth token
    assert!(matches!(
        AnthropicFrontierConfig::from_env_reader(env_lookup(&[
            (ENV_ANTHROPIC_BASE_URL, "https://api.example.com/anthropic"),
            (ENV_ANTHROPIC_MODEL, "deepseek-flash"),
        ])),
        Err(KontinuumBridgeError::InvalidEndpoint(_))
    ));

    // Missing model
    assert!(matches!(
        AnthropicFrontierConfig::from_env_reader(env_lookup(&[
            (ENV_ANTHROPIC_BASE_URL, "https://api.example.com/anthropic"),
            (ENV_ANTHROPIC_API_KEY, "sk-test"),
        ])),
        Err(KontinuumBridgeError::InvalidEndpoint(_))
    ));

    // Invalid max_tokens=0
    assert!(matches!(
        AnthropicFrontierConfig::from_env_reader(env_lookup(&[
            (ENV_ANTHROPIC_BASE_URL, "https://api.example.com/anthropic"),
            (ENV_ANTHROPIC_API_KEY, "sk-test"),
            (ENV_ANTHROPIC_MODEL, "deepseek-flash"),
            (ENV_MARLIN_FRONTIER_MAX_TOKENS, "0"),
        ])),
        Err(KontinuumBridgeError::InvalidEndpoint(_))
    ));

    // Valid config via ANTHROPIC_AUTH_TOKEN + custom provider + redacted Debug
    let cfg = AnthropicFrontierConfig::from_env_reader(env_lookup(&[
        (ENV_ANTHROPIC_BASE_URL, "https://api.example.com/anthropic"),
        (ENV_ANTHROPIC_AUTH_TOKEN, "secret-token-never-print"),
        (ENV_ANTHROPIC_MODEL, "deepseek-flash"),
        (ENV_MARLIN_FRONTIER_MAX_TOKENS, "768"),
        (ENV_MARLIN_FRONTIER_PROVIDER, "deepseek-live"),
    ]))
    .expect("valid frontier config");

    assert_eq!(
        cfg.messages_url.as_str(),
        "https://api.example.com/anthropic/v1/messages"
    );
    assert!(!cfg.loopback_endpoint);
    assert_eq!(cfg.model, "deepseek-flash");
    assert_eq!(cfg.max_tokens, 768);
    assert_eq!(cfg.provider, "deepseek-live");
    let dbg = format!("{cfg:?}");
    assert!(!dbg.contains("secret-token-never-print"));
    assert!(dbg.contains("<redacted>"));
}

#[tokio::test]
async fn anthropic_frontier_client_parses_text_and_fails_closed_on_thinking_only() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/anthropic/v1/messages"))
        .and(header("x-api-key", "test-key-01"))
        .and(header("anthropic-version", "2023-06-01"))
        .and(body_partial_json(json!({
            "model": "deepseek-flash",
            "max_tokens": 512,
            "messages": [{"role": "user", "content": "audit ok"}]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_01",
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "thinking", "thinking": "Internal reasoning trace"},
                {"type": "text", "text": "DEFECT_1: COW slab UAF before gpu_inflight == 0."}
            ],
            "stop_reason": "end_turn",
            "usage": {
                "input_tokens": 112,
                "cache_creation_input_tokens": 0,
                "cache_read_input_tokens": 0,
                "output_tokens": 19
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/anthropic/v1/messages"))
        .and(body_partial_json(json!({
            "messages": [{"role": "user", "content": "thinking only"}]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "msg_02",
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "thinking", "thinking": "Ran out of token budget before answering"}
            ],
            "stop_reason": "max_tokens",
            "usage": {
                "input_tokens": 112,
                "output_tokens": 512
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let base_url = format!("{}/anthropic", server.uri());
    let cfg = AnthropicFrontierConfig::new(&base_url, "test-key-01", "deepseek-flash")
        .expect("loopback mock config");
    let client = AnthropicFrontierConsultClient::from_config(cfg).expect("client");

    let (reply, usage) = client
        .consult_packet("Audit strictly.", "audit ok")
        .await
        .expect("valid text block");
    assert_eq!(
        reply.finding_value,
        "DEFECT_1: COW slab UAF before gpu_inflight == 0."
    );
    assert_eq!(reply.provider, "deepseek");
    assert!(
        !reply.oracle_verified,
        "frontier API reply must NEVER self-certify oracle_verified"
    );
    assert_eq!(usage.input_tokens, 112);
    assert_eq!(usage.output_tokens, 19);
    assert_eq!(usage.stop_reason.as_deref(), Some("end_turn"));

    // Thinking-only response must fail closed instead of silently using thinking text
    let err = client
        .consult_packet("Audit strictly.", "thinking only")
        .await
        .expect_err("thinking-only response must fail closed");
    assert!(matches!(err, KontinuumBridgeError::Protocol(_)));

    // Verify deterministic prompt rendering helper
    let pkt = DistilledFrontierPacket {
        consult_epoch: 7,
        backbone_hash: "sha256:abc".to_owned(),
        m1_citations: vec!["mod-17".to_owned(), "mod-29".to_owned()],
        open_frontiers: vec!["cow_uaf_guard".to_owned()],
        focus_slices: vec!["src/allocator.rs:42".to_owned()],
        raw_bytes: 48_000,
        distilled_bytes: 310,
    };
    let rendered = render_distilled_packet_prompt(&pkt, "Identify cross-module COW UAF race.");
    assert!(rendered.contains("EPOCH: 7"));
    assert!(rendered.contains("mod-17, mod-29"));
    assert!(rendered.contains("src/allocator.rs:42"));
}

#[tokio::test]
async fn epoch_compaction_governor_enforces_oracle_promotion_r_star_compaction_and_stale_rejection()
{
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
        uncfg.epoch_compaction_governor(),
        Err(KontinuumBridgeError::Protocol(_))
    ));

    let server = MockServer::start().await;

    // 1. Unverified advisory -> M2
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "writeback",
            "consult_epoch": 1,
            "finding_id": "find-m2",
            "oracle_verified": false
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "m2_frontier_advisory",
            "epoch": 1
        })))
        .expect(1)
        .mount(&server)
        .await;

    // 2. Oracle-verified promotion -> M1
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "writeback",
            "consult_epoch": 1,
            "finding_id": "find-m1",
            "oracle_verified": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "m1_verified_promoted",
            "epoch": 1
        })))
        .expect(1)
        .mount(&server)
        .await;

    // 3. Optimal period query returns R* = 2
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({
            "action": "optimal_period",
            "peers": 4,
            "backbone_tokens": 4096,
            "delta_scope_tokens": 512
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "optimal_period": 2
        })))
        .expect(2)
        .mount(&server)
        .await;

    // 4. Compact fires on 2nd delta, advancing epoch 1 -> 2
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({
            "action": "compact",
            "backbone": "#+TITLE: Compacted Epoch 2 Backbone"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "epoch": 2,
            "frozen_l0_l1_hash": "sha256:compact-e2",
            "compactions": 1
        })))
        .expect(1)
        .mount(&server)
        .await;

    // 5. Stale epoch-1 promotion after epoch-2 compaction -> rejected_stale_epoch
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "writeback",
            "consult_epoch": 1,
            "finding_id": "find-stale",
            "oracle_verified": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "rejected_stale_epoch",
            "epoch": 2
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = KontinuumGraphKvHttpClient::new(&server.uri()).expect("client");
    let svc = SearchGatewayService::new(index, Vec::new(), runner, rt.context())
        .with_kontinuum_bridge(client);
    let gov = svc.epoch_compaction_governor().expect("governor");

    let claim_kind = ClaimKind::try_new("safety-invariant").expect("claim kind");
    let fid_bad = FindingId::try_new("find-empty-digest").expect("fid");
    // Empty oracle evidence digest must fail closed before network call
    assert!(matches!(
        gov.promote_advisory_with_oracle(&OraclePromotionRequest {
            consult_epoch: 1,
            finding_id: &fid_bad,
            claim_kind: &claim_kind,
            target_key: "mod-17::cow_fence",
            value: "gpu_inflight == 0",
            provider: "deepseek",
            verdict: &OracleVerdict::Verified {
                evidence_digest: "   ".to_owned(),
            },
        })
        .await,
        Err(KontinuumBridgeError::Protocol(_))
    ));

    let fid_m2 = FindingId::try_new("find-m2").expect("fid");
    let r_m2 = gov
        .promote_advisory_with_oracle(&OraclePromotionRequest {
            consult_epoch: 1,
            finding_id: &fid_m2,
            claim_kind: &claim_kind,
            target_key: "mod-17::cow_fence",
            value: "advisory hypothesis",
            provider: "deepseek",
            verdict: &OracleVerdict::Unverified {
                reason: "awaiting local Lean/cargo test".to_owned(),
            },
        })
        .await
        .expect("m2 advisory");
    assert_eq!(r_m2.tier, WritebackTier::M2FrontierAdvisory);

    let fid_m1 = FindingId::try_new("find-m1").expect("fid");
    let r_m1 = gov
        .promote_advisory_with_oracle(&OraclePromotionRequest {
            consult_epoch: 1,
            finding_id: &fid_m1,
            claim_kind: &claim_kind,
            target_key: "mod-17::cow_fence",
            value: "verified invariant",
            provider: "deepseek",
            verdict: &OracleVerdict::Verified {
                evidence_digest: "lean4:sha256:verified-001".to_owned(),
            },
        })
        .await
        .expect("m1 promotion");
    assert_eq!(r_m1.tier, WritebackTier::M1VerifiedPromoted);

    // Delta 1 < R* (2) -> Deferred
    let d1 = gov
        .record_delta_and_maybe_compact(4, 4096, 512, "#+TITLE: Compacted Epoch 2 Backbone")
        .await
        .expect("delta 1");
    assert_eq!(
        d1,
        CompactionOutcome::Deferred {
            pending_deltas: 1,
            optimal_period: 2,
        }
    );

    // Delta 2 == R* (2) -> Compacted (epoch 1 -> 2)
    let d2 = gov
        .record_delta_and_maybe_compact(4, 4096, 512, "#+TITLE: Compacted Epoch 2 Backbone")
        .await
        .expect("delta 2");
    match d2 {
        CompactionOutcome::Compacted {
            response,
            optimal_period,
            deltas_compacted,
        } => {
            assert_eq!(response.epoch, 2);
            assert_eq!(response.compactions, 1);
            assert_eq!(optimal_period, 2);
            assert_eq!(deltas_compacted, 2);
        }
        other => panic!("expected Compacted, got {other:?}"),
    }

    // Stale epoch-1 promotion after compaction -> RejectedStaleEpoch
    let fid_stale = FindingId::try_new("find-stale").expect("fid");
    let r_stale = gov
        .promote_advisory_with_oracle(&OraclePromotionRequest {
            consult_epoch: 1,
            finding_id: &fid_stale,
            claim_kind: &claim_kind,
            target_key: "mod-08::epoch_cas",
            value: "stale claim",
            provider: "deepseek",
            verdict: &OracleVerdict::Verified {
                evidence_digest: "cargo:test:ok".to_owned(),
            },
        })
        .await
        .expect("stale writeback");
    assert_eq!(r_stale.tier, WritebackTier::RejectedStaleEpoch);
    assert_eq!(r_stale.epoch, 2);

    let metrics = gov.metrics().expect("metrics");
    assert_eq!(metrics.advisories_kept_m2, 1);
    assert_eq!(metrics.advisories_promoted_m1, 1);
    assert_eq!(metrics.promotion_stale_rejected, 1);
    assert_eq!(metrics.deltas_recorded, 2);
    assert_eq!(metrics.compactions_executed, 1);
    assert_eq!(metrics.last_optimal_period, 2);
}

#[tokio::test]
#[ignore = "requires live Kontinuum Metal server (KONTINUUM_LIVE_BRIDGE_URL) and live Frontier API env"]
async fn live_closed_loop_rust_metal_deepseek_oracle_promotion_and_r_star_compaction() {
    let url = std::env::var("KONTINUUM_LIVE_BRIDGE_URL")
        .expect("KONTINUUM_LIVE_BRIDGE_URL must be set for live test");
    let bridge = KontinuumGraphKvHttpClient::new(&url).expect("loopback bridge client");
    let frontier_client =
        AnthropicFrontierConsultClient::from_env().expect("live Anthropic/DeepSeek env");

    let tmp = tempfile::tempdir().expect("tempdir");
    let index = Arc::new(RwLock::new(WorkspaceSearchIndex::build_with_config(
        tmp.path(),
        WorkspaceIndexConfig::default(),
    )));
    let (rt, _ev) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let runner: SearchDslSessionRunner =
        Arc::new(|_, _: &str, _, _: &_| Err(SearchPlanProjectionError::Invalid("not invoked")));
    let svc = SearchGatewayService::new(index, Vec::new(), runner, rt.context())
        .with_kontinuum_bridge(bridge);

    let coord = svc.peer_coordinator().expect("coordinator");
    let pipe = svc.consult_pipeline().expect("pipeline");
    let gov = svc.epoch_compaction_governor().expect("governor");

    let snap0 = coord.current_epoch().await.expect("initial epoch");
    let epoch0 = snap0.epoch;
    let frontier = EvidenceFrontier {
        epoch: epoch0,
        total_m1_claims: 36,
        conflict_count: 1,
        epistemic_status: "ambiguous".to_owned(),
        open_frontiers: vec!["mod-17::cow_uaf_fence".to_owned()],
        ambiguous_branches: Vec::new(),
        ..Default::default()
    };
    let focus = vec![
        "mod-17: src/allocator.rs frees COW slab on refcount==0 without checking gpu_inflight==0"
            .to_owned(),
        "mod-29: src/metal_fence.rs retires GPU command ticket asynchronously".to_owned(),
    ];

    // 1. TTL coalesce + async live DeepSeek consultation -> M2 advisory
    let outcome = pipe
        .route_coalesce_and_spawn(
            &AsyncConsultDispatchRequest {
                request_id: "live-p6-audit-1",
                frontier: &frontier,
                capability: ConsultationCapability::DeepCodeAudit,
                requires_repo_context: true,
                distilled_ready: true,
                focus_slices: &focus,
                raw_bytes: 18_432,
                now_ms: 10_000,
                urgent: true,
            },
            move |pkt| async move {
                let prompt = render_distilled_packet_prompt(
                    &pkt,
                    "In one sentence, state the exact cross-module COW UAF root cause between mod-17 and mod-29.",
                );
                let (reply, usage) = frontier_client
                    .consult_packet(
                        "You are a concise Rust/GPU memory safety auditor. Answer in one factual sentence.",
                        &prompt,
                    )
                    .await?;
                assert!(usage.input_tokens > 0 && usage.output_tokens > 0);
                Ok(reply)
            },
        )
        .await
        .expect("async dispatch");

    let handle = match outcome {
        ConsultDispatchOutcome::DispatchedAsync(h) => h,
        _ => panic!("expected urgent live dispatch"),
    };
    assert!(matches!(
        handle.ttl_action(),
        TtlWindowActionKind::FlushColdWindow | TtlWindowActionKind::FlushWarmHit
    ));

    let claim_kind = ClaimKind::try_new("safety-invariant").expect("claim kind");
    let fid_m2 = FindingId::try_new("live-p6-m2").expect("fid");
    let settled = handle
        .await_and_writeback(
            &coord,
            &fid_m2,
            &claim_kind,
            "mod-17::cow_uaf_guard",
        )
        .await
        .expect("settled live writeback");
    assert_eq!(settled.writeback.tier, WritebackTier::M2FrontierAdvisory);
    assert!(!settled.reply.oracle_verified);
    assert!(!settled.reply.finding_value.trim().is_empty());

    // 2. Local sound oracle promotes verified finding M2 -> M1 at epoch0
    let fid_m1 = FindingId::try_new("live-p6-m1-promoted").expect("fid");
    let promoted = gov
        .promote_advisory_with_oracle(&OraclePromotionRequest {
            consult_epoch: epoch0,
            finding_id: &fid_m1,
            claim_kind: &claim_kind,
            target_key: "mod-17::cow_uaf_guard",
            value: &settled.reply.finding_value,
            provider: &settled.reply.provider,
            verdict: &OracleVerdict::Verified {
                evidence_digest: "quint:shared_org_epoch_cas:ok".to_owned(),
            },
        })
        .await
        .expect("oracle promotion");
    assert_eq!(promoted.tier, WritebackTier::M1VerifiedPromoted);

    // 3. Query R* dynamically from Kontinuum and drive deltas until compaction bumps epoch
    let r_star = coord
        .optimal_epoch_period(4, 2048, 512)
        .await
        .expect("optimal_period")
        .optimal_period;
    assert!(r_star >= 1);
    let mut compacted_epoch = None;
    for step in 1..=r_star {
        let res = gov
            .record_delta_and_maybe_compact(
                4,
                2048,
                512,
                &format!("#+TITLE: Live Phase 6 Compacted Backbone (step {step})"),
            )
            .await
            .expect("delta step");
        if let CompactionOutcome::Compacted { response, .. } = res {
            compacted_epoch = Some(response.epoch);
            break;
        }
    }
    let epoch1 = compacted_epoch.expect("governor must compact at R*");
    assert_eq!(epoch1, epoch0 + 1);

    // 4. Stale epoch0 promotion after compaction must fail closed with RejectedStaleEpoch
    let fid_stale = FindingId::try_new("live-p6-stale").expect("fid");
    let stale = gov
        .promote_advisory_with_oracle(&OraclePromotionRequest {
            consult_epoch: epoch0,
            finding_id: &fid_stale,
            claim_kind: &claim_kind,
            target_key: "mod-08::epoch_cas",
            value: "stale pre-compaction advisory",
            provider: "deepseek",
            verdict: &OracleVerdict::Verified {
                evidence_digest: "stale-check".to_owned(),
            },
        })
        .await
        .expect("stale writeback");
    assert_eq!(stale.tier, WritebackTier::RejectedStaleEpoch);
    assert_eq!(stale.epoch, epoch1);
}
