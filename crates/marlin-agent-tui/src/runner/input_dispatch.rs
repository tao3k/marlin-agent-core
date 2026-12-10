// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Terminal key, command-menu, tool-review, and fallback paste/editor input dispatch.

use std::{io, sync::mpsc};

use marlin_agent_stream::ModelStreamingGateway;
use marlin_agent_ui::{UiBrowseDirection, UiEditorAction, UiPackageCommandSource};
use termion::event::Key;

use crate::{
    app::{
        App, MessageEvent, MessageSeverity, MessageSource, activate_deferred_command,
        apply_editor_mode, apply_ui_request, browse_menu, command_menu_active, publish_error,
        route_terminal_key, stage_ui_package, submit_tool_review, unexpected_stdin_eof,
    },
    input::TerminalInput,
    runtime_host::{ReplySender, TuiUiPackageConfig, UiHost, UiKeyAction},
};

pub(super) enum InputLoopControl {
    Handled,
    Continue,
    Break(&'static str),
}

pub(super) struct InputDispatchContext<'a, 'ui, G> {
    pub(super) app: &'a mut App,
    pub(super) ui: &'a mut UiHost<'ui>,
    pub(super) ui_package: &'a mut Option<TuiUiPackageConfig>,
    pub(super) gateway: &'a G,
    pub(super) runtime: &'a tokio::runtime::Runtime,
    pub(super) reply_tx: &'a ReplySender,
    pub(super) size: (u16, u16),
    pub(super) editor_width: u16,
}

pub(super) fn dispatch_terminal_input<G: ModelStreamingGateway + Clone + 'static>(
    ctx: &mut InputDispatchContext<'_, '_, G>,
    received: Result<io::Result<TerminalInput>, mpsc::RecvTimeoutError>,
) -> io::Result<InputLoopControl> {
    if let Ok(Ok(TerminalInput::Key(key))) = &received
        && let Some(control) = dispatch_key_input(ctx, *key)
    {
        return Ok(control);
    }

    let accepts_text = ctx.ui.accepts_text(ctx.app.command_draft.is_some());
    match received {
        Ok(Ok(TerminalInput::Key(Key::Ctrl('q')))) => return Ok(InputLoopControl::Break("ctrl-q")),
        Ok(Ok(TerminalInput::Key(Key::Ctrl('c')))) if ctx.app.interrupt() => {
            return Ok(InputLoopControl::Break("ctrl-c"));
        }
        Ok(Ok(TerminalInput::Key(Key::Ctrl('c')))) => {}
        Ok(Ok(TerminalInput::Key(Key::Esc))) => ctx.app.cancel(),
        Ok(Ok(TerminalInput::Key(Key::Char(c)))) if !c.is_control() && accepts_text => {
            ctx.app.composer.insert(c);
        }
        Ok(Ok(TerminalInput::Key(Key::Left))) if accepts_text => {
            ctx.app
                .edit(UiEditorAction::BackwardChar, ctx.size.0, true);
        }
        Ok(Ok(TerminalInput::Key(Key::Right))) if accepts_text => {
            ctx.app.edit(UiEditorAction::ForwardChar, ctx.size.0, true);
        }
        Ok(Ok(TerminalInput::Key(Key::Home))) if accepts_text => {
            ctx.app.edit(UiEditorAction::LineStart, ctx.size.0, true);
        }
        Ok(Ok(TerminalInput::Key(Key::End))) if accepts_text => {
            ctx.app.edit(UiEditorAction::LineEnd, ctx.size.0, true);
        }
        Ok(Ok(TerminalInput::Key(Key::Up))) if accepts_text => {
            ctx.app
                .edit(UiEditorAction::PreviousLine, ctx.editor_width, true);
        }
        Ok(Ok(TerminalInput::Key(Key::Down))) if accepts_text => {
            ctx.app
                .edit(UiEditorAction::NextLine, ctx.editor_width, true);
        }
        Ok(Ok(TerminalInput::Key(Key::Backspace))) if accepts_text => {
            ctx.app.composer.backspace();
        }
        Ok(Ok(TerminalInput::Key(Key::Delete))) if accepts_text => ctx.app.composer.delete(),
        Ok(Ok(TerminalInput::Key(Key::PageUp))) => ctx.app.scroll(true),
        Ok(Ok(TerminalInput::Key(Key::PageDown))) => ctx.app.scroll(false),
        Ok(Ok(TerminalInput::WheelWake)) => {}
        Ok(Ok(TerminalInput::Paste(text))) if accepts_text => {
            ctx.app.composer.insert_text(&text);
        }
        Ok(Ok(TerminalInput::PasteRejected)) => ctx.app.publish_message(MessageEvent {
            source: MessageSource::Input,
            severity: MessageSeverity::Warning,
            summary: "Paste rejected",
            detail: "Invalid UTF-8 or larger than 1 MiB.",
        }),
        Ok(Err(e)) => return Err(e),
        Err(mpsc::RecvTimeoutError::Disconnected) => return Err(unexpected_stdin_eof()),
        _ => {}
    }
    Ok(InputLoopControl::Handled)
}

