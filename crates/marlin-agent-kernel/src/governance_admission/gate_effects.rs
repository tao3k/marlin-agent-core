// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Side-effect admission, Cedar evaluation, and durable checkpoint export/restore methods.

use crate::execution_breaker::{BreakerTripReason, ExecutionBreakerCommitReceipt, ToolIfcContext};
use crate::governance_cedar::{
    CedarEvaluationDecision, CedarEvaluationRequest, CedarIfcClassification,
    CedarSideEffectRequest, CompiledCedarPolicy, compile_cedar_policy,
    evaluate_compiled_cedar_policies,
};
use crate::{DerivationId, GovernedSubjectName};

use super::checkpoint::GovernanceDurableCheckpoint;
use super::gate::{GateInner, GovernanceAdmissionGate};
use super::types::{
    GOVERNANCE_DURABLE_CHECKPOINT_VERSION, GovernanceAdmissionError, GovernanceGateSnapshot,
};

/// Typed request to commit a causally derived side effect against a named resource.
#[derive(Clone, Copy, Debug)]
pub struct DerivedEffectCommitRequest<'a> {
    pub derivation_id: &'a DerivationId,
    pub actor: &'a GovernedSubjectName,
    pub tool: &'a GovernedSubjectName,
    pub resource: &'a GovernedSubjectName,
    pub ifc: &'a ToolIfcContext,
}

/// Typed request to authorize an atomic side effect against a named resource.
#[derive(Clone, Copy, Debug)]
pub struct ResourceSideEffectRequest<'a> {
    pub derivation_id: Option<&'a DerivationId>,
    pub actor: &'a GovernedSubjectName,
    pub tool: &'a GovernedSubjectName,
    pub resource: &'a GovernedSubjectName,
    pub ifc: &'a ToolIfcContext,
}

fn classify_tool_ifc(ifc: &ToolIfcContext) -> CedarIfcClassification {
    match (
        ifc.tool_controlled_by_tainted_data,
        ifc.declassification_approved,
    ) {
        (false, false) => CedarIfcClassification::Clean,
        (false, true) => CedarIfcClassification::CleanDeclassified,
        (true, false) => CedarIfcClassification::Tainted,
        (true, true) => CedarIfcClassification::TaintedDeclassified,
    }
}

impl GovernanceAdmissionGate {
    /// Commits a causally derived side effect ONLY IF:
    /// 1. The derivation has NOT been invalidated by Bi-Temporal Truth Maintenance;
    /// 2. The actor is NOT transitively fenced by ASCENT delegation closure;
    /// 3. The tool is NOT blocked by ASCENT breaker fixpoint;
    /// 4. No synthesized Cedar `forbid` policy denies the actor or tool;
    /// 5. The authoritative `ExecutionCircuitBreaker` is armed, epoch-current, within budget,
    ///    and CaMeL IFC clean/declassified.
    pub fn commit_derived_effect(
        &self,
        derivation_id: &DerivationId,
        actor: &GovernedSubjectName,
        tool: &GovernedSubjectName,
        ifc: &ToolIfcContext,
    ) -> Result<ExecutionBreakerCommitReceipt, GovernanceAdmissionError> {
        let default_resource = GovernedSubjectName::new("workspace")?;
        self.commit_derived_effect_on_resource(DerivedEffectCommitRequest {
            derivation_id,
            actor,
            tool,
            resource: &default_resource,
            ifc,
        })
    }

    /// Resource-aware variant of `commit_derived_effect` enforcing compiled Cedar
    /// resource-scoped and `Marlin::Scope::"..."` `unless`-clause policies.
    pub fn commit_derived_effect_on_resource(
        &self,
        request: DerivedEffectCommitRequest<'_>,
    ) -> Result<ExecutionBreakerCommitReceipt, GovernanceAdmissionError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;

        if guard.retracted_derivations.contains(request.derivation_id) {
            return Err(GovernanceAdmissionError::DerivationRetractedDenied(
                request.derivation_id.clone(),
            ));
        }

        if guard.fenced_actors.contains(request.actor) {
            return Err(GovernanceAdmissionError::AscentFencedActorDenied(
                request.actor.clone(),
            ));
        }

