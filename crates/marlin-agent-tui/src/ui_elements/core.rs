// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Generic Ratatui mapping for admitted Scheme UI elements.

use super::{
    CursorPosition, UiPromptRenderRequest, UiRenderInputs, UiSlotListRequest, UiSlotRenderRequest,
    UiSlotRenderer, UiThemeRenderRequest, UiTreeRenderRequest, background_color,
    geometry::{Extent, HitRegion, layout_scrolled_children, panel_areas, resolve_choice},
    style_structured_org_line, terminal_text, tone_color,
};
use marlin_agent_ui::{UiComponentId, UiElement, UiTemplateValue, UiTheme};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(crate) fn fits_width(id: &UiComponentId, width: u16) -> Option<bool> {
    fits_dimension(id, "width-at-least-", width)
}

pub(crate) fn fits_area(id: &UiComponentId, area: Rect) -> Option<bool> {
    fits_width(id, area.width).or_else(|| fits_dimension(id, "height-at-least-", area.height))
}

fn fits_dimension(id: &UiComponentId, prefix: &str, cells: u16) -> Option<bool> {
    id.as_str()
        .strip_prefix(prefix)?
        .parse::<u16>()
        .ok()
        .map(|minimum| cells >= minimum)
}

/// Draw a declarative element within a terminal rectangle.
pub fn render_element(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    element: &UiElement,
    theme: &UiTheme,
) {
    render_with_regions(
        frame,
        UiThemeRenderRequest {
            area,
            element,
            theme,
        },
        &mut Vec::new(),
    );
}

/// Clear an overlay rectangle onto the theme canvas and render a declarative `UiElement` tree.
pub fn render_overlay_element(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    element: &UiElement,
    theme: &UiTheme,
) {
    let area = area.intersection(frame.area());
    if area.is_empty() {
        return;
    }
    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(
        area,
        Style::default()
            .bg(Color::Rgb(
                theme.canvas.red,
                theme.canvas.green,
                theme.canvas.blue,
            ))
            .fg(Color::Rgb(theme.ink.red, theme.ink.green, theme.ink.blue)),
    );
    render_element(frame, area, element, theme);
}

/// Render a Scheme-declared line with typed, named host values.
pub fn render_template(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    element: &UiElement,
    inputs: &UiRenderInputs<'_>,
) {
    let UiElement::Template { background, spans } = element else {
        return;
    };
    let area = area.intersection(frame.area());
    if area.is_empty() {
        return;
    }
    let mut line: Vec<Span<'_>> = Vec::with_capacity(spans.len());
    for span in spans {
        let text = template_text(&span.value, inputs, area.width);
        let mut style = Style::default().fg(tone_color(span.tone, inputs.theme));
        if span.bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        let is_structured_body = matches!(
            &span.value,
            UiTemplateValue::Binding(id) if id.as_str() == "body-text"
        );
        if is_structured_body && !text.is_empty() {
            line.extend(style_structured_org_line(&text, style, inputs.theme));
        } else {
            line.push(Span::styled(text, style));
        }
    }
    let background = background_color(*background, inputs.theme);
    let style = background.map_or(Style::default(), |color| Style::default().bg(color));
    frame.render_widget(Paragraph::new(Line::from(line)).style(style), area);
}

pub(crate) fn inline_text(element: &UiElement, inputs: &UiRenderInputs<'_>, width: u16) -> String {
    let UiElement::Template { spans, .. } = resolve_choice(element, inputs.facts) else {
        return String::new();
    };
    let mut text = String::new();
    for span in spans {
        text.push_str(&template_text(&span.value, inputs, width));
    }
    text
}

