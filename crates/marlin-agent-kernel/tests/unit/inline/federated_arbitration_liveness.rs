// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `federated_arbitration_liveness`.

use super::{
    ArbitrationCaseId, ArbitrationClaim, ArbitrationPhase, ArbitrationRejection,
    FederatedArbitrationLivenessGate,
};

#[test]
fn b13_admits_acyclic_case_and_blocks_terminal_reentry() {
    let mut gate = FederatedArbitrationLivenessGate::new(2).expect("valid budget");
    let claim = ArbitrationClaim {
        case_id: "arb-01".to_owned(),
        wait_for_edges: vec![("agent-a".to_owned(), "agent-b".to_owned())],
    };
    assert_eq!(gate.attempt_auto_retry(&claim).expect("retry 1"), 1);
    let receipt = gate.admit_clean(&claim).expect("admit clean");
    assert_eq!(receipt.phase, ArbitrationPhase::Admitted);
    assert_eq!(receipt.receipt_digest.len(), 64);

    // Terminal phase is absorbing: retry, re-admit, and escalate all fail closed.
    assert!(matches!(
        gate.attempt_auto_retry(&claim),
        Err(ArbitrationRejection::TerminalReentryRefused {
            phase: ArbitrationPhase::Admitted,
            ..
        })
    ));
    assert!(matches!(
        gate.escalate_or_abort(&ArbitrationCaseId::new("arb-01")),
        Err(ArbitrationRejection::TerminalReentryRefused {
            phase: ArbitrationPhase::Admitted,
            ..
        })
    ));
}

#[test]
fn b13_refuses_unbounded_retry_and_forces_escalation() {
    let mut gate = FederatedArbitrationLivenessGate::new(2).expect("valid budget");
    let claim = ArbitrationClaim {
        case_id: "arb-budget".to_owned(),
        wait_for_edges: Vec::new(),
    };
    assert_eq!(gate.attempt_auto_retry(&claim).expect("retry 1"), 1);
    assert_eq!(gate.attempt_auto_retry(&claim).expect("retry 2"), 2);
    assert!(matches!(
        gate.attempt_auto_retry(&claim),
        Err(ArbitrationRejection::RetryBudgetExhausted { .. })
    ));
    assert!(matches!(
        gate.admit_clean(&claim),
        Err(ArbitrationRejection::RetryBudgetExhausted { .. })
    ));
    let esc = gate
        .escalate_or_abort(&ArbitrationCaseId::new("arb-budget"))
        .expect("escalate");
    assert_eq!(esc.phase, ArbitrationPhase::Escalated);
    assert!(matches!(
        gate.attempt_auto_retry(&claim),
        Err(ArbitrationRejection::TerminalReentryRefused {
            phase: ArbitrationPhase::Escalated,
            ..
        })
    ));
}

#[test]
fn b13_detects_wait_for_deadlock_cycle_and_blocks_retry_until_escalated() {
    let mut gate = FederatedArbitrationLivenessGate::new(3).expect("valid budget");
    let cyclic_claim = ArbitrationClaim {
        case_id: "arb-deadlock".to_owned(),
        wait_for_edges: vec![
            ("org-a".to_owned(), "org-b".to_owned()),
            ("org-b".to_owned(), "org-a".to_owned()),
        ],
    };
    assert!(matches!(
        gate.attempt_auto_retry(&cyclic_claim),
        Err(ArbitrationRejection::DeadlockCycleDetected { .. })
    ));
    // Even with edges cleared, latched deadlock forbids retry or clean admission.
    let cleared_claim = ArbitrationClaim {
        case_id: "arb-deadlock".to_owned(),
        wait_for_edges: Vec::new(),
    };
    assert!(matches!(
        gate.admit_clean(&cleared_claim),
        Err(ArbitrationRejection::DeadlockCycleDetected { .. })
    ));
    let esc = gate
        .escalate_or_abort(&ArbitrationCaseId::new("arb-deadlock"))
        .expect("escalate deadlock");
    assert_eq!(esc.phase, ArbitrationPhase::Escalated);
    assert!(esc.deadlock_detected);
}
