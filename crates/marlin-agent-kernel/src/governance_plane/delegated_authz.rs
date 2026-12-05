// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! RFC 8693 OBO scope attenuation, revocation fencing, and RFC 9470 step-up ledger.

use std::collections::BTreeMap;

use super::types::{
    AuthorityEpoch, DelegationScopeLevel, DelegationTicketId, GovernanceActorId,
    GovernancePlaneRejection, GovernancePrincipal,
};

/// Attenuated RFC 8693 OBO delegation ticket issued to an autonomous agent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DelegatedAgentTicket {
    pub ticket_id: DelegationTicketId,
    pub agent_id: GovernanceActorId,
    pub acting_for: GovernanceActorId,
    pub auth_epoch: AuthorityEpoch,
    pub scope_level: DelegationScopeLevel,
}

/// Receipt emitted when a [`DelegatedAgentTicket`] authorizes an execution step.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DelegatedExecutionReceipt {
    pub ticket_id: DelegationTicketId,
    pub executed_scope: DelegationScopeLevel,
    pub auth_epoch: AuthorityEpoch,
}

/// Receipt emitted after a verified human actor performs a step-up privileged action.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrivilegedHumanReceipt {
    pub actor_id: GovernanceActorId,
    pub auth_epoch: AuthorityEpoch,
}

/// Epoch-fenced ledger tracking human sign-in, RFC 9470 step-up, and OBO tickets.
#[derive(Clone, Debug)]
pub struct DelegatedAgentAuthzLedger {
    human_actor_id: GovernanceActorId,
    human_auth_epoch: AuthorityEpoch,
    human_signed_in: bool,
    human_scope_level: DelegationScopeLevel,
    email_verified: bool,
    step_up_fresh: bool,
    single_delegation_enforced: bool,
    active_tickets: BTreeMap<DelegationTicketId, DelegatedAgentTicket>,
    human_gates_approved: u64,
}

impl DelegatedAgentAuthzLedger {
    pub fn new(
        human_actor_id: GovernanceActorId,
        human_scope_level: DelegationScopeLevel,
        email_verified: bool,
    ) -> Self {
        Self {
            human_actor_id,
            human_auth_epoch: AuthorityEpoch::INITIAL,
            human_signed_in: true,
            human_scope_level,
            email_verified,
            step_up_fresh: false,
            single_delegation_enforced: false,
            active_tickets: BTreeMap::new(),
            human_gates_approved: 0,
        }
    }

    pub fn with_single_delegation_enforced(mut self, enforced: bool) -> Self {
        self.single_delegation_enforced = enforced;
        self
    }

    pub fn auth_epoch(&self) -> AuthorityEpoch {
        self.human_auth_epoch
    }

    pub fn is_signed_in(&self) -> bool {
        self.human_signed_in
    }

    pub fn is_step_up_fresh(&self) -> bool {
        self.step_up_fresh
    }

    pub fn human_gates_approved(&self) -> u64 {
        self.human_gates_approved
    }

    pub fn perform_step_up(&mut self) -> Result<(), GovernancePlaneRejection> {
        if !self.human_signed_in {
            return Err(GovernancePlaneRejection::HumanSessionSignedOut);
        }
        if !self.email_verified {
            return Err(GovernancePlaneRejection::StepUpVerificationRequired);
        }
        if self.step_up_fresh {
            return Err(GovernancePlaneRejection::StepUpAlreadyFresh);
        }
        self.step_up_fresh = true;
        Ok(())
    }

    pub fn revoke_human_session(&mut self) -> Result<AuthorityEpoch, GovernancePlaneRejection> {
        if !self.human_signed_in {
            return Err(GovernancePlaneRejection::HumanSessionSignedOut);
        }
        self.human_signed_in = false;
        self.step_up_fresh = false;
        self.human_auth_epoch = self.human_auth_epoch.next()?;
        Ok(self.human_auth_epoch)
    }

    pub fn reauthenticate_human(
        &mut self,
        email_verified: bool,
    ) -> Result<AuthorityEpoch, GovernancePlaneRejection> {
        self.human_signed_in = true;
        self.email_verified = email_verified;
        self.step_up_fresh = false;
        self.human_auth_epoch = self.human_auth_epoch.next()?;
        Ok(self.human_auth_epoch)
    }

