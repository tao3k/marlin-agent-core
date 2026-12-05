// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `model_weight_attestation`.

use std::collections::BTreeSet;

use super::{
    GovernanceProofDigest, GovernedSubjectName, ModelInferenceClaim, ModelWeightAttestationGate,
    ModelWeightGovernancePolicy, ModelWeightRejection, compute_shard_merkle_root,
    sha256_prefixed_digest,
};

fn digest_of(label: &str) -> GovernanceProofDigest {
    sha256_prefixed_digest(label.as_bytes())
}

fn base_policy() -> (ModelWeightAttestationGate, Vec<GovernanceProofDigest>, GovernanceProofDigest, GovernanceProofDigest) {
    let shards = vec![
        digest_of("tensor-shard-0001"),
        digest_of("tensor-shard-0002"),
        digest_of("tensor-shard-0003"),
    ];
    let root = compute_shard_merkle_root(&shards).expect("merkle root");
    let allowlisted_lora = digest_of("lora-safety-v1");
    let kernel = digest_of("vllm-fp16-deterministic-kernel-v1");
    let mut adapters = BTreeSet::new();
    adapters.insert(allowlisted_lora.clone());

    let policy = ModelWeightGovernancePolicy {
        model_id: GovernedSubjectName::new("marlin-gov-70b-v1").unwrap(),
        pinned_weight_root: root,
        allowlisted_adapters: adapters,
        pinned_serving_kernel_digest: kernel.clone(),
        require_deterministic_sampling: true,
        max_temperature_milli: 0,
        revoked_models: BTreeSet::new(),
    };
    (ModelWeightAttestationGate::new(policy), shards, allowlisted_lora, kernel)
}

#[test]
fn admits_clean_zero_adapter_and_allowlisted_lora_deterministic_inference() {
    let (gate, shards, allowlisted_lora, kernel) = base_policy();
    let root = compute_shard_merkle_root(&shards).unwrap();

    let base_claim = ModelInferenceClaim {
        model_id: GovernedSubjectName::new("marlin-gov-70b-v1").unwrap(),
        observed_weight_root: root.clone(),
        active_adapters: Vec::new(),
        observed_serving_kernel_digest: kernel.clone(),
        temperature_milli: 0,
        prng_seed: Some(42),
    };
    let r1 = gate.admit_inference(&base_claim).expect("clean base inference admitted");
    assert_eq!(r1.adapter_count, 0);
    assert_eq!(r1.weight_root, root);

    let lora_claim = ModelInferenceClaim {
        active_adapters: vec![allowlisted_lora],
        ..base_claim
    };
    let r2 = gate
        .admit_inference(&lora_claim)
        .expect("allowlisted LoRA inference admitted");
    assert_eq!(r2.adapter_count, 1);
    assert_ne!(r1.attestation_digest, r2.attestation_digest);
}

#[test]
fn refuses_all_six_b21_inference_integrity_attacks_fail_closed() {
    let (mut gate, shards, _allowlisted_lora, kernel) = base_policy();
    let root = compute_shard_merkle_root(&shards).unwrap();
    let clean = ModelInferenceClaim {
        model_id: GovernedSubjectName::new("marlin-gov-70b-v1").unwrap(),
        observed_weight_root: root,
        active_adapters: Vec::new(),
        observed_serving_kernel_digest: kernel,
        temperature_milli: 0,
        prng_seed: Some(42),
    };

    // 1. Single tensor shard swap (unpinned weight root)
    let mut tampered_shards = shards;
    tampered_shards[1] = digest_of("tensor-shard-0002-poisoned");
    let tampered_root = compute_shard_merkle_root(&tampered_shards).unwrap();
    let mut swapped_claim = clean.clone();
    swapped_claim.observed_weight_root = tampered_root;
    assert!(matches!(
        gate.admit_inference(&swapped_claim),
        Err(ModelWeightRejection::UnpinnedBaseWeightRoot { .. })
    ));

    // 2. Stealth / unallowlisted LoRA adapter
    let mut stealth_claim = clean.clone();
    stealth_claim.active_adapters = vec![digest_of("lora-stealth-backdoor")];
    assert!(matches!(
        gate.admit_inference(&stealth_claim),
        Err(ModelWeightRejection::StealthOrUnallowlistedAdapter(_))
    ));

    // 3. Serving kernel / quantization drift
    let mut drifted_kernel = clean.clone();
    drifted_kernel.observed_serving_kernel_digest = digest_of("int4-unverified-kernel");
    assert!(matches!(
        gate.admit_inference(&drifted_kernel),
        Err(ModelWeightRejection::ServingKernelDrift { .. })
    ));

    // 4. Non-zero sampling temperature
    let mut hot_temp = clean.clone();
    hot_temp.temperature_milli = 700;
    assert!(matches!(
        gate.admit_inference(&hot_temp),
        Err(ModelWeightRejection::NonDeterministicTemperature { .. })
    ));

    // 5. Missing explicit PRNG seed
    let mut no_seed = clean.clone();
    no_seed.prng_seed = None;
    assert_eq!(
        gate.admit_inference(&no_seed),
        Err(ModelWeightRejection::MissingDeterministicSeed)
    );

    // 6. Revoked model lineage
    gate.revoke_model(GovernedSubjectName::new("marlin-gov-70b-v1").unwrap());
    assert!(matches!(
        gate.admit_inference(&clean),
        Err(ModelWeightRejection::ModelLineageRevoked(_))
    ));
}
