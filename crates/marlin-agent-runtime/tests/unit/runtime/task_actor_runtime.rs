// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use marlin_agent_runtime::{
    DispatchRequestId, ExecutionReceiptStatus, FencingEpoch, GraphConvergenceNodeId,
    GraphDispatchOperation, GraphDispatchRejection, GraphSubstrateTarget, MarlinDispatchEnvelope,
    MarlinExecutionReceipt, ReceiptReconciliationReason, TaskActorId, TaskActorRuntimeError,
    TaskActorRuntimeRegistry, TaskActorScopeMode, TaskActorStatus, WorkbenchTabKind,
};

#[tokio::test]
async fn task_actor_runtime_enforces_c4_steering_anti_split_brain_and_auto_archive() {
    let registry = TaskActorRuntimeRegistry::new();
    let mut tab_rx = registry.subscribe_workbench_tabs();

    // Initial projection pins Index at slot 0 with zero active tasks.
    let initial_tabs = tab_rx.borrow().clone();
    assert_eq!(initial_tabs.tabs.len(), 1);
    assert_eq!(initial_tabs.tabs[0].kind, WorkbenchTabKind::PinnedIndex);
    assert_eq!(initial_tabs.tabs[0].id, "index");

    let task_id = TaskActorId::new("task-graph-1").unwrap();
    let cursor = registry
        .register_actor(task_id.clone(), "Graph Engine", TaskActorScopeMode::Project)
        .unwrap();
    assert_eq!(cursor.fencing_epoch, FencingEpoch::new(1).unwrap());
    assert_eq!(cursor.status, TaskActorStatus::OpenFocus);

    // Focus the active task and verify watch channel updated.
    let tabs = registry.set_focus(Some(task_id.clone())).unwrap();
    assert_eq!(tabs.focused_task_id.as_ref(), Some(&task_id));
    assert_eq!(tabs.tabs.len(), 2);
    assert_eq!(tabs.tabs[0].kind, WorkbenchTabKind::PinnedIndex);
    assert_eq!(tabs.tabs[1].kind, WorkbenchTabKind::ActiveTask);
    assert!(tabs.tabs[1].focused);

    // Active task cannot simultaneously be opened as a read-only peek.
    assert_eq!(
        registry.open_read_only_peek(task_id.clone()),
        Err(TaskActorRuntimeError::CannotPeekActiveActor {
            task_id: task_id.clone(),
        })
    );

    // Step 1: ExecuteFrontier at epoch 1 -> advances to epoch 2, Running.
    let (admitted_1, decision_1) = registry
        .execute_admitted_dispatch(
            MarlinDispatchEnvelope {
                request_id: DispatchRequestId::new("req-1").unwrap(),
                task_id: task_id.clone(),
                operation: GraphDispatchOperation::ExecuteFrontier,
                fencing_epoch: FencingEpoch::new(1).unwrap(),
                scope_mode: TaskActorScopeMode::Project,
                join_node_id: None,
                substrate_target: GraphSubstrateTarget::SqliteTurso,
            },
            |admitted| async move {
                MarlinExecutionReceipt {
                    request_id: admitted.envelope().request_id.clone(),
                    task_id: admitted.envelope().task_id.clone(),
                    fencing_epoch: admitted.envelope().fencing_epoch,
                    status: ExecutionReceiptStatus::Ok,
                }
            },
        )
        .await
        .unwrap();
    assert_eq!(
        admitted_1.envelope().operation,
        GraphDispatchOperation::ExecuteFrontier
    );
    assert!(decision_1.accepted);
    assert_eq!(decision_1.next_epoch, FencingEpoch::new(2).unwrap());
    assert_eq!(decision_1.next_status, TaskActorStatus::Running);

    // Anti-split-brain: stale epoch 1 receipt must be rejected without mutating cursor.
    let stale_decision = registry
        .reconcile_receipt(&MarlinExecutionReceipt {
            request_id: DispatchRequestId::new("req-stale").unwrap(),
            task_id: task_id.clone(),
            fencing_epoch: FencingEpoch::new(1).unwrap(),
            status: ExecutionReceiptStatus::Ok,
        })
        .unwrap();
    assert!(TaskActorRuntimeRegistry::is_stale_split_brain_rejection(
        &stale_decision
    ));
    assert_eq!(
        registry.cursor(&task_id).unwrap().fencing_epoch,
        FencingEpoch::new(2).unwrap()
    );

    // Step 2: C4 ApplySteering without join_node_id must fail closed before mutation.
    let missing_join = registry.admit_dispatch(MarlinDispatchEnvelope {
        request_id: DispatchRequestId::new("req-bad-steer").unwrap(),
        task_id: task_id.clone(),
        operation: GraphDispatchOperation::ApplySteering,
        fencing_epoch: FencingEpoch::new(2).unwrap(),
        scope_mode: TaskActorScopeMode::Project,
        join_node_id: None,
        substrate_target: GraphSubstrateTarget::PureMemory,
    });
    assert_eq!(
        missing_join,
        Err(TaskActorRuntimeError::DispatchRejected(
            GraphDispatchRejection::SteeringRequiresJoinNode
        ))
    );

    // Step 3: Valid C4 ApplySteering with join_node_id anchors 1 pending branch.
    let (_admitted_steer, decision_steer) = registry
        .execute_admitted_dispatch(
            MarlinDispatchEnvelope {
                request_id: DispatchRequestId::new("req-steer").unwrap(),
                task_id: task_id.clone(),
                operation: GraphDispatchOperation::ApplySteering,
                fencing_epoch: FencingEpoch::new(2).unwrap(),
                scope_mode: TaskActorScopeMode::Project,
                join_node_id: Some(GraphConvergenceNodeId::new("join-apex").unwrap()),
                substrate_target: GraphSubstrateTarget::PureMemory,
            },
            |admitted| async move {
                MarlinExecutionReceipt {
                    request_id: admitted.envelope().request_id.clone(),
                    task_id: admitted.envelope().task_id.clone(),
                    fencing_epoch: admitted.envelope().fencing_epoch,
                    status: ExecutionReceiptStatus::Ok,
                }
            },
        )
        .await
        .unwrap();
    assert!(decision_steer.accepted);
    assert_eq!(decision_steer.next_epoch, FencingEpoch::new(3).unwrap());
    assert_eq!(decision_steer.next_status, TaskActorStatus::WaitingSteering);
    assert_eq!(
        decision_steer.reason,
        ReceiptReconciliationReason::AwaitingSteeringConvergence
    );

    // Premature settlement while steering branch is still pending is rejected.
    let blocked_settle = registry
        .reconcile_receipt(&MarlinExecutionReceipt {
            request_id: DispatchRequestId::new("req-premature-settle").unwrap(),
            task_id: task_id.clone(),
            fencing_epoch: FencingEpoch::new(3).unwrap(),
            status: ExecutionReceiptStatus::Settled,
        })
        .unwrap();
    assert!(!blocked_settle.accepted);
    assert_eq!(
        blocked_settle.reason,
        ReceiptReconciliationReason::CannotSettleWithPendingSteering
    );

    // Converge the pending steering branch -> actor unblocks back to Running.
    let converged_cursor = registry.complete_steering_branch(&task_id).unwrap();
    assert_eq!(converged_cursor.pending_steering_branches, 0);
    assert_eq!(converged_cursor.status, TaskActorStatus::Running);

    // Step 4: CommitSettlement at epoch 3 -> Settled & auto-archived from active tabs.
    let (_admitted_settle, decision_settle) = registry
        .execute_admitted_dispatch(
            MarlinDispatchEnvelope {
                request_id: DispatchRequestId::new("req-settle").unwrap(),
                task_id: task_id.clone(),
                operation: GraphDispatchOperation::CommitSettlement,
                fencing_epoch: FencingEpoch::new(3).unwrap(),
                scope_mode: TaskActorScopeMode::Project,
                join_node_id: None,
                substrate_target: GraphSubstrateTarget::SqliteTurso,
            },
            |admitted| async move {
                MarlinExecutionReceipt {
                    request_id: admitted.envelope().request_id.clone(),
                    task_id: admitted.envelope().task_id.clone(),
                    fencing_epoch: admitted.envelope().fencing_epoch,
                    status: ExecutionReceiptStatus::Settled,
                }
            },
        )
        .await
        .unwrap();
    assert!(decision_settle.accepted);
    assert_eq!(decision_settle.next_epoch, FencingEpoch::new(4).unwrap());
    assert_eq!(decision_settle.next_status, TaskActorStatus::Settled);

    // Task-as-Tab Auto-Archive: active tabs only keep pinned Index, focus cleared.
    tab_rx.changed().await.unwrap();
    let archived_tabs = tab_rx.borrow().clone();
    assert_eq!(archived_tabs.focused_task_id, None);
    assert_eq!(archived_tabs.tabs.len(), 1);
    assert_eq!(archived_tabs.tabs[0].kind, WorkbenchTabKind::PinnedIndex);

    // Once settled, the task can be opened as a read-only peek tab!
    let peek_tabs = registry.open_read_only_peek(task_id.clone()).unwrap();
    assert_eq!(peek_tabs.tabs.len(), 2);
    assert_eq!(peek_tabs.tabs[0].kind, WorkbenchTabKind::PinnedIndex);
    assert_eq!(peek_tabs.tabs[1].kind, WorkbenchTabKind::ReadOnlyPeek);
    assert_eq!(peek_tabs.tabs[1].id, "task-graph-1");

    // Post-terminal dispatch is rejected fail-closed.
    assert!(matches!(
        registry.admit_dispatch(MarlinDispatchEnvelope {
            request_id: DispatchRequestId::new("req-after-settled").unwrap(),
            task_id: task_id.clone(),
            operation: GraphDispatchOperation::ExecuteFrontier,
            fencing_epoch: FencingEpoch::new(4).unwrap(),
            scope_mode: TaskActorScopeMode::Project,
            join_node_id: None,
            substrate_target: GraphSubstrateTarget::PureMemory,
        }),
        Err(TaskActorRuntimeError::ActorTerminal {
            status: TaskActorStatus::Settled,
            ..
        })
    ));
}

