// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Terminal user interface for the Marlin model gateway.

#![forbid(dead_code)]

mod app;
mod bootstrap;
mod cli;
mod composer;
mod helm;
mod input;
#[cfg(feature = "linked-ui")]
mod linked_ui;
mod render;
mod runner;
mod runtime_host;
mod session;
pub mod test_window;
pub mod ui_elements;
#[cfg(test)]
#[path = "../tests/unit/ui_fixture.rs"]
mod ui_fixture;
mod viewport;

#[cfg(test)]
#[path = "../tests/unit/harness.rs"]
mod harness;

pub use bootstrap::launch;
pub use runner::run_cli;
