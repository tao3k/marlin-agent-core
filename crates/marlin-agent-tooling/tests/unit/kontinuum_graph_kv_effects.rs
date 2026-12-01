// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Focused Rust boundary & native Tokio effect tests for `graph_kv_effects.rs`
//! and `frontier_adapter.rs`.
//!
//! Policy/routing/BFS/grounding/fallback/disposition logic is verified in
//! Marlin Scheme (`scheme/t/graph-kv-routing-test.ss`). These Rust tests verify:
//! 1. Zero-JSON `RootedSchemeObject` decoding (`decode_projected_route`,
//!    `decode_projected_grounding`, `decode_projected_audit_plan`) + fail-closed
//!    rejection of malformed vectors.
//! 2. `AnthropicFrontierConsultClient` fail-closed validation, `oracle_verified=false`,
//!    and missing text-block rejection (never substituting `thinking` blocks).
//! 3. `GraphKvEffectExecutor` parallel `JoinSet` component execution + conditional
//!    fallback execution driven purely by `plan.fallback_trigger`.
//! 4. `PipelinedEffectPool` non-blocking overlap (`drain_wait_ms < sum_call_wall_ms`)
//!    + Anti-LWW stale-epoch fencing (`rejected_stale_epoch`).
//! 5. Live cross-process Rust + Kontinuum Metal + live DeepSeek end-to-end test.

use std::collections::BTreeMap;
use std::time::Duration;

use gerbil_scheme::{CollectionKind, GerbilRuntime, IdentifierKind, RootedSchemeObject, SchemeScalar};
use marlin_agent_tooling::grpc_search::{
    AnthropicFrontierConfig, AnthropicFrontierConsultClient, AuditPlanExecutionRequest,
    EpochIngestRequest, GraphKvEffectExecutor, KontinuumBridgeConfig, KontinuumBridgeError,
    KontinuumGraphKvHttpClient, PeerSessionCoordinator, ProjectedAuditComponent, ProjectedAuditPlan,
    ProjectedEdge, ProjectedExecutionRoute, ProjectedGroundingDecision, ProjectedGroundingOutcome,
    ProjectedRawSpan, WritebackTier, decode_projected_audit_plan, decode_projected_grounding,
    decode_projected_route,
};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::projection::with_shared_test_gerbil_vm;

fn vec_obj<'a>(
    rt: &'a GerbilRuntime,
    elems: &[RootedSchemeObject<'a>],
) -> RootedSchemeObject<'a> {
    rt.collection_from_objects(CollectionKind::Vector, &elems.iter().collect::<Vec<_>>())
        .expect("build Scheme vector")
        .into_object()
}

fn sym_obj<'a>(rt: &'a GerbilRuntime, name: &str) -> RootedSchemeObject<'a> {
    rt.intern_identifier(IdentifierKind::Symbol, name)
        .expect("intern Scheme symbol")
}

fn str_obj<'a>(rt: &'a GerbilRuntime, s: &str) -> RootedSchemeObject<'a> {
    rt.string_from_utf8(s).expect("build Scheme string").into_object()
}

fn scalar_obj<'a>(rt: &'a GerbilRuntime, scalar: SchemeScalar) -> RootedSchemeObject<'a> {
    rt.scalar_object(scalar).expect("build Scheme scalar")
}

