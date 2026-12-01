// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Generic Ratatui input and panel mappings.

use super::{
    HitRegion, UiContentRenderRequest, UiInputRenderRequest, UiInputValue, UiListData, UiListHit,
    UiListRenderRequest, UiListRow, UiListState, UiRenderInputs, UiSlotRenderRequest,
    UiSlotRenderer, UiTreeRenderRequest, adornment_width, background_color, fits_width,
    resolve_choice, style_structured_org_line, terminal_text, tone_color,
};
use marlin_agent_ui::{
    UiBarSegment, UiBarSide, UiComponentId, UiContent, UiElement, UiSize, UiTheme, UiTone,
};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

struct MeasuredBarSegment<'a> {
    child: &'a UiElement,
    width: usize,
    selected: bool,
}

fn measure_bar_segments<'a>(
    segments: &'a [UiBarSegment],
    area_width: u16,
    facts: &dyn Fn(&UiComponentId) -> bool,
    bound: &UiRenderInputs<'_>,
) -> (Vec<MeasuredBarSegment<'a>>, usize, usize) {
    let mut measured = Vec::with_capacity(segments.len());
    let mut essential = 0usize;
    let mut essential_right = 0usize;
    for segment in segments {
        let active =
            area_width >= segment.min_width && segment.condition.as_ref().is_none_or(facts);
        let child = resolve_choice(&segment.child, facts);
        let width = if active {
            match child {
                UiElement::Template { spans, .. } => spans
                    .iter()
                    .map(|span| {
                        UnicodeWidthStr::width(
                            super::core::template_text(&span.value, bound, area_width).as_ref(),
                        )
                    })
                    .fold(0usize, usize::saturating_add),
                _ => 0,
            }
        } else {
            0
        };
        let selected = active && segment.priority == 0 && width > 0;
        if selected {
            essential = essential.saturating_add(width);
            if segment.side == UiBarSide::Right {
                essential_right = essential_right.saturating_add(width);
            }
        }
        measured.push(MeasuredBarSegment {
            child,
            width,
            selected,
        });
    }
    (measured, essential, essential_right)
}

