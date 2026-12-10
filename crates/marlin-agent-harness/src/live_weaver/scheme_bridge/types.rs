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

/// Verified evidence fact submitted into Scheme `OrgContextSession.`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrgContextEvidenceFact {
    pub evidence_id: String,
    pub payload: String,
    pub origin_tier: String,
}

/// Single-pass Stage 13 ASCENT `ObligationGraph × DisclosureGraph` Two-Zone
/// Turn Packet + ISO GQL + Bi-Temporal Causal Cone projection returned by
/// `:marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-solve-org-context-vector-abi`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OrgContextSessionProjection {
    pub entry_doc_digest: String,
    pub frontier_mode: String,
    pub governance_healthy: bool,
    pub discharged_obligation_ids: Vec<String>,
    pub unsatisfied_obligation_ids: Vec<String>,
    pub blocked_obligation_ids: Vec<String>,
    pub triggered_facets: Vec<String>,
    pub triggered_facet_instructions: Vec<(String, String)>,
    pub max_disclosure_depth: usize,
    pub rendered_progressive_org: String,
    pub action_authorized: bool,
    pub projected_writeback_org: String,
    pub zone1_prefix_digest: String,
    pub zone1_prefix_text: String,
    pub zone2_frontier_text: String,
    pub omission_summaries: Vec<String>,
    pub compression_ratio_pct: usize,
    pub budget_shed_count: usize,
    pub gql_query_text: String,
    pub gql_ready_slice_ids: Vec<String>,
    pub org_graph_nodes: usize,
    pub org_graph_edges: usize,
    pub bitemporal_cone_digest: String,
    pub bitemporal_cone_dirty: bool,
    pub bitemporal_cone_uncertain: bool,
    pub bitemporal_root_invalidated_ids: Vec<String>,
    pub bitemporal_cascade_invalidated_ids: Vec<String>,
    pub contract_advisories: Vec<String>,
}
