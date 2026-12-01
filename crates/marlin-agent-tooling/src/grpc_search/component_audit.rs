// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Dependency-graph connected-component partitioning and per-request telemetry
//! contracts for bounded parallel Frontier audits.
//!
//! Eliminates monolithic `O(N^2)` cloud reasoning-tail latency by partitioning
//! drifted/target modules strictly along Marlin Open EDB dependency edges into
//! minimal self-contained connected components (keeping multi-hop chains such as
//! 3-hop `mod-18 -> mod-34 -> mod-10` intact inside one component while isolating
//! independent defect chains and clean red-herring decoys).
//!
//! Designed strictly fail-closed with zero `.unwrap_or*`, `.unwrap(`, or
//! `.expect(` calls. Explicit boundary: component partitioning preserves recall
//! for all defects whose causal edges exist in the supplied EDB graph; hidden
//! runtime couplings absent from the EDB require periodic global fallback.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::consult_pipeline::FrontierConsultReply;
use super::frontier_adapter::FrontierUsageTelemetry;
use super::grounding_gate::RawEvidenceSpan;
use super::kontinuum_bridge::{ClaimKind, FrontierWritebackResponse, KontinuumBridgeError};
use super::peer_coordinator::{EpochCompactResponse, EpochRenderContextResponse};

/// Directed structural dependency edge projected from Marlin's Open EDB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleDependencyEdge {
    pub from_module: String,
    pub relation: String,
    pub to_module: String,
}

impl ModuleDependencyEdge {
    pub fn try_new(
        from_module: impl Into<String>,
        relation: impl Into<String>,
        to_module: impl Into<String>,
    ) -> Result<Self, KontinuumBridgeError> {
        let from_module = from_module.into();
        let relation = relation.into();
        let to_module = to_module.into();
        if from_module.trim().is_empty()
            || relation.trim().is_empty()
            || to_module.trim().is_empty()
        {
            return Err(KontinuumBridgeError::Protocol(
                "ModuleDependencyEdge fields must all be non-empty".to_owned(),
            ));
        }
        Ok(Self {
            from_module,
            relation,
            to_module,
        })
    }
}

/// Deterministic connected component of modules audited together as one bounded
/// parallel Frontier work unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditComponent {
    pub component_id: String,
    pub module_ids: Vec<String>,
}

/// Partitions `target_modules` into deterministic weak connected components
/// induced by `edges` (zero hardcoded component counts or sizes).
///
/// Fails closed if `target_modules` is empty, contains blank module IDs, or any
/// edge has blank fields.
pub fn partition_modules_by_dependency_edges(
    target_modules: &[&str],
    edges: &[ModuleDependencyEdge],
) -> Result<Vec<AuditComponent>, KontinuumBridgeError> {
    if target_modules.is_empty() {
        return Err(KontinuumBridgeError::Protocol(
            "partition_modules_by_dependency_edges requires at least one target module".to_owned(),
        ));
    }
    let mut nodes: BTreeSet<&str> = BTreeSet::new();
    for &raw in target_modules {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "target_modules must not contain empty entries".to_owned(),
            ));
        }
        nodes.insert(trimmed);
    }

    let mut adj: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for &n in &nodes {
        adj.insert(n, BTreeSet::new());
    }
    for edge in edges {
        let a = edge.from_module.trim();
        let b = edge.to_module.trim();
        if a.is_empty() || b.is_empty() || edge.relation.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "ModuleDependencyEdge fields must all be non-empty".to_owned(),
            ));
        }
        if nodes.contains(a) && nodes.contains(b) {
            if let Some(na) = adj.get_mut(a) {
                na.insert(b);
            }
            if let Some(nb) = adj.get_mut(b) {
                nb.insert(a);
            }
        }
    }

    let mut visited: BTreeSet<&str> = BTreeSet::new();
    let mut components: Vec<AuditComponent> = Vec::new();

    for &start in &nodes {
        if visited.contains(start) {
            continue;
        }
        let mut queue: VecDeque<&str> = VecDeque::new();
        let mut members: BTreeSet<String> = BTreeSet::new();
        visited.insert(start);
        queue.push_back(start);
        while let Some(cur) = queue.pop_front() {
            members.insert(cur.to_owned());
            if let Some(neighbors) = adj.get(cur) {
                for &nxt in neighbors {
                    if visited.insert(nxt) {
                        queue.push_back(nxt);
                    }
                }
            }
        }
        let module_ids: Vec<String> = members.into_iter().collect();
        let comp_idx = components.len().saturating_add(1);
        let first_mod = match module_ids.first() {
            Some(m) => m.as_str(),
            None => {
                return Err(KontinuumBridgeError::Protocol(
                    "empty connected component encountered".to_owned(),
                ));
            }
        };
        components.push(AuditComponent {
            component_id: format!("comp-{comp_idx:02}-{first_mod}"),
            module_ids,
        });
    }

    Ok(components)
}

