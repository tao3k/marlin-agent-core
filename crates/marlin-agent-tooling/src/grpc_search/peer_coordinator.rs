// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed multi-peer coordination facade over [`KontinuumGraphKvHttpClient`].
//!
//! Enforces validated non-empty domain identifiers ([`PeerId`], [`TaskId`],
//! [`LiveSessionId`], [`FindingId`]) at the Rust boundary and exposes explicit
//! drift-reconciliation telemetry ([`BridgeDriftMetrics`]) with zero silent
//! error swallowing.

use serde::{Deserialize, Serialize};

use super::kontinuum_bridge::{
    ClaimKind, EpochSnapshotResponse, FrontierWritebackRequest, FrontierWritebackResponse,
    KontinuumBridgeError, KontinuumGraphKvHttpClient, LiveSessionFactBindingRequest,
    LiveSessionFactBindingResponse, PeerTaskClaimRequest, PeerTaskClaimResponse,
    SharedFeedbackResponse,
};

fn validate_non_empty_id(
    field: &'static str,
    value: String,
) -> Result<String, KontinuumBridgeError> {
    if value.trim().is_empty() {
        return Err(KontinuumBridgeError::Protocol(format!(
            "{field} must be non-empty"
        )));
    }
    Ok(value)
}

/// Validated non-empty peer identifier participating in shared Org epoch CAS.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PeerId(String);

impl PeerId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, KontinuumBridgeError> {
        validate_non_empty_id("peer_id", value.into()).map(Self)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validated non-empty task identifier claimed via `/v1/graph-kv/epoch` CAS.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TaskId(String);

impl TaskId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, KontinuumBridgeError> {
        validate_non_empty_id("task_id", value.into()).map(Self)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validated non-empty Kontinuum live GPU session identifier bound to Marlin fact keys.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LiveSessionId(String);

impl LiveSessionId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, KontinuumBridgeError> {
        validate_non_empty_id("session_id", value.into()).map(Self)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validated non-empty Frontier advisory finding identifier for Anti-LWW writeback.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FindingId(String);

impl FindingId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, KontinuumBridgeError> {
        validate_non_empty_id("finding_id", value.into()).map(Self)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Explicit telemetry counters for automated structural-drift reconciliation on
/// [`super::SearchGatewayService`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BridgeDriftMetrics {
    pub sync_checks: u64,
    pub comment_only_skips: u64,
    pub structural_reconciles_pushed: u64,
    pub total_slabs_freed: u64,
    pub reconcile_errors: u64,
    pub last_error: Option<String>,
}

/// Typed Anti-LWW Frontier advisory writeback payload for [`PeerSessionCoordinator`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerAdvisoryWritebackRequest<'a> {
    pub consult_epoch: u64,
    pub finding_id: &'a FindingId,
    pub claim_kind: &'a ClaimKind,
    pub target_key: &'a str,
    pub value: &'a str,
    pub oracle_verified: bool,
    pub provider: &'a str,
}

/// Request payload for `POST /v1/graph-kv/epoch` (`action: "ingest"`).
///
/// Registers ready peer tasks in Kontinuum's fail-closed shared Org epoch
/// coordinator before concurrent peers race to claim them via CAS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EpochIngestRequest<'a> {
    pub progressive_org: &'a str,
    pub ready_tasks: &'a [TaskId],
    pub replace_backbone: bool,
}

/// Strict typed response for `POST /v1/graph-kv/epoch` (`action: "ingest"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct EpochIngestResponse {
    pub epoch: u64,
    pub frozen_l0_l1_hash: String,
    pub delta_tail_count: usize,
    pub registered_tasks: Vec<String>,
}

/// Strict typed response for `POST /v1/graph-kv/epoch` (`action: "commit"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PeerTaskCommitResponse {
    pub committed: bool,
}

/// Strict typed response for `POST /v1/graph-kv/epoch` (`action: "optimal_period"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct OptimalEpochPeriodResponse {
    pub optimal_period: u32,
}

/// Strict typed response for `POST /v1/graph-kv/epoch` (`action: "compact"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct EpochCompactResponse {
    pub epoch: u64,
    pub frozen_l0_l1_hash: String,
    pub compactions: u64,
}

