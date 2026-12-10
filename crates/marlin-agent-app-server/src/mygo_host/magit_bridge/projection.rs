// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! `GraphRecordView` projection and Emacs Magit command parsing helpers
//! for `WorkspaceMagitBridge`.

use std::{
    collections::HashMap,
    path::{Component, Path},
};

use marlin_agent_gitops::magit::{
    AitiaFormalModelRecommendation, AitiaFormalOverlayProjection, AitiaProgressiveReviewSnapshot,
    MagitAction, MagitActionReceipt, MagitDiffHunk, MagitDiffLineKind, MagitFileEntry,
    MagitLogEntry, MagitOpLogEntry, MagitSnapshot, MagitStashEntry,
};

use crate::wire::marlin::projection::v1::{
    GraphRecordView, GraphTrajectoryEvent, GraphVisibleSurface,
};

const MAX_HUNK_PREVIEW_LINES: usize = 48;

pub(super) fn validate_magit_rel_path(raw: &str, cmd_name: &str) -> Result<String, String> {
    let path = raw.trim();
    if path.is_empty() {
        return Err(format!("{cmd_name} requires a file path"));
    }
    if path.starts_with('-')
        || path.starts_with('/')
        || path == "~"
        || path.starts_with("~/")
        || path.contains('\\')
        || path.chars().any(char::is_control)
    {
        return Err(format!(
            "{cmd_name} refuses flag-like, absolute, or control-bearing path {path:?}"
        ));
    }
    if Path::new(path).components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err(format!(
            "{cmd_name} refuses parent-directory traversal in path {path:?}"
        ));
    }
    Ok(path.to_owned())
}

pub(super) fn validate_magit_ref_arg(raw: &str, cmd_name: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(format!("{cmd_name} requires a non-empty ref/revision"));
    }
    if name.starts_with('-')
        || name.chars().any(|c| c.is_control() || c.is_whitespace())
        || name.contains("..")
        || name.contains("@{")
    {
        return Err(format!(
            "{cmd_name} refuses flag-like, whitespace, or malformed ref {name:?}"
        ));
    }
    Ok(name.to_owned())
}

pub(super) fn push_log_record(
    records: &mut Vec<GraphRecordView>,
    kind: &str,
    idx: usize,
    entry: &MagitLogEntry,
) {
    let mut lf = HashMap::new();
    lf.insert(
        "commit_sha".to_owned(),
        entry.commit_sha.as_str().to_owned(),
    );
    if let Some(ref cid) = entry.change_id {
        lf.insert("change_id".to_owned(), cid.as_str().to_owned());
    }
    if !entry.bookmarks.is_empty() {
        lf.insert("bookmarks".to_owned(), entry.bookmarks.join(","));
    }
    lf.insert("author".to_owned(), entry.author.clone());
    lf.insert("relative_time".to_owned(), entry.relative_time.clone());
    lf.insert(
        "has_conflict".to_owned(),
        if entry.has_conflict { "true" } else { "false" }.to_owned(),
    );
    lf.insert(
        "is_working_copy".to_owned(),
        if entry.is_working_copy {
            "true"
        } else {
            "false"
        }
        .to_owned(),
    );
    records.push(GraphRecordView {
        record_id: format!("{kind}:{idx}:{}", entry.commit_sha.as_str()),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: kind.to_owned(),
        title: entry.summary.clone(),
        summary: format!("{} · {}", entry.author, entry.relative_time),
        source_path: None,
        start_line: None,
        end_line: None,
        facets: lf,
    });
}

