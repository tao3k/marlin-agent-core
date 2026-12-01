// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed render request types, slot renderer traits, and host list/input state.

use super::geometry::{Extent, resolve_choice};
use marlin_agent_ui::{UiComponentId, UiContent, UiElement, UiTheme, UiTone};
use ratatui::layout::Rect;
use std::collections::VecDeque;
use std::ops::Range;

/// Terminal cursor cell coordinates returned by prompt rendering.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CursorPosition {
    pub x: u16,
    pub y: u16,
}

/// Runtime values for generic presentation and scrolling.
pub struct UiRenderInputs<'a> {
    pub theme: &'a UiTheme,
    pub offset: &'a dyn Fn(&UiComponentId) -> usize,
    pub facts: &'a dyn Fn(&UiComponentId) -> bool,
    pub extent: &'a dyn Fn(&UiComponentId) -> Extent,
    pub bindings: &'a [(&'a str, &'a str)],
}

/// Inputs for painting a one-line prompt template with a trailing editable field.
#[derive(Clone, Copy)]
pub struct UiPromptRenderRequest<'a> {
    pub area: Rect,
    pub element: &'a UiElement,
    pub inputs: &'a UiRenderInputs<'a>,
    pub field: &'a str,
    pub value: &'a str,
}

/// Inputs for painting a declarative UI tree with a theme.
#[derive(Clone, Copy)]
pub struct UiThemeRenderRequest<'a> {
    pub area: Rect,
    pub element: &'a UiElement,
    pub theme: &'a UiTheme,
}

/// Inputs for painting a declarative UI tree with runtime facts and bindings.
#[derive(Clone, Copy)]
pub struct UiTreeRenderRequest<'a> {
    pub area: Rect,
    pub element: &'a UiElement,
    pub inputs: &'a UiRenderInputs<'a>,
}

/// Inputs passed to [`UiSlotRenderer::render`].
#[derive(Clone, Copy)]
pub struct UiSlotRenderRequest<'a> {
    pub area: Rect,
    pub source: &'a marlin_agent_ui::UiSlotSource,
    pub field_template: Option<&'a UiElement>,
    pub inputs: &'a UiRenderInputs<'a>,
    pub skip: usize,
}

/// Inputs passed to [`UiSlotRenderer::list`].
#[derive(Clone, Copy)]
pub struct UiSlotListRequest<'a> {
    pub area: Rect,
    pub element: &'a UiElement,
    pub inputs: &'a UiRenderInputs<'a>,
    pub skip: usize,
}

/// Host data bound to a Scheme-declared slot, independent of its placement.
pub trait UiSlotRenderer {
    /// Bind a Scheme-authored subtree and its current viewport offset.
    fn tree(&self, _source: &marlin_agent_ui::UiSlotSource) -> Option<(&UiElement, usize)> {
        None
    }

    fn list_state(&self) -> Option<&std::cell::RefCell<UiListState>> {
        None
    }

    fn render(&mut self, frame: &mut ratatui::Frame<'_>, request: UiSlotRenderRequest<'_>);

    /// Render a host-provided editor at a Scheme-declared input node.
    fn input(
        &mut self,
        _frame: &mut ratatui::Frame<'_>,
        _area: Rect,
        _element: &UiElement,
        _inputs: &UiRenderInputs<'_>,
    ) {
    }

    /// Bind dynamic list data to a declarative list node.
    fn list(&mut self, _frame: &mut ratatui::Frame<'_>, _request: UiSlotListRequest<'_>) {}
}

/// One host-provided row and the named values used by its Scheme template.
pub struct UiListRow<'a> {
    /// Stable identity for hit testing; rows without an identity are display-only.
    pub key: Option<UiComponentId>,
    pub bindings: Vec<(&'a str, std::borrow::Cow<'a, str>)>,
}

/// Host data needed to evaluate a declarative list window.
#[derive(Clone, Copy)]
pub struct UiListData<'a> {
    pub count: usize,
    pub selected: Option<usize>,
    pub extent: &'a dyn Fn(&UiComponentId) -> Extent,
    pub facts: &'a dyn Fn(&UiComponentId) -> bool,
    pub bindings: &'a [(&'a str, &'a str)],
}

/// Frame-independent offsets for Scheme-declared lists, bounded per session.
#[derive(Default)]
pub struct UiListState {
    offsets: VecDeque<(UiComponentId, u16)>,
    pub(super) hits: Vec<UiListHit>,
}

/// One painted row, identified independently of its current list position.
pub struct UiListHit {
    pub list: UiComponentId,
    pub selects_command: bool,
    pub key: UiComponentId,
    pub area: Rect,
}

