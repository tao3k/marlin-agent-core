// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `zk_selective_disclosure`.

use super::{BTreeSet, ZkDisclosureClaim, ZkDisclosureRejection, ZkSelectiveDisclosureGate};

fn hex64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn setup_gate_and_claim() -> (ZkSelectiveDisclosureGate, ZkDisclosureClaim) {
    let mut gate = ZkSelectiveDisclosureGate::new(
        BTreeSet::from(["raw_pii".to_owned(), "signing_seed".to_owned()]),
        BTreeSet::from(["eu_kyc_valid".to_owned(), "sanctions_clear".to_owned()]),
    );
    gate.issue_challenge_nonce("zk-chal-01");

    let claim = ZkDisclosureClaim {
        proof_id: "zk-proof-01".to_owned(),
        commitment_root: hex64('9'),
        verifier_challenge_nonce: "zk-chal-01".to_owned(),
        nullifier_hex: hex64('d'),
        disclosed_fields: BTreeSet::from(["jurisdiction_tier".to_owned()]),
        proven_predicates: BTreeSet::from([
            "eu_kyc_valid".to_owned(),
            "sanctions_clear".to_owned(),
        ]),
        sigma_proof_verified: true,
    };
    (gate, claim)
}

#[test]
fn b18_admits_clean_selective_disclosure_and_blocks_nullifier_replay() {
    let (mut gate, mut claim) = setup_gate_and_claim();
    let receipt = gate.admit_disclosure(&claim).expect("clean zk proof");
    assert_eq!(receipt.receipt_digest.len(), 64);
    assert_eq!(gate.verified_disclosures(), 1);
    assert!(gate.is_nullifier_spent(&claim.nullifier_hex));

    // Even with a freshly issued challenge nonce, reusing the spent nullifier fails closed.
    gate.issue_challenge_nonce("zk-chal-02");
    claim.verifier_challenge_nonce = "zk-chal-02".to_owned();
    assert!(matches!(
        gate.admit_disclosure(&claim),
        Err(ZkDisclosureRejection::NullifierReplayDetected { .. })
    ));
}

#[test]
fn b18_refuses_secret_over_disclosure_missing_predicate_and_forged_sigma() {
    let (mut gate, mut claim) = setup_gate_and_claim();

    claim.disclosed_fields.insert("raw_pii".to_owned());
    assert!(matches!(
        gate.admit_disclosure(&claim),
        Err(ZkDisclosureRejection::SecretFieldOverDisclosed { .. })
    ));
    claim.disclosed_fields.remove("raw_pii");

    claim.proven_predicates.remove("sanctions_clear");
    assert!(matches!(
        gate.admit_disclosure(&claim),
        Err(ZkDisclosureRejection::MissingRequiredPredicate { .. })
    ));
    claim.proven_predicates.insert("sanctions_clear".to_owned());

    claim.sigma_proof_verified = false;
    assert!(matches!(
        gate.admit_disclosure(&claim),
        Err(ZkDisclosureRejection::ForgedSigmaProof { .. })
    ));

    // Failed attempts did not burn the challenge or nullifier.
    claim.sigma_proof_verified = true;
    gate.admit_disclosure(&claim)
        .expect("clean retry still succeeds");
}
