// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed turn state, recorded observations, and outcome validation.

use std::fmt;

use marlin_agent_protocol::{
    ModelEndpoint, ModelGatewayCompletionResponse, ModelGatewayMessage, ModelGatewayMessageRole,
    ModelStreamInterruption, ModelToolCall,
};
use marlin_agent_storage::{SessionEventRecord, SessionId};
use serde::{Deserialize, Serialize};

use super::{
    ids::{
        CONVERSATION_MAX_CHECKPOINT_SEGMENTS, ConversationJournalError, ConversationTurnId,
        MAX_RESULT_TEXT_BYTES, MAX_RESULTS_BODY_BYTES,
    },
    tool_types::{
        ConversationToolRequestKey, ConversationToolResultOutcome, ConversationToolResultsReceipt,
        ConversationToolReviewDecision, ConversationToolReviewReceipt,
        ConversationToolReviewStatus,
    },
};

/// A user request admitted before model dispatch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConversationTurnStart {
    pub endpoint: ModelEndpoint,
    pub user_text: String,
}

/// A new provider request caused by committed tool results, never by a
/// fabricated user prompt. Its source is the exact reviewed result batch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConversationToolContinuationStart {
    pub endpoint: ModelEndpoint,
    pub source: ConversationToolRequestKey,
}

/// Origin that initiated a recorded conversation turn.
#[derive(Clone, Debug, PartialEq)]
pub enum ConversationTurnSource {
    User(ConversationTurnStart),
    ToolResults(ConversationToolContinuationStart),
}

impl ConversationTurnSource {
    pub fn endpoint(&self) -> &ModelEndpoint {
        match self {
            Self::User(start) => &start.endpoint,
            Self::ToolResults(start) => &start.endpoint,
        }
    }

    pub fn user_text(&self) -> Option<&str> {
        match self {
            Self::User(start) => Some(&start.user_text),
            Self::ToolResults(_) => None,
        }
    }
}

/// A committed model-tool request awaiting runtime review. This observation
/// grants no authority to execute a tool.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConversationPendingToolRequest {
    pub(super) session: SessionId,
    pub(super) turn: ConversationTurnId,
    pub(super) endpoint: ModelEndpoint,
    pub(super) assistant: ModelGatewayMessage,
    pub(super) calls: Vec<ModelToolCall>,
    pub(super) status: ConversationToolReviewStatus,
    pub(super) review_receipt: Option<ConversationToolReviewReceipt>,
    pub(super) results_receipt: Option<ConversationToolResultsReceipt>,
}

impl ConversationPendingToolRequest {
    pub fn session(&self) -> &SessionId {
        &self.session
    }

    pub fn turn(&self) -> ConversationTurnId {
        self.turn
    }

    pub fn calls(&self) -> &[ModelToolCall] {
        &self.calls
    }

    pub fn endpoint(&self) -> &ModelEndpoint {
        &self.endpoint
    }

    pub fn assistant(&self) -> &ModelGatewayMessage {
        &self.assistant
    }

    /// Snapshot the committed request identity without copying tool arguments.
    pub fn key(&self) -> ConversationToolRequestKey {
        ConversationToolRequestKey {
            session: self.session.clone(),
            turn: self.turn,
            call_ids: self.calls.iter().map(|call| call.id.clone()).collect(),
        }
    }

    pub fn status(&self) -> ConversationToolReviewStatus {
        self.status
    }

    pub fn review_receipt(&self) -> Option<&ConversationToolReviewReceipt> {
        self.review_receipt.as_ref()
    }

    pub fn results_receipt(&self) -> Option<&ConversationToolResultsReceipt> {
        self.results_receipt.as_ref()
    }

    pub fn continuation_messages(&self) -> Option<Vec<ModelGatewayMessage>> {
        match self.status {
            ConversationToolReviewStatus::Rejected => self
                .review_receipt
                .as_ref()
                .and_then(ConversationToolReviewReceipt::denial_messages),
            ConversationToolReviewStatus::ResultsCommitted => self
                .results_receipt
                .as_ref()
                .map(ConversationToolResultsReceipt::gateway_messages),
            _ => None,
        }
    }

