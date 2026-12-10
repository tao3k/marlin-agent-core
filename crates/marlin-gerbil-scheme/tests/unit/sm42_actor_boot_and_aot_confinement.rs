// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! SM42 (ADV-L4) adversarial confinement tests for `marlin-gerbil-scheme`:
//! 1. AOT link-unit runner bounded subprocess stdout/stderr capture & symlink `output_dir` refusal.
//! 2. `marlin-app-server` trusted Scheme root enforcement (refusing symlinked `MARLIN_SCHEME_DIR`
//!    and untrusted workspace/CWD `./scheme` hijacking) + `SchemeBridgeActor` bounded mailbox.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use marlin_gerbil_scheme::{GerbilAotBuildStatus, GerbilAotConfig};

fn write_exec(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("mkdir parent");
    }
    fs::write(path, body).expect("write script");
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod 0755");
}

fn setup_minimal_aot_fixture(out_dir: &Path) {
    fs::create_dir_all(out_dir).expect("mkdir out_dir");
    fs::write(
        out_dir.join("agent-policy-routing-abi~0.scm"),
        "(define x 1)\n",
    )
    .expect("write agent-policy-routing-abi~0.scm");
}

#[test]
#[cfg(unix)]
fn sm42_aot_runner_bounds_subprocess_output_and_refuses_symlink_output_dir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("repo");
    let outside = tmp.path().join("outside_aot_victim");
    fs::create_dir_all(&root).expect("mkdir root");
    setup_minimal_aot_fixture(&outside);

    // 1. Symlinked output_dir pointing outside must fail closed BEFORE creating or writing artifacts.
    let symlink_out = root.join("symlink_aot_out");
    std::os::unix::fs::symlink(&outside, &symlink_out).expect("symlink output dir");

    let gsc_ok = root.join("bin/gsc-ok");
    write_exec(
        &gsc_ok,
        r#"#!/bin/sh
echo "ran" > "$PWD/gsc_invoked.marker"
exit 0
"#,
    );
    let nm_ok = root.join("bin/nm-ok");
    write_exec(&nm_ok, "#!/bin/sh\nexit 0\n");

    let sym_receipt = GerbilAotConfig::agent_policy_routing(&root)
        .with_output_dir(&symlink_out)
        .with_gsc(&gsc_ok)
        .with_symbol_auditor(&nm_ok)
        .build_link_unit();
    assert_eq!(
        sym_receipt.status,
        GerbilAotBuildStatus::OutputDirCreateFailed,
        "SM42: AOT builder accepted symlinked output_dir: {sym_receipt:?}"
    );
    assert!(
        !root.join("gsc_invoked.marker").exists(),
        "SM42: AOT builder invoked gsc despite symlinked output_dir!"
    );

    // 2. Hostile compiler flooding > 4 MiB on stdout must be bounded without OOM or pipe deadlock.
    let gsc_flood = root.join("bin/gsc-flood");
    write_exec(
        &gsc_flood,
        r#"#!/bin/sh
# Emit 5 MiB of stdout (> 4 MiB ceiling) and exit 1
dd if=/dev/zero bs=1048576 count=5 2>/dev/null | tr '\0' 'A'
exit 1
"#,
    );
    let clean_out = root.join("clean_aot_out");
    setup_minimal_aot_fixture(&clean_out);
    let flood_receipt = GerbilAotConfig::agent_policy_routing(&root)
        .with_output_dir(&clean_out)
        .with_gsc(&gsc_flood)
        .with_symbol_auditor(&nm_ok)
        .build_link_unit();
    let captured_len = flood_receipt
        .gsc_compile_object
        .as_ref()
        .or_else(|| flood_receipt.gsc_compile_dependency_objects.first())
        .map(|r| r.stdout.len())
        .expect("expected gsc command receipt");
    assert!(
        captured_len <= 4 * 1024 * 1024,
        "SM42: run_aot_command buffered unbounded stdout ({captured_len} bytes > 4 MiB ceiling)"
    );
}

#[test]
#[cfg(all(unix, feature = "app-server-host", not(feature = "external-program")))]
fn sm42_marlin_app_server_refuses_symlink_scheme_dir_and_untrusted_workspace_hijack() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let tmp = tempfile::tempdir().expect("tempdir");
    let real_scheme = tmp.path().join("real_scheme");
    fs::create_dir_all(&real_scheme).expect("mkdir real_scheme");
    fs::write(real_scheme.join("gerbil.pkg"), "(package: fake)\n").expect("write pkg");

    let symlink_scheme = tmp.path().join("symlink_scheme");
    std::os::unix::fs::symlink(&real_scheme, &symlink_scheme).expect("symlink scheme");

    let mut child = Command::new(env!("CARGO_BIN_EXE_marlin-app-server"))
        .env("MARLIN_BRIDGE_ADDR", "127.0.0.1:0")
        .env("MARLIN_SCHEME_DIR", &symlink_scheme)
        .env("MARLIN_BRIDGE_DISABLE_WORKSPACE_SEARCH", "1")
        .env("MARLIN_BRIDGE_SEED_DEMO_GATE", "0")
        .env("MARLIN_BRIDGE_REAL_SESSION", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn marlin-app-server");

    let deadline = Instant::now() + Duration::from_secs(10);
    let exited = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break Some(status);
        }
        if Instant::now() >= deadline {
            drop(child.kill());
            drop(child.wait());
            break None;
        }
        std::thread::sleep(Duration::from_millis(25));
    };

    let status = exited.expect(
        "SM42: marlin-app-server booted live server instead of failing closed on symlinked MARLIN_SCHEME_DIR!",
    );
    assert!(
        !status.success(),
        "SM42: marlin-app-server exited 0 on symlinked MARLIN_SCHEME_DIR"
    );
    let output = child.wait_with_output().expect("collect stderr");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("refusing symlinked Scheme directory"),
        "SM42: expected symlink refusal message on stderr, got: {stderr}"
    );
}

