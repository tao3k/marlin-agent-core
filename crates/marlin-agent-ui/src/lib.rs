// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Host-neutral declarative UI IR and rooted Scheme UI projection boundary.
//!
//! With `default-features = false`, this crate exposes the pure Rust UI IR
//! (`UiElement`, `UiWorkbench`, `UiEvent`, `UiIntent`, `UiMyGoProfileOverlay`)
//! with zero Gerbil C-ABI dependency. Enabling `scheme-ui` adds rooted C-ABI
//! decoding and VM session orchestration.

#![forbid(dead_code)]

mod element;
mod model;
#[cfg(feature = "scheme-ui")]
mod mygo_decode;
#[cfg(feature = "scheme-ui")]
mod projection;
#[cfg(feature = "scheme-ui")]
mod runtime;

#[cfg(feature = "scheme-ui")]
pub use element::decode_element;
pub use element::{
    UiBackground, UiBarSegment, UiBarSide, UiElement, UiInputAdornment, UiListSource, UiListValue,
    UiSize, UiSlotSource, UiSpan, UiTemplateSpan, UiTemplateValue, UiTone,
};
#[cfg(feature = "scheme-ui")]
pub use model::UiOpenFacts;
pub use model::{
    MYGO_RESTRICTED_SLOTS, UiBrowseDirection, UiBrowseRequest, UiBufferId, UiCharacterSelection,
    UiCommand, UiCommandArguments, UiCommandCandidates, UiCommandCapability, UiCommandName,
    UiComponentId, UiContent, UiEchoPolicy, UiEditorAction, UiEvent, UiFrame, UiFrameRegions,
    UiFrameRole, UiFrameSpec, UiIntent, UiKeyBinding, UiKeyCommand, UiKeyMode, UiKeyScope,
    UiKeyToken, UiLayoutPolicy, UiMyGoLayoutKind, UiMyGoPluginRuntime, UiMyGoProfileOverlay,
    UiMyGoSlotCardinality, UiMyGoSlotDeclaration, UiMyGoTargetKind, UiProfileName,
    UiProjectionError, UiRegion, UiReviewChoice, UiReviewMenu, UiRgb, UiScrollDirection,
    UiScrollTarget, UiStatusItem, UiStatusTone, UiTheme, UiToolReviewChoice, UiToolReviewDecision,
    UiToolReviewMenu, UiTranscriptPolicy, UiTransient, UiTransientForeign, UiTransientHead,
    UiTransientId, UiWindow, UiWorkbench,
};
#[cfg(feature = "scheme-ui")]
pub use mygo_decode::decode_mygo_profile_overlay;
#[cfg(feature = "scheme-ui")]
pub use projection::{
    decode_intent, decode_review_menu, decode_tool_review_menu, decode_workbench,
};
#[cfg(feature = "scheme-ui")]
pub use runtime::{
    UiLinkedExports, UiModule, UiNativeSession, UiPackageCommandSource, UiPackageEvent,
    dispatch_event, open_session, prepare_open_request, project_workbench,
};
