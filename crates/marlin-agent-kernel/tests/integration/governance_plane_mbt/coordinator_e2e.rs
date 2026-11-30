// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! End-to-end async `TokioGraphLoopController` + `BackendSecurityGovernanceCoordinator` test.

use std::sync::Arc;

use marlin_agent_kernel::{
    AgentFlowLoopProgramRuntimeHandoffExecutor, BackendSecurityGovernanceCoordinator,
    ChatroomIngressGovernor, DelegatedAgentAuthzLedger, DelegationScopeLevel, DelegationTicketId,
    ExecutionCircuitBreaker, ExternalIngressRequest, GenericLoopMachineReceipt,
    GenericLoopMachineStepIndex, GovernanceActorId, GovernanceChannelId, GovernanceGateId,
    GovernancePlaneRejection, GovernancePrincipal, GovernanceTenantId,
    LoopProgramRuntimeHandoffExecutor, LoopProgramRuntimeHandoffPlan, LoopProgramRuntimeOwner,
    LoopProgramRuntimeSideEffectExecutor, LoopProgramRuntimeSideEffectStatus,
    LoopProgramToolProcessCommandTemplate, LoopProgramToolProcessProgram,
    MultiTenantIsolationFence, StaticLoopProgramToolProcessResolver, TenantExecutionTicketId,
    TokioGraphLoopController, TokioGraphLoopKernel, ToolBudgetUnits, ToolIfcContext,
};
use marlin_agent_protocol::{
    LoopProgramActionKind, LoopProgramEventKind, LoopProgramId, LoopProgramStateId,
    LoopProgramTransitionId,
};
use marlin_agent_runtime::TokioAgentRuntime;

