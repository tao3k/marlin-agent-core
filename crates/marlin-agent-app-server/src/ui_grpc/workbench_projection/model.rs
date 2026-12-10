// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Projection of `marlin_agent_ui` theme, frame, layout, commands, regions, keymap,
//! and transients into `marlin.ui.v1` protobuf structures.

use std::collections::HashMap;

use marlin_agent_ui::{
    UiCommand as IrCommand, UiCommandArguments as IrCommandArguments,
    UiCommandCapability as IrCommandCapability, UiFrame as IrFrame, UiFrameRole,
    UiKeyBinding as IrKeyBinding, UiKeyCommand as IrKeyCommand, UiKeyMode as IrKeyMode,
    UiKeyScope as IrKeyScope, UiLayoutPolicy as IrLayoutPolicy, UiRegion as IrRegion,
    UiRgb as IrRgb, UiTheme as IrTheme, UiTransient as IrTransient,
    UiTransientForeign as IrTransientForeign,
};

use crate::wire::marlin::ui::v1::{
    UiCommand, UiCommandArguments, UiCommandRegion, UiEmptyMarker, UiExtensionRegion, UiFrame,
    UiKeyBinding, UiKeyScope, UiLayoutPolicy, UiRegion, UiRgb, UiStatusItem, UiStatusRegion,
    UiTheme, UiTranscriptPolicy, UiTransient, UiTransientForeign, UiTransientHead, UiWindow,
    ui_region,
};

use super::elements::{map_status_tone, project_ui_element_to_proto};

fn map_rgb(rgb: IrRgb) -> UiRgb {
    UiRgb {
        red: u32::from(rgb.red),
        green: u32::from(rgb.green),
        blue: u32::from(rgb.blue),
    }
}

/// Project a canonical Scheme `UiTheme` to `marlin.ui.v1.UiTheme`.
pub fn project_ui_theme_to_proto(theme: &IrTheme) -> UiTheme {
    UiTheme {
        canvas: Some(map_rgb(theme.canvas)),
        ink: Some(map_rgb(theme.ink)),
        bar: Some(map_rgb(theme.bar)),
        accent: Some(map_rgb(theme.accent)),
        info: Some(map_rgb(theme.info)),
        success: Some(map_rgb(theme.success)),
        warning: Some(map_rgb(theme.warning)),
        muted: Some(map_rgb(theme.muted)),
    }
}

/// Project a canonical Scheme `UiFrame` to `marlin.ui.v1.UiFrame`.
pub fn project_ui_frame_to_proto(frame: &IrFrame) -> UiFrame {
    UiFrame {
        id: frame.id.as_str().to_owned(),
        windows: frame
            .windows
            .iter()
            .map(|win| UiWindow {
                id: win.id.as_str().to_owned(),
                buffer_id: win.buffer.as_str().to_owned(),
            })
            .collect(),
        selected_window: frame.selected_window.as_str().to_owned(),
        minibuffer: frame.minibuffer.as_str().to_owned(),
        buffer_ids: frame
            .buffers
            .iter()
            .map(|buf| buf.as_str().to_owned())
            .collect(),
    }
}

/// Project a canonical Scheme `UiLayoutPolicy` to `marlin.ui.v1.UiLayoutPolicy`.
pub fn project_ui_layout_to_proto(layout: &IrLayoutPolicy) -> UiLayoutPolicy {
    let role_regions: HashMap<String, String> = UiFrameRole::ALL
        .into_iter()
        .map(|role| {
            (
                role.as_str().to_owned(),
                layout.regions.id(role).as_str().to_owned(),
            )
        })
        .collect();
    UiLayoutPolicy {
        frame_tree: Some(project_ui_element_to_proto(&layout.frame_tree)),
        role_regions,
        max_chatbox_rows: u32::from(layout.max_chatbox_rows),
        max_command_rows: u32::from(layout.max_command_rows),
        transcript_policy: Some(UiTranscriptPolicy {
            default_collapsed: layout.transcript_policy.default_collapsed,
            user_prefix: layout.transcript_policy.user_prefix.clone(),
            assistant_role: layout.transcript_policy.assistant_role.clone(),
            thinking_collapsed_role: layout.transcript_policy.thinking_collapsed_role.clone(),
            thinking_expanded_role: layout.transcript_policy.thinking_expanded_role.clone(),
        }),
    }
}

fn capability_name(capability: IrCommandCapability) -> &'static str {
    match capability {
        IrCommandCapability::Models => "models",
        IrCommandCapability::Model => "model",
        IrCommandCapability::Sessions => "sessions",
        IrCommandCapability::Session => "session",
        IrCommandCapability::Inspect => "inspect",
        IrCommandCapability::History => "history",
        IrCommandCapability::Workspace => "workspace",
        IrCommandCapability::ContextBudget => "context-budget",
        IrCommandCapability::Runtime => "runtime",
        IrCommandCapability::OpenMenu => "open-menu",
        IrCommandCapability::SelectProfile => "select-profile",
        IrCommandCapability::SelectBuffer => "select-buffer",
        IrCommandCapability::EnterTransient => "enter-transient",
        IrCommandCapability::KillProcess => "kill-process",
        IrCommandCapability::Envrc => "envrc",
        IrCommandCapability::ToggleThinking => "toggle-thinking",
        IrCommandCapability::Clear => "clear",
        IrCommandCapability::Helm => "helm",
        IrCommandCapability::SchemeAction => "scheme-action",
        IrCommandCapability::Deferred => "deferred",
    }
}

