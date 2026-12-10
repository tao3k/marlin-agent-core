// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Workspace ASP Open-EDB auto-enrichment and live cross-process Aitia gRPC E2E tests.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, RwLock};

use marlin_agent_protocol::{ModelToolCall, ModelToolCallId, ModelToolName};
use marlin_agent_runtime::{
    ModelToolOutcome, TokioAgentRuntime, TokioAgentRuntimeBuildRequest, ToolCapabilityRegistry,
};
use marlin_agent_tooling::{
    AITIA_REVIEW_TOOL_NAME, AitiaMagitReviewSnapshot, AitiaSidecarGrpcClient,
    ManagedAitiaSidecarServer, OPEN_EDB_REVIEW_SUMMARY_SCHEMA,
    extract_open_edb_review_summary_from_index, register_aitia_review_capability,
    register_aitia_review_capability_with_index,
};
use serde_json::{Map, Value, json};

use super::support::{
    aitia_review_declaration, run_git, seed_asp_open_edb_concurrency_facts,
    spawn_mock_aitia_grpc_server,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspace_open_edb_auto_enriches_aitia_review_step_payload() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let index = seed_asp_open_edb_concurrency_facts(tmp.path());

    let summary = extract_open_edb_review_summary_from_index(&index, None);
    assert_eq!(summary.schema, OPEN_EDB_REVIEW_SUMMARY_SCHEMA);
    for expected in [
        "toctou-check-mutate",
        "holds-lock-across-await",
        "unsync-shared-mutation",
        "state-reentry",
        "concurrent-entry",
    ] {
        assert!(
            summary.signals.iter().any(|s| s == expected),
            "expected ASP Open EDB signal `{expected}` in {:?}",
            summary.signals
        );
    }
    assert!(
        !summary.evidence.is_empty(),
        "expected structured evidence items"
    );

    // Wire SharedWorkspaceSearchIndex into the capability registry and verify
    // `aitia_review_step` auto-attaches `openEdbSummary` without manual passing.
    let shared = Arc::new(RwLock::new(index));
    let (addr, captured, server_handle) = spawn_mock_aitia_grpc_server(
        "edb-token",
        json!({
            "actionAuthorized": false,
            "sharedPrefix": { "targetRepo": "demo", "diffDecision": "ADMIT" }
        }),
    );
    let client = AitiaSidecarGrpcClient::new(addr, Some("edb-token".to_owned()));
    let mut registry = ToolCapabilityRegistry::new();
    register_aitia_review_capability_with_index(
        &mut registry,
        client,
        tmp.path().to_path_buf(),
        None,
        shared,
    )
    .expect("register review capability with index");

    let decl = aitia_review_declaration(131_072);
    let handler = registry.bind_declaration(&decl).expect("bind handler");
    let (runtime, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let call = ModelToolCall {
        id: ModelToolCallId::new("c-edb-auto").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: Map::new(),
    };
    let outcome = handler.run_tool(call, runtime.context()).await;
    server_handle.join().expect("join mock server");
    match outcome {
        ModelToolOutcome::Completed(_) => {}
        ModelToolOutcome::Failed(err) => panic!("expected completed outcome, got {err}"),
    }

    let seen_req = captured
        .lock()
        .expect("lock captured")
        .clone()
        .expect("captured payload");
    let wire_summary = seen_req["openEdbSummary"]
        .as_str()
        .expect("auto-attached openEdbSummary JSON string");
    let parsed_summary: Value = serde_json::from_str(wire_summary).expect("parse wire summary");
    assert_eq!(
        parsed_summary["schema"],
        json!(OPEN_EDB_REVIEW_SUMMARY_SCHEMA)
    );
    let sigs: Vec<&str> = parsed_summary["signals"]
        .as_array()
        .expect("signals array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(sigs.contains(&"toctou-check-mutate"));
    assert!(sigs.contains(&"holds-lock-across-await"));
    assert!(sigs.contains(&"unsync-shared-mutation"));
    assert!(sigs.contains(&"state-reentry"));
    assert!(sigs.contains(&"concurrent-entry"));
}


#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_cross_process_aitia_grpc_e2e_asp_open_edb_itf_and_repro_witnesses() {
    let Some(aitia_bin) = ManagedAitiaSidecarServer::resolve_aitia_binary() else {
        eprintln!("skipping live cross-process E2E: aitia binary not installed");
        return;
    };
    let quint_present = std::env::var_os("AITIA_QUINT_BIN")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_file())
        || Command::new("quint")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
    if !quint_present {
        eprintln!(
            "skipping live cross-process E2E: quint CLI not available in PATH or AITIA_QUINT_BIN"
        );
        return;
    }

    // 1. Create a real Git repo + an isolated external sidecar vault strictly outside it.
    let repo_dir = tempfile::tempdir().expect("temp repo");
    let vault_dir = tempfile::tempdir().expect("temp vault");
    let index = seed_asp_open_edb_concurrency_facts(repo_dir.path());
    run_git(repo_dir.path(), &["init", "-q"]);
    run_git(repo_dir.path(), &["add", "."]);
    run_git(repo_dir.path(), &["commit", "-q", "-m", "initial ledger"]);
    // Introduce an unstaged clean change so diff surface & contextDigest are non-trivial.
    std::fs::write(
        repo_dir.path().join("src/ledger.rs"),
        "pub fn transfer_funds() {\n    check_balance();\n    debit_balance();\n}\n",
    )
    .expect("update ledger.rs");

    // 2. Spawn real process-isolated `aitia serve-marlin-grpc` over loopback TCP.
    let token = "marlin-live-e2e-bearer-token-01";
    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, token)
        .expect("spawn real aitia serve-marlin-grpc");
    let client = server.client().clone();

    // Negative auth control: wrong token must fail closed with gRPC UNAUTHENTICATED (16).
    let unauth = client
        .call_rpc_raw("Health", &json!({}), Some("forged-token"))
        .expect("raw unauth rpc");
    assert_eq!(unauth.grpc_status, 16);
    assert_eq!(unauth.body["actionAuthorized"], json!(false));

    // 3. Fetch single-source-of-truth tool schema from live Aitia Scheme over gRPC.
    let tool_def = client
        .get_tool_definition()
        .expect("live GetToolSchema from aitia");
    assert_eq!(tool_def.name.as_str(), AITIA_REVIEW_TOOL_NAME);
    assert!(
        tool_def.parameters["properties"]["openEdbSummary"].is_object(),
        "live GetToolSchema must advertise openEdbSummary: {}",
        tool_def.parameters
    );
    assert!(
        tool_def.parameters["properties"]["reproWitnesses"].is_object(),
        "live GetToolSchema must advertise reproWitnesses: {}",
        tool_def.parameters
    );

    // 4. Bind Marlin's ToolCapabilityRegistry with live ASP Open EDB WorkspaceSearchIndex.
    let shared_index = Arc::new(RwLock::new(index));
    let mut registry = ToolCapabilityRegistry::new();
    register_aitia_review_capability_with_index(
        &mut registry,
        client.clone(),
        repo_dir.path().to_path_buf(),
        Some(vault_dir.path().to_path_buf()),
        shared_index,
    )
    .expect("register review capability with live index");
    let decl = aitia_review_declaration(262_144);
    let handler = registry.bind_declaration(&decl).expect("bind handler");
    let (runtime, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));

    // Real MR05 Quint 0.33 overlay with `@countermodel ... step=step max-steps=6`
    // modeling a TOCTOU double-debit race so `quint run --out-itf` captures a
    // concrete counterexample trace live inside Aitia's isolated sidecar vault.
    let quint_overlay_source = r#"// @countermodel ToctouDoubleDebit step=step max-steps=6
