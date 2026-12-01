// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! ASP Rust coding-style and module-ownership gate for `marlin-agent-app-server`.
//! Fail-closed on every `Error`, `Warning`, and `Info` finding (`0 Error`, `0 Warning`, `0 Info`).

asp_rust::asp_rust_cargo_test_gate!(mode = deny);
