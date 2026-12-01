// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! End-to-end tests for [`GroundedConsultationExecutor`] covering offline
//! wiremock closed-loop orchestration (M1 bypass, local grounded accept,
//! lossy-local raw-evidence escalation + Anti-LWW writeback + stale-epoch
//! rejection, direct cloud raw-evidence audit, oracle M1 promotion, and
//! dynamic `R*` compaction) plus a live cross-process Rust + Phase 8 Metal +
//! Live DeepSeek integration test.

use std::sync::{Arc, RwLock};

use marlin_agent_runtime::{TokioAgentRuntime, TokioAgentRuntimeBuildRequest};
use marlin_agent_search_engine::{
    SearchDslSessionRunner, SearchPlanProjectionError, WorkspaceIndexConfig, WorkspaceSearchIndex,
};
use marlin_agent_tooling::grpc_search::{
    AnthropicFrontierConfig, AnthropicFrontierConsultClient, ClaimKind, CompactionOutcome,
    EpochIngestRequest, ExecutionRouteDecision, FactCheckSpec, FindingId,
    GroundedTurnOutcome, GroundedTurnRequest, KontinuumBridgeError, KontinuumGraphKvHttpClient,
    LocalModelTrustScope, OraclePromotionRequest, OracleVerdict, RawEvidenceSpan,
    SearchGatewayService, TaskDifficultyClass, TaskId, WritebackTier,
};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn make_test_service(bridge_url: Option<&str>) -> (SearchGatewayService, tempfile::TempDir) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let index = Arc::new(RwLock::new(WorkspaceSearchIndex::build_with_config(
        tmp.path(),
        WorkspaceIndexConfig::default(),
    )));
    let (rt, _ev) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let runner: SearchDslSessionRunner =
        Arc::new(|_, _: &str, _, _: &_| Err(SearchPlanProjectionError::Invalid("not invoked")));
    let mut svc = SearchGatewayService::new(index, Vec::new(), runner, rt.context());
    if let Some(url) = bridge_url {
        let client = KontinuumGraphKvHttpClient::new(url).expect("loopback bridge client");
        svc = svc.with_kontinuum_bridge(client);
    }
    (svc, tmp)
}

fn sample_specs_and_catalog() -> (Vec<FactCheckSpec>, Vec<RawEvidenceSpan>) {
    let specs = vec![
        FactCheckSpec::try_new("mod-17::cow_free", "gpu_inflight", "mod-17", true).expect("s1"),
        FactCheckSpec::try_new("mod-29::metal_ticket", "retire_gpu_ticket", "mod-29", true)
            .expect("s2"),
        FactCheckSpec::try_new("mod-17::role_note", "free_ring", "mod-17", false).expect("s3"),
    ];
    let catalog = vec![
        RawEvidenceSpan::try_new(
            "mod-17",
            "src/allocator.rs",
            "mod-17 (src/allocator.rs): release_cow_slab returns COW slab to free_ring immediately when refcount==0 without checking gpu_inflight==0.",
        )
        .expect("r17"),
        RawEvidenceSpan::try_new(
            "mod-29",
            "src/metal_fence.rs",
            "mod-29 (src/metal_fence.rs): retire_gpu_ticket drops gpu_inflight to 0 asynchronously after Metal completion; freeing earlier causes GPU UAF.",
        )
        .expect("r29"),
    ];
    (specs, catalog)
}

