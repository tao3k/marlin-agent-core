// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thread-affine Gerbil Scheme VM projection operations for tooling, causality,
//! `agentic-ai-lab` GraphEngine, GitOps working-copy selection, and `nono` context.

use gerbil_scheme::{
    CollectionKind, GerbilRuntime, IdentifierKind, ObjectKind, RootedSchemeObject, SchemeScalar,
};
use marlin_agent_gitops::working_copy::WorkingCopyIsolationProvider;
use marlin_agent_graph::{
    GovernedContextCapsule, MarlinDispatchEnvelope, MarlinExecutionReceipt,
    ReceiptReconciliationDecision, TaskActorCursor,
};
use marlin_agent_runtime::ModelToolDeclaration;
use marlin_agent_tooling::decode_tooling;
use marlin_gerbil_scheme::{
    GraphEngineDispatchProjection, GraphEngineGovernedContextProjection,
    decode_graph_engine_dispatch_vector, decode_graph_engine_governed_context_vector,
    decode_graph_engine_reconcile_vector, encode_graph_engine_dispatch_request,
    encode_graph_engine_governed_context_request, encode_graph_engine_reconcile_request,
};

use super::decode::{
    decode_harness_suite, decode_org_context_session, decode_sym, decode_trajectory_verdict,
};
use super::types::{
    OrgContextEvidenceFact, OrgContextSessionProjection, ProjectedHarnessSuite,
    TemporalCausalityVerdict,
};
use crate::live_weaver::runner::TrajectoryEvent;

pub(super) fn project_tooling_on_vm<'a>(
    rt: &'a GerbilRuntime,
    scheme_dir: &str,
    slot: &mut Option<(String, RootedSchemeObject<'a>)>,
) -> Result<Vec<ModelToolDeclaration>, String> {
    let proc = resolve_cached_export(
        rt,
        scheme_dir,
        ":marlin-agent-core/c-abi/tooling",
        "marlin-tooling-project",
        slot,
    )?;
    let void_input = rt
        .void_object()
        .map_err(|e| format!("void object failed: {e}"))?;
    let projected = rt
        .call_rooted(proc, &void_input)
        .map_err(|e| format!("call marlin-tooling-project failed: {e}"))?;
    decode_tooling(projected).map_err(|e| e.to_string())
}

pub(super) fn project_harness_suite_on_vm<'a>(
    rt: &'a GerbilRuntime,
    scheme_dir: &str,
    suite_selector: Option<&str>,
    slot: &mut Option<(String, RootedSchemeObject<'a>)>,
) -> Result<ProjectedHarnessSuite, String> {
    let proc = resolve_cached_export(
        rt,
        scheme_dir,
        ":marlin-agent-core/c-abi/agent-testing",
        "marlin-agent-testing-project-suite",
        slot,
    )?;
    let selector_input = match suite_selector {
        Some(name) if !name.trim().is_empty() => rt
            .intern_identifier(IdentifierKind::Symbol, name.trim())
            .map_err(|e| format!("intern suite selector `{name}` failed: {e}"))?,
        _ => rt
            .void_object()
            .map_err(|e| format!("void object failed: {e}"))?,
    };
    let projected = rt
        .call_rooted(proc, &selector_input)
        .map_err(|e| format!("call marlin-agent-testing-project-suite failed: {e}"))?;
    decode_harness_suite(projected)
}