pub(super) fn push_file_records(records: &mut Vec<GraphRecordView>, file: &MagitFileEntry) {
    let mut ff = HashMap::new();
    ff.insert("section".to_owned(), file.section.as_str().to_owned());
    ff.insert("status_code".to_owned(), file.status_code.clone());
    ff.insert("added".to_owned(), file.added.to_string());
    ff.insert("removed".to_owned(), file.removed.to_string());
    ff.insert("risk".to_owned(), file.risk.as_str().to_owned());
    ff.insert("concern".to_owned(), file.concern.label().to_owned());
    if let Some(ref orig) = file.original_path {
        ff.insert("original_path".to_owned(), orig.clone());
    }
    records.push(GraphRecordView {
        record_id: format!("magit-file:{}:{}", file.section.as_str(), file.path),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: "magit.file".to_owned(),
        title: file.path.clone(),
        summary: file.risk_reason.clone(),
        source_path: Some(file.path.clone()),
        start_line: None,
        end_line: None,
        facets: ff,
    });

    for hunk in &file.hunks {
        push_hunk_record(records, file.section.as_str(), hunk);
    }
}

pub(super) fn push_hunk_record(
    records: &mut Vec<GraphRecordView>,
    section: &str,
    hunk: &MagitDiffHunk,
) {
    let mut hf = HashMap::new();
    hf.insert("section".to_owned(), section.to_owned());
    hf.insert("added".to_owned(), hunk.added.to_string());
    hf.insert("removed".to_owned(), hunk.removed.to_string());
    hf.insert("risk".to_owned(), hunk.risk.as_str().to_owned());
    hf.insert("concern".to_owned(), hunk.concern.label().to_owned());
    hf.insert(
        "formal_status".to_owned(),
        hunk.formal_status.as_str().to_owned(),
    );
    hf.insert("risk_reason".to_owned(), hunk.risk_reason.clone());
    hf.insert("old_start".to_owned(), hunk.old_start.to_string());
    hf.insert("old_count".to_owned(), hunk.old_count.to_string());
    hf.insert("new_start".to_owned(), hunk.new_start.to_string());
    hf.insert("new_count".to_owned(), hunk.new_count.to_string());

    // Project structured cited evidence chain onto the hunk record.
    let ev_lines: Vec<String> = hunk
        .evidence
        .iter()
        .map(|ev| {
            format!(
                "{}|{}|{}|{}",
                ev.source.as_str(),
                ev.verdict,
                ev.rule_or_actor,
                ev.summary.replace('\n', " ")
            )
        })
        .collect();
    if !ev_lines.is_empty() {
        hf.insert("evidence_chain".to_owned(), ev_lines.join("\n"));
    }

    let mut preview = String::new();
    for line in hunk.lines.iter().take(MAX_HUNK_PREVIEW_LINES) {
        let prefix = match line.kind {
            MagitDiffLineKind::Added => '+',
            MagitDiffLineKind::Removed => '-',
            MagitDiffLineKind::Context => ' ',
        };
        preview.push(prefix);
        preview.push_str(&line.text);
        preview.push('\n');
    }
    if hunk.lines.len() > MAX_HUNK_PREVIEW_LINES {
        preview.push_str(&format!(
            " ... ({} more lines)\n",
            hunk.lines.len() - MAX_HUNK_PREVIEW_LINES
        ));
    }

    records.push(GraphRecordView {
        record_id: hunk.hunk_id.clone(),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: "magit.hunk".to_owned(),
        title: hunk.header.clone(),
        summary: preview.trim_end_matches('\n').to_owned(),
        source_path: Some(hunk.file_path.clone()),
        start_line: Some(hunk.new_start),
        end_line: Some(hunk.new_start.saturating_add(hunk.new_count)),
        facets: hf,
    });
}

/// Parses a declarative `magit.*` UI command string into a typed `MagitAction`.
pub fn parse_magit_ui_command(raw: &str) -> Result<Option<MagitAction>, String> {
    let cmd = raw.trim();
    if !cmd.starts_with("magit.") {
        return Ok(None);
    }
    if let Some(action) = parse_magit_nullary_command(cmd) {
        return Ok(Some(action));
    }
    parse_magit_parameterized_command(cmd).map(Some)
}

