// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Default MyGo overlays, workbench snapshot synthesis, and runtime denial/enum mapping.

use std::collections::HashMap;

use marlin_agent_runtime::plugin::{
    PanelRuntimeKind as RuntimePanelKind, PluginDenial, SlotCardinality as RuntimeSlotCardinality,
};

use crate::wire::marlin::{
    plugin::v1::PanelRuntimeKind,
    primitives::v1::{DenialCode, TargetKind, TypedDenial},
    ui::v1::{
        SlotCardinality, SlotDeclaration, UiCommand, UiCommandArguments, UiElement,
        UiElementSequence, UiLayoutPolicy, UiRegion, UiRgb, UiSlotNode, UiSlotSource, UiSpan,
        UiStatusItem, UiStatusRegion, UiTextNode, UiTheme, UiTone, UiWorkbenchSnapshot,
        ui_element, ui_region,
    },
};

use super::{
    state::{BridgeState, OverlayLayoutKind, SchemeOverlayProjection},
    workbench_projection::{WorkbenchSnapshotProjectionRequest, project_ui_workbench_to_snapshot},
};

pub(super) fn default_slots() -> Vec<SlotDeclaration> {
    vec![
        SlotDeclaration {
            slot_id: "workbench.main".to_owned(),
            cardinality: SlotCardinality::Single as i32,
            fallback_renderer: "host.main".to_owned(),
            allow_untrusted_plugin: true,
        },
        SlotDeclaration {
            slot_id: "workbench.inspector".to_owned(),
            cardinality: SlotCardinality::Single as i32,
            fallback_renderer: "host.inspector".to_owned(),
            allow_untrusted_plugin: true,
        },
        SlotDeclaration {
            slot_id: "workbench.tool-card".to_owned(),
            cardinality: SlotCardinality::Keyed as i32,
            fallback_renderer: "host.tool-card".to_owned(),
            allow_untrusted_plugin: true,
        },
        SlotDeclaration {
            slot_id: "approval.gate".to_owned(),
            cardinality: SlotCardinality::Single as i32,
            fallback_renderer: "host.gate".to_owned(),
            allow_untrusted_plugin: false,
        },
    ]
}

pub(super) fn default_theme() -> UiTheme {
    UiTheme {
        canvas: Some(UiRgb {
            red: 40,
            green: 44,
            blue: 52,
        }),
        ink: Some(UiRgb {
            red: 187,
            green: 194,
            blue: 207,
        }),
        bar: Some(UiRgb {
            red: 28,
            green: 31,
            blue: 36,
        }),
        accent: Some(UiRgb {
            red: 198,
            green: 120,
            blue: 221,
        }),
        info: Some(UiRgb {
            red: 81,
            green: 175,
            blue: 239,
        }),
        success: Some(UiRgb {
            red: 152,
            green: 190,
            blue: 101,
        }),
        warning: Some(UiRgb {
            red: 236,
            green: 190,
            blue: 123,
        }),
        muted: Some(UiRgb {
            red: 115,
            green: 121,
            blue: 126,
        }),
    }
}

pub(super) fn default_profile_overlays() -> Vec<SchemeOverlayProjection> {
    let base_slots = default_slots();
    let desktop_runtimes = vec![
        PanelRuntimeKind::Declarative,
        PanelRuntimeKind::WebviewUntrusted,
        PanelRuntimeKind::WasmUiIr,
        PanelRuntimeKind::MygoJsWasm,
    ];
    let desktop_protocols = vec![
        "device.desktop.clipboard".to_owned(),
        "device.desktop.notifications".to_owned(),
        "device.desktop.files-picker".to_owned(),
    ];
    vec![
        SchemeOverlayProjection {
            target_kind: TargetKind::DesktopMacos,
            profile_name: "desktop-dev".to_owned(),
            layout_kind: OverlayLayoutKind::new("desktop-split"),
            allowed_runtimes: desktop_runtimes.clone(),
            device_protocols: desktop_protocols.clone(),
            slots: base_slots.clone(),
        },
        SchemeOverlayProjection {
            target_kind: TargetKind::DesktopLinux,
            profile_name: "desktop-dev".to_owned(),
            layout_kind: OverlayLayoutKind::new("desktop-split"),
            allowed_runtimes: desktop_runtimes.clone(),
            device_protocols: desktop_protocols.clone(),
            slots: base_slots.clone(),
        },
        SchemeOverlayProjection {
            target_kind: TargetKind::DesktopWindows,
            profile_name: "desktop-dev".to_owned(),
            layout_kind: OverlayLayoutKind::new("desktop-split"),
            allowed_runtimes: desktop_runtimes,
            device_protocols: desktop_protocols,
            slots: base_slots.clone(),
        },
        SchemeOverlayProjection {
            target_kind: TargetKind::MobileIos,
            profile_name: "ios-personal".to_owned(),
            layout_kind: OverlayLayoutKind::new("mobile-stack"),
            allowed_runtimes: vec![PanelRuntimeKind::Declarative],
            device_protocols: vec![
                "device.ios.photos".to_owned(),
                "device.ios.eventkit".to_owned(),
                "device.ios.contacts".to_owned(),
                "device.ios.voice".to_owned(),
                "device.ios.share-extension".to_owned(),
            ],
            slots: base_slots.clone(),
        },
        SchemeOverlayProjection {
            target_kind: TargetKind::MobileAndroid,
            profile_name: "android-personal".to_owned(),
            layout_kind: OverlayLayoutKind::new("mobile-stack"),
            allowed_runtimes: vec![PanelRuntimeKind::Declarative],
            device_protocols: vec![
                "device.android.content-resolver".to_owned(),
                "device.android.notifications".to_owned(),
                "device.android.intents".to_owned(),
            ],
            slots: base_slots.clone(),
        },
        SchemeOverlayProjection {
            target_kind: TargetKind::RemoteHeadless,
            profile_name: "remote-headless".to_owned(),
            layout_kind: OverlayLayoutKind::new("desktop-split"),
            allowed_runtimes: vec![PanelRuntimeKind::Declarative],
            device_protocols: Vec::new(),
            slots: base_slots,
        },
    ]
}