        if guard.blocked_tools.contains(request.tool) {
            return Err(GovernanceAdmissionError::AscentBlockedToolDenied(
                request.tool.clone(),
            ));
        }

        // Evaluate compiled Scheme-synthesized Cedar policies under strict forbid-overrides-permit.
        let mut cedar_req = CedarEvaluationRequest::for_side_effect(CedarSideEffectRequest {
            actor: request.actor,
            tool: request.tool,
            resource: request.resource,
            ifc: classify_tool_ifc(request.ifc),
        });
        if let Some(scope) = guard.resource_scopes.get(request.resource) {
            cedar_req = cedar_req.with_resource_scope(scope.clone());
        }
        if let CedarEvaluationDecision::Deny { matching_forbids } =
            evaluate_compiled_cedar_policies(&guard.compiled_cedar_policies, &cedar_req)
        {
            return Err(GovernanceAdmissionError::CedarForbidDenied {
                policy_id: matching_forbids[0].clone(),
                subject: request.resource.clone(),
            });
        }

        let Some(lease) = guard.active_derivations.get(request.derivation_id).cloned() else {
            return Err(GovernanceAdmissionError::DerivationNotRegistered(
                request.derivation_id.clone(),
            ));
        };

        let receipt = self.breaker.commit_effect_with_ifc(&lease, request.ifc)?;
        guard.active_derivations.remove(request.derivation_id);
        Ok(receipt)
    }

    /// Evaluates an explicit structured Cedar authorization request against the currently
    /// synchronized compiled Cedar policies using true `forbid`-overrides-`permit` semantics.
    pub fn evaluate_cedar_request(
        &self,
        req: &CedarEvaluationRequest,
    ) -> Result<CedarEvaluationDecision, GovernanceAdmissionError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
        Ok(evaluate_compiled_cedar_policies(
            &guard.compiled_cedar_policies,
            req,
        ))
    }

    /// Authorizes an atomic side effect directly from `LoopProgramRuntimeSideEffectExecutor`:
    /// enforces Bi-Temporal Truth Maintenance retraction, ASCENT transitive fencing,
    /// ASCENT breaker-blocked tools, compiled Scheme-synthesized Cedar `forbid` policies,
    /// and the authoritative `ExecutionCircuitBreaker` + CaMeL IFC context in one call.
    pub fn authorize_side_effect(
        &self,
        derivation_id: Option<&DerivationId>,
        actor: &GovernedSubjectName,
        tool: &GovernedSubjectName,
        ifc: &ToolIfcContext,
    ) -> Result<ExecutionBreakerCommitReceipt, GovernanceAdmissionError> {
        let default_resource = GovernedSubjectName::new("workspace")?;
        self.authorize_side_effect_on_resource(ResourceSideEffectRequest {
            derivation_id,
            actor,
            tool,
            resource: &default_resource,
            ifc,
        })
    }

    /// Resource-aware variant of `authorize_side_effect` enforcing compiled Cedar resource-scoped
    /// `forbid` policies (such as ASCENT 5-scope exfiltration rules on `Marlin::Resource::"<target>"`).
    pub fn authorize_side_effect_on_resource(
        &self,
        request: ResourceSideEffectRequest<'_>,
    ) -> Result<ExecutionBreakerCommitReceipt, GovernanceAdmissionError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;

        if let Some(did) = request.derivation_id
            && guard.retracted_derivations.contains(did)
        {
            return Err(GovernanceAdmissionError::DerivationRetractedDenied(
                did.clone(),
            ));
        }

        if guard.fenced_actors.contains(request.actor) {
            return Err(GovernanceAdmissionError::AscentFencedActorDenied(
                request.actor.clone(),
            ));
        }

        if guard.blocked_tools.contains(request.tool) {
            return Err(GovernanceAdmissionError::AscentBlockedToolDenied(
                request.tool.clone(),
            ));
        }

        let mut cedar_req = CedarEvaluationRequest::for_side_effect(CedarSideEffectRequest {
            actor: request.actor,
            tool: request.tool,
            resource: request.resource,
            ifc: classify_tool_ifc(request.ifc),
        });
        if let Some(scope) = guard.resource_scopes.get(request.resource) {
            cedar_req = cedar_req.with_resource_scope(scope.clone());
        }
        if let CedarEvaluationDecision::Deny { matching_forbids } =
            evaluate_compiled_cedar_policies(&guard.compiled_cedar_policies, &cedar_req)
        {
            return Err(GovernanceAdmissionError::CedarForbidDenied {
                policy_id: matching_forbids[0].clone(),
                subject: request.resource.clone(),
            });
        }
        drop(guard);

        Ok(self
            .breaker
            .authorize_side_effect(request.tool.as_str(), request.ifc)?)
    }

    pub fn is_derivation_retracted(&self, derivation_id: &DerivationId) -> bool {
        self.inner
            .lock()
            .map(|g| g.retracted_derivations.contains(derivation_id))
            .unwrap_or(true)
    }

    pub fn is_actor_fenced(&self, actor: &GovernedSubjectName) -> bool {
        self.inner
            .lock()
            .map(|g| g.fenced_actors.contains(actor))
            .unwrap_or(true)
    }

    /// Captures a complete, self-contained durable checkpoint of both the Rust
    /// `ExecutionCircuitBreaker` and Scheme Governance Authority gate state.
    pub fn export_durable_checkpoint(
        &self,
    ) -> Result<GovernanceDurableCheckpoint, GovernanceAdmissionError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
        let breaker = self.breaker.snapshot()?;
        Ok(GovernanceDurableCheckpoint {
            schema_version: GOVERNANCE_DURABLE_CHECKPOINT_VERSION,
            last_admitted: guard.last_admitted,
            min_revocation_epoch: guard.min_revocation_epoch,
            policy_revision: guard.policy_revision,
            breaker_tripped: breaker.tripped,
            breaker_trip_epoch: breaker.trip_epoch,
            breaker_budget_used: breaker.budget_used,
            breaker_last_trip_reason: breaker.last_trip_reason,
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
            resource_scopes: guard.resource_scopes.clone(),
        })
    }

    /// Exports the durable checkpoint as canonical length-prefixed `MGV1` bytes
    /// protected by a trailing 32-byte FIPS 180-4 SHA-256 integrity digest.
    pub fn export_durable_checkpoint_bytes(&self) -> Result<Vec<u8>, GovernanceAdmissionError> {
        Ok(self.export_durable_checkpoint()?.to_canonical_bytes())
    }

    fn decode_and_compile_checkpoint(
        &self,
        bytes: &[u8],
    ) -> Result<(GovernanceDurableCheckpoint, Vec<CompiledCedarPolicy>), GovernanceAdmissionError>
    {
        let cp = match GovernanceDurableCheckpoint::from_canonical_bytes(bytes) {
            Ok(cp) => cp,
            Err(err) => {
                let _ = self.trip_corrupt_checkpoint_fail_closed(&err.to_string());
                return Err(err);
            }
        };
        let compiled_cedar = match cp
            .cedar_policies
            .iter()
            .map(compile_cedar_policy)
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(compiled) => compiled,
            Err(err) => {
                let detail = err.to_string();
                let _ = self.trip_corrupt_checkpoint_fail_closed(&detail);
                return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(detail));
            }
        };
        Ok((cp, compiled_cedar))
    }

    fn apply_restored_checkpoint(
        &self,
        guard: &mut GateInner,
        cp: GovernanceDurableCheckpoint,
        compiled_cedar: Vec<CompiledCedarPolicy>,
    ) -> Result<(), GovernanceAdmissionError> {
        if cp.min_revocation_epoch < guard.min_revocation_epoch {
            return Err(GovernanceAdmissionError::StaleProofEpoch {
                supplied: cp.min_revocation_epoch,
                current_floor: guard.min_revocation_epoch,
            });
        }
        if cp.min_revocation_epoch == guard.min_revocation_epoch
            && cp.policy_revision < guard.policy_revision
        {
            return Err(GovernanceAdmissionError::ProofEnvelopeRejected(vec![
                format!(
                    "stale-checkpoint-policy-revision:{}<{}",
                    cp.policy_revision, guard.policy_revision
                ),
            ]));
        }

        // Hold `self.inner` across `self.breaker.restore_durable_state` (canonical lock order
        // `inner -> breaker`) so no concurrent trip/sync can race through a lock gap.
        self.breaker.restore_durable_state(
            cp.breaker_tripped,
            cp.breaker_trip_epoch,
            cp.breaker_budget_used,
            cp.breaker_last_trip_reason.clone(),
        )?;

        let same_proof_epoch = cp.min_revocation_epoch == guard.min_revocation_epoch;
        guard.active_derivations.clear();
        guard.min_revocation_epoch = cp.min_revocation_epoch;
        guard.policy_revision = cp.policy_revision;
        guard.last_admitted = cp.last_admitted;
        guard.assessment_digest = cp.assessment_digest;
        guard.taint_proof_digest = cp.taint_proof_digest;
        guard.fixpoint_proof_digest = cp.fixpoint_proof_digest;
        guard.temporal_proof_digest = cp.temporal_proof_digest;
        guard.invalidation_digest = cp.invalidation_digest;
        guard.rejection_reasons = cp.rejection_reasons;
        guard.fenced_actors = cp.fenced_actors.into_iter().collect();
        guard.blocked_tools = cp.blocked_tools.into_iter().collect();
        if same_proof_epoch {
            guard.retracted_derivations.extend(cp.retracted_conclusions);
        } else {
            guard.retracted_derivations = cp.retracted_conclusions.into_iter().collect();
        }
        guard.cedar_policies = cp.cedar_policies;
        guard.compiled_cedar_policies = compiled_cedar;
        guard.resource_scopes = cp.resource_scopes;
        Ok(())
    }

    /// Restores durable persisted governance state across an OS process restart.
    ///
    /// Anti-Restart-Reset & Tamper Fail-Closed invariants:
    /// 1. If `bytes` fail magic/version/SHA-256 integrity or schema validation, the
    ///    underlying `ExecutionCircuitBreaker` is AUTOMATICALLY TRIPPED fail-closed
    ///    (`corrupt-durable-governance-checkpoint`) so WAL tampering can NEVER fail open.
    /// 2. Rejects any checkpoint whose `min_revocation_epoch` or `breaker_trip_epoch`
    ///    would regress below the live gate's monotonic floor.
    /// 3. Preserves persisted `breaker_tripped`, monotonic epochs, ASCENT `fenced_actors`,
    ///    `blocked_tools`, Bi-Temporal TM `retracted_conclusions`, and synthesized Cedar rules.
    pub fn restore_durable_checkpoint_bytes(
        &self,
        bytes: &[u8],
    ) -> Result<GovernanceGateSnapshot, GovernanceAdmissionError> {
        let (cp, compiled_cedar) = self.decode_and_compile_checkpoint(bytes)?;
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
            self.apply_restored_checkpoint(&mut guard, cp, compiled_cedar)?;
        }
        self.snapshot()
    }

    /// Trips the admission gate fail-closed when a companion durable artifact
    /// (e.g. an `MGF1` runtime fact-graph checkpoint in Turso CAS) fails integrity verification.
    pub fn trip_corrupt_durable_state(
        &self,
        detail: &str,
    ) -> Result<GovernanceGateSnapshot, GovernanceAdmissionError> {
        self.trip_corrupt_checkpoint_fail_closed(detail)?;
        self.snapshot()
    }

    fn trip_corrupt_checkpoint_fail_closed(
        &self,
        detail: &str,
    ) -> Result<(), GovernanceAdmissionError> {
        let reason_str = format!("corrupt-durable-governance-checkpoint:{detail}");
        let truncated: String = reason_str.chars().take(240).collect();
        let trip_reason = BreakerTripReason::new(truncated.clone())?;
        self.breaker.trip(trip_reason)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| GovernanceAdmissionError::LockPoisoned)?;
        guard.last_admitted = false;
        guard
            .rejection_reasons
            .insert(0, "corrupt-durable-governance-checkpoint".to_owned());
        if guard.rejection_reasons.len() > 16 {
            guard.rejection_reasons.truncate(16);
        }
        Ok(())
    }
}
