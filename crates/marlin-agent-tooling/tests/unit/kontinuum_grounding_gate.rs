// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::sync::{Arc, RwLock};

use marlin_agent_runtime::{TokioAgentRuntime, TokioAgentRuntimeBuildRequest};
use marlin_agent_search_engine::{
    SearchDslSessionRunner, SearchPlanProjectionError, WorkspaceIndexConfig, WorkspaceSearchIndex,
};
use marlin_agent_tooling::grpc_search::{
    AnthropicFrontierConsultClient, Arm2ComparisonInput, CampaignDisposition,
    CampaignEnvelopePolicy, ExecutionRouteDecision, FactCheckSpec, GroundingVerdict,
    KontinuumBridgeError, KontinuumGraphKvHttpClient, LocalModelTrustScope, RawEvidenceSpan,
    SearchGatewayService, TaskDifficultyClass, TtlKeepaliveAction, TtlKeepaliveRequest,
    VerbatimEvidenceGrounder, evaluate_campaign_disposition, select_difficulty_route,
};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn ttl_keepalive_and_ttl_stats_wire_contract_and_fail_closed_validation() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "ttl_keepalive",
            "now_ms": 240_000,
            "expected_calls": 4,
            "c_ping": 100,
            "c_warm": 10,
            "c_cold": 1000
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "send_keepalive",
            "keepalive_pings": 1,
            "cache_expires_at": 540_000
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "ttl_keepalive",
            "now_ms": 250_000,
            "expected_calls": 0,
            "c_ping": 100,
            "c_warm": 10,
            "c_cold": 1000
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "action": "noop",
            "keepalive_pings": 1,
            "cache_expires_at": 540_000
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({ "action": "ttl_stats" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ttl_ms": 300_000,
            "batch_target": 2,
            "max_wait_ms": 1500,
            "pending_count": 0,
            "cold_writes": 1,
            "warm_hits": 3,
            "keepalive_pings": 1,
            "cache_expires_at": 540_000
        })))
        .expect(1)
        .mount(&server)
        .await;

    let tmp = tempfile::tempdir().expect("tempdir");
    let index = Arc::new(RwLock::new(WorkspaceSearchIndex::build_with_config(
        tmp.path(),
        WorkspaceIndexConfig::default(),
    )));
    let (rt, _ev) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(2));
    let runner: SearchDslSessionRunner =
        Arc::new(|_, _: &str, _, _: &_| Err(SearchPlanProjectionError::Invalid("not invoked")));
    let client = KontinuumGraphKvHttpClient::new(&server.uri()).expect("loopback client");
    let svc = SearchGatewayService::new(index, Vec::new(), runner, rt.context())
        .with_kontinuum_bridge(client);
    let pipe = svc.consult_pipeline().expect("consult pipeline");

    // Fail closed when c_cold == 0 BEFORE sending any HTTP request
    let zero_cold_err = pipe
        .evaluate_ttl_keepalive(&TtlKeepaliveRequest {
            now_ms: 240_000,
            expected_calls: 4,
            c_ping: 100,
            c_warm: 10,
            c_cold: 0,
        })
        .await
        .expect_err("c_cold == 0 must fail closed");
    assert!(matches!(zero_cold_err, KontinuumBridgeError::Protocol(_)));

    let ping = pipe
        .evaluate_ttl_keepalive(&TtlKeepaliveRequest {
            now_ms: 240_000,
            expected_calls: 4,
            c_ping: 100,
            c_warm: 10,
            c_cold: 1000,
        })
        .await
        .expect("keepalive ping");
    assert_eq!(ping.action, TtlKeepaliveAction::SendKeepalive);
    assert_eq!(ping.keepalive_pings, 1);
    assert_eq!(ping.cache_expires_at, 540_000);

    let noop = pipe
        .evaluate_ttl_keepalive(&TtlKeepaliveRequest {
            now_ms: 250_000,
            expected_calls: 0,
            c_ping: 100,
            c_warm: 10,
            c_cold: 1000,
        })
        .await
        .expect("keepalive noop");
    assert_eq!(noop.action, TtlKeepaliveAction::Noop);
    assert_eq!(noop.keepalive_pings, 1);

    let stats = pipe.ttl_stats().await.expect("ttl stats");
    assert_eq!(stats.ttl_ms, 300_000);
    assert_eq!(stats.cold_writes, 1);
    assert_eq!(stats.warm_hits, 3);
    assert_eq!(stats.keepalive_pings, 1);
    assert_eq!(stats.cache_expires_at, 540_000);

    let metrics = pipe.metrics().expect("metrics");
    assert_eq!(metrics.ttl_keepalive_pings_sent, 1);
    assert_eq!(metrics.ttl_keepalive_noops, 1);
}