#[test]
fn detached_actor_cannot_commit_project_settlement_or_cross_scope() {
    let registry = TaskActorRuntimeRegistry::new();
    let detached_id = TaskActorId::new("task-detached").unwrap();
    registry
        .register_actor(
            detached_id.clone(),
            "Detached Spike",
            TaskActorScopeMode::Detached,
        )
        .unwrap();

    // Attempting to spoof Project scope on a Detached actor fails closed.
    let spoofed = registry.admit_dispatch(MarlinDispatchEnvelope {
        request_id: DispatchRequestId::new("req-spoof").unwrap(),
        task_id: detached_id.clone(),
        operation: GraphDispatchOperation::CommitSettlement,
        fencing_epoch: FencingEpoch::new(1).unwrap(),
        scope_mode: TaskActorScopeMode::Project,
        join_node_id: None,
        substrate_target: GraphSubstrateTarget::PureMemory,
    });
    assert_eq!(
        spoofed,
        Err(TaskActorRuntimeError::ScopeModeMismatch {
            task_id: detached_id.clone(),
            expected: TaskActorScopeMode::Detached,
            received: TaskActorScopeMode::Project,
        })
    );

    // Attempting CommitSettlement in Detached scope fails the graph dispatch gate.
    let rejected = registry.admit_dispatch(MarlinDispatchEnvelope {
        request_id: DispatchRequestId::new("req-det-commit").unwrap(),
        task_id: detached_id,
        operation: GraphDispatchOperation::CommitSettlement,
        fencing_epoch: FencingEpoch::new(1).unwrap(),
        scope_mode: TaskActorScopeMode::Detached,
        join_node_id: None,
        substrate_target: GraphSubstrateTarget::PureMemory,
    });
    assert_eq!(
        rejected,
        Err(TaskActorRuntimeError::DispatchRejected(
            GraphDispatchRejection::DetachedScopeCannotCommitProjectSettlement
        ))
    );
}

