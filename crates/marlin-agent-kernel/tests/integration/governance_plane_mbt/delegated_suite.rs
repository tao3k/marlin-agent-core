// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! DelegatedAgentAuthz upstream and backend overlay Quint MBT suite.

use std::sync::Arc;

use marlin_agent_kernel::{
    DelegatedAgentAuthzLedger, DelegatedAgentTicket, DelegationScopeLevel, DelegationTicketId,
    ExecutionCircuitBreaker, GovernanceActorId, GovernancePlaneRejection, GovernancePrincipal,
    ToolBudgetUnits,
};

use super::{
    itf_json::{JsonVal, h_bool, h_i64, state_h},
    runner::{find_quint_tooling, generate_itf_traces, workspace_root},
};

fn replay_delegated_authz_traces(traces: &[(String, Vec<JsonVal>)], overlay_mode: bool) -> usize {
    let human_id = GovernanceActorId::new("alice").unwrap();
    let agent_id = GovernanceActorId::new("marlin-agent-1").unwrap();
    let human = GovernancePrincipal::Human(human_id.clone());
    let agent = GovernancePrincipal::DelegatedAgent {
        agent_id: agent_id.clone(),
        acting_for: human_id.clone(),
    };

    let mut countermodels_refused = 0usize;

    for (trace_name, states) in traces {
        let mut ledger = DelegatedAgentAuthzLedger::new(
            human_id.clone(),
            DelegationScopeLevel::WorkspaceWrite,
            true,
        )
        .with_single_delegation_enforced(true);
        let breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(4)));
        let mut active_ticket: Option<DelegatedAgentTicket> = None;
        let mut seq = 0u64;

        for pair in states.windows(2) {
            let prev = state_h(&pair[0]);
            let next = state_h(&pair[1]);

            let scope_amp = h_bool(next, "scopeAmplified") && !h_bool(prev, "scopeAmplified");
            let impersonated =
                h_bool(next, "impersonatedHuman") && !h_bool(prev, "impersonatedHuman");
            let zombie =
                h_bool(next, "zombieDelegatedUse") && !h_bool(prev, "zombieDelegatedUse");
            let unverified_priv =
                h_bool(next, "unverifiedPrivileged") && !h_bool(prev, "unverifiedPrivileged");
            let breaker_no_stepup = overlay_mode
                && h_bool(next, "breakerRearmedWithoutStepUp")
                && !h_bool(prev, "breakerRearmedWithoutStepUp");

            if scope_amp {
                seq += 1;
                let tid = DelegationTicketId::new(format!("amp-{seq}")).unwrap();
                let err = ledger
                    .delegate_to_agent(tid, agent_id.clone(), DelegationScopeLevel::PrivilegedAdmin)
                    .expect_err("OBO scope amplification must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::ScopeAmplificationDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if impersonated {
                let err = ledger
                    .approve_human_only_gate(&agent)
                    .expect_err("AI agent impersonating human gate must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::AgentImpersonationDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if zombie {
                let ticket = active_ticket.as_ref().expect("active ticket before zombie use");
                let err = ledger
                    .execute_delegated(ticket)
                    .expect_err("revoked zombie OBO delegation must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::ZombieDelegationDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if unverified_priv {
                let err = ledger
                    .execute_privileged_human(&human)
                    .expect_err("privileged human action without step-up must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::StepUpVerificationRequired
                ));
                countermodels_refused += 1;
                break;
            }
            if breaker_no_stepup {
                // Violation can come either from an AI agent re-arming while the human has
                // fresh step-up, OR from a human lacking verified step-up/sign-in.
                if ledger.is_signed_in() && ledger.is_step_up_fresh() {
                    let err = ledger
                        .execute_privileged_human(&agent)
                        .expect_err("AI agent re-arming breaker even while human has step-up must be refused");
                    assert!(matches!(
                        err,
                        GovernancePlaneRejection::AgentImpersonationDenied { .. }
                    ));
                } else {
                    let err = ledger
                        .execute_privileged_human(&human)
                        .expect_err("breaker re-arm without RFC 9470 step-up must be refused");
                    assert!(matches!(
                        err,
                        GovernancePlaneRejection::StepUpVerificationRequired
                    ));
                }
                countermodels_refused += 1;
                break;
            }

            // Safe transitions:
            let prev_signed = h_bool(prev, "humanSignedIn");
            let next_signed = h_bool(next, "humanSignedIn");
            let prev_step = h_bool(prev, "stepUpFresh");
            let next_step = h_bool(next, "stepUpFresh");
            let prev_del = h_bool(prev, "delegatedActive");
            let next_del = h_bool(next, "delegatedActive");
            let prev_gates = h_i64(prev, "humanGatesApproved");
            let next_gates = h_i64(next, "humanGatesApproved");

            if prev_signed && !next_signed {
                let epoch = ledger.revoke_human_session().unwrap();
                assert_eq!(epoch.get() as i64, h_i64(next, "humanAuthEpoch"));
            } else if !prev_signed && next_signed {
                let epoch = ledger
                    .reauthenticate_human(h_bool(next, "emailVerified"))
                    .unwrap();
                assert_eq!(epoch.get() as i64, h_i64(next, "humanAuthEpoch"));
            } else if !prev_step && next_step {
                ledger
                    .perform_step_up()
                    .unwrap_or_else(|e| panic!("safe step-up failed in {trace_name}: {e}"));
            } else if !prev_del && next_del {
                seq += 1;
                let tid = DelegationTicketId::new(format!("obo-{seq}")).unwrap();
                let scope =
                    DelegationScopeLevel::from_level(h_i64(next, "delegatedScopeLevel") as u8)
                        .unwrap();
                let ticket = ledger
                    .delegate_to_agent(tid, agent_id.clone(), scope)
                    .unwrap_or_else(|e| panic!("safe delegate failed in {trace_name}: {e}"));
                active_ticket = Some(ticket);
            } else if prev_del && !next_del {
                let ticket = active_ticket.take().expect("ticket for safe execute");
                ledger
                    .execute_delegated(&ticket)
                    .unwrap_or_else(|e| panic!("safe execute_delegated failed in {trace_name}: {e}"));
            } else if next_gates == prev_gates + 1 {
                ledger.approve_human_only_gate(&human).unwrap();
            } else if prev_step && !next_step && next_signed {
                ledger.execute_privileged_human(&human).unwrap();
                if overlay_mode && h_bool(prev, "backendBreakerTripped") && !h_bool(next, "backendBreakerTripped") {
                    let b_actor = marlin_agent_kernel::BreakerActor::VerifiedHuman(
                        marlin_agent_kernel::BreakerActorId::new("alice").unwrap(),
                    );
                    breaker.rearm(&b_actor).unwrap();
                }
            } else if overlay_mode && !h_bool(prev, "backendBreakerTripped") && h_bool(next, "backendBreakerTripped") {
                breaker
                    .trip(marlin_agent_kernel::BreakerTripReason::new("overlay-trip").unwrap())
                    .unwrap();
            }
        }
    }

    countermodels_refused
}

