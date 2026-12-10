// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Durable review and pre-effect claim for a pending model tool batch.

use marlin_agent_storage::{SessionEventRecord, SessionEventStore};

use super::{
    ids::{
        CLAIM_KIND, ConversationJournalError, MAX_RESULTS_BODY_BYTES, RESULTS_KIND, REVIEW_KIND,
    },
    journal::{ConversationJournal, write_with_authority},
    tool_types::{
        ConversationToolCallResult, ConversationToolExecutionClaim, ConversationToolRequestKey,
        ConversationToolResultsReceipt, ConversationToolReviewDecision,
        ConversationToolReviewReceipt, ConversationToolReviewRequest, ConversationToolReviewStatus,
    },
};

impl<S: SessionEventStore> ConversationJournal<S> {
    /// Commit a decision only for the exact displayed request.
    /// A failed or cancelled write relinquishes review authority until replay.
    pub async fn review_tool_request(
        &mut self,
        request: ConversationToolReviewRequest,
        created_at_unix_ms: i64,
    ) -> Result<ConversationToolReviewReceipt, ConversationJournalError> {
        let pending = self.pending_tool_request.as_ref().ok_or_else(|| {
            ConversationJournalError::InvalidEvent("no pending tool request".into())
        })?;
        if !self.owns_pending_review {
            return Err(ConversationJournalError::UnownedTurn);
        }
        if pending.status != ConversationToolReviewStatus::AwaitingReview
            || pending.key() != request.key
        {
            return Err(ConversationJournalError::InvalidEvent(
                "stale or already reviewed tool request".into(),
            ));
        }
        let receipt = ConversationToolReviewReceipt {
            key: request.key,
            decision: request.decision,
        };
        let id = pending.turn;
        let event = self.record(
            id,
            id.review_event_id()?,
            REVIEW_KIND,
            Some(id.finish_event_id()?),
            serde_json::to_vec(&receipt)?,
            created_at_unix_ms,
        )?;
        write_with_authority(
            &mut self.owns_pending_review,
            self.storage.append_session_event(event),
        )
        .await?;
        let pending = self.pending_tool_request.as_mut().expect("validated above");
        pending.status = match receipt.decision {
            ConversationToolReviewDecision::ApproveOnce => ConversationToolReviewStatus::Approved,
            ConversationToolReviewDecision::Reject => ConversationToolReviewStatus::Rejected,
        };
        pending.review_receipt = Some(receipt.clone());
        Ok(receipt)
    }

    /// Persist an at-most-once claim before any handler side effect.
    /// A replayed claim is uncertain and cannot issue another claim.
    pub async fn claim_tool_execution(
        &mut self,
        receipt: &ConversationToolReviewReceipt,
        created_at_unix_ms: i64,
    ) -> Result<ConversationToolExecutionClaim, ConversationJournalError> {
        let pending = self.pending_tool_request.as_ref().ok_or_else(|| {
            ConversationJournalError::InvalidEvent("no pending tool request".into())
        })?;
        if !self.owns_pending_review {
            return Err(ConversationJournalError::UnownedTurn);
        }
        if pending.status != ConversationToolReviewStatus::Approved
            || pending.review_receipt.as_ref() != Some(receipt)
            || receipt.decision != ConversationToolReviewDecision::ApproveOnce
        {
            return Err(ConversationJournalError::InvalidEvent(
                "tool execution lacks a matching approval".into(),
            ));
        }
        let id = pending.turn;
        let event = self.record(
            id,
            id.claim_event_id()?,
            CLAIM_KIND,
            Some(id.review_event_id()?),
            serde_json::to_vec(receipt)?,
            created_at_unix_ms,
        )?;
        write_with_authority(
            &mut self.owns_pending_review,
            self.storage.append_session_event(event),
        )
        .await?;
        self.owns_pending_review = false;
        self.owns_pending_result = true;
        let pending = self.pending_tool_request.as_mut().expect("validated above");
        pending.status = ConversationToolReviewStatus::ExecutionClaimed;
        Ok(ConversationToolExecutionClaim {
            session: pending.session.clone(),
            turn: pending.turn,
            calls: pending.calls.clone(),
        })
    }

    /// Record the exact result batch after the claimed handlers have returned.
    /// A failed write leaves the claim uncertain; no caller may infer success.
    pub async fn record_tool_results(
        &mut self,
        key: ConversationToolRequestKey,
        results: Vec<ConversationToolCallResult>,
        created_at_unix_ms: i64,
    ) -> Result<ConversationToolResultsReceipt, ConversationJournalError> {
        let receipt = ConversationToolResultsReceipt { key, results };
        let event = self.prepare_tool_results_event(&receipt, created_at_unix_ms)?;
        write_with_authority(
            &mut self.owns_pending_result,
            self.storage.append_session_event(event),
        )
        .await?;
        self.owns_pending_result = false;
        let pending = self.pending_tool_request.as_mut().expect("validated above");
        pending.status = ConversationToolReviewStatus::ResultsCommitted;
        pending.results_receipt = Some(receipt.clone());
        Ok(receipt)
    }

    fn prepare_tool_results_event(
        &self,
        receipt: &ConversationToolResultsReceipt,
        created_at_unix_ms: i64,
    ) -> Result<SessionEventRecord, ConversationJournalError> {
        let pending = self.pending_tool_request.as_ref().ok_or_else(|| {
            ConversationJournalError::InvalidEvent("no claimed tool request".into())
        })?;
        if !self.owns_pending_result
            || pending.status != ConversationToolReviewStatus::ExecutionClaimed
        {
            return Err(ConversationJournalError::UnownedTurn);
        }
        pending.validate_results(receipt)?;
        let body = serde_json::to_vec(receipt)?;
        if body.len() > MAX_RESULTS_BODY_BYTES {
            return Err(ConversationJournalError::InvalidEvent(
                "tool results exceed journal limit".into(),
            ));
        }
        let id = pending.turn;
        self.record(
            id,
            id.tool_results_event_id()?,
            RESULTS_KIND,
            Some(id.claim_event_id()?),
            body,
            created_at_unix_ms,
        )
    }
}
