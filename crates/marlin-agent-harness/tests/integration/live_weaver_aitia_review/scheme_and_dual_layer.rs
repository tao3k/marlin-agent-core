// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Offline contracts for `agentic-ai-lab` Scheme `GraphEngine`, GitOps Worktree,
//! and `nono` GovernedContext dual-layer isolation bridges.

use marlin_agent_harness::live_weaver::HarnessSchemeBridge;

use super::support::repo_root;

#[test]
fn offline_scheme_lab_graph_engine_dispatch_and_reconcile_contract() {
    use marlin_agent_graph::{
        DispatchRequestId, ExecutionReceiptStatus, FencingEpoch, GraphDispatchOperation,
        GraphSubstrateTarget, MarlinDispatchEnvelope, MarlinExecutionReceipt,
        ReceiptReconciliationReason, TaskActorCursor, TaskActorId, TaskActorScopeMode,
        TaskActorStatus,
    };
    use marlin_gerbil_scheme::GraphEngineDispatchProjection;

    let root = repo_root();
    let bridge = HarnessSchemeBridge::from_workspace(&root).expect("locate Marlin scheme/");

    let task_id = TaskActorId::new("task-offline-hunt").expect("task id");
    let epoch1 = FencingEpoch::new(1).expect("epoch 1");

    // 1. Detached ExecuteFrontier MUST be admitted by `agentic-ai-lab` Scheme GraphEngine.
    let dispatch_env = MarlinDispatchEnvelope {
        request_id: DispatchRequestId::new("req-hunt-1").expect("req id"),
        task_id: task_id.clone(),
        operation: GraphDispatchOperation::ExecuteFrontier,
        fencing_epoch: epoch1,
        scope_mode: TaskActorScopeMode::Detached,
        join_node_id: None,
        substrate_target: GraphSubstrateTarget::PureMemory,
    };
    match bridge
        .project_graph_engine_dispatch(&dispatch_env)
        .expect("Scheme LabGraphEngine dispatch")
    {
        GraphEngineDispatchProjection::Admitted(admitted) => {
            assert_eq!(admitted.envelope().fencing_epoch.value(), 1);
            assert_eq!(admitted.envelope().scope_mode, TaskActorScopeMode::Detached);
        }
        GraphEngineDispatchProjection::Rejected { reason } => {
            panic!("Detached ExecuteFrontier unexpectedly rejected: {reason}");
        }
    }

    // 2. Fresh receipt reconciles cleanly and monotonically advances fencing_epoch 1 -> 2.
    let cursor = TaskActorCursor {
        task_id: task_id.clone(),
        fencing_epoch: epoch1,
        status: TaskActorStatus::Running,
        scope_mode: TaskActorScopeMode::Detached,
        pending_steering_branches: 0,
    };
    let ok_receipt = MarlinExecutionReceipt {
        request_id: DispatchRequestId::new("req-hunt-1").expect("req id"),
        task_id: task_id.clone(),
        fencing_epoch: epoch1,
        status: ExecutionReceiptStatus::Ok,
    };
    let rec = bridge
        .reconcile_graph_engine_receipt(&cursor, &ok_receipt)
        .expect("Scheme LabGraphEngine reconcile");
    assert!(rec.accepted);
    assert_eq!(rec.next_epoch.value(), 2);
    assert_eq!(rec.next_status, TaskActorStatus::Running);

    // 3. Stale receipt (epoch 1 against cursor epoch 2) MUST be rejected fail-closed!
    let cursor_e2 = TaskActorCursor {
        fencing_epoch: rec.next_epoch,
        ..cursor
    };
    let stale_rec = bridge
        .reconcile_graph_engine_receipt(&cursor_e2, &ok_receipt)
        .expect("Scheme LabGraphEngine stale reconcile");
    assert!(!stale_rec.accepted);
    assert_eq!(stale_rec.reason, ReceiptReconciliationReason::StaleFencingEpoch);

    // 4. Detached CommitSettlement MUST be rejected fail-closed (read-only invariant!).
    let illegal_commit = MarlinDispatchEnvelope {
        request_id: DispatchRequestId::new("req-illegal-commit").expect("req id"),
        task_id,
        operation: GraphDispatchOperation::CommitSettlement,
        fencing_epoch: rec.next_epoch,
        scope_mode: TaskActorScopeMode::Detached,
        join_node_id: None,
        substrate_target: GraphSubstrateTarget::PureMemory,
    };
    match bridge
        .project_graph_engine_dispatch(&illegal_commit)
        .expect("Scheme LabGraphEngine illegal commit")
    {
        GraphEngineDispatchProjection::Rejected { .. } => {}
        GraphEngineDispatchProjection::Admitted(_) => {
            panic!("Detached CommitSettlement MUST be rejected fail-closed by Scheme LabGraphEngine");
        }
    }
}

