// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Asynchronous non-blocking Frontier consultation pipeline with Scenario A TTL
//! window coalescing and Anti-LWW epoch-fenced writeback.
//!
//! Coordinates Marlin's `EvidenceFrontier`, Kontinuum's `/v1/graph-kv/consult`
//! router + TTL coalescer, and concurrent Frontier calls spawned on Tokio so
//! local Metal peers continue Wave 1/Wave 2 execution without blocking on remote
//! API latency.

use std::future::Future;
use std::sync::{Arc, Mutex};

use tokio::task::JoinHandle;

use super::kontinuum_bridge::{
    ClaimKind, ConsultationAction, ConsultationCapability, ConsultationRouteRequest,
    DistilledFrontierPacket, FrontierWritebackResponse, KontinuumBridgeError,
    KontinuumGraphKvHttpClient, TtlCoalescerStatsResponse, TtlEnqueueRequest, TtlKeepaliveAction,
    TtlKeepaliveRequest, TtlKeepaliveResponse, WritebackTier,
};
use super::peer_coordinator::{FindingId, PeerAdvisoryWritebackRequest, PeerSessionCoordinator};
use super::proto::EvidenceFrontier;

/// Strict parsed action returned by Kontinuum's Scenario A TTL window coalescer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TtlWindowActionKind {
    EnqueueWait,
    FlushWarmHit,
    FlushColdWindow,
}

impl TtlWindowActionKind {
    pub fn parse(raw: &str) -> Result<Self, KontinuumBridgeError> {
        match raw {
            "enqueue_wait" => Ok(Self::EnqueueWait),
            "flush_warm_hit" => Ok(Self::FlushWarmHit),
            "flush_cold_window" => Ok(Self::FlushColdWindow),
            other => Err(KontinuumBridgeError::Protocol(format!(
                "unknown Kontinuum TTL window action: {other}"
            ))),
        }
    }
}

/// Explicit telemetry counters for [`AsyncFrontierConsultPipeline`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConsultPipelineMetrics {
    pub routed_total: u64,
    pub bypassed_m1: u64,
    pub local_accumulate: u64,
    pub ttl_enqueued_wait: u64,
    pub ttl_flushed_warm: u64,
    pub ttl_flushed_cold: u64,
    pub ttl_keepalive_pings_sent: u64,
    pub ttl_keepalive_noops: u64,
    pub async_consults_dispatched: u64,
    pub writebacks_admitted: u64,
    pub writebacks_stale_rejected: u64,
    pub writebacks_conflict_preserved: u64,
}

/// Caller input to [`AsyncFrontierConsultPipeline::route_coalesce_and_spawn`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsyncConsultDispatchRequest<'a> {
    pub request_id: &'a str,
    pub frontier: &'a EvidenceFrontier,
    pub capability: ConsultationCapability,
    pub requires_repo_context: bool,
    pub distilled_ready: bool,
    pub focus_slices: &'a [String],
    pub raw_bytes: usize,
    pub now_ms: u64,
    pub urgent: bool,
}

/// Frontier reply returned by the asynchronous upstream consultation callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontierConsultReply {
    pub finding_value: String,
    pub provider: String,
    pub oracle_verified: bool,
}

/// Settled result after awaiting an overlapped Frontier consultation and applying
/// Anti-LWW epoch-fenced writeback into Kontinuum's shared Org context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontierConsultSettled {
    pub consult_epoch: u64,
    pub ttl_action: TtlWindowActionKind,
    pub flushed_count: usize,
    pub cache_expires_at: u64,
    pub reply: FrontierConsultReply,
    pub writeback: FrontierWritebackResponse,
}

/// Non-blocking handle to an in-flight Frontier consultation running concurrently
/// alongside local Metal peer waves.
pub struct PendingFrontierConsultHandle {
    consult_epoch: u64,
    packet: DistilledFrontierPacket,
    ttl_action: TtlWindowActionKind,
    flushed_count: usize,
    cache_expires_at: u64,
    join: JoinHandle<Result<FrontierConsultReply, KontinuumBridgeError>>,
    metrics: Arc<Mutex<ConsultPipelineMetrics>>,
}

impl PendingFrontierConsultHandle {
    #[must_use]
    pub fn consult_epoch(&self) -> u64 {
        self.consult_epoch
    }

    #[must_use]
    pub fn distilled_packet(&self) -> &DistilledFrontierPacket {
        &self.packet
    }

    #[must_use]
    pub fn ttl_action(&self) -> TtlWindowActionKind {
        self.ttl_action
    }

    #[must_use]
    pub fn flushed_count(&self) -> usize {
        self.flushed_count
    }

    #[must_use]
    pub fn cache_expires_at(&self) -> u64 {
        self.cache_expires_at
    }

