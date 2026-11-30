// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::{
    path::Path,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{Child, Command},
};

pub(super) async fn spawn_scheme_host_with_fleet(
    gate_id: &str,
    turso_path: &Path,
    fleet_checkpoint_key: Option<&str>,
) -> (
    Child,
    String,
    Option<String>,
    tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_marlin-scheme-host"));
    cmd.env("MARLIN_BRIDGE_ADDR", "127.0.0.1:0")
        .env("MARLIN_BRIDGE_TURSO_PATH", turso_path)
        .env("MARLIN_BRIDGE_GATE_ID", gate_id)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    if let Some(key) = fleet_checkpoint_key {
        cmd.env("MARLIN_SCHEME_FLEET_CHECKPOINT_KEY", key);
        cmd.env(
            "MARLIN_SCHEME_LLM_LOOPBACK_RESPONSE",
            "deterministic-scheme-host-s26-payload",
        );
        cmd.env("MARLIN_SCHEME_SANDBOX_ALLOWLIST", "/bin/echo");
        if let Some(parent_dir) = turso_path.parent() {
            cmd.env("MARLIN_SCHEME_SANDBOX_ROOT", parent_dir);
        }
    }
    let mut child = cmd.spawn().expect("spawn marlin-scheme-host binary");
    let stdout = child.stdout.take().expect("piped stdout");
    let mut lines = BufReader::new(stdout).lines();
    let mut fleet_boot_line = None;
    let addr = loop {
        let line = tokio::time::timeout(Duration::from_secs(180), lines.next_line())
            .await
            .expect("timed out waiting for marlin-scheme-host READY line")
            .expect("read stdout line")
            .expect("marlin-scheme-host exited before printing READY");
        if line.starts_with("FLEET_BOOT ") {
            fleet_boot_line = Some(line);
            continue;
        }
        if let Some(rest) = line.strip_prefix("READY ") {
            break rest.trim().to_owned();
        }
        panic!("unexpected stdout line before READY: {line}");
    };
    (child, format!("http://{addr}"), fleet_boot_line, lines)
}

pub(super) async fn spawn_scheme_host(gate_id: &str, turso_path: &Path) -> (Child, String) {
    let (child, ep, _boot, _lines) = spawn_scheme_host_with_fleet(gate_id, turso_path, None).await;
    (child, ep)
}

pub(super) async fn stop_scheme_host(mut child: Child) {
    #[cfg(unix)]
    {
        if let Some(pid) = child.id() {
            let status = std::process::Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status()
                .expect("send SIGTERM to marlin-scheme-host");
            assert!(status.success(), "kill -TERM failed");
        }
        let exit = tokio::time::timeout(Duration::from_secs(15), child.wait())
            .await
            .expect("timed out waiting for graceful marlin-scheme-host exit")
            .expect("wait on marlin-scheme-host");
        assert!(
            exit.success(),
            "marlin-scheme-host must exit cleanly on SIGTERM, got {exit}"
        );
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}


pub(super) async fn spawn_mock_openai_http_server(
    expected_api_key: String,
    expected_model: String,
    reply_content: String,
) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock openai http server");
    let addr = listener.local_addr().expect("mock openai local addr");
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_srv = Arc::clone(&calls);
    let handle = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let calls_conn = Arc::clone(&calls_srv);
            let exp_key = expected_api_key.clone();
            let exp_model = expected_model.clone();
            let content = reply_content.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos;
                    }
                };
                let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let content_len: usize = headers
                    .lines()
                    .find_map(|l| {
                        let lower = l.to_ascii_lowercase();
                        lower
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + 4 + content_len {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                assert!(
                    headers.lines().any(
                        |l| l.eq_ignore_ascii_case(&format!("Authorization: Bearer {exp_key}"))
                    ),
                    "missing expected Bearer auth header in HTTP LLM request: {headers}"
                );
                let body_slice = &buf[header_end + 4..header_end + 4 + content_len];
                let req_json: serde_json::Value =
                    serde_json::from_slice(body_slice).expect("valid openai json body");
                assert_eq!(req_json["model"].as_str(), Some(exp_model.as_str()));
                assert!(
                    req_json["messages"]
                        .as_array()
                        .is_some_and(|arr| !arr.is_empty()),
                    "openai request must carry non-empty messages"
                );
                calls_conn.fetch_add(1, Ordering::SeqCst);

                let resp_body = serde_json::json!({
                    "id": "chatcmpl-marlin-s28",
                    "object": "chat.completion",
                    "model": exp_model,
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": content,
                        },
                        "finish_reason": "stop",
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    (format!("http://{addr}"), calls, handle)
}

pub(super) async fn spawn_scheme_host_with_http_llm(
    gate_id: &str,
    turso_path: &Path,
    fleet_checkpoint_key: &str,
    llm_base_url: &str,
    llm_model: &str,
    llm_api_key: &str,
) -> (
    Child,
    String,
    String,
    tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_marlin-scheme-host"));
    cmd.env("MARLIN_BRIDGE_ADDR", "127.0.0.1:0")
        .env("MARLIN_BRIDGE_TURSO_PATH", turso_path)
        .env("MARLIN_BRIDGE_GATE_ID", gate_id)
        .env("MARLIN_SCHEME_FLEET_CHECKPOINT_KEY", fleet_checkpoint_key)
        .env("MARLIN_SCHEME_LLM_BASE_URL", llm_base_url)
        .env("MARLIN_SCHEME_LLM_MODEL", llm_model)
        .env("MARLIN_SCHEME_LLM_API_KEY", llm_api_key)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    let mut child = cmd.spawn().expect("spawn marlin-scheme-host with http llm");
    let stdout = child.stdout.take().expect("piped stdout");
    let mut lines = BufReader::new(stdout).lines();
    let mut fleet_boot = None;
    let addr = loop {
        let line = tokio::time::timeout(Duration::from_secs(180), lines.next_line())
            .await
            .expect("timed out waiting for READY")
            .expect("read stdout")
            .expect("exited before READY");
        if line.starts_with("FLEET_BOOT ") {
            fleet_boot = Some(line);
            continue;
        }
        if let Some(rest) = line.strip_prefix("READY ") {
            break rest.trim().to_owned();
        }
        panic!("unexpected stdout line before READY: {line}");
    };
    (
        child,
        format!("http://{addr}"),
        fleet_boot.expect("expected FLEET_BOOT"),
        lines,
    )
}