module ToctouDoubleDebitOverlay {
  var balance: int
  var checkedA: bool
  var checkedB: bool

  action init = all {
    balance' = 10,
    checkedA' = false,
    checkedB' = false,
  }

  action checkA = all {
    not(checkedA),
    balance >= 10,
    balance' = balance,
    checkedA' = true,
    checkedB' = checkedB,
  }

  action checkB = all {
    not(checkedB),
    balance >= 10,
    balance' = balance,
    checkedA' = checkedA,
    checkedB' = true,
  }

  action debitA = all {
    checkedA,
    balance' = balance - 10,
    checkedA' = false,
    checkedB' = checkedB,
  }

  action debitB = all {
    checkedB,
    balance' = balance - 10,
    checkedA' = checkedA,
    checkedB' = false,
  }

  action step = any { checkA, checkB, debitA, debitB }

  val safe = balance >= 0

  run sequentialSafeTest = {
    init.then(checkA).then(debitA).then(all {
      assert(safe),
      balance' = balance,
      checkedA' = checkedA,
      checkedB' = checkedB,
    })
  }

  run toctouCountermodelTest = {
    init.then(checkA).then(checkB).then(debitA).then(debitB).then(all {
      assert(not(safe)),
      balance' = balance,
      checkedA' = checkedA,
      checkedB' = checkedB,
    })
  }
}
"#;

    // 5. Turn 1: Execute live `StepReview` via Marlin ToolRuntime (ASP Open EDB auto-injected!).
    let turn1_call = ModelToolCall {
        id: ModelToolCallId::new("c-live-turn1").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: json!({
            "quint_overlay_name": "ToctouDoubleDebitOverlay.qnt",
            "quint_overlay_source": quint_overlay_source
        })
        .as_object()
        .expect("obj")
        .clone(),
    };
    let turn1_body = match handler.run_tool(turn1_call, runtime.context()).await {
        ModelToolOutcome::Completed(body) => body,
        ModelToolOutcome::Failed(err) => panic!("live Turn 1 StepReview failed: {err}"),
    };
    let turn1_resp: Value = serde_json::from_str(&turn1_body).expect("parse Turn 1 JSON");
    let snap1 = AitiaMagitReviewSnapshot::from_review_response(&turn1_resp)
        .expect("project Turn 1 Magit snapshot");
    assert!(!snap1.action_authorized);
    assert!(
        snap1
            .recommended_formal_models
            .iter()
            .any(|m| m == "mvcc-ssi-write-skew"),
        "expected ASP Open EDB toctou-check-mutate to recommend mvcc-ssi-write-skew, got {:?}",
        snap1.recommended_formal_models
    );
    assert!(
        snap1
            .recommended_formal_models
            .iter()
            .any(|m| m == "federated-arbitration-liveness"),
        "expected ASP Open EDB holds-lock-across-await to recommend federated-arbitration-liveness, got {:?}",
        snap1.recommended_formal_models
    );

    let q_overlay = snap1
        .quint_overlay
        .as_ref()
        .expect("Turn 1 formalOverlayExecution");
    assert!(
        q_overlay.machine_executed,
        "overlay must execute live via quint"
    );
    assert!(
        q_overlay.passed,
        "overlay positive+negative tests must pass"
    );
    assert!(
        q_overlay.countermodel_verified,
        "MR05 countermodel must be verified"
    );
    assert!(
        q_overlay.itf_counterexample_captured,
        "live quint --out-itf must capture concrete ITF trace: {q_overlay:?}"
    );
    assert!(
        q_overlay.itf_step_count >= 2,
        "expected multi-step ITF counterexample trace, got {}",
        q_overlay.itf_step_count
    );
    let itf_digest = q_overlay
        .itf_trace_digest
        .as_deref()
        .expect("itfTraceDigest must be present");
    assert!(
        itf_digest.starts_with("sha256:") && itf_digest.len() == 71,
        "unexpected itfTraceDigest format: {itf_digest}"
    );
    assert!(q_overlay.stored_in_sidecar_vault);
    let archived_itf = turn1_resp["formalOverlayExecution"]["archivedItfPath"]
        .as_str()
        .expect("archivedItfPath in external sidecar vault");
    assert!(
        Path::new(archived_itf).is_file(),
        "archived ITF JSON must exist on disk in vault: {archived_itf}"
    );

    // 6. Turn 2: Submit concrete repro witnesses bound to the live `contextDigest`
    // and live `itfTraceDigest`, exercising all 4 ASCENT witness buckets end-to-end!
    let witnesses_json = json!([
        {
            "witnessId": "wit-toctou-confirmed",
            "modelId": q_overlay.model_id,
            "contextDigest": snap1.context_digest,
            "itfTraceDigest": itf_digest,
            "machineExecuted": true,
            "baseReproFailed": true,
            "patchReproPassed": true,
            "patchG2Findings": 0
        },
        {
            "witnessId": "wit-toctou-unconfirmed",
            "modelId": q_overlay.model_id,
            "contextDigest": snap1.context_digest,
            "itfTraceDigest": itf_digest,
            "machineExecuted": true,
            "baseReproFailed": false,
            "patchReproPassed": true,
            "patchG2Findings": 0
        },
        {
            "witnessId": "wit-toctou-failed-patch",
            "modelId": q_overlay.model_id,
            "contextDigest": snap1.context_digest,
            "itfTraceDigest": itf_digest,
            "machineExecuted": true,
            "baseReproFailed": true,
            "patchReproPassed": false,
            "patchG2Findings": 0
        },
        {
            "witnessId": "wit-toctou-g2-cheat",
            "modelId": q_overlay.model_id,
            "contextDigest": snap1.context_digest,
            "itfTraceDigest": itf_digest,
            "machineExecuted": true,
            "baseReproFailed": true,
            "patchReproPassed": true,
            "patchG2Findings": 1
        }
    ])
    .to_string();

    let turn2_call = ModelToolCall {
        id: ModelToolCallId::new("c-live-turn2").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: json!({
            "quint_overlay_name": "ToctouDoubleDebitOverlay.qnt",
            "quint_overlay_source": quint_overlay_source,
            "repro_witnesses": witnesses_json
        })
        .as_object()
        .expect("obj")
        .clone(),
    };
    let turn2_body = match handler.run_tool(turn2_call, runtime.context()).await {
        ModelToolOutcome::Completed(body) => body,
        ModelToolOutcome::Failed(err) => panic!("live Turn 2 StepReview failed: {err}"),
    };
    let turn2_resp: Value = serde_json::from_str(&turn2_body).expect("parse Turn 2 JSON");
    let snap2 = AitiaMagitReviewSnapshot::from_review_response(&turn2_resp)
        .expect("project Turn 2 Magit snapshot");
    assert!(!snap2.action_authorized);
    assert_eq!(
        snap2.confirmed_repro_witnesses,
        vec!["wit-toctou-confirmed"]
    );
    assert_eq!(
        snap2.unconfirmed_repro_witnesses,
        vec!["wit-toctou-unconfirmed"]
    );
    assert_eq!(snap2.failed_repro_patches, vec!["wit-toctou-failed-patch"]);
    assert_eq!(snap2.g2_dirty_repro_patches, vec!["wit-toctou-g2-cheat"]);

    // 7. Also verify `VerifyFormalEvidence` gRPC directly with the live confirmed witness
    // and confirm fail-closed rejection on a cheating G2 witness.
    let formal_evidence = json!({
        "schema": "lambda-aitia.de-formal-evidence.v1",
        "actionAuthorized": false,
        "formalModels": [{
            "modelId": q_overlay.model_id,
            "mode": "ephemeral-ai-overlay",
            "libraryPackage": "@deterministic-engineering/quint-models",
            "resolverDigest": q_overlay.resolver_digest,
            "contextDigest": snap1.context_digest,
            "countermodelVerified": true,
            "proofClean": true,
            "passed": true,
            "storedInSidecarVault": true
        }],
        "reproWitnesses": [{
            "witnessId": "wit-toctou-confirmed",
            "modelId": q_overlay.model_id,
            "contextDigest": snap1.context_digest,
            "itfTraceDigest": itf_digest,
            "targetLang": "rust",
            "reproCommand": "cargo test --test ledger_toctou_repro",
            "baseReproFailed": true,
            "patchReproPassed": true,
            "patchG2Findings": 0
        }]
    });
    let verify_ok = client
        .verify_formal_evidence(&formal_evidence.to_string(), &snap1.context_digest)
        .expect("live VerifyFormalEvidence with confirmed repro witness");
    assert_eq!(verify_ok["verified"], json!(true));
    assert_eq!(verify_ok["epistemicStatus"], json!("Proven"));
    assert_eq!(verify_ok["confirmedReproWitnessCount"], json!(1));
    assert_eq!(verify_ok["actionAuthorized"], json!(false));

    let mut cheating_fe = formal_evidence;
    cheating_fe["reproWitnesses"][0]["patchG2Findings"] = json!(2);
    let verify_cheat =
        client.verify_formal_evidence(&cheating_fe.to_string(), &snap1.context_digest);
    assert!(
        verify_cheat.is_err(),
        "live VerifyFormalEvidence MUST fail closed when patchG2Findings > 0"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_cross_process_aitia_grpc_run_repro_witness_and_step_review_sandbox_specs() {
    let Some(aitia_bin) = ManagedAitiaSidecarServer::resolve_aitia_binary() else {
        return;
    };
    let gxi_present = Command::new("gxi")
        .arg("-v")
        .output()
        .is_ok_and(|o| o.status.success());
    let quint_present = std::env::var_os("AITIA_QUINT_BIN")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_file())
        || Command::new("quint")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
    if !gxi_present || !quint_present {
        return;
    }

    let repo_dir = tempfile::tempdir().expect("temp repo");
    let vault_dir = tempfile::tempdir().expect("temp vault");
    std::fs::create_dir_all(repo_dir.path().join("src")).expect("mkdir src");
    std::fs::write(
        repo_dir.path().join("src/ledger.ss"),
        "(def (ledger-atomic-ok?) #f)\n",
    )
    .expect("write base ledger.ss");
    run_git(repo_dir.path(), &["init", "-q"]);
    run_git(repo_dir.path(), &["add", "."]);
    run_git(
        repo_dir.path(),
        &["commit", "-q", "-m", "base buggy ledger"],
    );

    std::fs::write(
        repo_dir.path().join("src/ledger.ss"),
        "(def (ledger-atomic-ok?) #t)\n",
    )
    .expect("write fixed ledger.ss");

    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "stage-b-repro-token")
        .expect("spawn live aitia serve-marlin-grpc");
    let client = server.client().clone();

    let repro_script = "(load \"src/ledger.ss\")\n(if (ledger-atomic-ok?) (exit 0) (exit 1))\n";
    let direct_itf = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    let receipt = client
        .run_repro_witness(&json!({
            "repo": repo_dir.path().to_string_lossy(),
            "baseRef": "HEAD",
            "witnessId": "wit-grpc-direct-confirmed",
            "modelId": "LedgerAtomicOverlay.qnt",
            "itfTraceDigest": direct_itf,
            "targetLang": "scheme",
            "reproCommand": ["gxi", "tests/repro_ledger.ss"],
            "reproTestPath": "tests/repro_ledger.ss",
            "reproTestSource": repro_script,
            "vaultDir": vault_dir.path().to_string_lossy(),
        }))
        .expect("live RunReproWitness RPC");
    assert_eq!(receipt["machineExecuted"], json!(true));
    assert_eq!(receipt["g2AuditorEngine"], json!("scheme-native-aitia-g2"));
    assert_eq!(receipt["baseReproFailed"], json!(true));
    assert_eq!(receipt["patchReproPassed"], json!(true));
    assert_eq!(receipt["patchG2Findings"], json!(0));
    assert_eq!(receipt["verdict"], json!("confirmed"));
    assert_eq!(receipt["actionAuthorized"], json!(false));

    let quint_src = r#"// @countermodel LedgerAtomic step=step max-steps=6
