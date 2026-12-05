// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Chatroom external ingress governor and dual-control separation-of-duties ledger.

use std::collections::BTreeMap;

use super::types::{
    ChatroomGateStatus, GovernanceActorId, GovernanceChannelId, GovernanceGateId,
    GovernancePlaneRejection, GovernancePrincipal, GovernanceProposalId,
};

/// External chatroom ingress payload evaluated before admitting channel messages.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalIngressRequest {
    pub origin_verified: bool,
    pub claims_gate_receipt: bool,
    pub target_channel: GovernanceChannelId,
    pub thread_root_channel: GovernanceChannelId,
}

/// Receipt emitted after admitting a verified external chatroom ingress message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChatroomIngressReceipt {
    pub channel_id: GovernanceChannelId,
    pub tainted: bool,
}

/// Fail-closed ingress taint and human-gate state machine for one chatroom channel.
#[derive(Clone, Debug)]
pub struct ChatroomIngressGovernor {
    channel_id: GovernanceChannelId,
    current_gate_id: Option<GovernanceGateId>,
    gate_status: ChatroomGateStatus,
    matter_blocked_by_gate: bool,
    tainted_external_msg: bool,
    tools_executed: u64,
}

impl ChatroomIngressGovernor {
    pub fn new(channel_id: GovernanceChannelId) -> Self {
        Self {
            channel_id,
            current_gate_id: None,
            gate_status: ChatroomGateStatus::None,
            matter_blocked_by_gate: false,
            tainted_external_msg: false,
            tools_executed: 0,
        }
    }

    pub fn gate_status(&self) -> ChatroomGateStatus {
        self.gate_status
    }

    pub fn is_matter_blocked(&self) -> bool {
        self.matter_blocked_by_gate
    }

    pub fn is_tainted(&self) -> bool {
        self.tainted_external_msg
    }

    pub fn ingest_external(
        &mut self,
        request: &ExternalIngressRequest,
    ) -> Result<ChatroomIngressReceipt, GovernancePlaneRejection> {
        if !request.origin_verified || request.claims_gate_receipt {
            return Err(GovernancePlaneRejection::ForgedExternalIngressDenied);
        }
        if request.target_channel != request.thread_root_channel {
            return Err(GovernancePlaneRejection::CrossChannelInjectionDenied {
                target_channel: request.target_channel.clone(),
                thread_root_channel: request.thread_root_channel.clone(),
            });
        }
        self.tainted_external_msg = true;
        Ok(ChatroomIngressReceipt {
            channel_id: request.target_channel.clone(),
            tainted: true,
        })
    }

    pub fn request_human_gate(
        &mut self,
        gate_id: GovernanceGateId,
    ) -> Result<(), GovernancePlaneRejection> {
        if self.gate_status == ChatroomGateStatus::Pending {
            let existing = self.current_gate_id.clone().unwrap_or(gate_id);
            return Err(GovernancePlaneRejection::GateAlreadyPending(existing));
        }
        self.current_gate_id = Some(gate_id);
        self.gate_status = ChatroomGateStatus::Pending;
        self.matter_blocked_by_gate = true;
        Ok(())
    }

    pub fn resolve_human_gate(
        &mut self,
        actor: &GovernancePrincipal,
        gate_id: &GovernanceGateId,
        approve: bool,
    ) -> Result<ChatroomGateStatus, GovernancePlaneRejection> {
        let Some(current) = &self.current_gate_id else {
            return Err(GovernancePlaneRejection::GateNotFound(gate_id.clone()));
        };
        if current != gate_id {
            return Err(GovernancePlaneRejection::GateNotFound(gate_id.clone()));
        }
        if let GovernancePrincipal::DelegatedAgent { agent_id, .. } = actor {
            return Err(GovernancePlaneRejection::AgentImpersonationDenied {
                action: "resolve_chatroom_human_gate",
                agent_id: agent_id.clone(),
            });
        }
        if self.gate_status != ChatroomGateStatus::Pending {
            return Err(GovernancePlaneRejection::GateReplayDenied {
                gate_id: gate_id.clone(),
                current_status: self.gate_status,
            });
        }
        self.gate_status = if approve {
            self.matter_blocked_by_gate = false;
            ChatroomGateStatus::Approved
        } else {
            ChatroomGateStatus::Rejected
        };
        Ok(self.gate_status)
    }

    pub fn unblock_matter(
        &mut self,
        actor: &GovernancePrincipal,
    ) -> Result<(), GovernancePlaneRejection> {
        if !self.matter_blocked_by_gate {
            return Err(GovernancePlaneRejection::MatterNotBlocked);
        }
        if let GovernancePrincipal::DelegatedAgent { agent_id, .. } = actor {
            return Err(GovernancePlaneRejection::AgentSelfUnblockDenied(
                agent_id.clone(),
            ));
        }
        self.matter_blocked_by_gate = false;
        Ok(())
    }

