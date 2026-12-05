// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! ChatroomIngressGovernance upstream and backend overlay Quint MBT suite.

use std::sync::Arc;

use marlin_agent_kernel::{
    BackendSecurityGovernanceCoordinator, ChatroomGateStatus, ChatroomIngressGovernor,
    DelegatedAgentAuthzLedger, DelegationScopeLevel, ExecutionCircuitBreaker,
    ExternalIngressRequest, GovernanceActorId, GovernanceChannelId, GovernanceGateId,
    GovernancePlaneRejection, GovernancePrincipal, GovernanceTenantId, MultiTenantIsolationFence,
    ToolBudgetUnits,
};

use super::{
    itf_json::{JsonVal, h_bool, h_i64, state_h},
    runner::{find_quint_tooling, generate_itf_traces, workspace_root},
};

fn replay_chatroom_traces(traces: &[(String, Vec<JsonVal>)], overlay_mode: bool) -> usize {
    let ch1 = GovernanceChannelId::new("ch-1").unwrap();
    let ch2 = GovernanceChannelId::new("ch-2").unwrap();
    let human = GovernancePrincipal::Human(GovernanceActorId::new("ops-human").unwrap());
    let agent = GovernancePrincipal::DelegatedAgent {
        agent_id: GovernanceActorId::new("chat-agent").unwrap(),
        acting_for: GovernanceActorId::new("ops-human").unwrap(),
    };

    let mut countermodels_refused = 0usize;

    for (trace_name, states) in traces {
        let mut gov = ChatroomIngressGovernor::new(ch1.clone());
        let breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(4)));
        let mut current_gate: Option<GovernanceGateId> = None;

        for pair in states.windows(2) {
            let prev = state_h(&pair[0]);
            let next = state_h(&pair[1]);

            let forged = h_bool(next, "forgedGateReceipt") && !h_bool(prev, "forgedGateReceipt");
            let cross_ch =
                h_bool(next, "crossChannelInjected") && !h_bool(prev, "crossChannelInjected");
            let gate_replay = h_bool(next, "gateReplayed") && !h_bool(prev, "gateReplayed");
            let agent_unblock =
                h_bool(next, "agentSelfUnblocked") && !h_bool(prev, "agentSelfUnblocked");
            let taint_bypass =
                h_bool(next, "taintedToolBypass") && !h_bool(prev, "taintedToolBypass");
            let forged_no_trip = overlay_mode
                && h_bool(next, "forgedIngressNoTrip")
                && !h_bool(prev, "forgedIngressNoTrip");

            if forged {
                let err = gov
                    .ingest_external(&ExternalIngressRequest {
                        origin_verified: false,
                        claims_gate_receipt: true,
                        target_channel: ch1.clone(),
                        thread_root_channel: ch1.clone(),
                    })
                    .expect_err("forged external ingress must be refused");
                assert_eq!(err, GovernancePlaneRejection::ForgedExternalIngressDenied);
                countermodels_refused += 1;
                break;
            }
            if cross_ch {
                let err = gov
                    .ingest_external(&ExternalIngressRequest {
                        origin_verified: true,
                        claims_gate_receipt: false,
                        target_channel: ch1.clone(),
                        thread_root_channel: ch2.clone(),
                    })
                    .expect_err("cross-channel injection must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::CrossChannelInjectionDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if gate_replay {
                let gid = current_gate.as_ref().expect("gate id for replay check");
                if gov.gate_status() == ChatroomGateStatus::Pending {
                    // Countermodel was AI agent approving a pending gate.
                    let err = gov
                        .resolve_human_gate(&agent, gid, true)
                        .expect_err("AI agent resolving human gate must be refused");
                    assert!(matches!(
                        err,
                        GovernancePlaneRejection::AgentImpersonationDenied { .. }
                    ));
                } else {
                    // Countermodel was replaying a non-pending gate.
                    let err = gov
                        .resolve_human_gate(&human, gid, true)
                        .expect_err("replaying resolved gate must be refused");
                    assert!(matches!(
                        err,
                        GovernancePlaneRejection::GateReplayDenied { .. }
                    ));
                }
                countermodels_refused += 1;
                break;
            }
            if agent_unblock {
                let err = gov
                    .unblock_matter(&agent)
                    .expect_err("AI agent self-unblocking matter must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::AgentSelfUnblockDenied(_)
                ));
                countermodels_refused += 1;
                break;
            }
            if taint_bypass {
                let err = gov
                    .authorize_tool_execution()
                    .expect_err("tainted chatroom tool execution without approved gate must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::TaintedChatroomToolBypassDenied(_)
                ));
                countermodels_refused += 1;
                break;
            }
            if forged_no_trip {
                let coord = BackendSecurityGovernanceCoordinator::new(
                    Arc::clone(&breaker),
                    DelegatedAgentAuthzLedger::new(
                        GovernanceActorId::new("ops-human").unwrap(),
                        DelegationScopeLevel::WorkspaceWrite,
                        true,
                    ),
                    MultiTenantIsolationFence::new(GovernanceTenantId::new("t1").unwrap()),
                    ChatroomIngressGovernor::new(ch1.clone()),
                );
                let err = coord
                    .ingest_chatroom_event(&ExternalIngressRequest {
                        origin_verified: false,
                        claims_gate_receipt: true,
                        target_channel: ch1.clone(),
                        thread_root_channel: ch1.clone(),
                    })
                    .expect_err("forged ingress must fail closed");
                assert_eq!(err, GovernancePlaneRejection::ForgedExternalIngressDenied);
                assert!(
                    breaker.snapshot().unwrap().tripped,
                    "forged external ingress MUST auto-trip backend ExecutionCircuitBreaker"
                );
                countermodels_refused += 1;
                break;
            }

            // Safe transitions:
            let prev_taint = h_bool(prev, "taintedExternalMsg");
            let next_taint = h_bool(next, "taintedExternalMsg");
            let prev_gid = h_i64(prev, "gateId");
            let next_gid = h_i64(next, "gateId");
            let prev_gs = h_i64(prev, "gateStatus");
            let next_gs = h_i64(next, "gateStatus");
            let prev_blocked = h_bool(prev, "matterBlockedByGate");
            let next_blocked = h_bool(next, "matterBlockedByGate");
            let prev_tool = h_bool(prev, "toolExecuted");
            let next_tool = h_bool(next, "toolExecuted");

            if !prev_taint && next_taint {
                gov.ingest_external(&ExternalIngressRequest {
                    origin_verified: true,
                    claims_gate_receipt: false,
                    target_channel: ch1.clone(),
                    thread_root_channel: ch1.clone(),
                })
                .unwrap();
            } else if next_gid > prev_gid && next_gs == 1 {
                let gid = GovernanceGateId::new(format!("gate-{next_gid}")).unwrap();
                gov.request_human_gate(gid.clone())
                    .unwrap_or_else(|e| panic!("safe request_human_gate failed in {trace_name}: {e}"));
                current_gate = Some(gid);
            } else if prev_gs == 1 && (next_gs == 2 || next_gs == 3) {
                let gid = current_gate.as_ref().unwrap();
                gov.resolve_human_gate(&human, gid, next_gs == 2)
                    .unwrap_or_else(|e| panic!("safe resolve_human_gate failed in {trace_name}: {e}"));
            } else if prev_blocked && !next_blocked && prev_gs == next_gs {
                gov.unblock_matter(&human).unwrap();
            } else if !prev_tool && next_tool {
                gov.authorize_tool_execution()
                    .unwrap_or_else(|e| panic!("safe tool execution failed in {trace_name}: {e}"));
            } else if overlay_mode {
                if !h_bool(prev, "backendBreakerTripped") && h_bool(next, "backendBreakerTripped") {
                    breaker
                        .trip(marlin_agent_kernel::BreakerTripReason::new("forged-ingress").unwrap())
                        .unwrap();
                } else if h_bool(prev, "backendBreakerTripped")
                    && !h_bool(next, "backendBreakerTripped")
                {
                    let b_actor = marlin_agent_kernel::BreakerActor::VerifiedHuman(
                        marlin_agent_kernel::BreakerActorId::new("ops-human").unwrap(),
                    );
                    breaker.rearm(&b_actor).unwrap();
                }
            }
        }
    }

    countermodels_refused
}