pub(super) fn template_text<'a>(
    value: &'a UiTemplateValue,
    inputs: &UiRenderInputs<'a>,
    limit: u16,
) -> std::borrow::Cow<'a, str> {
    let (value, width, tail) = match value {
        UiTemplateValue::Literal(value) => (value.as_str(), None, false),
        UiTemplateValue::Binding(id) => (
            inputs
                .bindings
                .iter()
                .find_map(|(name, value)| (*name == id.as_str()).then_some(*value))
                .unwrap_or(""),
            None,
            false,
        ),
        UiTemplateValue::Column { id, width } => (
            inputs
                .bindings
                .iter()
                .find_map(|(name, value)| (*name == id.as_str()).then_some(*value))
                .unwrap_or(""),
            Some(width),
            false,
        ),
        UiTemplateValue::Tail { id, width } => (
            inputs
                .bindings
                .iter()
                .find_map(|(name, value)| (*name == id.as_str()).then_some(*value))
                .unwrap_or(""),
            Some(width),
            true,
        ),
    };
    let mut text = terminal_text(value);
    if let Some(width) = width {
        let requested = match super::resolve_size(width, inputs.extent, inputs.facts) {
            Extent::Cells(value) => value.min(limit) as usize,
            Extent::Flex(_) => 0,
        };
        let actual = UnicodeWidthStr::width(text.as_ref());
        if tail && actual > requested {
            if requested == 0 {
                return std::borrow::Cow::Borrowed("");
            }
            let mut used = 0usize;
            let mut start = text.len();
            for (index, grapheme) in text.grapheme_indices(true).rev() {
                let cells = UnicodeWidthStr::width(grapheme);
                if used.saturating_add(cells) > requested - 1 {
                    break;
                }
                used += cells;
                start = index;
            }
            let mut clipped =
                String::with_capacity(text.len().saturating_sub(start) + '…'.len_utf8());
            clipped.push('…');
            clipped.push_str(&text[start..]);
            text = std::borrow::Cow::Owned(clipped);
        } else if !tail {
            let padding = requested.saturating_sub(actual);
            if padding > 0 {
                text.to_mut().extend(std::iter::repeat_n(' ', padding));
            }
        }
    }
    text
}

fn trailing_visible_slice(sanitized: &str, available: usize) -> (&str, usize) {
    let (start, visible_width) = match sanitized.grapheme_indices(true).rev().try_fold(
        (sanitized.len(), 0usize),
        |(start, visible_width), (index, grapheme)| {
            let width = UnicodeWidthStr::width(grapheme);
            if visible_width.saturating_add(width) > available {
                Err((start, visible_width))
            } else {
                Ok((index, visible_width + width))
            }
        },
    ) {
        Ok(state) | Err(state) => state,
    };
    (&sanitized[start..], visible_width)
}

fn render_prompt_visible(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    selected: &UiElement,
    request: UiPromptRenderRequest<'_>,
    prefix_width: usize,
) -> CursorPosition {
    let sanitized = terminal_text(request.value);
    let available = usize::from(area.width)
        .saturating_sub(prefix_width)
        .saturating_sub(1);
    let (visible, visible_width) = trailing_visible_slice(&sanitized, available);
    let mut bindings = Vec::with_capacity(request.inputs.bindings.len() + 1);
    bindings.push((request.field, visible));
    bindings.extend_from_slice(request.inputs.bindings);
    let bound = UiRenderInputs {
        bindings: &bindings,
        ..*request.inputs
    };
    render_template(frame, area, selected, &bound);
    let x = (prefix_width + visible_width).min(usize::from(area.width - 1));
    CursorPosition {
        x: area.x + x as u16,
        y: area.y,
    }
}

/// Paint a one-line template with a trailing editable field and its cursor.
pub fn render_prompt(
    frame: &mut ratatui::Frame<'_>,
    request: UiPromptRenderRequest<'_>,
) -> Option<CursorPosition> {
    let selected = resolve_choice(request.element, request.inputs.facts);
    let UiElement::Template { spans, .. } = selected else {
        return None;
    };
    let (last, prefix) = spans.split_last()?;
    if !matches!(&last.value, UiTemplateValue::Binding(id) if id.as_str() == request.field) {
        return None;
    }
    let area = request.area.intersection(frame.area());
    if area.is_empty() {
        return None;
    }
    let prefix_width: usize = prefix
        .iter()
        .map(|span| {
            UnicodeWidthStr::width(
                template_text(&span.value, request.inputs, request.area.width).as_ref(),
            )
        })
        .sum();
    Some(render_prompt_visible(
        frame,
        area,
        selected,
        request,
        prefix_width,
    ))
}

