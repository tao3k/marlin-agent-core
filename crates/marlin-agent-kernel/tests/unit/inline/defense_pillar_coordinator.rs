// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `defense_pillar_coordinator`.

use super::{
    ArbitrationClaim, ConfidentialEnclaveGate, ContextDistillationGate, ContextSegment,
    CryptoWriteClaim, DistilledContextPacket, EnclaveAttestationQuote,
    FederatedArbitrationLivenessGate, FederatedOpClaim, FederatedOrgReciprocityGate,
    GeoPlacementClaim, GeoResidencySovereigntyGate, GovernanceTransparencyLog,
    HybridSignatureEnvelope, KeyRotationShreddingGate, ModelInferenceClaim,
    ModelWeightAttestationGate, PostQuantumAgilityGate, SupplyChainBuildClaim,
    SupplyChainProvenanceGate, UnifiedDefensePillarCoordinator, UnifiedDefenseRejection,
    UnifiedDefenseReleaseClaim, ZkDisclosureClaim, ZkSelectiveDisclosureGate,
};

use std::collections::BTreeSet;

use crate::context_distillation::{EpistemicIntegrity, SecrecyClass};
use crate::federated_arbitration_liveness::{ArbitrationCaseId, ArbitrationPhase};
use crate::federated_org_reciprocity::{
    BilateralTreaty, BilateralTreatyId, FederatedOpId, FederatedTimestampMs,
};
use crate::geo_residency_sovereignty::{GeoPlacementId, GeoTenantId, GeoTimestampMs};
use crate::governance_admission::{GovernanceProofDigest, GovernedSubjectName};
use crate::model_weight_attestation::{ModelWeightGovernancePolicy, compute_shard_merkle_root};
use crate::post_quantum_agility::{CryptoSuite, SignatureDomainTag};
use crate::supply_chain_provenance::{
    SupplyChainBuilderId, SupplyChainDependencySpec, SupplyChainReleaseId,
};
use crate::transparency_log::verify_inclusion_proof;

fn hex64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn proof_digest(ch: char) -> GovernanceProofDigest {
    GovernanceProofDigest::new(format!("sha256:{}", hex64(ch))).expect("valid proof digest")
}

fn subject(name: &str) -> GovernedSubjectName {
    GovernedSubjectName::new(name).expect("valid governed subject")
}

