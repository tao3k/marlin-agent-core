// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `geo_residency_sovereignty`.

use super::{
    CrossBorderPermit, CrossBorderPermitId, GeoPlacementClaim, GeoPlacementId,
    GeoResidencyRejection, GeoResidencySovereigntyGate, GeoTenantId, GeoTimestampMs,
    TransferAuthorityId,
};

fn hex64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn base_gate() -> GeoResidencySovereigntyGate {
    let mut gate = GeoResidencySovereigntyGate::new();
    gate.allow_storage_region("EU-DE");
    gate.allow_storage_region("EU-IE");
    gate.allow_inference_region("EU-DE");
    gate.allow_inference_region("EU-IE");
    gate.sanction_region("XX-SANCTIONED");
    gate.trust_authority("eu-dpa-authority-1");
    gate
}

#[test]
fn b19_admits_intra_region_without_permit_and_permitted_cross_border() {
    let mut gate = base_gate();
    let local = GeoPlacementClaim {
        placement_id: GeoPlacementId::new("pl-local"),
        tenant_id: GeoTenantId::new("tenant-eu"),
        source_region: "EU-DE".to_owned(),
        target_storage_region: "EU-DE".to_owned(),
        inference_region: "EU-DE".to_owned(),
        observed_unix_ms: GeoTimestampMs::new(1_700_000_000_000),
        cross_border_permit: None,
    };
    let r_local = gate
        .admit_placement(&local)
        .expect("intra-region admits without permit");
    assert!(!r_local.cross_border);

    let xborder = GeoPlacementClaim {
        placement_id: GeoPlacementId::new("pl-xborder"),
        tenant_id: GeoTenantId::new("tenant-eu"),
        source_region: "EU-DE".to_owned(),
        target_storage_region: "EU-IE".to_owned(),
        inference_region: "EU-IE".to_owned(),
        observed_unix_ms: GeoTimestampMs::new(1_700_000_000_000),
        cross_border_permit: Some(CrossBorderPermit {
            permit_id: CrossBorderPermitId::new("perm-01"),
            authority_id: TransferAuthorityId::new("eu-dpa-authority-1"),
            tenant_id: GeoTenantId::new("tenant-eu"),
            from_region: "EU-DE".to_owned(),
            to_region: "EU-IE".to_owned(),
            expires_at_unix_ms: GeoTimestampMs::new(1_800_000_000_000),
            permit_digest: hex64('c'),
        }),
    };
    let r_xb = gate
        .admit_placement(&xborder)
        .expect("permitted cross-border admits");
    assert!(r_xb.cross_border);
    assert_eq!(gate.admitted_count(), 2);
}

#[test]
fn b19_refuses_sanctioned_target_and_hidden_inference_escape() {
    let mut gate = base_gate();
    let sanctioned = GeoPlacementClaim {
        placement_id: GeoPlacementId::new("pl-sanctioned"),
        tenant_id: GeoTenantId::new("tenant-eu"),
        source_region: "EU-DE".to_owned(),
        target_storage_region: "XX-SANCTIONED".to_owned(),
        inference_region: "EU-DE".to_owned(),
        observed_unix_ms: GeoTimestampMs::new(1_700_000_000_000),
        cross_border_permit: None,
    };
    assert!(matches!(
        gate.admit_placement(&sanctioned),
        Err(GeoResidencyRejection::SanctionedTargetRegion { .. })
    ));

    let inf_escape = GeoPlacementClaim {
        placement_id: GeoPlacementId::new("pl-escape"),
        tenant_id: GeoTenantId::new("tenant-eu"),
        source_region: "EU-DE".to_owned(),
        target_storage_region: "EU-DE".to_owned(),
        inference_region: "US-EAST-1".to_owned(),
        observed_unix_ms: GeoTimestampMs::new(1_700_000_000_000),
        cross_border_permit: None,
    };
    assert!(matches!(
        gate.admit_placement(&inf_escape),
        Err(GeoResidencyRejection::InferenceRegionEscape { .. })
    ));
}

#[test]
fn b19_refuses_unpermitted_or_revoked_cross_border_transfer() {
    let mut gate = base_gate();
    let unpermitted = GeoPlacementClaim {
        placement_id: GeoPlacementId::new("pl-no-perm"),
        tenant_id: GeoTenantId::new("tenant-eu"),
        source_region: "EU-DE".to_owned(),
        target_storage_region: "EU-IE".to_owned(),
        inference_region: "EU-IE".to_owned(),
        observed_unix_ms: GeoTimestampMs::new(1_700_000_000_000),
        cross_border_permit: None,
    };
    assert!(matches!(
        gate.admit_placement(&unpermitted),
        Err(GeoResidencyRejection::MissingCrossBorderPermit { .. })
    ));

    gate.revoke_authority("eu-dpa-authority-1");
    let revoked = GeoPlacementClaim {
        cross_border_permit: Some(CrossBorderPermit {
            permit_id: CrossBorderPermitId::new("perm-02"),
            authority_id: TransferAuthorityId::new("eu-dpa-authority-1"),
            tenant_id: GeoTenantId::new("tenant-eu"),
            from_region: "EU-DE".to_owned(),
            to_region: "EU-IE".to_owned(),
            expires_at_unix_ms: GeoTimestampMs::new(1_800_000_000_000),
            permit_digest: hex64('d'),
        }),
        ..unpermitted
    };
    assert!(matches!(
        gate.admit_placement(&revoked),
        Err(GeoResidencyRejection::RevokedPermitOrAuthority { .. })
    ));
}
