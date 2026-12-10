// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Workbench snapshot assembly and UI event/intent wire codecs.

use marlin_agent_ui::{
    UiBufferId, UiCommandName, UiComponentId, UiEvent as IrEvent, UiIntent as IrIntent,
    UiProfileName, UiScrollDirection as IrScrollDirection, UiWorkbench as IrWorkbench,
};

use crate::wire::marlin::ui::v1::{
    SlotDeclaration, UiCommand, UiEmptyMarker, UiIntent, UiKeyBinding, UiRegion,
    UiScrollDirection, UiSimpleEventKind, UiTransient, UiWorkbenchSnapshot,
    dispatch_ui_event_request, ui_intent,
};

use super::model::{
    project_ui_command_to_proto, project_ui_frame_to_proto, project_ui_key_binding_to_proto,
    project_ui_layout_to_proto, project_ui_region_to_proto, project_ui_theme_to_proto,
    project_ui_transient_to_proto,
};

/// Inputs for projecting a canonical Scheme `UiWorkbench` into a wire snapshot.
pub struct WorkbenchSnapshotProjectionRequest<'a> {
    pub workbench: &'a IrWorkbench,
    pub generation: u64,
    pub profile_name: &'a str,
    pub model_label_override: Option<&'a str>,
    pub session_label_override: Option<&'a str>,
    pub focus_override: Option<&'a str>,
    pub slots: &'a [SlotDeclaration],
    pub extra_status_regions: Vec<UiRegion>,
    pub extra_commands: &'a [UiCommand],
    pub extra_keymap: &'a [UiKeyBinding],
    pub extra_transients: &'a [UiTransient],
}

/// Project a canonical Scheme `UiWorkbench` into a complete `UiWorkbenchSnapshot`.
pub fn project_ui_workbench_to_snapshot(
    request: WorkbenchSnapshotProjectionRequest<'_>,
) -> UiWorkbenchSnapshot {
    let mut regions: Vec<UiRegion> = request
        .workbench
        .regions
        .iter()
        .map(project_ui_region_to_proto)
        .collect();
    regions.extend(request.extra_status_regions);

    let mut commands: Vec<UiCommand> = request
        .workbench
        .commands()
        .iter()
        .map(project_ui_command_to_proto)
        .collect();
    commands.extend(request.extra_commands.iter().cloned());

    let mut keymap: Vec<UiKeyBinding> = request
        .workbench
        .keymap
        .iter()
        .map(project_ui_key_binding_to_proto)
        .collect();
    keymap.extend(request.extra_keymap.iter().cloned());

    let mut transients: Vec<UiTransient> = request
        .workbench
        .transients
        .iter()
        .map(project_ui_transient_to_proto)
        .collect();
    transients.extend(request.extra_transients.iter().cloned());

    UiWorkbenchSnapshot {
        generation: request.generation,
        profile_name: request.profile_name.to_owned(),
        model_label: request
            .model_label_override
            .unwrap_or(&request.workbench.model_label)
            .to_owned(),
        session_label: request
            .session_label_override
            .unwrap_or(&request.workbench.session_label)
            .to_owned(),
        focus_component_id: request
            .focus_override
            .unwrap_or(request.workbench.focus.as_str())
            .to_owned(),
        theme: Some(project_ui_theme_to_proto(&request.workbench.theme)),
        frame: Some(project_ui_frame_to_proto(&request.workbench.frame)),
        layout: Some(project_ui_layout_to_proto(&request.workbench.layout)),
        regions,
        commands,
        keymap,
        transients,
        slots: request.slots.to_vec(),
    }
}

/// Fail-closed decoder from a gRPC `DispatchUiEventRequest::event` to canonical `marlin_agent_ui::UiEvent`.
pub fn decode_dispatch_ui_event(
    event: &dispatch_ui_event_request::Event,
) -> Result<IrEvent, &'static str> {
    match event {
        dispatch_ui_event_request::Event::Simple(raw) => {
            match UiSimpleEventKind::try_from(*raw).map_err(|_| "unknown simple UI event")? {
                UiSimpleEventKind::NextFocus => Ok(IrEvent::NextFocus),
                UiSimpleEventKind::PreviousFocus => Ok(IrEvent::PreviousFocus),
                UiSimpleEventKind::Submit => Ok(IrEvent::Submit),
                UiSimpleEventKind::Dismiss => Ok(IrEvent::Dismiss),
                UiSimpleEventKind::ScrollUp => Ok(IrEvent::ScrollUp),
                UiSimpleEventKind::ScrollDown => Ok(IrEvent::ScrollDown),
                UiSimpleEventKind::Unspecified => Err("unspecified simple UI event"),
            }
        }
        dispatch_ui_event_request::Event::SelectFocus(target) => {
            UiComponentId::new(target)
                .map(IrEvent::SelectFocus)
                .map_err(|_| "invalid focus component id")
        }
        dispatch_ui_event_request::Event::SelectProfile(profile) => {
            UiProfileName::new(profile)
                .map(IrEvent::SelectProfile)
                .map_err(|_| "invalid profile name")
        }
        dispatch_ui_event_request::Event::SelectBuffer(buffer) => {
            UiBufferId::new(buffer)
                .map(IrEvent::SelectBuffer)
                .map_err(|_| "invalid buffer id")
        }
        dispatch_ui_event_request::Event::SelectListRow(row) => Ok(IrEvent::SelectListRow {
            list: UiComponentId::new(&row.list_id).map_err(|_| "invalid list id")?,
            row: UiComponentId::new(&row.row_id).map_err(|_| "invalid row id")?,
        }),
        dispatch_ui_event_request::Event::RecordCommand(cmd) => {
            UiCommandName::new(cmd)
                .map(IrEvent::RecordCommand)
                .map_err(|_| "invalid command name")
        }
        dispatch_ui_event_request::Event::SchemeAction(action) => Ok(IrEvent::SchemeAction {
            action: UiCommandName::new(&action.action).map_err(|_| "invalid scheme action name")?,
            argument: action.argument.clone(),
        }),
    }
}

/// Project a canonical `marlin_agent_ui::UiIntent` to `marlin.ui.v1.UiIntent`.
pub fn project_ui_intent_to_proto(intent: &IrIntent) -> UiIntent {
    let kind = match intent {
        IrIntent::SubmitDraft => ui_intent::Intent::SubmitDraft(UiEmptyMarker {}),
        IrIntent::Focus(id) => ui_intent::Intent::FocusComponentId(id.as_str().to_owned()),
        IrIntent::Scroll(IrScrollDirection::Up) => {
            ui_intent::Intent::Scroll(UiScrollDirection::Up as i32)
        }
        IrIntent::Scroll(IrScrollDirection::Down) => {
            ui_intent::Intent::Scroll(UiScrollDirection::Down as i32)
        }
        IrIntent::SelectBuffer(buffer) => {
            ui_intent::Intent::SelectBufferId(buffer.as_str().to_owned())
        }
    };
    UiIntent { intent: Some(kind) }
}
