// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed Scheme-to-Rust decoders for harness suites and bi-temporal causality verdicts.

use gerbil_scheme::{
    CollectionKind, IdentifierBuffer, IdentifierKind, ObjectKind, RootedSchemeObject, SchemeScalar,
};

use super::types::{
    OrgContextSessionProjection, ProjectedCheckpoint, ProjectedHarnessScenario,
    ProjectedHarnessSuite, TemporalCausalityVerdict,
};
use crate::live_weaver::governance::{ProjectedCedarPolicySpec, ProjectedHarnessGovernance};

pub(super) fn decode_sym(val: RootedSchemeObject<'_>) -> Result<String, String> {
    if val.as_ref().kind().map_err(|e| e.to_string())? != ObjectKind::Symbol {
        return Err("expected Scheme symbol".to_owned());
    }
    let mut buf = IdentifierBuffer::default();
    val.as_ref()
        .copy_identifier_names(&mut buf)
        .map_err(|e| e.to_string())?;
    let Some((IdentifierKind::Symbol, name)) = buf.get(0) else {
        return Err("invalid Scheme symbol".to_owned());
    };
    Ok(name.to_owned())
}

pub(super) fn decode_str(val: RootedSchemeObject<'_>) -> Result<String, String> {
    val.into_string()
        .map_err(|e| e.to_string())?
        .to_string()
        .into_result()
        .map_err(|e| e.to_string())
}

pub(super) fn decode_bool(val: RootedSchemeObject<'_>) -> Result<bool, String> {
    match val.as_ref().scalar().map_err(|e| e.to_string())? {
        SchemeScalar::Boolean(b) => Ok(b),
        _ => Err("expected Scheme boolean".to_owned()),
    }
}

pub(super) fn decode_usize(val: RootedSchemeObject<'_>) -> Result<usize, String> {
    match val.as_ref().scalar().map_err(|e| e.to_string())? {
        SchemeScalar::Fixnum(n) if n >= 0 => {
            usize::try_from(n).map_err(|_| "fixnum overflow".to_owned())
        }
        _ => Err("expected non-negative fixnum".to_owned()),
    }
}

pub(super) fn decode_sym_vec(val: RootedSchemeObject<'_>) -> Result<Vec<String>, String> {
    let vec = val
        .into_collection(CollectionKind::Vector)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(vec.len());
    for i in 0..vec.len() {
        out.push(decode_sym(vec.element(i).map_err(|e| e.to_string())?)?);
    }
    Ok(out)
}

pub(super) fn decode_str_vec(val: RootedSchemeObject<'_>) -> Result<Vec<String>, String> {
    let vec = val
        .into_collection(CollectionKind::Vector)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(vec.len());
    for i in 0..vec.len() {
        out.push(decode_str(vec.element(i).map_err(|e| e.to_string())?)?);
    }
    Ok(out)
}

