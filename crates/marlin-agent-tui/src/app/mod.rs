// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! A terminal client for Marlin's typed model gateway.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

use super::{
    composer::Composer,
    helm::{HelmAction, HelmOverlay},
    input::{InputDecoder, RetryInterruptedRead, TerminalInput, WheelAccumulator},
    runtime_host::{
        Command, EnvrcCommand, HistorySearch, KeySequenceState, PromptHistory, QueuedReply, Reply,
        ReplyError, ReplySender, TuiUiPackageConfig, UiHost, UiKeyAction, WorkspaceStatus,
        parse_query,
    },
    session::{
        ContextBudget, JournalGateway, JournalToolReview, JournalToolReviewOutcome,
        MAX_COMPLETION_HEAP_BYTES, MAX_RESPONSE_BYTES, ModelCatalog, OpenedView, OutputLimit,
        ReplayOutcome, ReplayTurn, RuntimeStreamGateway, SessionBrowser, SessionPageRequestError,
        SharedGateway,
    },
    viewport::Transcript,
};
use marlin_agent_protocol::{
    ModelAlias, ModelEndpoint, ModelGatewayError, ModelGatewayMessage, ModelGatewayMessageRole,
    ModelGatewayRequest, ModelStreamInterruption, user_gateway_message,
};
use marlin_agent_runtime::RuntimeEdgePolicyReceipt;
use marlin_agent_sessions::{ConversationCheckpointChannel, ConversationTurnId};
use marlin_agent_storage::{SessionId, TursoAgentStorage};
use marlin_agent_stream::{
    ModelStreamEvent, ModelStreamingGateway, matches_observed_anthropic_thinking,
};
use marlin_agent_ui::{
    UiBrowseDirection, UiBufferId, UiCommand, UiCommandName, UiContent, UiEvent,
    UiTranscriptPolicy, UiTransientId, UiWorkbench,
};
use termion::event::Key;

#[path = "asp_supervisor.rs"]
pub(crate) mod asp_supervisor;
mod echo_area;
#[path = "editor.rs"]
mod editor;
#[path = "envrc.rs"]
pub(crate) mod envrc;
#[path = "presentation.rs"]
mod presentation;
#[path = "processes.rs"]
mod processes;
#[path = "restore.rs"]
mod restore;
#[path = "runtime_probe.rs"]
pub(crate) mod runtime_probe;
#[path = "state.rs"]
mod state;
#[path = "tool_review.rs"]
pub(crate) mod tool_review;
#[path = "turn.rs"]
mod turn;
#[path = "ui_events.rs"]
pub(crate) mod ui_events;

pub(crate) use presentation::{
    BufferView, GatewayObservation, MessageEvent, MessageSeverity, MessageSource, ModelineActivity,
    publish_error, safe_text,
};
pub(crate) use runtime_probe::RuntimeProbe;
#[cfg(feature = "linked-ui")]
pub(crate) use state::{search_session_id_for, sync_active_search_session};
pub(crate) use state::{
    App, INPUT_QUEUE_ITEMS, MAX_TURN_SEGMENTS, PendingTurn, REPLY_BATCH_LIMIT, REPLY_QUEUE_BYTES,
    REPLY_QUEUE_ITEMS, RUNTIME_EVENT_BATCH_LIMIT,
};
pub(crate) use tool_review::{open_tool_review, poll_tool_review, submit_tool_review};
pub(crate) use ui_events::{
    activate_deferred_command, apply_editor_mode, apply_ui_request, apply_wheel_scroll,
    browse_menu, command_menu_active, exit_reason_for_input_error, handle_helm_input,
    handle_history_search_input, release_interrupted_key_sequence, route_frame_click,
    route_terminal_key, spawn_stdin_reader, stage_ui_package, unexpected_stdin_eof,
};