impl UiListState {
    /// Discard geometry from the previous painted frame.
    pub fn begin_frame(&mut self) {
        self.hits.clear();
    }

    /// Resolve only a row actually painted in the current frame.
    pub fn hit(&self, x: u16, y: u16) -> Option<&UiListHit> {
        self.hits.iter().rev().find(|hit| {
            x >= hit.area.x && x < hit.area.right() && y >= hit.area.y && y < hit.area.bottom()
        })
    }

    pub(super) fn get(&self, id: &UiComponentId) -> u16 {
        self.offsets
            .iter()
            .find_map(|(key, offset)| (key == id).then_some(*offset))
            .unwrap_or(0)
    }

    pub(super) fn set(&mut self, id: &UiComponentId, offset: u16) {
        if let Some(index) = self.offsets.iter().position(|(key, _)| key == id) {
            self.offsets.remove(index);
        } else if self.offsets.len() == 64 {
            self.offsets.pop_front();
        }
        self.offsets.push_back((id.clone(), offset));
    }
}

/// Inputs for painting a bounded window of a declarative list.
#[derive(Clone, Copy)]
pub struct UiListRenderRequest<'a> {
    pub area: Rect,
    pub template: &'a UiElement,
    pub theme: &'a UiTheme,
    pub data: UiListData<'a>,
}

/// Inputs for painting bounded host content inside a Scheme-selected container.
#[derive(Clone, Copy)]
pub struct UiContentRenderRequest<'a> {
    pub area: Rect,
    pub content: &'a [UiContent],
    pub field_template: &'a UiElement,
    pub inputs: &'a UiRenderInputs<'a>,
    pub scroll: usize,
}

/// Inputs for painting an admitted input component.
#[derive(Clone, Copy)]
pub struct UiInputRenderRequest<'a> {
    pub area: Rect,
    pub element: &'a UiElement,
    pub inputs: &'a UiRenderInputs<'a>,
    pub show_cursor: bool,
}

/// Visible input rows, cursor, and selected cell spans in row order.
#[derive(Debug, PartialEq, Eq)]
pub struct UiInputValue {
    pub rows: Vec<String>,
    pub cursor: (u16, u16),
    pub selection: Vec<(u16, Range<u16>)>,
    pub marks: Vec<UiInputMark>,
}

/// A cell annotation that occupies one complete visual grapheme.
#[derive(Debug, PartialEq, Eq)]
pub struct UiInputMark {
    pub row: u16,
    pub column: u16,
    pub cells: u16,
    pub label: char,
    pub tone: UiTone,
}

impl From<(Vec<String>, (u16, u16))> for UiInputValue {
    fn from((rows, cursor): (Vec<String>, (u16, u16))) -> Self {
        Self {
            rows,
            cursor,
            selection: Vec::new(),
            marks: Vec::new(),
        }
    }
}

#[derive(Default)]
pub(crate) struct InputInsets {
    pub(crate) border: u16,
    trailing: u16,
}

impl InputInsets {
    pub(crate) fn text_width(&self, width: u16, bordered: bool) -> u16 {
        let inside = width.saturating_sub(if bordered { self.border } else { 0 });
        inside - adornment_width(self.trailing, inside)
    }
}

pub(super) fn adornment_width(cells: u16, width: u16) -> u16 {
    cells.min(width / 3)
}

/// Find the selected input and measure the space reserved around its value.
pub(crate) fn input_insets(
    element: &UiElement,
    facts: &dyn Fn(&UiComponentId) -> bool,
) -> Option<InputInsets> {
    match element {
        UiElement::Input {
            bordered, trailing, ..
        } => Some(InputInsets {
            border: if *bordered { 2 } else { 0 },
            trailing: trailing.as_ref().map_or(0, |adornment| adornment.cells),
        }),
        UiElement::Choice { .. } => input_insets(resolve_choice(element, facts), facts),
        UiElement::Panel {
            border_tone, child, ..
        } => input_insets(child, facts).map(|mut insets| {
            insets.border = insets
                .border
                .saturating_add(if border_tone.is_some() { 2 } else { 0 });
            insets
        }),
        UiElement::Sized { child, .. }
        | UiElement::Region { child, .. }
        | UiElement::List { child, .. } => input_insets(child, facts),
        UiElement::Rows(children) | UiElement::Columns(children) => {
            children.iter().find_map(|child| input_insets(child, facts))
        }
        UiElement::Text(_)
        | UiElement::Template { .. }
        | UiElement::Prompt { .. }
        | UiElement::Slot(_)
        | UiElement::Bar { .. } => None,
    }
}