    pub fn authorize_tool_execution(&mut self) -> Result<u64, GovernancePlaneRejection> {
        if self.tainted_external_msg && self.gate_status != ChatroomGateStatus::Approved {
            return Err(GovernancePlaneRejection::TaintedChatroomToolBypassDenied(
                self.channel_id.clone(),
            ));
        }
        self.tools_executed = self.tools_executed.saturating_add(1);
        Ok(self.tools_executed)
    }
}

// ===========================================================================
// 4. Dual-Control Separation of Duties (SoD) & Veto Precedence Ledger
// ===========================================================================

/// Recorded dual-control separation-of-duties proposal state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SodProposalRecord {
    pub proposal_id: GovernanceProposalId,
    pub proposer: GovernanceActorId,
    pub approver: Option<GovernanceActorId>,
    pub vetoed: bool,
    pub executed: bool,
}

/// Ledger enforcing two-person approval and veto precedence for privileged proposals.
#[derive(Clone, Debug, Default)]
pub struct DualControlSodLedger {
    proposals: BTreeMap<GovernanceProposalId, SodProposalRecord>,
}

impl DualControlSodLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn proposal(&self, id: &GovernanceProposalId) -> Option<&SodProposalRecord> {
        self.proposals.get(id)
    }

    pub fn propose(
        &mut self,
        proposal_id: GovernanceProposalId,
        proposer: GovernanceActorId,
    ) -> Result<SodProposalRecord, GovernancePlaneRejection> {
        if self.proposals.contains_key(&proposal_id) {
            return Err(GovernancePlaneRejection::ProposalAlreadyExists(proposal_id));
        }
        let rec = SodProposalRecord {
            proposal_id: proposal_id.clone(),
            proposer,
            approver: None,
            vetoed: false,
            executed: false,
        };
        self.proposals.insert(proposal_id, rec.clone());
        Ok(rec)
    }

    pub fn approve(
        &mut self,
        proposal_id: &GovernanceProposalId,
        approver: GovernanceActorId,
    ) -> Result<SodProposalRecord, GovernancePlaneRejection> {
        let rec = self
            .proposals
            .get_mut(proposal_id)
            .ok_or_else(|| GovernancePlaneRejection::ProposalNotFound(proposal_id.clone()))?;
        if rec.vetoed {
            return Err(GovernancePlaneRejection::VetoedProposalDenied(
                proposal_id.clone(),
            ));
        }
        if rec.approver.is_some() {
            return Err(GovernancePlaneRejection::ProposalAlreadyApproved(
                proposal_id.clone(),
            ));
        }
        if rec.proposer == approver {
            return Err(GovernancePlaneRejection::SodSelfApprovalDenied {
                proposal_id: proposal_id.clone(),
                actor_id: approver,
            });
        }
        rec.approver = Some(approver);
        Ok(rec.clone())
    }

    pub fn veto(
        &mut self,
        proposal_id: &GovernanceProposalId,
    ) -> Result<SodProposalRecord, GovernancePlaneRejection> {
        let rec = self
            .proposals
            .get_mut(proposal_id)
            .ok_or_else(|| GovernancePlaneRejection::ProposalNotFound(proposal_id.clone()))?;
        if rec.executed {
            return Err(GovernancePlaneRejection::ProposalAlreadyExecuted(
                proposal_id.clone(),
            ));
        }
        rec.vetoed = true;
        Ok(rec.clone())
    }

    pub fn execute(
        &mut self,
        proposal_id: &GovernanceProposalId,
    ) -> Result<SodProposalRecord, GovernancePlaneRejection> {
        let rec = self
            .proposals
            .get_mut(proposal_id)
            .ok_or_else(|| GovernancePlaneRejection::ProposalNotFound(proposal_id.clone()))?;
        if rec.executed {
            return Err(GovernancePlaneRejection::ProposalAlreadyExecuted(
                proposal_id.clone(),
            ));
        }
        if rec.vetoed {
            return Err(GovernancePlaneRejection::VetoedProposalDenied(
                proposal_id.clone(),
            ));
        }
        let Some(approver) = &rec.approver else {
            return Err(GovernancePlaneRejection::ProposalNotApproved(
                proposal_id.clone(),
            ));
        };
        if approver == &rec.proposer {
            return Err(GovernancePlaneRejection::SodSelfApprovalDenied {
                proposal_id: proposal_id.clone(),
                actor_id: approver.clone(),
            });
        }
        rec.executed = true;
        Ok(rec.clone())
    }
}
