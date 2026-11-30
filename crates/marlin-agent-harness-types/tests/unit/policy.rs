// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Strict ASP Rust coding-style and module-ownership gate for `marlin-agent-harness-types`.
//! Enforces 0 Error, 0 Warning, and 0 Info (`mode = deny`).

asp_rust::asp_rust_cargo_test_gate!(mode = deny);