fn select_bar_priority_tier(
    priority: u8,
    segments: &[UiBarSegment],
    measured: &mut [MeasuredBarSegment<'_>],
    right_budget: usize,
    remaining: &mut usize,
    right_width: &mut usize,
) {
    for (segment, item) in segments.iter().zip(measured.iter_mut()) {
        let fits_side = segment.side != UiBarSide::Right
            || right_width.saturating_add(item.width) <= right_budget;
        if segment.priority == priority && item.width > 0 && item.width <= *remaining && fits_side {
            item.selected = true;
            *remaining -= item.width;
            if segment.side == UiBarSide::Right {
                *right_width += item.width;
            }
        }
    }
}

fn select_bar_segments(
    segments: &[UiBarSegment],
    measured: &mut [MeasuredBarSegment<'_>],
    area_width: usize,
    right_budget: usize,
    essential: usize,
    essential_right: usize,
) -> usize {
    let mut remaining = area_width.saturating_sub(essential);
    let mut right_width = essential_right.min(area_width);
    for priority in (1..=3).rev() {
        select_bar_priority_tier(
            priority,
            segments,
            measured,
            right_budget,
            &mut remaining,
            &mut right_width,
        );
    }
    right_width
}

fn paint_bar_segments(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    segments: &[UiBarSegment],
    measured: Vec<MeasuredBarSegment<'_>>,
    right_width: usize,
    bound: &UiRenderInputs<'_>,
    hits: &mut Vec<HitRegion>,
) {
    let mut left = 0usize;
    let mut right = usize::from(area.width).saturating_sub(right_width);
    for (segment, item) in segments.iter().zip(measured) {
        if !item.selected {
            continue;
        }
        let (position, cap) = if segment.side == UiBarSide::Left {
            (&mut left, usize::from(area.width).saturating_sub(right_width))
        } else {
            (&mut right, usize::from(area.width))
        };
        let visible = item.width.min(cap.saturating_sub(*position));
        if visible > 0 {
            let rect = Rect::new(area.x + *position as u16, area.y, visible as u16, 1);
            super::render_template(frame, rect, item.child, bound);
            if let Some(command) = &segment.command {
                hits.push(HitRegion::command(command, rect));
            }
            *position += visible;
        }
    }
}

/// Render a bounded flow without assigning meaning to individual segments.
pub(super) fn render_bar(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    element: &UiElement,
    hits: &mut Vec<HitRegion>,
    inputs: &UiRenderInputs<'_>,
) {
    let UiElement::Bar {
        background,
        right_divisor,
        segments,
    } = element
    else {
        return;
    };
    let area = area.intersection(frame.area());
    if area.is_empty() {
        return;
    }
    let right_budget = area.width / (*right_divisor).max(1);
    let facts =
        |id: &UiComponentId| fits_width(id, area.width).unwrap_or_else(|| (inputs.facts)(id));
    let extent = |id: &UiComponentId| {
        if id.as_str() == "bar-right-budget" {
            super::Extent::Cells(right_budget)
        } else {
            (inputs.extent)(id)
        }
    };
    let bound = UiRenderInputs {
        facts: &facts,
        extent: &extent,
        ..*inputs
    };
    let (mut measured, essential, essential_right) =
        measure_bar_segments(segments, area.width, &facts, &bound);
    let right_width = select_bar_segments(
        segments,
        &mut measured,
        usize::from(area.width),
        usize::from(right_budget),
        essential,
        essential_right,
    );
    let style = background_color(*background, inputs.theme)
        .map_or(Style::default(), |color| Style::default().bg(color));
    frame.render_widget(Paragraph::new("").style(style), area);
    paint_bar_segments(frame, area, segments, measured, right_width, &bound, hits);
}

fn inline_width(element: &UiElement, inputs: &UiRenderInputs<'_>, width: u16) -> u16 {
    let UiElement::Template { spans, .. } = element else {
        return 0;
    };
    spans
        .iter()
        .map(|span| {
            UnicodeWidthStr::width(super::core::template_text(&span.value, inputs, width).as_ref())
        })
        .sum::<usize>()
        .min(usize::from(width)) as u16
}

struct ListRenderWindow<'a> {
    area: Rect,
    id: &'a UiComponentId,
    source: &'a marlin_agent_ui::UiListSource,
    child: &'a UiElement,
    theme: &'a UiTheme,
    data: UiListData<'a>,
    selected: Option<usize>,
    start: usize,
    visible: usize,
    saved_offset: u16,
}

fn list_extent_metric(
    key: &UiComponentId,
    count: usize,
    visible: usize,
    selected: Option<usize>,
    saved_offset: u16,
    fallback: &dyn Fn(&UiComponentId) -> super::Extent,
) -> super::Extent {
    let cells = |value: usize| super::Extent::Cells(u16::try_from(value).unwrap_or(u16::MAX));
    match key.as_str() {
        "list-total" => cells(count),
        "list-visible" => cells(visible),
        "list-index" => cells(selected.unwrap_or(0)),
        "list-offset" => super::Extent::Cells(saved_offset),
        _ => fallback(key),
    }
}

fn resolve_list_start(
    offset: &UiSize,
    data: UiListData<'_>,
    visible: usize,
    selected: Option<usize>,
    saved_offset: u16,
) -> usize {
    let metrics = |key: &UiComponentId| {
        list_extent_metric(key, data.count, visible, selected, saved_offset, data.extent)
    };
    let facts = |key: &UiComponentId| match key.as_str() {
        "list-selected" => selected.is_some(),
        _ => (data.facts)(key),
    };
    match super::resolve_size(offset, &metrics, &facts) {
        super::Extent::Cells(value) => usize::from(value).min(data.count.saturating_sub(visible)),
        super::Extent::Flex(_) => 0,
    }
}

fn render_list_row<'a>(
    frame: &mut ratatui::Frame<'_>,
    window: &ListRenderWindow<'_>,
    index: usize,
    row: UiListRow<'a>,
    state: &mut UiListState,
) {
    let line = Rect::new(
        window.area.x,
        window.area.y + (index - window.start) as u16,
        window.area.width,
        1,
    );
    if let Some(key) = row.key {
        state.hits.push(UiListHit {
            list: window.id.clone(),
            selects_command: *window.source == marlin_agent_ui::UiListSource::Candidates,
            key,
            area: line,
        });
    }
    let mut bindings = Vec::with_capacity(row.bindings.len() + window.data.bindings.len());
    bindings.extend(
        row.bindings
            .iter()
            .map(|(key, value)| (*key, value.as_ref())),
    );
    // Row bindings shadow frame bindings, while unrelated frame values
    // remain available to the Scheme-declared row template.
    bindings.extend_from_slice(window.data.bindings);
    let metrics = |key: &UiComponentId| {
        list_extent_metric(
            key,
            window.data.count,
            window.visible,
            window.selected,
            window.saved_offset,
            window.data.extent,
        )
    };
    let facts = |key: &UiComponentId| match key.as_str() {
        "selected" => window.selected == Some(index),
        "list-selected" => window.selected.is_some(),
        _ => (window.data.facts)(key),
    };
    let inputs = UiRenderInputs {
        theme: window.theme,
        offset: &|_| 0,
        facts: &facts,
        extent: &metrics,
        bindings: &bindings,
    };
    super::render_with_facts(
        frame,
        UiTreeRenderRequest {
            area: line,
            element: window.child,
            inputs: &inputs,
        },
        &mut Vec::new(),
    );
}

