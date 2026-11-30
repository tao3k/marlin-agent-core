// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

#[path = "integration/conversation_journal_gate.rs"]
mod conversation_journal_gate;
#[path = "integration/session_storage_gate.rs"]
mod session_storage_gate;

asp_rust::asp_rust_cargo_test_gate!(
    advice = allow,
    config = {
        asp_rust::default_asp_rust_config().with_cargo_test_advice_allow_explanation(
            "scope=marlin-agent-sessions non-blocking Info advice only (Error and Warning remain fail-closed at 0); owner=sessions-maintainers; finding_category=docs-and-api-advisory; why_safe_now=all blocking Error and Warning findings are zero and conversation journal and session storage invariants are enforced by unit and integration tests; cleanup_trigger=promote to strict mode=deny once remaining Info advisories are retired",
        )
    }
);