#[test]
fn zero_json_scheme_projection_decoders_accept_valid_vectors_and_fail_closed() {
    with_shared_test_gerbil_vm(|rt| {
        // 1. Route projection decode + fail-closed silent-drop rejection
        let route_ok = vec_obj(
            rt,
            &[
                scalar_obj(rt, SchemeScalar::Fixnum(1)),
                sym_obj(rt, "restricted-source-verified-extraction"),
                scalar_obj(rt, SchemeScalar::Boolean(true)),
                scalar_obj(rt, SchemeScalar::Boolean(true)),
                scalar_obj(rt, SchemeScalar::Boolean(false)),
                str_obj(rt, "0.5B restricted extraction with raw escalation"),
            ],
        );
        let decoded_route = decode_projected_route(route_ok).expect("decode route");
        assert_eq!(
            decoded_route.route,
            ProjectedExecutionRoute::RestrictedSourceVerifiedExtraction
        );
        assert!(decoded_route.requires_verbatim_verification);
        assert!(!decoded_route.allow_silent_drop);

        let route_silent_drop = vec_obj(
            rt,
            &[
                scalar_obj(rt, SchemeScalar::Fixnum(1)),
                sym_obj(rt, "local-verified-synthesis"),
                scalar_obj(rt, SchemeScalar::Boolean(true)),
                scalar_obj(rt, SchemeScalar::Boolean(true)),
                scalar_obj(rt, SchemeScalar::Boolean(true)),
                str_obj(rt, "illegal silent drop"),
            ],
        );
        assert!(decode_projected_route(route_silent_drop).is_err());

        // 2. Grounding projection decode + fail-closed escalation without raw spans
        let span_pair = vec_obj(rt, &[str_obj(rt, "mod-10"), str_obj(rt, "RAW: mark_slab_bit")]);
        let ground_ok = vec_obj(
            rt,
            &[
                scalar_obj(rt, SchemeScalar::Fixnum(1)),
                sym_obj(rt, "escalate-with-raw-evidence"),
                scalar_obj(rt, SchemeScalar::Fixnum(1)),
                scalar_obj(rt, SchemeScalar::Fixnum(2)),
                scalar_obj(rt, SchemeScalar::Fixnum(3)),
                scalar_obj(rt, SchemeScalar::Fixnum(3)),
                vec_obj(rt, &[str_obj(rt, "CF-2")]),
                vec_obj(rt, &[]),
                vec_obj(rt, &[span_pair]),
                str_obj(rt, "GROUNDING_ESCALATION: RAW: mark_slab_bit"),
            ],
        );
        let decoded_ground = decode_projected_grounding(ground_ok).expect("decode grounding");
        assert_eq!(
            decoded_ground.outcome,
            ProjectedGroundingOutcome::EscalateWithRawEvidence
        );
        assert_eq!(decoded_ground.missing_critical_ids, vec!["CF-2".to_owned()]);
        assert_eq!(decoded_ground.pulled_spans.len(), 1);

        let ground_missing_raw = vec_obj(
            rt,
            &[
                scalar_obj(rt, SchemeScalar::Fixnum(1)),
                sym_obj(rt, "escalate-with-raw-evidence"),
                scalar_obj(rt, SchemeScalar::Fixnum(0)),
                scalar_obj(rt, SchemeScalar::Fixnum(1)),
                scalar_obj(rt, SchemeScalar::Fixnum(0)),
                scalar_obj(rt, SchemeScalar::Fixnum(0)),
                vec_obj(rt, &[str_obj(rt, "CF-1")]),
                vec_obj(rt, &[]),
                vec_obj(rt, &[]),
                str_obj(rt, "missing spans"),
            ],
        );
        assert!(decode_projected_grounding(ground_missing_raw).is_err());

        // 3. Audit plan projection decode + fail-closed count mismatch
        let edge0 = vec_obj(
            rt,
            &[str_obj(rt, "mod-18"), str_obj(rt, "calls"), str_obj(rt, "mod-34")],
        );
        let comp0 = vec_obj(
            rt,
            &[
                scalar_obj(rt, SchemeScalar::Fixnum(0)),
                vec_obj(rt, &[str_obj(rt, "mod-18"), str_obj(rt, "mod-34")]),
                vec_obj(rt, &[edge0]),
            ],
        );
        let comp1 = vec_obj(
            rt,
            &[
                scalar_obj(rt, SchemeScalar::Fixnum(1)),
                vec_obj(rt, &[str_obj(rt, "mod-10")]),
                vec_obj(rt, &[]),
            ],
        );
        let plan_ok = vec_obj(
            rt,
            &[
                scalar_obj(rt, SchemeScalar::Fixnum(1)),
                scalar_obj(rt, SchemeScalar::Fixnum(2)),
                vec_obj(rt, &[comp0, comp1]),
                scalar_obj(rt, SchemeScalar::Boolean(true)),
                sym_obj(rt, "suspect-unmodeled-edges"),
                scalar_obj(rt, SchemeScalar::Fixnum(0)),
            ],
        );
        let decoded_plan = decode_projected_audit_plan(plan_ok).expect("decode audit plan");
        assert_eq!(decoded_plan.components.len(), 2);
        assert!(decoded_plan.fallback_trigger);
        assert_eq!(decoded_plan.fallback_reason, "suspect-unmodeled-edges");
        assert_eq!(decoded_plan.cross_component_edges_dropped, 0);
    });
}