/// Paint a bounded window of a declarative list, keeping its selection visible.
pub fn render_list<'a>(
    frame: &mut ratatui::Frame<'_>,
    request: UiListRenderRequest<'_>,
    state: &mut UiListState,
    mut row: impl FnMut(usize) -> Option<UiListRow<'a>>,
) {
    let UiElement::List {
        id,
        source,
        offset,
        child,
    } = request.template
    else {
        return;
    };
    state.hits.retain(|hit| &hit.list != id);
    let area = request.area.intersection(frame.area());
    if area.is_empty() {
        return;
    }
    let visible = usize::from(area.height);
    let selected = request.data.selected.filter(|&index| index < request.data.count);
    let saved_offset = state.get(id);
    let start = resolve_list_start(offset, request.data, visible, selected, saved_offset);
    state.set(id, start as u16);
    let window = ListRenderWindow {
        area,
        id,
        source,
        child,
        theme: request.theme,
        data: request.data,
        selected,
        start,
        visible,
        saved_offset,
    };
    for index in start..request.data.count.min(start.saturating_add(visible)) {
        let Some(row) = row(index) else { continue };
        render_list_row(frame, &window, index, row, state);
    }
}

pub(super) fn render_bound_rows(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    element: &UiElement,
    inputs: &UiRenderInputs<'_>,
    state: Option<&std::cell::RefCell<UiListState>>,
    rows: &[marlin_agent_ui::UiListValue],
) {
    let local_state = std::cell::RefCell::new(UiListState::default());
    let mut state = state.unwrap_or(&local_state).borrow_mut();
    render_list(
        frame,
        UiListRenderRequest {
            area,
            template: element,
            theme: inputs.theme,
            data: UiListData {
                count: rows.len(),
                selected: None,
                extent: inputs.extent,
                facts: inputs.facts,
                bindings: inputs.bindings,
            },
        },
        &mut state,
        |index| {
            let row = rows.get(index)?;
            Some(UiListRow {
                key: row.id.clone(),
                bindings: row
                    .fields
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str().into()))
                    .collect(),
            })
        },
    );
}

/// Bind a single host content source to a declarative slot.
pub struct UiContentSlot<'a> {
    pub content: &'a [UiContent],
    pub scroll: usize,
}

impl UiSlotRenderer for UiContentSlot<'_> {
    fn render(&mut self, frame: &mut ratatui::Frame<'_>, request: UiSlotRenderRequest<'_>) {
        if let Some(field_template) = request.field_template {
            render_content(
                frame,
                UiContentRenderRequest {
                    area: request.area,
                    content: self.content,
                    field_template,
                    inputs: request.inputs,
                    scroll: self.scroll.saturating_add(request.skip),
                },
            );
        }
    }
}

