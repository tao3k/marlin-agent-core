// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Native C-ABI projection of `scheme/ui-mygo` Target Profile Overlays and full
//! canonical `UiWorkbench` IR trees into `MyGoBridgeHost`.

use gerbil_scheme::{GerbilRuntime, IdentifierKind};
use marlin_agent_ui::{
    UiMyGoProfileOverlay, UiMyGoTargetKind, UiWorkbench, decode_mygo_profile_overlay,
    decode_workbench,
};

const ALL_MYGO_TARGETS: &[UiMyGoTargetKind] = &[
    UiMyGoTargetKind::DesktopMacos,
    UiMyGoTargetKind::DesktopLinux,
    UiMyGoTargetKind::DesktopWindows,
    UiMyGoTargetKind::MobileIos,
    UiMyGoTargetKind::MobileAndroid,
    UiMyGoTargetKind::RemoteHeadless,
];

/// Project all 6 authoritative `scheme/ui-mygo` Target Profile Overlays directly
/// over Gerbil C-ABI without any text serialization.
pub fn project_scheme_mygo_overlays(
    runtime: &GerbilRuntime,
    scheme_package_dir: &str,
) -> Result<Vec<UiMyGoProfileOverlay>, String> {
    let module = runtime
        .intern_identifier(IdentifierKind::Symbol, ":marlin-agent-core/ui-mygo/funcs")
        .map_err(|e| format!("intern ui-mygo module: {e}"))?;
    let export = runtime
        .intern_identifier(IdentifierKind::Symbol, "marlin-mygo-project-overlay")
        .map_err(|e| format!("intern marlin-mygo-project-overlay: {e}"))?;
    let proc_obj = runtime
        .resolve_package_export(scheme_package_dir, &module, &export)
        .map_err(|e| format!("resolve marlin-mygo-project-overlay: {e}"))?;

    let mut overlays = Vec::with_capacity(ALL_MYGO_TARGETS.len());
    for &target in ALL_MYGO_TARGETS {
        let arg = runtime
            .intern_identifier(IdentifierKind::Symbol, target.as_scheme_symbol())
            .map_err(|e| format!("intern target {:?}: {e}", target.as_scheme_symbol()))?;
        let raw = runtime
            .call_rooted(&proc_obj, &arg)
            .map_err(|e| format!("call marlin-mygo-project-overlay({target:?}): {e}"))?;
        let overlay = decode_mygo_profile_overlay(raw)
            .map_err(|e| format!("decode MyGo overlay ({target:?}): {e}"))?;
        overlays.push(overlay);
    }
    Ok(overlays)
}

/// Project a full canonical Scheme `UiWorkbench` tree for `target` directly from
/// `:marlin-agent-core/ui-mygo/funcs#marlin-mygo-project-workbench`.
pub fn project_scheme_mygo_workbench(
    runtime: &GerbilRuntime,
    scheme_package_dir: &str,
    target: UiMyGoTargetKind,
) -> Result<UiWorkbench, String> {
    let module = runtime
        .intern_identifier(IdentifierKind::Symbol, ":marlin-agent-core/ui-mygo/funcs")
        .map_err(|e| format!("intern ui-mygo module: {e}"))?;
    let export = runtime
        .intern_identifier(IdentifierKind::Symbol, "marlin-mygo-project-workbench")
        .map_err(|e| format!("intern marlin-mygo-project-workbench: {e}"))?;
    let proc_obj = runtime
        .resolve_package_export(scheme_package_dir, &module, &export)
        .map_err(|e| format!("resolve marlin-mygo-project-workbench: {e}"))?;
    let arg = runtime
        .intern_identifier(IdentifierKind::Symbol, target.as_scheme_symbol())
        .map_err(|e| format!("intern target {:?}: {e}", target.as_scheme_symbol()))?;
    let raw = runtime
        .call_rooted(&proc_obj, &arg)
        .map_err(|e| format!("call marlin-mygo-project-workbench({target:?}): {e}"))?;
    decode_workbench(raw).map_err(|e| format!("decode MyGo workbench ({target:?}): {e}"))
}

/// Detect the local host's default `UiMyGoTargetKind`.
pub fn host_mygo_target_kind() -> UiMyGoTargetKind {
    if cfg!(target_os = "macos") {
        UiMyGoTargetKind::DesktopMacos
    } else if cfg!(target_os = "windows") {
        UiMyGoTargetKind::DesktopWindows
    } else {
        UiMyGoTargetKind::DesktopLinux
    }
}
