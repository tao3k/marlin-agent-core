// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! MultiTenantIsolation and GovernanceSod upstream and overlay Quint MBT suite.

use marlin_agent_kernel::{
    DualControlSodLedger, GovernanceActorId, GovernancePlaneRejection, GovernanceProposalId,
    GovernanceTenantId, MultiTenantIsolationFence, TenantExecutionTicket,
    TenantExecutionTicketId, TenantOutboxEntryId,
};

use super::{
    itf_json::{JsonVal, h_bool, h_i64, state_h},
    runner::{find_quint_tooling, generate_itf_traces, workspace_root},
};

fn replay_multi_tenant_traces(traces: &[(String, Vec<JsonVal>)], overlay_mode: bool) -> usize {
    let t1 = GovernanceTenantId::new("tenant-1").unwrap();
    let t2 = GovernanceTenantId::new("tenant-2").unwrap();
    let actor1 = GovernanceActorId::new("admin-1").unwrap();
    let actor2 = GovernanceActorId::new("admin-2").unwrap();
    let prop_id = GovernanceProposalId::new("tenant-admin-op").unwrap();

    let tenant_for = |n: i64| if n == 1 { t1.clone() } else { t2.clone() };
    let actor_for = |n: i64| if n == 1 { actor1.clone() } else { actor2.clone() };

    let mut countermodels_refused = 0usize;

    for (trace_name, states) in traces {
        let mut fence = MultiTenantIsolationFence::new(t1.clone());
        fence.register_tenant(t2.clone());
        let mut sod = DualControlSodLedger::new();

        let mut active_ticket: Option<TenantExecutionTicket> = None;
        let mut pre_vetoed = false;
        let mut seq = 0u64;

        for pair in states.windows(2) {
            let prev = state_h(&pair[0]);
            let next = state_h(&pair[1]);

            let cross_tenant = h_bool(next, "crossTenantLeak") && !h_bool(prev, "crossTenantLeak");
            let stale_tenant = h_bool(next, "staleTenantUse") && !h_bool(prev, "staleTenantUse");
            let cross_flush =
                h_bool(next, "crossTenantFlush") && !h_bool(prev, "crossTenantFlush");
            let sod_self = overlay_mode
                && h_bool(next, "sodSelfApprovalLeak")
                && !h_bool(prev, "sodSelfApprovalLeak");
            let veto_override = overlay_mode
                && h_bool(next, "vetoOverrideLeak")
                && !h_bool(prev, "vetoOverrideLeak");

            if cross_tenant {
                let ticket = active_ticket.as_ref().expect("ticket for cross-tenant test");
                let wrong = if ticket.tenant_id == t1 { &t2 } else { &t1 };
                let err = fence
                    .enforce_ticket(ticket, wrong)
                    .expect_err("cross-tenant deputy must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::CrossTenantDeputyDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if stale_tenant {
                let ticket = active_ticket.as_ref().expect("revoked ticket");
                let target = ticket.tenant_id.clone();
                let err = fence
                    .enforce_ticket(ticket, &target)
                    .expect_err("revoked tenant ticket must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::RevokedTenantTicketDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if cross_flush {
                let err = fence
                    .flush_outbox()
                    .expect_err("cross-tenant outbox flush must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::CrossTenantOutboxFlushDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if sod_self {
                let proposer = actor_for(h_i64(prev, "adminProposer"));
                let err = sod
                    .approve(&prop_id, proposer)
                    .expect_err("SoD self-approval must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::SodSelfApprovalDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if veto_override {
                let err = sod
                    .execute(&prop_id)
                    .expect_err("executing vetoed SoD proposal must be refused");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::VetoedProposalDenied(_)
                ));
                countermodels_refused += 1;
                break;
            }

            // Safe transitions:
            if h_i64(prev, "activeTenant") != h_i64(next, "activeTenant") {
                fence
                    .switch_active_tenant(tenant_for(h_i64(next, "activeTenant")))
                    .unwrap();
            } else if !h_bool(prev, "tenant1Revoked") && h_bool(next, "tenant1Revoked") {
                fence.revoke_tenant(&t1).unwrap();
            } else if !h_bool(prev, "tenant2Revoked") && h_bool(next, "tenant2Revoked") {
                fence.revoke_tenant(&t2).unwrap();
            } else if !h_bool(prev, "ticketIssued") && h_bool(next, "ticketIssued") {
                seq += 1;
                let tid = TenantExecutionTicketId::new(format!("tt-{seq}")).unwrap();
                active_ticket = Some(fence.issue_ticket(tid).unwrap());
            } else if h_bool(prev, "ticketIssued")
                && !h_bool(next, "ticketIssued")
                && h_i64(next, "executedCount") == h_i64(prev, "executedCount") + 1
            {
                let ticket = active_ticket.take().unwrap();
                let target = ticket.tenant_id.clone();
                fence
                    .enforce_ticket(&ticket, &target)
                    .unwrap_or_else(|e| panic!("safe enforce_ticket failed in {trace_name}: {e}"));
            } else if !h_bool(prev, "outboxPending") && h_bool(next, "outboxPending") {
                seq += 1;
                let oid = TenantOutboxEntryId::new(format!("ob-{seq}")).unwrap();
                fence.enqueue_outbox(oid, "sync-event").unwrap();
            } else if h_bool(prev, "outboxPending") && !h_bool(next, "outboxPending") {
                fence
                    .flush_outbox()
                    .unwrap_or_else(|e| panic!("safe flush_outbox failed in {trace_name}: {e}"));
            } else if overlay_mode {
                if h_i64(prev, "adminProposer") == 0 && h_i64(next, "adminProposer") > 0 {
                    sod.propose(prop_id.clone(), actor_for(h_i64(next, "adminProposer")))
                        .unwrap();
                    if pre_vetoed {
                        sod.veto(&prop_id).unwrap();
                    }
                } else if h_i64(prev, "adminApprover") == 0 && h_i64(next, "adminApprover") > 0 {
                    sod.approve(&prop_id, actor_for(h_i64(next, "adminApprover")))
                        .unwrap();
                } else if !h_bool(prev, "adminVetoed") && h_bool(next, "adminVetoed") {
                    if sod.proposal(&prop_id).is_some() {
                        sod.veto(&prop_id).unwrap();
                    } else {
                        pre_vetoed = true;
                    }
                } else if !h_bool(prev, "adminExecuted") && h_bool(next, "adminExecuted") {
                    sod.execute(&prop_id).unwrap();
                }
            }
        }
    }

    countermodels_refused
}

#[test]
fn mbt_multi_tenant_isolation_and_sod_upstream_and_overlay() {
    let (_, models_dir) = find_quint_tooling().expect("quint tooling");

    // 1. Upstream MultiTenantIsolation
    let mt_path = models_dir.join("threat/zero-trust/multi-tenant-isolation/MultiTenantIsolation.qnt");
    let mt_traces = generate_itf_traces(
        &mt_path,
        "multi_tenant_isolation",
        &[
            "stepCrossTenantDeputy",
            "stepRevokedTenantUse",
            "stepCrossTenantFlush",
        ],
    );
    let refused_mt = replay_multi_tenant_traces(&mt_traces, false);
    assert!(refused_mt >= 3, "expected 3 multi-tenant countermodels refused, got {refused_mt}");

    // 2. Backend Overlay MultiTenant + Dual-Control SoD
    let ov_path =
        workspace_root().join("dev/quint/threat/MarlinBackendMultiTenantSodOverlay.qnt");
    let ov_traces = generate_itf_traces(
        &ov_path,
        "marlin_backend_multi_tenant_sod_overlay",
        &[
            "stepCrossTenantDeputy",
            "stepRevokedTenantUse",
            "stepCrossTenantFlush",
            "stepTenantAdminSelfApproval",
            "stepTenantAdminVetoOverride",
        ],
    );
    let refused_ov = replay_multi_tenant_traces(&ov_traces, true);
    assert!(refused_ov >= 5, "expected 5 overlay multi-tenant+SoD countermodels refused, got {refused_ov}");

    // 3. Upstream GovernanceSod
    let sod_path = models_dir.join("threat/zero-trust/governance-sod/GovernanceSod.qnt");
    let sod_traces = generate_itf_traces(
        &sod_path,
        "governance_sod",
        &["stepSelfApproval", "stepVetoOverride"],
    );
    let a1 = GovernanceActorId::new("alice").unwrap();
    let a2 = GovernanceActorId::new("bob").unwrap();
    let pid = GovernanceProposalId::new("sod-1").unwrap();
    let actor_for = |n: i64| if n == 1 { a1.clone() } else { a2.clone() };
    let mut sod_refused = 0usize;

    for (_name, states) in &sod_traces {
        let mut ledger = DualControlSodLedger::new();
        let mut pre_vetoed = false;
        for pair in states.windows(2) {
            let prev = state_h(&pair[0]);
            let next = state_h(&pair[1]);

            let next_self_exec = h_bool(next, "executed")
                && h_i64(next, "approver") == h_i64(next, "proposer")
                && h_i64(next, "proposer") > 0;
            let next_self_approve = h_i64(prev, "approver") == 0
                && h_i64(next, "approver") > 0
                && h_i64(next, "approver") == h_i64(next, "proposer");
            let next_veto_exec = h_bool(next, "executed") && h_bool(next, "vetoed");

            if next_self_approve || next_self_exec {
                let err = ledger
                    .approve(&pid, actor_for(h_i64(next, "proposer")))
                    .expect_err("GovernanceSod must refuse self-approval");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::SodSelfApprovalDenied { .. }
                ));
                sod_refused += 1;
                break;
            }
            if next_veto_exec {
                let err = ledger
                    .execute(&pid)
                    .expect_err("GovernanceSod must refuse veto override");
                assert!(matches!(
                    err,
                    GovernancePlaneRejection::VetoedProposalDenied(_)
                ));
                sod_refused += 1;
                break;
            }

            if h_i64(prev, "proposer") == 0 && h_i64(next, "proposer") > 0 {
                ledger
                    .propose(pid.clone(), actor_for(h_i64(next, "proposer")))
                    .unwrap();
                if pre_vetoed {
                    ledger.veto(&pid).unwrap();
                }
            } else if h_i64(prev, "approver") == 0 && h_i64(next, "approver") > 0 {
                ledger
                    .approve(&pid, actor_for(h_i64(next, "approver")))
                    .unwrap();
            } else if !h_bool(prev, "vetoed") && h_bool(next, "vetoed") {
                if ledger.proposal(&pid).is_some() {
                    ledger.veto(&pid).unwrap();
                } else {
                    pre_vetoed = true;
                }
            } else if !h_bool(prev, "executed") && h_bool(next, "executed") {
                ledger.execute(&pid).unwrap();
            }
        }
    }
    assert!(sod_refused >= 2, "expected 2 GovernanceSod countermodels refused, got {sod_refused}");
}

// ---------------------------------------------------------------------------