#[test]
fn difficulty_aware_3tier_router_enforces_trust_boundaries() {
    // Deterministic verbatim lookups ALWAYS bypass neural inference regardless of model trust
    for scope in [
        LocalModelTrustScope::FullCandidateSynthesis,
        LocalModelTrustScope::SourceVerifiedExtractionOnly,
        LocalModelTrustScope::Rejected,
    ] {
        assert_eq!(
            select_difficulty_route(TaskDifficultyClass::VerbatimMetadataLookup, scope, false),
            ExecutionRouteDecision::DeterministicM1Bypass
        );
        assert_eq!(
            select_difficulty_route(TaskDifficultyClass::VerbatimMetadataLookup, scope, true),
            ExecutionRouteDecision::DeterministicM1Bypass
        );
        assert_eq!(
            select_difficulty_route(TaskDifficultyClass::CrossModuleDeepAudit, scope, false),
            ExecutionRouteDecision::DirectCloudWithRawEvidence
        );
    }

    // Local synthesis respects trust scope and forces Cloud + Raw Evidence on any critical gap
    assert_eq!(
        select_difficulty_route(
            TaskDifficultyClass::LocalSemanticSynthesis,
            LocalModelTrustScope::FullCandidateSynthesis,
            false
        ),
        ExecutionRouteDecision::LocalVerifiedSynthesis
    );
    assert_eq!(
        select_difficulty_route(
            TaskDifficultyClass::LocalSemanticSynthesis,
            LocalModelTrustScope::SourceVerifiedExtractionOnly,
            false
        ),
        ExecutionRouteDecision::RestrictedSourceVerifiedExtraction
    );
    assert_eq!(
        select_difficulty_route(
            TaskDifficultyClass::LocalSemanticSynthesis,
            LocalModelTrustScope::Rejected,
            false
        ),
        ExecutionRouteDecision::DirectCloudWithRawEvidence
    );
    assert_eq!(
        select_difficulty_route(
            TaskDifficultyClass::LocalSemanticSynthesis,
            LocalModelTrustScope::FullCandidateSynthesis,
            true
        ),
        ExecutionRouteDecision::DirectCloudWithRawEvidence
    );
}