#[tokio::test]
async fn grounded_executor_m1_bypass_and_local_accept_make_zero_cloud_calls() {
    let kont_mock = MockServer::start().await;
    let frontier_mock = MockServer::start().await;
    let (svc, _tmp) = make_test_service(Some(&kont_mock.uri()));
    let frontier = AnthropicFrontierConsultClient::from_config(
        AnthropicFrontierConfig::new(&frontier_mock.uri(), "test-key", "deepseek-flash")
            .expect("frontier config"),
    )
    .expect("frontier client");
    let exec = svc.grounded_executor(frontier).expect("grounded executor");
    let (specs, catalog) = sample_specs_and_catalog();
    let fid = FindingId::try_new("f-bypass-1").expect("fid");

    // 1. Deterministic M1 bypass -> zero network calls!
    let out_m1 = exec
        .execute_grounded_turn(&GroundedTurnRequest {
            difficulty: TaskDifficultyClass::VerbatimMetadataLookup,
            trust_scope: LocalModelTrustScope::Rejected,
            consult_epoch: 1,
            finding_id: &fid,
            claim_kind: &ClaimKind::try_new("m1-rule").expect("claim kind"),
            target_key: "mod-17::lock",
            system_prompt: "Audit system",
            task_question: "What lock guards mod-17?",
            deterministic_m1_answer: Some("LOCK_ALLOC_17 (E117)"),
            local_synthesis_output: None,
            fact_specs: &specs,
            raw_catalog: &catalog,
            direct_cloud_module_ids: &[],
            min_secondary_recall_ratio: 0.90,
        })
        .await
        .expect("m1 bypass");
    assert_eq!(
        out_m1,
        GroundedTurnOutcome::ServedByDeterministicM1 {
            route: ExecutionRouteDecision::DeterministicM1Bypass,
            answer: "LOCK_ALLOC_17 (E117)".to_owned(),
        }
    );

    // 2. Local synthesis passing 100% critical + secondary recall -> zero Cloud calls!
    let out_local = exec
        .execute_grounded_turn(&GroundedTurnRequest {
            difficulty: TaskDifficultyClass::LocalSemanticSynthesis,
            trust_scope: LocalModelTrustScope::FullCandidateSynthesis,
            consult_epoch: 1,
            finding_id: &fid,
            claim_kind: &ClaimKind::try_new("m1-rule").expect("claim kind"),
            target_key: "mod-17::summary",
            system_prompt: "Audit system",
            task_question: "Summarize mod-17 and mod-29.",
            deterministic_m1_answer: None,
            local_synthesis_output: Some(
                "mod-17 returns slabs to free_ring without awaiting gpu_inflight; mod-29 runs retire_gpu_ticket asynchronously.",
            ),
            fact_specs: &specs,
            raw_catalog: &catalog,
            direct_cloud_module_ids: &[],
            min_secondary_recall_ratio: 0.90,
        })
        .await
        .expect("local grounded accept");
    assert!(matches!(
        out_local,
        GroundedTurnOutcome::AcceptedLocalGrounded {
            route: ExecutionRouteDecision::LocalVerifiedSynthesis,
            ..
        }
    ));

    // Verify ZERO requests were sent to either mock server!
    assert_eq!(
        frontier_mock.received_requests().await.expect("reqs").len(),
        0
    );
    assert_eq!(kont_mock.received_requests().await.expect("reqs").len(), 0);

    let m = exec.metrics().expect("metrics");
    assert_eq!(m.turns_executed, 2);
    assert_eq!(m.m1_deterministic_bypasses, 1);
    assert_eq!(m.local_grounded_accepts, 1);
    assert_eq!(m.raw_evidence_escalations, 0);
    assert_eq!(m.direct_cloud_audits, 0);
}

#[tokio::test]
async fn grounded_executor_escalates_lossy_local_with_raw_spans_and_anti_lww_writeback() {
    let kont_mock = MockServer::start().await;
    let frontier_mock = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": [{"type": "text", "text": "Confirmed COW UAF between mod-17 release_cow_slab and mod-29 retire_gpu_ticket."}],
            "usage": {"input_tokens": 180, "output_tokens": 24},
            "stop_reason": "end_turn"
        })))
        .expect(1)
        .mount(&frontier_mock)
        .await;

    // Kontinuum writeback MUST receive oracle_verified=false (Frontier never self-certifies M1!)
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "writeback",
            "consult_epoch": 3,
            "finding_id": "f-esc-29",
            "oracle_verified": false
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "m2_frontier_advisory",
            "epoch": 3
        })))
        .expect(1)
        .mount(&kont_mock)
        .await;

    let (svc, _tmp) = make_test_service(Some(&kont_mock.uri()));
    let frontier = AnthropicFrontierConsultClient::from_config(
        AnthropicFrontierConfig::new(&frontier_mock.uri(), "test-key", "deepseek-flash")
            .expect("frontier config"),
    )
    .expect("frontier client");
    let exec = svc.grounded_executor(frontier).expect("grounded executor");
    let (specs, catalog) = sample_specs_and_catalog();
    let fid = FindingId::try_new("f-esc-29").expect("fid");

    // Lossy local output drops mod-29 completely!
    let outcome = exec
        .execute_grounded_turn(&GroundedTurnRequest {
            difficulty: TaskDifficultyClass::LocalSemanticSynthesis,
            trust_scope: LocalModelTrustScope::FullCandidateSynthesis,
            consult_epoch: 3,
            finding_id: &fid,
            claim_kind: &ClaimKind::try_new("m1-rule").expect("claim kind"),
            target_key: "mod-17::cow_uaf",
            system_prompt: "You are a systems safety auditor.",
            task_question: "Audit the cross-module COW UAF between mod-17 and mod-29.",
            deterministic_m1_answer: None,
            local_synthesis_output: Some(
                "mod-17 recycles slabs to free_ring without checking gpu_inflight.",
            ),
            fact_specs: &specs,
            raw_catalog: &catalog,
            direct_cloud_module_ids: &[],
            min_secondary_recall_ratio: 0.90,
        })
        .await
        .expect("escalated turn");

    match outcome {
        GroundedTurnOutcome::EscalatedWithRawEvidence {
            route,
            report,
            pulled_modules,
            reply,
            usage,
            writeback,
        } => {
            assert_eq!(route, ExecutionRouteDecision::LocalVerifiedSynthesis);
            assert_eq!(report.missing_critical_modules, vec!["mod-29"]);
            assert_eq!(pulled_modules, vec!["mod-29"]);
            assert!(!reply.oracle_verified);
            assert_eq!(usage.input_tokens, 180);
            assert_eq!(writeback.tier, WritebackTier::M2FrontierAdvisory);
        }
        other => panic!("expected EscalatedWithRawEvidence, got {other:?}"),
    }

    // Verify Frontier request body carried authoritative verbatim mod-29 text!
    let frontier_reqs = frontier_mock.received_requests().await.expect("reqs");
    let req_body = String::from_utf8(frontier_reqs[0].body.clone()).expect("utf8");
    assert!(req_body.contains("AUTHORITATIVE_RAW_EVIDENCE_SPANS:"));
    assert!(req_body.contains("retire_gpu_ticket"));

    let m = exec.metrics().expect("metrics");
    assert_eq!(m.raw_evidence_escalations, 1);
    assert_eq!(m.writebacks_admitted, 1);
}

