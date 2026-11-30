// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Governance host session lifecycle, lease enforcement, and breaker state transitions.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

use marlin_agent_app_server::{
    StorageCasStore,
    ui_grpc::MyGoBridgeHost,
    wire::marlin::{
        gate::v1::{GateKind, GraphHumanDecision, PendingGate},
        projection::v1::{GraphRecordView, GraphTrajectoryEvent, GraphVisibleSurface},
    },
};
use marlin_agent_kernel::{
    DerivationId, GovernanceAdmissionError, GovernanceGateSnapshot, GovernedSubjectName,
};
use marlin_agent_storage::AgentStorage;

use crate::GovernancePolicyVectorProjection;

use super::controller::GovernanceHostController;
use super::fact_store::{
    CedarProbeResult, GOVERNANCE_AUTHORITY_NODE_KIND, GOVERNANCE_AUTHORITY_RECORD_ID,
    GOVERNANCE_AUTHORITY_RECORD_KIND, GOVERNANCE_AUTHORITY_RUN_ID, GOVERNANCE_REARM_GATE_PREFIX,
    GovernanceFactStore, fact_store_checkpoint_key,
};

static GOVERNANCE_TRAJECTORY_SEQ: AtomicU64 = AtomicU64::new(1);
use super::policy_bridge::{
    parse_verified_step_up_actor, projection_to_kernel_envelope,
};