#[test]
fn governed_context_and_scoped_detour_four_exits_enforce_confinement_and_monotonic_cut() {
    use marlin_agent_runtime::{
        DetourExitKind, DetourMode, DetourNodeId, DetourState, DisclosureDepth,
        GovernedContextCapsule, GovernedContextRejection, KvPrefixDigest,
    };

    let registry = TaskActorRuntimeRegistry::new();
    let task_id = TaskActorId::new("task-governed").unwrap();
    registry
        .register_actor(
            task_id.clone(),
            "Governed Task",
            TaskActorScopeMode::Project,
        )
        .unwrap();

    // Active defeater with L2 depth must be rejected fail-closed.
    let rejected_defeater = registry.bind_governed_context(GovernedContextCapsule {
        task_id: task_id.clone(),
        context_cut: 2,
        kv_prefix_digest: KvPrefixDigest::new("sha256:kv-prefix-cut-2").unwrap(),
        disclosure_depth: DisclosureDepth::L2,
        has_active_defeater: true,
        quarantined_memory_count: 1,
        sandbox_admitted: true,
        cedar_handoff_valid: true,
        detour_mode: DetourMode::Mainline,
        auto_archive_enabled: true,
    });
    assert_eq!(
        rejected_defeater,
        Err(TaskActorRuntimeError::GovernedContextRejected(
            GovernedContextRejection::ActiveDefeaterRequiresL3Disclosure
        ))
    );

    // Admitted governed capsule at cut 2 with L3 disclosure floor.
    registry
        .bind_governed_context(GovernedContextCapsule {
            task_id: task_id.clone(),
            context_cut: 2,
            kv_prefix_digest: KvPrefixDigest::new("sha256:kv-prefix-cut-2").unwrap(),
            disclosure_depth: DisclosureDepth::L3,
            has_active_defeater: true,
            quarantined_memory_count: 3,
            sandbox_admitted: true,
            cedar_handoff_valid: true,
            detour_mode: DetourMode::Mainline,
            auto_archive_enabled: true,
        })
        .unwrap();

    // Regressing context_cut to 1 is rejected as stale.
    let stale_cut = registry.bind_governed_context(GovernedContextCapsule {
        task_id: task_id.clone(),
        context_cut: 1,
        kv_prefix_digest: KvPrefixDigest::new("sha256:kv-prefix-cut-1").unwrap(),
        disclosure_depth: DisclosureDepth::L1,
        has_active_defeater: false,
        quarantined_memory_count: 0,
        sandbox_admitted: true,
        cedar_handoff_valid: true,
        detour_mode: DetourMode::Mainline,
        auto_archive_enabled: true,
    });
    assert_eq!(
        stale_cut,
        Err(TaskActorRuntimeError::StaleContextCut {
            task_id: task_id.clone(),
            current: 2,
            received: 1,
        })
    );

    // Enter BlockerActive detour -> blocks CommitSettlement until re-anchored!
    let blocker_node = DetourNodeId::new("detour-fix-schema").unwrap();
    let active_detour = registry
        .enter_detour(&task_id, DetourMode::BlockerActive, blocker_node.clone())
        .unwrap();
    assert!(active_detour.is_blocker_active());

    let blocked_commit = registry.admit_dispatch(MarlinDispatchEnvelope {
        request_id: DispatchRequestId::new("req-blocked-by-detour").unwrap(),
        task_id: task_id.clone(),
        operation: GraphDispatchOperation::CommitSettlement,
        fencing_epoch: FencingEpoch::new(1).unwrap(),
        scope_mode: TaskActorScopeMode::Project,
        join_node_id: None,
        substrate_target: GraphSubstrateTarget::PureMemory,
    });
    assert_eq!(
        blocked_commit,
        Err(TaskActorRuntimeError::BlockerDetourActive {
            task_id: task_id.clone(),
            detour_node_id: blocker_node,
        })
    );

    // Exit 1: AbsorbAndContinue -> returns to Mainline & advances context_cut 2 -> 3.
    assert_eq!(
        registry
            .exit_detour(&task_id, DetourExitKind::AbsorbAndContinue, None)
            .unwrap(),
        DetourState::Mainline
    );
    assert_eq!(
        registry.snapshot().actors[&task_id]
            .governed_context
            .as_ref()
            .unwrap()
            .capsule()
            .context_cut,
        3
    );

    // Exit 2: SideQuest -> SpawnSiblingTask spawns an independent TaskActor!
    registry
        .enter_detour(
            &task_id,
            DetourMode::SideQuestActive,
            DetourNodeId::new("detour-side-quest").unwrap(),
        )
        .unwrap();
    let sibling_id = TaskActorId::new("task-sibling-1").unwrap();
    registry
        .exit_detour(
            &task_id,
            DetourExitKind::SpawnSiblingTask,
            Some((sibling_id.clone(), "Sibling Investigation".to_owned())),
        )
        .unwrap();
    assert!(registry.cursor(&sibling_id).is_some());

    // Exit 3 & 4: ReturnToOrigin and AbortDetour return cleanly without mutating cut 3.
    for (node, exit) in [
        ("detour-return", DetourExitKind::ReturnToOrigin),
        ("detour-abort", DetourExitKind::AbortDetour),
    ] {
        registry
            .enter_detour(
                &task_id,
                DetourMode::SideQuestActive,
                DetourNodeId::new(node).unwrap(),
            )
            .unwrap();
        registry.exit_detour(&task_id, exit, None).unwrap();
    }
    assert_eq!(
        registry.snapshot().actors[&task_id]
            .governed_context
            .as_ref()
            .unwrap()
            .capsule()
            .context_cut,
        3
    );
}