#[test]
fn offline_marlin_dual_layer_gitops_worktree_and_nono_governed_context_contract() {
    use marlin_agent_gitops::working_copy::WorkingCopyIsolationProvider;
    use marlin_agent_graph::{
        DetourMode, DisclosureDepth, GovernedContextCapsule, KvPrefixDigest, TaskActorId,
    };
    use marlin_gerbil_scheme::GraphEngineGovernedContextProjection;

    let root = repo_root();
    let bridge = HarnessSchemeBridge::from_workspace(&root).expect("locate Marlin scheme/");

    // 1. Layer 1 — GitOps Worktree policy (`agentic-ai-lab/modules/gitops` via `scheme/gitops`):
    let selected_git = bridge
        .select_working_copy_provider(true, false, false)
        .expect("select git-worktree");
    assert_eq!(
        selected_git,
        Some(WorkingCopyIsolationProvider::GitWorktree)
    );
    let selected_wt = bridge
        .select_working_copy_provider(true, true, true)
        .expect("select worktrunk when preferred & available");
    assert_eq!(selected_wt, Some(WorkingCopyIsolationProvider::Worktrunk));
    let selected_none = bridge
        .select_working_copy_provider(false, false, false)
        .expect("fail-closed None when no isolation provider available");
    assert_eq!(selected_none, None);

    // 2. Layer 2 — `nono` Kernel Sandbox + Slice 52 Lethal-Trifecta + Cedar GovernedContext
    //    (`agentic-ai-lab/modules/nono-sandbox` & `governed-context-bridge` via `scheme/graph-engine`):
    let base_capsule = GovernedContextCapsule {
        task_id: TaskActorId::new("task-dual-layer-hunt").expect("task id"),
        context_cut: 1,
        kv_prefix_digest: KvPrefixDigest::new("sha256:dual-layer-kv-prefix").expect("digest"),
        disclosure_depth: DisclosureDepth::L3,
        has_active_defeater: false,
        quarantined_memory_count: 0,
        sandbox_admitted: true,
        cedar_handoff_valid: true,
        detour_mode: DetourMode::Mainline,
        auto_archive_enabled: false,
    };
    match bridge
        .project_governed_context(&base_capsule)
        .expect("admit valid nono GovernedContext capsule")
    {
        GraphEngineGovernedContextProjection::Admitted(admitted) => {
            assert!(admitted.capsule().sandbox_admitted);
            assert!(admitted.capsule().cedar_handoff_valid);
        }
        GraphEngineGovernedContextProjection::Rejected { reason } => {
            panic!("valid nono GovernedContext capsule unexpectedly rejected: {reason}");
        }
    }

    // Fail-closed negative controls:
    // (a) Lethal-Trifecta `nono` sandbox denial (`sandbox_admitted = false`)
    let mut lethal_trifecta = base_capsule.clone();
    lethal_trifecta.sandbox_admitted = false;
    match bridge
        .project_governed_context(&lethal_trifecta)
        .expect("lethal-trifecta projection")
    {
        GraphEngineGovernedContextProjection::Rejected { reason } => {
            assert!(
                reason.contains("sandbox") || reason.contains("trifecta"),
                "unexpected rejection reason: {reason}"
            );
        }
        GraphEngineGovernedContextProjection::Admitted(_) => {
            panic!("nono Lethal-Trifecta denial MUST reject GovernedContext fail-closed");
        }
    }

    // (b) Invalid Cedar handoff (`cedar_handoff_valid = false`)
    let mut bad_cedar = base_capsule.clone();
    bad_cedar.cedar_handoff_valid = false;
    assert!(matches!(
        bridge
            .project_governed_context(&bad_cedar)
            .expect("bad cedar projection"),
        GraphEngineGovernedContextProjection::Rejected { .. }
    ));

    // (c) Active defeater below L3 disclosure floor
    let mut bad_defeater = base_capsule.clone();
    bad_defeater.has_active_defeater = true;
    bad_defeater.disclosure_depth = DisclosureDepth::L2;
    assert!(matches!(
        bridge
            .project_governed_context(&bad_defeater)
            .expect("bad defeater projection"),
        GraphEngineGovernedContextProjection::Rejected { .. }
    ));

    // (d) Design 165 `BlockerActive` with `auto_archive_enabled = true`
    let mut bad_blocker = base_capsule;
    bad_blocker.detour_mode = DetourMode::BlockerActive;
    bad_blocker.auto_archive_enabled = true;
    assert!(matches!(
        bridge
            .project_governed_context(&bad_blocker)
            .expect("bad blocker projection"),
        GraphEngineGovernedContextProjection::Rejected { .. }
    ));
}