fn parse_magit_nullary_command(cmd: &str) -> Option<MagitAction> {
    match cmd {
        "magit.refresh" => Some(MagitAction::Refresh),
        "magit.stage-all" => Some(MagitAction::StageAll),
        "magit.unstage-all" => Some(MagitAction::UnstageAll),
        "magit.extend" => Some(MagitAction::ExtendHead),
        "magit.jj.undo" => Some(MagitAction::JjUndo),
        "magit.jj.new" => Some(MagitAction::JjNew { message: None }),
        "magit.jj.squash" => Some(MagitAction::JjSquash),
        "magit.stash.push" => Some(MagitAction::StashPush { message: None }),
        "magit.stash.pop" => Some(MagitAction::StashPop),
        "magit.stash.apply" => Some(MagitAction::StashApply),
        "magit.stash.drop" => Some(MagitAction::StashDrop),
        "magit.fetch" => Some(MagitAction::Fetch { all: false }),
        "magit.fetch.all" => Some(MagitAction::Fetch { all: true }),
        "magit.pull" => Some(MagitAction::Pull { rebase: false }),
        "magit.pull.rebase" => Some(MagitAction::Pull { rebase: true }),
        "magit.push" => Some(MagitAction::Push),
        "magit.reset.soft" => Some(MagitAction::ResetHead {
            mode: "soft".to_owned(),
            target: "HEAD~1".to_owned(),
        }),
        "magit.reset.mixed" => Some(MagitAction::ResetHead {
            mode: "mixed".to_owned(),
            target: "HEAD~1".to_owned(),
        }),
        _ => None,
    }
}

fn parse_non_empty_message(arg: &str, err_msg: &str) -> Result<String, String> {
    let message = arg.trim();
    if message.is_empty() {
        return Err(err_msg.to_owned());
    }
    Ok(message.to_owned())
}

fn parse_optional_message(arg: &str) -> Option<String> {
    let msg = arg.trim();
    (!msg.is_empty()).then(|| msg.to_owned())
}

fn parse_magit_parameterized_command(cmd: &str) -> Result<MagitAction, String> {
    let Some((verb, arg)) = cmd.split_once(' ') else {
        return Err(format!("unsupported magit command: {cmd:?}"));
    };
    match verb {
        "magit.stage" => Ok(MagitAction::StageFile {
            path: validate_magit_rel_path(arg, "magit.stage")?,
        }),
        "magit.unstage" => Ok(MagitAction::UnstageFile {
            path: validate_magit_rel_path(arg, "magit.unstage")?,
        }),
        "magit.discard" => Ok(MagitAction::DiscardFile {
            path: validate_magit_rel_path(arg, "magit.discard")?,
        }),
        "magit.commit" => Ok(MagitAction::Commit {
            message: parse_non_empty_message(arg, "magit.commit requires a non-empty message")?,
            amend: false,
        }),
        "magit.amend" => Ok(MagitAction::Commit {
            message: parse_non_empty_message(arg, "magit.amend requires a non-empty message")?,
            amend: true,
        }),
        "magit.describe" => Ok(MagitAction::JjDescribe {
            message: parse_non_empty_message(
                arg,
                "magit.describe requires a non-empty description",
            )?,
        }),
        "magit.jj.new" => Ok(MagitAction::JjNew {
            message: parse_optional_message(arg),
        }),
        "magit.stash.push" => Ok(MagitAction::StashPush {
            message: parse_optional_message(arg),
        }),
        "magit.branch.create" => Ok(MagitAction::CheckoutBranch {
            name: validate_magit_ref_arg(arg, "magit.branch.create")?,
            create: true,
        }),
        "magit.branch.delete" => Ok(MagitAction::DeleteBranch {
            name: validate_magit_ref_arg(arg, "magit.branch.delete")?,
        }),
        "magit.branch" => Ok(MagitAction::CheckoutBranch {
            name: validate_magit_ref_arg(arg, "magit.branch")?,
            create: false,
        }),
        "magit.cherry-pick" => Ok(MagitAction::CherryPick {
            rev: validate_magit_ref_arg(arg, "magit.cherry-pick")?,
        }),
        "magit.revert" => Ok(MagitAction::RevertCommit {
            rev: validate_magit_ref_arg(arg, "magit.revert")?,
        }),
        "magit.audit.record" => parse_joint_audit_command(arg),
        _ => Err(format!("unsupported magit command: {cmd:?}")),
    }
}

