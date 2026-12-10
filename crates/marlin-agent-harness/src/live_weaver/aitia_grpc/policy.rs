// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Cedar read-only governance policy builders for Aitia & Dual-Component hunting.

use marlin_agent_tooling::AITIA_REVIEW_TOOL_NAME;

use crate::live_weaver::governance::{ProjectedCedarPolicySpec, ProjectedHarnessGovernance};

/// Fail-closed read-only Cedar governance policy permitting ONLY the read-only
/// `aitia_review_step` tool (`capability = "review"`, `write_allowed = false`).
#[must_use]
pub fn aitia_review_readonly_governance_policy() -> ProjectedHarnessGovernance {
    ProjectedHarnessGovernance {
        policy_id: "marlin-aitia-review-readonly-v1".to_owned(),
        write_allowed: false,
        allowed_capabilities: vec!["review".to_owned()],
        denied_capabilities: vec![
            "shell".to_owned(),
            "write".to_owned(),
            "edit".to_owned(),
            "mutation".to_owned(),
            "network".to_owned(),
        ],
        allowed_tools: vec![AITIA_REVIEW_TOOL_NAME.to_owned()],
        denied_tools: vec![
            "bash".to_owned(),
            "write_file".to_owned(),
            "edit_file".to_owned(),
        ],
        cedar_policies: vec![
            ProjectedCedarPolicySpec {
                policy_id: "permit-aitia-review-readonly".to_owned(),
                source: r#"permit(principal, action == Marlin::Action::"tool.review", resource == Marlin::Resource::"aitia_review_step") when { !context.is_write };"#
                    .to_owned(),
            },
            ProjectedCedarPolicySpec {
                policy_id: "forbid-any-write-tool".to_owned(),
                source: r#"forbid(principal, action, resource) when { context.is_write };"#
                    .to_owned(),
            },
        ],
        denial_message:
            "Fail-closed Cedar policy: only read-only `aitia_review_step` is permitted; all shell/write tools are forbidden."
                .to_owned(),
    }
}

/// Fail-closed read-only Cedar governance policy for Marlin's Dual-Component
/// Adaptive Formal Hunting loop, permitting BOTH read-only gRPC components:
/// - `workspace_search` (`capability = "search"`, Marlin ASP gRPC Component)
/// - `aitia_review_step` (`capability = "review"`, Aitia gRPC Component)
/// while strictly forbidding every write, edit, shell, mutation, or network tool.
#[must_use]
pub fn aitia_dual_component_hunting_readonly_governance_policy() -> ProjectedHarnessGovernance {
    ProjectedHarnessGovernance {
        policy_id: "marlin-dual-component-formal-hunting-readonly-v1".to_owned(),
        write_allowed: false,
        allowed_capabilities: vec!["review".to_owned(), "search".to_owned()],
        denied_capabilities: vec![
            "shell".to_owned(),
            "write".to_owned(),
            "edit".to_owned(),
            "mutation".to_owned(),
            "network".to_owned(),
        ],
        allowed_tools: vec![
            AITIA_REVIEW_TOOL_NAME.to_owned(),
            "workspace_search".to_owned(),
        ],
        denied_tools: vec![
            "bash".to_owned(),
            "write_file".to_owned(),
            "edit_file".to_owned(),
        ],
        cedar_policies: vec![
            ProjectedCedarPolicySpec {
                policy_id: "permit-aitia-review-readonly".to_owned(),
                source: r#"permit(principal, action == Marlin::Action::"tool.review", resource == Marlin::Resource::"aitia_review_step") when { !context.is_write };"#
                    .to_owned(),
            },
            ProjectedCedarPolicySpec {
                policy_id: "permit-asp-workspace-search-readonly".to_owned(),
                source: r#"permit(principal, action == Marlin::Action::"tool.search", resource == Marlin::Resource::"workspace_search") when { !context.is_write };"#
                    .to_owned(),
            },
            ProjectedCedarPolicySpec {
                policy_id: "forbid-any-write-tool".to_owned(),
                source: r#"forbid(principal, action, resource) when { context.is_write };"#
                    .to_owned(),
            },
        ],
        denial_message:
            "Fail-closed Cedar policy: only read-only `workspace_search` (ASP gRPC) and `aitia_review_step` (Aitia gRPC) are permitted; all shell/write tools are forbidden."
                .to_owned(),
    }
}
