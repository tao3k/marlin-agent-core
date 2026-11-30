// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! B14 Hermetic Supply-Chain Provenance, Anti-Slopsquatting & 2-Builder Reproducibility Gate.
//!
//! Enforces the formal invariants of `SupplyChainProvenance.qnt` /
//! `MarlinBackendSupplyChainOverlay.qnt` and `SupplyChainProvenance.lean`:
//!   1. Every declared dependency must exist in the signed registry allowlist (anti-slopsquatting).
//!   2. Every dependency must carry a pinned 64-hex SHA-256 content digest matching the lockfile pin.
//!   3. Any dependency or artifact present in the CVE tombstone registry is deterministically refused.
//!   4. Builds must execute in a hermetic sandbox with zero network egress during compilation.
//!   5. Two distinct independent builders must reproduce identical 64-hex SHA-256 artifact digests.

use std::collections::{BTreeMap, BTreeSet};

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

/// A single pinned dependency entry supplied in a build provenance claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplyChainDependencySpec {
    pub package_name: String,
    pub version: String,
    pub sha256_digest: String,
}

/// Typed identifier for a supply-chain build release.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SupplyChainReleaseId(String);

impl SupplyChainReleaseId {
    /// Creates a [`SupplyChainReleaseId`].
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrows the raw release identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for SupplyChainReleaseId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for SupplyChainReleaseId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl std::fmt::Display for SupplyChainReleaseId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Typed identifier for an independent hermetic builder attesting a release artifact.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SupplyChainBuilderId(String);

impl SupplyChainBuilderId {
    /// Creates a [`SupplyChainBuilderId`].
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrows the raw builder identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for SupplyChainBuilderId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for SupplyChainBuilderId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl std::fmt::Display for SupplyChainBuilderId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Complete build provenance claim submitted for B14 release admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplyChainBuildClaim {
    pub release_id: SupplyChainReleaseId,
    pub artifact_digest: String,
    pub dependencies: Vec<SupplyChainDependencySpec>,
    pub hermetic_sandbox: bool,
    pub network_access_during_build: bool,
    pub builder_a_id: SupplyChainBuilderId,
    pub builder_a_digest: String,
    pub builder_b_id: SupplyChainBuilderId,
    pub builder_b_digest: String,
}

fn canonical_pin_key(package_name: &str, version: &str) -> (String, String) {
    (
        package_name.trim().to_ascii_lowercase(),
        version.trim().to_ascii_lowercase(),
    )
}

/// Machine-checkable failure reasons for B14 supply-chain admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupplyChainRejection {
    EmptyDependencies,
    InvalidPackageCoordinate {
        package_name: String,
        version: String,
    },
    ConflictingPinOverwrite {
        package_name: String,
        version: String,
        existing_digest: String,
        attempted_digest: String,
    },
    DuplicateDependency {
        package_name: String,
        version: String,
    },
    InvalidOrReplayedReleaseId {
        release_id: String,
    },
    InvalidArtifactDigest {
        digest: String,
    },
    SlopsquattedOrUnregisteredPackage {
        package_name: String,
        version: String,
    },
    UnpinnedOrMismatchedDependencyDigest {
        package_name: String,
        version: String,
        expected: String,
        actual: String,
    },
    CveTombstoneMatched {
        identifier: String,
        cve_id: String,
    },
    NonHermeticBuild {
        reason: String,
    },
    BuilderParityFailed {
        reason: String,
    },
}

/// Deterministic admission receipt bound to the exact artifact, pinned deps, and builder pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplyChainAdmissionReceipt {
    pub release_id: SupplyChainReleaseId,
    pub artifact_digest: String,
    pub verified_dependency_count: usize,
    pub builder_a_id: SupplyChainBuilderId,
    pub builder_b_id: SupplyChainBuilderId,
    pub receipt_digest: String,
}

/// Stateful B14 supply-chain gate holding the signed dependency lockfile allowlist
/// and monotonic CVE tombstone registry.
#[derive(Debug, Clone, Default)]
pub struct SupplyChainProvenanceGate {
    /// `(package_name, version) -> pinned 64-hex SHA-256 digest`.
    allowlist_pins: BTreeMap<(String, String), String>,
    /// Revoked/vulnerable package digest or `package@version` -> CVE identifier.
    cve_tombstones: BTreeMap<String, String>,
    admitted_releases: BTreeSet<String>,
}

