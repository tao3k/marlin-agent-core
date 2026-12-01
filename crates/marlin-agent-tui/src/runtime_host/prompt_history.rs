// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Navigation over completed conversation prompts while preserving the draft.

use crate::composer::{Composer, MAX_DRAFT_BYTES};
use marlin_agent_protocol::{ModelGatewayMessage, ModelGatewayMessageRole};
use unicode_segmentation::UnicodeSegmentation;

const MAX_SEARCH_BYTES: usize = 256;
const SEARCH_STEP_BYTES: usize = 32 * 1024;
const SEARCH_STEP_MESSAGES: usize = 64;

struct SearchScan {
    next: usize,
    current: Option<(usize, usize)>,
    wrap: Option<usize>,
}

/// A search is a preview: it does not change the draft until accepted.
#[derive(Default)]
pub(crate) struct HistorySearch {
    query: String,
    index: Option<usize>,
    preview: Option<Composer>,
    scan: Option<SearchScan>,
}

impl HistorySearch {
    pub(crate) fn query(&self) -> &str {
        &self.query
    }
    pub(crate) fn preview(&self) -> Option<&Composer> {
        self.preview.as_ref()
    }
    pub(crate) fn is_searching(&self) -> bool {
        self.scan.is_some()
    }

    pub(crate) fn insert(&mut self, text: &str, history: &[ModelGatewayMessage]) {
        if text.chars().any(char::is_control)
            || text.len() > MAX_SEARCH_BYTES.saturating_sub(self.query.len())
        {
            return;
        }
        self.query.push_str(text);
        self.begin(history, history.len());
    }

    pub(crate) fn backspace(&mut self, history: &[ModelGatewayMessage]) {
        if let Some((start, _)) = self.query.grapheme_indices(true).next_back() {
            self.query.truncate(start);
            self.begin(history, history.len());
        }
    }

    pub(crate) fn previous(&mut self, history: &[ModelGatewayMessage]) {
        if self.is_searching() {
            return;
        }
        let end = self.index.unwrap_or(history.len());
        self.begin(history, end);
    }

    fn begin(&mut self, history: &[ModelGatewayMessage], end: usize) {
        self.index = None;
        self.preview = None;
        self.scan = Some(SearchScan {
            next: end,
            current: None,
            wrap: (end < history.len()).then_some(history.len()),
        });
        self.step(history);
    }

    /// Advance a bounded portion of the search; returns true when it finishes.
    pub(crate) fn step(&mut self, history: &[ModelGatewayMessage]) -> bool {
        let Some(mut scan) = self.scan.take() else {
            return false;
        };
        let mut bytes = SEARCH_STEP_BYTES;
        let mut messages = SEARCH_STEP_MESSAGES;
        loop {
            let (index, offset) = match select_next_scan_item(&mut scan, history, &mut messages) {
                ScanItemStep::Ready(index, offset) => (index, offset),
                ScanItemStep::Exhausted => return true,
                ScanItemStep::YieldBudget => break,
            };
            match scan_history_chunk(&mut scan, index, offset, history, &self.query, &mut bytes) {
                ChunkStep::Matched(matched_index) => {
                    self.index = Some(matched_index);
                    self.preview = Some(from_prompt(&history[matched_index].content));
                    return true;
                }
                ChunkStep::Continue => {
                    if bytes < 4 {
                        break;
                    }
                }
                ChunkStep::YieldBudget => break,
            }
        }
        self.scan = Some(scan);
        false
    }

    pub(crate) fn accept(self) -> Option<Composer> {
        self.preview
    }
}

enum ScanItemStep {
    Ready(usize, usize),
    Exhausted,
    YieldBudget,
}

enum ChunkStep {
    Matched(usize),
    Continue,
    YieldBudget,
}

fn select_next_scan_item(
    scan: &mut SearchScan,
    history: &[ModelGatewayMessage],
    messages: &mut usize,
) -> ScanItemStep {
    loop {
        if let Some((index, offset)) = scan.current {
            return ScanItemStep::Ready(index, offset);
        }
        if scan.next == 0 {
            let Some(end) = scan.wrap.take() else {
                return ScanItemStep::Exhausted;
            };
            scan.next = end;
        }
        if *messages == 0 {
            return ScanItemStep::YieldBudget;
        }
        *messages -= 1;
        scan.next -= 1;
        if eligible(&history[scan.next]) {
            scan.current = Some((scan.next, 0));
        }
    }
}

fn scan_history_chunk(
    scan: &mut SearchScan,
    index: usize,
    offset: usize,
    history: &[ModelGatewayMessage],
    query: &str,
    bytes: &mut usize,
) -> ChunkStep {
    let text = &history[index].content;
    let mut end = offset.saturating_add(*bytes).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    if end == offset && offset < text.len() {
        return ChunkStep::YieldBudget;
    }
    // Include an overlap so matches spanning adjacent chunks survive.
    let mut start = offset.saturating_sub(query.len().saturating_sub(1));
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    if text[start..end].contains(query) {
        return ChunkStep::Matched(index);
    }
    *bytes -= end - offset;
    scan.current = (end < text.len()).then_some((index, end));
    ChunkStep::Continue
}

#[derive(Default)]
pub(crate) struct PromptHistory {
    draft: Option<Composer>,
    index: Option<usize>,
}

impl PromptHistory {
    pub(crate) fn discard(&mut self) {
        self.draft = None;
        self.index = None;
    }
    pub(crate) fn previous(&mut self, composer: &mut Composer, history: &[ModelGatewayMessage]) {
        let end = self.index.unwrap_or(history.len());
        let Some(index) = (0..end).rev().find(|&i| eligible(&history[i])) else {
            return;
        };
        if self.draft.is_none() {
            self.draft = Some(std::mem::take(composer));
        }
        *composer = from_prompt(&history[index].content);
        self.index = Some(index);
    }

    pub(crate) fn next(&mut self, composer: &mut Composer, history: &[ModelGatewayMessage]) {
        let Some(index) = self.index else {
            return;
        };
        if let Some(next) = (index + 1..history.len()).find(|&i| eligible(&history[i])) {
            *composer = from_prompt(&history[next].content);
            self.index = Some(next);
        } else {
            self.restore(composer);
        }
    }

    pub(crate) fn restore(&mut self, composer: &mut Composer) {
        if let Some(draft) = self.draft.take() {
            *composer = draft;
        }
        self.index = None;
    }
}

fn eligible(message: &ModelGatewayMessage) -> bool {
    message.role == ModelGatewayMessageRole::User && message.content.len() <= MAX_DRAFT_BYTES
}

fn from_prompt(text: &str) -> Composer {
    let mut composer = Composer::default();
    composer.insert_text(text);
    composer
}