/// Render and collect the clipped terminal rectangles for interactive regions.
pub fn render_with_regions(
    frame: &mut ratatui::Frame<'_>,
    request: UiThemeRenderRequest<'_>,
    regions: &mut Vec<HitRegion>,
) {
    render_with_scroll(frame, request, regions, &|_| 0);
}

/// Draw a tree and apply the caller's per-region vertical scroll offsets.
///
/// Regions are appended in paint order; clear the vector before a new frame.
pub fn render_with_scroll(
    frame: &mut ratatui::Frame<'_>,
    request: UiThemeRenderRequest<'_>,
    regions: &mut Vec<HitRegion>,
    offset: &dyn Fn(&UiComponentId) -> usize,
) {
    let inputs = UiRenderInputs {
        theme: request.theme,
        offset,
        facts: &|_| false,
        extent: &|_| Extent::Cells(0),
        bindings: &[],
    };
    render_with_facts(
        frame,
        UiTreeRenderRequest {
            area: request.area,
            element: request.element,
            inputs: &inputs,
        },
        regions,
    );
}

struct EmptySlots<'a>(Option<&'a std::cell::RefCell<super::UiListState>>);

impl UiSlotRenderer for EmptySlots<'_> {
    fn list_state(&self) -> Option<&std::cell::RefCell<super::UiListState>> {
        self.0
    }

    fn render(&mut self, _: &mut ratatui::Frame<'_>, _: UiSlotRenderRequest<'_>) {}
}

struct Slots<'a, 'tree> {
    renderer: &'a mut dyn UiSlotRenderer,
    field_template: Option<&'tree UiElement>,
}

/// Paint a tree with named facts and bindings shared by every selected branch.
pub fn render_with_facts(
    frame: &mut ratatui::Frame<'_>,
    request: UiTreeRenderRequest<'_>,
    regions: &mut Vec<HitRegion>,
) {
    render_with_slots(frame, request, regions, &mut EmptySlots(None));
}

/// Paint a declarative tree while resolving host data at its slot nodes.
pub fn render_with_slots(
    frame: &mut ratatui::Frame<'_>,
    request: UiTreeRenderRequest<'_>,
    regions: &mut Vec<HitRegion>,
    renderer: &mut dyn UiSlotRenderer,
) {
    let mut slots = Slots {
        renderer,
        field_template: None,
    };
    render_inner(
        frame,
        request.area,
        request.element,
        regions,
        request.inputs,
        0,
        &mut slots,
    );
}

fn render_panel_title(
    frame: &mut ratatui::Frame<'_>,
    title_area: Rect,
    title: &UiElement,
    inputs: &UiRenderInputs<'_>,
) {
    let title = resolve_choice(title, inputs.facts);
    let UiElement::Template { spans, .. } = title else {
        return;
    };
    let available = title_area.width;
    let width = spans
        .iter()
        .map(|span| UnicodeWidthStr::width(template_text(&span.value, inputs, available).as_ref()))
        .sum::<usize>()
        .min(usize::from(available)) as u16;
    render_template(
        frame,
        Rect {
            width,
            ..title_area
        },
        title,
        inputs,
    );
}

fn render_text_spans(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    spans: &[marlin_agent_ui::UiSpan],
    theme: &UiTheme,
    skip: usize,
) {
    let mut lines = vec![Line::default()];
    for span in spans {
        let style = Style::default().fg(tone_color(span.tone, theme));
        for (index, text) in span.text.split('\n').enumerate() {
            if index > 0 {
                lines.push(Line::default());
            }
            lines
                .last_mut()
                .expect("at least one line")
                .spans
                .push(Span::styled(terminal_text(text), style));
        }
    }
    frame.render_widget(
        Paragraph::new(lines).scroll((skip.min(u16::MAX as usize) as u16, 0)),
        area,
    );
}

fn render_prompt_node(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    field: &UiComponentId,
    template: &UiElement,
    inputs: &UiRenderInputs<'_>,
    skip: usize,
) {
    if skip != 0 {
        return;
    }
    let value = inputs
        .bindings
        .iter()
        .find_map(|(name, value)| (*name == field.as_str()).then_some(*value))
        .unwrap_or("");
    if let Some(cursor) = render_prompt(
        frame,
        UiPromptRenderRequest {
            area,
            element: template,
            inputs,
            field: field.as_str(),
            value,
        },
    ) {
        frame.set_cursor_position((cursor.x, cursor.y));
    }
}