pub(super) fn decode_harness_suite(val: RootedSchemeObject<'_>) -> Result<ProjectedHarnessSuite, String> {
    let root = val
        .into_collection(CollectionKind::Vector)
        .map_err(|e| e.to_string())?;
    if root.len() == 2
        && decode_sym(root.element(0).map_err(|e| e.to_string())?)? == "testing-error"
    {
        return Err(decode_str(root.element(1).map_err(|e| e.to_string())?)?);
    }
    if root.len() != 3
        || decode_sym(root.element(0).map_err(|e| e.to_string())?)? != "testing-suite"
    {
        return Err("expected #(testing-suite id scenarios)".to_owned());
    }
    let suite_id = decode_sym(root.element(1).map_err(|e| e.to_string())?)?;
    let raw_scenarios = root
        .element(2)
        .map_err(|e| e.to_string())?
        .into_collection(CollectionKind::Vector)
        .map_err(|e| e.to_string())?;

    let mut scenarios = Vec::with_capacity(raw_scenarios.len());
    for i in 0..raw_scenarios.len() {
        let s = raw_scenarios
            .element(i)
            .map_err(|e| e.to_string())?
            .into_collection(CollectionKind::Vector)
            .map_err(|e| e.to_string())?;
        if s.len() != 11 {
            return Err(format!("expected 11-slot scenario vector, got {}", s.len()));
        }
        let gov_raw = s
            .element(7)
            .map_err(|e| e.to_string())?
            .into_collection(CollectionKind::Vector)
            .map_err(|e| e.to_string())?;
        if gov_raw.len() != 8 {
            return Err(format!(
                "expected 8-slot governance vector, got {}",
                gov_raw.len()
            ));
        }
        let cedar_raw = gov_raw
            .element(6)
            .map_err(|e| e.to_string())?
            .into_collection(CollectionKind::Vector)
            .map_err(|e| e.to_string())?;
        let mut cedar_policies = Vec::with_capacity(cedar_raw.len());
        for c_idx in 0..cedar_raw.len() {
            let entry = cedar_raw
                .element(c_idx)
                .map_err(|e| e.to_string())?
                .into_collection(CollectionKind::Vector)
                .map_err(|e| e.to_string())?;
            if entry.len() != 2 {
                return Err("expected 2-slot Cedar policy entry".to_owned());
            }
            cedar_policies.push(ProjectedCedarPolicySpec {
                policy_id: decode_sym(entry.element(0).map_err(|e| e.to_string())?)?,
                source: decode_str(entry.element(1).map_err(|e| e.to_string())?)?,
            });
        }
        let governance = ProjectedHarnessGovernance {
            policy_id: decode_sym(gov_raw.element(0).map_err(|e| e.to_string())?)?,
            write_allowed: decode_bool(gov_raw.element(1).map_err(|e| e.to_string())?)?,
            allowed_capabilities: decode_sym_vec(gov_raw.element(2).map_err(|e| e.to_string())?)?,
            denied_capabilities: decode_sym_vec(gov_raw.element(3).map_err(|e| e.to_string())?)?,
            allowed_tools: decode_sym_vec(gov_raw.element(4).map_err(|e| e.to_string())?)?,
            denied_tools: decode_sym_vec(gov_raw.element(5).map_err(|e| e.to_string())?)?,
            cedar_policies,
            denial_message: decode_str(gov_raw.element(7).map_err(|e| e.to_string())?)?,
        };

        let cps_raw = s
            .element(8)
            .map_err(|e| e.to_string())?
            .into_collection(CollectionKind::Vector)
            .map_err(|e| e.to_string())?;
        let mut checkpoints = Vec::with_capacity(cps_raw.len());
        for cp_idx in 0..cps_raw.len() {
            let entry = cps_raw
                .element(cp_idx)
                .map_err(|e| e.to_string())?
                .into_collection(CollectionKind::Vector)
                .map_err(|e| e.to_string())?;
            if entry.len() != 2 {
                return Err("expected 2-slot checkpoint entry".to_owned());
            }
            checkpoints.push(ProjectedCheckpoint {
                label: decode_str(entry.element(0).map_err(|e| e.to_string())?)?,
                any_of: decode_str_vec(entry.element(1).map_err(|e| e.to_string())?)?,
            });
        }

        scenarios.push(ProjectedHarnessScenario {
            id: decode_sym(s.element(0).map_err(|e| e.to_string())?)?,
            title: decode_str(s.element(1).map_err(|e| e.to_string())?)?,
            message: decode_str(s.element(2).map_err(|e| e.to_string())?)?,
            target_max_rounds: decode_usize(s.element(3).map_err(|e| e.to_string())?)?,
            max_rounds: decode_usize(s.element(4).map_err(|e| e.to_string())?)?,
            max_tool_calls: decode_usize(s.element(5).map_err(|e| e.to_string())?)?,
            require_workspace_search: decode_bool(s.element(6).map_err(|e| e.to_string())?)?,
            enable_reflection: decode_bool(s.element(9).map_err(|e| e.to_string())?)?,
            required_tiers: decode_sym_vec(s.element(10).map_err(|e| e.to_string())?)?,
            governance,
            checkpoints,
        });
    }

    Ok(ProjectedHarnessSuite {
        suite_id,
        scenarios,
    })
}

pub(super) fn decode_trajectory_verdict(
    val: RootedSchemeObject<'_>,
) -> Result<TemporalCausalityVerdict, String> {
    let vec = val
        .into_collection(CollectionKind::Vector)
        .map_err(|e| e.to_string())?;
    if vec.len() == 2 && decode_sym(vec.element(0).map_err(|e| e.to_string())?)? == "testing-error"
    {
        return Err(decode_str(vec.element(1).map_err(|e| e.to_string())?)?);
    }
    if vec.len() != 7
        || decode_sym(vec.element(0).map_err(|e| e.to_string())?)? != "trajectory-verdict"
    {
        return Err("expected 7-slot #(trajectory-verdict ...)".to_owned());
    }
    Ok(TemporalCausalityVerdict {
        admitted: decode_bool(vec.element(1).map_err(|e| e.to_string())?)?,
        temporal_status: decode_sym(vec.element(2).map_err(|e| e.to_string())?)?,
        replay_status: decode_sym(vec.element(3).map_err(|e| e.to_string())?)?,
        causal_event_count: decode_usize(vec.element(4).map_err(|e| e.to_string())?)?,
        forbidden_hits: decode_sym_vec(vec.element(5).map_err(|e| e.to_string())?)?,
        proof_digest: decode_str(vec.element(6).map_err(|e| e.to_string())?)?,
    })
}

