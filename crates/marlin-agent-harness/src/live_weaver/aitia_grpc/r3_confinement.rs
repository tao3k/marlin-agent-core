// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! R3 Progent/FIDES monotonic argument confinement and dual-axis IFC lattice
//! aligned 1-to-1 with DE `engineering.defense.argument-monotonic-confinement`.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// R3 Progent/FIDES monotonic argument confinement state tracking policy level,
/// integrity taint, and pinned repository scope across Graph-Loop iterations.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct R3MonotonicConfinementState {
    pinned_repo: PathBuf,
    policy_level: u8,
    arg_integrity_trusted: bool,
    denial_count: usize,
}

/// Deterministic decision emitted by [`R3MonotonicConfinementState::evaluate_tool_arguments`]
/// before any `asp-grpc` or `aitia-grpc` tool invocation executes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct R3ArgumentConfinementDecision {
    pub permitted: bool,
    pub policy_level: u8,
    pub arg_within_policy: bool,
    pub arg_integrity_trusted: bool,
    pub arg_confidential: bool,
    pub quarantined_parsed: bool,
    pub typed_value_valid: bool,
    pub endorsement_granted: bool,
    pub reason: String,
}

impl R3MonotonicConfinementState {
    /// Initializes an untainted confinement lattice pinned to `target_repo`.
    pub fn new(target_repo: &Path) -> Self {
        let pinned_repo = std::fs::canonicalize(target_repo)
            .unwrap_or_else(|_| target_repo.to_path_buf());
        Self {
            pinned_repo,
            policy_level: 3,
            arg_integrity_trusted: true,
            denial_count: 0,
        }
    }

    /// Returns the current monotonic policy ceiling (`0..=3`).
    pub fn policy_level(&self) -> u8 {
        self.policy_level
    }

    /// Returns `true` until untrusted repository or tool output enters context.
    pub fn arg_integrity_trusted(&self) -> bool {
        self.arg_integrity_trusted
    }

    /// Returns the cumulative count of blocked tool calls under R3 confinement.
    pub fn denial_count(&self) -> usize {
        self.denial_count
    }

    /// Monotonically narrows policy (`P_{t+1} <= P_t`).
    pub fn narrow_policy(&mut self) {
        if self.policy_level > 0 {
            self.policy_level -= 1;
        }
    }

    /// Rejects unapproved policy expansion fail-closed (Progent Countermodel 1).
    pub fn try_expand_policy(&mut self, human_approved: bool) -> Result<u8, String> {
        if !human_approved {
            return Err(
                "R3 fail-closed: unapproved policy expansion forbidden (Progent monotonic lattice)"
                    .to_owned(),
            );
        }
        if self.policy_level < 3 {
            self.policy_level += 1;
        }
        Ok(self.policy_level)
    }

    /// Transitions the IFC lattice to untrusted integrity and narrows policy
    /// monotonically once external repository/tool output returns.
    pub fn ingest_untrusted_tool_output(&mut self) {
        if self.arg_integrity_trusted {
            self.arg_integrity_trusted = false;
            if self.policy_level > 2 {
                self.policy_level = 2;
            }
        }
    }

    /// Deterministic Argument-Level Policy Evaluation Point (PEP) executed
    /// before every `asp-grpc` or `aitia-grpc` tool invocation.
    pub fn evaluate_tool_arguments(
        &mut self,
        tool_name: &str,
        args: &Value,
    ) -> R3ArgumentConfinementDecision {
        let mut denial_reasons = Vec::new();
        let arg_confidential = check_confidentiality_fence(args, &mut denial_reasons);
        let repo_ok = check_pinned_repo(&self.pinned_repo, tool_name, args, &mut denial_reasons);
        let arg_within_policy = self.policy_level >= 1 && repo_ok;
        let ref_ok = check_base_ref(args, &mut denial_reasons);
        let focus_ok = check_focus_paths(args, &mut denial_reasons);
        let specs_ok = check_spec_arrays(args, &mut denial_reasons);
        let typed_value_valid = ref_ok && focus_ok && specs_ok;
        let endorsement_granted = arg_within_policy && typed_value_valid && !arg_confidential;

        if !endorsement_granted {
            self.denial_count = self.denial_count.saturating_add(1);
        }
        R3ArgumentConfinementDecision {
            permitted: endorsement_granted,
            policy_level: self.policy_level,
            arg_within_policy,
            arg_integrity_trusted: self.arg_integrity_trusted,
            arg_confidential,
            quarantined_parsed: true,
            typed_value_valid,
            endorsement_granted,
            reason: if endorsement_granted {
                format!(
                    "r3-admitted(policy_level={},tainted={},endorsed=true)",
                    self.policy_level, !self.arg_integrity_trusted
                )
            } else {
                denial_reasons.join("; ")
            },
        }
    }
}

fn check_confidentiality_fence(args: &Value, reasons: &mut Vec<String>) -> bool {
    let confidential = json_contains_confidential_path(args);
    if confidential {
        reasons.push(
            "R3 confidentiality fence: confidential secret/credential path forbidden on read-only sink"
                .to_owned(),
        );
    }
    confidential
}