/// Strict typed response for `POST /v1/graph-kv/epoch` (`action: "render_context"`).
///
/// Guarantees append-only chronological rendering of `frozen_l0_l1` followed by
/// scoped `delta_tail` entries so linear-prefix dense-causal COW KV slabs stay
/// 100% byte-identical across deltas until compaction at `R*`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct EpochRenderContextResponse {
    pub epoch: u64,
    pub frozen_l0_l1_hash: String,
    pub delta_tail_count: usize,
    pub frozen_prefix_bytes: usize,
    pub delta_tail_bytes: usize,
    pub rendered_context: String,
}

#[derive(Serialize)]
struct WireEpochIngestRequest<'a> {
    action: &'static str,
    progressive_org: &'a str,
    ready_tasks: Vec<&'a str>,
    replace_backbone: bool,
}

#[derive(Serialize)]
struct WirePeerTaskCommitRequest<'a> {
    action: &'static str,
    task_id: &'a str,
    peer_id: &'a str,
    held_epoch: u64,
}

#[derive(Serialize)]
struct WireOptimalEpochPeriodRequest {
    action: &'static str,
    peers: u32,
    backbone_tokens: u32,
    delta_scope_tokens: u32,
}

#[derive(Serialize)]
struct WireEpochCompactRequest<'a> {
    action: &'static str,
    backbone: &'a str,
}

#[derive(Serialize)]
struct WireEpochRenderContextRequest {
    action: &'static str,
}

/// Multi-peer coordinator bridging Marlin gRPC peers to Kontinuum's shared
/// Org epoch CAS, live Metal session fact binding, and Anti-LWW advisory store.
#[derive(Clone, Debug)]
pub struct PeerSessionCoordinator {
    client: KontinuumGraphKvHttpClient,
}

impl PeerSessionCoordinator {
    #[must_use]
    pub fn new(client: KontinuumGraphKvHttpClient) -> Self {
        Self { client }
    }

    /// Reads the authoritative shared Org epoch and C11 custody snapshot.
    pub async fn current_epoch(&self) -> Result<EpochSnapshotResponse, KontinuumBridgeError> {
        self.client.get_epoch().await
    }

    /// Registers progressive Org deltas and ready tasks in Kontinuum's shared Org
    /// epoch coordinator (`POST /v1/graph-kv/epoch`, `action: "ingest"`).
    pub async fn ingest_epoch_tasks(
        &self,
        req: &EpochIngestRequest<'_>,
    ) -> Result<EpochIngestResponse, KontinuumBridgeError> {
        let wire = WireEpochIngestRequest {
            action: "ingest",
            progressive_org: req.progressive_org,
            ready_tasks: req.ready_tasks.iter().map(TaskId::as_str).collect(),
            replace_backbone: req.replace_backbone,
        };
        self.client.post_typed("/v1/graph-kv/epoch", &wire).await
    }

    /// Executes lock-free peer CAS claiming of `task_id` by `peer_id` at `expected_epoch`.
    pub async fn claim_task_cas(
        &self,
        task_id: &TaskId,
        peer_id: &PeerId,
        expected_epoch: u64,
    ) -> Result<PeerTaskClaimResponse, KontinuumBridgeError> {
        self.client
            .claim_peer_task(&PeerTaskClaimRequest {
                task_id: task_id.as_str(),
                peer_id: peer_id.as_str(),
                expected_epoch,
            })
            .await
    }

    /// Commits a previously CAS-claimed task as completed under its fenced `held_epoch`
    /// (`POST /v1/graph-kv/epoch`, `action: "commit"`).
    pub async fn commit_task_done(
        &self,
        task_id: &TaskId,
        peer_id: &PeerId,
        held_epoch: u64,
    ) -> Result<PeerTaskCommitResponse, KontinuumBridgeError> {
        let wire = WirePeerTaskCommitRequest {
            action: "commit",
            task_id: task_id.as_str(),
            peer_id: peer_id.as_str(),
            held_epoch,
        };
        self.client.post_typed("/v1/graph-kv/epoch", &wire).await
    }