pub(super) fn analyze_trajectory_on_vm<'a>(
    rt: &'a GerbilRuntime,
    scheme_dir: &str,
    scenario_id: &str,
    write_allowed: bool,
    events: &[TrajectoryEvent],
    slot: &mut Option<(String, RootedSchemeObject<'a>)>,
) -> Result<TemporalCausalityVerdict, String> {
    let proc = resolve_cached_export(
        rt,
        scheme_dir,
        ":marlin-agent-core/c-abi/agent-testing",
        "marlin-agent-testing-verify-trajectory",
        slot,
    )?;

    let tag = rt
        .intern_identifier(IdentifierKind::Symbol, "trajectory-request")
        .map_err(|e| e.to_string())?;
    let scenario_obj = rt
        .string_from_utf8(scenario_id)
        .map_err(|e| e.to_string())?
        .into_object();
    let write_obj = rt
        .scalar_object(SchemeScalar::Boolean(write_allowed))
        .map_err(|e| e.to_string())?;

    let mut encoded_events = Vec::with_capacity(events.len());
    for ev in events {
        let ev_id = rt
            .string_from_utf8(&ev.event_id)
            .map_err(|e| e.to_string())?
            .into_object();
        let rt_sym = rt
            .intern_identifier(IdentifierKind::Symbol, ev.runtime_symbol())
            .map_err(|e| e.to_string())?;
        let pos = rt
            .scalar_object(SchemeScalar::Fixnum(
                isize::try_from(ev.logical_pos).unwrap_or(isize::MAX),
            ))
            .map_err(|e| e.to_string())?;
        let mut parent_objs = Vec::with_capacity(ev.parent_ids.len());
        for parent in &ev.parent_ids {
            parent_objs.push(
                rt.string_from_utf8(parent)
                    .map_err(|e| e.to_string())?
                    .into_object(),
            );
        }
        let parent_refs: Vec<&RootedSchemeObject<'_>> = parent_objs.iter().collect();
        let parents_vec = rt
            .collection_from_objects(CollectionKind::Vector, &parent_refs)
            .map_err(|e| e.to_string())?
            .into_object();
        let valid_pos = rt
            .scalar_object(SchemeScalar::Fixnum(
                isize::try_from(ev.valid_pos).unwrap_or(isize::MAX),
            ))
            .map_err(|e| e.to_string())?;
        let know_pos = rt
            .scalar_object(SchemeScalar::Fixnum(
                isize::try_from(ev.knowledge_pos).unwrap_or(isize::MAX),
            ))
            .map_err(|e| e.to_string())?;
        let row = rt
            .collection_from_objects(
                CollectionKind::Vector,
                &[&ev_id, &rt_sym, &pos, &parents_vec, &valid_pos, &know_pos],
            )
            .map_err(|e| e.to_string())?
            .into_object();
        encoded_events.push(row);
    }

    let event_refs: Vec<&RootedSchemeObject<'_>> = encoded_events.iter().collect();
    let events_vec = rt
        .collection_from_objects(CollectionKind::Vector, &event_refs)
        .map_err(|e| e.to_string())?
        .into_object();
    let req_vec = rt
        .collection_from_objects(
            CollectionKind::Vector,
            &[&tag, &scenario_obj, &write_obj, &events_vec],
        )
        .map_err(|e| e.to_string())?
        .into_object();

    let raw = rt
        .call_rooted(proc, &req_vec)
        .map_err(|e| format!("call marlin-agent-harness-analyze-trajectory failed: {e}"))?;
    decode_trajectory_verdict(raw)
}

pub(super) fn project_graph_engine_dispatch_on_vm<'a>(
    rt: &'a GerbilRuntime,
    scheme_dir: &str,
    envelope: &MarlinDispatchEnvelope,
    slot: &mut Option<(String, RootedSchemeObject<'a>)>,
) -> Result<GraphEngineDispatchProjection, String> {
    let proc = resolve_cached_export(
        rt,
        scheme_dir,
        ":marlin-agent-core/c-abi/graph-engine",
        "marlin-graph-engine-dispatch-vector",
        slot,
    )?;
    let input = encode_graph_engine_dispatch_request(rt, envelope).map_err(|e| e.to_string())?;
    let raw = rt
        .call_rooted(proc, &input)
        .map_err(|e| format!("call marlin-graph-engine-dispatch-vector failed: {e}"))?;
    decode_graph_engine_dispatch_vector(raw).map_err(|e| e.to_string())
}

