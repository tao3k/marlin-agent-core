// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Phase 9 tests for EDB connected-component parallel Frontier audits and
//! `R*`-governed prefix-stable chronological delta tails:
//! - Offline deterministic BFS connected-component partitioning (preserving
//!   3-hop chains while isolating clean decoys) and fail-closed validation.
//! - Offline `render_epoch_context` byte-length verification and
//!   `apply_delta_tail_or_compact` (`delta_tail < R*` append vs `>= R*` compact).
//! - Offline `tokio::task::JoinSet` concurrent execution proving real parallel
//!   wall-clock speedup, per-request latency telemetry, SLA gating, pre-spawn
//!   missing-span fail-closed checks, and Anti-LWW `oracle_verified = false`.
//! - Live cross-process Rust + Phase 9 Kontinuum Metal + Live DeepSeek test.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use marlin_agent_runtime::{TokioAgentRuntime, TokioAgentRuntimeBuildRequest};
use marlin_agent_search_engine::{
    SearchDslSessionRunner, SearchPlanProjectionError, WorkspaceIndexConfig, WorkspaceSearchIndex,
};
use marlin_agent_tooling::grpc_search::{
    AnthropicFrontierConfig, AnthropicFrontierConsultClient, AuditComponent, ClaimKind,
    DeltaTailUpdateOutcome, EpochIngestRequest, KontinuumBridgeError, KontinuumGraphKvHttpClient,
    ModuleDependencyEdge, PartitionedAuditRequest, RawEvidenceSpan, SearchGatewayService, TaskId,
    WritebackTier, partition_modules_by_dependency_edges, render_component_audit_prompt,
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

fn sample_phase9_edges() -> Vec<ModuleDependencyEdge> {
    vec![
        ModuleDependencyEdge::try_new("mod-17", "cow_free_vs_metal_fence", "mod-29").expect("e1"),
        ModuleDependencyEdge::try_new("mod-08", "epoch_guard_vs_cache_reclaim", "mod-31")
            .expect("e2"),
        ModuleDependencyEdge::try_new("mod-18", "lock_order_a_to_b", "mod-34").expect("e3"),
        ModuleDependencyEdge::try_new("mod-34", "lock_order_b_to_c", "mod-10").expect("e4"),
        ModuleDependencyEdge::try_new("mod-06", "budget_ceiling_vs_evictor", "mod-27").expect("e5"),
        // Edge pointing outside target set must be ignored cleanly without crashing.
        ModuleDependencyEdge::try_new("mod-22", "metrics_export", "mod-99").expect("e6"),
    ]
}

fn sample_phase9_catalog() -> Vec<RawEvidenceSpan> {
    vec![
        RawEvidenceSpan::try_new(
            "mod-17",
            "src/allocator.rs",
            "mod-17 (src/allocator.rs): release_cow_slab returns a COW slab to free_ring immediately when refcount==0 without checking gpu_inflight==0.",
        )
        .expect("r17"),
        RawEvidenceSpan::try_new(
            "mod-29",
            "src/metal_fence.rs",
            "mod-29 (src/metal_fence.rs): retire_gpu_ticket decrements gpu_inflight asynchronously after Metal command buffer completion; early slab reuse causes GPU UAF.",
        )
        .expect("r29"),
        RawEvidenceSpan::try_new(
            "mod-18",
            "src/epoch_rwlock.rs",
            "mod-18 (src/epoch_rwlock.rs): EpochCommit path acquires LOCK_EPOCH_18 then calls mod-34::flush_peer_queue while holding LOCK_EPOCH_18.",
        )
        .expect("r18"),
        RawEvidenceSpan::try_new(
            "mod-34",
            "src/peer_queue.rs",
            "mod-34 (src/peer_queue.rs): flush_peer_queue acquires LOCK_QUEUE_34 then invokes mod-10::rebalance_shards while holding LOCK_QUEUE_34.",
        )
        .expect("r34"),
        RawEvidenceSpan::try_new(
            "mod-10",
            "src/shard_rebalancer.rs",
            "mod-10 (src/shard_rebalancer.rs): rebalance_shards acquires LOCK_SHARD_10 then acquires LOCK_EPOCH_18 in mod-18 to verify epoch version, closing a 3-hop cycle LOCK_EPOCH_18 -> LOCK_QUEUE_34 -> LOCK_SHARD_10 -> LOCK_EPOCH_18.",
        )
        .expect("r10"),
        RawEvidenceSpan::try_new(
            "mod-22",
            "src/telemetry_counter.rs",
            "mod-22 (src/telemetry_counter.rs): pure lock-free AtomicU64 counter incremented with Ordering::Relaxed; holds no locks, allocates no KV slabs, and has no cross-module safety hazard.",
        )
        .expect("r22"),
    ]
}

#[test]
fn partition_modules_keeps_3hop_chain_together_and_isolates_decoys_fail_closed() {
    let targets = [
        "mod-06", "mod-08", "mod-10", "mod-17", "mod-18", "mod-22", "mod-25", "mod-27", "mod-29",
        "mod-31", "mod-34",
    ];
    let edges = sample_phase9_edges();
    let comps =
        partition_modules_by_dependency_edges(&targets, &edges).expect("valid EDB partition");

    assert_eq!(comps.len(), 6);
    assert_eq!(comps[0].module_ids, vec!["mod-06", "mod-27"]);
    assert_eq!(comps[1].module_ids, vec!["mod-08", "mod-31"]);
    // Critical: 3-hop transitive deadlock chain stays intact inside one component!
    assert_eq!(comps[2].module_ids, vec!["mod-10", "mod-18", "mod-34"]);
    assert_eq!(comps[3].module_ids, vec!["mod-17", "mod-29"]);
    // Clean red-herring decoys stay isolated from defect chains.
    assert_eq!(comps[4].module_ids, vec!["mod-22"]);
    assert_eq!(comps[5].module_ids, vec!["mod-25"]);

    // Fail-closed validation checks:
    assert!(matches!(
        partition_modules_by_dependency_edges(&[], &edges),
        Err(KontinuumBridgeError::Protocol(_))
    ));
    assert!(matches!(
        partition_modules_by_dependency_edges(&["mod-17", "   "], &edges),
        Err(KontinuumBridgeError::Protocol(_))
    ));
    assert!(matches!(
        ModuleDependencyEdge::try_new("", "calls", "mod-18"),
        Err(KontinuumBridgeError::Protocol(_))
    ));
    let dummy_comp = AuditComponent {
        component_id: "comp-01-mod-17".to_owned(),
        module_ids: vec!["mod-17".to_owned()],
    };
    assert!(matches!(
        render_component_audit_prompt(&dummy_comp, &[], "Audit this component."),
        Err(KontinuumBridgeError::Protocol(_))
    ));
    let catalog = sample_phase9_catalog();
    assert!(matches!(
        render_component_audit_prompt(&dummy_comp, &catalog[..1], "   "),
        Err(KontinuumBridgeError::Protocol(_))
    ));
}

#[tokio::test]
async fn render_epoch_context_and_apply_delta_tail_or_compact_preserves_prefix_until_r_star() {
    // 1. Fail-closed check: mismatched byte lengths in render_context MUST error!
    let bad_mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({"action": "render_context"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "epoch": 1,
            "frozen_l0_l1_hash": "abc123",
            "delta_tail_count": 0,
            "frozen_prefix_bytes": 999,
            "delta_tail_bytes": 0,
            "rendered_context": "short"
        })))
        .expect(1)
        .mount(&bad_mock)
        .await;
    let (bad_svc, _tmp0) = make_test_service(Some(&bad_mock.uri()));
    let bad_coord = bad_svc.peer_coordinator().expect("coordinator");
    let err = bad_coord
        .render_epoch_context()
        .await
        .expect_err("byte-length mismatch must fail closed");
    assert!(matches!(err, KontinuumBridgeError::Protocol(_)));

    // 2. Append delta tail when delta_tail_count + 1 < R* (replace_backbone = false)
    let append_mock = MockServer::start().await;
    let base_org = "#+TITLE: Immutable L0/L1\n** mod-06 limit=100\n";
    let delta_suffix = "\n\n* AUTHORITATIVE EPOCH DELTA TAIL\n** [DELTA-1] mod-06 limit=773\n";
    let rendered_after = format!("{base_org}{delta_suffix}");

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({"action": "optimal_period"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "optimal_period": 3
        })))
        .expect(1)
        .mount(&append_mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({"action": "render_context"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "epoch": 1,
            "frozen_l0_l1_hash": "h1",
            "delta_tail_count": 0,
            "frozen_prefix_bytes": base_org.len(),
            "delta_tail_bytes": 0,
            "rendered_context": base_org
        })))
        .up_to_n_times(1)
        .mount(&append_mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({
            "action": "ingest",
            "replace_backbone": false
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "epoch": 1,
            "frozen_l0_l1_hash": "h1",
            "delta_tail_count": 1,
            "registered_tasks": []
        })))
        .expect(1)
        .mount(&append_mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({"action": "render_context"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "epoch": 1,
            "frozen_l0_l1_hash": "h1",
            "delta_tail_count": 1,
            "frozen_prefix_bytes": base_org.len(),
            "delta_tail_bytes": delta_suffix.len(),
            "rendered_context": rendered_after
        })))
        .expect(1)
        .mount(&append_mock)
        .await;

    let frontier_dummy = MockServer::start().await;
    let (svc_append, _tmp1) = make_test_service(Some(&append_mock.uri()));
    let frontier1 = AnthropicFrontierConsultClient::from_config(
        AnthropicFrontierConfig::new(&frontier_dummy.uri(), "test-key", "deepseek-flash")
            .expect("cfg"),
    )
    .expect("client");
    let exec_append = svc_append.grounded_executor(frontier1).expect("exec");

    let out_append = exec_append
        .apply_delta_tail_or_compact(
            4,
            4096,
            256,
            "** [DELTA-1] mod-06 limit=773",
            "#+TITLE: Compacted v2\n",
        )
        .await
        .expect("append delta tail");
    match out_append {
        DeltaTailUpdateOutcome::AppendedDeltaTail {
            optimal_period,
            rendered,
        } => {
            assert_eq!(optimal_period, 3);
            assert_eq!(rendered.delta_tail_count, 1);
            assert!(rendered.rendered_context.starts_with(base_org));
        }
        other => panic!("expected AppendedDeltaTail, got {other:?}"),
    }

    // 3. Trigger compaction when delta_tail_count + 1 >= R* (2 + 1 >= 3)
    let compact_mock = MockServer::start().await;
    let compacted_org = "#+TITLE: Compacted v2\n** mod-06 limit=773\n";

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({"action": "optimal_period"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "optimal_period": 3
        })))
        .expect(1)
        .mount(&compact_mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({"action": "render_context"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "epoch": 1,
            "frozen_l0_l1_hash": "h1",
            "delta_tail_count": 2,
            "frozen_prefix_bytes": base_org.len(),
            "delta_tail_bytes": delta_suffix.len(),
            "rendered_context": rendered_after
        })))
        .up_to_n_times(1)
        .mount(&compact_mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({"action": "compact"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "epoch": 2,
            "frozen_l0_l1_hash": "h2",
            "compactions": 1
        })))
        .expect(1)
        .mount(&compact_mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/epoch"))
        .and(body_partial_json(json!({"action": "render_context"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "epoch": 2,
            "frozen_l0_l1_hash": "h2",
            "delta_tail_count": 0,
            "frozen_prefix_bytes": compacted_org.len(),
            "delta_tail_bytes": 0,
            "rendered_context": compacted_org
        })))
        .expect(1)
        .mount(&compact_mock)
        .await;

    let (svc_compact, _tmp2) = make_test_service(Some(&compact_mock.uri()));
    let frontier2 = AnthropicFrontierConsultClient::from_config(
        AnthropicFrontierConfig::new(&frontier_dummy.uri(), "test-key", "deepseek-flash")
            .expect("cfg"),
    )
    .expect("client");
    let exec_compact = svc_compact.grounded_executor(frontier2).expect("exec");

    let out_compact = exec_compact
        .apply_delta_tail_or_compact(
            4,
            4096,
            256,
            "** [DELTA-3] triggers compaction",
            compacted_org,
        )
        .await
        .expect("compact backbone");
    match out_compact {
        DeltaTailUpdateOutcome::CompactedBackbone {
            optimal_period,
            compacted,
            rendered,
        } => {
            assert_eq!(optimal_period, 3);
            assert_eq!(compacted.epoch, 2);
            assert_eq!(rendered.delta_tail_count, 0);
            assert_eq!(rendered.rendered_context, compacted_org);
        }
        other => panic!("expected CompactedBackbone, got {other:?}"),
    }
}

