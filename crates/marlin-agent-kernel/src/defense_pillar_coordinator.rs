// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unified Fail-Closed Defense Pillar Coordinator
//! (`B9` + `B12` + `B13` + `B14` + `B15` + `B16` + `B17` + `B18` + `B19` + `B20` + `B21`).
//!
//! Composes all 11 formally verified Rust defense gates into one atomic release admission
//! pipeline whose final composite certificate is appended into the `B9` RFC 6962
//! transparency log only when EVERY enabled pillar passes simultaneously.

use crate::confidential_enclave::{
    ConfidentialEnclaveGate, ConfidentialEnclaveRejection, EnclaveAttestationQuote,
    EnclaveKeyReleaseReceipt,
};
use crate::context_distillation::{
    ContextDistillationGate, ContextDistillationReceipt, ContextDistillationRejection,
    ContextSegment, DistilledContextPacket,
};
use crate::federated_arbitration_liveness::{
    ArbitrationClaim, ArbitrationReceipt, ArbitrationRejection, FederatedArbitrationLivenessGate,
};
use crate::federated_org_reciprocity::{
    FederatedOpClaim, FederatedOpReceipt, FederatedOrgReciprocityGate, FederatedOrgRejection,
};
use crate::geo_residency_sovereignty::{
    GeoPlacementClaim, GeoPlacementReceipt, GeoResidencyRejection, GeoResidencySovereigntyGate,
};
use crate::governance_admission::governance_sha256_bytes;
use crate::key_rotation_shredding::{
    CryptoOpReceipt, CryptoWriteClaim, KeyRotationRejection, KeyRotationShreddingGate,
};
use crate::model_weight_attestation::{
    ModelInferenceAdmissionReceipt, ModelInferenceClaim, ModelWeightAttestationGate,
    ModelWeightRejection,
};
use crate::post_quantum_agility::{
    HybridEnvelopeAdmissionReceipt, HybridSignatureEnvelope, PostQuantumAgilityGate,
    PostQuantumRejection,
};
use crate::supply_chain_provenance::{
    SupplyChainAdmissionReceipt, SupplyChainBuildClaim, SupplyChainProvenanceGate,
    SupplyChainRejection,
};
use crate::transparency_log::{GovernanceTransparencyLog, GovernanceTreeHead};
use crate::zk_selective_disclosure::{
    ZkDisclosureClaim, ZkDisclosureReceipt, ZkDisclosureRejection, ZkSelectiveDisclosureGate,
};

fn sha256_hex(data: &[u8]) -> String {
    let digest = governance_sha256_bytes(data);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Complete multi-pillar release evaluation bundle across B12..B21.
#[derive(Debug, Clone)]
pub struct UnifiedDefenseReleaseClaim {
    pub release_id: String,
    pub b12_source_segments: Vec<ContextSegment>,
    pub b12_distilled_packet: DistilledContextPacket,
    pub b13_arbitration: ArbitrationClaim,
    pub b14_supply_chain: SupplyChainBuildClaim,
    pub b15_enclave_quote: EnclaveAttestationQuote,
    pub b16_crypto_write: CryptoWriteClaim,
    pub b17_hybrid_envelope: HybridSignatureEnvelope,
    pub b18_zk_disclosure: ZkDisclosureClaim,
    pub b19_geo_placement: GeoPlacementClaim,
    pub b20_federated_op: FederatedOpClaim,
    pub b21_model_inference: ModelInferenceClaim,
}

/// Typed fail-closed refusal pinpointing the exact defense pillar that blocked release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnifiedDefenseRejection {
    B12ContextDistillation(ContextDistillationRejection),
    B13FederatedArbitration(ArbitrationRejection),
    B14SupplyChain(SupplyChainRejection),
    B15ConfidentialEnclave(ConfidentialEnclaveRejection),
    B16KeyRotation(KeyRotationRejection),
    B17PostQuantum(PostQuantumRejection),
    B18ZkSelectiveDisclosure(ZkDisclosureRejection),
    B19GeoResidency(GeoResidencyRejection),
    B20FederatedOrg(FederatedOrgRejection),
    B21ModelWeight(ModelWeightRejection),
}