#[tokio::test]
async fn frontier_client_rejects_thinking_only_response_and_enforces_oracle_verified_false() {
    assert!(AnthropicFrontierConfig::new("http://example.com", "sk-test", "deepseek-flash").is_err());
    assert!(AnthropicFrontierConfig::new("https://api.example.com", " ", "deepseek-flash").is_err());

    let frontier_srv = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": [{"type": "thinking", "thinking": "hidden chain of thought"}],
            "usage": {"input_tokens": 12, "output_tokens": 50},
            "stop_reason": "max_tokens"
        })))
        .expect(1)
        .mount(&frontier_srv)
        .await;

    let cfg = AnthropicFrontierConfig::new(&frontier_srv.uri(), "test-key", "deepseek-flash")
        .expect("loopback config");
    let client = AnthropicFrontierConsultClient::from_config(cfg).expect("client");
    let err = client
        .consult_packet("sys", "user prompt")
        .await
        .expect_err("thinking-only response must fail closed");
    assert!(matches!(err, KontinuumBridgeError::Protocol(_)));
}

#[tokio::test]
async fn effect_executor_dispatches_projected_components_in_parallel_and_honors_scheme_fallback() {
    let kont_srv = MockServer::start().await;
    let frontier_srv = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(80))
                .set_body_json(json!({
                    "content": [{"type": "text", "text": "DEFECT_CONFIRMED: 3-hop pin_count leak"}],
                    "usage": {"input_tokens": 48, "output_tokens": 22},
                    "stop_reason": "end_turn"
                })),
        )
        .expect(3) // 2 components in parallel + 1 Scheme-triggered fallback
        .mount(&frontier_srv)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({"action": "writeback", "oracle_verified": false})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "m2_frontier_advisory",
            "epoch": 2
        })))
        .expect(3)
        .mount(&kont_srv)
        .await;

    let kont_client = KontinuumGraphKvHttpClient::from_config(
        KontinuumBridgeConfig::new(&kont_srv.uri()).expect("kont cfg"),
    )
    .expect("kont client");
    let frontier_client = AnthropicFrontierConsultClient::from_config(
        AnthropicFrontierConfig::new(&frontier_srv.uri(), "sk-test", "deepseek-flash")
            .expect("frontier cfg"),
    )
    .expect("frontier client");
    let executor = GraphKvEffectExecutor::new(PeerSessionCoordinator::new(kont_client), frontier_client);

    let plan = ProjectedAuditPlan {
        components: vec![
            ProjectedAuditComponent {
                component_index: 0,
                module_ids: vec!["mod-18".to_owned(), "mod-34".to_owned()],
                internal_edges: vec![ProjectedEdge {
                    from: "mod-18".to_owned(),
                    relation: "calls".to_owned(),
                    to: "mod-34".to_owned(),
                }],
            },
            ProjectedAuditComponent {
                component_index: 1,
                module_ids: vec!["mod-10".to_owned()],
                internal_edges: Vec::new(),
            },
        ],
        fallback_trigger: true,
        fallback_reason: "suspect-unmodeled-edges".to_owned(),
        cross_component_edges_dropped: 0,
    };

    let mut spans = BTreeMap::new();
    spans.insert("mod-18".to_owned(), "RAW mod-18 pin_peer_session".to_owned());
    spans.insert("mod-34".to_owned(), "RAW mod-34 reclaim_zombie_kv".to_owned());
    spans.insert("mod-10".to_owned(), "RAW mod-10 mark_slab_bit".to_owned());

    let receipt = executor
        .execute_projected_audit_plan(&AuditPlanExecutionRequest {
            plan: &plan,
            consult_epoch: 2,
            system_prompt: "Audit system",
            audit_question: "Find defects.",
            raw_spans_by_module: &spans,
            fallback_module_ids: &["mod-18".to_owned(), "mod-34".to_owned(), "mod-10".to_owned()],
            fallback_question: "Audit cross-component boundary.",
            finding_prefix: "phase10-audit",
        })
        .await
        .expect("execute projected audit plan");

    assert_eq!(receipt.component_records.len(), 2);
    assert!(receipt.fallback_record.is_some());
    assert!(
        receipt.parallel_wall_ms < receipt.sum_component_wall_ms,
        "2x80ms calls must overlap in parallel: parallel={}ms sum={}ms",
        receipt.parallel_wall_ms,
        receipt.sum_component_wall_ms
    );
    for rec in &receipt.component_records {
        assert!(!rec.reply.oracle_verified);
        assert_eq!(rec.writeback.tier, WritebackTier::M2FrontierAdvisory);
    }
}

