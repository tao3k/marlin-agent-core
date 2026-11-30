// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unified `BackendSecurityGovernanceCoordinator` composing all four ledgers with E-Stop.

use std::sync::{Arc, Mutex};

use crate::execution_breaker::{
    BreakerActor, BreakerActorId, BreakerTripReason, ExecutionBreakerCommitReceipt,
    ExecutionBreakerRearmReceipt, ExecutionCircuitBreaker, ToolIfcContext,
};

use super::chatroom_sod::{
    ChatroomIngressGovernor, ChatroomIngressReceipt, DualControlSodLedger, ExternalIngressRequest,
};
use super::delegated_authz::{DelegatedAgentAuthzLedger, DelegatedAgentTicket};
use super::multi_tenant::{MultiTenantIsolationFence, TenantExecutionTicket};
use super::types::{GovernancePlaneRejection, GovernancePrincipal, GovernanceTenantId};

#[derive(Debug)]
struct CoordinatorState {
    delegation: DelegatedAgentAuthzLedger,
    tenants: MultiTenantIsolationFence,
    chatroom: ChatroomIngressGovernor,
    sod: DualControlSodLedger,
}

/// Thread-safe backend security coordinator uniting OBO delegation, multi-tenant isolation,
/// multi-party chatroom ingress governance, dual-control SoD, and the live `ExecutionCircuitBreaker`.
#[derive(Clone, Debug)]
pub struct BackendSecurityGovernanceCoordinator {
    breaker: Arc<ExecutionCircuitBreaker>,
    state: Arc<Mutex<CoordinatorState>>,
}

/// Typed request bundling tenant, delegation, tool, and IFC checks for a governed side effect.
#[derive(Clone, Debug)]
pub struct GovernedSideEffectRequest<'a> {
    pub tenant_ticket: &'a TenantExecutionTicket,
    pub target_tenant: &'a GovernanceTenantId,
    pub delegation_ticket: Option<&'a DelegatedAgentTicket>,
    pub tool_label: String,
    pub ifc: &'a ToolIfcContext,
}

impl BackendSecurityGovernanceCoordinator {
    pub fn new(
        breaker: Arc<ExecutionCircuitBreaker>,
        delegation: DelegatedAgentAuthzLedger,
        tenants: MultiTenantIsolationFence,
        chatroom: ChatroomIngressGovernor,
    ) -> Self {
        Self {
            breaker,
            state: Arc::new(Mutex::new(CoordinatorState {
                delegation,
                tenants,
                chatroom,
                sod: DualControlSodLedger::new(),
            })),
        }
    }

    pub fn execution_breaker(&self) -> Arc<ExecutionCircuitBreaker> {
        Arc::clone(&self.breaker)
    }

    /// Ingests an external chatroom event; if a forged/unverified external ingress attempts
    /// to claim a gate receipt, automatically trips the backend `ExecutionCircuitBreaker` fail-closed.
    pub fn ingest_chatroom_event(
        &self,
        request: &ExternalIngressRequest,
    ) -> Result<ChatroomIngressReceipt, GovernancePlaneRejection> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| GovernancePlaneRejection::LockPoisoned)?;
        match guard.chatroom.ingest_external(request) {
            Ok(receipt) => Ok(receipt),
            Err(err @ GovernancePlaneRejection::ForgedExternalIngressDenied) => {
                let reason = BreakerTripReason::new("auto-trip:forged-external-chatroom-ingress")?;
                let _ = self.breaker.trip(reason);
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    /// Re-arms a tripped backend `ExecutionCircuitBreaker` ONLY after passing BOTH
    /// verified human RFC 9470 step-up authentication AND verified-human breaker check.
    pub fn rearm_breaker_with_step_up(
        &self,
        actor: &GovernancePrincipal,
    ) -> Result<ExecutionBreakerRearmReceipt, GovernancePlaneRejection> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| GovernancePlaneRejection::LockPoisoned)?;
        // Enforce RFC 9470 step-up + non-agent actor provenance first.
        let _priv_receipt = guard.delegation.execute_privileged_human(actor)?;
        let breaker_actor =
            BreakerActor::VerifiedHuman(BreakerActorId::new(actor.actor_id().as_str())?);
        Ok(self.breaker.rearm(&breaker_actor)?)
    }

    /// Executes dual-control SoD verification + RFC 9470 step-up + multi-tenant fence +
    /// OBO delegation + chatroom taint gate + `ExecutionCircuitBreaker` before allowing
    /// a high-impact backend side effect.
    pub fn authorize_governed_side_effect(
        &self,
        request: GovernedSideEffectRequest<'_>,
    ) -> Result<ExecutionBreakerCommitReceipt, GovernancePlaneRejection> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| GovernancePlaneRejection::LockPoisoned)?;
        guard
            .tenants
            .enforce_ticket(request.tenant_ticket, request.target_tenant)?;
        if let Some(ticket) = request.delegation_ticket {
            guard.delegation.execute_delegated(ticket)?;
        }
        guard.chatroom.authorize_tool_execution()?;
        Ok(self
            .breaker
            .authorize_side_effect(request.tool_label, request.ifc)?)
    }

    pub fn with_ledgers<T>(
        &self,
        f: impl FnOnce(
            &mut DelegatedAgentAuthzLedger,
            &mut MultiTenantIsolationFence,
            &mut ChatroomIngressGovernor,
            &mut DualControlSodLedger,
        ) -> Result<T, GovernancePlaneRejection>,
    ) -> Result<T, GovernancePlaneRejection> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| GovernancePlaneRejection::LockPoisoned)?;
        let state = &mut *guard;
        f(
            &mut state.delegation,
            &mut state.tenants,
            &mut state.chatroom,
            &mut state.sod,
        )
    }
}
