// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::ffi::OsString;

use marlin_agent_graph::DetourMode;
use marlin_gerbil_scheme::scheme_host_runtime::{
    parse_detour_mode, parse_scheme_ui_command, resolve_bridge_auth_header,
};

#[test]
fn resolve_bridge_auth_header_fails_closed_on_non_loopback_and_invalid_utf8() {
    assert_eq!(
        resolve_bridge_auth_header("127.0.0.1:0", Err(std::env::VarError::NotPresent)),
        Ok(None)
    );
    assert_eq!(
        resolve_bridge_auth_header("[::1]:8080", Err(std::env::VarError::NotPresent)),
        Ok(None)
    );
    assert!(
        resolve_bridge_auth_header("0.0.0.0:8080", Err(std::env::VarError::NotPresent))
            .is_err()
    );
    assert!(
        resolve_bridge_auth_header("0.0.0.0:8080", Ok("   ".to_owned())).is_err()
    );
    assert!(
        resolve_bridge_auth_header(
            "127.0.0.1:0",
            Err(std::env::VarError::NotUnicode(OsString::from("bad")))
        )
        .is_err()
    );
    assert_eq!(
        resolve_bridge_auth_header("0.0.0.0:8080", Ok("secret-tok".to_owned()))
            .unwrap()
            .as_deref(),
        Some("Bearer secret-tok")
    );
}

#[test]
fn parse_detour_mode_maps_scheme_symbols() {
    assert_eq!(
        parse_detour_mode("blocker-active"),
        DetourMode::BlockerActive
    );
    assert_eq!(
        parse_detour_mode("side-quest-active"),
        DetourMode::SideQuestActive
    );
    assert_eq!(parse_detour_mode("mainline"), DetourMode::Mainline);
    assert_eq!(parse_detour_mode("unexpected"), DetourMode::Mainline);
}

#[test]
fn parse_scheme_ui_command_denies_human_approval_and_privileged_bypasses() {
    for forbidden in [
        "scheme:task-human-approve",
        "scheme:task-human-approve def-turso-01",
        "  scheme:task-human-approve   def-turso-01  ",
        "task-human-approve",
        "scheme:task-propagate-defeater def:prem",
        "scheme:task-fleet-checkpoint cp:1",
        "scheme:unknown-action arg",
        "task-reopen sib-1",
        "scheme:",
        "",
    ] {
        assert_eq!(
            parse_scheme_ui_command(forbidden),
            None,
            "UI command `{forbidden}` must be rejected fail-closed"
        );
    }
}

#[test]
fn parse_scheme_ui_command_allows_declarative_ui_actions() {
    assert_eq!(
        parse_scheme_ui_command("scheme:task-reopen sib-1"),
        Some(("task-reopen", Some("sib-1".to_owned())))
    );
    assert_eq!(
        parse_scheme_ui_command("scheme:task-sandbox-verify sib:/bin/echo:ok"),
        Some(("task-sandbox-verify", Some("sib:/bin/echo:ok".to_owned())))
    );
    assert_eq!(
        parse_scheme_ui_command("  scheme:task-drill-l3  "),
        Some(("task-drill-l3", None))
    );
    assert_eq!(
        parse_scheme_ui_command("scheme:task-fleet-step"),
        Some(("task-fleet-step", None))
    );
}