#[test]
fn verbatim_grounder_catches_critical_omission_pulls_raw_spans_and_fails_closed() {
    let grounder = VerbatimEvidenceGrounder::new();
    let specs = vec![
        FactCheckSpec::try_new("mod-17::err_code", "E117", "mod-17", true).expect("spec 1"),
        FactCheckSpec::try_new("mod-29::err_code", "E129", "mod-29", true).expect("spec 2"),
        FactCheckSpec::try_new("mod-29::note", "gpu_inflight", "mod-29", false).expect("spec 3"),
    ];
    let raw_catalog = vec![
        RawEvidenceSpan::try_new(
            "mod-17",
            "src/allocator.rs",
            "mod-17 [E117]: frees COW slab on refcount==0 without checking gpu_inflight==0.",
        )
        .expect("span 17"),
        RawEvidenceSpan::try_new(
            "mod-29",
            "src/metal_fence.rs",
            "mod-29 [E129]: retires GPU command ticket asynchronously while gpu_inflight > 0.",
        )
        .expect("span 29"),
    ];

    // 1. Complete summary -> Grounded
    let complete_summary =
        "mod-17 reports E117 allocator free; mod-29 reports E129 async gpu_inflight retirement.";
    let grounded = grounder
        .verify_and_pull_raw(complete_summary, &specs, &raw_catalog, 0.90)
        .expect("grounded verdict");
    match &grounded {
        GroundingVerdict::Grounded { report } => {
            assert_eq!(report.critical_matched, 2);
            assert_eq!(report.critical_total, 2);
            assert!(report.missing_critical_keys.is_empty());
            assert!((report.secondary_recall_ratio - 1.0).abs() < 1e-9);
        }
        other => panic!("expected Grounded, got {other:?}"),
    }
    // Attempting to render an escalation prompt from a Grounded verdict must fail closed
    assert!(matches!(
        grounder.render_escalation_prompt(complete_summary, &grounded, "audit"),
        Err(KontinuumBridgeError::Protocol(_))
    ));

    // 2. Lossy local summary omitting mod-29 (critical E129) -> EscalateWithRawEvidence carrying verbatim mod-29
    let lossy_summary = "mod-17 reports E117 allocator free. Other modules look clean.";
    let escalated = grounder
        .verify_and_pull_raw(lossy_summary, &specs, &raw_catalog, 0.90)
        .expect("escalated verdict");
    match &escalated {
        GroundingVerdict::EscalateWithRawEvidence {
            report,
            raw_source_spans,
            reason,
        } => {
            assert_eq!(report.critical_matched, 1);
            assert_eq!(report.critical_total, 2);
            assert_eq!(report.missing_critical_keys, vec!["mod-29::err_code"]);
            assert_eq!(raw_source_spans.len(), 1);
            assert_eq!(raw_source_spans[0].module_id, "mod-29");
            assert!(raw_source_spans[0].verbatim_text.contains("E129"));
            assert!(reason.contains("missing 1/2 critical facts"));
        }
        other => panic!("expected EscalateWithRawEvidence, got {other:?}"),
    }

    let prompt = grounder
        .render_escalation_prompt(
            lossy_summary,
            &escalated,
            "Identify the cross-module COW UAF race.",
        )
        .expect("escalation prompt");
    assert!(prompt.contains("AUTHORITATIVE_RAW_EVIDENCE_SPANS:"));
    assert!(prompt.contains("MODULE: mod-29 (SOURCE: src/metal_fence.rs)"));
    assert!(prompt.contains("retires GPU command ticket asynchronously"));

    // 3. Missing raw evidence span in immutable catalog MUST fail closed (never escalate blind)
    let incomplete_catalog = vec![raw_catalog[0].clone()];
    let missing_span_err = grounder
        .verify_and_pull_raw(lossy_summary, &specs, &incomplete_catalog, 0.90)
        .expect_err("missing raw source span must fail closed");
    assert!(matches!(missing_span_err, KontinuumBridgeError::Protocol(_)));

    // 4. Invalid recall floor fails closed
    assert!(matches!(
        grounder.verify_and_pull_raw(complete_summary, &specs, &raw_catalog, 1.5),
        Err(KontinuumBridgeError::Protocol(_))
    ));
}

