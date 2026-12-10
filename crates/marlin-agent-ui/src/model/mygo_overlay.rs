// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed MyGo cross-platform target profile overlays projected from `scheme/ui-mygo`.

use super::{UiComponentId, UiProjectionError};

/// Target surface class supported by `scheme/ui-mygo`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UiMyGoTargetKind {
    DesktopMacos,
    DesktopLinux,
    DesktopWindows,
    MobileIos,
    MobileAndroid,
    RemoteHeadless,
}

impl UiMyGoTargetKind {
    /// Canonical Scheme symbol spelling used by `scheme/ui-mygo`.
    pub fn as_scheme_symbol(self) -> &'static str {
        match self {
            Self::DesktopMacos => "desktop-macos",
            Self::DesktopLinux => "desktop-linux",
            Self::DesktopWindows => "desktop-windows",
            Self::MobileIos => "mobile-ios",
            Self::MobileAndroid => "mobile-android",
            Self::RemoteHeadless => "remote-headless",
        }
    }

    /// Canonical profile name exposed over `marlin.ui.v1.UiWorkbenchSnapshot`.
    pub fn profile_name(self) -> &'static str {
        match self {
            Self::DesktopMacos | Self::DesktopLinux | Self::DesktopWindows => "desktop-dev",
            Self::MobileIos => "ios-personal",
            Self::MobileAndroid => "android-personal",
            Self::RemoteHeadless => "remote-headless",
        }
    }

    /// Parse a Scheme target-kind symbol without silent fallback.
    pub fn from_scheme_symbol(raw: &str) -> Result<Self, UiProjectionError> {
        match raw {
            "desktop-macos" => Ok(Self::DesktopMacos),
            "desktop-linux" => Ok(Self::DesktopLinux),
            "desktop-windows" => Ok(Self::DesktopWindows),
            "mobile-ios" => Ok(Self::MobileIos),
            "mobile-android" => Ok(Self::MobileAndroid),
            "remote-headless" => Ok(Self::RemoteHeadless),
            _ => Err(UiProjectionError::Invalid("unknown MyGo target kind")),
        }
    }
}

/// Top-level layout composition kind declared by a MyGo target profile.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UiMyGoLayoutKind {
    DesktopSplit,
    MobileStack,
}

impl UiMyGoLayoutKind {
    /// Canonical Scheme symbol spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DesktopSplit => "desktop-split",
            Self::MobileStack => "mobile-stack",
        }
    }

    /// Parse a Scheme layout-kind symbol fail-closed.
    pub fn from_scheme_symbol(raw: &str) -> Result<Self, UiProjectionError> {
        match raw {
            "desktop-split" => Ok(Self::DesktopSplit),
            "mobile-stack" => Ok(Self::MobileStack),
            _ => Err(UiProjectionError::Invalid("unknown MyGo layout kind")),
        }
    }
}

/// Cardinality of a Scheme-declared plugin slot.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UiMyGoSlotCardinality {
    Single,
    List,
    Keyed,
}

impl UiMyGoSlotCardinality {
    /// Parse a Scheme slot cardinality symbol fail-closed.
    pub fn from_scheme_symbol(raw: &str) -> Result<Self, UiProjectionError> {
        match raw {
            "single" => Ok(Self::Single),
            "list" => Ok(Self::List),
            "keyed" => Ok(Self::Keyed),
            _ => Err(UiProjectionError::Invalid("unknown slot cardinality")),
        }
    }
}

/// Plugin execution runtime admitted on a MyGo surface.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UiMyGoPluginRuntime {
    Declarative,
    WebviewUntrusted,
    WasmUiIr,
    MygoJsWasm,
}

impl UiMyGoPluginRuntime {
    /// Parse a Scheme plugin runtime symbol fail-closed.
    pub fn from_scheme_symbol(raw: &str) -> Result<Self, UiProjectionError> {
        match raw {
            "declarative" => Ok(Self::Declarative),
            "webview-untrusted" => Ok(Self::WebviewUntrusted),
            "wasm-ui-ir" => Ok(Self::WasmUiIr),
            "mygo-js-wasm" => Ok(Self::MygoJsWasm),
            _ => Err(UiProjectionError::Invalid("unknown MyGo plugin runtime")),
        }
    }
}

/// One Scheme-declared host slot and its plugin trust boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UiMyGoSlotDeclaration {
    pub slot_id: UiComponentId,
    pub cardinality: UiMyGoSlotCardinality,
    pub fallback_renderer: UiComponentId,
    pub allow_untrusted_plugin: bool,
}

/// Restricted slots that may never host untrusted Marketplace plugins on any surface.
pub const MYGO_RESTRICTED_SLOTS: &[&str] = &["approval.gate", "host.auth", "host.secrets"];

/// Typed target profile overlay projected from `scheme/ui-mygo`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UiMyGoProfileOverlay {
    pub target_kind: UiMyGoTargetKind,
    pub layout_kind: UiMyGoLayoutKind,
    pub allowed_runtimes: Vec<UiMyGoPluginRuntime>,
    pub device_protocols: Vec<UiComponentId>,
    pub slots: Vec<UiMyGoSlotDeclaration>,
}

impl UiMyGoProfileOverlay {
    /// Whether `slot_id` is a restricted security boundary slot.
    pub fn is_restricted_slot(slot_id: &UiComponentId) -> bool {
        MYGO_RESTRICTED_SLOTS.contains(&slot_id.as_str())
    }

    /// Enforce both target runtime allowlist and slot trust boundary fail-closed.
    pub fn admit_plugin_slot(
        &self,
        slot_id: &UiComponentId,
        runtime: UiMyGoPluginRuntime,
        trusted: bool,
    ) -> bool {
        if !self.allowed_runtimes.contains(&runtime) {
            return false;
        }
        let Some(slot) = self.slots.iter().find(|decl| decl.slot_id == *slot_id) else {
            return false;
        };
        trusted || (!Self::is_restricted_slot(slot_id) && slot.allow_untrusted_plugin)
    }
}
