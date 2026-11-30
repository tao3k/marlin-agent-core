// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Multi-tenant resource binding, revocation epochs, and tenant-pinned outbox fence.

use std::collections::BTreeMap;

use super::types::{
    AuthorityEpoch, GovernancePlaneRejection, GovernanceTenantId, TenantExecutionTicketId,
    TenantOutboxEntryId,
};

/// Epoch-pinned execution ticket bound to a single tenant isolation boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TenantExecutionTicket {
    pub ticket_id: TenantExecutionTicketId,
    pub tenant_id: GovernanceTenantId,
    pub epoch: AuthorityEpoch,
}

/// Pending outbox item pinned to its originating tenant until explicitly drained.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TenantOutboxEntry {
    pub entry_id: TenantOutboxEntryId,
    pub tenant_id: GovernanceTenantId,
    pub payload_label: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TenantRecord {
    epoch: AuthorityEpoch,
    revoked: bool,
}

/// Isolation fence preventing cross-tenant execution, stale epochs, and outbox leakage.
#[derive(Clone, Debug)]
pub struct MultiTenantIsolationFence {
    active_tenant: GovernanceTenantId,
    tenants: BTreeMap<GovernanceTenantId, TenantRecord>,
    active_tickets: BTreeMap<TenantExecutionTicketId, TenantExecutionTicket>,
    pending_outbox: Option<TenantOutboxEntry>,
    executed_count: u64,
}

impl MultiTenantIsolationFence {
    pub fn new(initial_active_tenant: GovernanceTenantId) -> Self {
        let mut tenants = BTreeMap::new();
        tenants.insert(
            initial_active_tenant.clone(),
            TenantRecord {
                epoch: AuthorityEpoch::INITIAL,
                revoked: false,
            },
        );
        Self {
            active_tenant: initial_active_tenant,
            tenants,
            active_tickets: BTreeMap::new(),
            pending_outbox: None,
            executed_count: 0,
        }
    }

    pub fn register_tenant(&mut self, tenant_id: GovernanceTenantId) {
        self.tenants.entry(tenant_id).or_insert(TenantRecord {
            epoch: AuthorityEpoch::INITIAL,
            revoked: false,
        });
    }

    pub fn switch_active_tenant(
        &mut self,
        tenant_id: GovernanceTenantId,
    ) -> Result<(), GovernancePlaneRejection> {
        if !self.tenants.contains_key(&tenant_id) {
            return Err(GovernancePlaneRejection::TenantNotFound(tenant_id));
        }
        self.active_tenant = tenant_id;
        Ok(())
    }

    pub fn active_tenant(&self) -> &GovernanceTenantId {
        &self.active_tenant
    }

    pub fn executed_count(&self) -> u64 {
        self.executed_count
    }

    pub fn issue_ticket(
        &mut self,
        ticket_id: TenantExecutionTicketId,
    ) -> Result<TenantExecutionTicket, GovernancePlaneRejection> {
        let tenant_id = self.active_tenant.clone();
        let rec = self
            .tenants
            .get(&tenant_id)
            .ok_or_else(|| GovernancePlaneRejection::TenantNotFound(tenant_id.clone()))?;
        if rec.revoked {
            return Err(GovernancePlaneRejection::TenantRevoked(tenant_id));
        }
        let ticket = TenantExecutionTicket {
            ticket_id: ticket_id.clone(),
            tenant_id,
            epoch: rec.epoch,
        };
        self.active_tickets.insert(ticket_id, ticket.clone());
        Ok(ticket)
    }

    pub fn revoke_tenant(
        &mut self,
        tenant_id: &GovernanceTenantId,
    ) -> Result<AuthorityEpoch, GovernancePlaneRejection> {
        let rec = self
            .tenants
            .get_mut(tenant_id)
            .ok_or_else(|| GovernancePlaneRejection::TenantNotFound(tenant_id.clone()))?;
        rec.revoked = true;
        rec.epoch = rec.epoch.next()?;
        Ok(rec.epoch)
    }

    pub fn enforce_ticket(
        &mut self,
        ticket: &TenantExecutionTicket,
        target_tenant: &GovernanceTenantId,
    ) -> Result<u64, GovernancePlaneRejection> {
        if &ticket.tenant_id != target_tenant {
            return Err(GovernancePlaneRejection::CrossTenantDeputyDenied {
                ticket_tenant: ticket.tenant_id.clone(),
                target_tenant: target_tenant.clone(),
            });
        }
        let rec = self
            .tenants
            .get(&ticket.tenant_id)
            .ok_or_else(|| GovernancePlaneRejection::TenantNotFound(ticket.tenant_id.clone()))?;
        if rec.revoked || ticket.epoch != rec.epoch {
            return Err(GovernancePlaneRejection::RevokedTenantTicketDenied {
                tenant_id: ticket.tenant_id.clone(),
                ticket_epoch: ticket.epoch,
                current_epoch: rec.epoch,
            });
        }
        self.active_tickets.remove(&ticket.ticket_id);
        self.executed_count = self.executed_count.saturating_add(1);
        Ok(self.executed_count)
    }

    pub fn enqueue_outbox(
        &mut self,
        entry_id: TenantOutboxEntryId,
        payload_label: impl Into<String>,
    ) -> Result<TenantOutboxEntry, GovernancePlaneRejection> {
        if self.pending_outbox.is_some() {
            return Err(GovernancePlaneRejection::OutboxAlreadyPending);
        }
        let tenant_id = self.active_tenant.clone();
        let rec = self
            .tenants
            .get(&tenant_id)
            .ok_or_else(|| GovernancePlaneRejection::TenantNotFound(tenant_id.clone()))?;
        if rec.revoked {
            return Err(GovernancePlaneRejection::TenantRevoked(tenant_id));
        }
        let entry = TenantOutboxEntry {
            entry_id,
            tenant_id,
            payload_label: payload_label.into(),
        };
        self.pending_outbox = Some(entry.clone());
        Ok(entry)
    }

    pub fn flush_outbox(&mut self) -> Result<TenantOutboxEntry, GovernancePlaneRejection> {
        let entry = self
            .pending_outbox
            .as_ref()
            .ok_or(GovernancePlaneRejection::OutboxEmpty)?;
        if entry.tenant_id != self.active_tenant {
            return Err(GovernancePlaneRejection::CrossTenantOutboxFlushDenied {
                outbox_tenant: entry.tenant_id.clone(),
                active_tenant: self.active_tenant.clone(),
            });
        }
        let rec = self
            .tenants
            .get(&entry.tenant_id)
            .ok_or_else(|| GovernancePlaneRejection::TenantNotFound(entry.tenant_id.clone()))?;
        if rec.revoked {
            return Err(GovernancePlaneRejection::TenantRevoked(
                entry.tenant_id.clone(),
            ));
        }
        Ok(self.pending_outbox.take().expect("verified pending outbox"))
    }
}

// ===========================================================================
// 3. Multi-Party Chatroom Ingress Governance & One-Shot Human Gate
// ===========================================================================