fn dispatch_key_input<G: ModelStreamingGateway + Clone + 'static>(
    ctx: &mut InputDispatchContext<'_, '_, G>,
    key: Key,
) -> Option<InputLoopControl> {
    if let Some(prompt) = ctx.app.tool_review_prompt.as_mut() {
        match key {
            Key::Up => prompt.selected = prompt.selected.saturating_sub(1),
            Key::Down => {
                prompt.selected = (prompt.selected + 1).min(prompt.menu.choices.len() - 1);
            }
            Key::PageUp => {
                prompt.scroll = prompt.scroll.saturating_sub(ctx.size.1.saturating_sub(4));
            }
            Key::PageDown => {
                prompt.scroll = prompt.scroll.saturating_add(ctx.size.1.saturating_sub(4));
            }
            Key::Char('\n') => submit_tool_review(ctx.app, ctx.runtime),
            Key::Ctrl('q') => return Some(InputLoopControl::Break("ctrl-q")),
            _ => {}
        }
        return Some(InputLoopControl::Continue);
    }

    let menu_active = command_menu_active(ctx.app, ctx.ui);
    if menu_active && matches!(key, Key::Up | Key::Down) {
        let direction = if key == Key::Up {
            UiBrowseDirection::Previous
        } else {
            UiBrowseDirection::Next
        };
        browse_menu(ctx.app, ctx.ui, direction, 1);
        return Some(InputLoopControl::Continue);
    }
    if key == Key::Char('\t') && menu_active {
        let completed = ctx
            .app
            .selected_command()
            .and_then(|name| {
                ctx.ui
                    .complete_selected_command(&ctx.app.command_candidates, name)
            })
            .or_else(|| {
                ctx.ui
                    .complete_command(&ctx.app.command_lookup_query(), &ctx.app.command_candidates)
            });
        if let Some(completed) = completed {
            ctx.app.accept_command_completion(&completed);
        }
        ctx.app.command_selection = None;
        ctx.app.command_selection_locked = false;
        return Some(InputLoopControl::Continue);
    }
    if key == Key::Char('\n') && menu_active {
        match ctx.ui.accept_command(
            &ctx.app.command_lookup_query(),
            &ctx.app.command_candidates,
            ctx.app.selected_command(),
        ) {
            Ok(Some(completed)) => {
                if ctx.app.accept_command_completion(&completed)
                    && activate_deferred_command(
                        ctx.app,
                        ctx.ui,
                        UiPackageCommandSource::Command,
                    )
                {
                    ctx.app.submit(ctx.gateway, ctx.runtime, ctx.reply_tx);
                    apply_ui_request(ctx.app, ctx.ui);
                }
            }
            Ok(None) => {}
            Err(error) => publish_error(ctx.app, MessageSource::Ui, "Command menu failed", &error),
        }
        return Some(InputLoopControl::Continue);
    }

    let mut routed = route_terminal_key(ctx.app, ctx.ui, key);
    if ctx.ui_package.is_some()
        && ctx.app.command_draft.is_none()
        && (ctx.ui.has_undefined_key_sequence()
            || (matches!(routed, Ok(UiKeyAction::Unhandled)) && matches!(key, Key::Alt(_))))
        && stage_ui_package(ctx.app, ctx.ui, ctx.ui_package)
    {
        ctx.ui.retry_undefined_key_sequence();
        routed = route_terminal_key(ctx.app, ctx.ui, key);
    }
    match routed {
        Ok(UiKeyAction::Handled) => Some(InputLoopControl::Continue),
        Ok(UiKeyAction::Cancel) => {
            if ctx.app.command_draft.is_none()
                && ctx.ui.accepts_text(false)
                && ctx.app.composer.clear_selection()
            {
                ctx.app.composer.clamp_normal_cursor();
                return Some(InputLoopControl::Continue);
            }
            ctx.app.cancel();
            apply_ui_request(ctx.app, ctx.ui);
            Some(InputLoopControl::Continue)
        }
        Ok(UiKeyAction::Mode(mode)) => {
            apply_editor_mode(ctx.app, ctx.ui, mode);
            Some(InputLoopControl::Continue)
        }
        Ok(UiKeyAction::Edit(action)) => {
            ctx.app.edit(
                action,
                ctx.editor_width,
                ctx.ui.accepts_text(ctx.app.command_draft.is_some()),
            );
            Some(InputLoopControl::Continue)
        }
        Ok(UiKeyAction::InvokeCommand(name)) => {
            if ctx.app.prepare_bound_command(&name)
                && activate_deferred_command(
                    ctx.app,
                    ctx.ui,
                    UiPackageCommandSource::KeyBinding,
                )
            {
                ctx.app.submit(ctx.gateway, ctx.runtime, ctx.reply_tx);
                apply_ui_request(ctx.app, ctx.ui);
            }
            Some(InputLoopControl::Continue)
        }
        Ok(UiKeyAction::Submit) => {
            if activate_deferred_command(ctx.app, ctx.ui, UiPackageCommandSource::Command) {
                ctx.app.submit(ctx.gateway, ctx.runtime, ctx.reply_tx);
                apply_ui_request(ctx.app, ctx.ui);
            }
            Some(InputLoopControl::Continue)
        }
        Ok(UiKeyAction::OpenCommands) => {
            ctx.app.toggle_command();
            Some(InputLoopControl::Continue)
        }
        Ok(UiKeyAction::Scroll(up)) => {
            ctx.app.scroll(up);
            Some(InputLoopControl::Continue)
        }
        Ok(UiKeyAction::Unhandled) => None,
        Err(error) => {
            publish_error(ctx.app, MessageSource::Ui, "UI event failed", &error);
            Some(InputLoopControl::Continue)
        }
    }
}
