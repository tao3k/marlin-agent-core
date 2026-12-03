// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Public schema, tool-name, and capability-id constants for Aitia sidecar review.

use marlin_agent_runtime::ToolCapabilityId;

/// Schema version tag emitted by Marlin's ASP Open-EDB review summary projector.
pub const OPEN_EDB_REVIEW_SUMMARY_SCHEMA: &str = "marlin.asp.open-edb-review-summary.v1";
/// Canonical tool name exposed by `aitia serve-marlin-grpc` (`GetToolSchema`).
pub const AITIA_REVIEW_TOOL_NAME: &str = "aitia_review_step";
/// Canonical read-only capability identifier bound to [`AITIA_REVIEW_TOOL_NAME`].
pub const AITIA_REVIEW_CAPABILITY_ID: &str = "review";

pub(super) const AITIA_REVIEW_ALLOWED_PARAMS: &[&str] = &[
    "repo",
    "base_ref",
    "plan_sexp",
    "verification_dag",
    "quint_overlay_name",
    "quint_overlay_source",
    "lean_overlay_name",
    "lean_overlay_source",
    "vault_dir",
    "open_edb_summary",
    "repro_witnesses",
    "repro_witness_specs",
    "trace_conformance_specs",
    "repro_sandbox",
];

/// Canonical [`ToolCapabilityId`] (`"review"`) for read-only Aitia SDLC review tools.
#[must_use]
pub fn aitia_review_capability_id() -> ToolCapabilityId {
    match ToolCapabilityId::new(AITIA_REVIEW_CAPABILITY_ID) {
        Ok(id) => id,
        Err(_) => unreachable!("static 'review' capability id is always valid"),
    }
}