    pub(super) fn validate_results(
        &self,
        receipt: &ConversationToolResultsReceipt,
    ) -> Result<(), ConversationJournalError> {
        if self.key() != receipt.key || self.calls.len() != receipt.results.len() {
            return Err(ConversationJournalError::InvalidEvent(
                "tool results do not match the claimed batch".into(),
            ));
        }
        for (call, result) in self.calls.iter().zip(&receipt.results) {
            let text = match &result.outcome {
                ConversationToolResultOutcome::Completed(text)
                | ConversationToolResultOutcome::Failed(text) => text,
            };
            if call.id != result.id || text.len() > MAX_RESULT_TEXT_BYTES {
                return Err(ConversationJournalError::InvalidEvent(
                    "invalid tool result identity or size".into(),
                ));
            }
        }
        Ok(())
    }
}

/// A recorded observation; uncertainty does not claim runtime retirement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ConversationTurnOutcome {
    Completed {
        response: ModelGatewayCompletionResponse,
    },
    /// Provider retired with a tool request; execution remains unapproved.
    ToolRequested {
        response: ModelGatewayCompletionResponse,
    },
    Failed {
        diagnostic: String,
        partial_text: String,
    },
    CancelledLocally {
        partial_text: String,
    },
    /// The gateway established that it did not dispatch the request.
    RejectedBeforeDispatch {
        diagnostic: String,
    },
    /// A local observation that does not establish remote retirement.
    Uncertain {
        reason: ConversationUncertaintyReason,
    },
}

/// Observations that may release a turn's local admission claim.
#[derive(Clone, Debug, PartialEq)]
pub enum ConversationTerminalObservation {
    Completed {
        response: ModelGatewayCompletionResponse,
    },
    ToolRequested {
        response: ModelGatewayCompletionResponse,
    },
    RejectedBeforeDispatch {
        diagnostic: String,
    },
}

/// Typed cause of an observed but unresolved turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ConversationUncertaintyReason {
    StreamOpenTimeout,
    StreamOpenTransport,
    StreamOpenUnclassified,
    StreamInterrupted { reason: ModelStreamInterruption },
}

/// One replayed turn. Missing outcome means it was not observed to finish.
#[derive(Clone, PartialEq)]
pub struct ConversationTurn {
    pub id: ConversationTurnId,
    pub start: ConversationTurnSource,
    pub outcome: Option<ConversationTurnOutcome>,
    pub tool_results: Option<ConversationToolResultsReceipt>,
    pub tool_denial: Option<ConversationToolReviewReceipt>,
    /// Durable prefix of streamed text, possibly shorter than observed output.
    pub partial_text: String,
    /// Recorded thinking prefix. It is an observation, not a validated provider continuation.
    pub partial_thinking: String,
    /// Ordered channel runs; offsets address the corresponding UTF-8 prefix.
    pub checkpoint_spans: Vec<ConversationCheckpointSpan>,
}

/// Stream output channel represented by a checkpoint delta.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConversationCheckpointChannel {
    Text,
    Thinking,
}

/// Contiguous byte range within a turn's accumulated channel prefix.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConversationCheckpointSpan {
    pub channel: ConversationCheckpointChannel,
    pub start: usize,
    pub end: usize,
}

impl fmt::Debug for ConversationTurn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ConversationTurn")
            .field("id", &self.id)
            .field("start", &self.start)
            .field("outcome", &self.outcome)
            .field("tool_results", &self.tool_results)
            .field("tool_denial", &self.tool_denial)
            .field("partial_text", &self.partial_text)
            .field("partial_thinking_bytes", &self.partial_thinking.len())
            .field("checkpoint_spans", &self.checkpoint_spans)
            .finish()
    }
}