#[tokio::test]
#[cfg(all(unix, feature = "app-server-host", not(feature = "external-program")))]
async fn sm42_scheme_bridge_actor_bounds_queue_payloads_and_trusted_scheme_root() {
    use marlin_agent_app_server::mygo_host::SchemeBridgeBackend;
    use marlin_gerbil_scheme::scheme_bridge_actor::{
        MAX_BRIDGE_ACTOR_QUEUE, MAX_SCHEME_ACTOR_PAYLOAD_BYTES, SchemeBridgeActorHandle,
        non_symlink_gerbil_lib_dir, resolve_trusted_scheme_dir, validate_non_symlink_scheme_dir,
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let trusted = tmp.path().join("trusted_scheme");
    let untrusted = tmp.path().join("untrusted_scheme");
    fs::create_dir_all(trusted.join(".gerbil/lib")).expect("mkdir trusted");
    fs::write(trusted.join("gerbil.pkg"), "(package: trusted)\n").expect("write trusted pkg");
    fs::create_dir_all(&untrusted).expect("mkdir untrusted");
    fs::write(untrusted.join("gerbil.pkg"), "(package: untrusted)\n").expect("write untrusted pkg");

    // 1. Trusted root resolution prefers binary-owned trusted_root and refuses symlinked overrides.
    let resolved = resolve_trusted_scheme_dir(None, &trusted).expect("trusted root must pass");
    assert_eq!(resolved, fs::canonicalize(&trusted).expect("canon trusted"));

    let symlink_scheme = tmp.path().join("symlink_scheme");
    std::os::unix::fs::symlink(&untrusted, &symlink_scheme).expect("symlink scheme");
    assert!(
        resolve_trusted_scheme_dir(symlink_scheme.to_str(), &trusted).is_err(),
        "SM42: resolve_trusted_scheme_dir must fail closed on symlinked explicit MARLIN_SCHEME_DIR"
    );

    // Symlinked gerbil.pkg inside an otherwise real directory must fail closed.
    let poisoned_dir = tmp.path().join("poisoned_dir");
    fs::create_dir_all(&poisoned_dir).expect("mkdir poisoned");
    std::os::unix::fs::symlink(untrusted.join("gerbil.pkg"), poisoned_dir.join("gerbil.pkg"))
        .expect("symlink gerbil.pkg");
    assert!(
        validate_non_symlink_scheme_dir(&poisoned_dir).is_err(),
        "SM42: validate_non_symlink_scheme_dir must refuse symlinked gerbil.pkg"
    );

    // Symlinked .gerbil/lib must not be injected into GERBIL_LOADPATH.
    let poisoned_lib_dir = tmp.path().join("poisoned_lib_scheme");
    fs::create_dir_all(poisoned_lib_dir.join(".gerbil")).expect("mkdir .gerbil");
    std::os::unix::fs::symlink(&untrusted, poisoned_lib_dir.join(".gerbil/lib"))
        .expect("symlink .gerbil/lib");
    assert!(
        non_symlink_gerbil_lib_dir(&poisoned_lib_dir).is_none(),
        "SM42: non_symlink_gerbil_lib_dir must reject symlinked .gerbil/lib"
    );
    assert!(
        non_symlink_gerbil_lib_dir(&trusted).is_some(),
        "clean .gerbil/lib must be accepted"
    );

    // 2. Bounded SchemeBridgeActorHandle queue (MAX_BRIDGE_ACTOR_QUEUE = 64) + payload/control validation.
    let (handle, _drain_guard) =
        SchemeBridgeActorHandle::new_bounded_test_handle(vec!["org".to_owned()]);

    // Control-char namespace/verb and oversize payload must fail closed before enqueuing.
    assert!(
        handle
            .dispatch_query("org\n", "outline", None, "ok".into())
            .await
            .is_err(),
        "SM42: actor handle must refuse control chars in namespace"
    );
    let oversize = "X".repeat(MAX_SCHEME_ACTOR_PAYLOAD_BYTES + 1);
    assert!(
        handle
            .dispatch_query("org", "outline", None, oversize.into())
            .await
            .is_err(),
        "SM42: actor handle must refuse payload exceeding 512 KiB ceiling"
    );

    // Fill all MAX_BRIDGE_ACTOR_QUEUE slots; the (MAX_BRIDGE_ACTOR_QUEUE + 1)-th dispatch must
    // fail closed immediately with queue-saturation backpressure.
    let mut pending = Vec::with_capacity(MAX_BRIDGE_ACTOR_QUEUE);
    for _ in 0..MAX_BRIDGE_ACTOR_QUEUE {
        pending.push(handle.dispatch_query("org", "outline", None, "* ok\n".into()));
    }
    let saturated = handle
        .dispatch_query("org", "outline", None, "* overflow\n".into())
        .await;
    assert!(
        saturated
            .as_ref()
            .is_err_and(|e| e.contains("saturated")),
        "SM42: 65th dispatch must fail closed with queue saturation backpressure, got: {saturated:?}"
    );
    drop(pending);
}
