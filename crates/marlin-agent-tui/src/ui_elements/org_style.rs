// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Theme color mapping, terminal text sanitization, and structured Org/Markdown line styling.

use marlin_agent_ui::{UiBackground, UiTheme, UiTone};
use ratatui::{
    style::{Color, Modifier, Style},
    text::Span,
};

pub(crate) fn tone_color(tone: UiTone, theme: &UiTheme) -> Color {
    let color = match tone {
        UiTone::Normal => theme.ink,
        UiTone::Canvas => theme.canvas,
        UiTone::Accent => theme.accent,
        UiTone::Info => theme.info,
        UiTone::Success => theme.success,
        UiTone::Warning => theme.warning,
        UiTone::Muted => theme.muted,
    };
    Color::Rgb(color.red, color.green, color.blue)
}

pub(super) fn background_color(background: UiBackground, theme: &UiTheme) -> Option<Color> {
    match background {
        UiBackground::None => None,
        UiBackground::Canvas => Some(Color::Rgb(
            theme.canvas.red,
            theme.canvas.green,
            theme.canvas.blue,
        )),
        UiBackground::Bar => Some(Color::Rgb(theme.bar.red, theme.bar.green, theme.bar.blue)),
        UiBackground::Tone(tone) => Some(tone_color(tone, theme)),
    }
}

pub(super) fn terminal_text(value: &str) -> std::borrow::Cow<'_, str> {
    if value.chars().any(char::is_control) {
        std::borrow::Cow::Owned(
            value
                .chars()
                .map(|ch| if ch.is_control() { '\u{FFFD}' } else { ch })
                .collect(),
        )
    } else {
        std::borrow::Cow::Borrowed(value)
    }
}

fn is_org_table_separator(trimmed: &str) -> bool {
    trimmed.starts_with('|')
        && trimmed.len() >= 3
        && trimmed
            .bytes()
            .all(|b| matches!(b, b'|' | b'-' | b'+' | b':' | b' '))
}