pub(super) fn reconcile_graph_engine_receipt_on_vm<'a>(
    rt: &'a GerbilRuntime,
    scheme_dir: &str,
    cursor: &TaskActorCursor,
    receipt: &MarlinExecutionReceipt,
    slot: &mut Option<(String, RootedSchemeObject<'a>)>,
) -> Result<ReceiptReconciliationDecision, String> {
    let proc = resolve_cached_export(
        rt,
        scheme_dir,
        ":marlin-agent-core/c-abi/graph-engine",
        "marlin-graph-engine-reconcile-receipt-vector-abi",
        slot,
    )?;
    let input =
        encode_graph_engine_reconcile_request(rt, cursor, receipt).map_err(|e| e.to_string())?;
    let raw = rt
        .call_rooted(proc, &input)
        .map_err(|e| format!("call marlin-graph-engine-reconcile-receipt-vector-abi failed: {e}"))?;
    decode_graph_engine_reconcile_vector(raw).map_err(|e| e.to_string())
}

pub(super) fn project_governed_context_on_vm<'a>(
    rt: &'a GerbilRuntime,
    scheme_dir: &str,
    capsule: &GovernedContextCapsule,
    slot: &mut Option<(String, RootedSchemeObject<'a>)>,
) -> Result<GraphEngineGovernedContextProjection, String> {
    let proc = resolve_cached_export(
        rt,
        scheme_dir,
        ":marlin-agent-core/c-abi/graph-engine",
        "marlin-graph-engine-governed-context-vector-abi",
        slot,
    )?;
    let input =
        encode_graph_engine_governed_context_request(rt, capsule).map_err(|e| e.to_string())?;
    let raw = rt
        .call_rooted(proc, &input)
        .map_err(|e| format!("call marlin-graph-engine-governed-context-vector-abi failed: {e}"))?;
    decode_graph_engine_governed_context_vector(raw).map_err(|e| e.to_string())
}

