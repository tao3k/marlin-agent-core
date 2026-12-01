// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Shared search index and theme fixtures for Helm source unit tests.

use std::sync::{Arc, RwLock};

use marlin_agent_search_engine::{WorkspaceIndexConfig, WorkspaceSearchIndex};
use marlin_agent_ui::{UiRgb, UiTheme};

use super::SharedSearchIndex;

pub(super) fn wrap_index(index: WorkspaceSearchIndex) -> SharedSearchIndex {
    Arc::new(RwLock::new(index))
}

pub(super) fn scheme_like_config() -> WorkspaceIndexConfig {
    WorkspaceIndexConfig {
        skip_dirs: vec![
            "target".into(),
            ".git".into(),
            ".gerbil".into(),
            "node_modules".into(),
            ".devenv".into(),
            ".direnv".into(),
            "dist".into(),
            "build".into(),
        ],
        max_file_bytes: 2 * 1024 * 1024,
        max_line_matches_per_hit: 6,
        max_line_preview_chars: 220,
        fuzzy_distance: 1,
        enable_tantivy: true,
        enable_file_locator: true,
        enable_rg_regex: true,
    }
}

pub(super) fn sample_theme() -> UiTheme {
    let rgb = |red, green, blue| UiRgb { red, green, blue };
    UiTheme {
        canvas: rgb(40, 44, 52),
        ink: rgb(187, 194, 207),
        bar: rgb(33, 36, 43),
        accent: rgb(81, 175, 239),
        info: rgb(70, 217, 255),
        success: rgb(152, 190, 101),
        warning: rgb(236, 190, 123),
        muted: rgb(91, 98, 104),
    }
}