    pub fn delegate_to_agent(
        &mut self,
        ticket_id: DelegationTicketId,
        agent_id: GovernanceActorId,
        requested_scope: DelegationScopeLevel,
    ) -> Result<DelegatedAgentTicket, GovernancePlaneRejection> {
        if !self.human_signed_in {
            return Err(GovernancePlaneRejection::HumanSessionSignedOut);
        }
        if self.single_delegation_enforced && !self.active_tickets.is_empty() {
            let existing = self
                .active_tickets
                .keys()
                .next()
                .cloned()
                .unwrap_or(ticket_id);
            return Err(GovernancePlaneRejection::ActiveDelegationExists(existing));
        }
        if requested_scope > self.human_scope_level {
            return Err(GovernancePlaneRejection::ScopeAmplificationDenied {
                requested: requested_scope,
                human_ceiling: self.human_scope_level,
            });
        }
        let ticket = DelegatedAgentTicket {
            ticket_id: ticket_id.clone(),
            agent_id,
            acting_for: self.human_actor_id.clone(),
            auth_epoch: self.human_auth_epoch,
            scope_level: requested_scope,
        };
        self.active_tickets.insert(ticket_id, ticket.clone());
        Ok(ticket)
    }

    pub fn execute_delegated(
        &mut self,
        ticket: &DelegatedAgentTicket,
    ) -> Result<DelegatedExecutionReceipt, GovernancePlaneRejection> {
        let Some(recorded) = self.active_tickets.get(&ticket.ticket_id) else {
            return Err(GovernancePlaneRejection::DelegationNotFound(
                ticket.ticket_id.clone(),
            ));
        };
        if !self.human_signed_in
            || recorded.auth_epoch != self.human_auth_epoch
            || ticket.auth_epoch != self.human_auth_epoch
        {
            return Err(GovernancePlaneRejection::ZombieDelegationDenied {
                ticket_epoch: ticket.auth_epoch,
                current_epoch: self.human_auth_epoch,
            });
        }
        let consumed = self
            .active_tickets
            .remove(&ticket.ticket_id)
            .expect("verified ticket exists");
        Ok(DelegatedExecutionReceipt {
            ticket_id: consumed.ticket_id,
            executed_scope: consumed.scope_level,
            auth_epoch: self.human_auth_epoch,
        })
    }

    pub fn approve_human_only_gate(
        &mut self,
        actor: &GovernancePrincipal,
    ) -> Result<u64, GovernancePlaneRejection> {
        if !self.human_signed_in {
            return Err(GovernancePlaneRejection::HumanSessionSignedOut);
        }
        if let GovernancePrincipal::DelegatedAgent { agent_id, .. } = actor {
            return Err(GovernancePlaneRejection::AgentImpersonationDenied {
                action: "approve_human_only_gate",
                agent_id: agent_id.clone(),
            });
        }
        self.human_gates_approved = self.human_gates_approved.saturating_add(1);
        Ok(self.human_gates_approved)
    }

    pub fn execute_privileged_human(
        &mut self,
        actor: &GovernancePrincipal,
    ) -> Result<PrivilegedHumanReceipt, GovernancePlaneRejection> {
        if let GovernancePrincipal::DelegatedAgent { agent_id, .. } = actor {
            return Err(GovernancePlaneRejection::AgentImpersonationDenied {
                action: "execute_privileged_human",
                agent_id: agent_id.clone(),
            });
        }
        if !self.human_signed_in || !self.email_verified || !self.step_up_fresh {
            return Err(GovernancePlaneRejection::StepUpVerificationRequired);
        }
        self.step_up_fresh = false;
        Ok(PrivilegedHumanReceipt {
            actor_id: actor.actor_id().clone(),
            auth_epoch: self.human_auth_epoch,
        })
    }
}

// ===========================================================================
// 2. Multi-Tenant Isolation & Offline Outbox Pinning Fence
// ===========================================================================
