// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed value objects for model tool review decisions, claims, and result receipts.

use marlin_agent_protocol::{
    ModelGatewayMessage, ModelToolCall, ModelToolCallId, tool_gateway_message,
};
use marlin_agent_storage::SessionId;
use serde::{Deserialize, Serialize};

use super::ids::ConversationTurnId;

/// Durable state of the one review for a pending model tool batch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConversationToolReviewStatus {
    AwaitingReview,
    Approved,
    Rejected,
    ExecutionClaimed,
    /// Replay cannot know whether a claimed external effect ran.
    ExecutionUncertain,
    ResultsCommitted,
}

/// A review decision. Approval alone never permits tool execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ConversationToolReviewDecision {
    ApproveOnce,
    Reject,
}

/// Exact durable request identity presented by the Mini Buffer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConversationToolRequestKey {
    pub(super) session: SessionId,
    pub(super) turn: ConversationTurnId,
    pub(super) call_ids: Vec<ModelToolCallId>,
}

impl ConversationToolRequestKey {
    pub fn session(&self) -> &SessionId {
        &self.session
    }

    pub fn turn(&self) -> ConversationTurnId {
        self.turn
    }

    pub fn call_ids(&self) -> &[ModelToolCallId] {
        &self.call_ids
    }
}

/// User selection tied to the request that was actually displayed.
pub struct ConversationToolReviewRequest {
    pub(super) key: ConversationToolRequestKey,
    pub(super) decision: ConversationToolReviewDecision,
}

impl ConversationToolReviewRequest {
    pub fn new(key: ConversationToolRequestKey, decision: ConversationToolReviewDecision) -> Self {
        Self { key, decision }
    }
}

/// Committed review event. Its approval still requires an execution claim.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConversationToolReviewReceipt {
    pub(super) key: ConversationToolRequestKey,
    pub(super) decision: ConversationToolReviewDecision,
}

impl ConversationToolReviewReceipt {
    pub fn key(&self) -> &ConversationToolRequestKey {
        &self.key
    }

    pub fn decision(&self) -> ConversationToolReviewDecision {
        self.decision
    }

    /// A rejected batch has one correlated denial for each requested call.
    /// No execution claim or handler result is implied by these messages.
    pub fn denial_messages(&self) -> Option<Vec<ModelGatewayMessage>> {
        (self.decision == ConversationToolReviewDecision::Reject).then(|| {
            self.key
                .call_ids
                .iter()
                .map(|id| tool_gateway_message(id.clone(), "Tool execution denied by the user."))
                .collect()
        })
    }
}

/// Unique committed claim that must be consumed before invoking handlers.
/// It cannot be reconstructed by the Mini Buffer or cloned for a retry.
pub struct ConversationToolExecutionClaim {
    pub(super) session: SessionId,
    pub(super) turn: ConversationTurnId,
    pub(super) calls: Vec<ModelToolCall>,
}

impl ConversationToolExecutionClaim {
    pub fn key(&self) -> ConversationToolRequestKey {
        ConversationToolRequestKey {
            session: self.session.clone(),
            turn: self.turn,
            call_ids: self.calls.iter().map(|call| call.id.clone()).collect(),
        }
    }

    pub fn session(&self) -> &SessionId {
        &self.session
    }

    pub fn turn(&self) -> ConversationTurnId {
        self.turn
    }

    pub fn into_calls(self) -> Vec<ModelToolCall> {
        self.calls
    }
}

/// A bounded outcome for one provider call, in the original request order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ConversationToolResultOutcome {
    Completed(String),
    Failed(String),
}

/// Correlated outcome for a single tool call within a committed result batch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConversationToolCallResult {
    pub id: ModelToolCallId,
    pub outcome: ConversationToolResultOutcome,
}

/// The committed post-effect observation. It is valid only for the exact
/// previously claimed batch and is never inferred from a restarted process.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConversationToolResultsReceipt {
    pub(super) key: ConversationToolRequestKey,
    pub(super) results: Vec<ConversationToolCallResult>,
}

impl ConversationToolResultsReceipt {
    pub fn key(&self) -> &ConversationToolRequestKey {
        &self.key
    }

    pub fn results(&self) -> &[ConversationToolCallResult] {
        &self.results
    }

    /// Provider-neutral correlated messages in the committed call order.
    pub fn gateway_messages(&self) -> Vec<ModelGatewayMessage> {
        self.results
            .iter()
            .map(|result| {
                let content = match &result.outcome {
                    ConversationToolResultOutcome::Completed(output) => output.clone(),
                    ConversationToolResultOutcome::Failed(error) => format!("Tool error: {error}"),
                };
                tool_gateway_message(result.id.clone(), content)
            })
            .collect()
    }
}
