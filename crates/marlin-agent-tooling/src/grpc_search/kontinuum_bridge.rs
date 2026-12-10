// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thin loopback HTTP/JSON client bridging Marlin's Rust gRPC
//! `SearchGateway` (`marlin.search.v1`) / `AppServer` (`marlin.app.v1`) to
//! Kontinuum's `/v1/graph-kv/{epoch,consult,reconcile}` gateway.
//!
//! Built strictly on official workspace libraries (`reqwest`, `url`, `serde`,
//! `serde_json`) with fail-closed typed deserialization (zero `.unwrap_or(...)`
//! schema coercion, zero hand-rolled HTTP/1.1 framing, `.no_proxy()` loopback
//! isolation, and a bounded response byte ceiling).

use std::fmt;
use std::time::Duration;

use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use super::proto::EvidenceFrontier;

/// Environment variable specifying the loopback Kontinuum Graph-KV HTTP base URL
/// (e.g., `http://127.0.0.1:8080`). When absent, the bridge remains disabled.
pub const ENV_KONTINUUM_GRAPH_KV_URL: &str = "KONTINUUM_GRAPH_KV_URL";

/// Optional environment variable overriding the loopback HTTP timeout in milliseconds.
pub const ENV_KONTINUUM_GRAPH_KV_TIMEOUT_MS: &str = "KONTINUUM_GRAPH_KV_TIMEOUT_MS";

/// Optional environment variable overriding the maximum JSON response byte ceiling.
pub const ENV_KONTINUUM_GRAPH_KV_MAX_RESPONSE_BYTES: &str = "KONTINUUM_GRAPH_KV_MAX_RESPONSE_BYTES";

/// Default upper bound (4 MiB) on any single JSON response body from Kontinuum.
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Default end-to-end HTTP request timeout for loopback Kontinuum calls.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Error returned by [`KontinuumGraphKvHttpClient`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KontinuumBridgeError {
    InvalidEndpoint(String),
    Io(String),
    Timeout,
    HttpStatus { status: u16, body: String },
    Protocol(String),
}

impl fmt::Display for KontinuumBridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEndpoint(msg) => write!(f, "invalid Kontinuum loopback endpoint: {msg}"),
            Self::Io(msg) => write!(f, "Kontinuum HTTP I/O error: {msg}"),
            Self::Timeout => write!(f, "Kontinuum HTTP request timed out"),
            Self::HttpStatus { status, body } => {
                write!(f, "Kontinuum HTTP status {status}: {body}")
            }
            Self::Protocol(msg) => write!(f, "Kontinuum HTTP protocol error: {msg}"),
        }
    }
}

impl std::error::Error for KontinuumBridgeError {}

/// Explicit caller-owned configuration for [`KontinuumGraphKvHttpClient`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KontinuumBridgeConfig {
    pub endpoint: KontinuumLoopbackEndpoint,
    pub timeout: Duration,
    pub max_response_bytes: usize,
}

