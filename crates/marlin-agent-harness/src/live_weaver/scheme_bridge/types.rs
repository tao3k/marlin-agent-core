// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Projected data types shared across the headless Gerbil Scheme bridge.

use crate::live_weaver::governance::ProjectedHarnessGovernance;

/// One factual ground-truth checkpoint projected from Scheme POO `HarnessScenario.`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectedCheckpoint {
    pub label: String,
    pub any_of: Vec<String>,
}

/// One declarative agent evaluation scenario projected from `scheme/agent-testing/`.
///
/// Scenarios carry ONLY the user's natural-language `message` (zero coaching
/// system prompt) so tool selection and search convergence are driven strictly
/// by tool declarations and tool receipts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectedHarnessScenario {
    pub id: String,
    pub title: String,
    pub message: String,
    pub target_max_rounds: usize,
    pub max_rounds: usize,
    pub max_tool_calls: usize,
    pub require_workspace_search: bool,
    pub enable_reflection: bool,
    pub required_tiers: Vec<String>,
    pub governance: ProjectedHarnessGovernance,
    pub checkpoints: Vec<ProjectedCheckpoint>,
}

/// Declarative suite projected from Scheme `SearchEvalSuiteValue` (or composed POO suites).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectedHarnessSuite {
    pub suite_id: String,
    pub scenarios: Vec<ProjectedHarnessScenario>,
}

/// Cryptographic Bi-Temporal Causality verdict produced by Scheme
/// `:marlin-agent-core/policy/governance#evaluate-temporal-causal-governance`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TemporalCausalityVerdict {
    pub admitted: bool,
    pub temporal_status: String,
    pub replay_status: String,
    pub causal_event_count: usize,
    pub forbidden_hits: Vec<String>,
    pub proof_digest: String,
}