#[cfg(unix)]
#[tokio::test]
async fn unified_backend_governance_coordinator_enforces_auto_trip_step_up_and_os_cutoff() {
    let tenant_a = GovernanceTenantId::new("tenant-alpha").unwrap();
    let tenant_b = GovernanceTenantId::new("tenant-beta").unwrap();
    let human_id = GovernanceActorId::new("ops-alice").unwrap();
    let agent_id = GovernanceActorId::new("marlin-agent-exec").unwrap();
    let ch_sec = GovernanceChannelId::new("ch-security").unwrap();

    let human = GovernancePrincipal::Human(human_id.clone());
    let agent = GovernancePrincipal::DelegatedAgent {
        agent_id: agent_id.clone(),
        acting_for: human_id.clone(),
    };

    let breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(4)));
    let mut tenants = MultiTenantIsolationFence::new(tenant_a.clone());
    tenants.register_tenant(tenant_b.clone());

    let coord = BackendSecurityGovernanceCoordinator::new(
        Arc::clone(&breaker),
        DelegatedAgentAuthzLedger::new(
            human_id.clone(),
            DelegationScopeLevel::WorkspaceWrite,
            true,
        ),
        tenants,
        ChatroomIngressGovernor::new(ch_sec.clone()),
    );

    // Build controller wired directly with the coordinator's authoritative breaker.
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let sentinel = temp_dir.path().join("coordinator-ran.sentinel");
    let resolver = StaticLoopProgramToolProcessResolver::new(
        vec![
            LoopProgramToolProcessCommandTemplate::new(
                "agent-flow.tool-intent",
                ["loop-program.dispatch-tools"],
                LoopProgramToolProcessProgram::new("/bin/sh"),
            )
            .with_args(["-c".to_owned(), format!("touch '{}'", sentinel.display())]),
        ]
        .into_boxed_slice(),
    );
    let executor = LoopProgramRuntimeSideEffectExecutor::new(resolver)
        .with_execution_breaker(coord.execution_breaker());
    let _controller =
        TokioGraphLoopController::new(TokioGraphLoopKernel::new("run-gov-e2e", "graph-gov-e2e"))
            .with_loop_program_side_effect_executor(executor.clone())
            .with_execution_breaker(coord.execution_breaker())
            .with_tool_ifc_context(ToolIfcContext::clean_trusted());

    let plan = LoopProgramRuntimeHandoffPlan::from_receipts(
        LoopProgramId::new("gov-e2e"),
        &[GenericLoopMachineReceipt {
            program_id: LoopProgramId::new("gov-e2e"),
            step_index: GenericLoopMachineStepIndex::new(1),
            transition_id: LoopProgramTransitionId::new("t-1"),
            from: LoopProgramStateId::new("start"),
            event: LoopProgramEventKind::RuntimeReceipt,
            action: LoopProgramActionKind::DispatchTools,
            to: LoopProgramStateId::new("done"),
            stopped: false,
        }],
    );
    let handoff = AgentFlowLoopProgramRuntimeHandoffExecutor::new(LoopProgramRuntimeOwner::new(
        "agent-flow-runtime",
    ))
    .execute_plan(&plan);

    // 1. Forged external chatroom ingress auto-trips the backend breaker & blocks real OS process!
    let forged_err = coord
        .ingest_chatroom_event(&ExternalIngressRequest {
            origin_verified: false,
            claims_gate_receipt: true,
            target_channel: ch_sec.clone(),
            thread_root_channel: ch_sec.clone(),
        })
        .expect_err("forged ingress must fail");
    assert_eq!(
        forged_err,
        GovernancePlaneRejection::ForgedExternalIngressDenied
    );
    assert!(coord.execution_breaker().snapshot().unwrap().tripped);

    let (runtime, _events) = TokioAgentRuntime::new(4);
    let blocked = executor.execute(&runtime.context(), &handoff).await;
    assert_eq!(blocked.status, LoopProgramRuntimeSideEffectStatus::Failed);
    assert!(
        !sentinel.exists(),
        "forged ingress auto-trip must block OS spawn"
    );

    // 2. Neither AI agent nor human without RFC 9470 step-up can re-arm!
    assert!(matches!(
        coord.rearm_breaker_with_step_up(&agent),
        Err(GovernancePlaneRejection::AgentImpersonationDenied { .. })
    ));
    assert!(matches!(
        coord.rearm_breaker_with_step_up(&human),
        Err(GovernancePlaneRejection::StepUpVerificationRequired)
    ));

    // 3. Verified human performs step-up -> re-arms breaker (epoch 2).
    coord
        .with_ledgers(|del, _, _, _| del.perform_step_up())
        .unwrap();
    let rearm = coord.rearm_breaker_with_step_up(&human).unwrap();
    assert_eq!(rearm.new_epoch.get(), 2);

    // 4. Valid external chatroom ingress taints channel -> blocks side effect until human approves gate!
    coord
        .ingest_chatroom_event(&ExternalIngressRequest {
            origin_verified: true,
            claims_gate_receipt: false,
            target_channel: ch_sec.clone(),
            thread_root_channel: ch_sec.clone(),
        })
        .unwrap();

    let (tenant_ticket, obo_ticket) = coord
        .with_ledgers(|del, ten, _, _| {
            let tt = ten.issue_ticket(TenantExecutionTicketId::new("tt-alpha-1")?)?;
            let ot = del.delegate_to_agent(
                DelegationTicketId::new("obo-alpha-1")?,
                agent_id.clone(),
                DelegationScopeLevel::ReadOnly,
            )?;
            Ok((tt, ot))
        })
        .unwrap();

    // Cross-tenant deputy rejected!
    assert!(matches!(
        coord.authorize_governed_side_effect(marlin_agent_kernel::GovernedSideEffectRequest {
            tenant_ticket: &tenant_ticket,
            target_tenant: &tenant_b,
            delegation_ticket: Some(&obo_ticket),
            tool_label: "tool-exec".to_owned(),
            ifc: &ToolIfcContext::clean_trusted(),
        }),
        Err(GovernancePlaneRejection::CrossTenantDeputyDenied { .. })
    ));

    // Same-tenant still blocked by tainted chatroom without human gate approval!
    assert!(matches!(
        coord.authorize_governed_side_effect(marlin_agent_kernel::GovernedSideEffectRequest {
            tenant_ticket: &tenant_ticket,
            target_tenant: &tenant_a,
            delegation_ticket: None,
            tool_label: "tool-exec".to_owned(),
            ifc: &ToolIfcContext::clean_trusted(),
        }),
        Err(GovernancePlaneRejection::TaintedChatroomToolBypassDenied(_))
    ));

    // 5. Human opens & approves one-shot gate -> governed side effect & real OS process succeed!
    let gate_id = GovernanceGateId::new("gate-e2e-1").unwrap();
    coord
        .with_ledgers(|_, _, chat, _| {
            chat.request_human_gate(gate_id.clone())?;
            chat.resolve_human_gate(&human, &gate_id, true)?;
            Ok(())
        })
        .unwrap();

    let commit_receipt = coord
        .authorize_governed_side_effect(marlin_agent_kernel::GovernedSideEffectRequest {
            tenant_ticket: &tenant_ticket,
            target_tenant: &tenant_a,
            delegation_ticket: Some(&obo_ticket),
            tool_label: "tool-exec".to_owned(),
            ifc: &ToolIfcContext::clean_trusted(),
        })
        .expect("governed side effect succeeds once tenant, OBO, human gate, and breaker all pass");
    assert_eq!(commit_receipt.trip_epoch.get(), 2);

    let ok = executor.execute(&runtime.context(), &handoff).await;
    assert_eq!(ok.status, LoopProgramRuntimeSideEffectStatus::Completed);
    assert!(
        sentinel.exists(),
        "real OS process should succeed after step-up re-arm"
    );
}