impl KontinuumBridgeConfig {
    pub fn new(base_url: &str) -> Result<Self, KontinuumBridgeError> {
        Ok(Self {
            endpoint: KontinuumLoopbackEndpoint::parse(base_url)?,
            timeout: DEFAULT_TIMEOUT,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_max_response_bytes(mut self, max_response_bytes: usize) -> Self {
        self.max_response_bytes = max_response_bytes;
        self
    }

    /// Reads optional Kontinuum Graph-KV bridge settings from process environment.
    ///
    /// Returns `Ok(None)` only when [`ENV_KONTINUUM_GRAPH_KV_URL`] and its companion
    /// tuning variables are all absent. Any malformed, empty, non-loopback, non-positive,
    /// or orphan tuning variable fails closed with [`KontinuumBridgeError::InvalidEndpoint`].
    pub fn from_env() -> Result<Option<Self>, KontinuumBridgeError> {
        Self::from_env_reader(|key| std::env::var(key).ok())
    }

    /// Deterministic testable environment reader backing [`Self::from_env`].
    pub fn from_env_reader<F>(lookup: F) -> Result<Option<Self>, KontinuumBridgeError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let raw_url = lookup(ENV_KONTINUUM_GRAPH_KV_URL);
        let raw_timeout = lookup(ENV_KONTINUUM_GRAPH_KV_TIMEOUT_MS);
        let raw_max_bytes = lookup(ENV_KONTINUUM_GRAPH_KV_MAX_RESPONSE_BYTES);

        let Some(url) = raw_url else {
            if raw_timeout.is_some() || raw_max_bytes.is_some() {
                return Err(KontinuumBridgeError::InvalidEndpoint(format!(
                    "{ENV_KONTINUUM_GRAPH_KV_TIMEOUT_MS}/{ENV_KONTINUUM_GRAPH_KV_MAX_RESPONSE_BYTES} set without {ENV_KONTINUUM_GRAPH_KV_URL}"
                )));
            }
            return Ok(None);
        };
        if url.trim().is_empty() {
            return Err(KontinuumBridgeError::InvalidEndpoint(format!(
                "{ENV_KONTINUUM_GRAPH_KV_URL} is set but empty"
            )));
        }

        let mut cfg = Self::new(&url)?;
        if let Some(raw_ms) = raw_timeout {
            let ms = raw_ms.trim().parse::<u64>().map_err(|e| {
                KontinuumBridgeError::InvalidEndpoint(format!(
                    "invalid {ENV_KONTINUUM_GRAPH_KV_TIMEOUT_MS}='{raw_ms}': {e}"
                ))
            })?;
            if ms == 0 {
                return Err(KontinuumBridgeError::InvalidEndpoint(format!(
                    "{ENV_KONTINUUM_GRAPH_KV_TIMEOUT_MS} must be positive"
                )));
            }
            cfg.timeout = Duration::from_millis(ms);
        }
        if let Some(raw_bytes) = raw_max_bytes {
            let max_bytes = raw_bytes.trim().parse::<usize>().map_err(|e| {
                KontinuumBridgeError::InvalidEndpoint(format!(
                    "invalid {ENV_KONTINUUM_GRAPH_KV_MAX_RESPONSE_BYTES}='{raw_bytes}': {e}"
                ))
            })?;
            if max_bytes == 0 {
                return Err(KontinuumBridgeError::InvalidEndpoint(format!(
                    "{ENV_KONTINUUM_GRAPH_KV_MAX_RESPONSE_BYTES} must be positive"
                )));
            }
            cfg.max_response_bytes = max_bytes;
        }
        Ok(Some(cfg))
    }
}

/// Validated loopback-only `http://` endpoint parsed via official `url::Url`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KontinuumLoopbackEndpoint {
    base: Url,
}

impl KontinuumLoopbackEndpoint {
    /// Parses and validates an explicit loopback `http://` base URL via `url::Url`.
    /// Rejects non-loopback hosts, non-HTTP schemes, userinfo, non-root paths,
    /// queries, fragments, control characters, and missing/zero ports fail-closed.
    pub fn parse(base_url: &str) -> Result<Self, KontinuumBridgeError> {
        let trimmed = base_url.trim();
        if trimmed.bytes().any(|b| b.is_ascii_control()) {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "control characters are forbidden".to_owned(),
            ));
        }
        let parsed = Url::parse(trimmed)
            .map_err(|e| KontinuumBridgeError::InvalidEndpoint(format!("URL parse error: {e}")))?;
        if parsed.scheme() != "http" {
            return Err(KontinuumBridgeError::InvalidEndpoint(format!(
                "expected loopback http:// scheme, got '{}'",
                parsed.scheme()
            )));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "userinfo is forbidden in base URL".to_owned(),
            ));
        }
        if parsed.path() != "/" && !parsed.path().is_empty() {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "base URL must not include a path".to_owned(),
            ));
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "query and fragment are forbidden in base URL".to_owned(),
            ));
        }
        let host = parsed.host().ok_or_else(|| {
            KontinuumBridgeError::InvalidEndpoint("missing host in base URL".to_owned())
        })?;
        let is_loopback = match host {
            Host::Ipv4(ip) => ip.is_loopback(),
            Host::Ipv6(ip) => ip.is_loopback(),
            Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
        };
        if !is_loopback {
            return Err(KontinuumBridgeError::InvalidEndpoint(format!(
                "non-loopback host '{host}' rejected fail-closed"
            )));
        }
        let port = parsed.port().ok_or_else(|| {
            KontinuumBridgeError::InvalidEndpoint(
                "explicit non-zero loopback port is required".to_owned(),
            )
        })?;
        if port == 0 {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "port must be non-zero".to_owned(),
            ));
        }
        Ok(Self { base: parsed })
    }

    pub fn join_path(&self, path: &str) -> Result<Url, KontinuumBridgeError> {
        self.base.join(path).map_err(|e| {
            KontinuumBridgeError::InvalidEndpoint(format!("invalid path '{path}': {e}"))
        })
    }

    pub fn as_url(&self) -> &Url {
        &self.base
    }
}

