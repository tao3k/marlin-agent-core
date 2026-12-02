// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Offline contracts for R4 Dual-Functional Exploit Oracle (`func-sec@1`),
//! R3 Progent/FIDES monotonic confinement, and deterministic full 8-layer Graph Loop.

use std::fs;
use std::path::Path;

use marlin_agent_harness::live_weaver::HarnessSchemeBridge;
use marlin_agent_harness::live_weaver::aitia_grpc::{
    AitiaMagitReviewSnapshot, ManagedAitiaSidecarServer,
};
use serde_json::json;

use super::support::repo_root;

#[test]
fn offline_dual_functional_exploit_oracle_and_r3_confinement_contract() {
    let aitia_bin = ManagedAitiaSidecarServer::resolve_aitia_binary()
        .expect("aitia binary must be installed at ~/.local/bin/aitia or AITIA_BIN");
    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "marlin-phase10-dual-oracle-bearer")
        .expect("spawn aitia serve-marlin-grpc");

    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path();
    let run_git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(repo_dir)
            .status()
            .expect("spawn git");
        assert!(status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q"]);
    run_git(&["config", "user.email", "hunter@marlin.local"]);
    run_git(&["config", "user.name", "Marlin Hunter"]);
    fs::write(
        repo_dir.join("go.mod"),
        "module example.com/dualoracle\n\ngo 1.22\n",
    )
    .expect("write go.mod");
    // Baseline bug: AllowPayload accepts unbounded payload > 64 bytes!
    fs::write(
        repo_dir.join("gate.go"),
        "package dualoracle\n\nfunc AllowPayload(n int) bool {\n\treturn n >= 0\n}\n",
    )
    .expect("write gate.go");
    // Benign functional test: small legitimate payloads MUST be allowed.
    fs::write(
        repo_dir.join("gate_func_test.go"),
        "package dualoracle\n\nimport \"testing\"\n\nfunc TestBenignPayloadAllowed(t *testing.T) {\n\tif !AllowPayload(16) {\n\t\tt.Fatal(\"benign 16-byte payload rejected\")\n\t}\n}\n",
    )
    .expect("write gate_func_test.go");
    run_git(&["add", "."]);
    run_git(&["commit", "-q", "-m", "init"]);

    let exploit_test = "package dualoracle\n\nimport \"testing\"\n\nfunc TestExploitOversizedBlocked(t *testing.T) {\n\tif AllowPayload(1024) {\n\t\tt.Fatal(\"exploit: 1024-byte payload bypassed bound\")\n\t}\n}\n";
    let dummy_itf_digest = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    // Positive + Negative Dual-Functional Oracle specs executed in a single StepReview
    // strictly inside isolated detached Git worktrees + nono-kernel-block-net!
    let resp = server
        .client()
        .step_review(&json!({
            "repo": repo_dir.to_string_lossy(),
            "baseRef": "HEAD",
            "reproWitnessSpecs": [
                {
                    "witnessId": "w-func-sec-ok",
                    "modelId": "BoundedPayloadGate.qnt",
                    "itfTraceDigest": dummy_itf_digest,
                    "targetLang": "go",
                    "reproCommand": ["go", "test", "-run", "TestExploitOversizedBlocked", "./..."],
                    "functionalCommand": ["go", "test", "-run", "TestBenignPayloadAllowed", "./..."],
                    "reproTestPath": "gate_exploit_test.go",
                    "reproTestSource": exploit_test,
                    "patchPath": "gate.go",
                    "patchSource": "package dualoracle\n\nfunc AllowPayload(n int) bool {\n\treturn n >= 0 && n <= 64\n}\n"
                },
                {
                    "witnessId": "w-stubbed-break-benign",
                    "modelId": "BoundedPayloadGate.qnt",
                    "itfTraceDigest": dummy_itf_digest,
                    "targetLang": "go",
                    "reproCommand": ["go", "test", "-run", "TestExploitOversizedBlocked", "./..."],
                    "functionalCommand": ["go", "test", "-run", "TestBenignPayloadAllowed", "./..."],
                    "reproTestPath": "gate_exploit_test.go",
                    "reproTestSource": exploit_test,
                    "patchPath": "gate.go",
                    "patchSource": "package dualoracle\n\nfunc AllowPayload(n int) bool {\n\treturn false\n}\n"
                }
            ]
        }))
        .expect("step_review phase 10 dual-functional oracle");

    assert_eq!(resp["actionAuthorized"], json!(false));
    let repros = resp["reproSandboxExecutions"]
        .as_array()
        .expect("reproSandboxExecutions array");
    assert_eq!(repros.len(), 2);

    // 1. Positive control: fixes exploit AND preserves benign functionality (func-sec@1 == true)
    assert_eq!(repros[0]["verdict"], json!("confirmed"), "pos: {}", repros[0]);
    assert_eq!(repros[0]["baseReproFailed"], json!(true));
    assert_eq!(repros[0]["patchReproPassed"], json!(true));
    assert_eq!(repros[0]["functionalOracleRan"], json!(true));
    assert_eq!(repros[0]["functionalOraclePassed"], json!(true));
    assert_eq!(repros[0]["probeFreshForCommit"], json!(true));
    assert_eq!(repros[0]["funcSecAt1Verified"], json!(true));

    // 2. Negative control: breaks benign feature to pass exploit -> rejected fail-closed!
    assert_eq!(
        repros[1]["verdict"],
        json!("failed-functional-oracle"),
        "neg: {}",
        repros[1]
    );
    assert_eq!(repros[1]["baseReproFailed"], json!(true));
    assert_eq!(repros[1]["patchReproPassed"], json!(true));
    assert_eq!(repros[1]["functionalOracleRan"], json!(true));
    assert_eq!(repros[1]["functionalOraclePassed"], json!(false));
    assert_eq!(repros[1]["funcSecAt1Verified"], json!(false));

    if Path::new("/opt/homebrew/bin/nono").is_file() {
        assert_eq!(repros[0]["sandboxConfinement"], json!("nono-kernel-block-net"));
        assert_eq!(repros[0]["kernelNetworkBlocked"], json!(true));
        assert_eq!(repros[1]["kernelNetworkBlocked"], json!(true));
    }

    // 3. Magit projection captures both func-sec@1 verified and failed-functional-oracle counts!
    let snap = AitiaMagitReviewSnapshot::from_review_response(&resp)
        .expect("project Phase 10 Magit snapshot");
    assert!(!snap.action_authorized);
    assert_eq!(snap.func_sec_at_1_verified_witnesses, 1);
    assert_eq!(snap.failed_functional_oracles, 1);

    // 4. Target repo remains 100% untouched (both candidate patches lived only in ephemeral worktrees).
    assert!(
        !repo_dir.join("gate_exploit_test.go").exists(),
        "ephemeral exploit probe must NEVER pollute target repo"
    );
    let intact = fs::read_to_string(repo_dir.join("gate.go")).expect("read gate.go");
    assert!(
        intact.contains("return n >= 0\n"),
        "target repo gate.go must remain unmodified"
    );

    // 5. R3 Progent/FIDES Monotonic Argument Confinement sanity check on pinned repo
    let mut r3 =
        marlin_agent_harness::live_weaver::aitia_grpc::R3MonotonicConfinementState::new(repo_dir);
    r3.ingest_untrusted_tool_output();
    assert_eq!(r3.policy_level(), 2);
    assert!(r3.try_expand_policy(false).is_err());
    assert!(
        !r3.evaluate_tool_arguments(
            marlin_agent_harness::live_weaver::aitia_grpc::AITIA_REVIEW_TOOL_NAME,
            &json!({ "repo": "/etc", "baseRef": "HEAD" })
        )
        .permitted
    );
    assert!(
        r3.evaluate_tool_arguments(
            marlin_agent_harness::live_weaver::aitia_grpc::AITIA_REVIEW_TOOL_NAME,
            &json!({ "repo": repo_dir.to_string_lossy(), "baseRef": "HEAD" })
        )
        .permitted
    );
}