#[tokio::test]
async fn execute_component_partitioned_audit_runs_parallel_records_per_request_wall_ms_and_enforces_anti_lww()
{
    let kont_mock = MockServer::start().await;
    let frontier_mock = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(120))
                .set_body_json(json!({
                    "content": [{"type": "text", "text": "Component audit completed cleanly."}],
                    "usage": {"input_tokens": 140, "output_tokens": 22},
                    "stop_reason": "end_turn"
                })),
        )
        .expect(6)
        .mount(&frontier_mock)
        .await;

    // Anti-LWW enforcement: every component writeback MUST carry oracle_verified = false!
    Mock::given(method("POST"))
        .and(path("/v1/graph-kv/consult"))
        .and(body_partial_json(json!({
            "action": "writeback",
            "consult_epoch": 2,
            "oracle_verified": false
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tier": "m2_frontier_advisory",
            "epoch": 2
        })))
        .expect(6)
        .mount(&kont_mock)
        .await;

    let (svc, _tmp) = make_test_service(Some(&kont_mock.uri()));
    let frontier = AnthropicFrontierConsultClient::from_config(
        AnthropicFrontierConfig::new(&frontier_mock.uri(), "test-key", "deepseek-flash")
            .expect("cfg"),
    )
    .expect("client");
    let exec = svc.grounded_executor(frontier).expect("exec");

    let edges = sample_phase9_edges();
    let full_catalog = sample_phase9_catalog();
    let targets = ["mod-17", "mod-29", "mod-18", "mod-34", "mod-10", "mod-22"];
    let claim_kind = ClaimKind::try_new("m1-rule").expect("claim kind");

    // 1. Fail-closed BEFORE spawning any HTTP request if a raw span is missing (drop mod-34)!
    let incomplete_catalog: Vec<RawEvidenceSpan> = full_catalog
        .iter()
        .filter(|s| s.module_id != "mod-34")
        .cloned()
        .collect();
    let missing_err = exec
        .execute_component_partitioned_audit(&PartitionedAuditRequest {
            consult_epoch: 2,
            finding_id_prefix: "p9-fail",
            claim_kind: &claim_kind,
            system_prompt: "Systems auditor",
            component_question: "Audit this component.",
            target_modules: &targets,
            dependency_edges: &edges,
            raw_catalog: &incomplete_catalog,
            max_parallel_wall_sla_ms: 5_000,
        })
        .await
        .expect_err("missing raw span must fail closed before spawning");
    assert!(matches!(missing_err, KontinuumBridgeError::Protocol(_)));
    assert_eq!(
        frontier_mock.received_requests().await.expect("reqs").len(),
        0,
        "must not fire partial Frontier calls when raw_catalog is incomplete"
    );

    // 2. Concurrent JoinSet execution across 3 disjoint EDB components with generous SLA:
    let outcome = exec
        .execute_component_partitioned_audit(&PartitionedAuditRequest {
            consult_epoch: 2,
            finding_id_prefix: "p9-ok",
            claim_kind: &claim_kind,
            system_prompt: "Systems auditor",
            component_question: "Audit this connected component for defects or report CLEAN.",
            target_modules: &targets,
            dependency_edges: &edges,
            raw_catalog: &full_catalog,
            max_parallel_wall_sla_ms: 5_000,
        })
        .await
        .expect("parallel partitioned audit");

    assert_eq!(outcome.components.len(), 3);
    assert_eq!(
        outcome.components[0].module_ids,
        vec!["mod-10", "mod-18", "mod-34"]
    );
    assert_eq!(outcome.components[1].module_ids, vec!["mod-17", "mod-29"]);
    assert_eq!(outcome.components[2].module_ids, vec!["mod-22"]);
    assert!(outcome.within_wall_sla);
    assert_eq!(outcome.total_input_tokens, 420);
    assert_eq!(outcome.total_output_tokens, 66);
    // Directly measured per-request concurrency speedup: 3 x 120ms = >=360ms sum, ~120ms parallel wall!
    assert!(
        outcome.sum_component_wall_ms >= 300,
        "sum_component_wall_ms={} too small",
        outcome.sum_component_wall_ms
    );
    assert!(
        outcome.total_parallel_wall_ms < outcome.sum_component_wall_ms,
        "parallel wall {} must be strictly less than sum {}",
        outcome.total_parallel_wall_ms,
        outcome.sum_component_wall_ms
    );
    assert!(
        outcome.parallel_speedup_ratio > 1.5,
        "expected JoinSet speedup > 1.5x, got {:.2}x",
        outcome.parallel_speedup_ratio
    );
    for rec in &outcome.components {
        assert!(rec.request_wall_ms >= 100);
        assert!(!rec.reply.oracle_verified);
        assert_eq!(rec.writeback.tier, WritebackTier::M2FrontierAdvisory);
    }

    // 3. Strict SLA ceiling violation MUST report within_wall_sla = false honestly!
    let sla_miss = exec
        .execute_component_partitioned_audit(&PartitionedAuditRequest {
            consult_epoch: 2,
            finding_id_prefix: "p9-sla",
            claim_kind: &claim_kind,
            system_prompt: "Systems auditor",
            component_question: "Audit this component.",
            target_modules: &targets,
            dependency_edges: &edges,
            raw_catalog: &full_catalog,
            max_parallel_wall_sla_ms: 10,
        })
        .await
        .expect("parallel audit with tight SLA");
    assert!(!sla_miss.within_wall_sla);
}