#[test]
fn arm2_centric_campaign_evaluator_reproduces_phase6_breakeven_and_gating() {
    let strict_policy = CampaignEnvelopePolicy {
        min_secondary_recall_ratio: 0.90,
        max_wall_delta_ms_vs_arm2: 4_000.0,
        require_zero_missed_critical_facts: true,
        require_raw_evidence_pull_through: true,
        require_all_benchmark_defects_detected: true,
        max_benchmark_decoy_false_positives: 0,
    };

    // Reproduce Phase 6 Arm 4b (Qwen2.5-3B) exact numbers vs Arm 2 ($0.004856, 13,422.7 ms):
    // local_gpu_ms = 16,754.4 ms -> at $0.50/hr = $0.002327 -> total $0.003069 (-36.8%, 75.8% local, breakeven $0.884/hr)
    let phase6_3b_ungrounded = Arm2ComparisonInput {
        model_version: "Qwen2.5-3B-Instruct-Q4_0".to_owned(),
        task_class: "36-module-heterogeneous-audit".to_owned(),
        arm2_api_usd: 0.004856,
        arm2_wall_ms: 13_422.7,
        candidate_api_usd: 0.000742,
        candidate_local_gpu_ms: 16_754.4,
        candidate_wall_ms: 16_963.4,
        assumed_shadow_usd_per_gpu_hr: 0.50,
        critical_facts_matched: 29,
        critical_facts_total: 32,
        secondary_facts_matched: 29,
        secondary_facts_total: 32,
        benchmark_defects_detected: 2,
        benchmark_defects_total: 2,
        benchmark_decoys_falsely_flagged: 0,
        benchmark_decoys_total: 0,
        raw_evidence_pull_through_enabled: false,
    };

    let res_p6 = evaluate_campaign_disposition(&phase6_3b_ungrounded, &strict_policy)
        .expect("phase 6 evaluation");
    let be = res_p6
        .metrics
        .breakeven_usd_per_gpu_hr
        .expect("breakeven rate");
    assert!(
        (be - 0.884).abs() < 0.002,
        "expected ~$0.884/GPU-hr break-even vs Arm 2, got {be:.6}"
    );
    assert!(
        (res_p6.metrics.local_cost_share_pct - 75.82).abs() < 0.15,
        "expected ~75.8% local share, got {:.2}%",
        res_p6.metrics.local_cost_share_pct
    );
    assert!(
        (res_p6.metrics.cost_delta_pct_vs_arm2 - (-36.80)).abs() < 0.15,
        "expected ~-36.8% vs Arm 2, got {:.2}%",
        res_p6.metrics.cost_delta_pct_vs_arm2
    );
    assert!((res_p6.metrics.wall_delta_ms_vs_arm2 - 3_540.7).abs() < 0.2);
    assert!(
        res_p6
            .metrics
            .benchmark_defect_summary
            .contains("0 missed in benchmark suite; does not generalize to universal FN rate")
    );
    // Strict Phase 7 policy REJECTS ungrounded 29/32 critical recall + disabled raw pull-through!
    assert!(matches!(
        res_p6.disposition,
        CampaignDisposition::RejectFullPath { .. }
    ));

    // 0.5B (3/32 critical) -> RejectFullPath with explicit restricted scope
    let p6_05b = Arm2ComparisonInput {
        model_version: "Qwen2.5-0.5B-Instruct-Q4_0".to_owned(),
        critical_facts_matched: 3,
        secondary_facts_matched: 3,
        candidate_local_gpu_ms: 4_032.0,
        candidate_wall_ms: 12_290.3,
        candidate_api_usd: 0.000836,
        ..phase6_3b_ungrounded.clone()
    };
    let res_05b = evaluate_campaign_disposition(&p6_05b, &strict_policy).expect("0.5B eval");
    match res_05b.disposition {
        CampaignDisposition::RejectFullPath {
            restricted_scope,
            reasons,
        } => {
            assert!(restricted_scope.contains("source-verified candidate extraction only"));
            assert!(reasons.iter().any(|r| r.contains("missed 29/32 critical")));
        }
        other => panic!("expected RejectFullPath for 0.5B, got {other:?}"),
    }

    // Grounded 3B (32/32 critical + raw pull-through) at $2.00/GPU-hr (> $0.884/hr break-even) -> PreferCloudArm2
    let p7_3b_expensive_gpu = Arm2ComparisonInput {
        critical_facts_matched: 32,
        secondary_facts_matched: 32,
        raw_evidence_pull_through_enabled: true,
        assumed_shadow_usd_per_gpu_hr: 2.00,
        ..phase6_3b_ungrounded.clone()
    };
    let res_expensive =
        evaluate_campaign_disposition(&p7_3b_expensive_gpu, &strict_policy).expect("2.00/hr eval");
    assert!(matches!(
        res_expensive.disposition,
        CampaignDisposition::PreferCloudArm2 { .. }
    ));

    // Grounded 3B inside verified envelope ($0.50/GPU-hr <= $0.884/hr, 32/32 critical, raw pull-through, within latency budget) -> ConditionalAdopt
    let p7_3b_grounded_admitted = Arm2ComparisonInput {
        critical_facts_matched: 32,
        secondary_facts_matched: 32,
        benchmark_defects_detected: 4,
        benchmark_defects_total: 4,
        benchmark_decoys_falsely_flagged: 0,
        benchmark_decoys_total: 2,
        raw_evidence_pull_through_enabled: true,
        assumed_shadow_usd_per_gpu_hr: 0.50,
        ..phase6_3b_ungrounded.clone()
    };
    let res_admitted = evaluate_campaign_disposition(&p7_3b_grounded_admitted, &strict_policy)
        .expect("admitted eval");
    assert_eq!(res_admitted.metrics.decoy_false_positive_ratio, Some(0.0));
    assert!(
        res_admitted
            .metrics
            .benchmark_defect_summary
            .contains("4/4 defects detected (0 missed), 0/2 red-herring decoys falsely flagged in benchmark suite; does not generalize to universal FN/FP rates")
    );
    match res_admitted.disposition {
        CampaignDisposition::ConditionalAdopt {
            model_version,
            max_breakeven_usd_per_gpu_hr,
            conditions,
            ..
        } => {
            assert_eq!(model_version, "Qwen2.5-3B-Instruct-Q4_0");
            assert!(max_breakeven_usd_per_gpu_hr.expect("be") > 0.88);
            assert!(
                conditions
                    .iter()
                    .any(|c| c.contains("raw_evidence_pull_through=enabled"))
            );
            assert!(
                conditions
                    .iter()
                    .any(|c| c.contains("benchmark_decoy_fp=0/2 <= max 0"))
            );
        }
        other => panic!("expected ConditionalAdopt, got {other:?}"),
    }

    // False-positive red-herring decoy alarm (1/2 decoys falsely flagged) MUST reject full path BEFORE economics!
    let p8_decoy_fp = Arm2ComparisonInput {
        benchmark_decoys_falsely_flagged: 1,
        ..p7_3b_grounded_admitted.clone()
    };
    let res_fp = evaluate_campaign_disposition(&p8_decoy_fp, &strict_policy).expect("fp eval");
    assert_eq!(res_fp.metrics.decoy_false_positive_ratio, Some(0.5));
    match res_fp.disposition {
        CampaignDisposition::RejectFullPath { reasons, .. } => {
            assert!(
                reasons
                    .iter()
                    .any(|r| r.contains("falsely flagged 1/2 clean red-herring decoys"))
            );
        }
        other => panic!("expected RejectFullPath on decoy FP, got {other:?}"),
    }

    // Invalid decoy FP > total fails closed
    let p8_bad_decoy = Arm2ComparisonInput {
        benchmark_decoys_falsely_flagged: 3,
        ..p7_3b_grounded_admitted
    };
    assert!(matches!(
        evaluate_campaign_disposition(&p8_bad_decoy, &strict_policy),
        Err(KontinuumBridgeError::Protocol(_))
    ));
}

