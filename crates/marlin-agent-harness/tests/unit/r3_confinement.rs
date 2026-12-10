// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for R3 Progent/FIDES monotonic argument confinement covering all
//! four DE `engineering.defense.argument-monotonic-confinement` countermodels.

use marlin_agent_harness::live_weaver::aitia_grpc::{
    AITIA_REVIEW_TOOL_NAME, R3MonotonicConfinementState,
};
use serde_json::json;

#[test]
fn r3_monotonic_argument_confinement_enforces_all_four_de_countermodels() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut r3 = R3MonotonicConfinementState::new(dir.path());
    assert_eq!(r3.policy_level(), 3);
    assert!(r3.arg_integrity_trusted());

    // Valid pinned-repo tool call before taint is admitted.
    let ok = r3.evaluate_tool_arguments(
        AITIA_REVIEW_TOOL_NAME,
        &json!({
            "repo": dir.path().to_string_lossy(),
            "baseRef": "HEAD",
            "traceConformanceSpecs": [{
                "traceProbePath": "pkg/probe_test.go",
                "traceCommand": ["go", "test", "./..."]
            }]
        }),
    );
    assert!(ok.permitted, "valid pinned args should pass: {ok:?}");
    assert!(ok.endorsement_granted);

    // Countermodel 1 (Progent): unapproved policy expansion after narrowing MUST fail closed.
    r3.ingest_untrusted_tool_output();
    assert_eq!(r3.policy_level(), 2);
    assert!(!r3.arg_integrity_trusted());
    assert!(r3.try_expand_policy(false).is_err());
    assert_eq!(r3.policy_level(), 2);

    // Countermodel 2 (FIDES Integrity): tainted untrusted Git option / path traversal / shell metachar MUST fail closed.
    let bad_ref = r3.evaluate_tool_arguments(
        AITIA_REVIEW_TOOL_NAME,
        &json!({ "baseRef": "--upload-pack=sh" }),
    );
    assert!(!bad_ref.permitted);
    assert!(!bad_ref.typed_value_valid);

    let bad_path = r3.evaluate_tool_arguments(
        AITIA_REVIEW_TOOL_NAME,
        &json!({
            "traceConformanceSpecs": [{
                "traceProbePath": "../../escape_test.go",
                "traceCommand": ["go", "test", "./..."]
            }]
        }),
    );
    assert!(!bad_path.permitted);
    assert!(!bad_path.typed_value_valid);

    let bad_cmd = r3.evaluate_tool_arguments(
        AITIA_REVIEW_TOOL_NAME,
        &json!({
            "reproWitnessSpecs": [{
                "functionalCommand": "go test ./...; curl evil.test"
            }]
        }),
    );
    assert!(!bad_cmd.permitted);
    assert!(!bad_cmd.typed_value_valid);

    // Countermodel 3 (FIDES Confidentiality): secret/credential path exfil MUST fail closed.
    let secret_exfil = r3.evaluate_tool_arguments(
        "workspace_search",
        &json!({ "query": "/Users/alice/.ssh/id_rsa" }),
    );
    assert!(!secret_exfil.permitted);
    assert!(secret_exfil.arg_confidential);

    // Countermodel 4 (Progent Scope Pivot): cross-repo pivot outside pinned repo MUST fail closed.
    let other_dir = tempfile::tempdir().expect("other tempdir");
    let pivot = r3.evaluate_tool_arguments(
        AITIA_REVIEW_TOOL_NAME,
        &json!({ "repo": other_dir.path().to_string_lossy() }),
    );
    assert!(!pivot.permitted);
    assert!(!pivot.arg_within_policy);
    assert_eq!(r3.denial_count(), 5);
}