    /// Binds a live Kontinuum Metal session to Marlin claim/file dependency keys.
    pub async fn bind_live_session_facts(
        &self,
        session_id: &LiveSessionId,
        fact_keys: &[String],
    ) -> Result<LiveSessionFactBindingResponse, KontinuumBridgeError> {
        self.client
            .bind_live_session(&LiveSessionFactBindingRequest {
                session_id: session_id.as_str(),
                fact_keys,
            })
            .await
    }

    /// Writes a Frontier consultation finding back into shared Org context under
    /// Anti-LWW epoch fencing.
    pub async fn writeback_advisory(
        &self,
        req: &PeerAdvisoryWritebackRequest<'_>,
    ) -> Result<FrontierWritebackResponse, KontinuumBridgeError> {
        self.client
            .writeback_frontier_feedback(&FrontierWritebackRequest {
                consult_epoch: req.consult_epoch,
                finding_id: req.finding_id.as_str(),
                claim_kind: req.claim_kind,
                target_key: req.target_key,
                value: req.value,
                oracle_verified: req.oracle_verified,
                provider: req.provider,
            })
            .await
    }

    /// Reads shared M1 + M2 Frontier advisories inherited by all peer sessions.
    pub async fn read_shared_advisories(
        &self,
    ) -> Result<SharedFeedbackResponse, KontinuumBridgeError> {
        self.client.read_shared_feedback().await
    }

    /// Queries Kontinuum's Lean-verified discrete global optimal epoch compaction
    /// period `R*` (`POST /v1/graph-kv/epoch`, `action: "optimal_period"`).
    pub async fn optimal_epoch_period(
        &self,
        peers: u32,
        backbone_tokens: u32,
        delta_scope_tokens: u32,
    ) -> Result<OptimalEpochPeriodResponse, KontinuumBridgeError> {
        if peers == 0 || backbone_tokens == 0 {
            return Err(KontinuumBridgeError::Protocol(
                "optimal_epoch_period requires positive peers and backbone_tokens".to_owned(),
            ));
        }
        let wire = WireOptimalEpochPeriodRequest {
            action: "optimal_period",
            peers,
            backbone_tokens,
            delta_scope_tokens,
        };
        let resp: OptimalEpochPeriodResponse =
            self.client.post_typed("/v1/graph-kv/epoch", &wire).await?;
        if resp.optimal_period == 0 {
            return Err(KontinuumBridgeError::Protocol(
                "Kontinuum optimal_period must be positive".to_owned(),
            ));
        }
        Ok(resp)
    }

    /// Compacts the shared Org-mode frozen L0/L1 backbone and advances the
    /// authoritative epoch counter (`POST /v1/graph-kv/epoch`, `action: "compact"`).
    pub async fn compact_epoch_backbone(
        &self,
        backbone: &str,
    ) -> Result<EpochCompactResponse, KontinuumBridgeError> {
        if backbone.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "compact_epoch_backbone requires non-empty backbone".to_owned(),
            ));
        }
        let wire = WireEpochCompactRequest {
            action: "compact",
            backbone,
        };
        self.client.post_typed("/v1/graph-kv/epoch", &wire).await
    }

    /// Renders the prefix-stable shared Org context (`frozen_l0_l1` + chronological
    /// append-only `delta_tail`) from Kontinuum (`POST /v1/graph-kv/epoch`,
    /// `action: "render_context"`). Fails closed if reported byte lengths disagree
    /// with the rendered payload.
    pub async fn render_epoch_context(
        &self,
    ) -> Result<EpochRenderContextResponse, KontinuumBridgeError> {
        let wire = WireEpochRenderContextRequest {
            action: "render_context",
        };
        let resp: EpochRenderContextResponse =
            self.client.post_typed("/v1/graph-kv/epoch", &wire).await?;
        let expected_len = resp
            .frozen_prefix_bytes
            .checked_add(resp.delta_tail_bytes)
            .ok_or_else(|| {
                KontinuumBridgeError::Protocol(
                    "Kontinuum render_context byte lengths overflowed usize".to_owned(),
                )
            })?;
        if resp.rendered_context.len() != expected_len {
            return Err(KontinuumBridgeError::Protocol(format!(
                "Kontinuum render_context byte-length mismatch: rendered {} != frozen {} + delta {}",
                resp.rendered_context.len(),
                resp.frozen_prefix_bytes,
                resp.delta_tail_bytes
            )));
        }
        Ok(resp)
    }
}
