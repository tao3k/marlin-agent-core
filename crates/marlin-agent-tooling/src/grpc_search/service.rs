// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Single authoritative `marlin.search.v1.SearchGateway` tonic gRPC service.
//!
//! Owns all three search tiers (L0 RAM brute/outline/read, L1 `:gerbil-ascent`,
//! L2 Dusa finite-choice), Scheme `evidence-chain.ss` M1 harvesting, Turn-1
//! Recency-Peak self-teaching, and Turn-2+ `compact_mode` unloading in one
//! server-side state machine. Clients are purely thin tonic RPC callers.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use marlin_agent_runtime::RuntimeContext;
use marlin_agent_search_engine::{
    SearchDslExecutionMode, SearchDslSessionId, SearchDslSessionRunner, SearchDslStructuredResult,
    SearchPlanProjectionError,
};
use tonic::{Request, Response, Status};

use crate::SharedWorkspaceSearchIndex;
use crate::brute_search::{execute_l0_search, parse_read_file_form};
use crate::search_scheduler::SearchQueryTier;

use super::frontier::SessionFrontierState;
use super::index_handle::SearchGatewayIndexHandle;
use super::kontinuum_bridge::{
    ConsultationCapability, ConsultationRouteRequest, ConsultationRouteResponse,
    KontinuumBridgeError, KontinuumGraphKvHttpClient, ReconcileInvalidationsRequest,
    ReconcileReclaimResponse,
};
use super::consult_pipeline::AsyncFrontierConsultPipeline;
use super::frontier_adapter::{AnthropicFrontierConsultClient, EpochCompactionGovernor};
use super::grounded_executor::GroundedConsultationExecutor;
use super::grounding_gate::VerbatimEvidenceGrounder;
use super::peer_coordinator::{BridgeDriftMetrics, PeerSessionCoordinator};
use super::structural_drift::{WorkspaceDriftReconcileReport, WorkspaceStructuralSnapshot};
use super::proto::search_gateway_server::SearchGateway;
use super::proto::{
    EvidenceFrontier, GetToolSchemaRequest, GetToolSchemaResponse, ResetSessionRequest,
    ResetSessionResponse, SearchStepRequest, SearchStepResponse, ToolSchemaEntry,
};

const DEFAULT_OUTPUT_LIMIT: usize = 65_536;
const MAX_ACTIVE_SESSIONS: usize = 32;

#[derive(Default)]
struct SessionRegistry {
    access_seq: u64,
    entries: HashMap<String, SessionFrontierState>,
}

impl SessionRegistry {
    fn get_or_insert_mut(&mut self, logical_id: &str) -> &mut SessionFrontierState {
        self.access_seq = self.access_seq.saturating_add(1);
        let seq = self.access_seq;
        if !self.entries.contains_key(logical_id)
            && self.entries.len() >= MAX_ACTIVE_SESSIONS
            && let Some(evict_key) = self
                .entries
                .iter()
                .min_by_key(|(_, state)| state.last_used_seq)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&evict_key);
        }
        let state = self
            .entries
            .entry(logical_id.to_owned())
            .or_insert_with(|| SessionFrontierState::new(logical_id, seq));
        state.last_used_seq = seq;
        state
    }

    fn remove(&mut self, logical_id: &str) -> bool {
        self.entries.remove(logical_id).is_some()
    }
}

/// Boxed future returned by an [`AsyncSearchDslSessionRunner`].
pub type AsyncSearchDslSessionFuture = Pin<
    Box<dyn Future<Output = Result<SearchDslStructuredResult, SearchPlanProjectionError>> + Send>,
>;

/// Non-blocking session-scoped Search DSL runner (used by thread-affine Scheme
/// VM hosts such as the TUI's priority-isolated mailbox without blocking Tokio).
pub type AsyncSearchDslSessionRunner = Arc<
    dyn Fn(
            SharedWorkspaceSearchIndex,
            String,
            usize,
            SearchQueryTier,
            SearchDslSessionId,
        ) -> AsyncSearchDslSessionFuture
        + Send
        + Sync,
>;

#[derive(Clone)]
enum SearchGatewayDslBackend {
    Blocking(SearchDslSessionRunner),
    Async(AsyncSearchDslSessionRunner),
}