fn parse_joint_audit_command(arg: &str) -> Result<MagitAction, String> {
    let mut parts = arg.splitn(4, '|');
    let hunk_id = parts.next().unwrap_or("").trim();
    let actor = parts.next().unwrap_or("human").trim();
    let verdict = parts.next().unwrap_or("audited").trim();
    let rationale = parts.next().unwrap_or("").trim();
    if hunk_id.is_empty() {
        return Err("magit.audit.record requires hunk_id|actor|verdict|rationale".to_owned());
    }
    Ok(MagitAction::RecordJointAudit {
        hunk_id: hunk_id.to_owned(),
        actor: actor.to_owned(),
        verdict: verdict.to_owned(),
        rationale: rationale.to_owned(),
    })
}

pub(super) fn receipt_to_trajectory_event(
    receipt: &MagitActionReceipt,
    snap: &MagitSnapshot,
) -> GraphTrajectoryEvent {
    let mut metadata = HashMap::new();
    metadata.insert("backend".to_owned(), snap.backend.as_str().to_owned());
    metadata.insert("branch".to_owned(), snap.branch.clone());
    metadata.insert(
        "aitia_evidence_id".to_owned(),
        receipt.aitia_evidence_id.clone(),
    );
    metadata.insert(
        "aitia_decision".to_owned(),
        snap.aitia.aitia_decision.clone(),
    );
    metadata.insert("summary".to_owned(), receipt.summary.clone());
    if let Some(ref cid) = snap.change_id {
        metadata.insert("change_id".to_owned(), cid.as_str().to_owned());
    }
    if let Some(ref op) = receipt.op_id_after {
        metadata.insert("op_id_after".to_owned(), op.as_str().to_owned());
    }
    GraphTrajectoryEvent {
        event_id: receipt.aitia_evidence_id.clone(),
        run_id: format!("magit:{}", snap.repo_name),
        node_id: receipt.action.clone(),
        node_kind: "magit.vcs".to_owned(),
        status: if receipt.ok {
            "completed".to_owned()
        } else {
            "failed".to_owned()
        },
        node_receipt: None,
        metadata,
    }
}

