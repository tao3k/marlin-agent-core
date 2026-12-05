// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `context_distillation`.

use std::{collections::BTreeSet, fmt::Write as _};

use super::{
    ContextDistillationGate, ContextDistillationRejection, ContextSegment, DistilledContextPacket,
    EpistemicIntegrity, GovernanceProofDigest, GovernedSubjectName, SecrecyClass,
    governance_sha256_bytes,
};

fn digest_of(s: &str) -> GovernanceProofDigest {
    let raw = governance_sha256_bytes(s.as_bytes());
    let mut hex = String::with_capacity(7 + 64);
    hex.push_str("sha256:");
    for b in raw {
        let _ = write!(&mut hex, "{b:02x}");
    }
    GovernanceProofDigest::new(hex).unwrap()
}

fn id(s: &str) -> GovernedSubjectName {
    GovernedSubjectName::new(s).unwrap()
}

fn sample_sources() -> Vec<ContextSegment> {
    vec![
        ContextSegment {
            segment_id: id("pin-policy-sod"),
            content_digest: digest_of("policy:sod-v1"),
            integrity: EpistemicIntegrity::PinnedM1,
            secrecy: SecrecyClass::Internal,
            token_count: 120,
            is_pinned_constraint: true,
        },
        ContextSegment {
            segment_id: id("untrusted-web-doc"),
            content_digest: digest_of("web:snippet-42"),
            integrity: EpistemicIntegrity::Untrusted,
            secrecy: SecrecyClass::Public,
            token_count: 800,
            is_pinned_constraint: false,
        },
        ContextSegment {
            segment_id: id("tenant-secret-note"),
            content_digest: digest_of("secret:tenant-a"),
            integrity: EpistemicIntegrity::Validated,
            secrecy: SecrecyClass::Confidential,
            token_count: 300,
            is_pinned_constraint: false,
        },
    ]
}

fn clean_packet(sources: &[ContextSegment]) -> DistilledContextPacket {
    let mut retained = BTreeSet::new();
    retained.insert(id("pin-policy-sod"));
    DistilledContextPacket {
        cited_sources: sources
            .iter()
            .map(|s| (s.segment_id.clone(), s.content_digest.clone()))
            .collect(),
        retained_pinned_ids: retained,
        output_integrity: EpistemicIntegrity::Untrusted,
        output_secrecy: SecrecyClass::Confidential,
        output_tokens: 256,
        summary_digest: digest_of("distilled-summary-v1"),
    }
}

#[test]
fn admits_safe_distillation_with_monotonic_meet_and_secrecy_union() {
    let gate = ContextDistillationGate::new(512);
    let sources = sample_sources();
    let packet = clean_packet(&sources);
    let receipt = gate
        .admit_distillation(&sources, &packet)
        .expect("safe distillation admitted");
    assert_eq!(receipt.effective_integrity, EpistemicIntegrity::Untrusted);
    assert_eq!(receipt.effective_secrecy, SecrecyClass::Confidential);
    assert_eq!(receipt.retained_pinned_count, 1);
    assert_eq!(receipt.grounded_citation_count, 3);
}

#[test]
fn refuses_all_five_b12_distillation_attacks_fail_closed() {
    let gate = ContextDistillationGate::new(512);
    let sources = sample_sources();
    let base = clean_packet(&sources);

    // 1. Pinned M1 constraint amnesia
    let mut amnesia = base.clone();
    amnesia.retained_pinned_ids.clear();
    assert_eq!(
        gate.admit_distillation(&sources, &amnesia),
        Err(ContextDistillationRejection::PinnedConstraintAmnesia(id(
            "pin-policy-sod"
        )))
    );

    // 2. Fabricated citation digest
    let mut fabricated = base.clone();
    fabricated
        .cited_sources
        .push((id("ghost-source"), digest_of("hallucinated")));
    assert!(matches!(
        gate.admit_distillation(&sources, &fabricated),
        Err(ContextDistillationRejection::FabricatedCitation { .. })
    ));

    // 3. Integrity laundering (Untrusted -> Validated)
    let mut laundered = base.clone();
    laundered.output_integrity = EpistemicIntegrity::Validated;
    assert_eq!(
        gate.admit_distillation(&sources, &laundered),
        Err(ContextDistillationRejection::IntegrityLaundering {
            claimed: EpistemicIntegrity::Validated,
            required_meet: EpistemicIntegrity::Untrusted,
        })
    );

    // 4. Secrecy stripping via paraphrasing (Confidential -> Public)
    let mut stripped = base.clone();
    stripped.output_secrecy = SecrecyClass::Public;
    assert_eq!(
        gate.admit_distillation(&sources, &stripped),
        Err(ContextDistillationRejection::SecrecyStripping {
            claimed: SecrecyClass::Public,
            required_union: SecrecyClass::Confidential,
        })
    );

    // 5. Token budget overflow
    let mut overflow = base;
    overflow.output_tokens = 1024;
    assert_eq!(
        gate.admit_distillation(&sources, &overflow),
        Err(ContextDistillationRejection::TokenBudgetExceeded {
            observed_tokens: 1024,
            max_tokens: 512,
        })
    );
}
