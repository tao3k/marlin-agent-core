// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `supply_chain_provenance`.

use super::{
    SupplyChainBuildClaim, SupplyChainBuilderId, SupplyChainDependencySpec,
    SupplyChainProvenanceGate, SupplyChainRejection, SupplyChainReleaseId,
};

fn sample_digest(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn clean_gate_and_claim() -> (SupplyChainProvenanceGate, SupplyChainBuildClaim) {
    let mut gate = SupplyChainProvenanceGate::new();
    gate.register_pinned_dependency("marlin-agent-kernel", "0.4.0", sample_digest('a'))
        .expect("pin kernel");
    gate.register_pinned_dependency("ring", "0.17.14", sample_digest('b'))
        .expect("pin ring");

    let claim = SupplyChainBuildClaim {
        release_id: SupplyChainReleaseId::new("rel-2026.11.27"),
        artifact_digest: sample_digest('f'),
        dependencies: vec![
            SupplyChainDependencySpec {
                package_name: "marlin-agent-kernel".to_owned(),
                version: "0.4.0".to_owned(),
                sha256_digest: sample_digest('a'),
            },
            SupplyChainDependencySpec {
                package_name: "ring".to_owned(),
                version: "0.17.14".to_owned(),
                sha256_digest: sample_digest('b'),
            },
        ],
        hermetic_sandbox: true,
        network_access_during_build: false,
        builder_a_id: SupplyChainBuilderId::new("builder-eu-nix-01"),
        builder_a_digest: sample_digest('f'),
        builder_b_id: SupplyChainBuilderId::new("builder-us-nix-02"),
        builder_b_digest: sample_digest('f'),
    };
    (gate, claim)
}

#[test]
fn b14_admits_clean_hermetic_reproducible_build() {
    let (mut gate, claim) = clean_gate_and_claim();
    let receipt = gate.admit_build(&claim).expect("clean build must admit");
    assert_eq!(receipt.verified_dependency_count, 2);
    assert_eq!(receipt.receipt_digest.len(), 64);
    assert_eq!(gate.admitted_count(), 1);
}

#[test]
fn b14_refuses_slopsquatted_unregistered_dependency() {
    let (mut gate, mut claim) = clean_gate_and_claim();
    claim.dependencies.push(SupplyChainDependencySpec {
        package_name: "marlin-ai-fast-helper-hallucinated".to_owned(),
        version: "1.0.0".to_owned(),
        sha256_digest: sample_digest('c'),
    });
    assert!(matches!(
        gate.admit_build(&claim),
        Err(SupplyChainRejection::SlopsquattedOrUnregisteredPackage { .. })
    ));
}

#[test]
fn b14_refuses_tampered_dependency_digest() {
    let (mut gate, mut claim) = clean_gate_and_claim();
    claim.dependencies[1].sha256_digest = sample_digest('9');
    assert!(matches!(
        gate.admit_build(&claim),
        Err(SupplyChainRejection::UnpinnedOrMismatchedDependencyDigest { .. })
    ));
}

#[test]
fn b14_refuses_cve_tombstoned_dependency_or_artifact() {
    let (mut gate, claim) = clean_gate_and_claim();
    gate.record_cve_tombstone("ring@0.17.14", "CVE-2026-99999");
    assert!(matches!(
        gate.admit_build(&claim),
        Err(SupplyChainRejection::CveTombstoneMatched { .. })
    ));
}

#[test]
fn b14_refuses_non_hermetic_network_build() {
    let (mut gate, mut claim) = clean_gate_and_claim();
    claim.network_access_during_build = true;
    assert!(matches!(
        gate.admit_build(&claim),
        Err(SupplyChainRejection::NonHermeticBuild { .. })
    ));
}

#[test]
fn b14_refuses_single_builder_or_diverged_two_builder_digests() {
    let (mut gate, mut claim) = clean_gate_and_claim();
    claim.builder_b_digest = sample_digest('e');
    assert!(matches!(
        gate.admit_build(&claim),
        Err(SupplyChainRejection::BuilderParityFailed { .. })
    ));

    claim.builder_b_digest = sample_digest('f');
    claim.builder_b_id = claim.builder_a_id.clone();
    assert!(matches!(
        gate.admit_build(&claim),
        Err(SupplyChainRejection::BuilderParityFailed { .. })
    ));
}