/// Composite 11-pillar release certificate anchored into the B9 RFC 6962 transparency log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedDefenseReleaseCertificate {
    pub release_id: String,
    pub b12_receipt: ContextDistillationReceipt,
    pub b13_receipt: ArbitrationReceipt,
    pub b14_receipt: SupplyChainAdmissionReceipt,
    pub b15_receipt: EnclaveKeyReleaseReceipt,
    pub b16_receipt: CryptoOpReceipt,
    pub b17_receipt: HybridEnvelopeAdmissionReceipt,
    pub b18_receipt: ZkDisclosureReceipt,
    pub b19_receipt: GeoPlacementReceipt,
    pub b20_receipt: FederatedOpReceipt,
    pub b21_receipt: ModelInferenceAdmissionReceipt,
    pub composite_digest: String,
    pub b9_log_leaf_index: usize,
    pub b9_tree_head: GovernanceTreeHead,
}

/// Single fail-closed coordinator owning all 11 formal defense gates (`B9` + `B12`..`B21`).
#[derive(Debug, Clone)]
pub struct UnifiedDefensePillarCoordinator {
    pub b9_transparency_log: GovernanceTransparencyLog,
    pub b12_context_distillation: ContextDistillationGate,
    pub b13_federated_arbitration: FederatedArbitrationLivenessGate,
    pub b14_supply_chain: SupplyChainProvenanceGate,
    pub b15_confidential_enclave: ConfidentialEnclaveGate,
    pub b16_key_rotation: KeyRotationShreddingGate,
    pub b17_post_quantum: PostQuantumAgilityGate,
    pub b18_zk_disclosure: ZkSelectiveDisclosureGate,
    pub b19_geo_residency: GeoResidencySovereigntyGate,
    pub b20_federated_org: FederatedOrgReciprocityGate,
    pub b21_model_weight: ModelWeightAttestationGate,
}

struct StagedDefenseAdmission {
    next_b13: FederatedArbitrationLivenessGate,
    next_b14: SupplyChainProvenanceGate,
    next_b15: ConfidentialEnclaveGate,
    next_b16: KeyRotationShreddingGate,
    next_b17: PostQuantumAgilityGate,
    next_b18: ZkSelectiveDisclosureGate,
    next_b19: GeoResidencySovereigntyGate,
    next_b20: FederatedOrgReciprocityGate,
    b12_receipt: ContextDistillationReceipt,
    b13_receipt: ArbitrationReceipt,
    b14_receipt: SupplyChainAdmissionReceipt,
    b15_receipt: EnclaveKeyReleaseReceipt,
    b16_receipt: CryptoOpReceipt,
    b17_receipt: HybridEnvelopeAdmissionReceipt,
    b18_receipt: ZkDisclosureReceipt,
    b19_receipt: GeoPlacementReceipt,
    b20_receipt: FederatedOpReceipt,
    b21_receipt: ModelInferenceAdmissionReceipt,
}

impl UnifiedDefensePillarCoordinator {
    fn evaluate_staged_pillars(
        &self,
        claim: &UnifiedDefenseReleaseClaim,
    ) -> Result<StagedDefenseAdmission, UnifiedDefenseRejection> {
        let b12_receipt = self
            .b12_context_distillation
            .admit_distillation(&claim.b12_source_segments, &claim.b12_distilled_packet)
            .map_err(UnifiedDefenseRejection::B12ContextDistillation)?;
        let mut next_b13 = self.b13_federated_arbitration.clone();
        let b13_receipt = next_b13
            .admit_clean(&claim.b13_arbitration)
            .map_err(UnifiedDefenseRejection::B13FederatedArbitration)?;
        let mut next_b14 = self.b14_supply_chain.clone();
        let b14_receipt = next_b14
            .admit_build(&claim.b14_supply_chain)
            .map_err(UnifiedDefenseRejection::B14SupplyChain)?;
        let mut next_b15 = self.b15_confidential_enclave.clone();
        let b15_receipt = next_b15
            .release_sealed_key(&claim.b15_enclave_quote)
            .map_err(UnifiedDefenseRejection::B15ConfidentialEnclave)?;
        let mut next_b16 = self.b16_key_rotation.clone();
        let b16_receipt = next_b16
            .admit_write(&claim.b16_crypto_write)
            .map_err(UnifiedDefenseRejection::B16KeyRotation)?;
        let mut next_b17 = self.b17_post_quantum.clone();
        let b17_receipt = next_b17
            .admit_envelope(&claim.b17_hybrid_envelope)
            .map_err(UnifiedDefenseRejection::B17PostQuantum)?;
        let mut next_b18 = self.b18_zk_disclosure.clone();
        let b18_receipt = next_b18
            .admit_disclosure(&claim.b18_zk_disclosure)
            .map_err(UnifiedDefenseRejection::B18ZkSelectiveDisclosure)?;
        let mut next_b19 = self.b19_geo_residency.clone();
        let b19_receipt = next_b19
            .admit_placement(&claim.b19_geo_placement)
            .map_err(UnifiedDefenseRejection::B19GeoResidency)?;
        let mut next_b20 = self.b20_federated_org.clone();
        let b20_receipt = next_b20
            .admit_federated_op(&claim.b20_federated_op)
            .map_err(UnifiedDefenseRejection::B20FederatedOrg)?;
        let b21_receipt = self
            .b21_model_weight
            .admit_inference(&claim.b21_model_inference)
            .map_err(UnifiedDefenseRejection::B21ModelWeight)?;
        Ok(StagedDefenseAdmission {
            next_b13,
            next_b14,
            next_b15,
            next_b16,
            next_b17,
            next_b18,
            next_b19,
            next_b20,
            b12_receipt,
            b13_receipt,
            b14_receipt,
            b15_receipt,
            b16_receipt,
            b17_receipt,
            b18_receipt,
            b19_receipt,
            b20_receipt,
            b21_receipt,
        })
    }