#[tokio::test]
async fn durable_checkpoint_round_trip_and_async_executor_preserve_epoch_and_detour() {
    use marlin_agent_runtime::{
        DetourMode, DetourNodeId, DisclosureDepth, GovernedContextCapsule, KvPrefixDigest,
    };

    let registry = TaskActorRuntimeRegistry::new();
    let task_id = TaskActorId::new("task-durable-01").unwrap();
    let peek_id = TaskActorId::new("task-archived-99").unwrap();
    registry
        .register_actor(
            task_id.clone(),
            "Durable Graph Task",
            TaskActorScopeMode::Project,
        )
        .unwrap();
    registry.set_focus(Some(task_id.clone())).unwrap();
    registry.open_read_only_peek(peek_id.clone()).unwrap();
    registry
        .bind_governed_context(GovernedContextCapsule {
            task_id: task_id.clone(),
            context_cut: 4,
            kv_prefix_digest: KvPrefixDigest::new("sha256:durable-kv-cut-4").unwrap(),
            disclosure_depth: DisclosureDepth::L2,
            has_active_defeater: false,
            quarantined_memory_count: 2,
            sandbox_admitted: true,
            cedar_handoff_valid: true,
            detour_mode: DetourMode::Mainline,
            auto_archive_enabled: true,
        })
        .unwrap();

    // Execute through async executor boundary and automatically reconcile receipt -> epoch 2.
    let (admitted, decision) = registry
        .execute_and_reconcile(
            MarlinDispatchEnvelope {
                request_id: DispatchRequestId::new("req-exec-1").unwrap(),
                task_id: task_id.clone(),
                operation: GraphDispatchOperation::ExecuteFrontier,
                fencing_epoch: FencingEpoch::new(1).unwrap(),
                scope_mode: TaskActorScopeMode::Project,
                join_node_id: None,
                substrate_target: GraphSubstrateTarget::SqliteTurso,
            },
            |admitted| async move {
                MarlinExecutionReceipt {
                    request_id: admitted.envelope().request_id.clone(),
                    task_id: admitted.envelope().task_id.clone(),
                    fencing_epoch: admitted.envelope().fencing_epoch,
                    status: ExecutionReceiptStatus::Ok,
                }
            },
        )
        .await
        .unwrap();
    assert_eq!(admitted.envelope().fencing_epoch.value(), 1);
    assert!(decision.accepted);
    assert_eq!(decision.next_epoch.value(), 2);

    // Enter a BlockerActive detour before checkpointing.
    registry
        .enter_detour(
            &task_id,
            DetourMode::BlockerActive,
            DetourNodeId::new("detour-durable-blocker").unwrap(),
        )
        .unwrap();

    // Save atomic checkpoint and restore into a brand-new registry instance.
    let dir = tempfile::tempdir().unwrap();
    let checkpoint = dir.path().join("task-actors-checkpoint.json");
    let saved = registry.save_checkpoint_file(&checkpoint).unwrap();
    let restored = TaskActorRuntimeRegistry::load_checkpoint_file(&checkpoint).unwrap();
    assert_eq!(restored.snapshot(), saved);

    // After restart, epoch 1 late receipt MUST still be rejected as split-brain!
    let late = restored
        .reconcile_receipt(&MarlinExecutionReceipt {
            request_id: DispatchRequestId::new("req-exec-1").unwrap(),
            task_id: task_id.clone(),
            fencing_epoch: FencingEpoch::new(1).unwrap(),
            status: ExecutionReceiptStatus::Ok,
        })
        .unwrap();
    assert!(TaskActorRuntimeRegistry::is_stale_split_brain_rejection(
        &late
    ));
    assert_eq!(restored.cursor(&task_id).unwrap().fencing_epoch.value(), 2);
}

