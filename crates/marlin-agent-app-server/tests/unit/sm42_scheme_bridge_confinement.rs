// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! SM42 (ADV-L4) adversarial confinement tests for `UnifiedSchemeBridge` and `SwrCache`:
//! 1. Workspace read, command-payload, and `.org` workspace bundle confinement (refusing `~/`,
//!    `..` traversal, out-of-root absolute paths, symlinked files/dirs, and oversize reads).
//! 2. Pre-mkdir write-back confinement, symlink-safe exclusive `create_new(true)` + `sync_all()`
//!    atomic persistence (`SM21`), and bounded `SwrCache` entry eviction.

use std::{
    fs,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use marlin_agent_app_server::{
    mygo_host::{
        PackageBridge, SchemeBridgeBackend, SchemeCommandResult, SwrCache, UnifiedSchemeBridge,
    },
    wire::marlin::projection::v1::GraphRecordView,
};

struct RecordingSchemeBackend {
    captured_payloads: Arc<Mutex<Vec<String>>>,
    next_command_result: Arc<Mutex<SchemeCommandResult>>,
}

impl RecordingSchemeBackend {
    fn new(result: SchemeCommandResult) -> Self {
        Self {
            captured_payloads: Arc::new(Mutex::new(Vec::new())),
            next_command_result: Arc::new(Mutex::new(result)),
        }
    }

    fn payloads(&self) -> Vec<String> {
        self.captured_payloads
            .lock()
            .expect("lock payloads")
            .clone()
    }

    fn set_result(&self, result: SchemeCommandResult) {
        *self.next_command_result.lock().expect("lock result") = result;
    }
}

impl SchemeBridgeBackend for RecordingSchemeBackend {
    fn namespaces(&self) -> Vec<String> {
        vec!["org".to_owned()]
    }

    fn dispatch_query(
        &self,
        _namespace: &str,
        _verb: &str,
        _arg: Option<&str>,
        payload: marlin_agent_app_server::mygo_host::SchemeBridgeQueryPayload,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<GraphRecordView>, String>> + Send + 'static>> {
        let payloads = Arc::clone(&self.captured_payloads);
        let captured = match payload {
            marlin_agent_app_server::mygo_host::SchemeBridgeQueryPayload::Text(t) => t,
            marlin_agent_app_server::mygo_host::SchemeBridgeQueryPayload::Files(files) => files
                .into_iter()
                .map(|(p, c)| format!("{p}\n{c}"))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        Box::pin(async move {
            payloads.lock().expect("lock payloads").push(captured);
            Ok(Vec::new())
        })
    }

    fn dispatch_command(
        &self,
        request: marlin_agent_app_server::mygo_host::bridge_framework::SchemeBridgeCommandRequest<
            '_,
        >,
    ) -> Pin<Box<dyn Future<Output = Result<SchemeCommandResult, String>> + Send + 'static>> {
        let payloads = Arc::clone(&self.captured_payloads);
        let captured = request.payload.to_owned();
        let next = self
            .next_command_result
            .lock()
            .expect("lock result")
            .clone();
        Box::pin(async move {
            payloads.lock().expect("lock payloads").push(captured);
            Ok(next)
        })
    }
}

#[tokio::test]
async fn sm42_scheme_bridge_confines_reads_commands_and_org_bundles() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = tmp.path().join("workspace");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&ws).expect("mkdir ws");
    fs::create_dir_all(&outside).expect("mkdir outside");

    let secret = outside.join("secret.org");
    fs::write(&secret, "* TOP_SECRET_OUTSIDE_ORG\n").expect("write outside secret");
    fs::write(ws.join("notes.org"), "* SAFE_INSIDE_ORG\n").expect("write inside org");

    let backend = Arc::new(RecordingSchemeBackend::new(SchemeCommandResult {
        ok: true,
        summary: "ok".to_owned(),
        updated_content: None,
        target_path: None,
    }));
    let bridge = UnifiedSchemeBridge::new(
        "org".to_owned(),
        ws.clone(),
        backend.clone(),
        SwrCache::new(Duration::from_secs(30)),
    );

    // 1. Relative traversal `..` via query must fail closed and never leak outside secret.
    let trav = bridge
        .query(
            "outline",
            Some("../outside/secret.org"),
            "org:outline@../outside/secret.org",
        )
        .await;
    assert!(
        trav.is_err(),
        "SM42: UnifiedSchemeBridge::query admitted .. traversal outside workspace: {trav:?}"
    );

    // 2. Arbitrary outside absolute path via query must fail closed.
    let abs_str = secret.to_string_lossy().into_owned();
    let abs_res = bridge
        .query("outline", Some(&abs_str), &format!("org:outline@{abs_str}"))
        .await;
    assert!(
        abs_res.is_err(),
        "SM42: UnifiedSchemeBridge::query admitted outside absolute path: {abs_res:?}"
    );

    // 3. Outbound symlinks inside workspace (both file and directory) must fail closed
    //    on query, execute_command, and workspace-wide org:agenda bundling.
    #[cfg(unix)]
    {
        let link_file = ws.join("escape_link.org");
        std::os::unix::fs::symlink(&secret, &link_file).expect("symlink file");
        let link_dir = ws.join("escape_dir");
        std::os::unix::fs::symlink(&outside, &link_dir).expect("symlink dir");

        let sym_query = bridge
            .query(
                "outline",
                Some("escape_link.org"),
                "org:outline@escape_link.org",
            )
            .await;
        assert!(
            sym_query.is_err(),
            "SM42: UnifiedSchemeBridge::query followed outbound symlink: {sym_query:?}"
        );

        let cmd_escape = bridge
            .execute_command("org.toggle ../outside/secret.org 1")
            .await;
        assert!(
            cmd_escape.is_err(),
            "SM42: UnifiedSchemeBridge::execute_command admitted .. traversal read: {cmd_escape:?}"
        );

        let _ = bridge
            .query("agenda", None, "org:agenda")
            .await
            .expect("clean workspace agenda must succeed");
        let all_payloads = backend.payloads().join("\n");
        assert!(
            !all_payloads.contains("TOP_SECRET_OUTSIDE_ORG"),
            "SM42: org:agenda bundle leaked outside symlinked file/dir secret into Scheme VM!"
        );
        assert!(
            all_payloads.contains("SAFE_INSIDE_ORG"),
            "expected in-workspace notes.org in agenda bundle"
        );
    }

    // 4. Clean in-workspace query succeeds.
    bridge
        .query("outline", Some("notes.org"), "org:outline@notes.org")
        .await
        .expect("clean in-workspace org query must succeed");
}

