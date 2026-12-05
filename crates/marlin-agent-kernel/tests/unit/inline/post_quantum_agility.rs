// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `post_quantum_agility`.

use super::{
    CryptoSuite, HybridSignatureEnvelope, PostQuantumAgilityGate, PostQuantumRejection,
    SignatureDomainTag,
};

fn hex64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn clean_env(ots_leaf_index: u64) -> HybridSignatureEnvelope {
    HybridSignatureEnvelope {
        envelope_id: format!("env-{ots_leaf_index}"),
        suite: CryptoSuite::HybridEd25519MlDsa65,
        domain_tag: SignatureDomainTag::new("marlin.governance.release.v1"),
        payload_digest: hex64('a'),
        classical_leg_verified: true,
        pq_leg_verified: true,
        ots_leaf_index,
    }
}

#[test]
fn b17_admits_clean_dual_leg_hybrid_and_blocks_ots_leaf_reuse() {
    let mut gate = PostQuantumAgilityGate::default();
    let r1 = gate.admit_envelope(&clean_env(1)).expect("fresh leaf 1");
    assert_eq!(r1.receipt_digest.len(), 64);
    assert_eq!(gate.verified_count(), 1);

    assert_eq!(
        gate.admit_envelope(&clean_env(1)),
        Err(PostQuantumRejection::OtsLeafReuseDetected { ots_leaf_index: 1 })
    );
}

#[test]
fn b17_refuses_suite_downgrade_and_deprecated_suite() {
    let mut gate = PostQuantumAgilityGate::default();
    let mut downgraded = clean_env(2);
    downgraded.suite = CryptoSuite::ClassicalOnlyEd25519;
    assert!(matches!(
        gate.admit_envelope(&downgraded),
        Err(PostQuantumRejection::SuiteDowngradeRefused { .. })
    ));

    gate.deprecate_suite(CryptoSuite::HybridEd25519MlDsa65);
    assert_eq!(
        gate.admit_envelope(&clean_env(3)),
        Err(PostQuantumRejection::DeprecatedSuiteRefused {
            suite: CryptoSuite::HybridEd25519MlDsa65
        })
    );
}

#[test]
fn b17_refuses_single_leg_bypass_in_either_direction() {
    let mut gate = PostQuantumAgilityGate::default();
    let mut missing_pq = clean_env(4);
    missing_pq.pq_leg_verified = false;
    assert!(matches!(
        gate.admit_envelope(&missing_pq),
        Err(PostQuantumRejection::SingleLegBypassRefused {
            classical_leg_verified: true,
            pq_leg_verified: false
        })
    ));

    let mut missing_classical = clean_env(5);
    missing_classical.classical_leg_verified = false;
    assert!(matches!(
        gate.admit_envelope(&missing_classical),
        Err(PostQuantumRejection::SingleLegBypassRefused {
            classical_leg_verified: false,
            pq_leg_verified: true
        })
    ));
}
