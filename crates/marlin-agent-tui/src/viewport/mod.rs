// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Transcript viewport projection, scroll anchoring, and terminal line wrapping.

mod core;
pub(crate) mod wrap;

pub(crate) use self::core::{
    ScrollAnchor, Transcript, TranscriptViewport, TranscriptViewportCache,
};
#[cfg(test)]
pub(crate) use self::core::{
    transcript_from_top, transcript_viewport, transcript_viewport_reference,
};
