// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Top-level TUI process entry, startup wiring, terminal custody, and main event loop.

mod entry;
mod event_loop;
#[cfg(feature = "linked-ui")]
mod git_context;
mod input_dispatch;
mod startup;
mod terminal_owner;

pub use entry::run_cli;