    /// Awaits the background Frontier consultation and writes its finding back
    /// into Kontinuum's shared Org context under Anti-LWW epoch fencing at
    /// `self.consult_epoch()`.
    pub async fn await_and_writeback(
        self,
        coordinator: &PeerSessionCoordinator,
        finding_id: &FindingId,
        claim_kind: &ClaimKind,
        target_key: &str,
    ) -> Result<FrontierConsultSettled, KontinuumBridgeError> {
        if target_key.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "target_key must be non-empty".to_owned(),
            ));
        }
        let reply = self.join.await.map_err(|e| {
            KontinuumBridgeError::Io(format!("async Frontier consultation task failed: {e}"))
        })??;
        if reply.provider.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "FrontierConsultReply.provider must be non-empty".to_owned(),
            ));
        }
        let writeback = coordinator
            .writeback_advisory(&PeerAdvisoryWritebackRequest {
                consult_epoch: self.consult_epoch,
                finding_id,
                claim_kind,
                target_key,
                value: &reply.finding_value,
                oracle_verified: reply.oracle_verified,
                provider: &reply.provider,
            })
            .await?;

        {
            let mut m = self.metrics.lock().map_err(|_| {
                KontinuumBridgeError::Protocol("consult pipeline metrics mutex poisoned".to_owned())
            })?;
            match writeback.tier {
                WritebackTier::M2FrontierAdvisory | WritebackTier::M1VerifiedPromoted => {
                    m.writebacks_admitted = m.writebacks_admitted.saturating_add(1);
                }
                WritebackTier::RejectedStaleEpoch => {
                    m.writebacks_stale_rejected = m.writebacks_stale_rejected.saturating_add(1);
                }
                WritebackTier::EpistemicConflict => {
                    m.writebacks_conflict_preserved =
                        m.writebacks_conflict_preserved.saturating_add(1);
                }
            }
        }

        Ok(FrontierConsultSettled {
            consult_epoch: self.consult_epoch,
            ttl_action: self.ttl_action,
            flushed_count: self.flushed_count,
            cache_expires_at: self.cache_expires_at,
            reply,
            writeback,
        })
    }
}

/// Fail-closed outcome of routing + Scenario A TTL coalescing on Kontinuum.
pub enum ConsultDispatchOutcome {
    BypassedM1 {
        epoch: u64,
    },
    RequiresLocalDistillation {
        epoch: u64,
    },
    CoalescedInTtlWindow {
        epoch: u64,
        packet: DistilledFrontierPacket,
        cache_expires_at: u64,
    },
    DispatchedAsync(PendingFrontierConsultHandle),
}

/// Native Marlin asynchronous Frontier consultation & TTL window pipeline.
#[derive(Clone, Debug)]
pub struct AsyncFrontierConsultPipeline {
    client: KontinuumGraphKvHttpClient,
    metrics: Arc<Mutex<ConsultPipelineMetrics>>,
}

impl AsyncFrontierConsultPipeline {
    #[must_use]
    pub fn new(client: KontinuumGraphKvHttpClient) -> Self {
        Self {
            client,
            metrics: Arc::new(Mutex::new(ConsultPipelineMetrics::default())),
        }
    }

    pub fn metrics(&self) -> Result<ConsultPipelineMetrics, KontinuumBridgeError> {
        let guard = self.metrics.lock().map_err(|_| {
            KontinuumBridgeError::Protocol("consult pipeline metrics mutex poisoned".to_owned())
        })?;
        Ok(guard.clone())
    }

    /// Evaluates Kontinuum's cost-gated Scenario A TTL keepalive policy
    /// (`POST /v1/graph-kv/consult`, `action: "ttl_keepalive"`) and updates
    /// pipeline telemetry counters.
    pub async fn evaluate_ttl_keepalive(
        &self,
        req: &TtlKeepaliveRequest,
    ) -> Result<TtlKeepaliveResponse, KontinuumBridgeError> {
        let resp = self.client.ttl_keepalive(req).await?;
        let mut m = self.metrics.lock().map_err(|_| {
            KontinuumBridgeError::Protocol("consult pipeline metrics mutex poisoned".to_owned())
        })?;
        match resp.action {
            TtlKeepaliveAction::SendKeepalive => {
                m.ttl_keepalive_pings_sent = m.ttl_keepalive_pings_sent.saturating_add(1);
            }
            TtlKeepaliveAction::Noop => {
                m.ttl_keepalive_noops = m.ttl_keepalive_noops.saturating_add(1);
            }
        }
        Ok(resp)
    }

    /// Reads Kontinuum's live Scenario A TTL coalescer counters
    /// (`POST /v1/graph-kv/consult`, `action: "ttl_stats"`).
    pub async fn ttl_stats(&self) -> Result<TtlCoalescerStatsResponse, KontinuumBridgeError> {
        self.client.ttl_stats().await
    }