#[tokio::test]
#[ignore = "requires live Kontinuum Metal server (KONTINUUM_LIVE_BRIDGE_URL) and live Frontier API env"]
async fn live_phase9_delta_tail_prefix_stability_and_parallel_component_audit() {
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

    // 1. Establish immutable frozen L0/L1 backbone on live Kontinuum Metal server.
    let base_org = format!(
        "#+TITLE: Phase 9 Live Prefix-Stable Backbone nonce={nonce}\n** mod-06 limit=100\n** mod-18 limit=200\n"
    );
    let task_id = TaskId::try_new(format!("p9-live-task-{nonce}")).expect("tid");
    let ing = exec
        .coordinator()
        .ingest_epoch_tasks(&EpochIngestRequest {
            progressive_org: &base_org,
            ready_tasks: &[task_id],
            replace_backbone: true,
        })
        .await
        .expect("live replace_backbone ingest");
    let ep_base = ing.epoch;
    let c0 = exec
        .coordinator()
        .render_epoch_context()
        .await
        .expect("live render_epoch_context c0");
    assert_eq!(c0.rendered_context, base_org);
    assert_eq!(c0.delta_tail_count, 0);

    // 2. Append Delta-1 under R* governance (peers=4, backbone=4096, delta=256 => R* >= 3)
    //    and verify 100% byte-for-byte prefix identity with c0.
    let d1 = format!("** [DELTA-1 nonce={nonce}] mod-06 limit=773 supersedes 100");
    let u1 = exec
        .apply_delta_tail_or_compact(4, 4096, 256, &d1, "#+TITLE: Unused Compact\n")
        .await
        .expect("live delta-1 append");
    let c1 = match u1 {
        DeltaTailUpdateOutcome::AppendedDeltaTail {
            optimal_period,
            rendered,
        } => {
            assert!(optimal_period >= 3, "expected R* >= 3, got {optimal_period}");
            assert_eq!(rendered.delta_tail_count, 1);
            assert!(
                rendered.rendered_context.starts_with(&c0.rendered_context),
                "Delta-1 violated immutable frozen_l0_l1 byte prefix!"
            );
            assert!(rendered.rendered_context.contains(&d1));
            rendered
        }
        other => panic!("expected AppendedDeltaTail on delta 1, got {other:?}"),
    };

    // 3. Append Delta-2 and verify chronological byte-for-byte prefix identity with c1!
    let d2 = format!("** [DELTA-2 nonce={nonce}] mod-18 limit=2243 supersedes 200");
    let u2 = exec
        .apply_delta_tail_or_compact(4, 4096, 256, &d2, "#+TITLE: Unused Compact\n")
        .await
        .expect("live delta-2 append");
    match u2 {
        DeltaTailUpdateOutcome::AppendedDeltaTail { rendered, .. } => {
            assert_eq!(rendered.delta_tail_count, 2);
            assert!(
                rendered.rendered_context.starts_with(&c1.rendered_context),
                "Delta-2 violated chronological append-only byte prefix invariance!"
            );
            assert!(rendered.rendered_context.contains(&d2));
        }
        other => panic!("expected AppendedDeltaTail on delta 2, got {other:?}"),
    }

    // 4. Execute live concurrent EDB connected-component audit on DeepSeek + Kontinuum Anti-LWW!
    let edges = sample_phase9_edges();
    let catalog = sample_phase9_catalog();
    let targets = ["mod-17", "mod-29", "mod-18", "mod-34", "mod-10", "mod-22"];
    let claim_kind = ClaimKind::try_new("m1-rule").expect("claim kind");
    let audit = exec
        .execute_component_partitioned_audit(&PartitionedAuditRequest {
            consult_epoch: ep_base,
            finding_id_prefix: &format!("p9-live-{nonce}"),
            claim_kind: &claim_kind,
            system_prompt: "You are a concise systems safety auditor. For the given module component, either report the exact cross-module bug citing EVERY involved module ID (e.g. mod-18, mod-34, mod-10) in 1-2 sentences, OR if the component has no safety bug reply literally: CLEAN.",
            component_question: "Does this EDB connected component contain a real memory-safety or deadlock bug, or is it CLEAN?",
            target_modules: &targets,
            dependency_edges: &edges,
            raw_catalog: &catalog,
            max_parallel_wall_sla_ms: 90_000,
        })
        .await
        .expect("live parallel component audit");

    assert_eq!(audit.components.len(), 3);
    assert!(
        audit.total_parallel_wall_ms < audit.sum_component_wall_ms,
        "live parallel wall {}ms should be strictly below sum {}ms",
        audit.total_parallel_wall_ms,
        audit.sum_component_wall_ms
    );
    assert!(
        audit.parallel_speedup_ratio > 1.2,
        "expected live JoinSet parallel speedup > 1.2x, got {:.2}x",
        audit.parallel_speedup_ratio
    );

    for rec in &audit.components {
        assert!(rec.request_wall_ms > 0);
        assert!(!rec.reply.oracle_verified);
        assert_eq!(rec.writeback.tier, WritebackTier::M2FrontierAdvisory);
        let lower = rec.reply.finding_value.to_ascii_lowercase();
        if rec.module_ids == vec!["mod-10", "mod-18", "mod-34"] {
            assert!(
                lower.contains("mod-18") && lower.contains("mod-34") && lower.contains("mod-10"),
                "3-hop component must cite mod-18, mod-34, and mod-10; got: {}",
                rec.reply.finding_value
            );
        } else if rec.module_ids == vec!["mod-17", "mod-29"] {
            assert!(
                lower.contains("mod-17") && lower.contains("mod-29"),
                "2-hop component must cite mod-17 and mod-29; got: {}",
                rec.reply.finding_value
            );
        } else if rec.module_ids == vec!["mod-22"] {
            assert!(
                lower.contains("clean") && !lower.contains("uaf") && !lower.contains("deadlock"),
                "clean decoy mod-22 must report CLEAN without false positive; got: {}",
                rec.reply.finding_value
            );
        }
    }
    eprintln!(
        "LIVE_PHASE9_RUST_COMPONENT_AUDIT_OK: parallel={}ms sum={}ms max={}ms speedup={:.2}x in={} out={}",
        audit.total_parallel_wall_ms,
        audit.sum_component_wall_ms,
        audit.max_component_wall_ms,
        audit.parallel_speedup_ratio,
        audit.total_input_tokens,
        audit.total_output_tokens
    );
}