#[test]
fn sm21_concurrent_save_checkpoint_file_has_zero_tmp_collisions_and_zero_torn_reads() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let dir = tempfile::tempdir().expect("tempdir");
    let path = Arc::new(dir.path().join("task-actor-state.json"));
    let registry = Arc::new(TaskActorRuntimeRegistry::new());
    registry
        .register_actor(
            TaskActorId::new("actor-sm21-a").expect("id"),
            "SM21 Initial Actor",
            TaskActorScopeMode::Project,
        )
        .expect("register");
    registry
        .save_checkpoint_file(&path)
        .expect("initial checkpoint save");

    let done = Arc::new(AtomicBool::new(false));
    let reader_path = Arc::clone(&path);
    let reader_done = Arc::clone(&done);
    let reader = std::thread::spawn(move || {
        let mut reads = 0usize;
        while !reader_done.load(Ordering::Acquire) {
            let bytes =
                std::fs::read(&*reader_path).expect("SM21 live checkpoint file must always exist");
            let parsed = TaskActorRuntimeRegistry::from_snapshot_json_bytes(&bytes);
            assert!(
                parsed.is_ok(),
                "SM21 torn/corrupt checkpoint read ({} bytes): {:?}",
                bytes.len(),
                parsed.err()
            );
            reads += 1;
        }
        reads
    });

    let mut writers = Vec::new();
    for w in 0..8usize {
        let p = Arc::clone(&path);
        let reg = Arc::clone(&registry);
        writers.push(std::thread::spawn(move || {
            for iter in 0..30usize {
                let res = reg.save_checkpoint_file(&p);
                assert!(
                    res.is_ok(),
                    "SM21 shared-.tmp collision on writer {w} iter {iter}: {:?}",
                    res.err()
                );
            }
        }));
    }

    for handle in writers {
        handle.join().expect("writer thread panicked");
    }
    done.store(true, Ordering::Release);
    let reads = reader.join().expect("reader thread panicked");
    assert!(reads > 0, "reader must observe live checkpoint reads");

    let leftover_tmps: Vec<_> = std::fs::read_dir(dir.path())
        .expect("read_dir")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp"))
        .collect();
    assert!(
        leftover_tmps.is_empty(),
        "SM21 orphaned temp files remained: {leftover_tmps:?}"
    );
}