pub(super) fn host_target_kind() -> TargetKind {
    if cfg!(target_os = "macos") {
        TargetKind::DesktopMacos
    } else if cfg!(target_os = "windows") {
        TargetKind::DesktopWindows
    } else {
        TargetKind::DesktopLinux
    }
}

pub(super) fn profile_for_target(st: &BridgeState, kind: i32) -> &str {
    if let Some(overlay) = st.overlays.get(&kind) {
        return overlay.profile_name.as_str();
    }
    match TargetKind::try_from(kind).unwrap_or(TargetKind::Unspecified) {
        TargetKind::MobileIos => "ios-personal",
        TargetKind::MobileAndroid => "android-personal",
        TargetKind::RemoteHeadless => "remote-headless",
        _ => "desktop-dev",
    }
}

fn build_task_actor_status_regions(task_actors: &crate::TaskActorControlPlane) -> Vec<UiRegion> {
    let snap = task_actors.snapshot();
    if snap.actors.is_empty() {
        return Vec::new();
    }
    let (running, settled, failed) = snap.actors.values().fold(
        (0usize, 0usize, 0usize),
        |(running, settled, failed), record| match record.cursor.status {
            marlin_agent_runtime::TaskActorStatus::OpenFocus
            | marlin_agent_runtime::TaskActorStatus::Running
            | marlin_agent_runtime::TaskActorStatus::WaitingSteering => {
                (running + 1, settled, failed)
            }
            marlin_agent_runtime::TaskActorStatus::Settled => (running, settled + 1, failed),
            marlin_agent_runtime::TaskActorStatus::Failed
            | marlin_agent_runtime::TaskActorStatus::Aborted => (running, settled, failed + 1),
        },
    );
    let (label, compact_label, tone) = if running > 0 {
        let lbl = if failed > 0 {
            format!("Tasks: {running} running · {failed} err")
        } else {
            format!("Tasks: {running} running")
        };
        (lbl, format!("T:{running}"), UiTone::Warning)
    } else if failed > 0 {
        (
            format!("Tasks: {failed} failed"),
            format!("T:{failed}!"),
            UiTone::Warning,
        )
    } else {
        (
            format!("Tasks: {settled} done"),
            format!("T:{settled}"),
            UiTone::Success,
        )
    };
    vec![UiRegion {
        kind: Some(ui_region::Kind::Status(UiStatusRegion {
            items: vec![UiStatusItem {
                id: "task-actors".to_owned(),
                label,
                compact_label,
                tone: tone as i32,
                active_tone: UiTone::Accent as i32,
                min_width: 36,
                compact_below: 64,
                keep_priority: 90,
            }],
        })),
    }]
}

pub(super) fn build_snapshot(
    st: &BridgeState,
    task_actors: &crate::TaskActorControlPlane,
) -> UiWorkbenchSnapshot {
    build_snapshot_for_session(st, &st.session_label, task_actors)
}

