// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed reads of the journal's existing committed records.

use std::num::{NonZeroU32, NonZeroU64};

use marlin_agent_storage::{
    AgentId, EventId, ProjectId, SessionEventCursor, SessionEventPageRequest, SessionEventRecord,
    SessionEventStore, SessionId, StorageError, StoragePageLimit, TurnId,
};
use serde::{Deserialize, Serialize};

use super::{
    ids::{
        CHECKPOINT_KIND, CLAIM_KIND, ConversationJournalError, ConversationSubmissionId,
        ConversationTurnId, END_KIND, MAX_CHECKPOINT_BYTES, RESULTS_KIND, REVIEW_KIND, START_KIND,
        SUBMISSION_KIND, THINKING_CHECKPOINT_KIND, TOOL_CONTINUATION_START_KIND, TURN_PREFIX,
        UNCERTAIN_KIND,
    },
    tool_types::{
        ConversationToolResultsReceipt, ConversationToolReviewDecision,
        ConversationToolReviewReceipt,
    },
    turn::{
        ConversationCheckpointChannel, ConversationToolContinuationStart, ConversationTurnOutcome,
        ConversationTurnSource, ConversationTurnStart, validate_outcome,
    },
};

const CANCELLATION_KIND: &str = "marlin.conversation.cancellation.v1";
/// Raw JSON journal bodies, including escaping and completion metadata.
const TURN_PAGE_BODY_BUDGET: NonZeroU32 = NonZeroU32::new(8 * 1024 * 1024).unwrap();

/// Observed retirement outcome of local runtime tasks during turn cancellation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ConversationRetirementStatus {
    Completed,
    TimedOut,
    CleanupUnconfirmed,
}

/// Local Runtime evidence recorded separately from the provider outcome.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConversationCancellationEvidence {
    pub status: ConversationRetirementStatus,
    pub cancellation_requested: bool,
    pub tracker_closed: bool,
    pub timeout_ms: Option<u64>,
    pub tracked_tasks_at_shutdown: u64,
    pub remaining_tasks: u64,
}

impl ConversationCancellationEvidence {
    pub fn completed(&self) -> bool {
        self.status == ConversationRetirementStatus::Completed
    }

    fn validate(&self) -> Result<(), ConversationJournalError> {
        if !self.tracker_closed || (self.completed() && self.remaining_tasks != 0) {
            return Err(invalid());
        }
        Ok(())
    }
}

/// Decoded committed event belonging to one conversation turn.
#[derive(Debug)]
pub enum ConversationEvent {
    Started(ConversationTurnSource),
    Checkpoint {
        channel: ConversationCheckpointChannel,
        text: String,
    },
    Outcome(ConversationTurnOutcome),
    ToolReview(ConversationToolReviewReceipt),
    ToolExecutionClaim(ConversationToolReviewReceipt),
    ToolResults(ConversationToolResultsReceipt),
}

/// Committed conversation event paired with its storage cursor.
#[derive(Debug)]
pub struct ConversationEventEntry {
    pub cursor: SessionEventCursor,
    pub event: ConversationEvent,
}

/// Coarse lifecycle state derived from the latest event header of a turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConversationTailState {
    Unfinished,
    Finished,
    Uncertain,
    ToolContinuationPending,
}

/// The latest committed conversation position, without transcript payloads.
#[derive(Debug)]
pub struct ConversationTail {
    pub turn: ConversationTurnId,
    pub event_id: EventId,
    pub state: ConversationTailState,
}

/// Read-only view for querying committed conversation turns, tails, and cancellation evidence.
#[derive(Clone)]
pub struct ConversationEventReader<S> {
    storage: S,
    project: ProjectId,
    session: SessionId,
    agent: AgentId,
}

impl<S: SessionEventStore> ConversationEventReader<S> {
    pub fn new(storage: S, project: ProjectId, session: SessionId, agent: AgentId) -> Self {
        Self {
            storage,
            project,
            session,
            agent,
        }
    }