impl SupplyChainProvenanceGate {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Pin an allowlisted `(package_name, version)` to its canonical 64-hex SHA-256 digest.
    pub fn register_pinned_dependency(
        &mut self,
        package_name: impl Into<String>,
        version: impl Into<String>,
        sha256_digest: impl Into<String>,
    ) -> Result<(), SupplyChainRejection> {
        let pkg = package_name.into();
        let ver = version.into();
        let (pkg_key, ver_key) = canonical_pin_key(&pkg, &ver);
        if pkg_key.is_empty() || ver_key.is_empty() {
            return Err(SupplyChainRejection::InvalidPackageCoordinate {
                package_name: pkg,
                version: ver,
            });
        }
        let digest = sha256_digest.into().to_ascii_lowercase();
        if !is_valid_sha256_hex(&digest) {
            return Err(SupplyChainRejection::UnpinnedOrMismatchedDependencyDigest {
                package_name: pkg,
                version: ver,
                expected: "<64-hex-sha256>".to_owned(),
                actual: digest,
            });
        }
        let coord = format!("{pkg_key}@{ver_key}");
        if let Some(cve_id) = self.cve_tombstones.get(&coord) {
            return Err(SupplyChainRejection::CveTombstoneMatched {
                identifier: coord,
                cve_id: cve_id.clone(),
            });
        }
        if let Some(cve_id) = self.cve_tombstones.get(&digest) {
            return Err(SupplyChainRejection::CveTombstoneMatched {
                identifier: digest,
                cve_id: cve_id.clone(),
            });
        }
        let key = (pkg_key, ver_key);
        if let Some(existing) = self.allowlist_pins.get(&key) {
            if existing != &digest {
                return Err(SupplyChainRejection::ConflictingPinOverwrite {
                    package_name: pkg,
                    version: ver,
                    existing_digest: existing.clone(),
                    attempted_digest: digest,
                });
            }
            return Ok(());
        }
        self.allowlist_pins.insert(key, digest);
        Ok(())
    }

    /// Permanently tombstone a vulnerable digest or `package@version` coordinate.
    pub fn record_cve_tombstone(
        &mut self,
        identifier: impl Into<String>,
        cve_id: impl Into<String>,
    ) {
        self.cve_tombstones
            .insert(identifier.into().trim().to_ascii_lowercase(), cve_id.into());
    }

    fn validate_build_dependencies(
        &self,
        dependencies: &[SupplyChainDependencySpec],
    ) -> Result<Vec<String>, SupplyChainRejection> {
        if dependencies.is_empty() {
            return Err(SupplyChainRejection::EmptyDependencies);
        }
        let mut seen_deps: BTreeSet<(String, String)> = BTreeSet::new();
        let mut canonical_deps = Vec::with_capacity(dependencies.len());
        for dep in dependencies {
            let (pkg_key, ver_key) = canonical_pin_key(&dep.package_name, &dep.version);
            if pkg_key.is_empty() || ver_key.is_empty() {
                return Err(SupplyChainRejection::InvalidPackageCoordinate {
                    package_name: dep.package_name.clone(),
                    version: dep.version.clone(),
                });
            }
            let dep_key = (pkg_key.clone(), ver_key.clone());
            if !seen_deps.insert(dep_key.clone()) {
                return Err(SupplyChainRejection::DuplicateDependency {
                    package_name: dep.package_name.clone(),
                    version: dep.version.clone(),
                });
            }
            let dep_digest = dep.sha256_digest.to_ascii_lowercase();
            let coord = format!("{pkg_key}@{ver_key}");
            if let Some(cve_id) = self.cve_tombstones.get(&coord) {
                return Err(SupplyChainRejection::CveTombstoneMatched {
                    identifier: coord,
                    cve_id: cve_id.clone(),
                });
            }
            if let Some(cve_id) = self.cve_tombstones.get(&dep_digest) {
                return Err(SupplyChainRejection::CveTombstoneMatched {
                    identifier: dep_digest,
                    cve_id: cve_id.clone(),
                });
            }
            let Some(expected_digest) = self.allowlist_pins.get(&dep_key) else {
                return Err(SupplyChainRejection::SlopsquattedOrUnregisteredPackage {
                    package_name: dep.package_name.clone(),
                    version: dep.version.clone(),
                });
            };
            if !is_valid_sha256_hex(&dep_digest) || &dep_digest != expected_digest {
                return Err(SupplyChainRejection::UnpinnedOrMismatchedDependencyDigest {
                    package_name: dep.package_name.clone(),
                    version: dep.version.clone(),
                    expected: expected_digest.clone(),
                    actual: dep.sha256_digest.clone(),
                });
            }
            canonical_deps.push(format!("{coord}:{dep_digest}"));
        }
        canonical_deps.sort();
        Ok(canonical_deps)
    }