/// Request forwarding a gRPC search session's live [`EvidenceFrontier`] to
/// Kontinuum's `/v1/graph-kv/consult` decoupled consultation gateway.
#[derive(Clone, Debug)]
pub struct SessionConsultationRequest<'a> {
    pub session_id: &'a SearchDslSessionId,
    pub capability: ConsultationCapability,
    pub requires_repo_context: bool,
    pub distilled_ready: bool,
    pub focus_slices: &'a [String],
    pub raw_bytes: usize,
}

/// Authoritative tonic gRPC implementation of `marlin.search.v1.SearchGateway`.
#[derive(Clone)]
pub struct SearchGatewayService {
    index_handle: SearchGatewayIndexHandle,
    tool_schemas: Arc<Vec<ToolSchemaEntry>>,
    dsl_backend: SearchGatewayDslBackend,
    runtime_context: RuntimeContext,
    sessions: Arc<Mutex<SessionRegistry>>,
    kontinuum_bridge: Option<KontinuumGraphKvHttpClient>,
    structural_baseline: Arc<Mutex<Option<WorkspaceStructuralSnapshot>>>,
    drift_metrics: Arc<Mutex<BridgeDriftMetrics>>,
}

impl SearchGatewayService {
    /// Construct a new single-owner search gRPC service over `index`,
    /// `tool_schemas`, `dsl_session_runner`, and `runtime_context`.
    #[must_use]
    pub fn new(
        index: SharedWorkspaceSearchIndex,
        tool_schemas: Vec<ToolSchemaEntry>,
        dsl_session_runner: SearchDslSessionRunner,
        runtime_context: RuntimeContext,
    ) -> Self {
        Self {
            index_handle: SearchGatewayIndexHandle::from_index(index),
            tool_schemas: Arc::new(tool_schemas),
            dsl_backend: SearchGatewayDslBackend::Blocking(dsl_session_runner),
            runtime_context,
            sessions: Arc::new(Mutex::new(SessionRegistry::default())),
            kontinuum_bridge: None,
            structural_baseline: Arc::new(Mutex::new(None)),
            drift_metrics: Arc::new(Mutex::new(BridgeDriftMetrics::default())),
        }
    }

    /// Construct a search gRPC service over an explicit [`SearchGatewayIndexHandle`]
    /// and blocking [`SearchDslSessionRunner`].
    #[must_use]
    pub fn with_index_handle(
        index_handle: SearchGatewayIndexHandle,
        tool_schemas: Vec<ToolSchemaEntry>,
        dsl_session_runner: SearchDslSessionRunner,
        runtime_context: RuntimeContext,
    ) -> Self {
        Self {
            index_handle,
            tool_schemas: Arc::new(tool_schemas),
            dsl_backend: SearchGatewayDslBackend::Blocking(dsl_session_runner),
            runtime_context,
            sessions: Arc::new(Mutex::new(SessionRegistry::default())),
            kontinuum_bridge: None,
            structural_baseline: Arc::new(Mutex::new(None)),
            drift_metrics: Arc::new(Mutex::new(BridgeDriftMetrics::default())),
        }
    }

    /// Construct a search gRPC service over a lazily attached
    /// [`SearchGatewayIndexHandle`] and non-blocking [`AsyncSearchDslSessionRunner`].
    #[must_use]
    pub fn with_lazy_async_runner(
        index_handle: SearchGatewayIndexHandle,
        tool_schemas: Vec<ToolSchemaEntry>,
        async_session_runner: AsyncSearchDslSessionRunner,
        runtime_context: RuntimeContext,
    ) -> Self {
        Self {
            index_handle,
            tool_schemas: Arc::new(tool_schemas),
            dsl_backend: SearchGatewayDslBackend::Async(async_session_runner),
            runtime_context,
            sessions: Arc::new(Mutex::new(SessionRegistry::default())),
            kontinuum_bridge: None,
            structural_baseline: Arc::new(Mutex::new(None)),
            drift_metrics: Arc::new(Mutex::new(BridgeDriftMetrics::default())),
        }
    }

    /// Attach an optional loopback [`KontinuumGraphKvHttpClient`] for native
    /// `/v1/graph-kv/{consult,reconcile}` dispatch.
    #[must_use]
    pub fn with_kontinuum_bridge(mut self, client: KontinuumGraphKvHttpClient) -> Self {
        self.kontinuum_bridge = Some(client);
        self
    }

