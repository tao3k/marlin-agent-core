// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! B19 Cross-Region Sovereign Data-Residency & Geo-Fencing Gate.
//!
//! Enforces the formal invariants of `GeoResidencySovereignty.qnt` /
//! `MarlinBackendGeoResidencyOverlay.qnt` and `GeoResidencyAndSovereignty.lean`:
//!   1. Storage target region must belong to the allowed jurisdiction set and never be sanctioned.
//!   2. LLM inference execution region must independently satisfy residency & sanction checks
//!      (blocks hidden model-inference data escape across borders).
//!   3. Intra-region placement (`source == target == inference`) requires zero cross-border permit
//!      (anti-P4 operational sufficiency).
//!   4. Any cross-border transfer requires a valid, non-revoked, non-expired `CrossBorderPermit`
//!      issued by an unrevoked sovereign authority matching the exact tenant and region pair.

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

fn norm_region(r: &str) -> String {
    r.trim().to_ascii_uppercase()
}

macro_rules! geo_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Constructs a new identifier value.
            #[must_use]
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            /// Borrows the raw identifier string.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

geo_id!(
    CrossBorderPermitId,
    "Typed identifier for a signed cross-border transfer permit."
);
geo_id!(
    TransferAuthorityId,
    "Typed identifier for a sovereign transfer authority."
);
geo_id!(
    GeoTenantId,
    "Typed tenant identifier bound to a geo-residency claim or permit."
);
geo_id!(
    GeoPlacementId,
    "Typed identifier for a sovereign storage/inference placement claim."
);

/// Unix epoch timestamp in milliseconds used for cross-border permit expiry checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GeoTimestampMs(u64);

impl GeoTimestampMs {
    /// Creates a [`GeoTimestampMs`] from Unix milliseconds.
    #[must_use]
    pub const fn new(unix_ms: u64) -> Self {
        Self(unix_ms)
    }

    /// Returns the raw Unix milliseconds value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl From<u64> for GeoTimestampMs {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

/// Structured detail explaining why a cross-border permit was rejected as expired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpiredCrossBorderPermitDetail {
    pub permit_id: CrossBorderPermitId,
    pub expires_at: GeoTimestampMs,
    pub observed_at: GeoTimestampMs,
}

/// Signed cross-border transfer permit required whenever data or inference crosses jurisdictions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossBorderPermit {
    pub permit_id: CrossBorderPermitId,
    pub authority_id: TransferAuthorityId,
    pub tenant_id: GeoTenantId,
    pub from_region: String,
    pub to_region: String,
    pub expires_at_unix_ms: GeoTimestampMs,
    pub permit_digest: String,
}

/// Placement & inference residency claim submitted for B19 admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeoPlacementClaim {
    pub placement_id: GeoPlacementId,
    pub tenant_id: GeoTenantId,
    pub source_region: String,
    pub target_storage_region: String,
    pub inference_region: String,
    pub observed_unix_ms: GeoTimestampMs,
    pub cross_border_permit: Option<CrossBorderPermit>,
}

/// Machine-checkable refusal reasons for B19 sovereign geo-residency enforcement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeoResidencyRejection {
    SanctionedTargetRegion {
        region: String,
    },
    DisallowedTargetRegion {
        region: String,
    },
    SanctionedInferenceRegion {
        region: String,
    },
    InferenceRegionEscape {
        region: String,
    },
    MissingCrossBorderPermit {
        from_region: String,
        destination_region: String,
    },
    InvalidCrossBorderPermit {
        reason: String,
    },
    RevokedPermitOrAuthority {
        identifier: String,
    },
    ExpiredCrossBorderPermit(ExpiredCrossBorderPermitDetail),
}

/// Deterministic admission receipt bound to regions, tenant, and optional permit digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeoPlacementReceipt {
    pub placement_id: String,
    pub tenant_id: String,
    pub target_storage_region: String,
    pub inference_region: String,
    pub cross_border: bool,
    pub receipt_digest: String,
}

/// Sovereign geo-residency policy & revocation registry.
#[derive(Debug, Clone, Default)]
pub struct GeoResidencySovereigntyGate {
    allowed_storage_regions: BTreeSet<String>,
    allowed_inference_regions: BTreeSet<String>,
    sanctioned_regions: BTreeSet<String>,
    trusted_authorities: BTreeSet<String>,
    revoked_authorities: BTreeSet<String>,
    revoked_permits: BTreeSet<String>,
    admitted_count: u64,
}

impl GeoResidencySovereigntyGate {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn allow_storage_region(&mut self, region: impl AsRef<str>) {
        self.allowed_storage_regions
            .insert(norm_region(region.as_ref()));
    }

    pub fn allow_inference_region(&mut self, region: impl AsRef<str>) {
        self.allowed_inference_regions
            .insert(norm_region(region.as_ref()));
    }

    pub fn sanction_region(&mut self, region: impl AsRef<str>) {
        self.sanctioned_regions.insert(norm_region(region.as_ref()));
    }

    pub fn trust_authority(&mut self, authority_id: impl Into<String>) {
        self.trusted_authorities.insert(authority_id.into());
    }

    pub fn revoke_authority(&mut self, authority_id: impl Into<String>) {
        self.revoked_authorities.insert(authority_id.into());
    }