    /// Evaluates Kontinuum's dual-trigger router (`action: "route"`), runs
    /// Scenario A TTL coalescing (`action: "ttl_enqueue"`) when Frontier
    /// consultation is admitted, and spawns `consult_fn(packet)` concurrently on
    /// Tokio whenever the TTL window flushes warm or cold.
    pub async fn route_coalesce_and_spawn<F, Fut>(
        &self,
        req: &AsyncConsultDispatchRequest<'_>,
        consult_fn: F,
    ) -> Result<ConsultDispatchOutcome, KontinuumBridgeError>
    where
        F: FnOnce(DistilledFrontierPacket) -> Fut,
        Fut: Future<Output = Result<FrontierConsultReply, KontinuumBridgeError>> + Send + 'static,
    {
        if req.request_id.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "request_id must be non-empty".to_owned(),
            ));
        }

        let routed = self
            .client
            .route_evidence_frontier(&ConsultationRouteRequest {
                frontier: req.frontier,
                capability: req.capability,
                requires_repo_context: req.requires_repo_context,
                distilled_ready: req.distilled_ready,
                focus_slices: req.focus_slices,
                raw_bytes: req.raw_bytes,
            })
            .await?;

        {
            let mut m = self.metrics.lock().map_err(|_| {
                KontinuumBridgeError::Protocol("consult pipeline metrics mutex poisoned".to_owned())
            })?;
            m.routed_total = m.routed_total.saturating_add(1);
            match routed.action {
                ConsultationAction::BypassM1 => {
                    m.bypassed_m1 = m.bypassed_m1.saturating_add(1);
                }
                ConsultationAction::LocalAccumulate => {
                    m.local_accumulate = m.local_accumulate.saturating_add(1);
                }
                ConsultationAction::ConsultFrontier => {}
            }
        }

        match routed.action {
            ConsultationAction::BypassM1 => {
                return Ok(ConsultDispatchOutcome::BypassedM1 {
                    epoch: routed.epoch,
                });
            }
            ConsultationAction::LocalAccumulate => {
                return Ok(ConsultDispatchOutcome::RequiresLocalDistillation {
                    epoch: routed.epoch,
                });
            }
            ConsultationAction::ConsultFrontier => {}
        }

        let packet = routed.distilled_packet.ok_or_else(|| {
            KontinuumBridgeError::Protocol(
                "Kontinuum consult route returned consult_frontier without distilled_packet"
                    .to_owned(),
            )
        })?;
        let payload_summary = format!(
            "epoch={}:hash={}:bytes={}",
            packet.consult_epoch, packet.backbone_hash, packet.distilled_bytes
        );

        let ttl = self
            .client
            .ttl_enqueue(&TtlEnqueueRequest {
                request_id: req.request_id,
                payload: &payload_summary,
                now_ms: req.now_ms,
                urgent: req.urgent,
            })
            .await?;
        let ttl_action = TtlWindowActionKind::parse(&ttl.action)?;

        {
            let mut m = self.metrics.lock().map_err(|_| {
                KontinuumBridgeError::Protocol("consult pipeline metrics mutex poisoned".to_owned())
            })?;
            match ttl_action {
                TtlWindowActionKind::EnqueueWait => {
                    m.ttl_enqueued_wait = m.ttl_enqueued_wait.saturating_add(1);
                }
                TtlWindowActionKind::FlushWarmHit => {
                    m.ttl_flushed_warm = m.ttl_flushed_warm.saturating_add(1);
                    m.async_consults_dispatched = m.async_consults_dispatched.saturating_add(1);
                }
                TtlWindowActionKind::FlushColdWindow => {
                    m.ttl_flushed_cold = m.ttl_flushed_cold.saturating_add(1);
                    m.async_consults_dispatched = m.async_consults_dispatched.saturating_add(1);
                }
            }
        }

        match ttl_action {
            TtlWindowActionKind::EnqueueWait => Ok(ConsultDispatchOutcome::CoalescedInTtlWindow {
                epoch: packet.consult_epoch,
                packet,
                cache_expires_at: ttl.cache_expires_at,
            }),
            TtlWindowActionKind::FlushWarmHit | TtlWindowActionKind::FlushColdWindow => {
                let consult_epoch = packet.consult_epoch;
                let fut = consult_fn(packet.clone());
                let join = tokio::spawn(fut);
                Ok(ConsultDispatchOutcome::DispatchedAsync(
                    PendingFrontierConsultHandle {
                        consult_epoch,
                        packet,
                        ttl_action,
                        flushed_count: ttl.flushed_count,
                        cache_expires_at: ttl.cache_expires_at,
                        join,
                        metrics: Arc::clone(&self.metrics),
                    },
                ))
            }
        }
    }
}