    /// Attach a Kontinuum loopback bridge when `KONTINUUM_GRAPH_KV_URL` is present
    /// in the process environment. Leaves the bridge disabled if unset, and fails
    /// closed on malformed, non-loopback, or inconsistent environment values.
    pub fn with_kontinuum_bridge_from_env(mut self) -> Result<Self, KontinuumBridgeError> {
        self.kontinuum_bridge = KontinuumGraphKvHttpClient::from_env()?;
        Ok(self)
    }

    /// Returns the attached Kontinuum bridge client, if configured.
    #[must_use]
    pub fn kontinuum_bridge(&self) -> Option<&KontinuumGraphKvHttpClient> {
        self.kontinuum_bridge.as_ref()
    }

    /// Returns a typed [`PeerSessionCoordinator`] bound to this service's Kontinuum bridge.
    /// Fails closed if no bridge is configured.
    pub fn peer_coordinator(&self) -> Result<PeerSessionCoordinator, KontinuumBridgeError> {
        let client = self.kontinuum_bridge.as_ref().ok_or_else(|| {
            KontinuumBridgeError::Protocol(
                "Kontinuum bridge is not configured on SearchGatewayService".to_owned(),
            )
        })?;
        Ok(PeerSessionCoordinator::new(client.clone()))
    }

    /// Returns a typed [`AsyncFrontierConsultPipeline`] bound to this service's Kontinuum bridge.
    /// Fails closed if no bridge is configured.
    pub fn consult_pipeline(&self) -> Result<AsyncFrontierConsultPipeline, KontinuumBridgeError> {
        let client = self.kontinuum_bridge.as_ref().ok_or_else(|| {
            KontinuumBridgeError::Protocol(
                "Kontinuum bridge is not configured on SearchGatewayService".to_owned(),
            )
        })?;
        Ok(AsyncFrontierConsultPipeline::new(client.clone()))
    }

    /// Returns a typed [`EpochCompactionGovernor`] enforcing sound `M2 -> M1`
    /// oracle promotion and dynamic `R*` epoch compaction on Kontinuum.
    /// Fails closed if no bridge is configured.
    pub fn epoch_compaction_governor(
        &self,
    ) -> Result<EpochCompactionGovernor, KontinuumBridgeError> {
        Ok(EpochCompactionGovernor::new(self.peer_coordinator()?))
    }

    /// Returns a deterministic [`VerbatimEvidenceGrounder`] that verifies local
    /// synthesis outputs against immutable source spans and forces raw-evidence
    /// pull-through on any missing critical fact or recall deficit.
    #[must_use]
    pub fn grounding_verifier(&self) -> VerbatimEvidenceGrounder {
        VerbatimEvidenceGrounder::new()
    }

    /// Constructs a closed-loop [`GroundedConsultationExecutor`] connecting
    /// difficulty routing, verbatim critical-fact grounding, live Frontier
    /// consultation, Anti-LWW epoch-fenced writeback, oracle promotion, and
    /// dynamic `R*` compaction over this service's attached Kontinuum bridge.
    /// Fails closed if no Kontinuum bridge is attached.
    pub fn grounded_executor(
        &self,
        frontier: AnthropicFrontierConsultClient,
    ) -> Result<GroundedConsultationExecutor, KontinuumBridgeError> {
        Ok(GroundedConsultationExecutor::new(
            self.peer_coordinator()?,
            self.consult_pipeline()?,
            self.epoch_compaction_governor()?,
            self.grounding_verifier(),
            frontier,
        ))
    }

    /// Convenience constructor reading live Frontier credentials from process
    /// environment via [`AnthropicFrontierConsultClient::from_env`]. Fails
    /// closed on any missing or invalid bridge or Frontier configuration.
    pub fn grounded_executor_from_env(
        &self,
    ) -> Result<GroundedConsultationExecutor, KontinuumBridgeError> {
        let frontier = AnthropicFrontierConsultClient::from_env()?;
        self.grounded_executor(frontier)
    }

    /// Snapshots automated structural-drift reconciliation telemetry counters.
    /// Fails closed if the telemetry lock is poisoned.
    pub fn bridge_drift_metrics(&self) -> Result<BridgeDriftMetrics, KontinuumBridgeError> {
        let guard = self.drift_metrics.lock().map_err(|_| {
            KontinuumBridgeError::Protocol("drift metrics mutex poisoned".to_owned())
        })?;
        Ok(guard.clone())
    }

