// SPDX-FileCopyrightText: 2016-2022 Florian Dehau
// SPDX-FileCopyrightText: 2023-2025 The Ratatui Developers
// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Streaming terminal row layout, independent of the terminal renderer.
//!
//! The word-boundary and whitespace rules are adapted from Ratatui Widgets
//! 0.3.2's `reflow::WordWrapper`; see `THIRD_PARTY_NOTICES.org`.

use std::collections::VecDeque;

use ratatui::{buffer::CellWidth, style::Style, text::StyledGrapheme};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
struct Segment<'a> {
    text: &'a str,
    width: usize,
}

fn join_zero_width<'a>(last: &mut Segment<'a>, item: Segment<'a>, source: &'a str) -> bool {
    // Only adjacent borrowed source slices are eligible. `get` validates both
    // the bounds and UTF-8 boundaries before a merged slice is constructed.
    if last.width != 0
        || item.width != 0
        || last.text.as_ptr().wrapping_add(last.text.len()) != item.text.as_ptr()
    {
        return false;
    }
    let Some(start) = last
        .text
        .as_ptr()
        .addr()
        .checked_sub(source.as_ptr().addr())
    else {
        return false;
    };
    let Some(end) = start
        .checked_add(last.text.len())
        .and_then(|end| end.checked_add(item.text.len()))
    else {
        return false;
    };
    let Some(joined) = source.get(start..end) else {
        return false;
    };
    last.text = joined;
    true
}

fn push_compact<'a>(target: &mut Vec<Segment<'a>>, item: Segment<'a>, source: &'a str) {
    if item.width == 0
        && let Some(last) = target.last_mut()
        && join_zero_width(last, item, source)
    {
        return;
    }
    target.push(item);
}

fn append_compact<'a>(
    target: &mut Vec<Segment<'a>>,
    items: impl IntoIterator<Item = Segment<'a>>,
    source: &'a str,
) {
    let mut items = items.into_iter();
    if let Some(first) = items.next() {
        push_compact(target, first, source);
    }
    // Each source buffer is already compact; only its boundary can merge.
    target.extend(items);
}

fn push_whitespace<'a>(target: &mut VecDeque<Segment<'a>>, item: Segment<'a>, source: &'a str) {
    if item.width == 0
        && let Some(last) = target.back_mut()
        && join_zero_width(last, item, source)
    {
        return;
    }
    target.push_back(item);
}

