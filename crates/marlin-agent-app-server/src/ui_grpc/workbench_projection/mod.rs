// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Exhaustive projection between canonical `marlin-agent-ui` IR types and `marlin.ui.v1` wire types.

mod elements;
mod model;
mod snapshot;

pub use elements::project_ui_element_to_proto;
pub use model::{
    project_ui_command_to_proto, project_ui_frame_to_proto, project_ui_key_binding_to_proto,
    project_ui_layout_to_proto, project_ui_region_to_proto, project_ui_theme_to_proto,
    project_ui_transient_to_proto,
};
pub use snapshot::{
    WorkbenchSnapshotProjectionRequest, decode_dispatch_ui_event, project_ui_intent_to_proto,
    project_ui_workbench_to_snapshot,
};
