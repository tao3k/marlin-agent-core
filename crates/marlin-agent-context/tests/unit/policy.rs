// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! ASP Rust coding-style and module-ownership gate for `marlin-agent-context`.
//! Fail-closed on every `Error` and `Warning` finding (`0 Error`, `0 Warning`).

asp_rust::asp_rust_cargo_test_gate!(
    advice = allow,
    config = {
        asp_rust::default_asp_rust_config().with_cargo_test_advice_allow_explanation(
            "scope=marlin-agent-context non-blocking Info advice only (Error and Warning remain fail-closed at 0); owner=context-maintainers; finding_category=docs-and-control-flow-advisory; why_safe_now=all blocking Error and Warning findings are zero and context governance, org-memory, and artifact scope invariants are enforced by unit and integration tests; cleanup_trigger=promote to strict mode=deny once remaining Info advisories are retired",
        )
    }
);