    /// Captures and stores the current resident index's structural Open EDB baseline.
    /// Fails closed if no resident index is attached or the index lock is poisoned.
    pub fn snapshot_workspace_structural_baseline(
        &self,
    ) -> Result<WorkspaceStructuralSnapshot, KontinuumBridgeError> {
        let snapshot = self.capture_current_structural_snapshot()?;
        let mut baseline = self.structural_baseline.lock().map_err(|_| {
            KontinuumBridgeError::Protocol("structural baseline mutex poisoned".to_owned())
        })?;
        *baseline = Some(snapshot.clone());
        Ok(snapshot)
    }

    fn capture_current_structural_snapshot(
        &self,
    ) -> Result<WorkspaceStructuralSnapshot, KontinuumBridgeError> {
        let shared = self.index_handle.current().ok_or_else(|| {
            KontinuumBridgeError::Protocol(
                "resident WorkspaceSearchIndex is not attached".to_owned(),
            )
        })?;
        let guard = shared.read().map_err(|_| {
            KontinuumBridgeError::Protocol("resident WorkspaceSearchIndex lock poisoned".to_owned())
        })?;
        Ok(WorkspaceStructuralSnapshot::capture(&guard))
    }

    /// Synchronizes the resident workspace index from `workspace`, classifies raw vs
    /// structural Open EDB drift against the stored baseline, and pushes ONLY
    /// structurally drifted paths to Kontinuum `POST /v1/graph-kv/reconcile`.
    ///
    /// Comment/whitespace-only edits update the baseline's `generation_digest` and
    /// emit zero Kontinuum invalidation RPCs (`reclaim: None`). Fails closed if
    /// no bridge is attached or no resident index is available.
    pub async fn sync_and_reconcile_structural_drift(
        &self,
        workspace: &Path,
    ) -> Result<WorkspaceDriftReconcileReport, KontinuumBridgeError> {
        let client = self.kontinuum_bridge.as_ref().ok_or_else(|| {
            KontinuumBridgeError::Protocol(
                "Kontinuum bridge is not configured on SearchGatewayService".to_owned(),
            )
        })?;
        let previous = {
            let mut baseline = self.structural_baseline.lock().map_err(|_| {
                KontinuumBridgeError::Protocol("structural baseline mutex poisoned".to_owned())
            })?;
            match baseline.as_ref() {
                Some(snap) => snap.clone(),
                None => {
                    let captured = self.capture_current_structural_snapshot()?;
                    *baseline = Some(captured.clone());
                    captured
                }
            }
        };

        let handle = self.index_handle.clone();
        let workspace_buf = workspace.to_path_buf();
        let _changed = self
            .runtime_context
            .spawn_blocking(move || handle.sync_from_disk_and_persist(&workspace_buf))
            .join()
            .await
            .map_err(|e| KontinuumBridgeError::Io(format!("workspace sync task failed: {e}")))?;

        let current = self.capture_current_structural_snapshot()?;
        let drift = previous.diff_structural_drift(&current);

        let reclaim = if drift.structural_drifted_paths.is_empty() {
            let mut metrics = self.drift_metrics.lock().map_err(|_| {
                KontinuumBridgeError::Protocol("drift metrics mutex poisoned".to_owned())
            })?;
            metrics.sync_checks = metrics.sync_checks.saturating_add(1);
            if drift.raw_content_changed {
                metrics.comment_only_skips = metrics.comment_only_skips.saturating_add(1);
            }
            None
        } else {
            match client
                .reconcile_invalidations(&ReconcileInvalidationsRequest {
                    invalidated_claims: &[],
                    structural_drifted: &drift.structural_drifted_paths,
                    neg_expansions: &[],
                    kv_rejected: &[],
                })
                .await
            {
                Ok(resp) => {
                    let mut metrics = self.drift_metrics.lock().map_err(|_| {
                        KontinuumBridgeError::Protocol("drift metrics mutex poisoned".to_owned())
                    })?;
                    metrics.sync_checks = metrics.sync_checks.saturating_add(1);
                    metrics.structural_reconciles_pushed =
                        metrics.structural_reconciles_pushed.saturating_add(1);
                    metrics.total_slabs_freed = metrics
                        .total_slabs_freed
                        .saturating_add(resp.freed_slabs as u64);
                    Some(resp)
                }
                Err(err) => {
                    if let Ok(mut metrics) = self.drift_metrics.lock() {
                        metrics.sync_checks = metrics.sync_checks.saturating_add(1);
                        metrics.reconcile_errors = metrics.reconcile_errors.saturating_add(1);
                        metrics.last_error = Some(err.to_string());
                    }
                    // Do NOT advance baseline on reconcile error so retries never drop drift.
                    return Err(err);
                }
            }
        };

        let mut baseline = self.structural_baseline.lock().map_err(|_| {
            KontinuumBridgeError::Protocol("structural baseline mutex poisoned".to_owned())
        })?;
        *baseline = Some(current);
        Ok(WorkspaceDriftReconcileReport { drift, reclaim })
    }

