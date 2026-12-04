// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! E2E verification of thin native NONO sandbox fan-out directly bound to
//! Marlin's existing Context Engine (`TaskActorRuntimeRegistry` + `GovernedContextCapsule`).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use marlin_agent_graph::{
    DetourMode, DisclosureDepth, GovernedContextCapsule, KvPrefixDigest, TaskActorId,
    TaskActorScopeMode,
};
use marlin_agent_protocol::{
    SandboxClosureDigest, SandboxFanoutDispatch, SandboxFanoutPlanId, SandboxScheduleMode,
    SandboxWorkerEffectSpec, SubAgentWorkerId,
};
use marlin_agent_runtime::{
    SandboxFanoutRuntimeError, TaskActorRuntimeRegistry, execute_sandbox_fanout_for_actor,
};

fn seed_actor_with_context(
    task_id_str: &str,
    context_cut: u64,
    kv_prefix: &str,
) -> (TaskActorRuntimeRegistry, TaskActorId) {
    let registry = TaskActorRuntimeRegistry::new();
    let task_id = TaskActorId::new(task_id_str).unwrap();
    registry
        .register_actor(task_id.clone(), "nono-fanout-test", TaskActorScopeMode::Project)
        .unwrap();
    let capsule = GovernedContextCapsule {
        task_id: task_id.clone(),
        context_cut,
        kv_prefix_digest: KvPrefixDigest::new(kv_prefix).unwrap(),
        disclosure_depth: DisclosureDepth::L1,
        has_active_defeater: false,
        quarantined_memory_count: 0,
        sandbox_admitted: true,
        cedar_handoff_valid: true,
        detour_mode: DetourMode::Mainline,
        auto_archive_enabled: true,
    };
    registry.bind_governed_context(capsule).unwrap();
    (registry, task_id)
}

fn worker(idx: usize, scratch_root: &str, script: String, core: Option<u32>) -> SandboxWorkerEffectSpec {
    SandboxWorkerEffectSpec {
        scenario_id: format!("scenario-{idx}"),
        worker_id: SubAgentWorkerId::new(format!("worker-{idx}")).unwrap(),
        command: "sh".to_owned(),
        args: vec!["-c".to_owned(), script],
        scratch_dir: format!("{scratch_root}/worker-{idx}"),
        timeout_ms: 15_000,
        cpu_pin_core: core,
    }
}

#[tokio::test]
async fn e2e_parallel_6way_smoke_matrix_commits_to_context_engine_with_linear_token_savings() {
    let tmp = tempfile::tempdir().unwrap();
    let scratch_root = tmp.path().to_string_lossy().into_owned();
    let kv_prefix = "sha256:shared-context-engine-kv-40k";
    let (registry, task_id) = seed_actor_with_context("task-smoke-6way", 10, kv_prefix);

    let workers = (1..=6)
        .map(|i| {
            worker(
                i,
                &scratch_root,
                format!(
                    "sleep 0.08 && printf 'ok-{i}' > \"$MARLIN_SANDBOX_SCRATCH_DIR/out.txt\" && printf 'smoke-{i}:%s' \"$MARLIN_SANDBOX_KV_PREFIX_DIGEST\""
                ),
                None,
            )
        })
        .collect();

    let dispatch = SandboxFanoutDispatch {
        plan_id: SandboxFanoutPlanId::new("marlin-smoke-6way").unwrap(),
        closure_digest: SandboxClosureDigest::new("sha256:nono-closure-smoke").unwrap(),
        kv_prefix_digest: kv_prefix.to_owned(),
        acl_epoch: 7,
        schedule_mode: SandboxScheduleMode::ParallelMatrix,
        max_concurrency: 6,
        base_prefix_tokens: 40_000,
        workers,
    };

    let result = execute_sandbox_fanout_for_actor(
        &registry,
        &task_id,
        &dispatch,
        Arc::new(AtomicBool::new(false)),
    )
    .await
    .expect("6-way smoke matrix commits through Context Engine");

    assert_eq!(result.updated_context.capsule().context_cut, 11);
    assert_eq!(result.updated_context.capsule().has_active_defeater, false);
    assert!(
        result.peak_active_workers >= 2 && result.peak_active_workers <= 6,
        "expected parallel overlap, got {}",
        result.peak_active_workers
    );
    assert_eq!(result.receipts.len(), 6);
    for (idx, r) in result.receipts.iter().enumerate() {
        assert!(r.passed);
        assert!(r.summary.contains(kv_prefix));
        let marker = std::fs::read_to_string(format!("{scratch_root}/worker-{}/out.txt", idx + 1)).unwrap();
        assert_eq!(marker, format!("ok-{}", idx + 1));
    }
    // Linear token savings: 6 * 40k = 240k naive vs 40k + 6*500 = 43k shared -> 197k saved (82.08%)
    assert_eq!(result.token_savings.tokens_saved, 197_000);
    assert!(result.token_savings.savings_basis_points >= 8200);
}

