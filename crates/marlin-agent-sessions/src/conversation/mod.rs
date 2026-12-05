// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Ordered conversation turns over the runtime-owned session event store.

mod events;
mod ids;
mod journal;
mod tool_review;
mod tool_types;
mod turn;

pub use events::{
    ConversationCancellationEvidence, ConversationEvent, ConversationEventEntry,
    ConversationEventReader, ConversationRetirementStatus, ConversationTail, ConversationTailState,
};
pub use ids::{
    CONVERSATION_MAX_CHECKPOINT_SEGMENTS, ConversationJournalError, ConversationSubmissionId,
    ConversationTurnId,
};
pub use journal::{ConversationJournal, ConversationJournalScope};
pub use tool_types::{
    ConversationToolCallResult, ConversationToolExecutionClaim, ConversationToolRequestKey,
    ConversationToolResultOutcome, ConversationToolResultsReceipt, ConversationToolReviewDecision,
    ConversationToolReviewReceipt, ConversationToolReviewRequest, ConversationToolReviewStatus,
};
pub use turn::{
    ConversationCheckpointChannel, ConversationCheckpointSpan, ConversationPendingToolRequest,
    ConversationTerminalObservation, ConversationToolContinuationStart, ConversationTurn,
    ConversationTurnOutcome, ConversationTurnSource, ConversationTurnStart,
    ConversationUncertaintyReason,
};
