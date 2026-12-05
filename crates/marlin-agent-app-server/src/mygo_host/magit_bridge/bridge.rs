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
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use super::projection::{
    parse_magit_ui_command, project_aitia_evidence_record, project_formal_recommendation_record,
    project_head_record, project_overlay_record, project_receipt_record,
    project_review_step_record, push_file_records, push_log_record, push_oplog_records,
    push_repro_witness_records, push_stash_records, receipt_to_trajectory_event,
};
use crate::mygo_host::bridge_framework::{BridgeCommandOutcome, PackageBridge, SwrCache};

use marlin_agent_gitops::magit::{
    AitiaMarlinGrpcClient, AitiaProgressiveReviewSnapshot, AitiaStepReviewRequest, MagitAction,
    MagitActionReceipt, MagitDiffHunk, MagitEngine, MagitJointAuditRecord, MagitSnapshot,
    build_single_hunk_patch,
};

use crate::wire::marlin::projection::v1::{
    FileDiffEntry, GraphRecordView, GraphTrajectoryEvent, WorkspaceDiffSnapshot,
};

const MAGIT_SNAPSHOT_TTL: Duration = Duration::from_secs(3);
const MAX_JOINT_AUDITS: usize = 512;

fn confine_magit_subpath(
    workspace_root: &Path,
    target: &Path,
    label: &str,
) -> Result<PathBuf, String> {
    let raw = target.to_string_lossy();
    if raw.chars().any(char::is_control) {
        return Err(format!(
            "magit {label} contains forbidden control characters"
        ));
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

type OpenEdbSummaryProvider = Arc<dyn Fn(&Path) -> Option<String> + Send + Sync>;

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
    open_edb_summary_provider: Option<OpenEdbSummaryProvider>,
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
            open_edb_summary_provider: None,
        }
    }

    /// Attaches an ASP `semantic-open-edb.v1` summary provider so `magit.aitia.review`
    /// automatically attaches live concurrency/security signals to `StepReview.openEdbSummary`.
    #[must_use]
    pub fn with_open_edb_summary_provider<F>(mut self, provider: F) -> Self
    where
        F: Fn(&Path) -> Option<String> + Send + Sync + 'static,
    {
        self.open_edb_summary_provider = Some(Arc::new(provider));
        self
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
            Some(p) => Some(confine_magit_subpath(
                &self.workspace_root,
                p,
                "repo_override",
            )?),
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
        let open_edb_summary = self
            .open_edb_summary_provider
            .as_ref()
            .and_then(|provider| provider(engine.repo_root()));
        let req = AitiaStepReviewRequest {
            repo_dir: engine.repo_root().to_path_buf(),
            base_ref: "HEAD".to_owned(),
            vault_dir: confined_vault,
            open_edb_summary,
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
        if cmd == "magit.aitia.review" || cmd.starts_with("magit.aitia.review ") {
            return self.execute_aitia_review_command(cmd).await.map(Some);
        }
        let Some(action) = self.resolve_magit_action(cmd).await? else {
            return Ok(None);
        };
        self.record_joint_audit_if_needed(&action);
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

    async fn execute_aitia_review_command(
        &self,
        cmd: &str,
    ) -> Result<(MagitActionReceipt, MagitSnapshot, GraphTrajectoryEvent), String> {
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
                "ASCENT choice={} worlds={} admissible={} cas_hit={} open_obligations={} confirmed_witnesses={}",
                review.choice_status,
                review.world_count,
                review.admissible,
                review.shared_prefix_cas_hit,
                review.open_obligations.len(),
                review.confirmed_repro_witnesses.len(),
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
        Ok((receipt, snap, traj))
    }

    async fn resolve_magit_action(&self, cmd: &str) -> Result<Option<MagitAction>, String> {
        if let Some(hunk_id) = cmd.strip_prefix("magit.stage-hunk ") {
            let hunk = self.resolve_hunk(hunk_id.trim()).await?;
            return Ok(Some(MagitAction::StageHunk {
                path: hunk.file_path.clone(),
                patch: build_single_hunk_patch(&hunk),
            }));
        }
        if let Some(hunk_id) = cmd.strip_prefix("magit.unstage-hunk ") {
            let hunk = self.resolve_hunk(hunk_id.trim()).await?;
            return Ok(Some(MagitAction::UnstageHunk {
                path: hunk.file_path.clone(),
                patch: build_single_hunk_patch(&hunk),
            }));
        }
        if let Some(hunk_id) = cmd.strip_prefix("magit.discard-hunk ") {
            let hunk = self.resolve_hunk(hunk_id.trim()).await?;
            return Ok(Some(MagitAction::DiscardHunk {
                path: hunk.file_path.clone(),
                patch: build_single_hunk_patch(&hunk),
            }));
        }
        parse_magit_ui_command(cmd)
    }

    fn record_joint_audit_if_needed(&self, action: &MagitAction) {
        let MagitAction::RecordJointAudit {
            hunk_id,
            actor,
            verdict,
            rationale,
        } = action
        else {
            return;
        };
        let digest = self
            .cached_snapshot()
            .and_then(|s| s.aitia.aitia_report_digest);
        let Ok(mut guard) = self.joint_audits.write() else {
            return;
        };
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

    async fn resolve_hunk(&self, hunk_id: &str) -> Result<MagitDiffHunk, String> {
        if hunk_id.is_empty() {
            return Err("hunk command requires a non-empty hunk_id".to_owned());
        }
        let snap = match self.cached_snapshot() {
            Some(s) => s,
            None => self.refresh_snapshot().await?,
        };
        [&snap.conflicts, &snap.unstaged, &snap.staged]
            .into_iter()
            .flat_map(|files| files.iter())
            .flat_map(|file| file.hunks.iter())
            .find(|hunk| hunk.hunk_id == hunk_id)
            .cloned()
            .ok_or_else(|| format!("hunk {hunk_id:?} not found in current snapshot"))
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
        records.push(project_head_record(snap));
        if let Some(r) = receipt {
            records.push(project_receipt_record(r, &snap.repo_root));
        }
        records.push(project_aitia_evidence_record(snap));
        for file in snap
            .conflicts
            .iter()
            .chain(snap.unstaged.iter())
            .chain(snap.staged.iter())
            .chain(snap.untracked.iter())
        {
            push_file_records(&mut records, file);
        }
        push_stash_records(&mut records, &snap.stashes);
        for (idx, entry) in snap.unpushed.iter().enumerate() {
            push_log_record(&mut records, "magit.unpushed", idx, entry);
        }
        for (idx, entry) in snap.unpulled.iter().enumerate() {
            push_log_record(&mut records, "magit.unpulled", idx, entry);
        }
        for (idx, entry) in snap.recent_log.iter().enumerate() {
            push_log_record(&mut records, "magit.log", idx, entry);
        }
        push_oplog_records(&mut records, &snap.op_log);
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
        let mut records = vec![project_review_step_record(review, repo_root)];
        for overlay in [&review.quint_overlay, &review.lean_overlay]
            .into_iter()
            .flatten()
        {
            records.push(project_overlay_record(overlay, repo_root));
        }
        records.extend(
            review
                .recommended_formal_models
                .iter()
                .map(|rec| project_formal_recommendation_record(rec, repo_root)),
        );
        push_repro_witness_records(&mut records, review, repo_root);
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