/// Paint bounded host content inside a Scheme-selected container.
pub fn render_content(frame: &mut ratatui::Frame<'_>, request: UiContentRenderRequest<'_>) {
    let field_template = resolve_choice(request.field_template, request.inputs.facts);
    let lines: Vec<Line<'static>> = request
        .content
        .iter()
        .map(|item| match item {
            UiContent::Text(text) => Line::from(style_structured_org_line(
                text,
                Style::default().fg(tone_color(
                    marlin_agent_ui::UiTone::Normal,
                    request.inputs.theme,
                )),
                request.inputs.theme,
            )),
            UiContent::Field { label, value } => {
                let UiElement::Template { spans, background } = field_template else {
                    return Line::default();
                };
                let mut bindings = Vec::with_capacity(request.inputs.bindings.len() + 2);
                bindings.extend([("label", label.as_str()), ("value", value.as_str())]);
                bindings.extend_from_slice(request.inputs.bindings);
                let row = UiRenderInputs {
                    bindings: &bindings,
                    ..*request.inputs
                };
                let line = Line::from(
                    spans
                        .iter()
                        .map(|span| {
                            let mut style = Style::default()
                                .fg(tone_color(span.tone, request.inputs.theme));
                            if span.bold {
                                style = style.add_modifier(Modifier::BOLD);
                            }
                            Span::styled(
                                super::core::template_text(&span.value, &row, request.area.width)
                                    .into_owned(),
                                style,
                            )
                        })
                        .collect::<Vec<_>>(),
                );
                match background_color(*background, request.inputs.theme) {
                    Some(color) => line.style(Style::default().bg(color)),
                    None => line,
                }
            }
        })
        .collect();
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((request.scroll.min(u16::MAX as usize) as u16, 0)),
        request.area,
    );
}

fn render_input_frame(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    bordered: bool,
    title: Option<&UiComponentId>,
    active: &UiComponentId,
    inputs: &UiRenderInputs<'_>,
    style: Style,
) -> Rect {
    // A border has no interior in a terminal allocation below three cells.
    if bordered && area.width > 2 && area.height > 2 {
        let title_text = title
            .and_then(|name| {
                inputs
                    .bindings
                    .iter()
                    .find_map(|(key, value)| (*key == name.as_str()).then_some(*value))
            })
            .unwrap_or("");
        let block = Block::default()
            .borders(Borders::ALL)
            .title(terminal_text(title_text).into_owned())
            .border_style(if (inputs.facts)(active) {
                Style::default().fg(tone_color(UiTone::Info, inputs.theme))
            } else {
                Style::default()
            });
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    } else {
        frame.render_widget(Paragraph::new("").style(style), area);
        area
    }
}

fn render_input_prefix(
    frame: &mut ratatui::Frame<'_>,
    content: &mut Rect,
    prefix: &UiElement,
    inputs: &UiRenderInputs<'_>,
) {
    let prefix_facts =
        |id: &UiComponentId| fits_width(id, content.width).unwrap_or_else(|| (inputs.facts)(id));
    let prefix = resolve_choice(prefix, &prefix_facts);
    let prefix_inputs = UiRenderInputs {
        facts: &prefix_facts,
        ..*inputs
    };
    let width = inline_width(prefix, &prefix_inputs, content.width);
    super::render_template(
        frame,
        Rect::new(content.x, content.y, width, 1),
        prefix,
        &prefix_inputs,
    );
    content.x = content.x.saturating_add(width);
    content.width = content.width.saturating_sub(width);
}