impl GovernanceHostController {
    pub async fn persist_to_cas<S: AgentStorage + Clone + 'static>(
        &self,
        cas: &StorageCasStore<S>,
        checkpoint_key: &str,
    ) -> Result<(), String> {
        let gate_bytes = self
            .gate
            .export_durable_checkpoint_bytes()
            .map_err(|e| format!("export durable governance checkpoint: {e}"))?;
        let fact_bytes = {
            let meta = self.meta.lock().expect("host governance meta poisoned");
            meta.facts.to_canonical_bytes()
        };
        cas.put_blob(&fact_store_checkpoint_key(checkpoint_key), fact_bytes)
            .await
            .map_err(|e| format!("persist durable governance fact graph to CAS: {e}"))?;
        cas.put_blob(checkpoint_key, gate_bytes)
            .await
            .map_err(|e| format!("persist durable governance checkpoint to CAS: {e}"))
    }

    /// Restores tamper-evident `MGV1` gate state and companion `MGF1` fact-graph state from
    /// Turso CAS on daemon boot.
    ///
    /// Returns:
    /// - `Ok(None)` when no prior checkpoint exists in CAS (cold boot).
    /// - `Ok(Some((snap, "restored")))` when valid persisted checkpoints were restored.
    /// - `Ok(Some((snap, "corrupt_fail_closed")))` when either `MGV1` or `MGF1` failed SHA-256
    ///   or schema integrity checks and the host automatically failed closed (`tripped = true`).
    pub async fn restore_from_cas<S: AgentStorage + Clone + 'static>(
        &self,
        host: &MyGoBridgeHost,
        cas: &StorageCasStore<S>,
        checkpoint_key: &str,
    ) -> Result<Option<(GovernanceGateSnapshot, &'static str)>, String> {
        let Some(bytes) = cas
            .get_blob(checkpoint_key)
            .await
            .map_err(|e| format!("read durable governance checkpoint from CAS: {e}"))?
        else {
            return Ok(None);
        };

        match self.gate.restore_durable_checkpoint_bytes(&bytes) {
            Ok(snap) => {
                let fact_key = fact_store_checkpoint_key(checkpoint_key);
                if let Some(fact_bytes) = cas
                    .get_blob(&fact_key)
                    .await
                    .map_err(|e| format!("read durable governance fact graph from CAS: {e}"))?
                {
                    match GovernanceFactStore::from_canonical_bytes(&fact_bytes) {
                        Ok(restored_facts) => {
                            {
                                let mut meta =
                                    self.meta.lock().expect("host governance meta poisoned");
                                meta.facts = restored_facts;
                            }
                            self.sync_gate_resource_scopes();
                        }
                        Err(detail) => {
                            let tripped_snap = self
                                .gate
                                .trip_corrupt_durable_state(&format!("fact-graph:{detail}"))
                                .map_err(|e| format!("trip corrupt fact-graph fail-closed: {e}"))?;
                            let note = format!(
                                "corrupt durable governance fact-graph checkpoint (fail-closed): {detail}"
                            );
                            self.ensure_rearm_gate_enqueued(
                                host,
                                tripped_snap.breaker.trip_epoch.get(),
                                &note,
                            );
                            let published = self.publish_snapshot(
                                host,
                                "governance_boot_corrupt_fail_closed",
                                &note,
                            )?;
                            return Ok(Some((published, "corrupt_fail_closed")));
                        }
                    }
                }
                {
                    let mut meta = self.meta.lock().expect("host governance meta poisoned");
                    meta.policy_revision_seq = meta.policy_revision_seq.max(snap.policy_revision);
                    if !snap.breaker.tripped {
                        meta.active_rearm_gate_id = None;
                    }
                }
                let note = format!(
                    "restored durable governance checkpoint (trip_epoch={}, rev_epoch={})",
                    snap.breaker.trip_epoch.get(),
                    snap.revocation_epoch.get()
                );
                if snap.breaker.tripped {
                    self.ensure_rearm_gate_enqueued(host, snap.breaker.trip_epoch.get(), &note);
                }
                let published = self.publish_snapshot(host, "governance_boot_restored", &note)?;
                Ok(Some((published, "restored")))
            }
            Err(GovernanceAdmissionError::CorruptDurableCheckpoint(detail)) => {
                let snap = self
                    .gate
                    .snapshot()
                    .map_err(|e| format!("snapshot fail-closed corrupt recovery: {e}"))?;
                let note = format!("corrupt durable governance checkpoint (fail-closed): {detail}");
                self.ensure_rearm_gate_enqueued(host, snap.breaker.trip_epoch.get(), &note);
                let published =
                    self.publish_snapshot(host, "governance_boot_corrupt_fail_closed", &note)?;
                Ok(Some((published, "corrupt_fail_closed")))
            }
            Err(other) => Err(format!("restore durable governance checkpoint: {other}")),
        }
    }

    /// Crash-consistent durable variant of `apply_scheme_projection`: flushes the updated
    /// tamper-evident checkpoint to Turso CAS BEFORE publishing to gRPC clients.
    pub async fn apply_scheme_projection_durable<S: AgentStorage + Clone + 'static>(
        &self,
        host: &MyGoBridgeHost,
        cas: Option<&StorageCasStore<S>>,
        checkpoint_key: Option<&str>,
        proj: &GovernancePolicyVectorProjection,
        node_id: &str,
        note: &str,
    ) -> Result<GovernanceGateSnapshot, String> {
        let envelope = projection_to_kernel_envelope(proj)
            .map_err(|e| format!("validate scheme proof envelope: {e}"))?;
        let _receipt = self
            .gate
            .synchronize_proof_envelope(&envelope)
            .map_err(|e| format!("synchronize scheme proof envelope: {e}"))?;
        self.sync_gate_resource_scopes();
        if let (Some(store), Some(key)) = (cas, checkpoint_key) {
            self.persist_to_cas(store, key).await?;
        }
        let snap = self
            .gate
            .snapshot()
            .map_err(|e| format!("snapshot governance gate: {e}"))?;
        if snap.breaker.tripped {
            self.ensure_rearm_gate_enqueued(host, snap.breaker.trip_epoch.get(), note);
        } else {
            let mut meta = self.meta.lock().expect("host governance meta poisoned");
            meta.active_rearm_gate_id = None;
            meta.last_event_note = note.to_owned();
        }
        self.publish_snapshot(host, node_id, note)
    }

    /// Crash-consistent durable variant of `apply_operator_estop`: flushes E-Stop latch
    /// to Turso CAS BEFORE publishing to gRPC clients.
    pub async fn apply_operator_estop_durable<S: AgentStorage + Clone + 'static>(
        &self,
        host: &MyGoBridgeHost,
        cas: Option<&StorageCasStore<S>>,
        checkpoint_key: Option<&str>,
        actor: &str,
        reason: &str,
    ) -> Result<GovernanceGateSnapshot, String> {
        let snap = self
            .gate
            .trip_operator_estop(actor, reason)
            .map_err(|e| format!("trip operator e-stop: {e}"))?;
        if let (Some(store), Some(key)) = (cas, checkpoint_key) {
            self.persist_to_cas(store, key).await?;
        }
        let note = format!("operator e-stop tripped by {actor}: {reason}");
        self.ensure_rearm_gate_enqueued(host, snap.breaker.trip_epoch.get(), &note);
        self.publish_snapshot(host, "governance_operator_estop", &note)
    }

    /// Crash-consistent durable variant of `handle_claimed_gate_decision`: flushes updated
    /// breaker/epoch state to Turso CAS BEFORE publishing to gRPC clients.
    pub async fn handle_claimed_gate_decision_durable<S: AgentStorage + Clone + 'static>(
        &self,
        host: &MyGoBridgeHost,
        cas: Option<&StorageCasStore<S>>,
        checkpoint_key: Option<&str>,
        gate_id: &str,
        decision: i32,
        note: Option<&str>,
    ) -> bool {
        if !gate_id.starts_with(GOVERNANCE_REARM_GATE_PREFIX) {
            return false;
        }
        let expected_match = {
            let meta = self.meta.lock().expect("host governance meta poisoned");
            meta.active_rearm_gate_id.as_deref() == Some(gate_id)
        };
        if !expected_match {
            let _ = self.publish_snapshot(
                host,
                "governance_rearm_stale_gate",
                &format!("ignored stale re-arm gate {gate_id}"),
            );
            return true;
        }

        if decision != GraphHumanDecision::Approve as i32 {
            let msg = format!("step-up re-arm rejected on {gate_id}");
            if let Ok(snap) = self.gate.snapshot()
                && snap.breaker.tripped
            {
                self.rotate_rearm_gate(host, snap.breaker.trip_epoch.get(), &msg);
            }
            let _ = self.publish_snapshot(host, "governance_rearm_rejected", &msg);
            return true;
        }

        let actor = match parse_verified_step_up_actor(note) {
            Ok(a) => a,
            Err(err) => {
                let msg = format!("step-up attestation invalid on {gate_id}: {err}");
                if let Ok(snap) = self.gate.snapshot()
                    && snap.breaker.tripped
                {
                    self.rotate_rearm_gate(host, snap.breaker.trip_epoch.get(), &msg);
                }
                let _ = self.publish_snapshot(host, "governance_rearm_denied", &msg);
                return true;
            }
        };

        match self.gate.rearm_by_verified_human(actor) {
            Ok((receipt, _snap)) => {
                if let (Some(store), Some(key)) = (cas, checkpoint_key)
                    && let Err(persist_err) = self.persist_to_cas(store, key).await
                {
                    let msg = format!(
                        "step-up re-arm aborted fail-closed (durable CAS persist failed): {persist_err}"
                    );
                    let _ = self.gate.trip_operator_estop(
                        "governance-host",
                        &format!("rearm-cas-persist-failed:{persist_err}"),
                    );
                    if let Ok(snap) = self.gate.snapshot()
                        && snap.breaker.tripped
                    {
                        self.rotate_rearm_gate(host, snap.breaker.trip_epoch.get(), &msg);
                    }
                    let _ = self.publish_snapshot(host, "governance_rearm_persist_failed", &msg);
                    return true;
                }
                {
                    let mut meta = self.meta.lock().expect("host governance meta poisoned");
                    meta.active_rearm_gate_id = None;
                }
                let msg = format!(
                    "step-up re-arm approved by {} (epoch {} -> {})",
                    receipt.approved_by,
                    receipt.previous_epoch.get(),
                    receipt.new_epoch.get()
                );
                let _ = self.publish_snapshot(host, "governance_rearm_approved", &msg);
            }
            Err(err) => {
                let msg = format!("step-up re-arm denied fail-closed: {err}");
                if let Ok(snap) = self.gate.snapshot()
                    && snap.breaker.tripped
                {
                    self.rotate_rearm_gate(host, snap.breaker.trip_epoch.get(), &msg);
                }
                let _ = self.publish_snapshot(host, "governance_rearm_denied", &msg);
            }
        }
        true
    }

    /// Synchronizes a live Scheme VM 14-slot projection into Rust's `GovernanceAdmissionGate`,
    /// enqueues a one-shot `ApprovalGateService` Step-Up Re-Arm gate if tripped, and publishes
    /// the authoritative snapshot over `ProjectionQueryService`.
    pub fn apply_scheme_projection(
        &self,
        host: &MyGoBridgeHost,
        proj: &GovernancePolicyVectorProjection,
        node_id: &str,
        note: &str,
    ) -> Result<GovernanceGateSnapshot, String> {
        let envelope = projection_to_kernel_envelope(proj)
            .map_err(|e| format!("validate scheme proof envelope: {e}"))?;
        let _receipt = self
            .gate
            .synchronize_proof_envelope(&envelope)
            .map_err(|e| format!("synchronize scheme proof envelope: {e}"))?;
        self.sync_gate_resource_scopes();
        let snap = self
            .gate
            .snapshot()
            .map_err(|e| format!("snapshot governance gate: {e}"))?;
        if snap.breaker.tripped {
            self.ensure_rearm_gate_enqueued(host, snap.breaker.trip_epoch.get(), note);
        } else {
            let mut meta = self.meta.lock().expect("host governance meta poisoned");
            meta.active_rearm_gate_id = None;
            meta.last_event_note = note.to_owned();
        }
        self.publish_snapshot(host, node_id, note)
    }

    /// Trips the authoritative `ExecutionCircuitBreaker` fail-closed on operator E-Stop,
    /// enqueues a one-shot `ApprovalGateService` Step-Up Re-Arm gate, and publishes the update.
    pub fn apply_operator_estop(
        &self,
        host: &MyGoBridgeHost,
        actor: &str,
        reason: &str,
    ) -> Result<GovernanceGateSnapshot, String> {
        let snap = self
            .gate
            .trip_operator_estop(actor, reason)
            .map_err(|e| format!("trip operator e-stop: {e}"))?;
        let note = format!("operator e-stop tripped by {actor}: {reason}");
        self.ensure_rearm_gate_enqueued(host, snap.breaker.trip_epoch.get(), &note);
        self.publish_snapshot(host, "governance_operator_estop", &note)
    }

    /// Processes a claimed one-shot `ApprovalGateService::submit_graph_human_decision` event.
    /// Returns `true` if `gate_id` belonged to this controller's Step-Up Re-Arm workflow.
    pub fn handle_claimed_gate_decision(
        &self,
        host: &MyGoBridgeHost,
        gate_id: &str,
        decision: i32,
        note: Option<&str>,
    ) -> bool {
        if !gate_id.starts_with(GOVERNANCE_REARM_GATE_PREFIX) {
            return false;
        }
        let expected_match = {
            let meta = self.meta.lock().expect("host governance meta poisoned");
            meta.active_rearm_gate_id.as_deref() == Some(gate_id)
        };
        if !expected_match {
            let _ = self.publish_snapshot(
                host,
                "governance_rearm_stale_gate",
                &format!("ignored stale re-arm gate {gate_id}"),
            );
            return true;
        }

        if decision != GraphHumanDecision::Approve as i32 {
            let msg = format!("step-up re-arm rejected on {gate_id}");
            if let Ok(snap) = self.gate.snapshot()
                && snap.breaker.tripped
            {
                self.rotate_rearm_gate(host, snap.breaker.trip_epoch.get(), &msg);
            }
            let _ = self.publish_snapshot(host, "governance_rearm_rejected", &msg);
            return true;
        }

        let actor = match parse_verified_step_up_actor(note) {
            Ok(a) => a,
            Err(err) => {
                let msg = format!("step-up attestation invalid on {gate_id}: {err}");
                if let Ok(snap) = self.gate.snapshot()
                    && snap.breaker.tripped
                {
                    self.rotate_rearm_gate(host, snap.breaker.trip_epoch.get(), &msg);
                }
                let _ = self.publish_snapshot(host, "governance_rearm_denied", &msg);
                return true;
            }
        };

        match self.gate.rearm_by_verified_human(actor) {
            Ok((receipt, _snap)) => {
                {
                    let mut meta = self.meta.lock().expect("host governance meta poisoned");
                    meta.active_rearm_gate_id = None;
                }
                let msg = format!(
                    "step-up re-arm approved by {} (epoch {} -> {})",
                    receipt.approved_by,
                    receipt.previous_epoch.get(),
                    receipt.new_epoch.get()
                );
                let _ = self.publish_snapshot(host, "governance_rearm_approved", &msg);
            }
            Err(err) => {
                let msg = format!("step-up re-arm denied fail-closed: {err}");
                if let Ok(snap) = self.gate.snapshot()
                    && snap.breaker.tripped
                {
                    self.rotate_rearm_gate(host, snap.breaker.trip_epoch.get(), &msg);
                }
                let _ = self.publish_snapshot(host, "governance_rearm_denied", &msg);
            }
        }
        true
    }

    fn ensure_rearm_gate_enqueued(
        &self,
        host: &MyGoBridgeHost,
        trip_epoch: u64,
        prompt_note: &str,
    ) {
        let existing = {
            let meta = self.meta.lock().expect("host governance meta poisoned");
            meta.active_rearm_gate_id.clone()
        };
        if existing.is_some() {
            return;
        }
        self.rotate_rearm_gate(host, trip_epoch, prompt_note);
    }

    fn rotate_rearm_gate(&self, host: &MyGoBridgeHost, trip_epoch: u64, prompt_note: &str) {
        let gate_id = {
            let mut meta = self.meta.lock().expect("host governance meta poisoned");
            meta.rearm_gate_seq = meta.rearm_gate_seq.saturating_add(1);
            let id = if meta.rearm_gate_seq == 1 {
                format!("{GOVERNANCE_REARM_GATE_PREFIX}{trip_epoch}")
            } else {
                format!(
                    "{GOVERNANCE_REARM_GATE_PREFIX}{trip_epoch}-r{}",
                    meta.rearm_gate_seq
                )
            };
            meta.active_rearm_gate_id = Some(id.clone());
            id
        };
        host.enqueue_pending_gate(PendingGate {
            gate_id,
            kind: GateKind::GraphHumanGate as i32,
            turn: None,
            call_id: None,
            tool_or_node_name: "governance.breaker.rearm".to_owned(),
            prompt: format!(
                "RFC 9470 Human Step-Up required to re-arm ExecutionCircuitBreaker (epoch {trip_epoch}): {prompt_note}"
            ),
            details_heading: "Rust+Scheme Governance Authority E-Stop Re-Arm".to_owned(),
            choices: Vec::new(),
            card: None,
            created_at_unix_ms: 1,
            expires_at_unix_ms: None,
        });
    }

    /// Publishes the authoritative Rust+Scheme governance snapshot into both
    /// `QueryProjectGraph` (`GraphVisibleSurface::Evidence`) and live `WatchGraphTrajectory`.
    pub fn publish_snapshot(
        &self,
        host: &MyGoBridgeHost,
        node_id: &str,
        note: &str,
    ) -> Result<GovernanceGateSnapshot, String> {
        let snap = self
            .gate
            .snapshot()
            .map_err(|e| format!("snapshot governance gate: {e}"))?;
        let (rearm_gate_id, facts_snapshot, last_probe) = {
            let mut meta = self.meta.lock().expect("host governance meta poisoned");
            meta.last_event_note = note.to_owned();
            (
                meta.active_rearm_gate_id.clone().unwrap_or_default(),
                meta.facts.clone(),
                meta.last_cedar_probe.clone(),
            )
        };

        let facets = encode_snapshot_facets(
            &snap,
            &facts_snapshot,
            last_probe.as_ref(),
            &rearm_gate_id,
            note,
        );
        let record = GraphRecordView {
            record_id: GOVERNANCE_AUTHORITY_RECORD_ID.to_owned(),
            surface: GraphVisibleSurface::Evidence as i32,
            kind: GOVERNANCE_AUTHORITY_RECORD_KIND.to_owned(),
            title: "Scheme Governance Authority Snapshot".to_owned(),
            summary: format!(
                "admitted={} breaker_tripped={} trip_epoch={} rev_epoch={} fenced={} retracted={} cedar={}",
                snap.admitted,
                snap.breaker.tripped,
                snap.breaker.trip_epoch.get(),
                snap.revocation_epoch.get(),
                snap.fenced_actors.len(),
                snap.retracted_conclusions.len(),
                snap.cedar_policies.len(),
            ),
            source_path: Some("scheme/policy/governance.ss".to_owned()),
            start_line: None,
            end_line: None,
            facets: facets.clone(),
        };
        self.records.upsert_and_publish(host, record);

        let seq = GOVERNANCE_TRAJECTORY_SEQ.fetch_add(1, Ordering::Relaxed);
        host.publish_graph_trajectory_event(GraphTrajectoryEvent {
            event_id: format!("scheme-gov-ev-{seq}"),
            run_id: GOVERNANCE_AUTHORITY_RUN_ID.to_owned(),
            node_id: node_id.to_owned(),
            node_kind: GOVERNANCE_AUTHORITY_NODE_KIND.to_owned(),
            status: if snap.breaker.tripped {
                "tripped".to_owned()
            } else {
                "armed".to_owned()
            },
            node_receipt: None,
            metadata: facets,
        });
        Ok(snap)
    }
}