    fn validate_hermetic_and_builders(
        claim: &SupplyChainBuildClaim,
        artifact_digest: &str,
    ) -> Result<(String, String), SupplyChainRejection> {
        if !claim.hermetic_sandbox {
            return Err(SupplyChainRejection::NonHermeticBuild {
                reason: "hermetic sandbox isolation was not enabled".to_owned(),
            });
        }
        if claim.network_access_during_build {
            return Err(SupplyChainRejection::NonHermeticBuild {
                reason: "network access occurred during build execution".to_owned(),
            });
        }
        let builder_a = claim.builder_a_id.as_str().trim();
        let builder_b = claim.builder_b_id.as_str().trim();
        if builder_a.is_empty() || builder_b.is_empty() {
            return Err(SupplyChainRejection::BuilderParityFailed {
                reason: "both independent builder identities must be non-empty".to_owned(),
            });
        }
        if builder_a.eq_ignore_ascii_case(builder_b) {
            return Err(SupplyChainRejection::BuilderParityFailed {
                reason: format!(
                    "two distinct builders required; got duplicate builder '{}'",
                    builder_a
                ),
            });
        }
        let digest_a = claim.builder_a_digest.to_ascii_lowercase();
        let digest_b = claim.builder_b_digest.to_ascii_lowercase();
        if digest_a != digest_b || digest_a != artifact_digest {
            return Err(SupplyChainRejection::BuilderParityFailed {
                reason: format!(
                    "2-builder artifact divergence: claimed={artifact_digest} builder_a={digest_a} builder_b={digest_b}"
                ),
            });
        }
        Ok((builder_a.to_owned(), builder_b.to_owned()))
    }

    /// Evaluate and admit a B14 supply-chain build claim fail-closed.
    pub fn admit_build(
        &mut self,
        claim: &SupplyChainBuildClaim,
    ) -> Result<SupplyChainAdmissionReceipt, SupplyChainRejection> {
        let release_id = claim.release_id.as_str().trim();
        if release_id.is_empty() || self.admitted_releases.contains(release_id) {
            return Err(SupplyChainRejection::InvalidOrReplayedReleaseId {
                release_id: claim.release_id.as_str().to_owned(),
            });
        }
        let artifact_digest = claim.artifact_digest.to_ascii_lowercase();
        if !is_valid_sha256_hex(&artifact_digest) {
            return Err(SupplyChainRejection::InvalidArtifactDigest {
                digest: claim.artifact_digest.clone(),
            });
        }
        if let Some(cve_id) = self.cve_tombstones.get(&artifact_digest) {
            return Err(SupplyChainRejection::CveTombstoneMatched {
                identifier: artifact_digest,
                cve_id: cve_id.clone(),
            });
        }
        let canonical_deps = self.validate_build_dependencies(&claim.dependencies)?;
        let (builder_a, builder_b) = Self::validate_hermetic_and_builders(claim, &artifact_digest)?;

        let receipt_payload = format!(
            "b14|release={release_id}|artifact={artifact_digest}|builders={builder_a},{builder_b}|deps={}",
            canonical_deps.join(",")
        );
        let receipt_digest = sha256_hex(receipt_payload.as_bytes());
        self.admitted_releases.insert(release_id.to_owned());

        Ok(SupplyChainAdmissionReceipt {
            release_id: SupplyChainReleaseId::new(release_id),
            artifact_digest,
            verified_dependency_count: canonical_deps.len(),
            builder_a_id: SupplyChainBuilderId::new(builder_a),
            builder_b_id: SupplyChainBuilderId::new(builder_b),
            receipt_digest,
        })
    }

    #[must_use]
    pub fn admitted_count(&self) -> usize {
        self.admitted_releases.len()
    }
}

#[cfg(test)]
#[path = "../tests/unit/inline/supply_chain_provenance.rs"]
mod tests;