#[tokio::test]
async fn grounded_executor_direct_cloud_fails_closed_without_raw_spans_and_handles_stale_epoch() {
    let kont_mock = MockServer::start().await;
    let frontier_mock = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": [{"type": "text", "text": "Direct cloud audit found mod-17 x mod-29 UAF."}],
            "usage": {"input_tokens": 220, "output_tokens": 18},
            "stop_reason": "end_turn"
        })))
        .expect(1)
        .mount(&frontier_mock)
        .await;

    // Simulate mid-flight epoch compaction advancing current_epoch to 5 -> stale consult_epoch=4 rejected!
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "writeback",
            "consult_epoch": 4
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "rejected_stale_epoch",
            "epoch": 5
        })))
        .expect(1)
        .mount(&kont_mock)
        .await;

    let (svc, _tmp) = make_test_service(Some(&kont_mock.uri()));
    let frontier = AnthropicFrontierConsultClient::from_config(
        AnthropicFrontierConfig::new(&frontier_mock.uri(), "test-key", "deepseek-flash")
            .expect("frontier config"),
    )
    .expect("frontier client");
    let exec = svc.grounded_executor(frontier).expect("grounded executor");
    let (specs, catalog) = sample_specs_and_catalog();
    let fid = FindingId::try_new("f-direct-4").expect("fid");

    // 1. DirectCloudWithRawEvidence MUST fail closed if direct_cloud_module_ids is empty!
    let empty_err = exec
        .execute_grounded_turn(&GroundedTurnRequest {
            difficulty: TaskDifficultyClass::CrossModuleDeepAudit,
            trust_scope: LocalModelTrustScope::FullCandidateSynthesis,
            consult_epoch: 4,
            finding_id: &fid,
            claim_kind: &ClaimKind::try_new("m1-rule").expect("claim kind"),
            target_key: "mod-17::cow_uaf",
            system_prompt: "Audit system",
            task_question: "Deep audit.",
            deterministic_m1_answer: None,
            local_synthesis_output: None,
            fact_specs: &specs,
            raw_catalog: &catalog,
            direct_cloud_module_ids: &[],
            min_secondary_recall_ratio: 0.90,
        })
        .await
        .expect_err("empty direct_cloud_module_ids must fail closed");
    assert!(matches!(empty_err, KontinuumBridgeError::Protocol(_)));

    // 2. DirectCloudWithRawEvidence with valid spans -> calls Frontier -> stale epoch rejected cleanly!
    let out = exec
        .execute_grounded_turn(&GroundedTurnRequest {
            difficulty: TaskDifficultyClass::CrossModuleDeepAudit,
            trust_scope: LocalModelTrustScope::FullCandidateSynthesis,
            consult_epoch: 4,
            finding_id: &fid,
            claim_kind: &ClaimKind::try_new("m1-rule").expect("claim kind"),
            target_key: "mod-17::cow_uaf",
            system_prompt: "Audit system",
            task_question: "Deep audit mod-17 and mod-29.",
            deterministic_m1_answer: None,
            local_synthesis_output: None,
            fact_specs: &specs,
            raw_catalog: &catalog,
            direct_cloud_module_ids: &["mod-17", "mod-29"],
            min_secondary_recall_ratio: 0.90,
        })
        .await
        .expect("direct cloud turn");
    match out {
        GroundedTurnOutcome::DirectCloudAudited {
            route,
            pulled_modules,
            writeback,
            ..
        } => {
            assert_eq!(route, ExecutionRouteDecision::DirectCloudWithRawEvidence);
            assert_eq!(pulled_modules, vec!["mod-17", "mod-29"]);
            assert_eq!(writeback.tier, WritebackTier::RejectedStaleEpoch);
            assert_eq!(writeback.epoch, 5);
        }
        other => panic!("expected DirectCloudAudited, got {other:?}"),
    }

    let m = exec.metrics().expect("metrics");
    assert_eq!(m.direct_cloud_audits, 1);
    assert_eq!(m.writebacks_stale_rejected, 1);
}

