// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Sticky per-session persistence for AI-declared optional DE configurations
//! (`deConfigOrg` / `deConfigSexp` / `deConfig`) and additive ASCENT overlays
//! (`ascentRulesOrg` / `ascentRulesSexp`).
//!
//! Never pre-populates or hardcodes any optional DE activation on Turn 1:
//! values are stored ONLY after the AI explicitly declares them AND Aitia's
//! fail-closed validator returns `valid = true` (and `antiDowngradeIntact = true`
//! for ASCENT overlays). Subsequent `aitia_review_step` rounds in the same
//! session inherit the last validated declaration when omitted, and any newer
//! validated AI declaration replaces it cleanly.

use serde_json::{Map, Value};

const DE_CONFIG_KEYS: &[&str] = &["deConfigOrg", "deConfigSexp", "deConfig"];
const ASCENT_RULES_KEYS: &[&str] = &["ascentRulesOrg", "ascentRulesSexp"];

/// Summary of which sticky AI declarations were carried forward into an
/// outgoing `aitia_review_step` call.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StickyInjectionReport {
    pub carried_de_config: bool,
    pub carried_ascent_rules: bool,
}

/// Per-session sticky AI configuration state held in `HuntingGraphLoopState`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StickyDeSessionConfig {
    de_config: Vec<(String, Value)>,
    ascent_rules: Vec<(String, Value)>,
}

impl StickyDeSessionConfig {
    /// Returns true if the AI has already validated a declarative DE config
    /// in this session.
    pub fn has_de_config(&self) -> bool {
        !self.de_config.is_empty()
    }

    /// Returns true if the AI has already validated an additive ASCENT overlay
    /// in this session.
    pub fn has_ascent_rules(&self) -> bool {
        !self.ascent_rules.is_empty()
    }

    /// Carry forward the last validated AI-declared `deConfig*` and/or
    /// `ascentRules*` fields into `args` ONLY when the current call omits them.
    pub fn inject_sticky_if_absent(&self, args: &mut Map<String, Value>) -> StickyInjectionReport {
        let mut report = StickyInjectionReport::default();

        if extract_explicit_entries(args, DE_CONFIG_KEYS).is_empty() && !self.de_config.is_empty() {
            for (k, v) in &self.de_config {
                args.insert(k.clone(), v.clone());
            }
            report.carried_de_config = true;
        }

        if extract_explicit_entries(args, ASCENT_RULES_KEYS).is_empty()
            && !self.ascent_rules.is_empty()
        {
            for (k, v) in &self.ascent_rules {
                args.insert(k.clone(), v.clone());
            }
            report.carried_ascent_rules = true;
        }

        report
    }

    /// Record any explicitly provided `deConfig*` and/or `ascentRules*` from a
    /// completed `aitia_review_step` call ONLY if Aitia's machine validator
    /// admitted them (`valid == true`, plus `antiDowngradeIntact == true` for
    /// ASCENT overlays). Rejected declarations never poison subsequent rounds.
    pub fn record_validated_from_call(
        &mut self,
        explicit_req_args: &Map<String, Value>,
        resp: &Value,
    ) {
        let explicit_de = extract_explicit_entries(explicit_req_args, DE_CONFIG_KEYS);
        if !explicit_de.is_empty()
            && resp["deConfigResolution"]["valid"].as_bool() == Some(true)
        {
            self.de_config = explicit_de;
        }

        let explicit_ascent = extract_explicit_entries(explicit_req_args, ASCENT_RULES_KEYS);
        if !explicit_ascent.is_empty()
            && resp["ascentOverlayEvaluation"]["valid"].as_bool() == Some(true)
            && resp["ascentOverlayEvaluation"]["antiDowngradeIntact"].as_bool() == Some(true)
        {
            self.ascent_rules = explicit_ascent;
        }
    }
}

fn is_non_empty_value(val: &Value) -> bool {
    match val {
        Value::String(s) => !s.trim().is_empty(),
        Value::Object(map) => !map.is_empty(),
        _ => false,
    }
}

fn extract_explicit_entries(args: &Map<String, Value>, keys: &[&str]) -> Vec<(String, Value)> {
    keys.iter()
        .filter_map(|&k| {
            args.get(k)
                .filter(|v| is_non_empty_value(v))
                .map(|v| (k.to_owned(), v.clone()))
        })
        .collect()
}