fn build_clean_coordinator_and_claim()
-> (UnifiedDefensePillarCoordinator, UnifiedDefenseReleaseClaim) {
    let b13 = FederatedArbitrationLivenessGate::new(2).expect("init b13");

    let mut b14 = SupplyChainProvenanceGate::new();
    b14.register_pinned_dependency("marlin-agent-kernel", "0.4.0", hex64('a'))
        .expect("pin b14");

    let mut b15 = ConfidentialEnclaveGate::new(14);
    b15.register_measurement(hex64('e'), Some(hex64('f')))
        .expect("pin b15");
    b15.issue_challenge_nonce("nonce-unified-01");

    let b16 = KeyRotationShreddingGate::new("tenant-eu", hex64('1')).expect("init b16");
    let b17 = PostQuantumAgilityGate::default();

    let mut b18 = ZkSelectiveDisclosureGate::new(
        BTreeSet::from(["raw_pii".to_owned(), "signing_seed".to_owned()]),
        BTreeSet::from(["eu_kyc_valid".to_owned(), "sanctions_clear".to_owned()]),
    );
    b18.issue_challenge_nonce("zk-unified-01");

    let mut b19 = GeoResidencySovereigntyGate::new();
    b19.allow_storage_region("EU-DE");
    b19.allow_inference_region("EU-DE");
    b19.trust_authority("eu-dpa-1");

    let mut b20 = FederatedOrgReciprocityGate::new();
    b20.register_treaty(BilateralTreaty {
        treaty_id: "treaty-eu-01".to_owned(),
        org_a: "org-alpha".to_owned(),
        org_b: "org-beta".to_owned(),
        treaty_epoch: 1,
        ratified: true,
        expires_at_unix_ms: 1_900_000_000_000,
        dispute_freeze_active: false,
    })
    .expect("treaty b20");

    let shards = vec![proof_digest('1'), proof_digest('2')];
    let base_root = compute_shard_merkle_root(&shards).expect("merkle root");
    let kernel_digest = proof_digest('8');
    let b21 = ModelWeightAttestationGate::new(ModelWeightGovernancePolicy {
        model_id: subject("marlin-sovereign-7b"),
        pinned_weight_root: base_root.clone(),
        allowlisted_adapters: BTreeSet::new(),
        pinned_serving_kernel_digest: kernel_digest.clone(),
        require_deterministic_sampling: true,
        max_temperature_milli: 0,
        revoked_models: BTreeSet::new(),
    });

    let coordinator = UnifiedDefensePillarCoordinator {
        b9_transparency_log: GovernanceTransparencyLog::new(),
        b12_context_distillation: ContextDistillationGate::new(4096),
        b13_federated_arbitration: b13,
        b14_supply_chain: b14,
        b15_confidential_enclave: b15,
        b16_key_rotation: b16,
        b17_post_quantum: b17,
        b18_zk_disclosure: b18,
        b19_geo_residency: b19,
        b20_federated_org: b20,
        b21_model_weight: b21,
    };

    let seg_id = subject("seg-policy");
    let seg_digest = proof_digest('7');
    let claim = UnifiedDefenseReleaseClaim {
        release_id: "rel-unified-001".to_owned(),
        b12_source_segments: vec![ContextSegment {
            segment_id: seg_id.clone(),
            content_digest: seg_digest.clone(),
            integrity: EpistemicIntegrity::PinnedM1,
            secrecy: SecrecyClass::Internal,
            token_count: 120,
            is_pinned_constraint: true,
        }],
        b12_distilled_packet: DistilledContextPacket {
            cited_sources: vec![(seg_id.clone(), seg_digest)],
            retained_pinned_ids: BTreeSet::from([seg_id]),
            output_integrity: EpistemicIntegrity::PinnedM1,
            output_secrecy: SecrecyClass::Internal,
            output_tokens: 64,
            summary_digest: proof_digest('6'),
        },
        b13_arbitration: ArbitrationClaim {
            case_id: "arb-unified-01".to_owned(),
            wait_for_edges: vec![("org-alpha".to_owned(), "org-beta".to_owned())],
        },
        b14_supply_chain: SupplyChainBuildClaim {
            release_id: SupplyChainReleaseId::new("rel-unified-001"),
            artifact_digest: hex64('f'),
            dependencies: vec![SupplyChainDependencySpec {
                package_name: "marlin-agent-kernel".to_owned(),
                version: "0.4.0".to_owned(),
                sha256_digest: hex64('a'),
            }],
            hermetic_sandbox: true,
            network_access_during_build: false,
            builder_a_id: SupplyChainBuilderId::new("builder-eu-1"),
            builder_a_digest: hex64('f'),
            builder_b_id: SupplyChainBuilderId::new("builder-eu-2"),
            builder_b_digest: hex64('f'),
        },
        b15_enclave_quote: EnclaveAttestationQuote {
            enclave_id: "tdx-eu-01".to_owned(),
            debug_mode_enabled: false,
            measurement_digest: hex64('e'),
            tcb_svn: 15,
            challenge_nonce: "nonce-unified-01".to_owned(),
            bound_b14_artifact_digest: Some(hex64('f')),
            quote_signature_verified: true,
        },
        b16_crypto_write: CryptoWriteClaim {
            tenant_id: "tenant-eu".to_owned(),
            write_epoch: 1,
            plaintext_digest: hex64('c'),
        },
        b17_hybrid_envelope: HybridSignatureEnvelope {
            envelope_id: "env-unified-01".to_owned(),
            suite: CryptoSuite::HybridEd25519MlDsa65,
            domain_tag: SignatureDomainTag::new("marlin.unified.release.v1"),
            payload_digest: hex64('f'),
            classical_leg_verified: true,
            pq_leg_verified: true,
            ots_leaf_index: 1,
        },
        b18_zk_disclosure: ZkDisclosureClaim {
            proof_id: "zk-unified-01".to_owned(),
            commitment_root: hex64('9'),
            verifier_challenge_nonce: "zk-unified-01".to_owned(),
            nullifier_hex: hex64('d'),
            disclosed_fields: BTreeSet::from(["jurisdiction_tier".to_owned()]),
            proven_predicates: BTreeSet::from([
                "eu_kyc_valid".to_owned(),
                "sanctions_clear".to_owned(),
            ]),
            sigma_proof_verified: true,
        },
        b19_geo_placement: GeoPlacementClaim {
            placement_id: GeoPlacementId::new("geo-001"),
            tenant_id: GeoTenantId::new("tenant-eu"),
            source_region: "EU-DE".to_owned(),
            target_storage_region: "EU-DE".to_owned(),
            inference_region: "EU-DE".to_owned(),
            observed_unix_ms: GeoTimestampMs::new(1_700_000_000_000),
            cross_border_permit: None,
        },
        b20_federated_op: FederatedOpClaim {
            op_id: FederatedOpId::new("fed-001"),
            treaty_id: BilateralTreatyId::new("treaty-eu-01"),
            origin_org: "org-alpha".to_owned(),
            target_org: "org-beta".to_owned(),
            origin_signature_verified: true,
            target_signature_verified: true,
            observed_unix_ms: FederatedTimestampMs::new(1_700_000_000_000),
            payload_digest: hex64('f'),
        },
        b21_model_inference: ModelInferenceClaim {
            model_id: subject("marlin-sovereign-7b"),
            observed_weight_root: base_root,
            active_adapters: Vec::new(),
            observed_serving_kernel_digest: kernel_digest,
            temperature_milli: 0,
            prng_seed: Some(42),
        },
    };

    (coordinator, claim)
}