    /// Returns the latest recorded [`EvidenceFrontier`] for `session_id`, if any.
    #[must_use]
    pub fn session_frontier(&self, session_id: &SearchDslSessionId) -> Option<EvidenceFrontier> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sessions
            .entries
            .get(session_id.as_str())
            .and_then(|s| s.last_frontier.clone())
    }

    /// Forwards a session's authoritative [`EvidenceFrontier`] to Kontinuum's
    /// `/v1/graph-kv/consult` gateway. Fails closed if no bridge is attached or
    /// the session has not yet recorded an evidence frontier.
    pub async fn consult_session_frontier(
        &self,
        req: &SessionConsultationRequest<'_>,
    ) -> Result<ConsultationRouteResponse, KontinuumBridgeError> {
        let client = self.kontinuum_bridge.as_ref().ok_or_else(|| {
            KontinuumBridgeError::Protocol(
                "Kontinuum bridge is not configured on SearchGatewayService".to_owned(),
            )
        })?;
        let frontier = self.session_frontier(req.session_id).ok_or_else(|| {
            KontinuumBridgeError::Protocol(format!(
                "no recorded EvidenceFrontier for session '{}'",
                req.session_id.as_str()
            ))
        })?;
        client
            .route_evidence_frontier(&ConsultationRouteRequest {
                frontier: &frontier,
                capability: req.capability,
                requires_repo_context: req.requires_repo_context,
                distilled_ready: req.distilled_ready,
                focus_slices: req.focus_slices,
                raw_bytes: req.raw_bytes,
            })
            .await
    }

    /// Pushes Marlin structural drift / claim invalidations to Kontinuum's
    /// `/v1/graph-kv/reconcile` Lever B gateway. Fails closed if unconfigured.
    pub async fn reconcile_kontinuum_invalidations(
        &self,
        req: &ReconcileInvalidationsRequest<'_>,
    ) -> Result<ReconcileReclaimResponse, KontinuumBridgeError> {
        let client = self.kontinuum_bridge.as_ref().ok_or_else(|| {
            KontinuumBridgeError::Protocol(
                "Kontinuum bridge is not configured on SearchGatewayService".to_owned(),
            )
        })?;
        client.reconcile_invalidations(req).await
    }

    async fn reconcile_attached_index_drift(
        &self,
        shared: &SharedWorkspaceSearchIndex,
    ) -> Result<(), Status> {
        let Some(client) = self.kontinuum_bridge.as_ref() else {
            return Ok(());
        };
        let current_gen = {
            let guard = shared
                .read()
                .map_err(|_| Status::internal("resident WorkspaceSearchIndex lock poisoned"))?;
            guard.generation_digest().as_str().to_owned()
        };
        let previous = {
            let mut baseline = self
                .structural_baseline
                .lock()
                .map_err(|_| Status::internal("structural baseline mutex poisoned"))?;
            match baseline.as_ref() {
                None => {
                    let guard = shared.read().map_err(|_| {
                        Status::internal("resident WorkspaceSearchIndex lock poisoned")
                    })?;
                    *baseline = Some(WorkspaceStructuralSnapshot::capture(&guard));
                    return Ok(());
                }
                Some(snap) if snap.generation_digest == current_gen => {
                    return Ok(());
                }
                Some(snap) => snap.clone(),
            }
        };

        let current = {
            let guard = shared
                .read()
                .map_err(|_| Status::internal("resident WorkspaceSearchIndex lock poisoned"))?;
            WorkspaceStructuralSnapshot::capture(&guard)
        };
        let drift = previous.diff_structural_drift(&current);

        if drift.structural_drifted_paths.is_empty() {
            let mut metrics = self
                .drift_metrics
                .lock()
                .map_err(|_| Status::internal("drift metrics mutex poisoned"))?;
            metrics.sync_checks = metrics.sync_checks.saturating_add(1);
            if drift.raw_content_changed {
                metrics.comment_only_skips = metrics.comment_only_skips.saturating_add(1);
            }
        } else {
            match client
                .reconcile_invalidations(&ReconcileInvalidationsRequest {
                    invalidated_claims: &[],
                    structural_drifted: &drift.structural_drifted_paths,
                    neg_expansions: &[],
                    kv_rejected: &[],
                })
                .await
            {
                Ok(resp) => {
                    let mut metrics = self
                        .drift_metrics
                        .lock()
                        .map_err(|_| Status::internal("drift metrics mutex poisoned"))?;
                    metrics.sync_checks = metrics.sync_checks.saturating_add(1);
                    metrics.structural_reconciles_pushed =
                        metrics.structural_reconciles_pushed.saturating_add(1);
                    metrics.total_slabs_freed = metrics
                        .total_slabs_freed
                        .saturating_add(resp.freed_slabs as u64);
                }
                Err(err) => {
                    if let Ok(mut metrics) = self.drift_metrics.lock() {
                        metrics.sync_checks = metrics.sync_checks.saturating_add(1);
                        metrics.reconcile_errors = metrics.reconcile_errors.saturating_add(1);
                        metrics.last_error = Some(err.to_string());
                    }
                    // Fail closed without advancing baseline so next search_step retries drift.
                    return Err(Status::unavailable(format!(
                        "Kontinuum structural drift reconcile failed: {err}"
                    )));
                }
            }
        }

        let mut baseline = self
            .structural_baseline
            .lock()
            .map_err(|_| Status::internal("structural baseline mutex poisoned"))?;
        *baseline = Some(current);
        Ok(())
    }

    async fn resolve_shared_index(&self) -> Result<SharedWorkspaceSearchIndex, Status> {
        self.index_handle
            .ensure_synced_async(&self.runtime_context)
            .await;
        let shared = if let Some(existing) = self.index_handle.current() {
            existing
        } else {
            let handle = self.index_handle.clone();
            self.runtime_context
                .spawn_blocking(move || handle.resolve_or_open())
                .join()
                .await
                .map_err(|e| Status::internal(format!("index builder task failed: {e}")))?
                .map_err(Status::internal)?
        };
        self.reconcile_attached_index_drift(&shared).await?;
        Ok(shared)
    }

    fn resolve_scheme_session_id(&self, logical_id: &str) -> SearchDslSessionId {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sessions
            .get_or_insert_mut(logical_id)
            .scheme_session_id
            .clone()
    }

    fn dedup_or_advance_read_file_query(
        &self,
        shared_index: &SharedWorkspaceSearchIndex,
        session_id: &str,
        raw_query: &str,
    ) -> (String, Option<String>) {
        if !raw_query.contains("read-file") {
            return (raw_query.to_owned(), None);
        }
        let Ok(rf) = parse_read_file_form(raw_query) else {
            return (raw_query.to_owned(), None);
        };
        if rf.signature_only || !rf.symbols.is_empty() {
            return (raw_query.to_owned(), None);
        }
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = sessions.get_or_insert_mut(session_id);
        let ranges = state.read_ranges.entry(rf.path.clone()).or_default();
        let covered = ranges
            .iter()
            .any(|&(ps, pe)| ps <= rf.start_line && rf.end_line <= pe);
        if !covered {
            ranges.push((rf.start_line, rf.end_line));
            return (raw_query.to_owned(), None);
        }
        let max_end = ranges
            .iter()
            .map(|&(_, pe)| pe)
            .max()
            .unwrap_or(rf.end_line);
        let new_start = max_end.saturating_add(1);
        let has_unread = shared_index
            .read()
            .ok()
            .is_some_and(|guard| !guard.live_file_context(&rf.path, new_start, 0).is_empty());
        if !has_unread {
            return (
                raw_query.to_owned(),
                Some(format!(
                    "read_overlap_note: L{}..=L{} was already read in this session and file has no unread tail lines\n",
                    rf.start_line, rf.end_line
                )),
            );
        }
        let span = rf.end_line.saturating_sub(rf.start_line).saturating_add(1);
        let new_end = new_start.saturating_add(span.saturating_sub(1));
        ranges.push((new_start, new_end));
        let rewritten = format!(
            "(read-file \"{}\" cursor: {new_start} max-lines: {span})",
            rf.path
        );
        let note = format!(
            "auto_advanced_cursor: L{}..=L{} was already read in this session; auto-advanced to L{new_start}..=L{new_end}\n",
            rf.start_line, rf.end_line
        );
        (rewritten, Some(note))
    }
}