fn render_slot_node<'tree>(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    id: &marlin_agent_ui::UiSlotSource,
    regions: &mut Vec<HitRegion>,
    inputs: &UiRenderInputs<'_>,
    skip: usize,
    slots: &mut Slots<'_, 'tree>,
) {
    if let Some((tree, offset)) = slots.renderer.tree(id) {
        let mut nested = Slots {
            renderer: &mut EmptySlots(slots.renderer.list_state()),
            field_template: None,
        };
        render_inner(
            frame,
            area,
            tree,
            regions,
            inputs,
            skip.saturating_add(offset),
            &mut nested,
        );
    } else {
        slots.renderer.render(
            frame,
            UiSlotRenderRequest {
                area,
                source: id,
                field_template: slots.field_template,
                inputs,
                skip,
            },
        );
    }
}

fn render_inner<'tree>(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    element: &'tree UiElement,
    regions: &mut Vec<HitRegion>,
    inputs: &UiRenderInputs<'_>,
    skip: usize,
    slots: &mut Slots<'_, 'tree>,
) {
    let area = area.intersection(frame.area());
    if area.is_empty() {
        return;
    }
    match element {
        UiElement::Sized { child, .. } => {
            render_inner(frame, area, child, regions, inputs, skip, slots)
        }
        UiElement::List {
            source: marlin_agent_ui::UiListSource::Rows(rows),
            ..
        } => {
            super::widgets::render_bound_rows(
                frame,
                area,
                element,
                inputs,
                slots.renderer.list_state(),
                &rows[skip.min(rows.len())..],
            );
        }
        UiElement::List { .. } => slots.renderer.list(
            frame,
            UiSlotListRequest {
                area,
                element,
                inputs,
                skip,
            },
        ),
        UiElement::Panel {
            border_tone,
            field_template,
            title,
            child,
        } => {
            let (title_area, inner) = panel_areas(area, border_tone.is_some(), title.is_some());
            if let Some(tone) = border_tone {
                let block = Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(tone_color(*tone, inputs.theme)));
                frame.render_widget(block, area);
            }
            if let Some(title) = title {
                render_panel_title(frame, title_area, title, inputs);
            }
            let previous = slots.field_template.replace(field_template);
            render_inner(frame, inner, child, regions, inputs, skip, slots);
            slots.field_template = previous;
        }
        UiElement::Input { .. } => slots.renderer.input(frame, area, element, inputs),
        UiElement::Bar { .. } => {
            if skip == 0 {
                super::widgets::render_bar(frame, area, element, regions, inputs);
            }
        }
        UiElement::Slot(id) => render_slot_node(frame, area, id, regions, inputs, skip, slots),
        UiElement::Choice { .. } => {
            render_inner(
                frame,
                area,
                resolve_choice(element, inputs.facts),
                regions,
                inputs,
                skip,
                slots,
            );
        }
        UiElement::Template { .. } => {
            if skip == 0 {
                render_template(frame, area, element, inputs)
            }
        }
        UiElement::Prompt { field, template } => {
            render_prompt_node(frame, area, field, template, inputs, skip);
        }
        UiElement::Region {
            id,
            scroll_target,
            child,
        } => {
            regions.push(HitRegion::new(id, area, scroll_target.as_ref()));
            let scroll = if scroll_target.is_some() {
                (inputs.offset)(id)
            } else {
                0
            };
            render_inner(
                frame,
                area,
                child,
                regions,
                inputs,
                skip.saturating_add(scroll),
                slots,
            );
        }
        UiElement::Text(spans) => render_text_spans(frame, area, spans, inputs.theme, skip),
        UiElement::Rows(children) | UiElement::Columns(children) => {
            let vertical = matches!(element, UiElement::Rows(_));
            layout_scrolled_children(
                children,
                vertical,
                area,
                inputs.extent,
                inputs.facts,
                skip,
                |child, visible, child_skip| {
                    render_inner(frame, visible, child, regions, inputs, child_skip, slots);
                },
            );
        }
    }
}