#[tokio::test]
async fn e2e_serialized_pinned_benchmark_sweep_never_overlaps_and_advances_context_engine() {
    let tmp = tempfile::tempdir().unwrap();
    let scratch_root = tmp.path().to_string_lossy().into_owned();
    let kv_prefix = "sha256:shared-context-engine-bench";
    let (registry, task_id) = seed_actor_with_context("task-bench-sweep", 20, kv_prefix);

    let workers = (1..=3)
        .map(|i| {
            worker(
                i,
                &scratch_root,
                format!("sleep 0.03 && printf 'bench-{i}:core=%s' \"$MARLIN_SANDBOX_CPU_PIN_CORE\""),
                Some(2),
            )
        })
        .collect();

    let dispatch = SandboxFanoutDispatch {
        plan_id: SandboxFanoutPlanId::new("marlin-bench-sweep").unwrap(),
        closure_digest: SandboxClosureDigest::new("sha256:nono-closure-bench").unwrap(),
        kv_prefix_digest: kv_prefix.to_owned(),
        acl_epoch: 7,
        schedule_mode: SandboxScheduleMode::SerializedPinned,
        max_concurrency: 1,
        base_prefix_tokens: 40_000,
        workers,
    };

    let result = execute_sandbox_fanout_for_actor(
        &registry,
        &task_id,
        &dispatch,
        Arc::new(AtomicBool::new(false)),
    )
    .await
    .expect("serialized pinned benchmark sweep commits");

    assert_eq!(result.peak_active_workers, 1);
    assert_eq!(result.updated_context.capsule().context_cut, 21);
    assert!(result.receipts.iter().all(|r| r.passed && r.cpu_pin_core == Some(2)));
}

#[tokio::test]
async fn failed_worker_elevates_context_engine_capsule_to_l3_defeater() {
    let tmp = tempfile::tempdir().unwrap();
    let scratch_root = tmp.path().to_string_lossy().into_owned();
    let kv_prefix = "sha256:shared-context-engine-fail";
    let (registry, task_id) = seed_actor_with_context("task-fail-l3", 5, kv_prefix);

    let dispatch = SandboxFanoutDispatch {
        plan_id: SandboxFanoutPlanId::new("marlin-fail-l3").unwrap(),
        closure_digest: SandboxClosureDigest::new("sha256:nono-closure-fail").unwrap(),
        kv_prefix_digest: kv_prefix.to_owned(),
        acl_epoch: 7,
        schedule_mode: SandboxScheduleMode::ParallelMatrix,
        max_concurrency: 2,
        base_prefix_tokens: 40_000,
        workers: vec![
            worker(1, &scratch_root, "printf ok".to_owned(), None),
            worker(2, &scratch_root, "printf 'assertion failed' >&2; exit 1".to_owned(), None),
        ],
    };

    let result = execute_sandbox_fanout_for_actor(
        &registry,
        &task_id,
        &dispatch,
        Arc::new(AtomicBool::new(false)),
    )
    .await
    .expect("failure elevates Context Engine capsule to L3 defeater");

    assert_eq!(result.updated_context.capsule().context_cut, 6);
    assert!(result.updated_context.capsule().has_active_defeater);
    assert_eq!(result.updated_context.capsule().disclosure_depth, DisclosureDepth::L3);
}

#[tokio::test]
async fn kv_prefix_mismatch_and_estop_refuse_context_engine_advancement() {
    let (registry, task_id) = seed_actor_with_context("task-guard", 3, "sha256:expected-prefix");
    let dispatch = SandboxFanoutDispatch {
        plan_id: SandboxFanoutPlanId::new("marlin-guard").unwrap(),
        closure_digest: SandboxClosureDigest::new("sha256:nono-closure-guard").unwrap(),
        kv_prefix_digest: "sha256:wrong-prefix".to_owned(),
        acl_epoch: 7,
        schedule_mode: SandboxScheduleMode::ParallelMatrix,
        max_concurrency: 1,
        base_prefix_tokens: 40_000,
        workers: vec![worker(1, "/tmp/unused", "true".to_owned(), None)],
    };

    assert_eq!(
        execute_sandbox_fanout_for_actor(&registry, &task_id, &dispatch, Arc::new(AtomicBool::new(false)))
            .await
            .unwrap_err(),
        SandboxFanoutRuntimeError::KvPrefixDigestMismatch
    );
    assert_eq!(registry.governed_context(&task_id).unwrap().capsule().context_cut, 3);

    // E-Stop active pre-dispatch refuses execution and preserves context_cut == 3.
    let mut estop_dispatch = dispatch;
    estop_dispatch.kv_prefix_digest = "sha256:expected-prefix".to_owned();
    assert_eq!(
        execute_sandbox_fanout_for_actor(&registry, &task_id, &estop_dispatch, Arc::new(AtomicBool::new(true)))
            .await
            .unwrap_err(),
        SandboxFanoutRuntimeError::EstopAborted
    );
    assert_eq!(registry.governed_context(&task_id).unwrap().capsule().context_cut, 3);
}