#[tokio::test]
async fn sm42_scheme_bridge_atomic_write_refuses_precheck_mkdir_symlink_and_bounds_swr_cache() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = tmp.path().join("workspace");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&ws).expect("mkdir ws");
    fs::create_dir_all(&outside).expect("mkdir outside");

    let backend = Arc::new(RecordingSchemeBackend::new(SchemeCommandResult {
        ok: true,
        summary: "captured".to_owned(),
        updated_content: Some("* PWNED\n".to_owned()),
        target_path: Some("../outside_pwned/nested/evil.org".to_owned()),
    }));
    let bridge = UnifiedSchemeBridge::new(
        "org".to_owned(),
        ws.clone(),
        backend.clone(),
        SwrCache::new(Duration::from_secs(30)),
    );

    // 1. Pre-check mkdir escape: `../outside_pwned/nested/evil.org` must be rejected BEFORE
    //    any directory is created outside workspace_root!
    let escaped_dir = tmp.path().join("outside_pwned");
    let res = bridge.execute_command("org.capture test").await;
    assert!(
        res.is_err(),
        "SM42: write outside workspace must fail closed"
    );
    assert!(
        !escaped_dir.exists(),
        "SM42: write_workspace_file_atomic created escaped directory {} BEFORE workspace confinement check!",
        escaped_dir.display()
    );

    // 2. Shared-tmp symlink hijack & leaf symlink overwrite must fail closed without touching victim.
    #[cfg(unix)]
    {
        let victim = outside.join("victim.txt");
        fs::write(&victim, "ORIGINAL_VICTIM_DATA").expect("write victim");

        // Pre-plant the predictable `.target.org.marlin-tmp-<pid>` symlink to outside victim.
        let predictable_tmp = ws.join(format!(".target.org.marlin-tmp-{}", std::process::id()));
        std::os::unix::fs::symlink(&victim, &predictable_tmp).expect("symlink predictable tmp");

        backend.set_result(SchemeCommandResult {
            ok: true,
            summary: "wrote".to_owned(),
            updated_content: Some("* SAFE_WRITE\n".to_owned()),
            target_path: Some("target.org".to_owned()),
        });
        let _ = bridge.execute_command("org.capture target").await;
        assert_eq!(
            fs::read_to_string(&victim).expect("read victim"),
            "ORIGINAL_VICTIM_DATA",
            "SM42: predictable shared-tmp fs::write followed symlink and overwrote outside victim!"
        );

        // Leaf symlink inside workspace pointing outside must fail closed.
        let sym_target = ws.join("sym_target.org");
        std::os::unix::fs::symlink(&victim, &sym_target).expect("symlink target");
        backend.set_result(SchemeCommandResult {
            ok: true,
            summary: "wrote".to_owned(),
            updated_content: Some("* OVERWRITE\n".to_owned()),
            target_path: Some("sym_target.org".to_owned()),
        });
        let sym_res = bridge.execute_command("org.capture sym").await;
        assert!(
            sym_res.is_err(),
            "SM42: write_workspace_file_atomic accepted leaf symlink target: {sym_res:?}"
        );
        assert_eq!(
            fs::read_to_string(&victim).expect("read victim"),
            "ORIGINAL_VICTIM_DATA"
        );
    }

    // 3. Clean in-workspace atomic write succeeds.
    backend.set_result(SchemeCommandResult {
        ok: true,
        summary: "wrote".to_owned(),
        updated_content: Some("* CLEAN_NOTE\n".to_owned()),
        target_path: Some("notes/clean.org".to_owned()),
    });
    let ok_res = bridge
        .execute_command("org.capture clean")
        .await
        .expect("clean write must succeed")
        .expect("handled");
    assert!(ok_res.ok);
    assert_eq!(
        fs::read_to_string(ws.join("notes/clean.org")).expect("read written note"),
        "* CLEAN_NOTE\n"
    );

    // 4. SwrCache must bound resident entries (evicting oldest past ceiling) rather than growing unboundedly.
    let cache: SwrCache<String, String> = SwrCache::new(Duration::from_secs(60));
    for i in 0..320usize {
        cache.insert_keys([format!("k-{i}")], format!("v-{i}"));
    }
    let resident = (0..320usize)
        .filter(|i| cache.get_cached(&format!("k-{i}")).is_some())
        .count();
    assert!(
        resident <= 256,
        "SM42: SwrCache grew unboundedly past 256 cap (retained {resident} of 320 entries)"
    );
}
