// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! B17 Post-Quantum Hybrid Cryptographic Agility & Anti-Downgrade Gate.
//!
//! Enforces the formal invariants of `PostQuantumCryptoAgility.qnt` /
//! `MarlinBackendPostQuantumOverlay.qnt` and `PostQuantumCryptoAgility.lean`:
//!   1. Active suite must satisfy the monotonic hybrid security floor (`level >= min_suite_level`)
//!      and must not belong to the deprecated suite registry (anti-downgrade).
//!   2. Both classical (e.g. Ed25519) AND post-quantum (e.g. ML-DSA-65 / SLH-DSA) signature legs
//!      must verify simultaneously (strict AND composition; blocks single-leg bypass).
//!   3. Every stateful hash-based OTS leaf index may be consumed at most once (blocks OTS leaf reuse).
//!   4. Domain separation tags and 64-hex SHA-256 payload digests are strictly validated.

use std::collections::BTreeSet;

use crate::governance_admission::governance_sha256_bytes;

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = governance_sha256_bytes(data);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Cryptographic signature suite ordered by post-quantum security floor level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CryptoSuite {
    /// Classical-only Ed25519 (level 1 — rejected under hybrid PQ floor >= 2).
    ClassicalOnlyEd25519,
    /// Hybrid Ed25519 + ML-DSA-65 (FIPS 204, level 2).
    HybridEd25519MlDsa65,
    /// Hybrid Ed25519 + SLH-DSA-SHA2-128s (FIPS 205, level 3).
    HybridEd25519SlhDsa128s,
}

impl CryptoSuite {
    #[must_use]
    pub const fn security_level(self) -> u8 {
        match self {
            Self::ClassicalOnlyEd25519 => 1,
            Self::HybridEd25519MlDsa65 => 2,
            Self::HybridEd25519SlhDsa128s => 3,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClassicalOnlyEd25519 => "classical-ed25519",
            Self::HybridEd25519MlDsa65 => "hybrid-ed25519-mldsa65",
            Self::HybridEd25519SlhDsa128s => "hybrid-ed25519-slhdsa128s",
        }
    }
}

/// Typed domain-separation tag bound to a hybrid signature envelope.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SignatureDomainTag(String);

impl SignatureDomainTag {
    /// Creates a [`SignatureDomainTag`].
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrows the raw domain tag string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for SignatureDomainTag {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for SignatureDomainTag {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl std::fmt::Display for SignatureDomainTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Verified dual-leg hybrid signature envelope submitted for B17 admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HybridSignatureEnvelope {
    pub envelope_id: String,
    pub suite: CryptoSuite,
    pub domain_tag: SignatureDomainTag,
    pub payload_digest: String,
    pub classical_leg_verified: bool,
    pub pq_leg_verified: bool,
    pub ots_leaf_index: u64,
}

/// Machine-checkable refusal reasons for B17 post-quantum agility enforcement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostQuantumRejection {
    SuiteDowngradeRefused {
        suite: CryptoSuite,
        suite_level: u8,
        min_required_level: u8,
    },
    DeprecatedSuiteRefused {
        suite: CryptoSuite,
    },
    SingleLegBypassRefused {
        classical_leg_verified: bool,
        pq_leg_verified: bool,
    },
    OtsLeafReuseDetected {
        ots_leaf_index: u64,
    },
    InvalidDomainTag,
    InvalidPayloadDigest {
        digest: String,
    },
}

/// Deterministic admission receipt binding suite, domain, payload, and consumed OTS leaf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HybridEnvelopeAdmissionReceipt {
    pub envelope_id: String,
    pub suite: CryptoSuite,
    pub ots_leaf_index: u64,
    pub receipt_digest: String,
}

/// Stateful B17 post-quantum agility gate with monotonic floor & OTS leaf tracking.
#[derive(Debug, Clone)]
pub struct PostQuantumAgilityGate {
    min_suite_level: u8,
    deprecated_suites: BTreeSet<CryptoSuite>,
    consumed_ots_leaves: BTreeSet<u64>,
    verified_count: u64,
}

impl Default for PostQuantumAgilityGate {
    fn default() -> Self {
        Self::new(2)
    }
}

impl PostQuantumAgilityGate {
    #[must_use]
    pub fn new(min_suite_level: u8) -> Self {
        Self {
            min_suite_level: min_suite_level.max(2),
            deprecated_suites: BTreeSet::new(),
            consumed_ots_leaves: BTreeSet::new(),
            verified_count: 0,
        }
    }

    /// Monotonically raise the minimum security level (never lowers the floor).
    pub fn raise_min_suite_level(&mut self, new_level: u8) {
        if new_level > self.min_suite_level {
            self.min_suite_level = new_level;
        }
    }

    /// Permanently deprecate a cryptographic suite.
    pub fn deprecate_suite(&mut self, suite: CryptoSuite) {
        self.deprecated_suites.insert(suite);
    }

    #[must_use]
    pub fn min_suite_level(&self) -> u8 {
        self.min_suite_level
    }

    #[must_use]
    pub fn verified_count(&self) -> u64 {
        self.verified_count
    }

    /// Verify and admit a hybrid envelope fail-closed, consuming its OTS leaf atomically.
    pub fn admit_envelope(
        &mut self,
        env: &HybridSignatureEnvelope,
    ) -> Result<HybridEnvelopeAdmissionReceipt, PostQuantumRejection> {
        if env.domain_tag.as_str().trim().is_empty() {
            return Err(PostQuantumRejection::InvalidDomainTag);
        }
        let payload_digest = env.payload_digest.to_ascii_lowercase();
        if !is_valid_sha256_hex(&payload_digest) {
            return Err(PostQuantumRejection::InvalidPayloadDigest {
                digest: env.payload_digest.clone(),
            });
        }
        if self.deprecated_suites.contains(&env.suite) {
            return Err(PostQuantumRejection::DeprecatedSuiteRefused { suite: env.suite });
        }
        if env.suite.security_level() < self.min_suite_level {
            return Err(PostQuantumRejection::SuiteDowngradeRefused {
                suite: env.suite,
                suite_level: env.suite.security_level(),
                min_required_level: self.min_suite_level,
            });
        }
        if !env.classical_leg_verified || !env.pq_leg_verified {
            return Err(PostQuantumRejection::SingleLegBypassRefused {
                classical_leg_verified: env.classical_leg_verified,
                pq_leg_verified: env.pq_leg_verified,
            });
        }
        if self.consumed_ots_leaves.contains(&env.ots_leaf_index) {
            return Err(PostQuantumRejection::OtsLeafReuseDetected {
                ots_leaf_index: env.ots_leaf_index,
            });
        }

        self.consumed_ots_leaves.insert(env.ots_leaf_index);
        self.verified_count = self.verified_count.saturating_add(1);
        let receipt_digest = sha256_hex(
            format!(
                "b17|id={}|suite={}|domain={}|payload={payload_digest}|ots={}",
                env.envelope_id,
                env.suite.as_str(),
                env.domain_tag,
                env.ots_leaf_index
            )
            .as_bytes(),
        );
        Ok(HybridEnvelopeAdmissionReceipt {
            envelope_id: env.envelope_id.clone(),
            suite: env.suite,
            ots_leaf_index: env.ots_leaf_index,
            receipt_digest,
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/inline/post_quantum_agility.rs"]
mod tests;