/// Capability classification matching `StructuralSemanticRouter.lean` & Kontinuum `/v1/graph-kv/consult`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsultationCapability {
    StructuralLocal,
    WorldKnowledge,
    DeepCodeAudit,
    AdversarialRedTeam,
}

/// Action returned by Kontinuum `POST /v1/graph-kv/consult` (`action: "route"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsultationAction {
    BypassM1,
    LocalAccumulate,
    ConsultFrontier,
}

/// Anti-LWW feedback writeback classification returned by Kontinuum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritebackTier {
    M1VerifiedPromoted,
    M2FrontierAdvisory,
    EpistemicConflict,
    RejectedStaleEpoch,
}

/// Request payload for `POST /v1/graph-kv/epoch` (`action: "claim"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerTaskClaimRequest<'a> {
    pub task_id: &'a str,
    pub peer_id: &'a str,
    pub expected_epoch: u64,
}

/// Typed response for `POST /v1/graph-kv/epoch` (`action: "claim"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PeerTaskClaimResponse {
    pub claimed: bool,
    pub epoch: i64,
    pub owner: String,
}

/// Typed C11 Arena + Radix custody telemetry nested inside [`EpochSnapshotResponse`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CustodyStatsResponse {
    pub live_c11_blocks: usize,
    pub peak_c11_blocks: usize,
    pub radix_live_entries: usize,
    pub radix_reclaims: usize,
    pub proactive_reclaims: usize,
    pub reclaimed_slabs: usize,
    pub deferred_gpu_reclaims: usize,
    pub shared_prefix_spared: usize,
    pub live_bound_sessions: usize,
}

/// Typed response for `GET /v1/graph-kv/epoch`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct EpochSnapshotResponse {
    pub context_id: String,
    pub epoch: u64,
    pub frozen_l0_l1_bytes: usize,
    pub frozen_l0_l1_hash: String,
    pub delta_tail_count: usize,
    pub task_count: usize,
    pub m1_claim_count: usize,
    pub advisory_count: usize,
    pub conflict_count: usize,
    pub custody: CustodyStatsResponse,
}

/// Request payload for `POST /v1/graph-kv/consult` (`action: "route"`).
#[derive(Clone, Debug)]
pub struct ConsultationRouteRequest<'a> {
    pub frontier: &'a EvidenceFrontier,
    pub capability: ConsultationCapability,
    pub requires_repo_context: bool,
    pub distilled_ready: bool,
    pub focus_slices: &'a [String],
    pub raw_bytes: usize,
}

/// Compact distilled evidence packet emitted by Kontinuum for Frontier consultation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct DistilledFrontierPacket {
    pub consult_epoch: u64,
    pub backbone_hash: String,
    pub m1_citations: Vec<String>,
    pub open_frontiers: Vec<String>,
    pub focus_slices: Vec<String>,
    pub raw_bytes: usize,
    pub distilled_bytes: usize,
}

/// Strict typed response for `POST /v1/graph-kv/consult` (`action: "route"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ConsultationRouteResponse {
    pub action: ConsultationAction,
    pub epoch: u64,
    #[serde(default)]
    pub distilled_packet: Option<DistilledFrontierPacket>,
}