impl ConversationTurn {
    pub fn continuation_messages(&self) -> Option<Vec<ModelGatewayMessage>> {
        self.tool_results
            .as_ref()
            .map(ConversationToolResultsReceipt::gateway_messages)
            .or_else(|| {
                self.tool_denial
                    .as_ref()
                    .and_then(ConversationToolReviewReceipt::denial_messages)
            })
    }

    pub(super) fn can_append_checkpoint(&self, channel: ConversationCheckpointChannel) -> bool {
        self.checkpoint_spans
            .last()
            .is_some_and(|span| span.channel == channel)
            || self.checkpoint_spans.len() < CONVERSATION_MAX_CHECKPOINT_SEGMENTS
    }

    pub(super) fn append_checkpoint(
        &mut self,
        channel: ConversationCheckpointChannel,
        delta: &str,
    ) {
        let target = match channel {
            ConversationCheckpointChannel::Text => &mut self.partial_text,
            ConversationCheckpointChannel::Thinking => &mut self.partial_thinking,
        };
        let start = target.len();
        target.push_str(delta);
        let end = target.len();
        if let Some(last) = self
            .checkpoint_spans
            .last_mut()
            .filter(|span| span.channel == channel)
        {
            last.end = end;
        } else {
            self.checkpoint_spans.push(ConversationCheckpointSpan {
                channel,
                start,
                end,
            });
        }
    }
}

pub(super) fn validate_checkpoint_prefix(
    prefix: &str,
    outcome: &ConversationTurnOutcome,
) -> Result<(), ConversationJournalError> {
    let text = match outcome {
        ConversationTurnOutcome::Completed { response }
        | ConversationTurnOutcome::ToolRequested { response } => response
            .choices
            .iter()
            .find(|choice| choice.message.role == ModelGatewayMessageRole::Assistant)
            .map(|choice| choice.message.content.as_str())
            .unwrap_or(""),
        ConversationTurnOutcome::Failed { partial_text, .. }
        | ConversationTurnOutcome::CancelledLocally { partial_text } => partial_text,
        ConversationTurnOutcome::RejectedBeforeDispatch { .. } => "",
        ConversationTurnOutcome::Uncertain { .. } => {
            return Err(ConversationJournalError::InvalidEvent(
                "uncertain outcome has no terminal text".into(),
            ));
        }
    };
    if !text.starts_with(prefix) {
        return Err(ConversationJournalError::InvalidEvent(
            "terminal text contradicts checkpoint".into(),
        ));
    }
    Ok(())
}