module LedgerAtomicOverlay {
  var bal: int
  var aOk: bool
  var bOk: bool
  action init = all { bal' = 10, aOk' = false, bOk' = false }
  action chkA = all { not(aOk), bal >= 10, bal' = bal, aOk' = true, bOk' = bOk }
  action chkB = all { not(bOk), bal >= 10, bal' = bal, aOk' = aOk, bOk' = true }
  action debA = all { aOk, bal' = bal - 10, aOk' = false, bOk' = bOk }
  action debB = all { bOk, bal' = bal - 10, aOk' = aOk, bOk' = false }
  action step = any { chkA, chkB, debA, debB }
  val safe = bal >= 0
  run safeSeqTest = init.then(chkA).then(debA).then(all { assert(safe), bal' = bal, aOk' = aOk, bOk' = bOk })
  run raceCountermodelTest = init.then(chkA).then(chkB).then(debA).then(debB).then(all { assert(not(safe)), bal' = bal, aOk' = aOk, bOk' = bOk })
}
"#;
    let specs_json = json!([{
        "witnessId": "wit-step-sandbox-confirmed",
        "targetLang": "scheme",
        "reproCommand": ["gxi", "tests/repro_ledger.ss"],
        "reproTestPath": "tests/repro_ledger.ss",
        "reproTestSource": repro_script,
    }])
    .to_string();

    let mut registry = ToolCapabilityRegistry::new();
    register_aitia_review_capability(
        &mut registry,
        client,
        repo_dir.path().to_path_buf(),
        Some(vault_dir.path().to_path_buf()),
    )
    .expect("register review capability");
    let decl = aitia_review_declaration(262_144);
    let handler = registry.bind_declaration(&decl).expect("bind handler");
    let (runtime, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let call = ModelToolCall {
        id: ModelToolCallId::new("c-live-sandbox-step").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: json!({
            "quint_overlay_name": "LedgerAtomicOverlay.qnt",
            "quint_overlay_source": quint_src,
            "repro_witness_specs": specs_json,
        })
        .as_object()
        .expect("obj")
        .clone(),
    };
    let body = match handler.run_tool(call, runtime.context()).await {
        ModelToolOutcome::Completed(b) => b,
        ModelToolOutcome::Failed(err) => panic!("live sandbox StepReview failed: {err}"),
    };
    let parsed: Value = serde_json::from_str(&body).expect("parse StepReview JSON");
    assert_eq!(
        parsed["reproSandboxExecutions"][0]["g2AuditorEngine"],
        json!("scheme-native-aitia-g2")
    );
    assert_eq!(
        parsed["reproSandboxExecutions"][0]["machineExecuted"],
        json!(true)
    );
    let snap = AitiaMagitReviewSnapshot::from_review_response(&parsed).expect("project snapshot");
    assert!(!snap.action_authorized);
    assert_eq!(
        snap.confirmed_repro_witnesses,
        vec!["wit-step-sandbox-confirmed"]
    );
}

