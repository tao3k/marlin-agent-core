// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `confidential_enclave`.

use super::{ConfidentialEnclaveGate, ConfidentialEnclaveRejection, EnclaveAttestationQuote};

fn hex64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn setup_gate_and_quote() -> (ConfidentialEnclaveGate, EnclaveAttestationQuote) {
    let mut gate = ConfidentialEnclaveGate::new(14);
    gate.register_measurement(hex64('e'), Some(hex64('f')))
        .expect("register measurement");
    gate.issue_challenge_nonce("nonce-tee-001");
    let quote = EnclaveAttestationQuote {
        enclave_id: "tdx-enclave-eu-01".to_owned(),
        debug_mode_enabled: false,
        measurement_digest: hex64('e'),
        tcb_svn: 15,
        challenge_nonce: "nonce-tee-001".to_owned(),
        bound_b14_artifact_digest: Some(hex64('f')),
        quote_signature_verified: true,
    };
    (gate, quote)
}

#[test]
fn b15_releases_key_for_clean_quote_and_blocks_nonce_replay() {
    let (mut gate, quote) = setup_gate_and_quote();
    let receipt = gate.release_sealed_key(&quote).expect("clean release");
    assert_eq!(receipt.receipt_digest.len(), 64);
    assert_eq!(gate.keys_released(), 1);
    assert!(matches!(
        gate.release_sealed_key(&quote),
        Err(ConfidentialEnclaveRejection::InvalidOrReplayedNonce { .. })
    ));
}

#[test]
fn b15_refuses_debug_unmeasured_stale_tcb_and_b14_mismatch() {
    let (mut gate, quote) = setup_gate_and_quote();

    let mut debug_q = quote.clone();
    debug_q.debug_mode_enabled = true;
    assert!(matches!(
        gate.release_sealed_key(&debug_q),
        Err(ConfidentialEnclaveRejection::DebugEnclaveRefused { .. })
    ));

    let mut unmeasured_q = quote.clone();
    unmeasured_q.measurement_digest = hex64('9');
    assert!(matches!(
        gate.release_sealed_key(&unmeasured_q),
        Err(ConfidentialEnclaveRejection::UnmeasuredOrUnpinnedEnclave { .. })
    ));

    let mut stale_tcb_q = quote.clone();
    stale_tcb_q.tcb_svn = 10;
    assert!(matches!(
        gate.release_sealed_key(&stale_tcb_q),
        Err(ConfidentialEnclaveRejection::StaleTcbSvn { .. })
    ));

    let mut bad_b14_q = quote;
    bad_b14_q.bound_b14_artifact_digest = Some(hex64('0'));
    assert!(matches!(
        gate.release_sealed_key(&bad_b14_q),
        Err(ConfidentialEnclaveRejection::B14ArtifactBindingMismatch { .. })
    ));
}
