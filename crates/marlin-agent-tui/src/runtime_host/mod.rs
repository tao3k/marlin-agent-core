// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Host configuration, event queues, scheduling, signals, UI host, and workspace projection.

#[path = "../command.rs"]
pub(crate) mod command;
pub(crate) mod config;
pub(crate) mod event_queue;
pub(crate) mod frame_schedule;
pub(crate) mod prompt_history;
pub(crate) mod signals;
pub(crate) mod ui_host;
pub(crate) mod workspace;

pub(crate) use command::{Command, EnvrcCommand};
pub(crate) use config::{Config, SessionConfig, TuiUiPackageConfig};
pub(crate) use event_queue::{QueuedReply, Reply, ReplyError, ReplySender, reply_channel};
pub(crate) use frame_schedule::FrameSchedule;
pub(crate) use prompt_history::{HistorySearch, PromptHistory};
pub(crate) use signals::SignalMonitor;
pub(crate) use ui_host::{KeySequenceState, UiHost, UiKeyAction};
pub(crate) use workspace::{WorkspaceStatus, parse_query};
