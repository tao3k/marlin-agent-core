// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::path::Path;

use marlin_agent_search_engine::WorkspaceSearchIndex;

use super::{
    HelmAction, HelmOverlay, HelmParsedInput, HelmSourceKind, SharedSearchIndex, helm_window_area,
    project_helm_ui_element,
};
use crate::ui_elements::render_overlay_element;

mod ascent_tests;
mod dusa_completion_tests;
mod fixtures;
mod index_tests;

use fixtures::{sample_theme, scheme_like_config, wrap_index};