/// Request payload for `POST /v1/graph-kv/consult` (`action: "ttl_enqueue"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TtlEnqueueRequest<'a> {
    pub request_id: &'a str,
    pub payload: &'a str,
    pub now_ms: u64,
    pub urgent: bool,
}

/// Strict typed decision returned by Scenario A TTL window coalescer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TtlWindowDecision {
    pub action: String,
    pub flushed_count: usize,
    #[serde(default)]
    pub cold_writes_added: usize,
    #[serde(default)]
    pub warm_hits_added: usize,
    pub cache_expires_at: u64,
}

/// Validated non-empty claim-kind identifier on the Marlin <-> Kontinuum evidence boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ClaimKind(String);

impl ClaimKind {
    pub fn try_new(value: impl Into<String>) -> Result<Self, KontinuumBridgeError> {
        let s = value.into();
        if s.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "claim_kind must be non-empty".to_owned(),
            ));
        }
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Request payload for `POST /v1/graph-kv/consult` (`action: "writeback"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontierWritebackRequest<'a> {
    pub consult_epoch: u64,
    pub finding_id: &'a str,
    pub claim_kind: &'a ClaimKind,
    pub target_key: &'a str,
    pub value: &'a str,
    pub oracle_verified: bool,
    pub provider: &'a str,
}

/// Strict typed response for `POST /v1/graph-kv/consult` (`action: "writeback"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct FrontierWritebackResponse {
    pub tier: WritebackTier,
    pub epoch: u64,
}

/// Typed shared-feedback finding entry returned by `GET /v1/graph-kv/consult`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SharedFeedbackEntry {
    pub finding_id: String,
    pub claim_kind: ClaimKind,
    pub target_key: String,
    pub value: String,
    pub tier: String,
    pub provider: String,
    pub epoch: u64,
}

/// Typed epistemic conflict record returned by `GET /v1/graph-kv/consult`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SharedFeedbackConflict {
    pub finding_id: String,
    pub domain_key: String,
    pub existing_m1: String,
    pub frontier_value: String,
    pub provider: String,
    pub epoch: u64,
}

/// Strict typed response for `GET /v1/graph-kv/consult`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SharedFeedbackResponse {
    pub epoch: u64,
    pub frozen_l0_l1_hash: String,
    pub m1_claims: Vec<SharedFeedbackEntry>,
    pub advisory_findings: Vec<SharedFeedbackEntry>,
    pub conflicts: Vec<SharedFeedbackConflict>,
}

/// Fail-closed caller-supplied pricing and arrival request for
/// `POST /v1/graph-kv/consult` (`action: "ttl_keepalive"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TtlKeepaliveRequest {
    pub now_ms: u64,
    pub expected_calls: u32,
    pub c_ping: u32,
    pub c_warm: u32,
    pub c_cold: u32,
}

/// Strict parsed action returned by `POST /v1/graph-kv/consult` (`action: "ttl_keepalive"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtlKeepaliveAction {
    SendKeepalive,
    Noop,
}

/// Strict typed response for `POST /v1/graph-kv/consult` (`action: "ttl_keepalive"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TtlKeepaliveResponse {
    pub action: TtlKeepaliveAction,
    pub keepalive_pings: u64,
    pub cache_expires_at: u64,
}

/// Strict typed response for `POST /v1/graph-kv/consult` (`action: "ttl_stats"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct TtlCoalescerStatsResponse {
    pub ttl_ms: u64,
    pub batch_target: u32,
    pub max_wait_ms: u64,
    pub pending_count: usize,
    pub cold_writes: u64,
    pub warm_hits: u64,
    pub keepalive_pings: u64,
    pub cache_expires_at: u64,
}

/// Request payload for `POST /v1/graph-kv/reconcile` (`action: "bind_live_session"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSessionFactBindingRequest<'a> {
    pub session_id: &'a str,
    pub fact_keys: &'a [String],
}