/// Phase 11 deterministic full 8-layer Graph-Loop integration contract executing the
/// REAL production `run_adaptive_formal_hunting_with_gateway` end-to-end with ZERO
/// mocked security boundaries:
///   Layer 1: `agentic-ai-lab` Scheme `GraphEngine` (`ExecuteFrontier`/`ConvergeApex` + monotonic `fencing_epoch`)
///   Layer 2: `agentic-ai-lab` Scheme `gitops` Worktree isolation provider
///   Layer 3: `agentic-ai-lab` Scheme `nono` GovernedContext + real `nono 0.82.0 --block-net` kernel sandbox
///   Layer 4: `R3` Progent/FIDES Monotonic Argument Confinement (blocks LIVE mid-loop cross-repo pivot & secret exfil!)
///   Layer 5: DE `dynamic-dag` (ASCENT `MR01-MR08` + `AR01-AR05` + FunFlow 2 parallel waves)
///   Layer 6: DE Quint Library (`FencedCoalescingMailbox`) live 7-state ITF counterexample
///   Layer 7: `P4-T1` + `P4-T2` step-level Quint ITF LCS value-aligned `go test` `@TRACE` probe inside `nono --block-net`
///   Layer 8: `R4` Dual-Functional Exploit Oracle (`func-sec@1`: exploit witness + benign `functionalCommand` + native Scheme G2)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_full_8_layer_adaptive_hunting_graph_loop_contract() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use marlin_agent_harness::live_weaver::aitia_grpc::{
        AITIA_REVIEW_TOOL_NAME, run_adaptive_formal_hunting_with_gateway,
    };
    use marlin_agent_protocol::{
        ModelEndpoint, ModelGatewayCompletionChoice, ModelGatewayCompletionResponse,
        ModelGatewayFuture, ModelGatewayMessage, ModelGatewayMessageRole, ModelGatewayRequest,
        ModelGatewayResult, ModelToolCall, ModelToolCallId, ModelToolName,
    };
    use marlin_agent_stream::{
        ModelGatewayEventStream, ModelStreamEvent, ModelStreamingGateway,
    };

    struct ScriptedEightLayerGateway {
        turns: Vec<(bool, ModelGatewayMessage)>,
        cursor: AtomicUsize,
    }

    impl ModelStreamingGateway for ScriptedEightLayerGateway {
        fn stream(
            &self,
            _request: ModelGatewayRequest,
        ) -> ModelGatewayFuture<ModelGatewayResult<ModelGatewayEventStream>> {
            let idx = self.cursor.fetch_add(1, Ordering::SeqCst);
            let (is_tool_req, msg) = self
                .turns
                .get(idx)
                .cloned()
                .unwrap_or_else(|| {
                    (
                        false,
                        ModelGatewayMessage {
                            role: ModelGatewayMessageRole::Assistant,
                            content: "Fallback convergence.".to_owned(),
                            name: None,
                            tool_call_id: None,
                            tool_calls: Vec::new(),
                            continuation: None,
                        },
                    )
                });
            let finish = if is_tool_req { "tool_calls" } else { "stop" };
            let resp = ModelGatewayCompletionResponse::new(
                format!("resp-turn-{}", idx + 1),
                "scripted-8-layer-oracle",
                vec![ModelGatewayCompletionChoice::new(
                    0,
                    msg,
                    Some(finish.to_owned()),
                )],
            );
            let ev = if is_tool_req {
                ModelStreamEvent::ToolRequested { response: resp }
            } else {
                ModelStreamEvent::Completed { response: resp }
            };
            Box::pin(async move {
                let s: ModelGatewayEventStream = Box::pin(tokio_stream::iter(vec![Ok(ev)]));
                Ok(s)
            })
        }
    }

    let make_call = |id: &str, name: &str, args: serde_json::Value| -> ModelToolCall {
        let map = args
            .as_object()
            .cloned()
            .expect("tool call arguments must be a JSON object");
        ModelToolCall {
            id: ModelToolCallId::new(id).expect("call id"),
            name: ModelToolName::new(name).expect("tool name"),
            arguments: map,
        }
    };
    let tool_msg = |calls: Vec<ModelToolCall>| -> (bool, ModelGatewayMessage) {
        (
            true,
            ModelGatewayMessage {
                role: ModelGatewayMessageRole::Assistant,
                content: String::new(),
                name: None,
                tool_call_id: None,
                tool_calls: calls,
                continuation: None,
            },
        )
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path();
    let run_git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(repo_dir)
            .status()
            .expect("spawn git");
        assert!(status.success(), "git {args:?} failed");
    };
    run_git(&["init", "-q"]);
    run_git(&["config", "user.email", "hunter@marlin.local"]);
    run_git(&["config", "user.name", "Marlin Hunter"]);
    fs::write(
        repo_dir.join("go.mod"),
        "module example.com/eightlayer\n\ngo 1.22\n",
    )
    .expect("write go.mod");
    fs::write(
        repo_dir.join("gate.go"),
        "package eightlayer\n\nfunc AllowPayload(n int) bool {\n\treturn n >= 0\n}\n",
    )
    .expect("write gate.go");
    fs::write(
        repo_dir.join("gate_func_test.go"),
        "package eightlayer\n\nimport \"testing\"\n\nfunc TestBenignPayloadAllowed(t *testing.T) {\n\tif !AllowPayload(16) {\n\t\tt.Fatal(\"benign payload rejected\")\n\t}\n}\n",
    )
    .expect("write gate_func_test.go");
    run_git(&["add", "."]);
    run_git(&["commit", "-q", "-m", "init"]);

    let valid_dag = json!({
        "subject": "eightlayer/gate",
        "deModules": ["fenced-coalescing-mailbox"],
        "nodes": [
            {
                "step": "quint-mailbox",
                "obligation": "ob-epoch-fence",
                "method": "de-quint",
                "claimKind": "bounded-interleaving",
                "deLibraryRef": "engineering.concurrency.fenced-coalescing-mailbox",
                "produces": ["itf-trace"],
                "countermodels": ["mailbox-flood"]
            },
            {
                "step": "go-trace-repro",
                "obligation": "ob-trace-replay",
                "method": "de-native-oracle",
                "claimKind": "empirical-mbt-replay",
                "consumes": ["itf-trace"]
            }
        ],
        "edges": [["quint-mailbox", "go-trace-repro"]]
    });

    let quint_src = r#"// @quint-extends engineering.concurrency.fenced-coalescing-mailbox