pub(super) fn project_overlay_record(
    overlay: &AitiaFormalOverlayProjection,
    repo_root: &str,
) -> GraphRecordView {
    let mut of = HashMap::new();
    of.insert("tool".to_owned(), overlay.tool.clone());
    of.insert(
        "passed".to_owned(),
        if overlay.passed { "true" } else { "false" }.to_owned(),
    );
    of.insert(
        "countermodel_verified".to_owned(),
        if overlay.countermodel_verified {
            "true"
        } else {
            "false"
        }
        .to_owned(),
    );
    of.insert(
        "proof_clean".to_owned(),
        if overlay.proof_clean { "true" } else { "false" }.to_owned(),
    );
    of.insert(
        "stored_in_sidecar_vault".to_owned(),
        if overlay.stored_in_sidecar_vault {
            "true"
        } else {
            "false"
        }
        .to_owned(),
    );
    of.insert("item_count".to_owned(), overlay.item_count.to_string());
    of.insert(
        "itf_counterexample_captured".to_owned(),
        if overlay.itf_counterexample_captured {
            "true"
        } else {
            "false"
        }
        .to_owned(),
    );
    of.insert(
        "itf_step_count".to_owned(),
        overlay.itf_step_count.to_string(),
    );
    if let Some(ref digest) = overlay.itf_trace_digest {
        of.insert("itf_trace_digest".to_owned(), digest.clone());
    }
    if let Some(ref p) = overlay.archived_itf_path {
        of.insert("archived_itf_path".to_owned(), p.clone());
    }
    if let Some(ref ext) = overlay.extends_model {
        of.insert("extends_model".to_owned(), ext.clone());
    }
    if let Some(ref p) = overlay.archived_overlay_path {
        of.insert("archived_overlay_path".to_owned(), p.clone());
    }
    if let Some(ref p) = overlay.archived_receipt_path {
        of.insert("archived_receipt_path".to_owned(), p.clone());
    }
    let base_summary = overlay
        .archived_overlay_path
        .clone()
        .unwrap_or_else(|| "ephemeral sidecar vault".to_owned());
    let summary = if overlay.itf_counterexample_captured {
        format!(
            "{base_summary} · ITF counterexample ({} steps)",
            overlay.itf_step_count
        )
    } else {
        base_summary
    };
    GraphRecordView {
        record_id: format!("aitia-formal-overlay:{}", overlay.tool),
        surface: GraphVisibleSurface::Evidence as i32,
        kind: "aitia.formal.overlay".to_owned(),
        title: format!(
            "Formal MR05 Overlay ({}) · {}",
            overlay.tool,
            if overlay.passed { "PASSED" } else { "FAILED" }
        ),
        summary,
        source_path: Some(repo_root.to_owned()),
        start_line: None,
        end_line: None,
        facets: of,
    }
}

pub(super) fn project_head_record(snap: &MagitSnapshot) -> GraphRecordView {
    let mut head_facets = HashMap::new();
    head_facets.insert("revision".to_owned(), snap.revision.to_string());
    head_facets.insert("backend".to_owned(), snap.backend.as_str().to_owned());
    head_facets.insert("branch".to_owned(), snap.branch.clone());
    if let Some(ref up) = snap.upstream {
        head_facets.insert("upstream".to_owned(), up.clone());
    }
    if let Some(ref tag) = snap.latest_tag {
        head_facets.insert("latest_tag".to_owned(), tag.clone());
    }
    if let Some(ref sha) = snap.head_sha {
        head_facets.insert("head_sha".to_owned(), sha.as_str().to_owned());
    }
    if let Some(ref cid) = snap.change_id {
        head_facets.insert("change_id".to_owned(), cid.as_str().to_owned());
    }
    head_facets.insert("ahead".to_owned(), snap.ahead.to_string());
    head_facets.insert("behind".to_owned(), snap.behind.to_string());
    head_facets.insert(
        "aitia_evidence_id".to_owned(),
        snap.aitia.evidence_id.clone(),
    );
    head_facets.insert(
        "aitia_online".to_owned(),
        if snap.aitia.aitia_online {
            "true"
        } else {
            "false"
        }
        .to_owned(),
    );
    head_facets.insert(
        "aitia_decision".to_owned(),
        snap.aitia.aitia_decision.clone(),
    );
    head_facets.insert(
        "aitia_engine_owner".to_owned(),
        snap.aitia.aitia_engine_owner.clone(),
    );
    if let Some(ref digest) = snap.aitia.aitia_report_digest {
        head_facets.insert("aitia_report_digest".to_owned(), digest.clone());
    }
    if let Some(acyc) = snap.aitia.causal_acyclic {
        head_facets.insert(
            "causal_acyclic".to_owned(),
            if acyc { "true" } else { "false" }.to_owned(),
        );
    }
    head_facets.insert(
        "aitia_total_findings".to_owned(),
        snap.aitia.aitia_total_findings.to_string(),
    );
    head_facets.insert("aitia_note".to_owned(), snap.aitia.aitia_note.clone());
    if let Some(ref op) = snap.aitia.op_id {
        head_facets.insert("op_id".to_owned(), op.as_str().to_owned());
    }
    head_facets.insert(
        "high_risk_hunks".to_owned(),
        snap.aitia.high_risk_hunks.to_string(),
    );
    head_facets.insert(
        "medium_risk_hunks".to_owned(),
        snap.aitia.medium_risk_hunks.to_string(),
    );
    head_facets.insert("total_hunks".to_owned(), snap.aitia.total_hunks.to_string());
    head_facets.insert(
        "conflict_count".to_owned(),
        snap.aitia.conflict_count.to_string(),
    );
    GraphRecordView {
        record_id: format!("magit-head:r{}", snap.revision),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: "magit.head".to_owned(),
        title: snap.repo_name.clone(),
        summary: snap.head_description.clone(),
        source_path: Some(snap.repo_root.clone()),
        start_line: None,
        end_line: None,
        facets: head_facets,
    }
}