/// Strict typed response for `POST /v1/graph-kv/reconcile` (`action: "bind_live_session"`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct LiveSessionFactBindingResponse {
    pub session_id: String,
    pub bound_fact_count: usize,
}

/// Request payload for `POST /v1/graph-kv/reconcile`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconcileInvalidationsRequest<'a> {
    pub invalidated_claims: &'a [String],
    pub structural_drifted: &'a [String],
    pub neg_expansions: &'a [String],
    pub kv_rejected: &'a [String],
}

/// Strict typed response for `POST /v1/graph-kv/reconcile`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ReconcileReclaimResponse {
    pub invalidated_sessions: Vec<String>,
    pub reclaimed_sessions: Vec<String>,
    pub deferred_gpu_sessions: Vec<String>,
    pub freed_slabs: usize,
    pub live_sessions_scheduled_release: Vec<String>,
}

#[derive(Serialize)]
struct WireClaimRequest<'a> {
    action: &'static str,
    task_id: &'a str,
    peer_id: &'a str,
    expected_epoch: u64,
}

#[derive(Serialize)]
struct WireRouteRequest<'a> {
    action: &'static str,
    capability: ConsultationCapability,
    requires_repo_context: bool,
    distilled_ready: bool,
    epoch: u64,
    total_m1_claims: u32,
    conflict_count: u32,
    epistemic_status: &'a str,
    open_frontiers: &'a [String],
    ambiguous_branches: &'a [String],
    focus_slices: &'a [String],
    raw_bytes: usize,
}

#[derive(Serialize)]
struct WireTtlEnqueueRequest<'a> {
    action: &'static str,
    request_id: &'a str,
    payload: &'a str,
    now_ms: u64,
    urgent: bool,
}

#[derive(Serialize)]
struct WireTtlKeepaliveRequest {
    action: &'static str,
    now_ms: u64,
    expected_calls: u32,
    c_ping: u32,
    c_warm: u32,
    c_cold: u32,
}

#[derive(Serialize)]
struct WireActionOnlyRequest {
    action: &'static str,
}

#[derive(Serialize)]
struct WireWritebackRequest<'a> {
    action: &'static str,
    consult_epoch: u64,
    finding_id: &'a str,
    claim_kind: &'a str,
    target_key: &'a str,
    value: &'a str,
    oracle_verified: bool,
    provider: &'a str,
}

#[derive(Serialize)]
struct WireBindLiveSessionRequest<'a> {
    action: &'static str,
    session_id: &'a str,
    fact_keys: &'a [String],
}

#[derive(Serialize)]
struct WireReconcileRequest<'a> {
    action: &'static str,
    invalidated_claims: &'a [String],
    structural_drifted: &'a [String],
    neg_expansions: &'a [String],
    kv_rejected: &'a [String],
}

/// Thin loopback HTTP/JSON client targeting Kontinuum's `/v1/graph-kv/*` gateway
/// via official `reqwest::Client` (`.no_proxy()` fail-closed loopback isolation).
#[derive(Clone, Debug)]
pub struct KontinuumGraphKvHttpClient {
    config: KontinuumBridgeConfig,
    http: reqwest::Client,
}

impl KontinuumGraphKvHttpClient {
    pub fn new(base_url: &str) -> Result<Self, KontinuumBridgeError> {
        Self::from_config(KontinuumBridgeConfig::new(base_url)?)
    }