fn render_input_value(
    frame: &mut ratatui::Frame<'_>,
    content: Rect,
    value: UiInputValue,
    style: Style,
    theme: &UiTheme,
    show_cursor: bool,
) -> Option<u16> {
    let UiInputValue {
        rows,
        cursor,
        selection,
        marks,
    } = value;
    frame.render_widget(Paragraph::new(rows.join("\n")).style(style), content);
    for (row, columns) in selection {
        let end = columns.end.min(content.width);
        if row < content.height && columns.start < end {
            frame.buffer_mut().set_style(
                Rect::new(
                    content.x + columns.start,
                    content.y + row,
                    end - columns.start,
                    1,
                ),
                Style::default().add_modifier(Modifier::REVERSED),
            );
        }
    }
    for mark in marks {
        if mark.row >= content.height
            || mark.column >= content.width
            || mark.cells == 0
            || !mark.label.is_ascii_graphic()
        {
            continue;
        }
        let x = content.x + mark.column;
        let y = content.y + mark.row;
        let mark_style = Style::default()
            .fg(tone_color(mark.tone, theme))
            .add_modifier(Modifier::BOLD);
        let buffer = frame.buffer_mut();
        buffer[(x, y)].set_char(mark.label).set_style(mark_style);
        for column in 1..mark.cells.min(content.width - mark.column) {
            buffer[(x + column, y)].set_char(' ').set_style(mark_style);
        }
    }
    if show_cursor && cursor.0 < content.width && cursor.1 < content.height {
        let cursor_row = content.y + cursor.1;
        frame.set_cursor_position((content.x + cursor.0, cursor_row));
        Some(cursor_row)
    } else {
        None
    }
}

fn render_input_trailing(
    frame: &mut ratatui::Frame<'_>,
    content: Rect,
    trailing: Option<&marlin_agent_ui::UiInputAdornment>,
    trailing_width: u16,
    trailing_row: u16,
    inputs: &UiRenderInputs<'_>,
) {
    let Some(trailing) = trailing else {
        return;
    };
    let view = resolve_choice(&trailing.view, inputs.facts);
    let width = inline_width(view, inputs, trailing_width);
    super::render_template(
        frame,
        Rect::new(
            content.right() + (trailing_width - width),
            trailing_row,
            width,
            1,
        ),
        view,
        inputs,
    );
}

fn prepare_input_content(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    element: &UiElement,
    inputs: &UiRenderInputs<'_>,
) -> Option<(Rect, Style, u16)> {
    let UiElement::Input {
        bordered,
        background,
        prefix,
        title,
        active,
        trailing,
    } = element
    else {
        return None;
    };
    let style = background_color(*background, inputs.theme).map_or(Style::default(), |color| {
        Style::default()
            .bg(color)
            .fg(tone_color(UiTone::Normal, inputs.theme))
    });
    let mut content = render_input_frame(
        frame,
        area,
        *bordered,
        title.as_ref(),
        active,
        inputs,
        style,
    );
    let trailing_width = trailing
        .as_ref()
        .map_or(0, |adornment| adornment_width(adornment.cells, content.width));
    content.width -= trailing_width;
    if let Some(prefix) = prefix {
        render_input_prefix(frame, &mut content, prefix, inputs);
    }
    (!content.is_empty()).then_some((content, style, trailing_width))
}

/// Render an admitted input component using a host-provided editable value.
pub fn render_input<Value: Into<UiInputValue>>(
    frame: &mut ratatui::Frame<'_>,
    request: UiInputRenderRequest<'_>,
    value: impl FnOnce(u16, u16) -> Option<Value>,
) {
    let element = resolve_choice(request.element, request.inputs.facts);
    let UiElement::Input { trailing, .. } = element else {
        return;
    };
    let area = request.area.intersection(frame.area());
    if area.is_empty() {
        return;
    }
    let Some((content, style, trailing_width)) =
        prepare_input_content(frame, area, element, request.inputs)
    else {
        return;
    };
    let mut trailing_row = content.bottom().saturating_sub(1);
    if let Some(value) = value(content.width, content.height)
        && let Some(cursor_row) = render_input_value(
            frame,
            content,
            value.into(),
            style,
            request.inputs.theme,
            request.show_cursor,
        )
    {
        trailing_row = cursor_row;
    }
    render_input_trailing(
        frame,
        content,
        trailing.as_ref(),
        trailing_width,
        trailing_row,
        request.inputs,
    );
}
