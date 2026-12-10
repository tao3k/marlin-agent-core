// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Core `GovernanceAdmissionGate` state, scope registry, E-Stop, lease, and proof sync.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use crate::execution_breaker::{
    BreakerActor, BreakerRejectionReason, BreakerTripReason, ExecutionBreakerRearmReceipt,
    ExecutionCircuitBreaker, ToolExecutionLease,
};
use crate::governance_cedar::{CompiledCedarPolicy, compile_cedar_policy};
use crate::{DerivationId, GovernedSubjectName};

use super::types::{
    GOVERNANCE_ADMISSION_SCHEMA_VERSION, GovernanceAdmissionError, GovernanceGateSnapshot,
    GovernanceProofDigest, GovernanceProofEnvelope, GovernanceProofEpoch,
    GovernanceProofSyncReceipt, MAX_ACTIVE_DERIVATIONS, SynthesizedCedarPolicy,
};

#[derive(Debug)]
pub(super) struct GateInner {
    pub(super) min_revocation_epoch: GovernanceProofEpoch,
    pub(super) policy_revision: u64,
    pub(super) last_admitted: bool,
    pub(super) assessment_digest: Option<GovernanceProofDigest>,
    pub(super) taint_proof_digest: Option<GovernanceProofDigest>,
    pub(super) fixpoint_proof_digest: Option<GovernanceProofDigest>,
    pub(super) temporal_proof_digest: Option<GovernanceProofDigest>,
    pub(super) invalidation_digest: Option<GovernanceProofDigest>,
    pub(super) rejection_reasons: Vec<String>,
    pub(super) active_derivations: BTreeMap<DerivationId, ToolExecutionLease>,
    pub(super) retracted_derivations: BTreeSet<DerivationId>,
    pub(super) fenced_actors: BTreeSet<GovernedSubjectName>,
    pub(super) blocked_tools: BTreeSet<GovernedSubjectName>,
    pub(super) cedar_policies: Vec<SynthesizedCedarPolicy>,
    pub(super) compiled_cedar_policies: Vec<CompiledCedarPolicy>,
    pub(super) resource_scopes: BTreeMap<GovernedSubjectName, String>,
}

/// Authoritative Rust admission gate synchronizing Scheme Governance Authority
/// proofs (`POO × ASCENT × Bi-Temporal Truth Maintenance × Cedar`) directly into
/// `ExecutionCircuitBreaker` and live causal derivation leases.
#[derive(Clone, Debug)]
pub struct GovernanceAdmissionGate {
    pub(super) breaker: Arc<ExecutionCircuitBreaker>,
    pub(super) inner: Arc<Mutex<GateInner>>,
}

impl GovernanceAdmissionGate {
    pub fn new(breaker: Arc<ExecutionCircuitBreaker>) -> Self {
        Self {
            breaker,
            inner: Arc::new(Mutex::new(GateInner {
                min_revocation_epoch: GovernanceProofEpoch::INITIAL,
                policy_revision: 0,
                last_admitted: true,
                assessment_digest: None,
                taint_proof_digest: None,
                fixpoint_proof_digest: None,
                temporal_proof_digest: None,
                invalidation_digest: None,
                rejection_reasons: Vec::new(),
                active_derivations: BTreeMap::new(),
                retracted_derivations: BTreeSet::new(),
                fenced_actors: BTreeSet::new(),
                blocked_tools: BTreeSet::new(),
                cedar_policies: Vec::new(),
                compiled_cedar_policies: Vec::new(),
                resource_scopes: BTreeMap::new(),
            })),
        }
    }