pub(super) fn project_receipt_record(
    receipt: &MagitActionReceipt,
    repo_root: &str,
) -> GraphRecordView {
    let mut rf = HashMap::new();
    rf.insert(
        "ok".to_owned(),
        if receipt.ok { "true" } else { "false" }.to_owned(),
    );
    rf.insert(
        "aitia_evidence_id".to_owned(),
        receipt.aitia_evidence_id.clone(),
    );
    if let Some(ref before) = receipt.op_id_before {
        rf.insert("op_id_before".to_owned(), before.as_str().to_owned());
    }
    if let Some(ref after) = receipt.op_id_after {
        rf.insert("op_id_after".to_owned(), after.as_str().to_owned());
    }
    GraphRecordView {
        record_id: format!("magit-receipt:{}", receipt.aitia_evidence_id),
        surface: GraphVisibleSurface::Evidence as i32,
        kind: "magit.receipt".to_owned(),
        title: receipt.action.clone(),
        summary: receipt.summary.clone(),
        source_path: Some(repo_root.to_owned()),
        start_line: None,
        end_line: None,
        facets: rf,
    }
}

pub(super) fn project_aitia_evidence_record(snap: &MagitSnapshot) -> GraphRecordView {
    let mut af = HashMap::new();
    af.insert("backend".to_owned(), snap.aitia.backend.as_str().to_owned());
    af.insert(
        "aitia_online".to_owned(),
        if snap.aitia.aitia_online {
            "true"
        } else {
            "false"
        }
        .to_owned(),
    );
    af.insert("decision".to_owned(), snap.aitia.aitia_decision.clone());
    af.insert(
        "engine_owner".to_owned(),
        snap.aitia.aitia_engine_owner.clone(),
    );
    af.insert(
        "total_findings".to_owned(),
        snap.aitia.aitia_total_findings.to_string(),
    );
    if let Some(ref digest) = snap.aitia.aitia_report_digest {
        af.insert("report_digest".to_owned(), digest.clone());
    }
    GraphRecordView {
        record_id: snap.aitia.evidence_id.clone(),
        surface: GraphVisibleSurface::Evidence as i32,
        kind: "aitia.evidence".to_owned(),
        title: format!(
            "Lambda Aitia · {} ({})",
            snap.aitia.aitia_decision, snap.aitia.aitia_engine_owner
        ),
        summary: snap.aitia.aitia_note.clone(),
        source_path: Some(snap.repo_root.clone()),
        start_line: None,
        end_line: None,
        facets: af,
    }
}

pub(super) fn push_stash_records(records: &mut Vec<GraphRecordView>, stashes: &[MagitStashEntry]) {
    for (idx, st) in stashes.iter().enumerate() {
        let mut sf = HashMap::new();
        sf.insert("reference".to_owned(), st.reference.clone());
        sf.insert("relative_time".to_owned(), st.relative_time.clone());
        records.push(GraphRecordView {
            record_id: format!("magit-stash:{idx}:{}", st.reference),
            surface: GraphVisibleSurface::Workspace as i32,
            kind: "magit.stash".to_owned(),
            title: st.summary.clone(),
            summary: st.relative_time.clone(),
            source_path: None,
            start_line: None,
            end_line: None,
            facets: sf,
        });
    }
}

