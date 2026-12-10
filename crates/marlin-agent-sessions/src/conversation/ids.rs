// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Conversation journal identifiers, event kind constants, and error types.

use std::{error::Error, fmt};

use marlin_agent_storage::{EventId, StorageError, TurnId};
use serde::{Deserialize, Serialize};

pub(super) const TURN_PREFIX: &str = "conversation:";
pub(super) const START_KIND: &str = "marlin.conversation.turn.started.v1";
pub(super) const TOOL_CONTINUATION_START_KIND: &str =
    "marlin.conversation.turn.tool-continuation.v1";
pub(super) const END_KIND: &str = "marlin.conversation.turn.finished.v1";
pub(super) const CHECKPOINT_KIND: &str = "marlin.conversation.turn.checkpoint.v1";
pub(super) const THINKING_CHECKPOINT_KIND: &str = "marlin.conversation.turn.thinking-checkpoint.v1";
pub(super) const UNCERTAIN_KIND: &str = "marlin.conversation.turn.uncertain.v1";
pub(super) const SUBMISSION_KIND: &str = "marlin.conversation.submission.v1";
pub(super) const REVIEW_KIND: &str = "marlin.conversation.tool.review.v1";
pub(super) const CLAIM_KIND: &str = "marlin.conversation.tool.claim.v1";
pub(super) const RESULTS_KIND: &str = "marlin.conversation.tool.results.v1";

pub(super) const MAX_CHECKPOINT_BYTES: usize = 128 * 1024;
pub(super) const MAX_RESULTS_BODY_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_RESULT_TEXT_BYTES: usize = 1024 * 1024;

/// Maximum contiguous channel runs in one recorded turn.
pub const CONVERSATION_MAX_CHECKPOINT_SEGMENTS: usize = 4096;

/// Ordinal in a single conversation, encoded as a fixed-width storage key.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct ConversationTurnId(pub(super) u64);

/// Client-generated identity of one submission, scoped to a project and Session.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct ConversationSubmissionId(String);

impl ConversationSubmissionId {
    pub fn new(value: String) -> Option<Self> {
        (!value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
        .then_some(Self(value))
    }

    pub(super) fn record_turn(&self) -> Result<TurnId, StorageError> {
        TurnId::new(format!("conversation-submission:{}", self.0))
    }
}

impl ConversationTurnId {
    /// Returns the numeric ordinal, starting at one.
    pub fn get(self) -> u64 {
        self.0
    }

    pub fn from_ordinal(value: std::num::NonZeroU64) -> Self {
        Self(value.get())
    }

    pub(super) fn storage_id(self) -> Result<TurnId, StorageError> {
        TurnId::new(format!("{TURN_PREFIX}{:020}", self.0))
    }

    pub(super) fn from_storage_id(id: &TurnId) -> Option<Self> {
        let value = id.as_str().strip_prefix(TURN_PREFIX)?;
        if value.len() != 20 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        value.parse().ok().map(Self::from_ordinal)
    }

    pub(super) fn start_event_id(self) -> Result<EventId, StorageError> {
        EventId::new(format!("{TURN_PREFIX}{:020}:00-start", self.0))
    }

    pub(super) fn finish_event_id(self) -> Result<EventId, StorageError> {
        EventId::new(format!("{TURN_PREFIX}{:020}:01-finish", self.0))
    }

    pub(super) fn review_event_id(self) -> Result<EventId, StorageError> {
        EventId::new(format!("{TURN_PREFIX}{:020}:02-tool-review", self.0))
    }

    pub(super) fn claim_event_id(self) -> Result<EventId, StorageError> {
        EventId::new(format!("{TURN_PREFIX}{:020}:03-tool-claim", self.0))
    }

    pub(super) fn tool_results_event_id(self) -> Result<EventId, StorageError> {
        EventId::new(format!("{TURN_PREFIX}{:020}:04-tool-results", self.0))
    }

    pub(super) fn uncertain_event_id(self) -> Result<EventId, StorageError> {
        EventId::new(format!("{TURN_PREFIX}{:020}:01-uncertain", self.0))
    }

    pub(super) fn checkpoint_event_id(self, sequence: u64) -> Result<EventId, StorageError> {
        EventId::new(format!(
            "{TURN_PREFIX}{:020}:00-start:chunk:{sequence:020}",
            self.0
        ))
    }
}

/// Storage, validation, or state-transition failure for a conversation journal.
#[derive(Debug)]
pub enum ConversationJournalError {
    Storage(StorageError),
    Encoding(serde_json::Error),
    InvalidEvent(String),
    UnfinishedTurn,
    /// Historical terminal record lacks evidence that remote work retired.
    LegacyOutcomeUnresolved,
    ToolRequestPending,
    StaleTurn,
    SubmissionConflict,
    UnownedTurn,
    WrongActiveTurn,
    OrdinalExhausted,
    ReplayStopped,
    ReplayInconsistent,
}

impl From<StorageError> for ConversationJournalError {
    fn from(value: StorageError) -> Self {
        Self::Storage(value)
    }
}

impl From<serde_json::Error> for ConversationJournalError {
    fn from(value: serde_json::Error) -> Self {
        Self::Encoding(value)
    }
}

impl fmt::Display for ConversationJournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(error) => write!(f, "conversation storage: {error}"),
            Self::Encoding(error) => write!(f, "conversation encoding: {error}"),
            Self::InvalidEvent(error) => write!(f, "invalid conversation event: {error}"),
            Self::UnfinishedTurn => f.write_str("conversation has an unfinished turn"),
            Self::LegacyOutcomeUnresolved => {
                f.write_str("historical failure or cancellation has no remote retirement evidence")
            }
            Self::ToolRequestPending => f.write_str("conversation has a pending tool request"),
            Self::StaleTurn => f.write_str("Session turn cursor is stale"),
            Self::SubmissionConflict => {
                f.write_str("submission ID was already used with different input")
            }
            Self::UnownedTurn => {
                f.write_str("replayed unfinished turn is owned by an unknown process")
            }
            Self::WrongActiveTurn => f.write_str("conversation turn is not active"),
            Self::OrdinalExhausted => f.write_str("conversation ordinal exhausted"),
            Self::ReplayStopped => f.write_str("conversation replay stopped by visitor"),
            Self::ReplayInconsistent => f.write_str(
                "session events changed or were incomplete during replay; reopen the session",
            ),
        }
    }
}

impl Error for ConversationJournalError {}