    /// Registers one resource's 5-scope classification (e.g. `"external"`, `"private"`)
    /// so `authorize_side_effect_on_resource` automatically attaches `Marlin::Scope::"<scope>"`
    /// during compiled Cedar evaluation.
    pub fn set_resource_scope(
        &self,
        resource: GovernedSubjectName,
        scope: impl Into<String>,
    ) -> Result<(), GovernanceAdmissionError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
        let scope_str = scope.into();
        if !scope_str.trim().is_empty() {
            guard.resource_scopes.insert(resource, scope_str);
        }
        Ok(())
    }

    /// Atomically replaces the gate's live resource-to-scope map (e.g. synced from `MGF1` v2).
    pub fn replace_resource_scopes(
        &self,
        scopes: BTreeMap<GovernedSubjectName, String>,
    ) -> Result<(), GovernanceAdmissionError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
        guard.resource_scopes = scopes;
        Ok(())
    }

    pub fn execution_breaker(&self) -> Arc<ExecutionCircuitBreaker> {
        Arc::clone(&self.breaker)
    }

    pub fn min_revocation_epoch(&self) -> Result<GovernanceProofEpoch, GovernanceAdmissionError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
        Ok(guard.min_revocation_epoch)
    }

    /// Returns the next monotonic revocation epoch strictly greater than the current floor.
    pub fn next_revocation_epoch(&self) -> Result<u64, GovernanceAdmissionError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
        Ok(guard.min_revocation_epoch.get().saturating_add(1))
    }

    /// Captures an immutable snapshot of the combined Rust breaker and Scheme proof state.
    pub fn snapshot(&self) -> Result<GovernanceGateSnapshot, GovernanceAdmissionError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
        let breaker = self.breaker.snapshot()?;
        Ok(GovernanceGateSnapshot {
            admitted: guard.last_admitted && !breaker.tripped,
            revocation_epoch: guard.min_revocation_epoch,
            policy_revision: guard.policy_revision,
            breaker,
            assessment_digest: guard.assessment_digest.clone(),
            taint_proof_digest: guard.taint_proof_digest.clone(),
            fixpoint_proof_digest: guard.fixpoint_proof_digest.clone(),
            temporal_proof_digest: guard.temporal_proof_digest.clone(),
            invalidation_digest: guard.invalidation_digest.clone(),
            rejection_reasons: guard.rejection_reasons.clone(),
            fenced_actors: guard.fenced_actors.iter().cloned().collect(),
            blocked_tools: guard.blocked_tools.iter().cloned().collect(),
            retracted_conclusions: guard.retracted_derivations.iter().cloned().collect(),
            cedar_policies: guard.cedar_policies.clone(),
        })
    }

    /// Trips the underlying `ExecutionCircuitBreaker` fail-closed on behalf of a human
    /// operator E-Stop action and records the reason on the gate snapshot.
    pub fn trip_operator_estop(
        &self,
        actor: &str,
        reason: &str,
    ) -> Result<GovernanceGateSnapshot, GovernanceAdmissionError> {
        let actor_clean = actor.trim();
        let actor_label = if actor_clean.is_empty() {
            "operator"
        } else {
            actor_clean
        };
        let reason_clean = reason.trim();
        let reason_label = if reason_clean.is_empty() {
            "operator-emergency-stop"
        } else {
            reason_clean
        };
        let formatted = format!("operator-estop:{actor_label}:{reason_label}");
        let trip_reason = BreakerTripReason::new(formatted.clone())?;
        self.breaker.trip(trip_reason)?;
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
            guard.last_admitted = false;
            guard.rejection_reasons.insert(0, formatted);
            if guard.rejection_reasons.len() > 16 {
                guard.rejection_reasons.truncate(16);
            }
        }
        self.snapshot()
    }

    /// Re-arms a tripped `ExecutionCircuitBreaker` strictly for a verified human operator
    /// (enforcing human-only re-arm), advances the proof revocation floor monotonically,
    /// clears transient trip rejections, and preserves ASCENT/Cedar per-actor fences until
    /// superseded by a fresh Scheme governance proof.
    pub fn rearm_by_verified_human(
        &self,
        actor: BreakerActor,
    ) -> Result<(ExecutionBreakerRearmReceipt, GovernanceGateSnapshot), GovernanceAdmissionError>
    {
        let receipt = self.breaker.rearm(&actor)?;
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
            let next_epoch =
                GovernanceProofEpoch::new(guard.min_revocation_epoch.get().saturating_add(1))?;
            guard.min_revocation_epoch = next_epoch;
            guard.last_admitted = true;
            guard.rejection_reasons.clear();
            // SM29: Permanently preserve Bi-Temporal Truth Maintenance `retracted_derivations`
            // across human re-arm so invalidated causal derivations can never be resurrected.
        }
        Ok((receipt, self.snapshot()?))
    }

    /// Registers a live in-flight `ToolExecutionLease` tagged with its causal `DerivationId`
    /// so Bi-Temporal Truth Maintenance retraction can surgically revoke it.
    pub fn register_derived_lease(
        &self,
        derivation_id: DerivationId,
        lease: ToolExecutionLease,
    ) -> Result<(), GovernanceAdmissionError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
        let breaker_snap = self.breaker.snapshot()?;
        if breaker_snap.tripped {
            return Err(BreakerRejectionReason::BreakerTripped {
                trip_epoch: breaker_snap.trip_epoch,
                reason: breaker_snap.last_trip_reason,
            }
            .into());
        }
        if lease.trip_epoch != breaker_snap.trip_epoch {
            return Err(BreakerRejectionReason::StaleLeaseEpoch {
                lease_epoch: lease.trip_epoch,
                current_epoch: breaker_snap.trip_epoch,
            }
            .into());
        }
        if guard.retracted_derivations.contains(&derivation_id) {
            return Err(GovernanceAdmissionError::DerivationRetractedDenied(
                derivation_id,
            ));
        }
        if guard.active_derivations.contains_key(&derivation_id) {
            return Err(GovernanceAdmissionError::DerivationAlreadyRegistered(
                derivation_id,
            ));
        }
        if guard.active_derivations.len() >= MAX_ACTIVE_DERIVATIONS {
            guard
                .active_derivations
                .retain(|_, l| l.trip_epoch == breaker_snap.trip_epoch);
            if guard.active_derivations.len() >= MAX_ACTIVE_DERIVATIONS {
                return Err(BreakerRejectionReason::BudgetExhausted {
                    used: guard.active_derivations.len() as u32,
                    limit: MAX_ACTIVE_DERIVATIONS as u32,
                }
                .into());
            }
        }
        guard.active_derivations.insert(derivation_id, lease);
        Ok(())
    }

    fn validate_envelope_monotonicity(
        &self,
        guard: &GateInner,
        envelope: &GovernanceProofEnvelope,
    ) -> Result<(), GovernanceAdmissionError> {
        if envelope.revocation_epoch < guard.min_revocation_epoch {
            return Err(GovernanceAdmissionError::StaleProofEpoch {
                supplied: envelope.revocation_epoch,
                current_floor: guard.min_revocation_epoch,
            });
        }
        if envelope.revocation_epoch == guard.min_revocation_epoch
            && envelope.policy_revision < guard.policy_revision
        {
            return Err(GovernanceAdmissionError::ProofEnvelopeRejected(vec![
                format!(
                    "stale-policy-revision:{}<{}",
                    envelope.policy_revision, guard.policy_revision
                ),
            ]));
        }
        if envelope.revocation_epoch == guard.min_revocation_epoch
            && !guard.last_admitted
            && envelope.admitted
            && self.breaker.snapshot()?.tripped
        {
            return Err(GovernanceAdmissionError::ProofEnvelopeRejected(vec![
                "same-epoch-undeny-while-tripped".to_owned(),
            ]));
        }
        Ok(())
    }

    fn apply_synced_envelope(
        &self,
        guard: &mut GateInner,
        envelope: &GovernanceProofEnvelope,
        compiled_cedar: Vec<CompiledCedarPolicy>,
    ) -> Vec<DerivationId> {
        guard.min_revocation_epoch = envelope.revocation_epoch;
        guard.policy_revision = envelope.policy_revision;
        guard.last_admitted = envelope.admitted;
        guard.assessment_digest = Some(envelope.assessment_digest.clone());
        guard.taint_proof_digest = Some(envelope.taint_proof_digest.clone());
        guard.fixpoint_proof_digest = Some(envelope.fixpoint_proof_digest.clone());
        guard.temporal_proof_digest = Some(envelope.temporal_proof_digest.clone());
        guard.invalidation_digest = Some(envelope.invalidation_digest.clone());
        guard.rejection_reasons = envelope.rejection_reasons.clone();
        guard.fenced_actors = envelope.fenced_actors.iter().cloned().collect();
        guard.blocked_tools = envelope.blocked_tools.iter().cloned().collect();
        guard.cedar_policies = envelope.cedar_policies.clone();
        guard.compiled_cedar_policies = compiled_cedar;

        envelope
            .retracted_conclusions
            .iter()
            .filter_map(|deriv_id| {
                guard.retracted_derivations.insert(deriv_id.clone());
                let lease = guard.active_derivations.remove(deriv_id)?;
                let _ = self.breaker.cancel_stale_lease(&lease.lease_id);
                Some(deriv_id.clone())
            })
            .collect()
    }

    fn maybe_auto_trip_on_sync(
        &self,
        envelope: &GovernanceProofEnvelope,
        invalidated_active: &[DerivationId],
    ) -> Result<bool, GovernanceAdmissionError> {
        if envelope.admitted && invalidated_active.is_empty() {
            return Ok(false);
        }
        let reason_text = if !invalidated_active.is_empty() {
            format!(
                "causal-retraction:{}",
                invalidated_active
                    .iter()
                    .map(DerivationId::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            )
        } else if !envelope.rejection_reasons.is_empty() {
            format!("governance-denied:{}", envelope.rejection_reasons.join(","))
        } else {
            "governance-proof-not-admitted".to_owned()
        };
        let reason = BreakerTripReason::new(reason_text)?;
        self.breaker.trip(reason)?;
        Ok(true)
    }

    /// Synchronizes a proof envelope produced by Scheme's Governance Authority engine.
    ///
    /// Fail-closed invariants:
    /// 1. Rejects unsupported schema versions and stale `revocation_epoch` replays.
    /// 2. Immediately fences every active derivation listed in `retracted_conclusions`
    ///    (exact Bi-Temporal Truth Maintenance reverse-dependency blast radius).
    /// 3. Automatically trips `ExecutionCircuitBreaker` if `!envelope.admitted` OR if any
    ///    in-flight active derivation was invalidated by a causal retraction.
    /// 4. Installs ASCENT-derived `fenced_actors`, `blocked_tools`, and synthesized Cedar policies.
    pub fn synchronize_proof_envelope(
        &self,
        envelope: &GovernanceProofEnvelope,
    ) -> Result<GovernanceProofSyncReceipt, GovernanceAdmissionError> {
        if envelope.schema_version != GOVERNANCE_ADMISSION_SCHEMA_VERSION {
            return Err(GovernanceAdmissionError::UnsupportedSchemaVersion(
                envelope.schema_version,
            ));
        }

        // Compile every Scheme-synthesized Cedar policy BEFORE mutating live gate state
        // so malformed policy syntax fails closed atomically.
        let compiled_cedar: Vec<_> = envelope
            .cedar_policies
            .iter()
            .map(compile_cedar_policy)
            .collect::<Result<_, _>>()?;

        let mut guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
        self.validate_envelope_monotonicity(&guard, envelope)?;
        let invalidated_active = self.apply_synced_envelope(&mut guard, envelope, compiled_cedar);
        let auto_tripped = self.maybe_auto_trip_on_sync(envelope, &invalidated_active)?;

        Ok(GovernanceProofSyncReceipt {
            admitted: envelope.admitted,
            revocation_epoch: envelope.revocation_epoch,
            invalidated_active_derivations: invalidated_active,
            breaker_auto_tripped: auto_tripped,
            fenced_actor_count: guard.fenced_actors.len(),
            blocked_tool_count: guard.blocked_tools.len(),
            synthesized_cedar_count: guard.cedar_policies.len(),
        })
    }
}