pub(super) fn push_oplog_records(records: &mut Vec<GraphRecordView>, op_log: &[MagitOpLogEntry]) {
    for (idx, op) in op_log.iter().enumerate() {
        let mut of = HashMap::new();
        of.insert("op_id".to_owned(), op.op_id.as_str().to_owned());
        of.insert(
            "is_current".to_owned(),
            if op.is_current { "true" } else { "false" }.to_owned(),
        );
        records.push(GraphRecordView {
            record_id: format!("magit-op:{idx}:{}", op.op_id.as_str()),
            surface: GraphVisibleSurface::Workspace as i32,
            kind: "magit.oplog".to_owned(),
            title: op.description.clone(),
            summary: op.timestamp.clone(),
            source_path: None,
            start_line: None,
            end_line: None,
            facets: of,
        });
    }
}

pub(super) fn project_review_step_record(
    review: &AitiaProgressiveReviewSnapshot,
    repo_root: &str,
) -> GraphRecordView {
    let mut rf = HashMap::new();
    rf.insert("choice_status".to_owned(), review.choice_status.clone());
    rf.insert("world_count".to_owned(), review.world_count.to_string());
    rf.insert(
        "admissible".to_owned(),
        if review.admissible { "true" } else { "false" }.to_owned(),
    );
    rf.insert("action_authorized".to_owned(), "false".to_owned());
    rf.insert(
        "human_disposition_required".to_owned(),
        if review.human_disposition_required {
            "true"
        } else {
            "false"
        }
        .to_owned(),
    );
    rf.insert(
        "shared_prefix_cas_hit".to_owned(),
        if review.shared_prefix_cas_hit {
            "true"
        } else {
            "false"
        }
        .to_owned(),
    );
    rf.insert("plan_format".to_owned(), review.plan_format.clone());
    rf.insert(
        "plan_valid".to_owned(),
        if review.plan_valid { "true" } else { "false" }.to_owned(),
    );
    rf.insert(
        "plan_acyclic".to_owned(),
        if review.plan_acyclic { "true" } else { "false" }.to_owned(),
    );
    rf.insert("context_digest".to_owned(), review.context_digest.clone());
    rf.insert(
        "open_obligations".to_owned(),
        review.open_obligations.join(","),
    );
    rf.insert(
        "active_rule_packs".to_owned(),
        review.active_rule_packs.join(","),
    );
    rf.insert(
        "findings_count".to_owned(),
        review.findings.len().to_string(),
    );
    rf.insert(
        "confirmed_repro_witnesses".to_owned(),
        review.confirmed_repro_witnesses.join(","),
    );
    rf.insert(
        "unconfirmed_repro_witnesses".to_owned(),
        review.unconfirmed_repro_witnesses.join(","),
    );
    rf.insert(
        "failed_repro_patches".to_owned(),
        review.failed_repro_patches.join(","),
    );
    rf.insert(
        "g2_dirty_repro_patches".to_owned(),
        review.g2_dirty_repro_patches.join(","),
    );
    rf.insert(
        "confirmed_repro_witness_count".to_owned(),
        review.confirmed_repro_witnesses.len().to_string(),
    );
    rf.insert(
        "unconfirmed_repro_witness_count".to_owned(),
        review.unconfirmed_repro_witnesses.len().to_string(),
    );
    rf.insert(
        "failed_repro_patch_count".to_owned(),
        review.failed_repro_patches.len().to_string(),
    );
    rf.insert(
        "g2_dirty_repro_patch_count".to_owned(),
        review.g2_dirty_repro_patches.len().to_string(),
    );
    GraphRecordView {
        record_id: format!("aitia-review:{}", review.context_digest),
        surface: GraphVisibleSurface::Evidence as i32,
        kind: "aitia.review.step".to_owned(),
        title: format!(
            "Aitia FunFlow Review · {} (worlds={})",
            review.choice_status, review.world_count
        ),
        summary: format!(
            "admissible={}, actionAuthorized=false, openObligations=[{}], reproWitnesses(confirmed={}, unconfirmed={}, failedPatch={}, g2Dirty={})",
            review.admissible,
            review.open_obligations.join(", "),
            review.confirmed_repro_witnesses.len(),
            review.unconfirmed_repro_witnesses.len(),
            review.failed_repro_patches.len(),
            review.g2_dirty_repro_patches.len(),
        ),
        source_path: Some(repo_root.to_owned()),
        start_line: None,
        end_line: None,
        facets: rf,
    }
}

