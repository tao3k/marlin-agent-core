// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Viewport layout for the native editable text value.

use marlin_agent_ui::UiKeyBinding;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{
    Composer, ComposerView, advance, advance_ascii, cursor_position, display_symbol,
    expansion::{MarkLayout, OffsetMark},
    visible_position,
};

impl Composer {
    /// Layout the cursor's visible rows without retaining the entire wrapped draft.
    pub(crate) fn view(&self, width: u16, height: u16) -> Option<ComposerView> {
        self.view_with_marks(width, height, &[])
    }

    pub(crate) fn view_with_expansion(
        &self,
        width: u16,
        height: u16,
        bindings: &[UiKeyBinding],
    ) -> Option<ComposerView> {
        self.view_with_marks(width, height, &self.expansion_marks(bindings))
    }

    fn view_with_marks(
        &self,
        width: u16,
        height: u16,
        marks: &[OffsetMark],
    ) -> Option<ComposerView> {
        if width == 0 || height == 0 {
            return None;
        }
        if self.is_plain_ascii() {
            return Some(self.ascii_view(usize::from(width), usize::from(height), marks));
        }
        self.layout_general(width, height, marks)
    }

    fn ascii_view(&self, width: usize, height: usize, marks: &[OffsetMark]) -> ComposerView {
        let (cursor_row, cursor_col) = ascii_cursor_position(&self.text[..self.cursor], width);
        let first_row = cursor_row.saturating_sub(height - 1);
        let end_row = first_row + height;
        let mut state = AsciiLayoutState {
            width,
            first_row,
            end_row,
            selected: self.selection(),
            rows: vec![String::new(); height],
            selection: Vec::new(),
            marks: MarkLayout::new(marks),
            row: 0,
            col: 0,
            line_offset: 0,
        };
        let _ = self
            .text
            .split('\n')
            .enumerate()
            .try_for_each(|(index, line)| {
                if state.layout_line(index, line) {
                    Ok(())
                } else {
                    Err(())
                }
            });
        ComposerView {
            rows: state.rows,
            cursor: (cursor_col as u16, (cursor_row - first_row) as u16),
            selection: state.selection,
            marks: state.marks.visible,
        }
    }

    #[cfg(test)]
    pub(crate) fn view_general(&self, width: u16, height: u16) -> Option<ComposerView> {
        self.layout_general(width, height, &[])
    }

    fn layout_general(
        &self,
        width: u16,
        height: u16,
        marks: &[OffsetMark],
    ) -> Option<ComposerView> {
        if width == 0 || height == 0 {
            return None;
        }
        let width = usize::from(width);
        let (mut row, mut col) = (0usize, 0usize);
        for grapheme in self.text[..self.cursor].graphemes(true) {
            advance(grapheme, width, &mut row, &mut col);
        }
        let (cursor_row, cursor_col) = cursor_position(
            row,
            col,
            width,
            self.text[self.cursor..].graphemes(true).next(),
        );
        let first_row = cursor_row.saturating_sub(usize::from(height) - 1);
        let end_row = first_row + usize::from(height);
        let mut rows = vec![String::new(); usize::from(height)];
        (row, col) = (0, 0);
        let selected = self.selection();
        let mut selection: Vec<(u16, Range<u16>)> = Vec::new();
        let mut marks = MarkLayout::new(marks);
        let mut last_width = 1;
        for (offset, grapheme) in self.text.grapheme_indices(true) {
            if grapheme == "\n" {
                if row >= first_row {
                    let cells = if col == width { last_width } else { 1 };
                    marks.span(
                        offset..offset + 1,
                        row - first_row,
                        col.min(width - cells),
                        cells,
                    );
                }
                advance(grapheme, width, &mut row, &mut col);
                if row >= end_row {
                    break;
                }
                continue;
            }
            let symbol = display_symbol(grapheme, width);
            let symbol_width = UnicodeWidthStr::width(symbol);
            if col + symbol_width > width || col == width {
                row += 1;
                col = 0;
            }
            if row >= end_row {
                break;
            }
            if row >= first_row {
                let visible_row = row - first_row;
                rows[visible_row].push_str(symbol);
                marks.span(offset..offset + 1, visible_row, col, symbol_width);
                if symbol_width > 0
                    && selected
                        .as_ref()
                        .is_some_and(|range| range.contains(&offset))
                {
                    let line = visible_row as u16;
                    let end = (col + symbol_width) as u16;
                    if let Some((_, range)) = selection.last_mut().filter(|(y, _)| *y == line) {
                        range.end = end;
                    } else {
                        selection.push((line, col as u16..end));
                    }
                }
            }
            if symbol_width > 0 {
                last_width = symbol_width;
            }
            col += symbol_width;
        }
        if (first_row..end_row).contains(&row) {
            let end = self.text.len();
            let cells = if col == width { last_width } else { 1 };
            marks.span(end..end + 1, row - first_row, col.min(width - cells), cells);
        }
        Some(ComposerView {
            rows,
            cursor: (cursor_col as u16, (cursor_row - first_row) as u16),
            selection,
            marks: marks.visible,
        })
    }
}

