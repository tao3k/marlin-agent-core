// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

// Legacy LoopProgram unit tests remain under deprecation retirement (SM25).
#![allow(deprecated)]

#[path = "unit/kernel/mod.rs"]
mod kernel;

asp_rust::asp_rust_cargo_test_gate!(
    advice = allow,
    config = {
        asp_rust::default_asp_rust_config().with_cargo_test_advice_allow_explanation(
            "scope=marlin-agent-kernel non-blocking Info advice only (Error and Warning remain fail-closed at 0); owner=kernel-maintainers; finding_category=docs-and-control-flow-advisory; why_safe_now=all blocking Error and Warning findings are zero and governance plane, admission gate, and circuit-breaker invariants are enforced by unit and Quint MBT suites; cleanup_trigger=promote to strict mode=deny once remaining Info advisories are retired",
        )
    }
);