/// Project a canonical Scheme `UiCommand` to `marlin.ui.v1.UiCommand`.
pub fn project_ui_command_to_proto(command: &IrCommand) -> UiCommand {
    UiCommand {
        name: command.name.as_str().to_owned(),
        description: command.description.clone(),
        arguments: match command.arguments {
            IrCommandArguments::None => UiCommandArguments::None as i32,
            IrCommandArguments::Required => UiCommandArguments::Required as i32,
            IrCommandArguments::Optional => UiCommandArguments::Optional as i32,
        },
        capability: capability_name(command.capability).to_owned(),
        fixed_value: command.value.clone(),
    }
}

/// Project a canonical Scheme `UiRegion` to `marlin.ui.v1.UiRegion`.
pub fn project_ui_region_to_proto(region: &IrRegion) -> UiRegion {
    let kind = match region {
        IrRegion::Transcript => ui_region::Kind::Transcript(UiEmptyMarker {}),
        IrRegion::Composer => ui_region::Kind::Composer(UiEmptyMarker {}),
        IrRegion::Commands(commands) => ui_region::Kind::Commands(UiCommandRegion {
            commands: commands.iter().map(project_ui_command_to_proto).collect(),
        }),
        IrRegion::Status(items) => ui_region::Kind::Status(UiStatusRegion {
            items: items
                .iter()
                .map(|item| UiStatusItem {
                    id: item.id.as_str().to_owned(),
                    label: item.label.clone(),
                    compact_label: item.compact_label.clone(),
                    tone: map_status_tone(item.tone),
                    active_tone: map_status_tone(item.active_tone),
                    min_width: u32::from(item.min_width),
                    compact_below: u32::from(item.compact_below),
                    keep_priority: u32::from(item.keep_priority),
                })
                .collect(),
        }),
        IrRegion::Extension {
            id,
            label,
            focusable,
            content,
        } => ui_region::Kind::Extension(UiExtensionRegion {
            id: id.as_str().to_owned(),
            label: label.clone(),
            focusable: *focusable,
            content: Some(project_ui_element_to_proto(content)),
        }),
    };
    UiRegion { kind: Some(kind) }
}

/// Project a canonical Scheme `UiKeyBinding` to `marlin.ui.v1.UiKeyBinding`.
pub fn project_ui_key_binding_to_proto(binding: &IrKeyBinding) -> UiKeyBinding {
    let scope = match binding.scope {
        IrKeyScope::Global => UiKeyScope::Global as i32,
        IrKeyScope::Mode(IrKeyMode::Insert) => UiKeyScope::Insert as i32,
        IrKeyScope::Mode(IrKeyMode::Normal) => UiKeyScope::Normal as i32,
    };
    let (action_kind, command_name) = match &binding.command {
        IrKeyCommand::OpenCommands => ("open-commands", None),
        IrKeyCommand::Cancel => ("cancel", None),
        IrKeyCommand::Edit(_) => ("edit", None),
        IrKeyCommand::ReadCharacter(_) => ("read-character", None),
        IrKeyCommand::PrefixHint { .. } => ("prefix-hint", None),
        IrKeyCommand::Invoke(name) => ("invoke", Some(name.as_str().to_owned())),
        IrKeyCommand::Mode(IrKeyMode::Insert) => ("mode-insert", None),
        IrKeyCommand::Mode(IrKeyMode::Normal) => ("mode-normal", None),
    };
    UiKeyBinding {
        scope,
        sequence: binding
            .sequence
            .iter()
            .map(|token| token.as_str().to_owned())
            .collect(),
        action_kind: action_kind.to_owned(),
        command_name,
    }
}

/// Project a canonical Scheme `UiTransient` to `marlin.ui.v1.UiTransient`.
pub fn project_ui_transient_to_proto(transient: &IrTransient) -> UiTransient {
    UiTransient {
        id: transient.id.as_str().to_owned(),
        hint: Some(project_ui_element_to_proto(&transient.hint)),
        warning_hint: Some(project_ui_element_to_proto(&transient.warning_hint)),
        foreign: match transient.foreign {
            IrTransientForeign::Exit => UiTransientForeign::Exit as i32,
            IrTransientForeign::Warn => UiTransientForeign::Warn as i32,
            IrTransientForeign::Run => UiTransientForeign::Run as i32,
        },
        heads: transient
            .heads
            .iter()
            .map(|head| UiTransientHead {
                key: head.key.as_str().to_owned(),
                command_name: head.command.as_ref().map(|c| c.as_str().to_owned()),
                label: head.label.clone(),
                exit: head.exit,
            })
            .collect(),
    }
}