    /// Retain the first observation at each strength. A completed observation
    /// supersedes incomplete evidence, including out-of-order writes. Return
    /// the stored observation so a retry can report the same evidence.
    pub async fn record_cancellation(
        &self,
        id: ConversationTurnId,
        evidence: &ConversationCancellationEvidence,
        created_at_unix_ms: i64,
    ) -> Result<ConversationCancellationEvidence, ConversationJournalError> {
        evidence.validate()?;
        let event = SessionEventRecord {
            project_id: self.project.clone(),
            session_id: self.session.clone(),
            agent_id: self.agent.clone(),
            turn_id: cancellation_key(id)?,
            event_id: cancellation_event_id(evidence.completed())?,
            event_kind: marlin_agent_storage::SessionEventKind::new(CANCELLATION_KIND)?,
            causality_parent_event_id: Some(id.start_event_id()?),
            body: serde_json::to_vec(evidence)?,
            created_at_unix_ms,
        };
        match self.storage.append_session_event(event).await {
            Ok(()) if evidence.completed() => Ok(evidence.clone()),
            Ok(()) => self.cancellation_evidence(id).await?.ok_or_else(invalid),
            Err(error @ StorageError::DuplicateSessionEvent { .. }) => self
                .cancellation_evidence(id)
                .await?
                .filter(|stored| !evidence.completed() || stored.completed())
                .ok_or_else(|| error.into()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn cancellation_evidence(
        &self,
        id: ConversationTurnId,
    ) -> Result<Option<ConversationCancellationEvidence>, ConversationJournalError> {
        let turn = cancellation_key(id)?;
        // Completed sorts before incomplete. One read chooses the strongest observation.
        let request = SessionEventPageRequest::new(
            self.project.clone(),
            self.session.clone(),
            StoragePageLimit::new(1)?,
        )
        .within_turn_after(
            SessionEventCursor::new(turn.clone(), EventId::new("\0")?),
            TURN_PAGE_BODY_BUDGET,
        );
        let mut page = self.storage.list_session_events_page(request).await?;
        if page.items.len() > 1 {
            return Err(invalid());
        }
        let Some(record) = page.items.pop() else {
            return Ok(None);
        };
        if record.project_id != self.project
            || record.session_id != self.session
            || record.turn_id != turn
        {
            return Err(invalid());
        }
        let completed = record.event_id == cancellation_event_id(true)?;
        if record.agent_id != self.agent
            || record.event_id != cancellation_event_id(completed)?
            || record.event_kind != CANCELLATION_KIND
            || record.causality_parent_event_id != Some(id.start_event_id()?)
        {
            return Err(invalid());
        }
        let evidence: ConversationCancellationEvidence = serde_json::from_slice(&record.body)?;
        evidence.validate()?;
        if evidence.completed() != completed {
            return Err(invalid());
        }
        Ok(Some(evidence))
    }

    pub async fn committed_outcome(
        &self,
        id: ConversationTurnId,
    ) -> Result<Option<ConversationTurnOutcome>, ConversationJournalError> {
        let after = SessionEventCursor::new(id.storage_id()?, id.checkpoint_event_id(u64::MAX)?);
        let mut entries = self
            .page(id, Some(after), StoragePageLimit::new(1)?)
            .await?;
        match entries.pop().map(|entry| entry.event) {
            Some(ConversationEvent::Outcome(outcome)) => Ok(Some(outcome)),
            Some(_) => Err(invalid()),
            None => Ok(None),
        }
    }

    pub async fn has_committed_start(
        &self,
        id: ConversationTurnId,
    ) -> Result<bool, ConversationJournalError> {
        Ok(self
            .resolve_cursor(id, id.start_event_id()?)
            .await?
            .is_some())
    }

    /// Seek the conversation tail without scanning the transcript or loading event bodies.
    pub async fn latest_turn(&self) -> Result<Option<ConversationTail>, ConversationJournalError> {
        // Numeric conversation keys sort before the first key past `conversation:`.
        // Submission claims use `conversation-submission:` and are outside the range.
        let from = TurnId::new(TURN_PREFIX)?;
        let before = TurnId::new("conversation;")?;
        self.tail_in_range(&from, &before).await
    }

    /// Seek the last committed event header of this turn, even after later turns start.
    pub async fn turn_tail(
        &self,
        id: ConversationTurnId,
    ) -> Result<Option<ConversationTail>, ConversationJournalError> {
        let from = id.storage_id()?;
        // Conversation keys are fixed-width decimal. This exclusive upper bound
        // follows this key and precedes every later ordinal, including at u64::MAX.
        let before = TurnId::new(format!("{}:", from.as_str()))?;
        self.tail_in_range(&from, &before).await
    }

    async fn tail_in_range(
        &self,
        from: &TurnId,
        before: &TurnId,
    ) -> Result<Option<ConversationTail>, ConversationJournalError> {
        let Some(header) = self
            .storage
            .latest_session_event_header(&self.project, &self.session, from, before)
            .await?
        else {
            return Ok(None);
        };
        if header.agent_id != self.agent
            || header.cursor.turn_id() < from
            || header.cursor.turn_id() >= before
        {
            return Err(invalid());
        }
        let turn =
            ConversationTurnId::from_storage_id(header.cursor.turn_id()).ok_or_else(invalid)?;
        let event_id = header.cursor.event_id();
        let start = turn.start_event_id()?;
        let state = match header.event_kind.as_str() {
            REVIEW_KIND
                if *event_id == turn.review_event_id()?
                    && header.causality_parent_event_id == Some(turn.finish_event_id()?) =>
            {
                let review = self
                    .resolve_cursor(turn, event_id.clone())
                    .await?
                    .ok_or_else(invalid)?;
                match review.event {
                    ConversationEvent::ToolReview(receipt)
                        if receipt.decision() == ConversationToolReviewDecision::Reject =>
                    {
                        ConversationTailState::ToolContinuationPending
                    }
                    ConversationEvent::ToolReview(_) => ConversationTailState::Uncertain,
                    _ => return Err(invalid()),
                }
            }
            CLAIM_KIND
                if *event_id == turn.claim_event_id()?
                    && header.causality_parent_event_id == Some(turn.review_event_id()?) =>
            {
                ConversationTailState::Uncertain
            }
            RESULTS_KIND
                if *event_id == turn.tool_results_event_id()?
                    && header.causality_parent_event_id == Some(turn.claim_event_id()?) =>
            {
                ConversationTailState::ToolContinuationPending
            }
            START_KIND | TOOL_CONTINUATION_START_KIND
                if *event_id == start && header.causality_parent_event_id.is_none() =>
            {
                ConversationTailState::Unfinished
            }
            kind if header.causality_parent_event_id.as_ref() == Some(&start) => match kind {
                END_KIND if *event_id == turn.finish_event_id()? => ConversationTailState::Finished,
                UNCERTAIN_KIND if *event_id == turn.uncertain_event_id()? => {
                    ConversationTailState::Uncertain
                }
                CHECKPOINT_KIND | THINKING_CHECKPOINT_KIND
                    if checkpoint_sequence(turn, event_id).is_some() =>
                {
                    ConversationTailState::Unfinished
                }
                _ => return Err(invalid()),
            },
            _ => return Err(invalid()),
        };
        Ok(Some(ConversationTail {
            turn,
            event_id: event_id.clone(),
            state,
        }))
    }

    /// Resolve a committed submission by its unique Session journal key.
    pub async fn resolve_submission(
        &self,
        submission: &ConversationSubmissionId,
        user_text: &str,
        after_turn: u64,
    ) -> Result<Option<ConversationTurnId>, ConversationJournalError> {
        let turn = submission.record_turn()?;
        let event = EventId::new("submission")?;
        let request = SessionEventPageRequest::new(
            self.project.clone(),
            self.session.clone(),
            StoragePageLimit::new(1)?,
        )
        .within_turn_after(
            SessionEventCursor::new(turn.clone(), EventId::new("\0")?),
            TURN_PAGE_BODY_BUDGET,
        );
        let mut page = self.storage.list_session_events_page(request).await?;
        let Some(record) = take_single_record(&mut page.items)? else {
            return Ok(None);
        };
        let id = self.decode_submission_turn(&turn, &event, record)?;
        let start = self.resolve_cursor(id, id.start_event_id()?).await?;
        verify_submission_start(id, start, user_text, after_turn).map(Some)
    }

    fn decode_submission_turn(
        &self,
        turn: &TurnId,
        event: &EventId,
        record: SessionEventRecord,
    ) -> Result<ConversationTurnId, ConversationJournalError> {
        if record.project_id != self.project
            || record.session_id != self.session
            || record.turn_id != *turn
            || record.event_id != *event
            || record.agent_id != self.agent
            || record.event_kind != SUBMISSION_KIND
            || record.causality_parent_event_id.is_some()
        {
            return Err(invalid());
        }
        Ok(serde_json::from_slice(&record.body)?)
    }

    /// Resolve a supplied cursor against a committed event in this turn.
    pub async fn resolve_cursor(
        &self,
        id: ConversationTurnId,
        event_id: EventId,
    ) -> Result<Option<ConversationEventEntry>, ConversationJournalError> {
        let Some(lower) = cursor_lower_bound(id, &event_id)? else {
            return Ok(None);
        };
        let after = SessionEventCursor::new(id.storage_id()?, lower);
        Ok(self
            .page(id, Some(after), StoragePageLimit::new(1)?)
            .await?
            .into_iter()
            .find(|entry| entry.cursor.event_id() == &event_id))
    }

    /// Read a bounded, exclusive page within one conversation turn.
    pub async fn page(
        &self,
        id: ConversationTurnId,
        after: Option<SessionEventCursor>,
        limit: StoragePageLimit,
    ) -> Result<Vec<ConversationEventEntry>, ConversationJournalError> {
        let turn = id.storage_id()?;
        let mut cursor =
            after.unwrap_or(SessionEventCursor::new(turn.clone(), EventId::new("\0")?));
        if cursor.turn_id() != &turn {
            return Err(invalid());
        }
        let request =
            SessionEventPageRequest::new(self.project.clone(), self.session.clone(), limit)
                .within_turn_after(cursor.clone(), TURN_PAGE_BODY_BUDGET);
        let page = self.storage.list_session_events_page(request).await?;
        if page.items.len() > limit.get() {
            return Err(invalid());
        }
        let mut entries = Vec::new();
        let mut remaining = TURN_PAGE_BODY_BUDGET.get() as usize;
        for record in page.items {
            if record.project_id != self.project
                || record.session_id != self.session
                || record.turn_id != turn
                || (&record.turn_id, &record.event_id) <= (cursor.turn_id(), cursor.event_id())
            {
                return Err(invalid());
            }
            if record.agent_id != self.agent {
                return Err(invalid());
            }
            remaining = remaining
                .checked_sub(record.body.len())
                .ok_or_else(invalid)?;
            let event = decode_event(id, &record)?;
            cursor = SessionEventCursor::from_record(&record);
            entries.push(ConversationEventEntry {
                cursor: cursor.clone(),
                event,
            });
        }
        Ok(entries)
    }
}

fn take_single_record(
    items: &mut Vec<SessionEventRecord>,
) -> Result<Option<SessionEventRecord>, ConversationJournalError> {
    if items.len() > 1 {
        return Err(invalid());
    }
    Ok(items.pop())
}

fn verify_submission_start(
    id: ConversationTurnId,
    entry: Option<ConversationEventEntry>,
    user_text: &str,
    after_turn: u64,
) -> Result<ConversationTurnId, ConversationJournalError> {
    let Some(ConversationEvent::Started(start)) = entry.map(|entry| entry.event) else {
        return Err(invalid());
    };
    let expected_after = id.get().checked_sub(1).ok_or_else(invalid)?;
    if start.user_text() != Some(user_text) || expected_after != after_turn {
        return Err(ConversationJournalError::SubmissionConflict);
    }
    Ok(id)
}

fn cursor_lower_bound(
    id: ConversationTurnId,
    event_id: &EventId,
) -> Result<Option<EventId>, ConversationJournalError> {
    let lower = if *event_id == id.start_event_id()? {
        EventId::new("\0")?
    } else if *event_id == id.finish_event_id()? || *event_id == id.uncertain_event_id()? {
        EventId::new(format!("{TURN_PREFIX}{:020}:01", id.get()))?
    } else if *event_id == id.review_event_id()? {
        id.finish_event_id()?
    } else if *event_id == id.claim_event_id()? {
        id.review_event_id()?
    } else if *event_id == id.tool_results_event_id()? {
        id.claim_event_id()?
    } else {
        let Some(sequence) = checkpoint_sequence(id, event_id) else {
            return Ok(None);
        };
        if sequence == 1 {
            id.start_event_id()?
        } else {
            id.checkpoint_event_id(sequence - 1)?
        }
    };
    Ok(Some(lower))
}

pub(super) fn decode_event(
    id: ConversationTurnId,
    record: &SessionEventRecord,
) -> Result<ConversationEvent, ConversationJournalError> {
    if record.turn_id != id.storage_id()? {
        return Err(invalid());
    }
    let start_id = id.start_event_id()?;
    if record.event_kind == START_KIND
        && record.event_id == start_id
        && record.causality_parent_event_id.is_none()
    {
        let start: ConversationTurnStart = serde_json::from_slice(&record.body)?;
        start
            .endpoint
            .validate_contract()
            .map_err(|error| ConversationJournalError::InvalidEvent(error.to_string()))?;
        if start.user_text.trim().is_empty() {
            return Err(invalid());
        }
        return Ok(ConversationEvent::Started(ConversationTurnSource::User(
            start,
        )));
    }
    if record.event_kind == TOOL_CONTINUATION_START_KIND
        && record.event_id == start_id
        && record.causality_parent_event_id.is_none()
    {
        let start: ConversationToolContinuationStart = serde_json::from_slice(&record.body)?;
        start
            .endpoint
            .validate_contract()
            .map_err(|error| ConversationJournalError::InvalidEvent(error.to_string()))?;
        if start.source.session() != &record.session_id || start.source.turn() >= id {
            return Err(invalid());
        }
        return Ok(ConversationEvent::Started(
            ConversationTurnSource::ToolResults(start),
        ));
    }
    if record.event_kind == REVIEW_KIND
        && record.event_id == id.review_event_id()?
        && record.causality_parent_event_id == Some(id.finish_event_id()?)
    {
        let receipt: ConversationToolReviewReceipt = serde_json::from_slice(&record.body)?;
        if receipt.key().turn() != id || receipt.key().session() != &record.session_id {
            return Err(invalid());
        }
        return Ok(ConversationEvent::ToolReview(receipt));
    }
    if record.event_kind == CLAIM_KIND
        && record.event_id == id.claim_event_id()?
        && record.causality_parent_event_id == Some(id.review_event_id()?)
    {
        let receipt: ConversationToolReviewReceipt = serde_json::from_slice(&record.body)?;
        if receipt.key().turn() != id || receipt.key().session() != &record.session_id {
            return Err(invalid());
        }
        return Ok(ConversationEvent::ToolExecutionClaim(receipt));
    }
    if record.event_kind == RESULTS_KIND
        && record.event_id == id.tool_results_event_id()?
        && record.causality_parent_event_id == Some(id.claim_event_id()?)
    {
        let receipt: ConversationToolResultsReceipt = serde_json::from_slice(&record.body)?;
        if receipt.key().turn() != id || receipt.key().session() != &record.session_id {
            return Err(invalid());
        }
        return Ok(ConversationEvent::ToolResults(receipt));
    }
    if record.causality_parent_event_id != Some(start_id) {
        return Err(invalid());
    }
    match record.event_kind.as_str() {
        CHECKPOINT_KIND | THINKING_CHECKPOINT_KIND => {
            checkpoint_sequence(id, &record.event_id).ok_or_else(invalid)?;
            let text: String = serde_json::from_slice(&record.body)?;
            if text.is_empty() || text.len() > MAX_CHECKPOINT_BYTES {
                return Err(invalid());
            }
            let channel = if record.event_kind == CHECKPOINT_KIND {
                ConversationCheckpointChannel::Text
            } else {
                ConversationCheckpointChannel::Thinking
            };
            Ok(ConversationEvent::Checkpoint { channel, text })
        }
        END_KIND if record.event_id == id.finish_event_id()? => {
            let outcome = serde_json::from_slice(&record.body)?;
            validate_outcome(&outcome)?;
            if matches!(outcome, ConversationTurnOutcome::Uncertain { .. }) {
                return Err(invalid());
            }
            Ok(ConversationEvent::Outcome(outcome))
        }
        UNCERTAIN_KIND if record.event_id == id.uncertain_event_id()? => Ok(
            ConversationEvent::Outcome(ConversationTurnOutcome::Uncertain {
                reason: serde_json::from_slice(&record.body)?,
            }),
        ),
        _ => Err(invalid()),
    }
}

fn checkpoint_sequence(turn: ConversationTurnId, event: &EventId) -> Option<u64> {
    let sequence = event
        .as_str()
        .rsplit(':')
        .next()?
        .parse::<NonZeroU64>()
        .ok()?
        .get();
    (turn.checkpoint_event_id(sequence).ok().as_ref() == Some(event)).then_some(sequence)
}

fn invalid() -> ConversationJournalError {
    ConversationJournalError::InvalidEvent("invalid conversation event page".into())
}

fn cancellation_key(id: ConversationTurnId) -> Result<TurnId, StorageError> {
    TurnId::new(format!("conversation-cancellation:{:020}", id.get()))
}

fn cancellation_event_id(completed: bool) -> Result<EventId, StorageError> {
    EventId::new(if completed { "completed" } else { "incomplete" })
}
