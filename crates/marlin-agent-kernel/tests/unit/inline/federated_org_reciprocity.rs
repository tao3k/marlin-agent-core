// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `federated_org_reciprocity`.

use super::{
    BilateralTreaty, BilateralTreatyId, FederatedOpClaim, FederatedOpId,
    FederatedOrgReciprocityGate, FederatedOrgRejection, FederatedTimestampMs,
};

fn hex64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn setup_gate_and_claim() -> (FederatedOrgReciprocityGate, FederatedOpClaim) {
    let mut gate = FederatedOrgReciprocityGate::new();
    gate.register_treaty(BilateralTreaty {
        treaty_id: "treaty-alpha-beta-v1".to_owned(),
        org_a: "org-alpha".to_owned(),
        org_b: "org-beta".to_owned(),
        treaty_epoch: 1,
        ratified: true,
        expires_at_unix_ms: 1_900_000_000_000,
        dispute_freeze_active: false,
    })
    .expect("register treaty");
    let claim = FederatedOpClaim {
        op_id: FederatedOpId::new("fed-op-01"),
        treaty_id: BilateralTreatyId::new("treaty-alpha-beta-v1"),
        origin_org: "org-alpha".to_owned(),
        target_org: "org-beta".to_owned(),
        origin_signature_verified: true,
        target_signature_verified: true,
        observed_unix_ms: FederatedTimestampMs::new(1_700_000_000_000),
        payload_digest: hex64('7'),
    };
    (gate, claim)
}

#[test]
fn b20_admits_bilateral_op_and_enforces_dispute_freeze_and_recovery() {
    let (mut gate, claim) = setup_gate_and_claim();
    let r1 = gate.admit_federated_op(&claim).expect("admit bilateral");
    assert_eq!(r1.receipt_digest.len(), 64);

    let treaty_id = BilateralTreatyId::new("treaty-alpha-beta-v1");
    gate.raise_dispute_freeze(&treaty_id).expect("freeze");
    assert!(matches!(
        gate.admit_federated_op(&claim),
        Err(FederatedOrgRejection::DisputeFreezeActive { .. })
    ));

    gate.resolve_dispute_freeze(&treaty_id).expect("resolve");
    gate.admit_federated_op(&claim)
        .expect("admit after arbitration");
    assert_eq!(gate.admitted_ops(), 2);
}

#[test]
fn b20_refuses_unilateral_unratified_and_self_spoofing() {
    let (mut gate, mut claim) = setup_gate_and_claim();
    claim.target_signature_verified = false;
    assert!(matches!(
        gate.admit_federated_op(&claim),
        Err(FederatedOrgRejection::UnilateralSignatureRefused { .. })
    ));

    claim.target_signature_verified = true;
    claim.target_org = "org-alpha".to_owned();
    assert!(matches!(
        gate.admit_federated_op(&claim),
        Err(FederatedOrgRejection::SelfReciprocitySpoofing { .. })
    ));

    gate.register_treaty(BilateralTreaty {
        treaty_id: "treaty-draft".to_owned(),
        org_a: "org-alpha".to_owned(),
        org_b: "org-gamma".to_owned(),
        treaty_epoch: 1,
        ratified: false,
        expires_at_unix_ms: 1_900_000_000_000,
        dispute_freeze_active: false,
    })
    .expect("register draft");
    claim.treaty_id = BilateralTreatyId::new("treaty-draft");
    claim.target_org = "org-gamma".to_owned();
    assert!(matches!(
        gate.admit_federated_op(&claim),
        Err(FederatedOrgRejection::TreatyNotRatified { .. })
    ));
}