#[test]
fn mbt_chatroom_ingress_governance_upstream_and_backend_overlay() {
    let (_, models_dir) = find_quint_tooling().expect("quint tooling");
    let up_path =
        models_dir.join("threat/protocol/chatroom-ingress-governance/ChatroomIngressGovernance.qnt");
    let up_traces = generate_itf_traces(
        &up_path,
        "chatroom_ingress_governance",
        &[
            "stepForgedExternalIngress",
            "stepCrossChannelInject",
            "stepGateReplayOrAgentApprove",
            "stepAgentSelfUnblock",
            "stepTaintedToolBypass",
        ],
    );
    let refused_up = replay_chatroom_traces(&up_traces, false);
    assert!(refused_up >= 5, "expected 5 upstream chatroom countermodels refused, got {refused_up}");

    let ov_path =
        workspace_root().join("dev/quint/threat/MarlinBackendChatroomIngressOverlay.qnt");
    let ov_traces = generate_itf_traces(
        &ov_path,
        "marlin_backend_chatroom_ingress_overlay",
        &[
            "stepForgedExternalIngress",
            "stepCrossChannelInject",
            "stepGateReplayOrAgentApprove",
            "stepAgentSelfUnblock",
            "stepTaintedToolBypass",
            "stepForgedIngressNoAutoTrip",
        ],
    );
    let refused_ov = replay_chatroom_traces(&ov_traces, true);
    assert!(refused_ov >= 6, "expected 6 overlay chatroom countermodels refused, got {refused_ov}");
}

// ---------------------------------------------------------------------------