fn encode_snapshot_facets(
    snap: &GovernanceGateSnapshot,
    facts: &GovernanceFactStore,
    last_probe: Option<&CedarProbeResult>,
    rearm_gate_id: &str,
    note: &str,
) -> HashMap<String, String> {
    #[derive(serde::Serialize)]
    struct CedarWireEntry<'a> {
        policy_id: &'a str,
        source: &'a str,
    }
    #[derive(serde::Serialize)]
    struct DelegationWireEntry<'a> {
        parent: &'a str,
        child: &'a str,
    }
    #[derive(serde::Serialize)]
    struct TaintEdgeWireEntry<'a> {
        src: &'a str,
        dst: &'a str,
    }
    #[derive(serde::Serialize)]
    struct ContextFlowWireEntry<'a> {
        entry: &'a str,
        src_scope: &'a str,
        target: &'a str,
        dst_scope: &'a str,
    }
    #[derive(serde::Serialize)]
    struct DerivationWireEntry<'a> {
        derivation_id: &'a str,
        policy_id: &'a str,
        subject_premises: &'a [String],
        parent_derivations: &'a [String],
    }

    let fenced: Vec<&str> = snap
        .fenced_actors
        .iter()
        .map(GovernedSubjectName::as_str)
        .collect();
    let blocked: Vec<&str> = snap
        .blocked_tools
        .iter()
        .map(GovernedSubjectName::as_str)
        .collect();
    let retracted: Vec<&str> = snap
        .retracted_conclusions
        .iter()
        .map(DerivationId::as_str)
        .collect();
    let cedar: Vec<CedarWireEntry<'_>> = snap
        .cedar_policies
        .iter()
        .map(|p| CedarWireEntry {
            policy_id: p.policy_id.as_str(),
            source: p.source.as_str(),
        })
        .collect();
    let fact_delegations: Vec<DelegationWireEntry<'_>> = facts
        .delegation_edges
        .iter()
        .map(|(parent, child)| DelegationWireEntry {
            parent: parent.as_str(),
            child: child.as_str(),
        })
        .collect();
    let fact_revoked: Vec<&str> = facts.revoked_actors.iter().map(String::as_str).collect();
    let fact_flows: Vec<ContextFlowWireEntry<'_>> = facts
        .context_flows
        .iter()
        .map(|(entry, target)| ContextFlowWireEntry {
            entry: entry.as_str(),
            src_scope: facts
                .context_entries
                .get(entry)
                .map(String::as_str)
                .unwrap_or(""),
            target: target.as_str(),
            dst_scope: facts
                .target_scopes
                .get(target)
                .map(String::as_str)
                .unwrap_or(""),
        })
        .collect();
    let fact_declassified: Vec<&str> = facts
        .declassified_entries
        .iter()
        .map(String::as_str)
        .collect();
    let fact_retracted: Vec<&str> = facts
        .retracted_subjects
        .iter()
        .map(String::as_str)
        .collect();
    let fact_derivations: Vec<DerivationWireEntry<'_>> = facts
        .derivations
        .values()
        .map(|d| DerivationWireEntry {
            derivation_id: d.derivation_id.as_str(),
            policy_id: d.policy_id.as_str(),
            subject_premises: &d.subject_premises,
            parent_derivations: &d.parent_derivations,
        })
        .collect();
    let fact_taint_edges: Vec<TaintEdgeWireEntry<'_>> = facts
        .taint_edges
        .iter()
        .map(|(src, dst)| TaintEdgeWireEntry {
            src: src.as_str(),
            dst: dst.as_str(),
        })
        .collect();
    let fact_taint_sources: Vec<&str> = facts.taint_sources.iter().map(String::as_str).collect();
    let fact_taint_sinks: Vec<&str> = facts.taint_sinks.iter().map(String::as_str).collect();
    let fact_taint_sanitizers: Vec<&str> =
        facts.taint_sanitizers.iter().map(String::as_str).collect();

    let mut facets = HashMap::new();
    facets.insert("admitted".to_owned(), snap.admitted.to_string());
    facets.insert(
        "revocation_epoch".to_owned(),
        snap.revocation_epoch.get().to_string(),
    );
    facets.insert(
        "policy_revision".to_owned(),
        snap.policy_revision.to_string(),
    );
    facets.insert(
        "breaker_tripped".to_owned(),
        snap.breaker.tripped.to_string(),
    );
    facets.insert(
        "breaker_trip_epoch".to_owned(),
        snap.breaker.trip_epoch.get().to_string(),
    );
    facets.insert(
        "breaker_budget_used".to_owned(),
        snap.breaker.budget_used.to_string(),
    );
    facets.insert(
        "breaker_budget_limit".to_owned(),
        snap.breaker.budget_limit.to_string(),
    );
    facets.insert(
        "breaker_active_leases".to_owned(),
        snap.breaker.active_lease_count.to_string(),
    );
    facets.insert("rearm_gate_id".to_owned(), rearm_gate_id.to_owned());
    facets.insert(
        "assessment_digest".to_owned(),
        snap.assessment_digest
            .as_ref()
            .map(|d| d.as_str().to_owned())
            .unwrap_or_default(),
    );
    facets.insert(
        "taint_proof_digest".to_owned(),
        snap.taint_proof_digest
            .as_ref()
            .map(|d| d.as_str().to_owned())
            .unwrap_or_default(),
    );
    facets.insert(
        "fixpoint_proof_digest".to_owned(),
        snap.fixpoint_proof_digest
            .as_ref()
            .map(|d| d.as_str().to_owned())
            .unwrap_or_default(),
    );
    facets.insert(
        "temporal_proof_digest".to_owned(),
        snap.temporal_proof_digest
            .as_ref()
            .map(|d| d.as_str().to_owned())
            .unwrap_or_default(),
    );
    facets.insert(
        "invalidation_digest".to_owned(),
        snap.invalidation_digest
            .as_ref()
            .map(|d| d.as_str().to_owned())
            .unwrap_or_default(),
    );
    facets.insert(
        "rejection_reasons_json".to_owned(),
        serde_json::to_string(&snap.rejection_reasons).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fenced_actors_json".to_owned(),
        serde_json::to_string(&fenced).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "blocked_tools_json".to_owned(),
        serde_json::to_string(&blocked).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "retracted_conclusions_json".to_owned(),
        serde_json::to_string(&retracted).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "cedar_policies_json".to_owned(),
        serde_json::to_string(&cedar).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fact_delegations_json".to_owned(),
        serde_json::to_string(&fact_delegations).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fact_revoked_actors_json".to_owned(),
        serde_json::to_string(&fact_revoked).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fact_context_flows_json".to_owned(),
        serde_json::to_string(&fact_flows).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fact_declassified_entries_json".to_owned(),
        serde_json::to_string(&fact_declassified).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fact_retracted_subjects_json".to_owned(),
        serde_json::to_string(&fact_retracted).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fact_derivations_json".to_owned(),
        serde_json::to_string(&fact_derivations).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fact_taint_edges_json".to_owned(),
        serde_json::to_string(&fact_taint_edges).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fact_taint_sources_json".to_owned(),
        serde_json::to_string(&fact_taint_sources).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fact_taint_sinks_json".to_owned(),
        serde_json::to_string(&fact_taint_sinks).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "fact_taint_sanitizers_json".to_owned(),
        serde_json::to_string(&fact_taint_sanitizers).unwrap_or_else(|_| "[]".to_owned()),
    );
    facets.insert(
        "last_cedar_probe_json".to_owned(),
        match last_probe {
            Some(p) => serde_json::to_string(p)
                .unwrap_or_else(|e| format!("{{\"serialization_error\":{e:?}}}")),
            None => String::new(),
        },
    );
    facets.insert("last_event_note".to_owned(), note.to_owned());
    facets
}

