// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for per-session sticky AI `deConfig*` and `ascentRules*` persistence.

use marlin_agent_harness::live_weaver::aitia_grpc::{
    StickyDeSessionConfig, StickyInjectionReport,
};
use serde_json::{Map, Value, json};

fn json_obj(v: Value) -> Map<String, Value> {
    v.as_object().cloned().expect("expected json object")
}

#[test]
fn sticky_de_session_config_persists_only_validated_ai_declarations_and_allows_override() {
    let mut sticky = StickyDeSessionConfig::default();
    assert!(!sticky.has_de_config());
    assert!(!sticky.has_ascent_rules());

    // Turn 1: zero hardcoded injection before AI declares anything.
    let mut turn1_args = json_obj(json!({ "repo": "/tmp/demo" }));
    assert_eq!(
        sticky.inject_sticky_if_absent(&mut turn1_args),
        StickyInjectionReport::default()
    );
    assert!(!turn1_args.contains_key("deConfigSexp"));
    assert!(!turn1_args.contains_key("ascentRulesSexp"));

    // Invalid AI declaration or anti-downgrade refusal MUST NOT poison session state.
    let bad_args = json_obj(json!({
        "deConfigSexp": "(de-config (unknown-key #t))",
        "ascentRulesSexp": "(ascent-overlay (skip-g2 #t))"
    }));
    sticky.record_validated_from_call(
        &bad_args,
        &json!({
            "deConfigResolution": { "valid": false },
            "ascentOverlayEvaluation": { "valid": false, "antiDowngradeIntact": false }
        }),
    );
    assert!(!sticky.has_de_config());
    assert!(!sticky.has_ascent_rules());

    // Validated AI declaration in Round 2 is stored.
    let r2_args = json_obj(json!({
        "deConfigSexp": "(de-config (subdomains (adp-core (enable #t))))",
        "ascentRulesSexp": "(ascent-overlay (org-metadata (focus-depth 3)))"
    }));
    sticky.record_validated_from_call(
        &r2_args,
        &json!({
            "deConfigResolution": { "valid": true },
            "ascentOverlayEvaluation": { "valid": true, "antiDowngradeIntact": true }
        }),
    );
    assert!(sticky.has_de_config());
    assert!(sticky.has_ascent_rules());

    // Round 3 omits both fields -> carried forward automatically.
    let mut r3_args = json_obj(json!({ "repo": "/tmp/demo", "reproWitnessSpecs": "[]" }));
    assert_eq!(
        sticky.inject_sticky_if_absent(&mut r3_args),
        StickyInjectionReport {
            carried_de_config: true,
            carried_ascent_rules: true,
        }
    );
    assert_eq!(
        r3_args["deConfigSexp"],
        json!("(de-config (subdomains (adp-core (enable #t))))")
    );
    assert_eq!(
        r3_args["ascentRulesSexp"],
        json!("(ascent-overlay (org-metadata (focus-depth 3)))")
    );

    // Round 4 AI switches from `deConfigSexp` to `deConfigOrg` (override) -> does NOT
    // re-inject stale `deConfigSexp`, and once validated replaces the sticky config.
    let mut r4_args = json_obj(json!({
        "deConfigOrg": "#+begin_src scheme :de-config\n(de-config (subdomains (concurrency (enable #t))))\n#+end_src"
    }));
    assert_eq!(
        sticky.inject_sticky_if_absent(&mut r4_args),
        StickyInjectionReport {
            carried_de_config: false,
            carried_ascent_rules: true,
        }
    );
    assert!(!r4_args.contains_key("deConfigSexp"));
    sticky.record_validated_from_call(
        &json_obj(json!({
            "deConfigOrg": "#+begin_src scheme :de-config\n(de-config (subdomains (concurrency (enable #t))))\n#+end_src"
        })),
        &json!({
            "deConfigResolution": { "valid": true }
        }),
    );

    // Round 5 inherits the new `deConfigOrg` override, NOT the old `deConfigSexp`.
    let mut r5_args = json_obj(json!({ "repo": "/tmp/demo" }));
    assert_eq!(
        sticky.inject_sticky_if_absent(&mut r5_args),
        StickyInjectionReport {
            carried_de_config: true,
            carried_ascent_rules: true,
        }
    );
    assert!(!r5_args.contains_key("deConfigSexp"));
    assert!(r5_args.contains_key("deConfigOrg"));
}