pub(super) fn build_snapshot_for_session(
    st: &BridgeState,
    raw_session_id: &str,
    task_actors: &crate::TaskActorControlPlane,
) -> UiWorkbenchSnapshot {
    let session_label = st.normalize_session_id(raw_session_id);
    let session_state = st.session_workbenches.get(session_label);
    let generation = session_state.map_or(st.generation, |s| s.generation);
    let profile_name = session_state.map_or(st.profile_name.as_str(), |s| s.profile_name.as_str());
    let model_label = session_state.map_or(st.model_label.as_str(), |s| s.model_label.as_str());
    let focus_id = session_state.map_or(st.focus_id.as_str(), |s| s.focus_id.as_str());
    let slots = session_state.map_or(st.slots.as_slice(), |s| s.slots.as_slice());
    let task_regions = build_task_actor_status_regions(task_actors);

    if let Some(workbench) = &st.scheme_workbench {
        return project_ui_workbench_to_snapshot(WorkbenchSnapshotProjectionRequest {
            workbench,
            generation,
            profile_name,
            model_label_override: Some(model_label),
            session_label_override: Some(session_label),
            focus_override: Some(focus_id),
            slots,
            extra_status_regions: task_regions,
            extra_commands: &st.scheme_commands,
            extra_keymap: &st.scheme_keymap,
            extra_transients: &st.scheme_transients,
        });
    }

    let main_slot = UiElement {
        node: Some(ui_element::Node::Slot(UiSlotNode {
            source: UiSlotSource::NamedPluginSlot as i32,
            slot_id: Some("workbench.main".to_owned()),
        })),
    };
    let status_text = UiElement {
        node: Some(ui_element::Node::Text(UiTextNode {
            spans: vec![UiSpan {
                text: format!("profile={profile_name} gen={generation}"),
                tone: UiTone::Info as i32,
            }],
        })),
    };
    UiWorkbenchSnapshot {
        generation,
        profile_name: profile_name.to_owned(),
        model_label: model_label.to_owned(),
        session_label: session_label.to_owned(),
        focus_component_id: focus_id.to_owned(),
        theme: Some(default_theme()),
        frame: None,
        layout: Some(UiLayoutPolicy {
            frame_tree: Some(UiElement {
                node: Some(ui_element::Node::Rows(UiElementSequence {
                    children: vec![main_slot, status_text],
                })),
            }),
            role_regions: HashMap::new(),
            max_chatbox_rows: 10,
            max_command_rows: 10,
            transcript_policy: None,
        }),
        regions: task_regions,
        commands: if st.scheme_commands.is_empty() {
            vec![
                UiCommand {
                    name: "select-buffer".to_owned(),
                    description: "Switch active Scheme workbench buffer".to_owned(),
                    arguments: UiCommandArguments::Optional as i32,
                    capability: "ui.buffer".to_owned(),
                    fixed_value: None,
                },
                UiCommand {
                    name: "split-vertical".to_owned(),
                    description: "Split workbench pane vertically".to_owned(),
                    arguments: UiCommandArguments::None as i32,
                    capability: "ui.layout".to_owned(),
                    fixed_value: None,
                },
            ]
        } else {
            st.scheme_commands.clone()
        },
        keymap: st.scheme_keymap.clone(),
        transients: st.scheme_transients.clone(),
        slots: slots.to_vec(),
    }
}

pub(super) fn map_denial(err: PluginDenial) -> TypedDenial {
    let (code, msg) = match err {
        PluginDenial::UnknownPublisher => (DenialCode::Unauthorized, "unknown publisher key"),
        PluginDenial::InvalidSignature => {
            (DenialCode::InvalidSignature, "invalid Ed25519 signature")
        }
        PluginDenial::UnsupportedContract => (
            DenialCode::UnsupportedContract,
            "unsupported plugin contract",
        ),
        PluginDenial::MissingCapability(_) => (
            DenialCode::CapabilityNotGranted,
            "required plugin capability not granted",
        ),
        PluginDenial::ScopeMismatch => (
            DenialCode::CapabilityNotGranted,
            "restricted slot or unauthorized scope",
        ),
        PluginDenial::StaleActivation => (DenialCode::StaleGeneration, "stale plugin generation"),
        _ => (DenialCode::InvalidDeclaration, "invalid plugin declaration"),
    };
    TypedDenial {
        code: code as i32,
        message: msg.to_owned(),
        owner_id: Some("marlin-agent-runtime".to_owned()),
        details: HashMap::new(),
    }
}

pub(super) fn to_proto_runtime(rt: RuntimePanelKind) -> i32 {
    match rt {
        RuntimePanelKind::Declarative => PanelRuntimeKind::Declarative as i32,
        RuntimePanelKind::WebviewUntrusted => PanelRuntimeKind::WebviewUntrusted as i32,
        RuntimePanelKind::WasmUiIr => PanelRuntimeKind::WasmUiIr as i32,
        RuntimePanelKind::MygoJsWasm => PanelRuntimeKind::MygoJsWasm as i32,
    }
}

pub(super) fn to_proto_cardinality(c: RuntimeSlotCardinality) -> i32 {
    match c {
        RuntimeSlotCardinality::Single => SlotCardinality::Single as i32,
        RuntimeSlotCardinality::List => SlotCardinality::List as i32,
        RuntimeSlotCardinality::Keyed => SlotCardinality::Keyed as i32,
    }
}