    pub fn from_config(config: KontinuumBridgeConfig) -> Result<Self, KontinuumBridgeError> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(config.timeout)
            .build()
            .map_err(|e| KontinuumBridgeError::Io(format!("build reqwest client: {e}")))?;
        Ok(Self { config, http })
    }

    /// Constructs a loopback client from [`KontinuumBridgeConfig::from_env`], returning
    /// `Ok(None)` when unconfigured and failing closed on invalid environment values.
    pub fn from_env() -> Result<Option<Self>, KontinuumBridgeError> {
        match KontinuumBridgeConfig::from_env()? {
            Some(cfg) => Self::from_config(cfg).map(Some),
            None => Ok(None),
        }
    }

    pub fn endpoint(&self) -> &KontinuumLoopbackEndpoint {
        &self.config.endpoint
    }

    pub fn config(&self) -> &KontinuumBridgeConfig {
        &self.config
    }

    /// `GET /v1/graph-kv/epoch`
    pub async fn get_epoch(&self) -> Result<EpochSnapshotResponse, KontinuumBridgeError> {
        self.get_typed("/v1/graph-kv/epoch").await
    }

    /// `POST /v1/graph-kv/epoch` (`action: "claim"`)
    pub async fn claim_peer_task(
        &self,
        req: &PeerTaskClaimRequest<'_>,
    ) -> Result<PeerTaskClaimResponse, KontinuumBridgeError> {
        let wire = WireClaimRequest {
            action: "claim",
            task_id: req.task_id,
            peer_id: req.peer_id,
            expected_epoch: req.expected_epoch,
        };
        self.post_typed("/v1/graph-kv/epoch", &wire).await
    }

    /// `POST /v1/graph-kv/consult` (`action: "route"`):
    /// Serializes Marlin's `marlin.search.v1.EvidenceFrontier` verbatim to Kontinuum.
    pub async fn route_evidence_frontier(
        &self,
        req: &ConsultationRouteRequest<'_>,
    ) -> Result<ConsultationRouteResponse, KontinuumBridgeError> {
        let wire = WireRouteRequest {
            action: "route",
            capability: req.capability,
            requires_repo_context: req.requires_repo_context,
            distilled_ready: req.distilled_ready,
            epoch: req.frontier.epoch,
            total_m1_claims: req.frontier.total_m1_claims,
            conflict_count: req.frontier.conflict_count,
            epistemic_status: &req.frontier.epistemic_status,
            open_frontiers: &req.frontier.open_frontiers,
            ambiguous_branches: &req.frontier.ambiguous_branches,
            focus_slices: req.focus_slices,
            raw_bytes: req.raw_bytes,
        };
        self.post_typed("/v1/graph-kv/consult", &wire).await
    }

    /// `POST /v1/graph-kv/consult` (`action: "ttl_enqueue"`): Scenario A TTL window coalescer.
    pub async fn ttl_enqueue(
        &self,
        req: &TtlEnqueueRequest<'_>,
    ) -> Result<TtlWindowDecision, KontinuumBridgeError> {
        let wire = WireTtlEnqueueRequest {
            action: "ttl_enqueue",
            request_id: req.request_id,
            payload: req.payload,
            now_ms: req.now_ms,
            urgent: req.urgent,
        };
        self.post_typed("/v1/graph-kv/consult", &wire).await
    }

    /// `POST /v1/graph-kv/consult` (`action: "ttl_keepalive"`): cost-gated TTL keepalive ping.
    /// Fails closed if `c_cold == 0` so callers must supply explicit provider pricing.
    pub async fn ttl_keepalive(
        &self,
        req: &TtlKeepaliveRequest,
    ) -> Result<TtlKeepaliveResponse, KontinuumBridgeError> {
        if req.c_cold == 0 {
            return Err(KontinuumBridgeError::Protocol(
                "ttl_keepalive requires positive caller-supplied c_cold".to_owned(),
            ));
        }
        let wire = WireTtlKeepaliveRequest {
            action: "ttl_keepalive",
            now_ms: req.now_ms,
            expected_calls: req.expected_calls,
            c_ping: req.c_ping,
            c_warm: req.c_warm,
            c_cold: req.c_cold,
        };
        self.post_typed("/v1/graph-kv/consult", &wire).await
    }

    /// `POST /v1/graph-kv/consult` (`action: "ttl_stats"`): inspect Scenario A coalescer counters.
    pub async fn ttl_stats(&self) -> Result<TtlCoalescerStatsResponse, KontinuumBridgeError> {
        let wire = WireActionOnlyRequest {
            action: "ttl_stats",
        };
        self.post_typed("/v1/graph-kv/consult", &wire).await
    }

    /// `POST /v1/graph-kv/consult` (`action: "writeback"`): Anti-LWW feedback writeback.
    pub async fn writeback_frontier_feedback(
        &self,
        req: &FrontierWritebackRequest<'_>,
    ) -> Result<FrontierWritebackResponse, KontinuumBridgeError> {
        let wire = WireWritebackRequest {
            action: "writeback",
            consult_epoch: req.consult_epoch,
            finding_id: req.finding_id,
            claim_kind: req.claim_kind.as_str(),
            target_key: req.target_key,
            value: req.value,
            oracle_verified: req.oracle_verified,
            provider: req.provider,
        };
        self.post_typed("/v1/graph-kv/consult", &wire).await
    }

    /// `GET /v1/graph-kv/consult`: read shared M1 + advisory feedback inherited by all peers.
    pub async fn read_shared_feedback(
        &self,
    ) -> Result<SharedFeedbackResponse, KontinuumBridgeError> {
        self.get_typed("/v1/graph-kv/consult").await
    }

    /// `POST /v1/graph-kv/reconcile` (`action: "bind_live_session"`): bind a live
    /// Kontinuum GPU inference session ID to Marlin claim/file dependency keys.
    pub async fn bind_live_session(
        &self,
        req: &LiveSessionFactBindingRequest<'_>,
    ) -> Result<LiveSessionFactBindingResponse, KontinuumBridgeError> {
        let wire = WireBindLiveSessionRequest {
            action: "bind_live_session",
            session_id: req.session_id,
            fact_keys: req.fact_keys,
        };
        self.post_typed("/v1/graph-kv/reconcile", &wire).await
    }

    /// `POST /v1/graph-kv/reconcile`: push Marlin invalidations into Kontinuum Lever B C11 custody.
    pub async fn reconcile_invalidations(
        &self,
        req: &ReconcileInvalidationsRequest<'_>,
    ) -> Result<ReconcileReclaimResponse, KontinuumBridgeError> {
        let wire = WireReconcileRequest {
            action: "reconcile",
            invalidated_claims: req.invalidated_claims,
            structural_drifted: req.structural_drifted,
            neg_expansions: req.neg_expansions,
            kv_rejected: req.kv_rejected,
        };
        self.post_typed("/v1/graph-kv/reconcile", &wire).await
    }

    async fn get_typed<R: DeserializeOwned>(&self, path: &str) -> Result<R, KontinuumBridgeError> {
        let url = self.config.endpoint.join_path(path)?;
        self.send_and_decode(self.http.request(Method::GET, url))
            .await
    }

    pub(crate) async fn post_typed<B: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<R, KontinuumBridgeError> {
        let url = self.config.endpoint.join_path(path)?;
        self.send_and_decode(self.http.request(Method::POST, url).json(body))
            .await
    }

    async fn send_and_decode<R: DeserializeOwned>(
        &self,
        req: reqwest::RequestBuilder,
    ) -> Result<R, KontinuumBridgeError> {
        let mut resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                KontinuumBridgeError::Timeout
            } else {
                KontinuumBridgeError::Io(e.to_string())
            }
        })?;
        let status = resp.status();
        let max_bytes = self.config.max_response_bytes;
        if let Some(cl) = resp.content_length()
            && cl as usize > max_bytes
        {
            return Err(KontinuumBridgeError::Protocol(format!(
                "response Content-Length {cl} exceeds {max_bytes}-byte ceiling"
            )));
        }
        let mut buf = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| {
            if e.is_timeout() {
                KontinuumBridgeError::Timeout
            } else {
                KontinuumBridgeError::Io(e.to_string())
            }
        })? {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return Err(KontinuumBridgeError::Protocol(format!(
                    "response exceeded {max_bytes}-byte ceiling"
                )));
            }
            buf.extend_from_slice(&chunk);
        }
        if !status.is_success() {
            return Err(KontinuumBridgeError::HttpStatus {
                status: status.as_u16(),
                body: String::from_utf8_lossy(&buf).into_owned(),
            });
        }
        serde_json::from_slice(&buf)
            .map_err(|e| KontinuumBridgeError::Protocol(format!("invalid response schema: {e}")))
    }
}