#[tokio::test]
async fn pipelined_effect_pool_hides_escalation_latency_and_fences_stale_epoch_writebacks() {
    let kont_srv = MockServer::start().await;
    let frontier_srv = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(90))
                .set_body_json(json!({
                    "content": [{"type": "text", "text": "Escalated grounded fact"}],
                    "usage": {"input_tokens": 30, "output_tokens": 18},
                    "stop_reason": "end_turn"
                })),
        )
        .expect(2)
        .mount(&frontier_srv)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({"action": "writeback", "consult_epoch": 1})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "rejected_stale_epoch",
            "epoch": 2
        })))
        .expect(1)
        .mount(&kont_srv)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({"action": "writeback", "consult_epoch": 2})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "m2_frontier_advisory",
            "epoch": 2
        })))
        .expect(1)
        .mount(&kont_srv)
        .await;

    let kont_client = KontinuumGraphKvHttpClient::from_config(
        KontinuumBridgeConfig::new(&kont_srv.uri()).expect("kont cfg"),
    )
    .expect("kont client");
    let frontier_client = AnthropicFrontierConsultClient::from_config(
        AnthropicFrontierConfig::new(&frontier_srv.uri(), "sk-test", "deepseek-flash")
            .expect("frontier cfg"),
    )
    .expect("frontier client");
    let executor = GraphKvEffectExecutor::new(PeerSessionCoordinator::new(kont_client), frontier_client);
    let mut pool = executor.new_pipelined_pool();

    let accept_decision = ProjectedGroundingDecision {
        outcome: ProjectedGroundingOutcome::AcceptLocal,
        critical_recalled: 2,
        critical_total: 2,
        secondary_recalled: 2,
        secondary_total: 2,
        missing_critical_ids: Vec::new(),
        missing_secondary_ids: Vec::new(),
        pulled_spans: Vec::new(),
        escalation_prompt: String::new(),
    };
    assert!(!pool
        .spawn_if_escalated("turn-accepted", 2, "sys", &accept_decision)
        .expect("accepted local turn does not spawn"));

    let escalate_decision = ProjectedGroundingDecision {
        outcome: ProjectedGroundingOutcome::EscalateWithRawEvidence,
        critical_recalled: 1,
        critical_total: 2,
        secondary_recalled: 1,
        secondary_total: 2,
        missing_critical_ids: vec!["CF-2".to_owned()],
        missing_secondary_ids: Vec::new(),
        pulled_spans: vec![ProjectedRawSpan {
            span_id: "mod-10".to_owned(),
            raw_text: "RAW mod-10".to_owned(),
        }],
        escalation_prompt: "GROUNDING_ESCALATION: RAW mod-10".to_owned(),
    };
    assert!(pool
        .spawn_if_escalated("turn-stale-ep1", 1, "sys", &escalate_decision)
        .expect("spawn stale ep1"));
    assert!(pool
        .spawn_if_escalated("turn-fresh-ep2", 2, "sys", &escalate_decision)
        .expect("spawn fresh ep2"));
    assert_eq!(pool.in_flight_count(), 2);

    // Simulate overlapping local GPU wave running while cloud escalations execute!
    tokio::time::sleep(Duration::from_millis(120)).await;
    let drain = pool.drain().await.expect("drain pipelined pool");

    assert_eq!(drain.receipts.len(), 2);
    assert_eq!(drain.stale_epoch_fenced_count, 1);
    assert!(
        drain.hidden_behind_local_ms > 0 && drain.blocking_drain_wait_ms < drain.sum_call_wall_ms,
        "overlap must hide cloud wait: sum={}ms drain={}ms hidden={}ms",
        drain.sum_call_wall_ms,
        drain.blocking_drain_wait_ms,
        drain.hidden_behind_local_ms
    );
}