#[tonic::async_trait]
impl SearchGateway for SearchGatewayService {
    async fn get_tool_schema(
        &self,
        _request: Request<GetToolSchemaRequest>,
    ) -> Result<Response<GetToolSchemaResponse>, Status> {
        Ok(Response::new(GetToolSchemaResponse {
            tools: (*self.tool_schemas).clone(),
        }))
    }

    async fn reset_session(
        &self,
        request: Request<ResetSessionRequest>,
    ) -> Result<Response<ResetSessionResponse>, Status> {
        let session_id = normalize_session_id(&request.into_inner().session_id);
        let cleared = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            sessions.remove(&session_id)
        };
        Ok(Response::new(ResetSessionResponse {
            session_id,
            cleared,
        }))
    }

    async fn search_step(
        &self,
        request: Request<SearchStepRequest>,
    ) -> Result<Response<SearchStepResponse>, Status> {
        let req = request.into_inner();
        let query = req.query.trim().to_owned();
        if query.is_empty() {
            return Err(Status::invalid_argument("search query must not be empty"));
        }
        let session_id = normalize_session_id(&req.session_id);
        let output_limit = usize::try_from(req.output_limit)
            .ok()
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_OUTPUT_LIMIT);
        let tier = SearchQueryTier::classify(&query);
        let started = Instant::now();

        let shared_index = self.resolve_shared_index().await?;

        let (raw_body, structured, tier_label, generation_digest) = match tier {
            SearchQueryTier::BruteForce => {
                self.index_handle
                    .counters()
                    .l0_brute_queries
                    .fetch_add(1, Ordering::Relaxed);
                let (effective_query, overlap_note) =
                    self.dedup_or_advance_read_file_query(&shared_index, &session_id, &query);
                let index = Arc::clone(&shared_index);
                let (mut body, gen_digest) = self
                    .runtime_context
                    .spawn_blocking(move || {
                        let guard = index
                            .read()
                            .map_err(|_| "resident search index lock poisoned".to_owned())?;
                        let gen_str = guard.generation_digest().as_str().to_owned();
                        let rendered = execute_l0_search(&guard, &effective_query, output_limit)?;
                        Ok::<(String, String), String>((rendered, gen_str))
                    })
                    .join()
                    .await
                    .map_err(|e| Status::internal(format!("L0 search worker failed: {e}")))?
                    .map_err(Status::invalid_argument)?;
                if let Some(note) = overlap_note {
                    body.insert_str(0, &note);
                }
                (body, None, "L0-Brute".to_owned(), gen_digest)
            }
            SearchQueryTier::FastAscent | SearchQueryTier::DusaSolver => {
                if tier == SearchQueryTier::FastAscent {
                    self.index_handle
                        .counters()
                        .l1_ascent_queries
                        .fetch_add(1, Ordering::Relaxed);
                } else {
                    self.index_handle
                        .counters()
                        .l2_dusa_queries
                        .fetch_add(1, Ordering::Relaxed);
                }
                let scheme_sid = self.resolve_scheme_session_id(&session_id);
                let index = Arc::clone(&shared_index);
                let q = query.clone();
                let structured = match &self.dsl_backend {
                    SearchGatewayDslBackend::Blocking(runner) => {
                        let runner = Arc::clone(runner);
                        self.runtime_context
                            .spawn_blocking(move || {
                                runner(index, &q, output_limit, &scheme_sid)
                                    .map_err(|e| e.to_string())
                            })
                            .join()
                            .await
                            .map_err(|e| {
                                Status::internal(format!("Search DSL worker failed: {e}"))
                            })?
                            .map_err(Status::invalid_argument)?
                    }
                    SearchGatewayDslBackend::Async(runner) => runner(
                        index,
                        q,
                        output_limit,
                        tier,
                        scheme_sid,
                    )
                    .await
                    .map_err(|e| Status::invalid_argument(e.to_string()))?,
                };
                let tier_name = match structured.mode {
                    SearchDslExecutionMode::Ascent => "L1-Ascent",
                    SearchDslExecutionMode::Choice => "L2-Dusa",
                    SearchDslExecutionMode::GerbilParser => "Parser",
                };
                let body = structured.rendered_text.clone();
                let gen_digest = structured.generation_digest.clone();
                (body, Some(structured), tier_name.to_owned(), gen_digest)
            }
        };

        let (frontier, footer) = {
            let guard = shared_index
                .read()
                .map_err(|_| Status::internal("resident search index lock poisoned"))?;
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = sessions.get_or_insert_mut(&session_id);
            state.advance(tier, &query, &raw_body, structured.as_ref(), &guard)
        };

        let elapsed_micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        let (total_results, returned_results, truncated) =
            summarize_counts(&raw_body, structured.as_ref());
        let rendered_text = append_bounded_footer(raw_body, &footer, output_limit);

        Ok(Response::new(SearchStepResponse {
            session_id,
            tier: tier_label,
            generation_digest,
            elapsed_micros,
            total_results,
            returned_results,
            truncated,
            rendered_text,
            frontier: Some(frontier),
        }))
    }
}

