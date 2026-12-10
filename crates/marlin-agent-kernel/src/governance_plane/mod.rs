// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unified Rust Backend Security Governance Plane.

mod chatroom_sod;
mod coordinator;
mod delegated_authz;
mod multi_tenant;
mod types;

pub use chatroom_sod::{
    ChatroomIngressGovernor, ChatroomIngressReceipt, DualControlSodLedger, ExternalIngressRequest,
    SodProposalRecord,
};
pub use coordinator::{BackendSecurityGovernanceCoordinator, GovernedSideEffectRequest};
pub use delegated_authz::{
    DelegatedAgentAuthzLedger, DelegatedAgentTicket, DelegatedExecutionReceipt,
    PrivilegedHumanReceipt,
};
pub use multi_tenant::{MultiTenantIsolationFence, TenantExecutionTicket, TenantOutboxEntry};
pub use types::{
    AuthorityEpoch, ChatroomGateStatus, DelegationScopeLevel, DelegationTicketId,
    GovernanceActorId, GovernanceChannelId, GovernanceGateId, GovernancePlaneRejection,
    GovernancePrincipal, GovernanceProposalId, GovernanceTenantId, TenantExecutionTicketId,
    TenantOutboxEntryId,
};