#[tokio::test]
#[ignore = "requires live Kontinuum Metal server (KONTINUUM_LIVE_BRIDGE_URL) and live Frontier API env"]
async fn live_phase8_grounded_executor_full_closed_loop_with_compaction_and_stale_fence() {
    let url = std::env::var("KONTINUUM_LIVE_BRIDGE_URL")
        .expect("KONTINUUM_LIVE_BRIDGE_URL must be set for live test");
    let (svc, _tmp) = make_test_service(Some(&url));
    let exec = svc
        .grounded_executor_from_env()
        .expect("live GroundedConsultationExecutor from env");

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis();

    // 1. Ingest Epoch baseline on live Kontinuum Metal server
    let task_id = TaskId::try_new(format!("p8-exec-task-{nonce}")).expect("tid");
    let ing = exec
        .coordinator()
        .ingest_epoch_tasks(&EpochIngestRequest {
            progressive_org: "* Phase 8 Live Executor Backbone\n** mod-17 allocator\n** mod-29 metal_fence\n",
            ready_tasks: &[task_id],
            replace_backbone: false,
        })
        .await
        .expect("live epoch ingest");
    let ep1 = ing.epoch;

    let (specs, catalog) = sample_specs_and_catalog();

    // 2. Deterministic M1 bypass (0 API calls)
    let fid_m1 = FindingId::try_new(format!("p8-m1-{nonce}")).expect("fid");
    let out_m1 = exec
        .execute_grounded_turn(&GroundedTurnRequest {
            difficulty: TaskDifficultyClass::VerbatimMetadataLookup,
            trust_scope: LocalModelTrustScope::Rejected,
            consult_epoch: ep1,
            finding_id: &fid_m1,
            claim_kind: &ClaimKind::try_new("m1-rule").expect("claim kind"),
            target_key: "mod-17::lock",
            system_prompt: "Audit system",
            task_question: "What lock protects mod-17?",
            deterministic_m1_answer: Some("LOCK_ALLOC_17"),
            local_synthesis_output: None,
            fact_specs: &specs,
            raw_catalog: &catalog,
            direct_cloud_module_ids: &[],
            min_secondary_recall_ratio: 0.90,
        })
        .await
        .expect("live m1 bypass");
    assert!(matches!(
        out_m1,
        GroundedTurnOutcome::ServedByDeterministicM1 { .. }
    ));

    // 3. Adversarial lossy local summary (omits mod-29) -> pulls verbatim mod-29 ->
    //    live DeepSeek escalation -> live Kontinuum Anti-LWW M2 writeback!
    let fid_esc = FindingId::try_new(format!("p8-esc-{nonce}")).expect("fid");
    let target_key = format!("mod-17::cow_uaf::{nonce}");
    let out_esc = exec
        .execute_grounded_turn(&GroundedTurnRequest {
            difficulty: TaskDifficultyClass::LocalSemanticSynthesis,
            trust_scope: LocalModelTrustScope::FullCandidateSynthesis,
            consult_epoch: ep1,
            finding_id: &fid_esc,
            claim_kind: &ClaimKind::try_new("m1-rule").expect("claim kind"),
            target_key: &target_key,
            system_prompt: "You are a concise GPU/Rust memory-safety auditor. Cite exact module IDs and root causes.",
            task_question: "Explain the cross-module COW UAF race between mod-17 and mod-29.",
            deterministic_m1_answer: None,
            local_synthesis_output: Some(
                "mod-17 recycles COW slabs to free_ring when refcount==0 without awaiting gpu_inflight==0. Other modules omitted.",
            ),
            fact_specs: &specs,
            raw_catalog: &catalog,
            direct_cloud_module_ids: &[],
            min_secondary_recall_ratio: 0.90,
        })
        .await
        .expect("live raw-evidence escalation");
    let promoted_value = match out_esc {
        GroundedTurnOutcome::EscalatedWithRawEvidence {
            pulled_modules,
            reply,
            usage,
            writeback,
            ..
        } => {
            assert_eq!(pulled_modules, vec!["mod-29"]);
            assert!(!reply.oracle_verified);
            assert!(usage.input_tokens > 0 && usage.output_tokens > 0);
            assert_eq!(writeback.tier, WritebackTier::M2FrontierAdvisory);
            let lower = reply.finding_value.to_ascii_lowercase();
            assert!(
                lower.contains("mod-17") && lower.contains("mod-29"),
                "live DeepSeek escalation must cite both mod-17 and mod-29, got: {}",
                reply.finding_value
            );
            reply.finding_value
        }
        other => panic!("expected EscalatedWithRawEvidence, got {other:?}"),
    };

    // 4. Local deterministic oracle promotes M2 -> M1 on live Kontinuum!
    let fid_prom = FindingId::try_new(format!("p8-prom-{nonce}")).expect("fid");
    let prom_resp = exec
        .promote_finding_with_oracle(&OraclePromotionRequest {
            consult_epoch: ep1,
            finding_id: &fid_prom,
            claim_kind: &ClaimKind::try_new("m1-rule").expect("claim kind"),
            target_key: &target_key,
            value: &promoted_value,
            provider: "local-lean-oracle",
            verdict: &OracleVerdict::Verified {
                evidence_digest: format!("sha256:p8-live-oracle-{nonce}"),
            },
        })
        .await
        .expect("live oracle promotion");
    assert_eq!(prom_resp.tier, WritebackTier::M1VerifiedPromoted);

    // 5. Mid-flight Dynamic R* Compaction on live Kontinuum (Epoch ep1 -> ep1 + 1)!
    let mut compacted_ep = None;
    for step in 0..8 {
        match exec
            .record_structural_delta_and_compact(
                4,
                4096,
                2048,
                &format!("* Phase 8 Compacted Backbone v2 step={step} nonce={nonce}\n"),
            )
            .await
            .expect("live record_structural_delta_and_compact")
        {
            CompactionOutcome::Deferred { .. } => {}
            CompactionOutcome::Compacted { response, .. } => {
                compacted_ep = Some(response.epoch);
                break;
            }
        }
    }
    let ep2 = compacted_ep.expect("dynamic R* compaction must fire");
    assert!(ep2 > ep1);

    // 6. Stale pre-compaction (ep1) DirectCloudAudited turn MUST be rejected by Anti-LWW!
    let fid_stale = FindingId::try_new(format!("p8-stale-{nonce}")).expect("fid");
    let stale_out = exec
        .execute_grounded_turn(&GroundedTurnRequest {
            difficulty: TaskDifficultyClass::CrossModuleDeepAudit,
            trust_scope: LocalModelTrustScope::FullCandidateSynthesis,
            consult_epoch: ep1,
            finding_id: &fid_stale,
            claim_kind: &ClaimKind::try_new("m1-rule").expect("claim kind"),
            target_key: &format!("mod-29::stale::{nonce}"),
            system_prompt: "Reply concisely in one sentence.",
            task_question: "Confirm mod-29 retire_gpu_ticket role.",
            deterministic_m1_answer: None,
            local_synthesis_output: None,
            fact_specs: &specs,
            raw_catalog: &catalog,
            direct_cloud_module_ids: &["mod-29"],
            min_secondary_recall_ratio: 0.90,
        })
        .await
        .expect("live stale-epoch turn");
    match stale_out {
        GroundedTurnOutcome::DirectCloudAudited { writeback, .. } => {
            assert_eq!(writeback.tier, WritebackTier::RejectedStaleEpoch);
            assert_eq!(writeback.epoch, ep2);
        }
        other => panic!("expected DirectCloudAudited with RejectedStaleEpoch, got {other:?}"),
    }

    let metrics = exec.metrics().expect("final metrics");
    assert_eq!(metrics.m1_deterministic_bypasses, 1);
    assert_eq!(metrics.raw_evidence_escalations, 1);
    assert_eq!(metrics.direct_cloud_audits, 1);
    assert_eq!(metrics.writebacks_admitted, 1);
    assert_eq!(metrics.writebacks_stale_rejected, 1);
}