fn normalize_session_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "default".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn append_bounded_footer(body: String, footer: &str, output_limit: usize) -> String {
    if footer.is_empty() || output_limit < footer.len() + 64 {
        return body;
    }
    if body.len() + footer.len() <= output_limit {
        let mut combined = body;
        combined.push_str(footer);
        return combined;
    }
    let keep = output_limit.saturating_sub(footer.len() + 4);
    let mut cut = keep.min(body.len());
    while cut > 0 && !body.is_char_boundary(cut) {
        cut -= 1;
    }
    // Snap back to the last complete line boundary so we never slice an identifier or
    // source snippet mid-word when reserving space for `[evidence_frontier | ...]`.
    if let Some(last_nl) = body[..cut].rfind('\n')
        && last_nl >= keep / 4
    {
        cut = last_nl + 1;
    }
    let mut trimmed = body[..cut].to_owned();
    if !trimmed.ends_with('\n') {
        trimmed.push('\n');
    }
    trimmed.push_str(footer);
    trimmed
}

fn summarize_counts(
    raw_body: &str,
    structured: Option<&SearchDslStructuredResult>,
) -> (u32, u32, bool) {
    let mut total = 0u32;
    let mut returned = 0u32;
    let mut truncated = false;
    for line in raw_body.lines().take(20) {
        if let Some(v) = line
            .strip_prefix("results:")
            .or_else(|| line.strip_prefix("hits:"))
            && let Ok(n) = v.trim().parse::<u32>()
        {
            total = n;
        } else if let Some(v) = line.strip_prefix("worlds:")
            && let Some(n) = v
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u32>().ok())
        {
            total = n;
        } else if let Some(v) = line.strip_prefix("returned:")
            && let Ok(n) = v.trim().parse::<u32>()
        {
            returned = n;
        } else if let Some(v) = line.strip_prefix("truncated:") {
            truncated = v.trim() == "true";
        }
    }
    if let Some(res) = structured {
        if total == 0 {
            total = u32::try_from(res.rows.len().max(res.choice_worlds.len())).unwrap_or(u32::MAX);
        }
        if returned == 0 {
            returned =
                u32::try_from(res.rows.len().max(res.choice_worlds.len())).unwrap_or(u32::MAX);
        }
    }
    (total, returned, truncated)
}