/// Visit each rendered row without retaining the full wrapped paragraph.
/// Returning false from `visit` stops further iteration.
pub(crate) fn visit_rows<'a>(text: &'a str, width: u16, mut visit: impl FnMut(&[&'a str]) -> bool) {
    visit_rows_inner(text, width, &mut visit, |_| {});
}

#[cfg(test)]
pub(crate) fn visit_rows_counted<'a>(
    text: &'a str,
    width: u16,
    mut visit: impl FnMut(&[&'a str]) -> bool,
) -> usize {
    let mut peak = 0;
    visit_rows_inner(text, width, &mut visit, |count| peak = peak.max(count));
    peak
}

struct WrapRowState<'a> {
    limit: usize,
    line: Vec<Segment<'a>>,
    word: Vec<Segment<'a>>,
    whitespace: VecDeque<Segment<'a>>,
    rendered_row: Vec<&'a str>,
    line_width: usize,
    word_width: usize,
    whitespace_width: usize,
    previous_non_whitespace: bool,
    emitted: bool,
}

impl<'a> WrapRowState<'a> {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            line: Vec::new(),
            word: Vec::new(),
            whitespace: VecDeque::new(),
            rendered_row: Vec::new(),
            line_width: 0,
            word_width: 0,
            whitespace_width: 0,
            previous_non_whitespace: false,
            emitted: false,
        }
    }

    fn push_grapheme(
        &mut self,
        original: &'a str,
        text: &'a str,
        visit: &mut impl FnMut(&[&'a str]) -> bool,
        observe: &mut impl FnMut(usize),
    ) -> bool {
        let (item, is_whitespace) = sanitize_grapheme(original, self.limit);
        let word_found = self.previous_non_whitespace && is_whitespace;
        let untrimmed_overflow = self.line.is_empty()
            && self.word_width + self.whitespace_width + item.width > self.limit;
        if word_found || untrimmed_overflow {
            self.commit_pending_word(text);
        }
        let line_full = self.line_width >= self.limit;
        let word_overflow = item.width > 0
            && self.line_width + self.whitespace_width + self.word_width >= self.limit;
        if line_full || word_overflow {
            if !self.emit_current_line(visit) {
                return false;
            }
            if is_whitespace && self.whitespace.is_empty() {
                return true;
            }
        }
        if is_whitespace {
            self.whitespace_width += item.width;
            push_whitespace(&mut self.whitespace, item, text);
        } else {
            self.word_width += item.width;
            push_compact(&mut self.word, item, text);
        }
        self.previous_non_whitespace = !is_whitespace;
        observe(self.line.len() + self.word.len() + self.whitespace.len());
        true
    }

    fn commit_pending_word(&mut self, text: &'a str) {
        append_compact(&mut self.line, self.whitespace.drain(..), text);
        self.line_width += self.whitespace_width;
        append_compact(&mut self.line, self.word.drain(..), text);
        self.line_width += self.word_width;
        self.whitespace_width = 0;
        self.word_width = 0;
    }

    fn emit_current_line(&mut self, visit: &mut impl FnMut(&[&'a str]) -> bool) -> bool {
        let mut remaining = self.limit.saturating_sub(self.line_width);
        self.emitted = true;
        if !visit_bounded(&self.line, self.limit, &mut self.rendered_row, visit) {
            return false;
        }
        self.line.clear();
        self.line_width = 0;
        while let Some(g) = self.whitespace.front() {
            if g.width > remaining {
                break;
            }
            self.whitespace_width -= g.width;
            remaining -= g.width;
            self.whitespace.pop_front();
        }
        true
    }

    fn finish(
        mut self,
        text: &'a str,
        visit: &mut impl FnMut(&[&'a str]) -> bool,
        observe: &mut impl FnMut(usize),
    ) {
        append_compact(&mut self.line, self.whitespace, text);
        append_compact(&mut self.line, self.word, text);
        observe(self.line.len());
        if !self.line.is_empty() || !self.emitted {
            let _ = visit_bounded(&self.line, self.limit, &mut self.rendered_row, visit);
        }
    }
}

fn sanitize_grapheme<'a>(original: &'a str, limit: usize) -> (Segment<'a>, bool) {
    // Unicode grapheme segmentation isolates controls (apart from CRLF,
    // which the caller separates at the newline). Sanitize each cluster
    // before layout without copying a whole provider-controlled line.
    let grapheme = match original {
        "\t" => " ",
        value if value.chars().any(char::is_control) => "\u{FFFD}",
        value => value,
    };
    // The terminal cannot fit a wide grapheme in a one-cell viewport.
    // Render an explicit placeholder instead of silently dropping it.
    let width = usize::from(grapheme.cell_width());
    let (grapheme, symbol_width) = if width > limit {
        ("\u{FFFD}", 1)
    } else {
        (grapheme, width)
    };
    let is_whitespace = StyledGrapheme::new(grapheme, Style::default()).is_whitespace();
    (
        Segment {
            text: grapheme,
            width: symbol_width,
        },
        is_whitespace,
    )
}

fn visit_rows_inner<'a>(
    text: &'a str,
    width: u16,
    visit: &mut impl FnMut(&[&'a str]) -> bool,
    mut observe: impl FnMut(usize),
) {
    if width == 0 {
        return;
    }
    let mut state = WrapRowState::new(usize::from(width));
    for original in text.graphemes(true) {
        if !state.push_grapheme(original, text, visit, &mut observe) {
            return;
        }
    }
    state.finish(text, visit, &mut observe);
}

// Guard against oversized rows from the upstream word-boundary state machine.
fn visit_bounded<'a>(
    row: &[Segment<'a>],
    limit: usize,
    parts: &mut Vec<&'a str>,
    visit: &mut impl FnMut(&[&'a str]) -> bool,
) -> bool {
    let mut start = 0;
    let mut width = 0usize;
    for (index, symbol) in row.iter().enumerate() {
        let symbol_width = symbol.width;
        if width + symbol_width > limit {
            parts.clear();
            parts.extend(row[start..index].iter().map(|item| item.text));
            if !visit(parts) {
                return false;
            }
            start = index;
            width = 0;
        }
        width += symbol_width;
    }
    parts.clear();
    parts.extend(row[start..].iter().map(|item| item.text));
    visit(parts)
}