    fn commit_staged_release(
        &mut self,
        release_id: String,
        staged: StagedDefenseAdmission,
    ) -> UnifiedDefenseReleaseCertificate {
        let composite_payload = format!(
            "marlin-unified-v2|rel={}|b12={}|b13={}|b14={}|b15={}|b16={}|b17={}|b18={}|b19={}|b20={}|b21={}",
            release_id,
            staged.b12_receipt.provenance_digest.as_str(),
            staged.b13_receipt.receipt_digest,
            staged.b14_receipt.receipt_digest,
            staged.b15_receipt.receipt_digest,
            staged.b16_receipt.receipt_digest,
            staged.b17_receipt.receipt_digest,
            staged.b18_receipt.receipt_digest,
            staged.b19_receipt.receipt_digest,
            staged.b20_receipt.receipt_digest,
            staged.b21_receipt.attestation_digest.as_str(),
        );
        let composite_digest = sha256_hex(composite_payload.as_bytes());
        self.b13_federated_arbitration = staged.next_b13;
        self.b14_supply_chain = staged.next_b14;
        self.b15_confidential_enclave = staged.next_b15;
        self.b16_key_rotation = staged.next_b16;
        self.b17_post_quantum = staged.next_b17;
        self.b18_zk_disclosure = staged.next_b18;
        self.b19_geo_residency = staged.next_b19;
        self.b20_federated_org = staged.next_b20;
        let b9_log_leaf_index = self
            .b9_transparency_log
            .append(composite_digest.as_bytes().to_vec());
        let b9_tree_head = self.b9_transparency_log.tree_head();
        UnifiedDefenseReleaseCertificate {
            release_id,
            b12_receipt: staged.b12_receipt,
            b13_receipt: staged.b13_receipt,
            b14_receipt: staged.b14_receipt,
            b15_receipt: staged.b15_receipt,
            b16_receipt: staged.b16_receipt,
            b17_receipt: staged.b17_receipt,
            b18_receipt: staged.b18_receipt,
            b19_receipt: staged.b19_receipt,
            b20_receipt: staged.b20_receipt,
            b21_receipt: staged.b21_receipt,
            composite_digest,
            b9_log_leaf_index,
            b9_tree_head,
        }
    }

    /// Atomically evaluate all 10 admission pillars (`B12`..`B21`) and commit the composite
    /// certificate to the `B9` RFC 6962 transparency log ONLY if every single pillar succeeds.
    ///
    /// Evaluates against cloned gate state first so any failure leaves all stateful gates
    /// and the B9 transparency log untouched (strict transactional rollback semantics).
    pub fn admit_release(
        &mut self,
        claim: &UnifiedDefenseReleaseClaim,
    ) -> Result<UnifiedDefenseReleaseCertificate, UnifiedDefenseRejection> {
        let staged = self.evaluate_staged_pillars(claim)?;
        Ok(self.commit_staged_release(claim.release_id.clone(), staged))
    }
}

#[cfg(test)]
#[path = "../tests/unit/inline/defense_pillar_coordinator.rs"]
mod tests;