#[cfg(test)]
mod footer_tests {
    use super::append_bounded_footer;

    #[test]
    fn append_bounded_footer_snaps_to_line_boundary_without_chopping_symbols() {
        let prefix = "generation: blake3-256:00000000000000000000000000000000\nmode: read-file\nL1: pub struct Alpha {}\n";
        let body = format!(
            "{prefix}L2: pub enum StreamConsistencyError {{ Mismatch, Closed }}\nL3: pub fn trailing_line() {{}}\n"
        );
        let footer = "\n[evidence_frontier | step: 1 | compact_mode: true]\n";
        // Budget intentionally lands in the middle of L2 (`StreamConsistencyError`).
        let budget = prefix.len() + "L2: pub enum Stream".len() + footer.len() + 4;
        let out = append_bounded_footer(body, footer, budget);
        assert!(out.len() <= budget, "output must stay within budget: {out}");
        assert!(out.ends_with(footer), "footer must remain intact: {out}");
        assert!(
            out.contains("L1: pub struct Alpha {}\n\n[evidence_frontier"),
            "must snap cleanly to complete L1 newline instead of chopping L2 mid-word:\n{out}"
        );
        assert!(
            !out.contains("L2: pub enum Stream"),
            "partial mid-line fragment must not leak:\n{out}"
        );
    }
}