pub(super) fn decode_org_context_session(
    val: RootedSchemeObject<'_>,
) -> Result<OrgContextSessionProjection, String> {
    let vec = val
        .into_collection(CollectionKind::Vector)
        .map_err(|e| e.to_string())?;
    if vec.len() != 24 && vec.len() != 25 {
        return Err(format!(
            "expected 24- or 25-slot Stage 13/16 OrgContextSession vector, got {}",
            vec.len()
        ));
    }
    let _abi_ver = decode_usize(vec.element(0).map_err(|e| e.to_string())?)?;
    let ok = decode_bool(vec.element(1).map_err(|e| e.to_string())?)?;
    let rendered_or_err = decode_str(vec.element(11).map_err(|e| e.to_string())?)?;
    if !ok {
        return Err(format!("Scheme OrgContextSession rejected document: {rendered_or_err}"));
    }
    let action_authorized = decode_bool(vec.element(12).map_err(|e| e.to_string())?)?;
    if action_authorized {
        return Err("Scheme OrgContextSession violated read-only invariant (action_authorized=true)".to_owned());
    }
    let raw_instrs = vec
        .element(9)
        .map_err(|e| e.to_string())?
        .into_collection(CollectionKind::Vector)
        .map_err(|e| e.to_string())?;
    let mut triggered_facet_instructions = Vec::with_capacity(raw_instrs.len());
    for i in 0..raw_instrs.len() {
        let pair = raw_instrs
            .element(i)
            .map_err(|e| e.to_string())?
            .into_collection(CollectionKind::Vector)
            .map_err(|e| e.to_string())?;
        if pair.len() != 2 {
            return Err("expected 2-slot #(facet-id instruction) pair".to_owned());
        }
        triggered_facet_instructions.push((
            decode_str(pair.element(0).map_err(|e| e.to_string())?)?,
            decode_str(pair.element(1).map_err(|e| e.to_string())?)?,
        ));
    }
    let stats_vec = vec
        .element(22)
        .map_err(|e| e.to_string())?
        .into_collection(CollectionKind::Vector)
        .map_err(|e| e.to_string())?;
    if stats_vec.len() != 2 {
        return Err("expected 2-slot #(node-count edge-count) Org graph stats".to_owned());
    }
    let cone_vec = vec
        .element(23)
        .map_err(|e| e.to_string())?
        .into_collection(CollectionKind::Vector)
        .map_err(|e| e.to_string())?;
    if cone_vec.len() != 3 {
        return Err("expected 3-slot #(cone-digest dirty? uncertain?) bitemporal cone".to_owned());
    }
    let (root_inv, cascade_inv, advisories) = if vec.len() == 25 {
        let s16 = vec
            .element(24)
            .map_err(|e| e.to_string())?
            .into_collection(CollectionKind::Vector)
            .map_err(|e| e.to_string())?;
        if s16.len() != 3 {
            return Err("expected 3-slot #(root-inv cascade-inv advisories) Stage 16 vector".to_owned());
        }
        (
            decode_str_vec(s16.element(0).map_err(|e| e.to_string())?)?,
            decode_str_vec(s16.element(1).map_err(|e| e.to_string())?)?,
            decode_str_vec(s16.element(2).map_err(|e| e.to_string())?)?,
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };
    Ok(OrgContextSessionProjection {
        entry_doc_digest: decode_str(vec.element(2).map_err(|e| e.to_string())?)?,
        frontier_mode: decode_sym(vec.element(3).map_err(|e| e.to_string())?)?,
        governance_healthy: decode_bool(vec.element(4).map_err(|e| e.to_string())?)?,
        discharged_obligation_ids: decode_str_vec(vec.element(5).map_err(|e| e.to_string())?)?,
        unsatisfied_obligation_ids: decode_str_vec(vec.element(6).map_err(|e| e.to_string())?)?,
        blocked_obligation_ids: decode_str_vec(vec.element(7).map_err(|e| e.to_string())?)?,
        triggered_facets: decode_str_vec(vec.element(8).map_err(|e| e.to_string())?)?,
        triggered_facet_instructions,
        max_disclosure_depth: decode_usize(vec.element(10).map_err(|e| e.to_string())?)?,
        rendered_progressive_org: rendered_or_err,
        action_authorized,
        projected_writeback_org: decode_str(vec.element(13).map_err(|e| e.to_string())?)?,
        zone1_prefix_digest: decode_str(vec.element(14).map_err(|e| e.to_string())?)?,
        zone1_prefix_text: decode_str(vec.element(15).map_err(|e| e.to_string())?)?,
        zone2_frontier_text: decode_str(vec.element(16).map_err(|e| e.to_string())?)?,
        omission_summaries: decode_str_vec(vec.element(17).map_err(|e| e.to_string())?)?,
        compression_ratio_pct: decode_usize(vec.element(18).map_err(|e| e.to_string())?)?,
        budget_shed_count: decode_usize(vec.element(19).map_err(|e| e.to_string())?)?,
        gql_query_text: decode_str(vec.element(20).map_err(|e| e.to_string())?)?,
        gql_ready_slice_ids: decode_str_vec(vec.element(21).map_err(|e| e.to_string())?)?,
        org_graph_nodes: decode_usize(stats_vec.element(0).map_err(|e| e.to_string())?)?,
        org_graph_edges: decode_usize(stats_vec.element(1).map_err(|e| e.to_string())?)?,
        bitemporal_cone_digest: decode_str(cone_vec.element(0).map_err(|e| e.to_string())?)?,
        bitemporal_cone_dirty: decode_bool(cone_vec.element(1).map_err(|e| e.to_string())?)?,
        bitemporal_cone_uncertain: decode_bool(cone_vec.element(2).map_err(|e| e.to_string())?)?,
        bitemporal_root_invalidated_ids: root_inv,
        bitemporal_cascade_invalidated_ids: cascade_inv,
        contract_advisories: advisories,
    })
}