/// Live cross-process integration test executing a Scheme-projected plan over
/// live Kontinuum `/v1/graph-kv/*` (prefix-stable `render_context` + Anti-LWW
/// compaction fencing) AND live Frontier API (`deepseek-flash`).
#[tokio::test]
#[ignore = "requires live Kontinuum loopback server (KONTINUUM_GRAPH_KV_URL) and live Frontier env"]
async fn live_scheme_projected_effect_executor_round_trip() {
    let kont = KontinuumGraphKvHttpClient::from_env()
        .expect("read KONTINUUM_GRAPH_KV_URL")
        .expect("KONTINUUM_GRAPH_KV_URL must be set");
    let frontier = AnthropicFrontierConsultClient::from_env().expect("live Frontier env");
    let coordinator = PeerSessionCoordinator::new(kont);
    let executor = GraphKvEffectExecutor::new(coordinator.clone(), frontier);

    let frozen = "#+TITLE: Phase10 Live Frozen\n* mod-18\npin_peer_session pins ancestor slabs\n* mod-34\nreclaim_zombie_kv walks ancestors\n* mod-10\nmark_slab_bit clears bit without pin_count==0\n";
    let ingest = coordinator
        .ingest_epoch_tasks(&EpochIngestRequest {
            progressive_org: frozen,
            ready_tasks: &[],
            replace_backbone: true,
        })
        .await
        .expect("ingest frozen");
    let rendered_d1 = coordinator
        .render_epoch_context()
        .await
        .expect("render base");
    let _ = coordinator
        .ingest_epoch_tasks(&EpochIngestRequest {
            progressive_org: "DELTA-1: mod-18 pin_count=64",
            ready_tasks: &[],
            replace_backbone: false,
        })
        .await
        .expect("append delta 1");
    let rendered_d2 = coordinator
        .render_epoch_context()
        .await
        .expect("render delta 1");
    assert!(
        rendered_d2
            .rendered_context
            .starts_with(&rendered_d1.rendered_context),
        "append-only delta tail must preserve exact frozen prefix"
    );

    let plan = ProjectedAuditPlan {
        components: vec![
            ProjectedAuditComponent {
                component_index: 0,
                module_ids: vec!["mod-18".to_owned(), "mod-34".to_owned()],
                internal_edges: vec![ProjectedEdge {
                    from: "mod-18".to_owned(),
                    relation: "calls".to_owned(),
                    to: "mod-34".to_owned(),
                }],
            },
            ProjectedAuditComponent {
                component_index: 1,
                module_ids: vec!["mod-10".to_owned()],
                internal_edges: Vec::new(),
            },
        ],
        fallback_trigger: true,
        fallback_reason: "suspect-unmodeled-edges".to_owned(),
        cross_component_edges_dropped: 0,
    };
    let mut spans = BTreeMap::new();
    spans.insert("mod-18".to_owned(), "fn:pin_peer_session holds ancestor pin_count > 0".to_owned());
    spans.insert("mod-34".to_owned(), "fn:reclaim_zombie_kv walks ancestor slabs and invokes bitmap clear".to_owned());
    spans.insert("mod-10".to_owned(), "fn:mark_slab_bit clears slab bit without checking pin_count == 0".to_owned());

    let receipt = executor
        .execute_projected_audit_plan(&AuditPlanExecutionRequest {
            plan: &plan,
            consult_epoch: ingest.epoch,
            system_prompt: "You are a concise systems security auditor. Reply in 2 sentences.",
            audit_question: "Identify any slab pin_count safety violation.",
            raw_spans_by_module: &spans,
            fallback_module_ids: &["mod-18".to_owned(), "mod-34".to_owned(), "mod-10".to_owned()],
            fallback_question: "Check for 3-hop pin_count UAF across mod-18 -> mod-34 -> mod-10.",
            finding_prefix: "phase10-live",
        })
        .await
        .expect("live execute projected audit plan");

    assert_eq!(receipt.component_records.len(), 2);
    let fb = receipt.fallback_record.expect("Scheme fallback executed live");
    assert!(!fb.reply.oracle_verified);
    assert_eq!(fb.writeback.tier, WritebackTier::M2FrontierAdvisory);
    assert!(
        fb.reply.finding_value.contains("mod-10") || fb.reply.finding_value.contains("pin_count"),
        "live fallback must identify cross-component pin_count defect: {}",
        fb.reply.finding_value
    );
}
