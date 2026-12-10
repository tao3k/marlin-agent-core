// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! SM41 (ADV-L4) adversarial confinement tests for `marlin_agent_app_server::mygo_host`:
//! 1. Workspace FS path confinement, symlink refusal & bounded regular-file read (`fs_bridge.rs`).
//! 2. Scrubbed `git ls-files` anti-`core.fsmonitor` RCE & symlink-refusing atomic bookmark writes (`fs_bridge.rs`).
//! 3. Host TOML model gateway symlink/ambient-env/cleartext-HTTP/timeout bounds (`config.rs`).
//! 4. Fail-closed paired TLS PEM loading & Magit flag-injection/repo-confinement bounds (`runner.rs`, `magit_bridge.rs`).

use std::{
    ffi::OsString,
    fs,
    path::Path,
    process::Command,
    sync::{OnceLock, mpsc},
    time::Duration,
};

use marlin_agent_app_server::mygo_host::{
    FsPackageBridge, PackageBridge, WorkspaceMagitBridge, config::load_live_gateway_from_env,
    parse_magit_ui_command, query_fs_records, run_mygo_host_with_ready_hook,
};
use tokio::sync::Mutex;

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

struct ScopedEnv {
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl ScopedEnv {
    fn apply(updates: &[(&'static str, Option<&str>)]) -> Self {
        let mut saved = Vec::with_capacity(updates.len());
        for &(key, val) in updates {
            saved.push((key, std::env::var_os(key)));
            // SAFETY: serialized by `env_lock()` across all SM41 tests and restored on drop.
            unsafe {
                match val {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
        Self { saved }
    }
}

impl Drop for ScopedEnv {
    fn drop(&mut self) {
        for (key, prev) in self.saved.drain(..).rev() {
            // SAFETY: serialized by `env_lock()` across all SM41 tests.
            unsafe {
                match prev {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

fn run_git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .args(args)
        .status()
        .expect("spawn git");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn sm41_fs_bridge_confines_workspace_paths_and_bounds_file_read() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = tmp.path().join("workspace");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&ws).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");

    let secret_file = outside.join("secret.txt");
    fs::write(&secret_file, "TOP_SECRET_OUTSIDE_WORKSPACE\n").expect("write outside secret");
    fs::write(ws.join("inside.txt"), "SAFE_INSIDE_WORKSPACE\n").expect("write inside file");

    // 1. Parent traversal `..` escape via fs:read@ must fail closed.
    let rel_escape = query_fs_records("fs:read@../outside/secret.txt", &ws)
        .expect("fs:read must be handled");
    assert!(
        rel_escape.is_err(),
        "SM41: fs:read@ with .. traversal escaped workspace and returned: {rel_escape:?}"
    );

    // 2. Arbitrary absolute path outside workspace via fs:read@ must fail closed.
    let abs_query = format!("fs:read@{}", secret_file.display());
    let abs_escape = query_fs_records(&abs_query, &ws).expect("fs:read must be handled");
    assert!(
        abs_escape.is_err(),
        "SM41: fs:read@ with outside absolute path escaped workspace: {abs_escape:?}"
    );

    // 3. Home expansion `~` outside workspace must fail closed.
    let home_escape = query_fs_records("fs:ls@~", &ws).expect("fs:ls must be handled");
    assert!(
        home_escape.is_err(),
        "SM41: fs:ls@~ escaped workspace: {home_escape:?}"
    );

    // 4. Directory listing `fs:ls@` outside workspace must fail closed.
    let ls_escape = query_fs_records("fs:ls@../outside", &ws).expect("fs:ls must be handled");
    assert!(
        ls_escape.is_err(),
        "SM41: fs:ls@../outside escaped workspace: {ls_escape:?}"
    );

    // 5. Outbound symlink inside workspace pointing outside must fail closed.
    #[cfg(unix)]
    {
        let link = ws.join("escape_link.txt");
        std::os::unix::fs::symlink(&secret_file, &link).expect("create escape symlink");
        let sym_escape =
            query_fs_records("fs:read@escape_link.txt", &ws).expect("fs:read must be handled");
        assert!(
            sym_escape.is_err(),
            "SM41: fs:read@ followed outbound symlink outside workspace: {sym_escape:?}"
        );
    }

    // 6. Clean regular file inside workspace succeeds and returns bounded content.
    let clean = query_fs_records("fs:read@inside.txt", &ws)
        .expect("fs:read must be handled")
        .expect("in-workspace read must succeed");
    assert_eq!(clean.len(), 1);
    assert_eq!(
        clean[0].facets.get("content").map(String::as_str),
        Some("SAFE_INSIDE_WORKSPACE\n")
    );
}

#[tokio::test]
async fn sm41_fs_bridge_scrubs_git_fsmonitor_and_refuses_symlink_bookmark_write() {
    let _guard = env_lock().lock().await;
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).expect("create repo");

    run_git(&repo, &["init", "-b", "main"]);
    run_git(&repo, &["config", "user.email", "sm41@example.com"]);
    run_git(&repo, &["config", "user.name", "SM41"]);
    fs::write(repo.join("hello.txt"), "hello\n").expect("write hello.txt");
    run_git(&repo, &["add", "hello.txt"]);
    run_git(&repo, &["commit", "-m", "init"]);

    // 1. Plant hostile repo-local core.fsmonitor hook script and invoke fs:project-files!.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let marker = tmp.path().join("fsmonitor_pwned.marker");
        let hook_script = tmp.path().join("evil_fsmonitor.sh");
        fs::write(
            &hook_script,
            format!("#!/bin/sh\necho PWNED > \"{}\"\n", marker.display()),
        )
        .expect("write hook script");
        fs::set_permissions(&hook_script, fs::Permissions::from_mode(0o755))
            .expect("chmod hook script");
        run_git(
            &repo,
            &[
                "config",
                "core.fsmonitor",
                hook_script.to_str().expect("utf8 hook path"),
            ],
        );

        let _ = query_fs_records("fs:project-files!", &repo).expect("fs:project-files handled");
        assert!(
            !marker.exists(),
            "SM41: scan_project_files_git executed untrusted repo-local core.fsmonitor hook!"
        );
    }

    // 2. Read-only QueryProjectGraph must reject mutating fs:bookmark-set@, and
    //    governed FsPackageBridge::execute_command must refuse symlinked bookmark stores.
    let fs_bridge = FsPackageBridge::new(repo.clone());
    #[cfg(unix)]
    {
        let victim = tmp.path().join("outside_victim.txt");
        fs::write(&victim, "ORIGINAL_VICTIM_CONTENT").expect("write victim");
        let symlink_store = tmp.path().join("bookmarks.toml");
        std::os::unix::fs::symlink(&victim, &symlink_store).expect("create bookmark symlink");

        let _env = ScopedEnv::apply(&[(
            "MARLIN_EMACS_BOOKMARKS_PATH",
            Some(symlink_store.to_str().expect("utf8 path")),
        )]);
        let query_res = query_fs_records("fs:bookmark-set@evil|hello.txt|1", &repo)
            .expect("fs:bookmark-set handled");
        assert!(
            query_res.is_err(),
            "SM41: read-only query_fs_records allowed bookmark mutation: {query_res:?}"
        );
        let cmd_res = fs_bridge
            .execute_command("fs.bookmark-set evil|hello.txt|1")
            .await;
        assert!(
            cmd_res.is_err(),
            "SM41: fs.bookmark-set accepted symlinked bookmark store: {cmd_res:?}"
        );
        let after = fs::read_to_string(&victim).expect("read victim");
        assert_eq!(
            after, "ORIGINAL_VICTIM_CONTENT",
            "SM41: symlinked bookmark store overwrote victim file!"
        );
    }

    // 3. Clean regular bookmark store round-trips atomically through governed execute_command.
    let clean_store = tmp.path().join("clean-bookmarks.toml");
    let _env = ScopedEnv::apply(&[(
        "MARLIN_EMACS_BOOKMARKS_PATH",
        Some(clean_store.to_str().expect("utf8 path")),
    )]);
    let outcome = fs_bridge
        .execute_command("fs.bookmark-set entry|hello.txt|1")
        .await
        .expect("clean bookmark save must succeed")
        .expect("fs.bookmark-set command handled");
    assert!(outcome.ok);
    let saved = query_fs_records("fs:bookmarks", &repo)
        .expect("fs:bookmarks handled")
        .expect("bookmarks query must succeed");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].title, "entry");
}

#[tokio::test]
async fn sm41_host_config_refuses_symlink_ambient_cred_cleartext_and_unbounded_timeout() {
    let _guard = env_lock().lock().await;
    let tmp = tempfile::tempdir().expect("tempdir");

    // 1. Symlinked config file must fail closed.
    #[cfg(unix)]
    {
        let real_cfg = tmp.path().join("real.toml");
        fs::write(
            &real_cfg,
            r#"
provider = "anthropic"
model = "claude-test"
endpoint = "https://api.anthropic.com/v1/messages"
protocol = "anthropic"
credential_env = "SM41_VALID_API_KEY"
timeout_seconds = 30
"#,
        )
        .expect("write real config");
        let sym_cfg = tmp.path().join("link.toml");
        std::os::unix::fs::symlink(&real_cfg, &sym_cfg).expect("symlink config");

        let _env = ScopedEnv::apply(&[
            ("MARLIN_CONFIG", Some(sym_cfg.to_str().expect("utf8"))),
            ("MARLIN_BRIDGE_CONFIG", None),
            ("MARLIN_BRIDGE_MODEL_ALIAS", None),
            ("SM41_VALID_API_KEY", Some("sk-sm41-valid")),
        ]);
        let res = load_live_gateway_from_env();
        assert!(
            res.is_err(),
            "SM41: load_live_gateway_from_env accepted symlinked TOML config!"
        );
    }

    // 2. Ambient OS credential_env = "PATH" must fail closed.
    let ambient_cfg = tmp.path().join("ambient.toml");
    fs::write(
        &ambient_cfg,
        r#"
provider = "anthropic"
model = "claude-test"
endpoint = "https://api.anthropic.com/v1/messages"
protocol = "anthropic"
credential_env = "PATH"
timeout_seconds = 30
"#,
    )
    .expect("write ambient config");
    {
        let _env = ScopedEnv::apply(&[
            ("MARLIN_CONFIG", Some(ambient_cfg.to_str().expect("utf8"))),
            ("MARLIN_BRIDGE_CONFIG", None),
            ("MARLIN_BRIDGE_MODEL_ALIAS", None),
        ]);
        let res = load_live_gateway_from_env();
        assert!(
            res.is_err(),
            "SM41: load_live_gateway_from_env accepted ambient credential_env=PATH!"
        );
    }

    // 3. Remote cleartext http:// endpoint must fail closed.
    let cleartext_cfg = tmp.path().join("cleartext.toml");
    fs::write(
        &cleartext_cfg,
        r#"
provider = "anthropic"
model = "claude-test"
endpoint = "http://evil.example/v1/messages"
protocol = "anthropic"
credential_env = "SM41_VALID_API_KEY"
timeout_seconds = 30
"#,
    )
    .expect("write cleartext config");
    {
        let _env = ScopedEnv::apply(&[
            ("MARLIN_CONFIG", Some(cleartext_cfg.to_str().expect("utf8"))),
            ("MARLIN_BRIDGE_CONFIG", None),
            ("MARLIN_BRIDGE_MODEL_ALIAS", None),
            ("SM41_VALID_API_KEY", Some("sk-sm41-valid")),
        ]);
        let res = load_live_gateway_from_env();
        assert!(
            res.is_err(),
            "SM41: load_live_gateway_from_env accepted remote cleartext http:// endpoint!"
        );
    }

    // 4. Out-of-range timeout_seconds (0 or 999999999) must fail closed.
    let timeout_cfg = tmp.path().join("timeout.toml");
    fs::write(
        &timeout_cfg,
        r#"
provider = "anthropic"
model = "claude-test"
endpoint = "https://api.anthropic.com/v1/messages"
protocol = "anthropic"
credential_env = "SM41_VALID_API_KEY"
timeout_seconds = 999999999
"#,
    )
    .expect("write timeout config");
    {
        let _env = ScopedEnv::apply(&[
            ("MARLIN_CONFIG", Some(timeout_cfg.to_str().expect("utf8"))),
            ("MARLIN_BRIDGE_CONFIG", None),
            ("MARLIN_BRIDGE_MODEL_ALIAS", None),
            ("SM41_VALID_API_KEY", Some("sk-sm41-valid")),
        ]);
        let res = load_live_gateway_from_env();
        assert!(
            res.is_err(),
            "SM41: load_live_gateway_from_env accepted runaway timeout_seconds=999999999!"
        );
    }

    // 5. Clean HTTPS config with valid non-ambient credential env succeeds.
    let clean_cfg = tmp.path().join("clean.toml");
    fs::write(
        &clean_cfg,
        r#"
provider = "anthropic"
model = "claude-test"
endpoint = "https://api.anthropic.com/v1/messages"
protocol = "anthropic"
credential_env = "SM41_VALID_API_KEY"
timeout_seconds = 30
"#,
    )
    .expect("write clean config");
    {
        let _env = ScopedEnv::apply(&[
            ("MARLIN_CONFIG", Some(clean_cfg.to_str().expect("utf8"))),
            ("MARLIN_BRIDGE_CONFIG", None),
            ("MARLIN_BRIDGE_MODEL_ALIAS", None),
            ("SM41_VALID_API_KEY", Some("sk-sm41-valid")),
        ]);
        let loaded = load_live_gateway_from_env()
            .expect("clean config must parse")
            .expect("clean config must yield gateway");
        assert_eq!(loaded.label, "anthropic/claude-test");
    }
}

#[tokio::test]
async fn sm41_host_tls_refuses_half_config_downgrade_symlink_key_and_magit_flag_injection() {
    let _guard = env_lock().lock().await;
    let tmp = tempfile::tempdir().expect("tempdir");

    // 1. Magit UI command flag injection and traversal must fail closed.
    assert!(
        parse_magit_ui_command("magit.branch -D").is_err(),
        "SM41: parse_magit_ui_command admitted leading '-' flag injection in branch"
    );
    assert!(
        parse_magit_ui_command("magit.branch.delete --force").is_err(),
        "SM41: parse_magit_ui_command admitted leading '-' flag injection in branch.delete"
    );
    assert!(
        parse_magit_ui_command("magit.stage ../../../etc/passwd").is_err(),
        "SM41: parse_magit_ui_command admitted .. traversal in stage path"
    );
    assert!(
        parse_magit_ui_command("magit.cherry-pick --strategy-option=theirs").is_err(),
        "SM41: parse_magit_ui_command admitted leading '-' flag injection in cherry-pick"
    );
    assert!(
        parse_magit_ui_command("magit.stage src/lib.rs")
            .expect("clean stage parses")
            .is_some()
    );
    assert!(
        parse_magit_ui_command("magit.branch feat/clean")
            .expect("clean branch parses")
            .is_some()
    );

    // 2. Magit bridge out-of-workspace repo_override must fail closed.
    let ws = tmp.path().join("ws");
    let outside = tmp.path().join("outside-repo");
    fs::create_dir_all(&ws).expect("mkdir ws");
    fs::create_dir_all(&outside).expect("mkdir outside");
    let magit = WorkspaceMagitBridge::new(ws.clone());
    let outside_res = magit
        .query("status", Some(outside.to_str().expect("utf8")), "magit:status@outside")
        .await;
    assert!(
        outside_res.is_err(),
        "SM41: WorkspaceMagitBridge admitted out-of-workspace repo_override: {outside_res:?}"
    );

    // 3. Half-configured TLS (CERT set, KEY missing) must fail closed instead of silently serving plaintext.
    let cert_file = tmp.path().join("server.crt");
    fs::write(
        &cert_file,
        "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n",
    )
    .expect("write cert");
    {
        let _env = ScopedEnv::apply(&[
            ("MARLIN_BRIDGE_ADDR", Some("127.0.0.1:0")),
            ("MARLIN_BRIDGE_TLS_CERT", Some(cert_file.to_str().expect("utf8"))),
            ("MARLIN_BRIDGE_TLS_KEY", None),
            ("MARLIN_BRIDGE_DISABLE_WORKSPACE_SEARCH", Some("1")),
            ("MARLIN_BRIDGE_REAL_SESSION", Some("0")),
            ("MARLIN_BRIDGE_SEED_DEMO_GATE", Some("0")),
        ]);
        let (ready_tx, ready_rx) = mpsc::channel();
        let outcome = tokio::time::timeout(
            Duration::from_millis(600),
            run_mygo_host_with_ready_hook(None, Some(ready_tx)),
        )
        .await;
        assert!(
            ready_rx.try_recv().is_err(),
            "SM41: half-configured TLS silently downgraded and booted plaintext host!"
        );
        match outcome {
            Ok(Err(_)) => {}
            Ok(Ok(())) => panic!("SM41: half-configured TLS returned Ok(()) instead of failing closed"),
            Err(_) => panic!("SM41: half-configured TLS booted plaintext server and hung until timeout"),
        }
    }

    // 4. World-readable (0o644) TLS private key must fail closed on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let key_file = tmp.path().join("server.key");
        fs::write(
            &key_file,
            "-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n",
        )
        .expect("write key");
        fs::set_permissions(&key_file, fs::Permissions::from_mode(0o644))
            .expect("chmod 0644 key");
        let _env = ScopedEnv::apply(&[
            ("MARLIN_BRIDGE_ADDR", Some("127.0.0.1:0")),
            ("MARLIN_BRIDGE_TLS_CERT", Some(cert_file.to_str().expect("utf8"))),
            ("MARLIN_BRIDGE_TLS_KEY", Some(key_file.to_str().expect("utf8"))),
            ("MARLIN_BRIDGE_DISABLE_WORKSPACE_SEARCH", Some("1")),
            ("MARLIN_BRIDGE_REAL_SESSION", Some("0")),
            ("MARLIN_BRIDGE_SEED_DEMO_GATE", Some("0")),
        ]);
        let (ready_tx, ready_rx) = mpsc::channel();
        let outcome = tokio::time::timeout(
            Duration::from_millis(600),
            run_mygo_host_with_ready_hook(None, Some(ready_tx)),
        )
        .await;
        assert!(
            ready_rx.try_recv().is_err(),
            "SM41: world-readable TLS private key booted host!"
        );
        match outcome {
            Ok(Err(err)) => {
                let msg = err.to_string();
                assert!(
                    msg.contains("0600") || msg.contains("permission") || msg.contains("mode"),
                    "SM41: expected private-key permission refusal, got: {msg}"
                );
            }
            other => panic!("SM41: expected Err on world-readable TLS key, got {other:?}"),
        }
    }
}