fn ascii_cursor_position(prefix: &str, width: usize) -> (usize, usize) {
    let (row, col) = prefix
        .split('\n')
        .enumerate()
        .fold((0usize, 0usize), |(mut row, mut col), (index, line)| {
            if index > 0 {
                row += 1;
                col = 0;
            }
            advance_ascii(line.len(), width, &mut row, &mut col);
            (row, col)
        });
    visible_position(row, col, width)
}

struct AsciiLayoutState<'a> {
    width: usize,
    first_row: usize,
    end_row: usize,
    selected: Option<Range<usize>>,
    rows: Vec<String>,
    selection: Vec<(u16, Range<u16>)>,
    marks: MarkLayout<'a>,
    row: usize,
    col: usize,
    line_offset: usize,
}

impl AsciiLayoutState<'_> {
    fn layout_line(&mut self, index: usize, line: &str) -> bool {
        if index > 0 {
            self.row += 1;
            self.col = 0;
        }
        if self.row >= self.end_row {
            return false;
        }
        let mut offset = self.skip_hidden_prefix(line.len());
        while offset < line.len() {
            if self.col == self.width {
                self.row += 1;
                self.col = 0;
            }
            if self.row >= self.end_row {
                return false;
            }
            let take = (self.width - self.col).min(line.len() - offset);
            self.push_visible_segment(line, offset, take);
            offset += take;
            self.col += take;
        }
        if self.row >= self.first_row {
            let end = self.line_offset + line.len();
            self.marks.span(
                end..end + 1,
                self.row - self.first_row,
                self.col.min(self.width - 1),
                1,
            );
        }
        self.line_offset += line.len() + 1;
        true
    }

    fn skip_hidden_prefix(&mut self, line_len: usize) -> usize {
        if self.row >= self.first_row {
            return 0;
        }
        let skip = ((self.first_row - self.row).saturating_mul(self.width))
            .saturating_sub(self.col)
            .min(line_len);
        advance_ascii(skip, self.width, &mut self.row, &mut self.col);
        skip
    }

    fn push_visible_segment(&mut self, line: &str, offset: usize, take: usize) {
        if self.row < self.first_row {
            return;
        }
        let visible_row = self.row - self.first_row;
        self.rows[visible_row].push_str(&line[offset..offset + take]);
        let byte_start = self.line_offset + offset;
        self.marks
            .span(byte_start..byte_start + take, visible_row, self.col, 1);
        let Some(range) = &self.selected else {
            return;
        };
        let start = range.start.max(byte_start);
        let end = range.end.min(byte_start + take);
        if start < end {
            self.selection.push((
                visible_row as u16,
                (self.col + start - byte_start) as u16..(self.col + end - byte_start) as u16,
            ));
        }
    }
}
