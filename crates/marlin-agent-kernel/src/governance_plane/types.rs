// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed identifiers, epochs, principals, and rejection reasons for the governance plane.

use std::{error::Error, fmt};

use crate::execution_breaker::BreakerRejectionReason;

/// Lifecycle state of a one-shot human approval gate inside a chatroom channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChatroomGateStatus {
    None,
    Pending,
    Approved,
    Rejected,
}

macro_rules! gov_plane_id {
    ($name:ident, $label:literal) => {
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, GovernancePlaneRejection> {
                let value = value.into();
                if value.is_empty() || value.chars().take(257).count() > 256 {
                    return Err(GovernancePlaneRejection::InvalidIdentifier($label));
                }
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

gov_plane_id!(GovernanceTenantId, "governance tenant identity");
gov_plane_id!(GovernanceActorId, "governance actor identity");
gov_plane_id!(DelegationTicketId, "OBO delegation ticket identity");
gov_plane_id!(TenantExecutionTicketId, "tenant execution ticket identity");
gov_plane_id!(TenantOutboxEntryId, "tenant outbox entry identity");
gov_plane_id!(GovernanceChannelId, "governance chatroom channel identity");
gov_plane_id!(GovernanceGateId, "governance human gate identity");
gov_plane_id!(GovernanceProposalId, "dual-control SoD proposal identity");

/// Monotonic authority/revocation epoch (`>= 1`).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AuthorityEpoch(u64);

impl AuthorityEpoch {
    pub const INITIAL: Self = Self(1);

    pub fn new(value: u64) -> Result<Self, GovernancePlaneRejection> {
        if value == 0 {
            return Err(GovernancePlaneRejection::InvalidEpoch(value));
        }
        Ok(Self(value))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    pub fn next(self) -> Result<Self, GovernancePlaneRejection> {
        self.0
            .checked_add(1)
            .map(Self)
            .ok_or(GovernancePlaneRejection::EpochExhausted)
    }
}

/// Ordered delegation privilege scope (`ReadOnly(1) < WorkspaceWrite(2) < PrivilegedAdmin(3)`).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub enum DelegationScopeLevel {
    ReadOnly = 1,
    WorkspaceWrite = 2,
    PrivilegedAdmin = 3,
}

impl DelegationScopeLevel {
    pub fn from_level(level: u8) -> Result<Self, GovernancePlaneRejection> {
        match level {
            1 => Ok(Self::ReadOnly),
            2 => Ok(Self::WorkspaceWrite),
            3 => Ok(Self::PrivilegedAdmin),
            _ => Err(GovernancePlaneRejection::InvalidScopeLevel(level)),
        }
    }

    pub fn level(self) -> u8 {
        self as u8
    }
}

/// Typed actor distinguishing human principals from delegated AI agents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GovernancePrincipal {
    Human(GovernanceActorId),
    DelegatedAgent {
        agent_id: GovernanceActorId,
        acting_for: GovernanceActorId,
    },
}

impl GovernancePrincipal {
    pub fn actor_id(&self) -> &GovernanceActorId {
        match self {
            Self::Human(id) => id,
            Self::DelegatedAgent { agent_id, .. } => agent_id,
        }
    }

    pub fn is_agent(&self) -> bool {
        matches!(self, Self::DelegatedAgent { .. })
    }
}

/// Typed fail-closed denial reasons across the entire backend governance plane.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GovernancePlaneRejection {
    InvalidIdentifier(&'static str),
    InvalidEpoch(u64),
    EpochExhausted,
    InvalidScopeLevel(u8),
    HumanSessionSignedOut,
    ActiveDelegationExists(DelegationTicketId),
    DelegationNotFound(DelegationTicketId),
    ScopeAmplificationDenied {
        requested: DelegationScopeLevel,
        human_ceiling: DelegationScopeLevel,
    },
    AgentImpersonationDenied {
        action: &'static str,
        agent_id: GovernanceActorId,
    },
    ZombieDelegationDenied {
        ticket_epoch: AuthorityEpoch,
        current_epoch: AuthorityEpoch,
    },
    StepUpVerificationRequired,
    StepUpAlreadyFresh,
    TenantNotFound(GovernanceTenantId),
    TenantRevoked(GovernanceTenantId),
    CrossTenantDeputyDenied {
        ticket_tenant: GovernanceTenantId,
        target_tenant: GovernanceTenantId,
    },
    RevokedTenantTicketDenied {
        tenant_id: GovernanceTenantId,
        ticket_epoch: AuthorityEpoch,
        current_epoch: AuthorityEpoch,
    },
    CrossTenantOutboxFlushDenied {
        outbox_tenant: GovernanceTenantId,
        active_tenant: GovernanceTenantId,
    },
    OutboxEmpty,
    OutboxAlreadyPending,
    ForgedExternalIngressDenied,
    CrossChannelInjectionDenied {
        target_channel: GovernanceChannelId,
        thread_root_channel: GovernanceChannelId,
    },
    GateNotFound(GovernanceGateId),
    GateAlreadyPending(GovernanceGateId),
    GateReplayDenied {
        gate_id: GovernanceGateId,
        current_status: ChatroomGateStatus,
    },
    AgentSelfUnblockDenied(GovernanceActorId),
    MatterNotBlocked,
    TaintedChatroomToolBypassDenied(GovernanceChannelId),
    ProposalAlreadyExists(GovernanceProposalId),
    ProposalNotFound(GovernanceProposalId),
    SodSelfApprovalDenied {
        proposal_id: GovernanceProposalId,
        actor_id: GovernanceActorId,
    },
    ProposalAlreadyApproved(GovernanceProposalId),
    ProposalNotApproved(GovernanceProposalId),
    ProposalAlreadyExecuted(GovernanceProposalId),
    VetoedProposalDenied(GovernanceProposalId),
    ExecutionBreaker(BreakerRejectionReason),
    LockPoisoned,
}

impl fmt::Display for GovernancePlaneRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidIdentifier(label) => write!(f, "invalid identifier for {label}"),
            Self::InvalidEpoch(e) => write!(f, "invalid authority epoch {e}"),
            Self::EpochExhausted => write!(f, "authority epoch overflow"),
            Self::InvalidScopeLevel(lvl) => write!(f, "invalid delegation scope level {lvl}"),
            Self::HumanSessionSignedOut => write!(f, "human authority session is signed out"),
            Self::ActiveDelegationExists(id) => write!(f, "active OBO delegation already exists: {id}"),
            Self::DelegationNotFound(id) => write!(f, "OBO delegation ticket not found: {id}"),
            Self::ScopeAmplificationDenied {
                requested,
                human_ceiling,
            } => write!(
                f,
                "OBO scope amplification denied: requested {requested:?} > human ceiling {human_ceiling:?}"
            ),
            Self::AgentImpersonationDenied { action, agent_id } => {
                write!(f, "delegated agent {agent_id} cannot impersonate human for {action}")
            }
            Self::ZombieDelegationDenied {
                ticket_epoch,
                current_epoch,
            } => write!(
                f,
                "revoked/stale OBO delegation epoch {} != current session epoch {}",
                ticket_epoch.get(),
                current_epoch.get()
            ),
            Self::StepUpVerificationRequired => {
                write!(f, "verified email + fresh RFC 9470 step-up session required")
            }
            Self::StepUpAlreadyFresh => write!(f, "step-up session is already fresh"),
            Self::TenantNotFound(t) => write!(f, "tenant not found: {t}"),
            Self::TenantRevoked(t) => write!(f, "tenant is revoked: {t}"),
            Self::CrossTenantDeputyDenied {
                ticket_tenant,
                target_tenant,
            } => write!(
                f,
                "cross-tenant deputy denied: ticket tenant {ticket_tenant} != target {target_tenant}"
            ),
            Self::RevokedTenantTicketDenied {
                tenant_id,
                ticket_epoch,
                current_epoch,
            } => write!(
                f,
                "stale/revoked ticket for tenant {tenant_id}: epoch {} != {}",
                ticket_epoch.get(),
                current_epoch.get()
            ),
            Self::CrossTenantOutboxFlushDenied {
                outbox_tenant,
                active_tenant,
            } => write!(
                f,
                "cross-tenant outbox flush denied: entry pinned to {outbox_tenant}, active {active_tenant}"
            ),
            Self::OutboxEmpty => write!(f, "tenant outbox has no pending entry"),
            Self::OutboxAlreadyPending => write!(f, "tenant outbox already has a pending entry"),
            Self::ForgedExternalIngressDenied => {
                write!(f, "forged or unverified external chatroom ingress denied")
            }
            Self::CrossChannelInjectionDenied {
                target_channel,
                thread_root_channel,
            } => write!(
                f,
                "cross-channel thread injection denied: target {target_channel} != root {thread_root_channel}"
            ),
            Self::GateNotFound(id) => write!(f, "chatroom human gate not found: {id}"),
            Self::GateAlreadyPending(id) => write!(f, "chatroom human gate already pending: {id}"),
            Self::GateReplayDenied {
                gate_id,
                current_status,
            } => write!(
                f,
                "one-shot human gate {gate_id} cannot be replayed from status {current_status:?}"
            ),
            Self::AgentSelfUnblockDenied(id) => {
                write!(f, "delegated agent {id} cannot self-unblock gate-locked matter")
            }
            Self::MatterNotBlocked => write!(f, "matter is not blocked by a gate"),
            Self::TaintedChatroomToolBypassDenied(ch) => write!(
                f,
                "tainted external ingress in channel {ch} requires approved human gate before tool execution"
            ),
            Self::ProposalAlreadyExists(id) => write!(f, "SoD proposal already exists: {id}"),
            Self::ProposalNotFound(id) => write!(f, "SoD proposal not found: {id}"),
            Self::SodSelfApprovalDenied {
                proposal_id,
                actor_id,
            } => write!(
                f,
                "separation of duties violated on {proposal_id}: proposer {actor_id} cannot self-approve"
            ),
            Self::ProposalAlreadyApproved(id) => write!(f, "SoD proposal already approved: {id}"),
            Self::ProposalNotApproved(id) => write!(f, "SoD proposal has not been approved: {id}"),
            Self::ProposalAlreadyExecuted(id) => write!(f, "SoD proposal already executed: {id}"),
            Self::VetoedProposalDenied(id) => write!(f, "vetoed SoD proposal {id} cannot proceed"),
            Self::ExecutionBreaker(err) => write!(f, "execution breaker denied: {err}"),
            Self::LockPoisoned => write!(f, "governance plane lock poisoned"),
        }
    }
}

impl Error for GovernancePlaneRejection {}

impl From<BreakerRejectionReason> for GovernancePlaneRejection {
    fn from(value: BreakerRejectionReason) -> Self {
        Self::ExecutionBreaker(value)
    }
}

// ===========================================================================
// 1. OBO Delegated Agent Authorization & RFC 9470 Step-Up Ledger
// ===========================================================================

