// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! `GraphRecordView` projection and Emacs Magit command parsing helpers
//! for `WorkspaceMagitBridge`.

use std::{collections::HashMap, path::{Component, Path}};

use marlin_agent_gitops::magit::{
    AitiaFormalOverlayProjection, MagitAction, MagitActionReceipt, MagitDiffHunk,
    MagitDiffLineKind, MagitFileEntry, MagitLogEntry, MagitSnapshot,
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
    if Path::new(path)
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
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

pub(super) fn push_hunk_record(records: &mut Vec<GraphRecordView>, section: &str, hunk: &MagitDiffHunk) {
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
    match cmd {
        "magit.refresh" => return Ok(Some(MagitAction::Refresh)),
        "magit.stage-all" => return Ok(Some(MagitAction::StageAll)),
        "magit.unstage-all" => return Ok(Some(MagitAction::UnstageAll)),
        "magit.extend" => return Ok(Some(MagitAction::ExtendHead)),
        "magit.jj.undo" => return Ok(Some(MagitAction::JjUndo)),
        "magit.jj.new" => return Ok(Some(MagitAction::JjNew { message: None })),
        "magit.jj.squash" => return Ok(Some(MagitAction::JjSquash)),
        "magit.stash.push" => return Ok(Some(MagitAction::StashPush { message: None })),
        "magit.stash.pop" => return Ok(Some(MagitAction::StashPop)),
        "magit.stash.apply" => return Ok(Some(MagitAction::StashApply)),
        "magit.stash.drop" => return Ok(Some(MagitAction::StashDrop)),
        "magit.fetch" => return Ok(Some(MagitAction::Fetch { all: false })),
        "magit.fetch.all" => return Ok(Some(MagitAction::Fetch { all: true })),
        "magit.pull" => return Ok(Some(MagitAction::Pull { rebase: false })),
        "magit.pull.rebase" => return Ok(Some(MagitAction::Pull { rebase: true })),
        "magit.push" => return Ok(Some(MagitAction::Push)),
        "magit.reset.soft" => {
            return Ok(Some(MagitAction::ResetHead {
                mode: "soft".to_owned(),
                target: "HEAD~1".to_owned(),
            }));
        }
        "magit.reset.mixed" => {
            return Ok(Some(MagitAction::ResetHead {
                mode: "mixed".to_owned(),
                target: "HEAD~1".to_owned(),
            }));
        }
        _ => {}
    }

    if let Some(arg) = cmd.strip_prefix("magit.stage ") {
        return Ok(Some(MagitAction::StageFile {
            path: validate_magit_rel_path(arg, "magit.stage")?,
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.unstage ") {
        return Ok(Some(MagitAction::UnstageFile {
            path: validate_magit_rel_path(arg, "magit.unstage")?,
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.discard ") {
        return Ok(Some(MagitAction::DiscardFile {
            path: validate_magit_rel_path(arg, "magit.discard")?,
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.commit ") {
        let message = arg.trim();
        if message.is_empty() {
            return Err("magit.commit requires a non-empty message".to_owned());
        }
        return Ok(Some(MagitAction::Commit {
            message: message.to_owned(),
            amend: false,
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.amend ") {
        let message = arg.trim();
        if message.is_empty() {
            return Err("magit.amend requires a non-empty message".to_owned());
        }
        return Ok(Some(MagitAction::Commit {
            message: message.to_owned(),
            amend: true,
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.describe ") {
        let message = arg.trim();
        if message.is_empty() {
            return Err("magit.describe requires a non-empty description".to_owned());
        }
        return Ok(Some(MagitAction::JjDescribe {
            message: message.to_owned(),
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.jj.new ") {
        let msg = arg.trim();
        return Ok(Some(MagitAction::JjNew {
            message: if msg.is_empty() {
                None
            } else {
                Some(msg.to_owned())
            },
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.stash.push ") {
        let msg = arg.trim();
        return Ok(Some(MagitAction::StashPush {
            message: if msg.is_empty() {
                None
            } else {
                Some(msg.to_owned())
            },
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.branch.create ") {
        return Ok(Some(MagitAction::CheckoutBranch {
            name: validate_magit_ref_arg(arg, "magit.branch.create")?,
            create: true,
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.branch.delete ") {
        return Ok(Some(MagitAction::DeleteBranch {
            name: validate_magit_ref_arg(arg, "magit.branch.delete")?,
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.branch ") {
        return Ok(Some(MagitAction::CheckoutBranch {
            name: validate_magit_ref_arg(arg, "magit.branch")?,
            create: false,
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.cherry-pick ") {
        return Ok(Some(MagitAction::CherryPick {
            rev: validate_magit_ref_arg(arg, "magit.cherry-pick")?,
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.revert ") {
        return Ok(Some(MagitAction::RevertCommit {
            rev: validate_magit_ref_arg(arg, "magit.revert")?,
        }));
    }
    if let Some(arg) = cmd.strip_prefix("magit.audit.record ") {
        let mut parts = arg.splitn(4, '|');
        let hunk_id = parts.next().unwrap_or("").trim();
        let actor = parts.next().unwrap_or("human").trim();
        let verdict = parts.next().unwrap_or("audited").trim();
        let rationale = parts.next().unwrap_or("").trim();
        if hunk_id.is_empty() {
            return Err("magit.audit.record requires hunk_id|actor|verdict|rationale".to_owned());
        }
        return Ok(Some(MagitAction::RecordJointAudit {
            hunk_id: hunk_id.to_owned(),
            actor: actor.to_owned(),
            verdict: verdict.to_owned(),
            rationale: rationale.to_owned(),
        }));
    }
    Err(format!("unsupported magit command: {cmd:?}"))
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
    if let Some(ref ext) = overlay.extends_model {
        of.insert("extends_model".to_owned(), ext.clone());
    }
    if let Some(ref p) = overlay.archived_overlay_path {
        of.insert("archived_overlay_path".to_owned(), p.clone());
    }
    if let Some(ref p) = overlay.archived_receipt_path {
        of.insert("archived_receipt_path".to_owned(), p.clone());
    }
    GraphRecordView {
        record_id: format!("aitia-formal-overlay:{}", overlay.tool),
        surface: GraphVisibleSurface::Evidence as i32,
        kind: "aitia.formal.overlay".to_owned(),
        title: format!(
            "Formal MR05 Overlay ({}) · {}",
            overlay.tool,
            if overlay.passed { "PASSED" } else { "FAILED" }
        ),
        summary: overlay
            .archived_overlay_path
            .clone()
            .unwrap_or_else(|| "ephemeral sidecar vault".to_owned()),
        source_path: Some(repo_root.to_owned()),
        start_line: None,
        end_line: None,
        facets: of,
    }
}

