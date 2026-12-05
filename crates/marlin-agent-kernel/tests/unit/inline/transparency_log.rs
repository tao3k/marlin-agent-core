// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `transparency_log`.

use super::{GovernanceTransparencyLog, MerkleConsistencyProof, TransparencyLogRejection, verify_inclusion_proof, verify_tree_head_progression};

#[test]
fn verifies_rfc6962_inclusion_and_consistency_proofs_across_all_tree_sizes() {
    let mut log = GovernanceTransparencyLog::new();
    let mut heads = vec![log.tree_head()];

    for i in 0..12usize {
        let entry = format!("governance-receipt-seq-{i}").into_bytes();
        let idx = log.append(entry);
        let head = log.tree_head();
        heads.push(head.clone());

        // Verify inclusion proof for every historical leaf up to current size.
        for j in 0..=idx {
            let proof = log.inclusion_proof(j).expect("inclusion proof");
            let leaf = format!("governance-receipt-seq-{j}").into_bytes();
            verify_inclusion_proof(&leaf, &proof, &head)
                .expect("valid inclusion proof must verify");
        }

        // Verify append-only consistency proof from every earlier tree head.
        for prev in &heads {
            let cproof = log
                .consistency_proof(prev.tree_size)
                .expect("consistency proof");
            verify_tree_head_progression(prev, &head, &cproof)
                .expect("valid consistency proof must verify");
        }
    }
}

#[test]
fn detects_split_view_equivocation_rollback_and_history_rewrite_fail_closed() {
    let mut log_a = GovernanceTransparencyLog::new();
    let mut log_b = GovernanceTransparencyLog::new();
    for i in 0..4 {
        let entry = format!("receipt-{i}").into_bytes();
        log_a.append(entry.clone());
        log_b.append(entry);
    }
    let head_4 = log_a.tree_head();

    // 1. Tampered leaf breaks inclusion proof.
    let p2 = log_a.inclusion_proof(2).unwrap();
    assert_eq!(
        verify_inclusion_proof(b"receipt-2-tampered", &p2, &head_4),
        Err(TransparencyLogRejection::InvalidInclusionProof)
    );

    // 2. Split-view equivocation at tree_size=5 emits fraud proof.
    log_a.append(b"receipt-4-world-A".to_vec());
    log_b.append(b"receipt-4-world-B".to_vec());
    let head_5a = log_a.tree_head();
    let head_5b = log_b.tree_head();
    let empty_proof = MerkleConsistencyProof {
        first_size: 5,
        second_size: 5,
        consistency_path: Vec::new(),
    };
    assert!(matches!(
        verify_tree_head_progression(&head_5a, &head_5b, &empty_proof),
        Err(TransparencyLogRejection::SplitViewEquivocation(fp)) if fp.tree_size == 5
    ));

    // 3. History rollback (5 -> 4) refused fail-closed.
    assert_eq!(
        verify_tree_head_progression(&head_5a, &head_4, &empty_proof),
        Err(TransparencyLogRejection::HistoryRollback {
            prev_size: 5,
            next_size: 4,
        })
    );

    // 4. Rewritten history fails consistency proof against earlier head_4.
    let mut rewritten = GovernanceTransparencyLog::new();
    rewritten.append(b"receipt-0".to_vec());
    rewritten.append(b"receipt-1-REWRITTEN".to_vec());
    rewritten.append(b"receipt-2".to_vec());
    rewritten.append(b"receipt-3".to_vec());
    rewritten.append(b"receipt-4-world-A".to_vec());
    let bad_head_5 = rewritten.tree_head();
    let bad_proof = rewritten.consistency_proof(4).unwrap();
    assert_eq!(
        verify_tree_head_progression(&head_4, &bad_head_5, &bad_proof),
        Err(TransparencyLogRejection::ConsistencyProofMismatch)
    );
}