    pub fn revoke_permit(&mut self, permit_id: impl Into<String>) {
        self.revoked_permits.insert(permit_id.into());
    }

    #[must_use]
    pub fn admitted_count(&self) -> u64 {
        self.admitted_count
    }

    fn validate_residency_regions(
        &self,
        claim: &GeoPlacementClaim,
    ) -> Result<(String, String, String), GeoResidencyRejection> {
        let source = norm_region(&claim.source_region);
        let target = norm_region(&claim.target_storage_region);
        let inference = norm_region(&claim.inference_region);
        if self.sanctioned_regions.contains(&target) {
            return Err(GeoResidencyRejection::SanctionedTargetRegion { region: target });
        }
        if !self.allowed_storage_regions.contains(&target) {
            return Err(GeoResidencyRejection::DisallowedTargetRegion { region: target });
        }
        if self.sanctioned_regions.contains(&inference) {
            return Err(GeoResidencyRejection::SanctionedInferenceRegion { region: inference });
        }
        if !self.allowed_inference_regions.contains(&inference) {
            return Err(GeoResidencyRejection::InferenceRegionEscape { region: inference });
        }
        Ok((source, target, inference))
    }

    fn validate_cross_border_permit(
        &self,
        claim: &GeoPlacementClaim,
        source: &str,
        target: &str,
        inference: &str,
    ) -> Result<String, GeoResidencyRejection> {
        let cross_border_storage = source != target;
        let cross_border_inference = source != inference;
        if !(cross_border_storage || cross_border_inference) {
            return Ok("intra-region".to_owned());
        }
        let destination = if cross_border_inference {
            inference.to_owned()
        } else {
            target.to_owned()
        };
        let Some(permit) = claim.cross_border_permit.as_ref() else {
            return Err(GeoResidencyRejection::MissingCrossBorderPermit {
                from_region: source.to_owned(),
                destination_region: destination,
            });
        };
        if self.revoked_permits.contains(permit.permit_id.as_str()) {
            return Err(GeoResidencyRejection::RevokedPermitOrAuthority {
                identifier: permit.permit_id.as_str().to_owned(),
            });
        }
        if self
            .revoked_authorities
            .contains(permit.authority_id.as_str())
        {
            return Err(GeoResidencyRejection::RevokedPermitOrAuthority {
                identifier: permit.authority_id.as_str().to_owned(),
            });
        }
        if !self
            .trusted_authorities
            .contains(permit.authority_id.as_str())
        {
            return Err(GeoResidencyRejection::InvalidCrossBorderPermit {
                reason: format!("untrusted transfer authority '{}'", permit.authority_id),
            });
        }
        if permit.tenant_id != claim.tenant_id {
            return Err(GeoResidencyRejection::InvalidCrossBorderPermit {
                reason: format!(
                    "permit tenant '{}' does not match claim tenant '{}'",
                    permit.tenant_id, claim.tenant_id
                ),
            });
        }
        let p_from = norm_region(&permit.from_region);
        let p_to = norm_region(&permit.to_region);
        if p_from != source
            || (cross_border_storage && p_to != target)
            || (cross_border_inference && p_to != inference)
        {
            return Err(GeoResidencyRejection::InvalidCrossBorderPermit {
                reason: format!(
                    "permit corridor {p_from}->{p_to} does not cover {source}->({target},{inference})"
                ),
            });
        }
        if claim.observed_unix_ms > permit.expires_at_unix_ms {
            return Err(GeoResidencyRejection::ExpiredCrossBorderPermit(
                ExpiredCrossBorderPermitDetail {
                    permit_id: permit.permit_id.clone(),
                    expires_at: permit.expires_at_unix_ms,
                    observed_at: claim.observed_unix_ms,
                },
            ));
        }
        let digest = permit.permit_digest.to_ascii_lowercase();
        if !is_valid_sha256_hex(&digest) {
            return Err(GeoResidencyRejection::InvalidCrossBorderPermit {
                reason: "permit digest must be 64-hex SHA-256".to_owned(),
            });
        }
        Ok(digest)
    }

    /// Evaluate and admit a placement & inference claim fail-closed.
    pub fn admit_placement(
        &mut self,
        claim: &GeoPlacementClaim,
    ) -> Result<GeoPlacementReceipt, GeoResidencyRejection> {
        let (source, target, inference) = self.validate_residency_regions(claim)?;
        let cross_border = source != target || source != inference;
        let permit_digest_str =
            self.validate_cross_border_permit(claim, &source, &target, &inference)?;

        self.admitted_count = self.admitted_count.saturating_add(1);
        let receipt_digest = sha256_hex(
            format!(
                "b19|id={}|tenant={}|src={source}|dst={target}|inf={inference}|permit={permit_digest_str}",
                claim.placement_id, claim.tenant_id
            )
            .as_bytes(),
        );
        Ok(GeoPlacementReceipt {
            placement_id: claim.placement_id.as_str().to_owned(),
            tenant_id: claim.tenant_id.as_str().to_owned(),
            target_storage_region: target,
            inference_region: inference,
            cross_border,
            receipt_digest,
        })
    }
}

#[cfg(test)]
#[path = "../tests/unit/inline/geo_residency_sovereignty.rs"]
mod tests;