pub(super) fn validate_outcome(
    outcome: &ConversationTurnOutcome,
) -> Result<(), ConversationJournalError> {
    match outcome {
        ConversationTurnOutcome::Completed { response } => {
            response
                .choices
                .iter()
                .find(|choice| choice.message.role == ModelGatewayMessageRole::Assistant)
                .ok_or_else(|| {
                    ConversationJournalError::InvalidEvent(
                        "completion has no assistant choice".into(),
                    )
                })?;
            if response
                .choices
                .iter()
                .any(|choice| !choice.message.tool_calls.is_empty())
            {
                return Err(ConversationJournalError::InvalidEvent(
                    "tool request recorded as completed answer".into(),
                ));
            }
        }
        ConversationTurnOutcome::ToolRequested { response }
            if response.choices.len() != 1
                || response.choices[0].message.role != ModelGatewayMessageRole::Assistant
                || response.choices[0].message.tool_calls.is_empty()
                || response.choices[0]
                    .message
                    .validate_tool_contract()
                    .is_err() =>
        {
            return Err(ConversationJournalError::InvalidEvent(
                "invalid pending tool request".into(),
            ));
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn pending_tool_request_from_outcome(
    session: &SessionId,
    turn: ConversationTurnId,
    start: &ConversationTurnSource,
    outcome: &ConversationTurnOutcome,
) -> Option<ConversationPendingToolRequest> {
    let ConversationTurnOutcome::ToolRequested { response } = outcome else {
        return None;
    };
    let assistant = response.choices.first()?.message.clone();
    let calls = assistant.tool_calls.clone();
    Some(ConversationPendingToolRequest {
        session: session.clone(),
        turn,
        endpoint: start.endpoint().clone(),
        assistant,
        calls,
        status: ConversationToolReviewStatus::AwaitingReview,
        review_receipt: None,
        results_receipt: None,
    })
}

pub(super) fn replay_tool_review(
    pending: Option<&mut ConversationPendingToolRequest>,
    event: &SessionEventRecord,
    id: ConversationTurnId,
) -> Result<(), ConversationJournalError> {
    if event.causality_parent_event_id != Some(id.finish_event_id()?) {
        return Err(ConversationJournalError::InvalidEvent(
            "invalid tool review parent".into(),
        ));
    }
    let receipt: ConversationToolReviewReceipt = serde_json::from_slice(&event.body)?;
    let pending = pending.ok_or_else(|| {
        ConversationJournalError::InvalidEvent("tool review without a request".into())
    })?;
    if pending.status != ConversationToolReviewStatus::AwaitingReview
        || pending.key() != receipt.key
        || pending.turn != id
    {
        return Err(ConversationJournalError::InvalidEvent(
            "stale or duplicate tool review".into(),
        ));
    }
    pending.status = match receipt.decision {
        ConversationToolReviewDecision::ApproveOnce => ConversationToolReviewStatus::Approved,
        ConversationToolReviewDecision::Reject => ConversationToolReviewStatus::Rejected,
    };
    pending.review_receipt = Some(receipt);
    Ok(())
}

pub(super) fn replay_tool_claim(
    pending: Option<&mut ConversationPendingToolRequest>,
    event: &SessionEventRecord,
    id: ConversationTurnId,
) -> Result<(), ConversationJournalError> {
    if event.causality_parent_event_id != Some(id.review_event_id()?) {
        return Err(ConversationJournalError::InvalidEvent(
            "invalid tool claim parent".into(),
        ));
    }
    let receipt: ConversationToolReviewReceipt = serde_json::from_slice(&event.body)?;
    let pending = pending.ok_or_else(|| {
        ConversationJournalError::InvalidEvent("tool claim without a request".into())
    })?;
    if pending.turn != id
        || pending.status != ConversationToolReviewStatus::Approved
        || pending.review_receipt.as_ref() != Some(&receipt)
        || receipt.decision != ConversationToolReviewDecision::ApproveOnce
    {
        return Err(ConversationJournalError::InvalidEvent(
            "stale or duplicate tool execution claim".into(),
        ));
    }
    pending.status = ConversationToolReviewStatus::ExecutionUncertain;
    Ok(())
}

pub(super) fn replay_tool_results(
    pending: Option<&mut ConversationPendingToolRequest>,
    event: &SessionEventRecord,
    id: ConversationTurnId,
) -> Result<(), ConversationJournalError> {
    if event.causality_parent_event_id != Some(id.claim_event_id()?)
        || event.body.len() > MAX_RESULTS_BODY_BYTES
    {
        return Err(ConversationJournalError::InvalidEvent(
            "invalid tool result record".into(),
        ));
    }
    let receipt: ConversationToolResultsReceipt = serde_json::from_slice(&event.body)?;
    let pending = pending.ok_or_else(|| {
        ConversationJournalError::InvalidEvent("tool results without a request".into())
    })?;
    if pending.turn != id || pending.status != ConversationToolReviewStatus::ExecutionUncertain {
        return Err(ConversationJournalError::InvalidEvent(
            "stale or duplicate tool results".into(),
        ));
    }
    pending.validate_results(&receipt)?;
    pending.status = ConversationToolReviewStatus::ResultsCommitted;
    pending.results_receipt = Some(receipt);
    Ok(())
}
