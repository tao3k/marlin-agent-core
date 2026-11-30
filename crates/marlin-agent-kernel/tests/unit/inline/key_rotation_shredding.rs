// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `key_rotation_shredding`.

use super::{CryptoRewrapClaim, CryptoWriteClaim, KeyRotationRejection, KeyRotationShreddingGate};

fn hex64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

#[test]
fn b16_clean_rotation_rewrap_shred_and_active_write() {
    let mut gate = KeyRotationShreddingGate::new("tenant-alpha", hex64('1')).expect("init");
    let rot = gate.rotate_to_epoch(2, hex64('2')).expect("rotate 1->2");
    assert_eq!(rot.active_epoch, 2);

    let rewrap = gate
        .admit_rewrap(&CryptoRewrapClaim {
            tenant_id: "tenant-alpha".to_owned(),
            from_epoch: 1,
            to_epoch: 2,
            before_plaintext_digest: hex64('a'),
            after_plaintext_digest: hex64('a'),
        })
        .expect("rewrap preserves plaintext digest");
    assert_eq!(rewrap.epoch, 2);

    let tomb = gate
        .shred_retired_epoch(1, "gdpr-erasure-completed")
        .expect("shred epoch 1");
    assert_eq!(tomb.shredded_epoch, 1);
    assert!(gate.is_epoch_shredded(1));

    let write = gate
        .admit_write(&CryptoWriteClaim {
            tenant_id: "tenant-alpha".to_owned(),
            write_epoch: 2,
            plaintext_digest: hex64('b'),
        })
        .expect("write on active epoch 2");
    assert_eq!(write.epoch, 2);
    assert_eq!(gate.admitted_ops(), 2);
}

#[test]
fn b16_refuses_stale_epoch_write_and_non_monotonic_rotation() {
    let mut gate = KeyRotationShreddingGate::new("tenant-alpha", hex64('1')).expect("init");
    assert!(matches!(
        gate.rotate_to_epoch(3, hex64('3')),
        Err(KeyRotationRejection::NonMonotonicEpochRotation { .. })
    ));
    gate.rotate_to_epoch(2, hex64('2')).expect("rotate 1->2");
    assert!(matches!(
        gate.admit_write(&CryptoWriteClaim {
            tenant_id: "tenant-alpha".to_owned(),
            write_epoch: 1,
            plaintext_digest: hex64('a'),
        }),
        Err(KeyRotationRejection::StaleWriteEpoch { .. })
    ));
}

#[test]
fn b16_refuses_shredded_epoch_use_and_active_epoch_shred() {
    let mut gate = KeyRotationShreddingGate::new("tenant-alpha", hex64('1')).expect("init");
    assert!(matches!(
        gate.shred_retired_epoch(1, "premature"),
        Err(KeyRotationRejection::ActiveEpochCannotBeShreddedWithoutRotation { .. })
    ));
    gate.rotate_to_epoch(2, hex64('2')).expect("rotate");
    gate.shred_retired_epoch(1, "retired").expect("shred");
    assert!(matches!(
        gate.admit_rewrap(&CryptoRewrapClaim {
            tenant_id: "tenant-alpha".to_owned(),
            from_epoch: 1,
            to_epoch: 2,
            before_plaintext_digest: hex64('a'),
            after_plaintext_digest: hex64('a'),
        }),
        Err(KeyRotationRejection::EpochShredded { epoch: 1, .. })
    ));
}

#[test]
fn b16_refuses_mutated_plaintext_rewrap_and_cross_tenant_aad() {
    let mut gate = KeyRotationShreddingGate::new("tenant-alpha", hex64('1')).expect("init");
    gate.rotate_to_epoch(2, hex64('2')).expect("rotate");
    assert!(matches!(
        gate.admit_rewrap(&CryptoRewrapClaim {
            tenant_id: "tenant-alpha".to_owned(),
            from_epoch: 1,
            to_epoch: 2,
            before_plaintext_digest: hex64('a'),
            after_plaintext_digest: hex64('f'),
        }),
        Err(KeyRotationRejection::PlaintextDigestMutatedDuringRewrap { .. })
    ));
    assert!(matches!(
        gate.admit_write(&CryptoWriteClaim {
            tenant_id: "tenant-beta".to_owned(),
            write_epoch: 2,
            plaintext_digest: hex64('a'),
        }),
        Err(KeyRotationRejection::TenantMismatch { .. })
    ));
}
