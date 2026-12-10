// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Stability and confinement tests for `app::asp_supervisor`.

use marlin_agent_runtime::TokioAgentRuntime;

use super::spawn_managed_asp_gateway;

#[test]
fn asp_watch_channel_coalesces_burst_progress_monotonically_in_constant_memory() {
    let rt = TokioAgentRuntime::build_current_thread_tokio_runtime().expect("tokio runtime");
    let mut app = crate::app::App::new(marlin_agent_protocol::ModelEndpoint::new(
        "provider", "model",
    ));
    let (tx, rx) = tokio::sync::watch::channel::<Option<(usize, usize)>>(None);
    app.asp_hydrating = Some(rx);
    app.asp_live_status.connected = true;
    app.asp_live_status.hydrating = true;

    let mut high_water = 0usize;
    for step in 1..=5_000usize {
        let entities = step * 3;
        high_water = high_water.max(entities);
        let _ = tx.send(Some((high_water, 5_000 - step + 1)));
    }
    assert!(app.poll_search_index(rt.handle()));
    assert_eq!(app.asp_live_status.hydrated_entities, 15_000);
    assert!(app.asp_live_status.hydrating);
    assert!(app.asp_hydrating.is_some());

    let _ = tx.send(Some((15_042, 0)));
    drop(tx);
    assert!(app.poll_search_index(rt.handle()));
    assert_eq!(app.asp_live_status.hydrated_entities, 15_042);
    assert!(!app.asp_live_status.hydrating);
    assert!(app.asp_hydrating.is_none());
}

#[test]
fn asp_watch_channel_clears_spinner_on_unexpected_sender_drop() {
    let rt = TokioAgentRuntime::build_current_thread_tokio_runtime().expect("tokio runtime");
    let mut app = crate::app::App::new(marlin_agent_protocol::ModelEndpoint::new(
        "provider", "model",
    ));
    let (tx, rx) = tokio::sync::watch::channel::<Option<(usize, usize)>>(None);
    app.asp_hydrating = Some(rx);
    app.asp_live_status.connected = true;
    app.asp_live_status.hydrating = true;
    drop(tx);

    assert!(app.poll_search_index(rt.handle()));
    assert!(!app.asp_live_status.hydrating);
    assert!(app.asp_hydrating.is_none());
}

#[cfg(unix)]
#[test]
fn spawn_managed_asp_gateway_reaps_child_when_boot_json_is_malformed() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("bad-asp-gateway.sh");
    let pid_file = dir.path().join("child.pid");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ > {}\necho 'NOT_VALID_JSON'\nsleep 30\n",
            pid_file.display()
        ),
    )
    .expect("write mock script");
    let mut perms = std::fs::metadata(&script).expect("meta").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");

    assert!(spawn_managed_asp_gateway(&script).is_none());

    let pid: i32 = std::fs::read_to_string(&pid_file)
        .expect("pid file")
        .trim()
        .parse()
        .expect("pid int");
    let alive = is_pid_alive(pid);
    assert!(
        !alive,
        "SM4 orphan child leak: bad-asp-gateway PID {pid} survived malformed boot JSON"
    );
}

#[cfg(unix)]
fn is_pid_alive(pid: i32) -> bool {
    if pid <= 1 {
        return false;
    }
    // SAFETY: signal 0 probes process existence without delivering a signal.
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(unix)]
#[test]
fn sm20_spawn_managed_asp_gateway_rejects_oversize_boot_line_and_reaps_child() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("giant-boot-asp-gateway.sh");
    let pid_file = dir.path().join("giant.pid");
    let pad = "x".repeat(256 * 1024);
    let payload_file = dir.path().join("boot.json");
    std::fs::write(
        &payload_file,
        format!("{{\"endpoint\":\"http://127.0.0.1:1\",\"providers\":[],\"pad\":\"{pad}\"}}\n"),
    )
    .expect("write giant boot json");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ > {}\ncat {}\nsleep 30\n",
            pid_file.display(),
            payload_file.display()
        ),
    )
    .expect("write mock script");
    let mut perms = std::fs::metadata(&script).expect("meta").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");

    assert!(
        spawn_managed_asp_gateway(&script).is_none(),
        "SM20 unbounded read_line accepted a 256 KiB boot frame exceeding 64 KiB cap!"
    );

    let pid: i32 = std::fs::read_to_string(&pid_file)
        .expect("pid file")
        .trim()
        .parse()
        .expect("pid int");
    let alive = is_pid_alive(pid);
    assert!(
        !alive,
        "SM20 orphan child leak: giant-boot-asp-gateway PID {pid} survived oversize boot frame refusal"
    );
}