fn push_inline_org_spans(
    text: &str,
    base: Style,
    theme: &UiTheme,
    out: &mut Vec<Span<'static>>,
) {
    let code_style = Style::default()
        .fg(tone_color(UiTone::Info, theme))
        .bg(Color::Rgb(theme.bar.red, theme.bar.green, theme.bar.blue));
    let bold_style = base.add_modifier(Modifier::BOLD);
    let link_style = Style::default()
        .fg(tone_color(UiTone::Info, theme))
        .add_modifier(Modifier::UNDERLINED);

    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut plain_start = 0usize;

    let flush_plain = |start: usize, end: usize, out: &mut Vec<Span<'static>>| {
        if start < end {
            out.push(Span::styled(text[start..end].to_owned(), base));
        }
    };

    while i < bytes.len() {
        // Org link `[[target][label]]`
        if bytes[i] == b'['
            && bytes.get(i + 1) == Some(&b'[')
            && let Some(rel_close) = text[i + 2..].find("]]")
        {
            let inner = &text[i + 2..i + 2 + rel_close];
            let label = inner.split_once("][").map_or(inner, |(_, lbl)| lbl);
            if !label.is_empty() {
                flush_plain(plain_start, i, out);
                out.push(Span::styled(label.to_owned(), link_style));
                i = i + 2 + rel_close + 2;
                plain_start = i;
                continue;
            }
        }
        // Inline code/verbatim: `code`, ~code~, =verbatim=
        if matches!(bytes[i], b'`' | b'~' | b'=') {
            let delim = bytes[i] as char;
            let boundary_before = i == 0
                || text[..i].chars().next_back().is_some_and(|c| {
                    c.is_whitespace()
                        || matches!(c, '(' | '[' | '{' | ':' | '·' | '—' | '（' | '「')
                });
            if (delim == '`' || boundary_before)
                && let Some(rel_end) = text[i + 1..].find(delim)
                && rel_end > 0
            {
                let span_end = i + 1 + rel_end;
                flush_plain(plain_start, i, out);
                out.push(Span::styled(text[i..=span_end].to_owned(), code_style));
                i = span_end + 1;
                plain_start = i;
                continue;
            }
        }
        // Bold `**text**`
        if bytes[i] == b'*'
            && bytes.get(i + 1) == Some(&b'*')
            && let Some(rel_end) = text[i + 2..].find("**")
            && rel_end > 0
        {
            let span_end = i + 2 + rel_end;
            flush_plain(plain_start, i, out);
            out.push(Span::styled(
                text[i + 2..span_end].to_owned(),
                bold_style,
            ));
            i = span_end + 2;
            plain_start = i;
            continue;
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    flush_plain(plain_start, text.len(), out);
}

/// Fast single-pass, O(line-length) Org-mode (+ Markdown-compatible) structured
/// line styler using ONLY `UiTheme` semantic tones. Designed to run solely on
/// visible viewport rows (~40 lines/frame) for 120Hz zero-lag streaming.
pub(crate) fn style_structured_org_line(
    raw: &str,
    base: Style,
    theme: &UiTheme,
) -> Vec<Span<'static>> {
    let text = terminal_text(raw);
    let line = text.as_ref();
    let trimmed = line.trim_start();
    let indent_len = line.len() - trimmed.len();
    let indent = &line[..indent_len];

    if trimmed.is_empty() {
        return vec![Span::styled(line.to_owned(), base)];
    }

    let muted_style = Style::default().fg(tone_color(UiTone::Muted, theme));
    let bar_bg = Color::Rgb(theme.bar.red, theme.bar.green, theme.bar.blue);

    // 1. Org headings (`* `, `** `, `*** `) or Markdown headings (`# `, `## `, `### `)
    let heading_marker = if trimmed.starts_with('*') {
        let stars = trimmed.bytes().take_while(|&b| b == b'*').count();
        (stars > 0 && trimmed.as_bytes().get(stars) == Some(&b' ')).then_some(stars)
    } else if trimmed.starts_with('#') {
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        (hashes > 0 && trimmed.as_bytes().get(hashes) == Some(&b' ')).then_some(hashes)
    } else {
        None
    };
    if let Some(level) = heading_marker {
        let tone = match level {
            1 => UiTone::Accent,
            2 => UiTone::Info,
            _ => UiTone::Success,
        };
        let heading_style = Style::default()
            .fg(tone_color(tone, theme))
            .add_modifier(Modifier::BOLD);
        let mut out = Vec::new();
        if !indent.is_empty() {
            out.push(Span::styled(indent.to_owned(), base));
        }
        let prefix = &trimmed[..=level];
        let rest = &trimmed[level + 1..];
        out.push(Span::styled(prefix.to_owned(), heading_style));
        for (kw, kw_tone) in [
            ("TODO ", UiTone::Warning),
            ("NEXT ", UiTone::Warning),
            ("BLOCKED ", UiTone::Warning),
            ("Failed ", UiTone::Warning),
            ("Running ", UiTone::Info),
            ("DONE ", UiTone::Success),
            ("Completed ", UiTone::Success),
        ] {
            if let Some(after) = rest.strip_prefix(kw) {
                out.push(Span::styled(
                    kw.to_owned(),
                    Style::default()
                        .fg(tone_color(kw_tone, theme))
                        .add_modifier(Modifier::BOLD),
                ));
                out.push(Span::styled(after.to_owned(), heading_style));
                return out;
            }
        }
        out.push(Span::styled(rest.to_owned(), heading_style));
        return out;
    }

    // 2. Org blocks & keywords (`#+BEGIN_SRC`, `#+END_SRC`, `#+TITLE:`, etc.) and fenced code (` ``` `)
    if trimmed.starts_with("#+") || trimmed.starts_with("```") {
        let directive_style = Style::default()
            .fg(tone_color(UiTone::Info, theme))
            .bg(bar_bg)
            .add_modifier(Modifier::BOLD);
        return vec![Span::styled(line.to_owned(), directive_style)];
    }

    // 3. Org drawers (`:PROPERTIES:`, `:END:`, `:KEY: value`)
    if trimmed.starts_with(':')
        && let Some(colon_end) = trimmed[1..].find(':')
        && colon_end > 0
        && trimmed[1..=colon_end]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        let key_end = colon_end + 2;
        let mut out = Vec::new();
        if !indent.is_empty() {
            out.push(Span::styled(indent.to_owned(), base));
        }
        out.push(Span::styled(
            trimmed[..key_end].to_owned(),
            muted_style.add_modifier(Modifier::BOLD),
        ));
        if key_end < trimmed.len() {
            push_inline_org_spans(&trimmed[key_end..], base, theme, &mut out);
        }
        return out;
    }

    // 4. Org / Markdown tables (`| col | col |` and `|---+---|`)
    if trimmed.starts_with('|') {
        if is_org_table_separator(trimmed) {
            return vec![Span::styled(line.to_owned(), muted_style)];
        }
        let mut out = Vec::new();
        if !indent.is_empty() {
            out.push(Span::styled(indent.to_owned(), base));
        }
        for (idx, part) in trimmed.split('|').enumerate() {
            if idx > 0 {
                out.push(Span::styled("│".to_owned(), muted_style));
            }
            if !part.is_empty() {
                push_inline_org_spans(part, base, theme, &mut out);
            }
        }
        return out;
    }

    // 5. Org / Markdown lists & checkboxes (`- [ ] `, `- [X] `, `- `, `+ `)
    if let Some(after) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("+ "))
    {
        let mut out = Vec::new();
        if !indent.is_empty() {
            out.push(Span::styled(indent.to_owned(), base));
        }
        let bullet_style = Style::default()
            .fg(tone_color(UiTone::Accent, theme))
            .add_modifier(Modifier::BOLD);
        out.push(Span::styled(trimmed[..2].to_owned(), bullet_style));
        if let Some(rest) = after.strip_prefix("[X] ").or_else(|| after.strip_prefix("[x] ")) {
            out.push(Span::styled(
                "[X] ".to_owned(),
                Style::default()
                    .fg(tone_color(UiTone::Success, theme))
                    .add_modifier(Modifier::BOLD),
            ));
            push_inline_org_spans(rest, base, theme, &mut out);
        } else if let Some(rest) = after.strip_prefix("[ ] ") {
            out.push(Span::styled(
                "[ ] ".to_owned(),
                Style::default()
                    .fg(tone_color(UiTone::Warning, theme))
                    .add_modifier(Modifier::BOLD),
            ));
            push_inline_org_spans(rest, base, theme, &mut out);
        } else {
            push_inline_org_spans(after, base, theme, &mut out);
        }
        return out;
    }

    // 6. Standard line with inline Org/Markdown emphasis (`code`, ~code~, =verbatim=, **bold**, [[link][label]])
    let mut out = Vec::new();
    push_inline_org_spans(line, base, theme, &mut out);
    out
}

#[cfg(test)]
#[path = "../../tests/unit/org_style.rs"]
mod org_style_tests;