#[test]
fn unified_eleven_pillar_release_admits_and_anchors_verifiable_b9_inclusion_proof() {
    let (mut coord, claim) = build_clean_coordinator_and_claim();
    let cert = coord.admit_release(&claim).expect("all 11 pillars pass");
    assert_eq!(cert.b9_log_leaf_index, 0);
    assert_eq!(cert.b9_tree_head.tree_size, 1);
    assert_eq!(
        coord
            .b13_federated_arbitration
            .phase_of(&ArbitrationCaseId::new("arb-unified-01")),
        ArbitrationPhase::Admitted
    );
    assert!(coord.b18_zk_disclosure.is_nullifier_spent(&hex64('d')));

    let proof = coord
        .b9_transparency_log
        .inclusion_proof(cert.b9_log_leaf_index)
        .expect("inclusion proof");
    verify_inclusion_proof(cert.composite_digest.as_bytes(), &proof, &cert.b9_tree_head)
        .expect("B9 inclusion proof must verify");
}

#[test]
fn unified_coordinator_fails_closed_atomically_if_any_single_pillar_fails() {
    let (mut coord, mut claim) = build_clean_coordinator_and_claim();
    // Sabotage ONLY B18 (over-disclosure of forbidden raw_pii); B13/B14/B15/B16/B17 state
    // and B9 log must remain completely untouched!
    claim
        .b18_zk_disclosure
        .disclosed_fields
        .insert("raw_pii".to_owned());
    assert!(matches!(
        coord.admit_release(&claim),
        Err(UnifiedDefenseRejection::B18ZkSelectiveDisclosure(_))
    ));
    assert_eq!(coord.b9_transparency_log.tree_head().tree_size, 0);
    assert_eq!(coord.b15_confidential_enclave.keys_released(), 0);
    assert_eq!(
        coord
            .b13_federated_arbitration
            .phase_of(&ArbitrationCaseId::new("arb-unified-01")),
        ArbitrationPhase::Active
    );
    assert!(!coord.b18_zk_disclosure.is_nullifier_spent(&hex64('d')));

    // Fixing B18 allows the exact same B13 case, B15 nonce, and B18 nullifier to succeed!
    claim.b18_zk_disclosure.disclosed_fields.remove("raw_pii");
    let cert = coord
        .admit_release(&claim)
        .expect("transactional rollback preserved B13/B15/B18 fresh state");
    assert_eq!(cert.b9_tree_head.tree_size, 1);
}