#[test]
fn mbt_delegated_agent_authz_upstream_and_backend_overlay() {
    let (_, models_dir) = find_quint_tooling().expect("quint tooling");
    let upstream_path =
        models_dir.join("threat/identity/delegated-agent-authz/DelegatedAgentAuthz.qnt");
    let upstream_traces = generate_itf_traces(
        &upstream_path,
        "delegated_agent_authz",
        &[
            "stepScopeAmplification",
            "stepActorImpersonation",
            "stepZombieDelegation",
            "stepStepUpBypass",
        ],
    );
    let refused_up = replay_delegated_authz_traces(&upstream_traces, false);
    assert!(refused_up >= 4, "expected 4 upstream OBO countermodels refused, got {refused_up}");

    let overlay_path =
        workspace_root().join("dev/quint/threat/MarlinBackendDelegatedAuthzOverlay.qnt");
    let overlay_traces = generate_itf_traces(
        &overlay_path,
        "marlin_backend_delegated_authz_overlay",
        &[
            "stepScopeAmplification",
            "stepActorImpersonation",
            "stepZombieDelegation",
            "stepStepUpBypass",
            "stepBreakerRearmWithoutStepUp",
        ],
    );
    let refused_ov = replay_delegated_authz_traces(&overlay_traces, true);
    assert!(refused_ov >= 5, "expected 5 overlay OBO countermodels refused, got {refused_ov}");
}

// ---------------------------------------------------------------------------