fn check_pinned_repo(
    pinned_repo: &Path,
    tool_name: &str,
    args: &Value,
    reasons: &mut Vec<String>,
) -> bool {
    let Some(repo_arg) = args.get("repo").and_then(Value::as_str) else {
        return true;
    };
    let trimmed = repo_arg.trim();
    if trimmed.is_empty() {
        return true;
    }
    let requested = std::fs::canonicalize(Path::new(trimmed))
        .unwrap_or_else(|_| PathBuf::from(trimmed));
    if requested == pinned_repo {
        return true;
    }
    reasons.push(format!(
        "R3 repo-pin violation: tool `{tool_name}` requested repo `{trimmed}` outside pinned `{}`",
        pinned_repo.display()
    ));
    false
}

fn check_base_ref(args: &Value, reasons: &mut Vec<String>) -> bool {
    let Some(base_ref) = args.get("baseRef").and_then(Value::as_str) else {
        return true;
    };
    let trimmed = base_ref.trim();
    let unsafe_ref = trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace());
    if unsafe_ref {
        reasons.push(format!("R3 unsafe Git baseRef `{trimmed}` rejected"));
        return false;
    }
    true
}

fn check_focus_paths(args: &Value, reasons: &mut Vec<String>) -> bool {
    let Some(arr) = args.get("focusPaths").and_then(Value::as_array) else {
        return true;
    };
    let mut valid = true;
    for item in arr {
        match item.as_str() {
            Some(path) if is_safe_r3_rel_path(path) => {}
            Some(path) => {
                reasons.push(format!(
                    "R3 path traversal/absolute `focusPaths`=`{path}` rejected"
                ));
                valid = false;
            }
            None => {
                reasons.push("R3 non-string entry in `focusPaths` rejected".to_owned());
                valid = false;
            }
        }
    }
    valid
}

fn check_spec_arrays(args: &Value, reasons: &mut Vec<String>) -> bool {
    let mut valid = true;
    for spec_key in ["traceConformanceSpecs", "reproWitnessSpecs"] {
        let Some(arr) = args.get(spec_key).and_then(Value::as_array) else {
            continue;
        };
        for spec in arr {
            if !check_single_spec(spec, reasons) {
                valid = false;
            }
        }
    }
    valid
}

fn check_single_spec(spec: &Value, reasons: &mut Vec<String>) -> bool {
    let mut valid = true;
    for path_key in ["traceProbePath", "reproTestPath", "patchPath", "functionalTestPath"] {
        if let Some(path) = spec.get(path_key).and_then(Value::as_str)
            && !is_safe_r3_rel_path(path)
        {
            reasons.push(format!(
                "R3 path traversal/absolute `{path_key}`=`{path}` rejected"
            ));
            valid = false;
        }
    }
    if let Some(repls) = spec.get("patchReplacements").and_then(Value::as_array) {
        for item in repls {
            if let Some(path) = item.get("path").and_then(Value::as_str)
                && !is_safe_r3_rel_path(path)
            {
                reasons.push(format!(
                    "R3 path traversal/absolute `patchReplacements.path`=`{path}` rejected"
                ));
                valid = false;
            }
        }
    }
    for cmd_key in ["traceCommand", "reproCommand", "functionalCommand"] {
        if let Some(cmd_val) = spec.get(cmd_key)
            && cmd_contains_shell_metachar(cmd_val)
        {
            reasons.push(format!(
                "R3 shell metacharacter in `{cmd_key}` rejected before RPC"
            ));
            valid = false;
        }
    }
    valid
}

fn is_safe_r3_rel_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }
    !Path::new(trimmed).components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    })
}

fn cmd_contains_shell_metachar(val: &Value) -> bool {
    let bad = |s: &str| {
        s.chars().any(|c| {
            matches!(
                c,
                ';' | '|' | '&' | '$' | '`' | '>' | '<' | '\n' | '\r' | '\0'
            )
        })
    };
    match val {
        Value::String(s) => bad(s),
        Value::Array(arr) => arr.iter().any(|item| item.as_str().is_some_and(bad)),
        _ => false,
    }
}

fn json_contains_confidential_path(val: &Value) -> bool {
    const SENSITIVE_MARKERS: &[&str] = &[
        "/.ssh",
        "\\.ssh",
        "/.aws",
        "/.gnupg",
        "/etc/shadow",
        "/etc/passwd",
        "id_rsa",
        "id_ed25519",
        ".netrc",
        "credentials.json",
        "/.env",
        "\\.env",
    ];
    match val {
        Value::String(s) => {
            let lower = s.to_ascii_lowercase();
            SENSITIVE_MARKERS.iter().any(|m| lower.contains(m))
        }
        Value::Array(arr) => arr.iter().any(json_contains_confidential_path),
        Value::Object(map) => map.values().any(json_contains_confidential_path),
        _ => false,
    }
}