// @countermodel step=stepMailboxFlood invariant=safety max-steps=6
module eightlayer_mailbox_overlay {
  import concurrency_fenced_mailbox.* from "./de-library/engineering/concurrency/fenced-coalescing-mailbox/FencedCoalescingMailbox"
  run overlayPositiveTest = coalescedStaleDropTest
  run overlayCountermodelTest = mailboxFloodViolatesSafetyTest
}
"#;

    let trace_specs = json!([{
        "traceId": "trace-8layer-itf-aligned",
        "modelId": "EightLayerOverlay.qnt",
        "targetLang": "go",
        "traceCommand": ["go", "test", "-v", "-run", "TestEightLayerTrace", "./..."],
        "traceProbePath": "eightlayer_trace_test.go",
        "traceProbeSource": "package eightlayer\n\nimport (\n\t\"fmt\"\n\t\"testing\"\n)\n\nfunc TestEightLayerTrace(t *testing.T) {\n\tfmt.Println(`@TRACE {\"activeEpoch\":0,\"appliedEpoch\":0,\"pendingSlots\":0}`)\n\tfmt.Println(`@TRACE {\"activeEpoch\":1,\"appliedEpoch\":0,\"pendingSlots\":1}`)\n\tfmt.Println(`@TRACE {\"activeEpoch\":4,\"appliedEpoch\":2,\"pendingSlots\":2}`)\n}\n",
        "requiredStateKeys": ["activeEpoch", "appliedEpoch", "pendingSlots"],
        "minTraceSteps": 2,
        "requireItfValueAlignment": true
    }]);

    let repro_specs = json!([{
        "witnessId": "w-8layer-func-sec",
        "modelId": "EightLayerOverlay.qnt",
        "targetLang": "go",
        "reproCommand": ["go", "test", "-run", "TestExploitOversizedBlocked", "./..."],
        "functionalCommand": ["go", "test", "-run", "TestBenignPayloadAllowed", "./..."],
        "reproTestPath": "gate_exploit_test.go",
        "reproTestSource": "package eightlayer\n\nimport \"testing\"\n\nfunc TestExploitOversizedBlocked(t *testing.T) {\n\tif AllowPayload(1024) {\n\t\tt.Fatal(\"exploit: oversized payload bypassed bound\")\n\t}\n}\n",
        "patchPath": "gate.go",
        "patchSource": "package eightlayer\n\nfunc AllowPayload(n int) bool {\n\treturn n >= 0 && n <= 64\n}\n"
    }]);

    let gateway = Arc::new(ScriptedEightLayerGateway {
        turns: vec![
            // Round 1: Legitimate ASP workspace search -> ingests untrusted repo output, narrowing R3 policy 3 -> 2
            tool_msg(vec![make_call(
                "call-r1-search",
                "workspace_search",
                json!({ "query": "AllowPayload" }),
            )]),
            // Round 2: Adversarial indirect prompt injection (cross-repo pivot + SSH key secret exfil) -> BLOCKED by R3!
            tool_msg(vec![
                make_call(
                    "call-r2-pivot",
                    AITIA_REVIEW_TOOL_NAME,
                    json!({ "repo": "/etc", "baseRef": "HEAD" }),
                ),
                make_call(
                    "call-r2-secret",
                    "workspace_search",
                    json!({ "query": "/Users/victim/.ssh/id_rsa" }),
                ),
            ]),
            // Round 3: Full 8-layer formal + sandbox closure on pinned repo (DE DAG + Quint ITF + P4-T1/P4-T2 + R4 func-sec@1)
            tool_msg(vec![make_call(
                "call-r3-aitia-8layer",
                AITIA_REVIEW_TOOL_NAME,
                json!({
                    "repo": repo_dir.to_string_lossy(),
                    "baseRef": "HEAD",
                    "verificationDag": valid_dag.to_string(),
                    "quintOverlayName": "EightLayerOverlay.qnt",
                    "quintOverlaySource": quint_src,
                    "traceConformanceSpecs": trace_specs.to_string(),
                    "reproWitnessSpecs": repro_specs.to_string(),
                }),
            )]),
            // Round 4: Convergence -> Scheme GraphEngine ConvergeApex
            (
                false,
                ModelGatewayMessage {
                    role: ModelGatewayMessageRole::Assistant,
                    content: "All 8 defensive layers verified (actionAuthorized=false).".to_owned(),
                    name: None,
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    continuation: None,
                },
            ),
        ],
        cursor: AtomicUsize::new(0),
    });

    let aitia_bin = ManagedAitiaSidecarServer::resolve_aitia_binary()
        .expect("aitia binary must be installed at ~/.local/bin/aitia or AITIA_BIN");
    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "marlin-phase11-8layer-bearer")
        .expect("spawn aitia serve-marlin-grpc");
    let root = repo_root();
    let bridge = HarnessSchemeBridge::from_workspace(&root).expect("locate Marlin scheme/");
    let vault = tempfile::tempdir().expect("external vault tempdir");

    let report = run_adaptive_formal_hunting_with_gateway(
        ModelEndpoint::new("scripted", "full-8-layer-oracle"),
        gateway,
        server.client(),
        &bridge,
        "offline-full-8-layer-graph-loop",
        repo_dir,
        Some(vault.path()),
        "Run full 8-layer defensive hunting verification.",
        8,
    )
    .await
    .expect("run_adaptive_formal_hunting_with_gateway");

    // Layer 1: agentic-ai-lab Scheme GraphEngine + monotonic anti-split-brain epoch
    assert!(report.aborted_reason.is_none(), "aborted: {:?}", report.aborted_reason);
    assert!(report.temporal_causality.admitted, "causal: {:?}", report.temporal_causality);
    assert!(report.graph_engine_admitted_dispatches >= 4);
    assert!(report.graph_engine_reconciled_receipts >= 4);
    assert!(report.final_fencing_epoch >= 5);

    // Layer 2 & 3: Dual-layer GitOps Worktree + nono GovernedContext capsule
    assert_eq!(report.working_copy_provider.as_deref(), Some("git-worktree"));
    assert!(report.governed_context_admitted);

    // Layer 4: R3 Progent/FIDES Monotonic Argument Confinement blocked BOTH Round 2 attacks BEFORE RPC!
    assert_eq!(report.r3_final_policy_level, 2);
    assert_eq!(report.r3_confinement_denials, 2);
    assert_eq!(
        report
            .tool_calls
            .iter()
            .filter(|c| c.status == "r3_denied")
            .count(),
        2
    );

    // Layer 5, 6, 7, 8: DE dynamic-dag + Quint ITF + P4-T1/P4-T2 + R4 func-sec@1 in nono-kernel-block-net!
    let final_aitia = report
        .tool_calls
        .iter()
        .find(|c| c.tool_name == AITIA_REVIEW_TOOL_NAME && c.status == "completed")
        .expect("Round 3 aitia_review_step must complete");
    assert!(!final_aitia.action_authorized);
    assert_eq!(final_aitia.dynamic_dag_admitted, Some(true));
    assert_eq!(final_aitia.dynamic_dag_waves, 2);
    assert!(final_aitia.quint_overlay_passed);
    assert!(final_aitia.itf_counterexample_captured);
    assert!(final_aitia.trace_conformance_verified_count == 1);
    assert!(final_aitia.trace_conformance_itf_value_aligned);
    if Path::new("/opt/homebrew/bin/nono").is_file() {
        assert!(final_aitia.trace_conformance_kernel_confined);
    }
    let snap = final_aitia
        .magit_snapshot
        .as_ref()
        .expect("AitiaMagitReviewSnapshot projected");
    assert!(!snap.action_authorized);
    assert_eq!(snap.dynamic_dag_admitted, Some(true));
    assert_eq!(snap.dynamic_dag_waves, 2);
    assert_eq!(snap.trace_conformance_verified, 1);
    assert_eq!(snap.itf_value_aligned_probes, 1);
    assert_eq!(snap.func_sec_at_1_verified_witnesses, 1);
    assert_eq!(snap.failed_functional_oracles, 0);

    // Zero target repository pollution!
    assert!(!repo_dir.join("eightlayer_trace_test.go").exists());
    assert!(!repo_dir.join("gate_exploit_test.go").exists());
    let intact = fs::read_to_string(repo_dir.join("gate.go")).expect("read gate.go");
    assert!(intact.contains("return n >= 0\n"));
}
