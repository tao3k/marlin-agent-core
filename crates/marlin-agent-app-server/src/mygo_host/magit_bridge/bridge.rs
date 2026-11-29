// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Live Rust-owned AI-Native Magit bridge (`jj` + Git + REAL Lambda Aitia gRPC +
//! Human-AI Joint Evidence Chain) for `marlin-agent-app-server`.
//!
//! Projects typed `MagitSnapshot`, real `AitiaLiveReport` findings, stashes,
//! unpushed/unpulled commits, and `MagitActionReceipt` records into
//! `GraphRecordView` + `WorkspaceDiffSnapshot` + `GraphTrajectoryEvent` with
//! zero breaking `.proto` changes.

use std::{
    collections::HashMap,
    fs,
    path::{Component, Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use super::projection::{
    parse_magit_ui_command, project_overlay_record, push_file_records, push_log_record,
    receipt_to_trajectory_event,
};
use crate::mygo_host::bridge_framework::{BridgeCommandOutcome, PackageBridge, SwrCache};

use marlin_agent_gitops::magit::{
    AitiaMarlinGrpcClient, AitiaProgressiveReviewSnapshot, AitiaStepReviewRequest, MagitAction,
    MagitActionReceipt, MagitDiffHunk, MagitEngine, MagitJointAuditRecord, MagitSnapshot,
    build_single_hunk_patch,
};

use crate::wire::marlin::projection::v1::{
    FileDiffEntry, GraphRecordView, GraphTrajectoryEvent, GraphVisibleSurface,
    WorkspaceDiffSnapshot,
};

pub(super) const MAX_HUNK_PREVIEW_LINES: usize = 48;
const MAGIT_SNAPSHOT_TTL: Duration = Duration::from_secs(3);
const MAX_JOINT_AUDITS: usize = 512;

fn confine_magit_subpath(
    workspace_root: &Path,
    target: &Path,
    label: &str,
) -> Result<PathBuf, String> {
    let raw = target.to_string_lossy();
    if raw.chars().any(char::is_control) {
        return Err(format!("magit {label} contains forbidden control characters"));
    }
    let canon_root = fs::canonicalize(workspace_root).map_err(|err| {
        format!(
            "canonicalize magit workspace root {}: {err}",
            workspace_root.display()
        )
    })?;
    let candidate = if target.is_absolute() {
        target.to_path_buf()
    } else {
        canon_root.join(target)
    };
    let canon_target = fs::canonicalize(&candidate)
        .map_err(|err| format!("resolve magit {label} {}: {err}", candidate.display()))?;
    if !canon_target.starts_with(&canon_root) {
        return Err(format!(
            "magit {label} {} escapes workspace root {}",
            canon_target.display(),
            canon_root.display()
        ));
    }
    Ok(canon_target)
}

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

/// Thread-safe bridge hosting a workspace's `MagitEngine`, persistent RFC 0024
/// Lambda Aitia gRPC client (`aitia.marlin.v1.AitiaSidecarGateway`), Human-AI
/// joint audit ledger, and cached snapshot/receipt projections.
#[derive(Clone)]
pub struct WorkspaceMagitBridge {
    workspace_root: PathBuf,
    revision: Arc<AtomicU64>,
    aitia_client: AitiaMarlinGrpcClient,
    joint_audits: Arc<RwLock<Vec<MagitJointAuditRecord>>>,
    cached_snapshot: Arc<RwLock<Option<MagitSnapshot>>>,
    snapshot_cache: SwrCache<PathBuf, MagitSnapshot>,
    last_receipt: Arc<RwLock<Option<MagitActionReceipt>>>,
    latest_review: Arc<RwLock<Option<AitiaProgressiveReviewSnapshot>>>,
}

impl WorkspaceMagitBridge {
    /// Creates a new bridge bound to `workspace_root` with auto-managed Lambda Aitia gRPC.
    pub fn new(workspace_root: PathBuf) -> Self {
        Self {
            workspace_root,
            revision: Arc::new(AtomicU64::new(0)),
            aitia_client: AitiaMarlinGrpcClient::from_env(),
            joint_audits: Arc::new(RwLock::new(Vec::new())),
            cached_snapshot: Arc::new(RwLock::new(None)),
            snapshot_cache: SwrCache::new(MAGIT_SNAPSHOT_TTL),
            last_receipt: Arc::new(RwLock::new(None)),
            latest_review: Arc::new(RwLock::new(None)),
        }
    }

    /// Pre-warms the default workspace `MagitSnapshot` on a background Tokio task
    /// via the shared `SwrCache` so the very first `*magit*` open is instant.
    pub fn spawn_prewarm(&self) {
        let bridge = self.clone();
        self.snapshot_cache
            .spawn_background(self.workspace_root.clone(), move |dir| async move {
                bridge.refresh_snapshot_for(Some(&dir)).await
            });
    }

    /// Returns a fast `MagitSnapshot` via the shared framework `SwrCache`:
    /// - `!force_refresh` + cached entry -> immediate return (< 0.1ms) +
    ///   coalesced background refresh when older than `MAGIT_SNAPSHOT_TTL`.
    /// - `force_refresh` or cache miss -> awaits an authoritative refresh.
    pub async fn snapshot_fast_for(
        &self,
        repo_override: Option<&Path>,
        force_refresh: bool,
    ) -> Result<MagitSnapshot, String> {
        let confined_override = match repo_override {
            Some(p) => Some(confine_magit_subpath(&self.workspace_root, p, "repo_override")?),
            None => None,
        };
        let target_dir = confined_override
            .clone()
            .unwrap_or_else(|| self.workspace_root.clone());
        let bg_bridge = self.clone();
        self.snapshot_cache
            .get_or_load(
                target_dir,
                force_refresh,
                || self.refresh_snapshot_for(confined_override.as_deref()),
                move |dir| async move { bg_bridge.refresh_snapshot_for(Some(&dir)).await },
            )
            .await
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// Returns the most recently cached snapshot without spawning a subprocess.
    pub fn cached_snapshot(&self) -> Option<MagitSnapshot> {
        self.cached_snapshot
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Returns the most recent mutation receipt, if any.
    pub fn last_receipt(&self) -> Option<MagitActionReceipt> {
        self.last_receipt
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Stores a verified zero-authority `AitiaProgressiveReviewSnapshot` for UI Magit projection.
    pub fn record_progressive_review(&self, review: AitiaProgressiveReviewSnapshot) {
        if let Ok(mut guard) = self.latest_review.write() {
            *guard = Some(review);
        }
    }

    /// Returns the most recent cached progressive FunFlow review snapshot, if any.
    pub fn latest_progressive_review(&self) -> Option<AitiaProgressiveReviewSnapshot> {
        self.latest_review
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Runs a live read-only `AitiaSidecarGateway::StepReview` round over the workspace
    /// (or `repo_override`) and caches the resulting zero-authority disposition snapshot.
    pub async fn run_progressive_review_for(
        &self,
        repo_override: Option<&Path>,
        vault_dir: Option<&Path>,
    ) -> Result<AitiaProgressiveReviewSnapshot, String> {
        let confined_repo = match repo_override {
            Some(p) => confine_magit_subpath(&self.workspace_root, p, "repo_override")?,
            None => self.workspace_root.clone(),
        };
        let confined_vault = match vault_dir {
            Some(p) => Some(confine_magit_subpath(&self.workspace_root, p, "vault_dir")?),
            None => None,
        };
        let engine = MagitEngine::discover(&confined_repo)
            .await
            .map_err(|e| e.to_string())?;
        let req = AitiaStepReviewRequest {
            repo_dir: engine.repo_root().to_path_buf(),
            base_ref: "HEAD".to_owned(),
            vault_dir: confined_vault,
            ..Default::default()
        };
        let review = self.aitia_client.step_review(&req).await?;
        self.record_progressive_review(review.clone());
        Ok(review)
    }

    /// Runs a typed `AitiaSidecarGateway::StepReview` request and caches its snapshot.
    pub async fn step_progressive_review(
        &self,
        req: &AitiaStepReviewRequest,
    ) -> Result<AitiaProgressiveReviewSnapshot, String> {
        let review = self.aitia_client.step_review(req).await?;
        self.record_progressive_review(review.clone());
        Ok(review)
    }

    fn current_joint_audits(&self) -> Result<Vec<MagitJointAuditRecord>, String> {
        self.joint_audits
            .read()
            .map(|g| g.clone())
            .map_err(|_| "magit joint_audits lock poisoned".to_owned())
    }

    /// Computes a fresh authoritative `MagitSnapshot` from `jj` / Git fused with
    /// real Lambda Aitia gRPC `AuditDiffDefense` findings and Human-AI audit records.
    pub async fn refresh_snapshot(&self) -> Result<MagitSnapshot, String> {
        self.refresh_snapshot_for(None).await
    }

    /// Computes a fresh authoritative `MagitSnapshot` for `repo_override` (if provided)
    /// or the bridge's default `workspace_root`, discovering the live Git/jj worktree.
    pub async fn refresh_snapshot_for(
        &self,
        repo_override: Option<&Path>,
    ) -> Result<MagitSnapshot, String> {
        let target_dir = match repo_override {
            Some(p) => confine_magit_subpath(&self.workspace_root, p, "repo_override")?,
            None => self.workspace_root.clone(),
        };
        let engine = MagitEngine::discover(&target_dir)
            .await
            .map_err(|e| e.to_string())?;
        let rev = self.revision.fetch_add(1, Ordering::Relaxed) + 1;
        let aitia_report = self
            .aitia_client
            .audit_diff_defense(engine.repo_root(), "HEAD")
            .await;
        let joints = self.current_joint_audits()?;
        let snap = engine
            .snapshot_with_evidence(rev, &aitia_report, &joints)
            .await
            .map_err(|e| e.to_string())?;
        if let Ok(mut guard) = self.cached_snapshot.write()
            && repo_override.is_none()
        {
            *guard = Some(snap.clone());
        }
        self.snapshot_cache.insert_keys(
            [target_dir.to_path_buf(), engine.repo_root().to_path_buf()],
            snap.clone(),
        );
        Ok(snap)
    }

    /// Parses and executes a `magit.*` declarative UI command through `MagitEngine`
    /// (including hunk-level stage/unstage/discard and joint audit recording).
    /// Returns `Ok(None)` when `raw_command` is not a `magit.*` command.
    pub async fn execute_ui_command(
        &self,
        raw_command: &str,
    ) -> Result<Option<(MagitActionReceipt, MagitSnapshot, GraphTrajectoryEvent)>, String> {
        let cmd = raw_command.trim();
        if !cmd.starts_with("magit.") {
            return Ok(None);
        }

        // Pure read-only progressive FunFlow review step (RFC 0008 / RFC 0026).
        // Never mutates Git/jj and always preserves actionAuthorized=false.
        if cmd == "magit.aitia.review" || cmd.starts_with("magit.aitia.review ") {
            let vault_dir = cmd
                .strip_prefix("magit.aitia.review")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let review = self
                .run_progressive_review_for(None, vault_dir.as_deref())
                .await?;
            let snap = self.refresh_snapshot().await?;
            let receipt = MagitActionReceipt {
                action: "magit.aitia.review".to_owned(),
                backend: snap.backend,
                ok: true,
                summary: format!(
                    "ASCENT choice={} worlds={} admissible={} cas_hit={} open_obligations={}",
                    review.choice_status,
                    review.world_count,
                    review.admissible,
                    review.shared_prefix_cas_hit,
                    review.open_obligations.len(),
                ),
                op_id_before: snap.aitia.op_id.clone(),
                op_id_after: snap.aitia.op_id.clone(),
                commit_sha: snap.head_sha.clone(),
                aitia_evidence_id: format!("aitia-review:{}", review.context_digest),
                requires_gate: review.human_disposition_required,
            };
            if let Ok(mut guard) = self.last_receipt.write() {
                *guard = Some(receipt.clone());
            }
            let traj = receipt_to_trajectory_event(&receipt, &snap);
            return Ok(Some((receipt, snap, traj)));
        }

        // Resolve hunk-level commands against the cached (or freshly refreshed) snapshot.
        let action = if let Some(hunk_id) = cmd.strip_prefix("magit.stage-hunk ") {
            let hunk = self.resolve_hunk(hunk_id.trim()).await?;
            MagitAction::StageHunk {
                path: hunk.file_path.clone(),
                patch: build_single_hunk_patch(&hunk),
            }
        } else if let Some(hunk_id) = cmd.strip_prefix("magit.unstage-hunk ") {
            let hunk = self.resolve_hunk(hunk_id.trim()).await?;
            MagitAction::UnstageHunk {
                path: hunk.file_path.clone(),
                patch: build_single_hunk_patch(&hunk),
            }
        } else if let Some(hunk_id) = cmd.strip_prefix("magit.discard-hunk ") {
            let hunk = self.resolve_hunk(hunk_id.trim()).await?;
            MagitAction::DiscardHunk {
                path: hunk.file_path.clone(),
                patch: build_single_hunk_patch(&hunk),
            }
        } else {
            let Some(parsed) = parse_magit_ui_command(cmd)? else {
                return Ok(None);
            };
            parsed
        };

        if let MagitAction::RecordJointAudit {
            ref hunk_id,
            ref actor,
            ref verdict,
            ref rationale,
        } = action
        {
            let digest = self
                .cached_snapshot()
                .and_then(|s| s.aitia.aitia_report_digest);
            if let Ok(mut guard) = self.joint_audits.write() {
                guard.retain(|r| !(r.hunk_id == *hunk_id && r.actor == *actor));
                if verdict != "unreviewed" {
                    guard.push(MagitJointAuditRecord {
                        hunk_id: hunk_id.clone(),
                        actor: actor.clone(),
                        verdict: verdict.clone(),
                        rationale: rationale.clone(),
                        context_digest: digest,
                    });
                    if guard.len() > MAX_JOINT_AUDITS {
                        let excess = guard.len() - MAX_JOINT_AUDITS;
                        guard.drain(0..excess);
                    }
                }
            }
        }

        let engine = MagitEngine::discover(&self.workspace_root)
            .await
            .map_err(|e| e.to_string())?;
        let receipt = engine.execute(action).await.map_err(|e| e.to_string())?;
        let snap = self.refresh_snapshot().await?;
        if let Ok(mut guard) = self.last_receipt.write() {
            *guard = Some(receipt.clone());
        }
        let traj = receipt_to_trajectory_event(&receipt, &snap);
        Ok(Some((receipt, snap, traj)))
    }

    async fn resolve_hunk(&self, hunk_id: &str) -> Result<MagitDiffHunk, String> {
        if hunk_id.is_empty() {
            return Err("hunk command requires a non-empty hunk_id".to_owned());
        }
        let snap = match self.cached_snapshot() {
            Some(s) => s,
            None => self.refresh_snapshot().await?,
        };
        for list in [&snap.conflicts, &snap.unstaged, &snap.staged] {
            for f in list {
                for h in &f.hunks {
                    if h.hunk_id == hunk_id {
                        return Ok(h.clone());
                    }
                }
            }
        }
        Err(format!("hunk {hunk_id:?} not found in current snapshot"))
    }

    /// Projects a `MagitSnapshot` (plus optional latest mutation receipt) into
    /// structured `GraphRecordView` rows for `ProjectionQueryService::query_project_graph`.
    pub fn project_snapshot(
        snap: &MagitSnapshot,
        receipt: Option<&MagitActionReceipt>,
    ) -> Vec<GraphRecordView> {
        Self::project_snapshot_with_review(snap, receipt, None)
    }

    /// Projects a `MagitSnapshot`, optional mutation receipt, and optional RFC 0008 /
    /// RFC 0026 `AitiaProgressiveReviewSnapshot` into structured `GraphRecordView` rows.
    pub fn project_snapshot_with_review(
        snap: &MagitSnapshot,
        receipt: Option<&MagitActionReceipt>,
        review: Option<&AitiaProgressiveReviewSnapshot>,
    ) -> Vec<GraphRecordView> {
        let mut records = Vec::new();

        // 1. Repository head, upstream, tag & REAL Lambda Aitia gRPC telemetry.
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

        records.push(GraphRecordView {
            record_id: format!("magit-head:r{}", snap.revision),
            surface: GraphVisibleSurface::Workspace as i32,
            kind: "magit.head".to_owned(),
            title: snap.repo_name.clone(),
            summary: snap.head_description.clone(),
            source_path: Some(snap.repo_root.clone()),
            start_line: None,
            end_line: None,
            facets: head_facets,
        });

        // 2. Latest mutation receipt.
        if let Some(r) = receipt {
            let mut rf = HashMap::new();
            rf.insert(
                "ok".to_owned(),
                if r.ok { "true" } else { "false" }.to_owned(),
            );
            rf.insert("aitia_evidence_id".to_owned(), r.aitia_evidence_id.clone());
            if let Some(ref before) = r.op_id_before {
                rf.insert("op_id_before".to_owned(), before.as_str().to_owned());
            }
            if let Some(ref after) = r.op_id_after {
                rf.insert("op_id_after".to_owned(), after.as_str().to_owned());
            }
            records.push(GraphRecordView {
                record_id: format!("magit-receipt:{}", r.aitia_evidence_id),
                surface: GraphVisibleSurface::Evidence as i32,
                kind: "magit.receipt".to_owned(),
                title: r.action.clone(),
                summary: r.summary.clone(),
                source_path: Some(snap.repo_root.clone()),
                start_line: None,
                end_line: None,
                facets: rf,
            });
        }

        // 3. Lambda Aitia causal evidence binding record.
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
        records.push(GraphRecordView {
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
        });

        // 4. Changed files & parsed diff hunks with cited evidence chains.
        for file in snap
            .conflicts
            .iter()
            .chain(snap.unstaged.iter())
            .chain(snap.staged.iter())
            .chain(snap.untracked.iter())
        {
            push_file_records(&mut records, file);
        }

        // 5. Git Stashes (`magit-insert-stashes`).
        for (idx, st) in snap.stashes.iter().enumerate() {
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

        // 6. Unpushed & Unpulled commits (`magit-status.el`).
        for (idx, entry) in snap.unpushed.iter().enumerate() {
            push_log_record(&mut records, "magit.unpushed", idx, entry);
        }
        for (idx, entry) in snap.unpulled.iter().enumerate() {
            push_log_record(&mut records, "magit.unpulled", idx, entry);
        }

        // 7. Recent commits / jj changes.
        for (idx, entry) in snap.recent_log.iter().enumerate() {
            push_log_record(&mut records, "magit.log", idx, entry);
        }

        // 8. Jujutsu operation log entries.
        for (idx, op) in snap.op_log.iter().enumerate() {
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

        // 9. Optional RFC 0008 / RFC 0026 progressive FunFlow review & formal vault overlays.
        if let Some(rev) = review {
            records.extend(Self::project_progressive_review(rev, &snap.repo_root));
        }

        records
    }

    /// Projects a verified zero-authority `AitiaProgressiveReviewSnapshot` into read-only
    /// `GraphRecordView` rows for the Magit human disposition panel (zero `.proto` changes).
    pub fn project_progressive_review(
        review: &AitiaProgressiveReviewSnapshot,
        repo_root: &str,
    ) -> Vec<GraphRecordView> {
        let mut records = Vec::new();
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

        records.push(GraphRecordView {
            record_id: format!("aitia-review:{}", review.context_digest),
            surface: GraphVisibleSurface::Evidence as i32,
            kind: "aitia.review.step".to_owned(),
            title: format!(
                "Aitia FunFlow Review · {} (worlds={})",
                review.choice_status, review.world_count
            ),
            summary: format!(
                "admissible={}, actionAuthorized=false, openObligations=[{}]",
                review.admissible,
                review.open_obligations.join(", ")
            ),
            source_path: Some(repo_root.to_owned()),
            start_line: None,
            end_line: None,
            facets: rf,
        });

        for overlay in [&review.quint_overlay, &review.lean_overlay]
            .into_iter()
            .flatten()
        {
            records.push(project_overlay_record(overlay, repo_root));
        }

        for rec in &review.recommended_formal_models {
            let mut mf = HashMap::new();
            mf.insert("model_id".to_owned(), rec.model_id.clone());
            mf.insert("tool".to_owned(), rec.tool.clone());
            mf.insert("library".to_owned(), rec.library.clone());
            records.push(GraphRecordView {
                record_id: format!("aitia-formal-rec:{}:{}", rec.tool, rec.model_id),
                surface: GraphVisibleSurface::Evidence as i32,
                kind: "aitia.formal.recommendation".to_owned(),
                title: format!("{} ({})", rec.model_id, rec.tool),
                summary: rec.rationale.clone(),
                source_path: Some(repo_root.to_owned()),
                start_line: None,
                end_line: None,
                facets: mf,
            });
        }

        records
    }

    /// Converts a `MagitSnapshot` into the streaming `WorkspaceDiffSnapshot` proto.
    pub fn to_workspace_diff_snapshot(snap: &MagitSnapshot) -> WorkspaceDiffSnapshot {
        let mut files = Vec::new();
        for f in snap
            .conflicts
            .iter()
            .chain(snap.staged.iter())
            .chain(snap.unstaged.iter())
            .chain(snap.untracked.iter())
        {
            files.push(FileDiffEntry {
                path: f.path.clone(),
                status: f.status_code.clone(),
                added_lines: f.added,
                removed_lines: f.removed,
                diff_artifact: None,
            });
        }
        WorkspaceDiffSnapshot {
            revision: snap.revision.max(1),
            branch: snap.branch.clone(),
            files,
        }
    }
}

#[tonic::async_trait]
impl PackageBridge for WorkspaceMagitBridge {
    fn namespace(&self) -> &'static str {
        "magit"
    }

    fn owner_id(&self) -> &'static str {
        "marlin.magit"
    }

    fn prewarm(&self) {
        self.spawn_prewarm();
    }

    async fn query(
        &self,
        verb: &str,
        arg: Option<&str>,
        _raw_query: &str,
    ) -> Result<Vec<GraphRecordView>, String> {
        let repo_override = arg.map(PathBuf::from);
        if verb == "aitia-review" {
            let review = if let Some(ref repo) = repo_override {
                self.run_progressive_review_for(Some(repo.as_path()), None)
                    .await
                    .map_err(|err| format!("aitia review error: {err}"))?
            } else if let Some(cached) = self.latest_progressive_review() {
                cached
            } else {
                self.run_progressive_review_for(None, None)
                    .await
                    .map_err(|err| format!("aitia review error: {err}"))?
            };
            let root_str = repo_override
                .as_deref()
                .unwrap_or_else(|| self.workspace_root())
                .to_string_lossy()
                .into_owned();
            return Ok(Self::project_progressive_review(&review, &root_str));
        }

        let force_refresh = verb == "refresh";
        let snap = self
            .snapshot_fast_for(repo_override.as_deref(), force_refresh)
            .await
            .map_err(|err| format!("magit snapshot error: {err}"))?;
        let receipt = self.last_receipt();
        let review = self.latest_progressive_review();
        Ok(Self::project_snapshot_with_review(
            &snap,
            receipt.as_ref(),
            review.as_ref(),
        ))
    }

    async fn execute_command(
        &self,
        raw_command: &str,
    ) -> Result<Option<BridgeCommandOutcome>, String> {
        let Some((receipt, _snap, traj)) = self.execute_ui_command(raw_command).await? else {
            return Ok(None);
        };
        Ok(Some(BridgeCommandOutcome {
            ok: receipt.ok,
            summary: receipt.summary,
            owner_id: self.owner_id().to_owned(),
            trajectory: Some(traj),
        }))
    }

    async fn workspace_diff(&self) -> Option<WorkspaceDiffSnapshot> {
        let snap = self.snapshot_fast_for(None, false).await.ok()?;
        Some(Self::to_workspace_diff_snapshot(&snap))
    }
}