/// Request payload for executing a bounded, parallel, EDB-component-partitioned
/// Frontier audit via [`super::GroundedConsultationExecutor::execute_component_partitioned_audit`].
#[derive(Clone, Debug)]
pub struct PartitionedAuditRequest<'a> {
    pub consult_epoch: u64,
    pub finding_id_prefix: &'a str,
    pub claim_kind: &'a ClaimKind,
    pub system_prompt: &'a str,
    pub component_question: &'a str,
    pub target_modules: &'a [&'a str],
    pub dependency_edges: &'a [ModuleDependencyEdge],
    pub raw_catalog: &'a [RawEvidenceSpan],
    /// Explicit interactive wall-clock SLA ceiling in milliseconds (must be > 0).
    pub max_parallel_wall_sla_ms: u64,
}

/// Directly measured per-request execution record for one component audit call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentAuditCallRecord {
    pub component_id: String,
    pub module_ids: Vec<String>,
    pub request_wall_ms: u64,
    pub usage: FrontierUsageTelemetry,
    pub reply: FrontierConsultReply,
    pub writeback: FrontierWritebackResponse,
}

/// Aggregated outcome and explicit per-request latency telemetry for a parallel
/// EDB-component-partitioned Frontier audit.
#[derive(Clone, Debug, PartialEq)]
pub struct PartitionedAuditOutcome {
    pub components: Vec<ComponentAuditCallRecord>,
    pub total_parallel_wall_ms: u64,
    pub sum_component_wall_ms: u64,
    pub max_component_wall_ms: u64,
    pub parallel_speedup_ratio: f64,
    pub within_wall_sla: bool,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
}

/// Outcome of an `R*`-governed prefix-stable delta-tail append vs full backbone
/// compaction via [`super::GroundedConsultationExecutor::apply_delta_tail_or_compact`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeltaTailUpdateOutcome {
    /// Pending delta count stayed below `R*`: appended ONLY the scoped delta tail
    /// onto immutable `frozen_l0_l1`, preserving 100% COW KV prefix identity.
    AppendedDeltaTail {
        optimal_period: u32,
        rendered: EpochRenderContextResponse,
    },
    /// Pending delta count reached `R*`: compacted frozen backbone and advanced
    /// authoritative epoch counter.
    CompactedBackbone {
        optimal_period: u32,
        compacted: EpochCompactResponse,
        rendered: EpochRenderContextResponse,
    },
}

/// Builds a deterministic per-component prompt carrying ONLY immutable verbatim
/// raw spans for the component's modules. Fails closed on empty inputs.
pub fn render_component_audit_prompt(
    component: &AuditComponent,
    spans: &[RawEvidenceSpan],
    component_question: &str,
) -> Result<String, KontinuumBridgeError> {
    if spans.is_empty() {
        return Err(KontinuumBridgeError::Protocol(format!(
            "component '{}' requires at least one RawEvidenceSpan",
            component.component_id
        )));
    }
    if component_question.trim().is_empty() {
        return Err(KontinuumBridgeError::Protocol(
            "component_question must be non-empty".to_owned(),
        ));
    }
    let mut out = format!(
        "COMPONENT_ID: {}\nCOMPONENT_MODULES: {}\nAUTHORITATIVE_RAW_EVIDENCE_SPANS:\n",
        component.component_id,
        component.module_ids.join(", ")
    );
    for span in spans {
        out.push_str("--- MODULE: ");
        out.push_str(&span.module_id);
        out.push_str(" (SOURCE: ");
        out.push_str(&span.source_path);
        out.push_str(") ---\n");
        out.push_str(span.verbatim_text.trim());
        out.push('\n');
    }
    out.push_str("AUDIT_TASK: ");
    out.push_str(component_question.trim());
    Ok(out)
}