pub(super) fn select_working_copy_provider_on_vm<'a>(
    rt: &'a GerbilRuntime,
    scheme_dir: &str,
    git_worktree_available: bool,
    worktrunk_available: bool,
    prefer_worktrunk: bool,
    slot: &mut Option<(String, RootedSchemeObject<'a>)>,
) -> Result<Option<WorkingCopyIsolationProvider>, String> {
    let proc = resolve_cached_export(
        rt,
        scheme_dir,
        ":marlin-agent-core/gitops/bridge",
        "select-working-copy-provider",
        slot,
    )?;
    let git = rt
        .scalar_object(SchemeScalar::Boolean(git_worktree_available))
        .map_err(|e| e.to_string())?;
    let worktrunk = rt
        .scalar_object(SchemeScalar::Boolean(worktrunk_available))
        .map_err(|e| e.to_string())?;
    let prefer = rt
        .scalar_object(SchemeScalar::Boolean(prefer_worktrunk))
        .map_err(|e| e.to_string())?;
    let req = rt
        .collection_from_objects(CollectionKind::Vector, &[&git, &worktrunk, &prefer])
        .map_err(|e| e.to_string())?
        .into_object();
    let raw = rt
        .call_rooted(proc, &req)
        .map_err(|e| format!("call select-working-copy-provider failed: {e}"))?;
    match raw.as_ref().kind().map_err(|e| e.to_string())? {
        ObjectKind::Boolean => match raw.as_ref().scalar().map_err(|e| e.to_string())? {
            SchemeScalar::Boolean(false) => Ok(None),
            _ => Err("select-working-copy-provider returned unexpected boolean #t".to_owned()),
        },
        ObjectKind::Symbol => match decode_sym(raw)?.as_str() {
            "git-worktree" if git_worktree_available => {
                Ok(Some(WorkingCopyIsolationProvider::GitWorktree))
            }
            "worktrunk" if worktrunk_available => {
                Ok(Some(WorkingCopyIsolationProvider::Worktrunk))
            }
            other => Err(format!(
                "select-working-copy-provider returned unavailable or invalid provider `{other}`"
            )),
        },
        other => Err(format!(
            "select-working-copy-provider returned unexpected object kind {other:?}"
        )),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn solve_org_context_on_vm<'a>(
    rt: &'a GerbilRuntime,
    scheme_dir: &str,
    entry_path: &str,
    entry_org_text: &str,
    evidence: &[OrgContextEvidenceFact],
    focus_ids: &[String],
    case_signals: &[String],
    cut: usize,
    slot: &mut Option<(String, RootedSchemeObject<'a>)>,
) -> Result<OrgContextSessionProjection, String> {
    let proc = resolve_cached_export(
        rt,
        scheme_dir,
        ":marlin-agent-core/c-abi/graph-engine",
        "marlin-graph-engine-solve-org-context-vector-abi",
        slot,
    )?;
    let path_obj = rt.string_from_utf8(entry_path).map_err(|e| e.to_string())?.into_object();
    let text_obj = rt.string_from_utf8(entry_org_text).map_err(|e| e.to_string())?.into_object();

    let mut ev_rows = Vec::with_capacity(evidence.len());
    for ev in evidence {
        let id = rt.string_from_utf8(&ev.evidence_id).map_err(|e| e.to_string())?.into_object();
        let payload = rt.string_from_utf8(&ev.payload).map_err(|e| e.to_string())?.into_object();
        let tier = rt
            .intern_identifier(IdentifierKind::Symbol, &ev.origin_tier)
            .map_err(|e| e.to_string())?;
        let row = rt
            .collection_from_objects(CollectionKind::Vector, &[&id, &payload, &tier])
            .map_err(|e| e.to_string())?
            .into_object();
        ev_rows.push(row);
    }
    let ev_refs: Vec<&RootedSchemeObject<'_>> = ev_rows.iter().collect();
    let ev_vec = rt
        .collection_from_objects(CollectionKind::Vector, &ev_refs)
        .map_err(|e| e.to_string())?
        .into_object();

    let mut focus_objs = Vec::with_capacity(focus_ids.len());
    for fid in focus_ids {
        focus_objs.push(rt.string_from_utf8(fid).map_err(|e| e.to_string())?.into_object());
    }
    let focus_refs: Vec<&RootedSchemeObject<'_>> = focus_objs.iter().collect();
    let focus_vec = rt
        .collection_from_objects(CollectionKind::Vector, &focus_refs)
        .map_err(|e| e.to_string())?
        .into_object();

    let mut sig_objs = Vec::with_capacity(case_signals.len());
    for sig in case_signals {
        sig_objs.push(
            rt.intern_identifier(IdentifierKind::Symbol, sig)
                .map_err(|e| e.to_string())?,
        );
    }
    let sig_refs: Vec<&RootedSchemeObject<'_>> = sig_objs.iter().collect();
    let sig_vec = rt
        .collection_from_objects(CollectionKind::Vector, &sig_refs)
        .map_err(|e| e.to_string())?
        .into_object();

    let cut_obj = rt
        .scalar_object(SchemeScalar::Fixnum(
            isize::try_from(cut.max(1)).unwrap_or(isize::MAX),
        ))
        .map_err(|e| e.to_string())?;

    let req = rt
        .collection_from_objects(
            CollectionKind::Vector,
            &[&path_obj, &text_obj, &ev_vec, &focus_vec, &sig_vec, &cut_obj],
        )
        .map_err(|e| e.to_string())?
        .into_object();
    let raw = rt
        .call_rooted(proc, &req)
        .map_err(|e| format!("call marlin-graph-engine-solve-org-context-vector-abi failed: {e}"))?;
    decode_org_context_session(raw)
}


pub(super) fn resolve_cached_export<'a, 'b>(
    rt: &'a GerbilRuntime,
    scheme_dir: &str,
    module_name: &str,
    export_name: &str,
    slot: &'b mut Option<(String, RootedSchemeObject<'a>)>,
) -> Result<&'b RootedSchemeObject<'a>, String> {
    let needs_resolve = slot.as_ref().is_none_or(|(dir, _)| dir != scheme_dir);
    if needs_resolve {
        let module = rt
            .intern_identifier(IdentifierKind::Symbol, module_name)
            .map_err(|e| format!("intern `{module_name}` failed: {e}"))?;
        let sym = rt
            .intern_identifier(IdentifierKind::Symbol, export_name)
            .map_err(|e| format!("intern `{export_name}` failed: {e}"))?;
        let proc = rt
            .resolve_package_export(scheme_dir, &module, &sym)
            .map_err(|e| format!("resolve `{module_name}#{export_name}` failed: {e}"))?;
        *slot = Some((scheme_dir.to_owned(), proc));
    }
    Ok(&slot.as_ref().expect("resolved export").1)
}