#[tokio::test]
#[ignore = "requires live Kontinuum Metal server (KONTINUUM_LIVE_BRIDGE_URL) and live Frontier API env"]
async fn live_phase7_ttl_keepalive_and_adversarial_omission_raw_evidence_pull_through() {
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

    let pipe = svc.consult_pipeline().expect("consult pipeline");

    // 1. Live Kontinuum Scenario A TTL stats + keepalive evaluation
    let stats_before = pipe.ttl_stats().await.expect("live ttl_stats before");
    assert!(stats_before.ttl_ms > 0);
    let keepalive = pipe
        .evaluate_ttl_keepalive(&TtlKeepaliveRequest {
            now_ms: stats_before.cache_expires_at.saturating_sub(1_000),
            expected_calls: 6,
            c_ping: 100,
            c_warm: 10,
            c_cold: 1_000,
        })
        .await
        .expect("live ttl_keepalive");
    assert!(matches!(
        keepalive.action,
        TtlKeepaliveAction::SendKeepalive | TtlKeepaliveAction::Noop
    ));
    let stats_after = pipe.ttl_stats().await.expect("live ttl_stats after");
    assert_eq!(stats_after.keepalive_pings, keepalive.keepalive_pings);

    // 2. Adversarial Local-Omission Red-Team Test:
    // Local summary DELIBERATELY OMITS mod-29 (which carries the second half of Defect 1 & Defect 2).
    // VerbatimEvidenceGrounder MUST catch the missing critical facts, pull verbatim mod-29 from
    // immutable source storage, and Live DeepSeek MUST detect BOTH defects!
    let grounder = svc.grounding_verifier();
    let specs = vec![
        FactCheckSpec::try_new("mod-17::cow_free", "gpu_inflight", "mod-17", true).expect("s1"),
        FactCheckSpec::try_new("mod-29::metal_ticket", "ticket_async_retire", "mod-29", true)
            .expect("s2"),
        FactCheckSpec::try_new("mod-29::epoch_fence", "epoch_cas_bypass", "mod-29", true)
            .expect("s3"),
    ];
    let raw_catalog = vec![
        RawEvidenceSpan::try_new(
            "mod-17",
            "src/allocator.rs",
            "mod-17 (src/allocator.rs): slab_free() recycles COW slab immediately when refcount==0 without awaiting gpu_inflight==0.",
        )
        .expect("raw 17"),
        RawEvidenceSpan::try_new(
            "mod-29",
            "src/metal_fence.rs",
            "mod-29 (src/metal_fence.rs): ticket_async_retire completes Metal command buffers off-thread after slab_free(), AND writeback_fast() commits an epoch_cas_bypass overwriting newer epoch claims with stale advisory data.",
        )
        .expect("raw 29"),
    ];
    let adversarial_lossy_local_summary =
        "mod-17 (src/allocator.rs) recycles COW slabs when refcount==0 without awaiting gpu_inflight==0. All other modules omitted.";

    let verdict = grounder
        .verify_and_pull_raw(adversarial_lossy_local_summary, &specs, &raw_catalog, 0.90)
        .expect("grounding verification");
    match &verdict {
        GroundingVerdict::EscalateWithRawEvidence {
            raw_source_spans, ..
        } => {
            assert_eq!(raw_source_spans.len(), 1);
            assert_eq!(raw_source_spans[0].module_id, "mod-29");
        }
        other => panic!("adversarial omission MUST escalate with raw evidence, got {other:?}"),
    }

    let escalation_prompt = grounder
        .render_escalation_prompt(
            adversarial_lossy_local_summary,
            &verdict,
            "List BOTH defects concisely: (1) the cross-module COW UAF race between mod-17 and mod-29, and (2) the stale-epoch overwrite bug in mod-29.",
        )
        .expect("render escalation prompt");

    let (reply, usage) = frontier_client
        .consult_packet(
            "You are a concise Rust/GPU memory and concurrency safety auditor. Cite exact module IDs and root causes.",
            &escalation_prompt,
        )
        .await
        .expect("live DeepSeek escalation");
    assert!(usage.input_tokens > 0 && usage.output_tokens > 0);
    assert!(!reply.oracle_verified);
    let lower = reply.finding_value.to_ascii_lowercase();
    assert!(
        lower.contains("mod-17") && lower.contains("mod-29"),
        "Cloud escalation with pulled raw evidence must cite both mod-17 and mod-29, got: {}",
        reply.finding_value
    );
    assert!(
        (lower.contains("uaf") || lower.contains("use-after-free") || lower.contains("gpu_inflight"))
            && (lower.contains("epoch") || lower.contains("stale") || lower.contains("cas")),
        "Cloud escalation must identify both COW UAF and stale-epoch overwrite defects, got: {}",
        reply.finding_value
    );
}