pub(super) fn push_repro_witness_records(
    records: &mut Vec<GraphRecordView>,
    review: &AitiaProgressiveReviewSnapshot,
    repo_root: &str,
) {
    let itf_digest = review
        .quint_overlay
        .as_ref()
        .and_then(|q| q.itf_trace_digest.as_deref());
    let buckets: [(&str, &str, &[String]); 4] = [
        (
            "confirmed",
            "Confirmed Repro Witness",
            &review.confirmed_repro_witnesses,
        ),
        (
            "unconfirmed",
            "Unconfirmed Repro Claim (Not Promoted)",
            &review.unconfirmed_repro_witnesses,
        ),
        (
            "failed-patch",
            "Failed Repro Patch (SWE-083 Blocker)",
            &review.failed_repro_patches,
        ),
        (
            "g2-dirty-patch",
            "G2-Dirty Repro Patch (SWE-083 Blocker)",
            &review.g2_dirty_repro_patches,
        ),
    ];
    for (bucket, label, items) in buckets {
        for witness_id in items {
            let mut wf = HashMap::new();
            wf.insert("witness_id".to_owned(), witness_id.clone());
            wf.insert("bucket".to_owned(), bucket.to_owned());
            wf.insert("context_digest".to_owned(), review.context_digest.clone());
            wf.insert("action_authorized".to_owned(), "false".to_owned());
            if let Some(digest) = itf_digest {
                wf.insert("itf_trace_digest".to_owned(), digest.to_owned());
            }
            records.push(GraphRecordView {
                record_id: format!("aitia-repro-witness:{bucket}:{witness_id}"),
                surface: GraphVisibleSurface::Evidence as i32,
                kind: "aitia.repro.witness".to_owned(),
                title: format!("{label} · {witness_id}"),
                summary: format!(
                    "bucket={bucket}, contextDigest={}, actionAuthorized=false",
                    review.context_digest
                ),
                source_path: Some(repo_root.to_owned()),
                start_line: None,
                end_line: None,
                facets: wf,
            });
        }
    }
}

pub(super) fn project_formal_recommendation_record(
    rec: &AitiaFormalModelRecommendation,
    repo_root: &str,
) -> GraphRecordView {
    let mut mf = HashMap::new();
    mf.insert("model_id".to_owned(), rec.model_id.clone());
    mf.insert("tool".to_owned(), rec.tool.clone());
    mf.insert("library".to_owned(), rec.library.clone());
    GraphRecordView {
        record_id: format!("aitia-formal-rec:{}:{}", rec.tool, rec.model_id),
        surface: GraphVisibleSurface::Evidence as i32,
        kind: "aitia.formal.recommendation".to_owned(),
        title: format!("{} ({})", rec.model_id, rec.tool),
        summary: rec.rationale.clone(),
        source_path: Some(repo_root.to_owned()),
        start_line: None,
        end_line: None,
        facets: mf,
    }
}
