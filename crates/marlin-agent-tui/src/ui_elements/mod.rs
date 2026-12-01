// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Generic Ratatui mapping for admitted Scheme UI elements.

mod core;
mod geometry;
mod org_style;
mod requests;
mod widgets;

pub use core::{
    render_element, render_overlay_element, render_prompt, render_template, render_with_facts,
    render_with_regions, render_with_scroll, render_with_slots,
};
pub(crate) use core::{fits_area, fits_width, inline_text};
pub use geometry::{
    Extent, HitRegion, RegionExtents, UiLayoutRequest, hit_test, hit_test_command, hit_test_scroll,
    layout_regions, layout_regions_with_facts, layout_regions_with_scroll, region_extent,
    resolve_choice, resolve_size,
};
pub(crate) use org_style::tone_color;
use org_style::{background_color, style_structured_org_line, terminal_text};
pub(crate) use requests::{InputInsets, input_insets};
use requests::adornment_width;
pub use requests::{
    CursorPosition, UiContentRenderRequest, UiInputMark, UiInputRenderRequest, UiInputValue,
    UiListData, UiListHit, UiListRenderRequest, UiListRow, UiListState, UiPromptRenderRequest,
    UiRenderInputs, UiSlotListRequest, UiSlotRenderRequest, UiSlotRenderer, UiThemeRenderRequest,
    UiTreeRenderRequest,
};
pub use widgets::{UiContentSlot, render_content, render_input, render_list};
