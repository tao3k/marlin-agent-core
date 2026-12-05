// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Workspace Magit Git/jj + Lambda Aitia bridge (`magit:*`).

mod bridge;
mod projection;

pub use bridge::WorkspaceMagitBridge;
pub use projection::parse_magit_ui_command;
