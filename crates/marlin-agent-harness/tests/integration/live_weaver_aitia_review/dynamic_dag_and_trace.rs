// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Offline contracts for DE `dynamic-dag` (ASCENT + FunFlow), DE Quint/Lean library
//! mounting, `nono-kernel-block-net`, and P4-T1/P4-T2 trace conformance gates.

use std::fs;
use std::path::Path;

use marlin_agent_harness::live_weaver::aitia_grpc::{
    AitiaMagitReviewSnapshot, ManagedAitiaSidecarServer,
};
use serde_json::json;

#[test]
fn offline_dynamic_dag_de_library_import_and_trace_conformance_contract() {
    let aitia_bin = ManagedAitiaSidecarServer::resolve_aitia_binary()
        .expect("aitia binary must be installed at ~/.local/bin/aitia or AITIA_BIN");
    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "marlin-phase1-3-offline-bearer")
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
        "module example.com/traceprobe\n\ngo 1.22\n",
    )
    .expect("write go.mod");
    fs::write(
        repo_dir.join("lane.go"),
        "package traceprobe\n\ntype Lane struct { ActiveEpoch int; AppliedEpoch int }\n",
    )
    .expect("write lane.go");
    run_git(&["add", "."]);
    run_git(&["commit", "-q", "-m", "init"]);

    let valid_dag = json!({
        "subject": "traceprobe/lane",
        "deModules": ["fenced-coalescing-mailbox", "bounded-capacity"],
        "nodes": [
            {
                "step": "quint-mailbox",
                "obligation": "ob-epoch-fence",
                "method": "de-quint",
                "claimKind": "bounded-interleaving",
                "deLibraryRef": "engineering.concurrency.fenced-coalescing-mailbox",
                "produces": ["itf-trace"],
                "countermodels": ["stale-epoch-overwrite"]
            },
            {
                "step": "lean-budget",
                "obligation": "ob-budget-bound",
                "method": "de-lean-poo",
                "claimKind": "unbounded-invariant",
                "deLibraryRef": "DeterministicEngineering.Engineering.Backpressure"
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

    let quint_de_import_src = r#"// @quint-extends engineering.concurrency.fenced-coalescing-mailbox
// @countermodel step=stepMailboxFlood invariant=safety max-steps=6
module traceprobe_mailbox_overlay {
  import concurrency_fenced_mailbox.* from "./de-library/engineering/concurrency/fenced-coalescing-mailbox/FencedCoalescingMailbox"
  run overlayPositiveTest = coalescedStaleDropTest
  run overlayCountermodelTest = mailboxFloodViolatesSafetyTest
}
"#;

    let lean_de_import_src = r#"-- @lean-extends DeterministicEngineering.Engineering.Backpressure
-- @countermodel
import DeterministicEngineering.Engineering.Backpressure

theorem lane_epoch_monotone (a b : Nat) : a + b = b + a := Nat.add_comm a b

theorem staleOverwriteCountermodel (e : Nat) : e < e + 1 := Nat.lt_succ_self e
"#;

    let trace_specs = json!([
        {
            "traceId": "trace-lane-conformance",
            "modelId": "TraceProbeOverlay.qnt",
            "targetLang": "go",
            "traceCommand": ["go", "test", "-v", "-run", "TestEmitLaneTrace", "./..."],
            "traceProbePath": "lane_trace_test.go",
            "traceProbeSource": "package traceprobe\n\nimport (\n\t\"fmt\"\n\t\"testing\"\n)\n\nfunc TestEmitLaneTrace(t *testing.T) {\n\tfmt.Println(`@TRACE {\"activeEpoch\":0,\"appliedEpoch\":0,\"pendingSlots\":0}`)\n\tfmt.Println(`@TRACE {\"activeEpoch\":1,\"appliedEpoch\":0,\"pendingSlots\":1}`)\n\tfmt.Println(`@TRACE {\"activeEpoch\":4,\"appliedEpoch\":2,\"pendingSlots\":2}`)\n}\n",
            "requiredStateKeys": ["activeEpoch", "appliedEpoch", "pendingSlots"],
            "minTraceSteps": 2,
            "requireItfValueAlignment": true
        },
        {
            "traceId": "trace-lane-divergent",
            "modelId": "TraceProbeOverlay.qnt",
            "targetLang": "go",
            "traceCommand": ["go", "test", "-v", "-run", "TestEmitDivergentTrace", "./..."],
            "traceProbePath": "lane_divergent_trace_test.go",
            "traceProbeSource": "package traceprobe\n\nimport (\n\t\"fmt\"\n\t\"testing\"\n)\n\nfunc TestEmitDivergentTrace(t *testing.T) {\n\tfmt.Println(`@TRACE {\"activeEpoch\":0,\"appliedEpoch\":0,\"pendingSlots\":0}`)\n\tfmt.Println(`@TRACE {\"activeEpoch\":9,\"appliedEpoch\":9,\"pendingSlots\":0}`)\n}\n",
            "requiredStateKeys": ["activeEpoch", "appliedEpoch", "pendingSlots"],
            "minTraceSteps": 2,
            "requireItfValueAlignment": true
        }
    ]);

    let resp = server
        .client()
        .step_review(&json!({
            "repo": repo_dir.to_string_lossy(),
            "baseRef": "HEAD",
            "verificationDag": valid_dag,
            "quintOverlayName": "TraceProbeOverlay.qnt",
            "quintOverlaySource": quint_de_import_src,
            "leanOverlayName": "TraceProbeLean.lean",
            "leanOverlaySource": lean_de_import_src,
            "traceConformanceSpecs": trace_specs,
        }))
        .expect("step_review phase 1-3 contract");

    assert_eq!(resp["actionAuthorized"], json!(false));
    assert_eq!(resp["dynamicDagEvaluation"]["admitted"], json!(true), "dag: {}", resp["dynamicDagEvaluation"]);
    assert_eq!(
        resp["dynamicDagEvaluation"]["funflowWaves"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    assert!(
        resp["deMonitoringProjection"]["formalLibraryEntries"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "DE formalLibraryEntries must be projected onto deMonitoringProjection"
    );
    assert_eq!(resp["formalOverlayExecution"]["passed"], json!(true), "quint: {}", resp["formalOverlayExecution"]);
    assert_eq!(resp["formalOverlayExecution"]["deLibraryMounted"], json!(true));
    assert_eq!(resp["formalOverlayExecution"]["itfCounterexampleCaptured"], json!(true));
    assert_eq!(resp["leanOverlayExecution"]["passed"], json!(true), "lean: {}", resp["leanOverlayExecution"]);
    assert_eq!(resp["leanOverlayExecution"]["deLibraryMounted"], json!(true));
    assert_eq!(resp["leanOverlayExecution"]["proofClean"], json!(true));
    assert_eq!(
        resp["traceConformanceExecutions"][0]["conformanceVerified"],
        json!(true),
        "trace conformance: {}",
        resp["traceConformanceExecutions"]
    );
    assert_eq!(
        resp["traceConformanceExecutions"][0]["traceEventCount"],
        json!(3)
    );
    assert_eq!(
        resp["traceConformanceExecutions"][0]["distinctStateCount"],
        json!(3)
    );
    assert_eq!(
        resp["traceConformanceExecutions"][0]["stateTransitionCount"],
        json!(2)
    );
    assert_eq!(
        resp["traceConformanceExecutions"][0]["degenerateConstantTrace"],
        json!(false)
    );
    assert_eq!(
        resp["traceConformanceExecutions"][0]["itfValueAlignmentVerified"],
        json!(true),
        "P4-T2 positive probe must value-align with live Quint ITF counterexample: {}",
        resp["traceConformanceExecutions"][0]
    );
    assert_eq!(
        resp["traceConformanceExecutions"][0]["itfTerminalStateMatched"],
        json!(true)
    );
    assert!(
        resp["traceConformanceExecutions"][0]["itfMatchedStepCount"]
            .as_u64()
            .unwrap_or(0)
            >= 3
    );
    // P4-T2 negative control: value-divergent @TRACE probe passes P4-T1 transition count,
    // but MUST be rejected fail-closed because it contradicts the live Quint ITF counterexample!
    assert_eq!(
        resp["traceConformanceExecutions"][1]["conformanceVerified"],
        json!(false),
        "P4-T2 gate MUST reject value-divergent @TRACE probe: {}",
        resp["traceConformanceExecutions"][1]
    );
    assert_eq!(
        resp["traceConformanceExecutions"][1]["degenerateConstantTrace"],
        json!(false)
    );
    assert_eq!(
        resp["traceConformanceExecutions"][1]["itfValueDivergenceRejected"],
        json!(true)
    );
    assert_eq!(
        resp["traceConformanceExecutions"][1]["itfTerminalStateMatched"],
        json!(false)
    );
    let snap = AitiaMagitReviewSnapshot::from_review_response(&resp)
        .expect("project Phase 6-9 AitiaMagitReviewSnapshot");
    assert!(!snap.action_authorized);
    assert_eq!(snap.dynamic_dag_admitted, Some(true));
    assert_eq!(snap.dynamic_dag_waves, 2);
    assert_eq!(snap.trace_conformance_verified, 1);
    assert_eq!(snap.trace_state_transitions_verified, 2);
    assert_eq!(snap.degenerate_constant_traces_rejected, 0);
    assert_eq!(snap.itf_value_aligned_probes, 1);
    assert_eq!(snap.itf_value_divergent_probes_rejected, 1);
    if Path::new("/opt/homebrew/bin/nono").is_file() {
        assert_eq!(
            resp["traceConformanceExecutions"][0]["sandboxConfinement"],
            json!("nono-kernel-block-net")
        );
        assert_eq!(
            resp["traceConformanceExecutions"][0]["kernelNetworkBlocked"],
            json!(true)
        );
        assert_eq!(snap.nono_kernel_confined_probes, 2);
    }
    // Target repository must remain 100% untouched (probes lived ONLY in ephemeral worktrees!).
    assert!(
        !repo_dir.join("lane_trace_test.go").exists()
            && !repo_dir.join("lane_divergent_trace_test.go").exists(),
        "ephemeral trace probes must NEVER pollute target repository"
    );

    // Negative controls:
    //   (1) AI DAG with llm-judge rejected by AR01/MR01;
    //   (2) Junk Lean proof rejected by P4 gate;
    //   (3) Constant-state @TRACE probe (stateTransitionCount == 0) rejected fail-closed by P4-T1 gate!
    let bad_trace_specs = json!([{
        "traceId": "trace-constant-zero",
        "modelId": "TraceProbeOverlay.qnt",
        "targetLang": "go",
        "traceCommand": ["go", "test", "-v", "-run", "TestEmitConstantTrace", "./..."],
        "traceProbePath": "lane_const_trace_test.go",
        "traceProbeSource": "package traceprobe\n\nimport (\n\t\"fmt\"\n\t\"testing\"\n)\n\nfunc TestEmitConstantTrace(t *testing.T) {\n\tfmt.Println(`@TRACE {\"activeEpoch\":0,\"appliedEpoch\":0,\"pendingSlots\":0}`)\n\tfmt.Println(`@TRACE {\"activeEpoch\":0,\"appliedEpoch\":0,\"pendingSlots\":0}`)\n}\n",
        "requiredStateKeys": ["activeEpoch", "appliedEpoch", "pendingSlots"],
        "minTraceSteps": 2
    }]);
    let bad_resp = server
        .client()
        .step_review(&json!({
            "repo": repo_dir.to_string_lossy(),
            "baseRef": "HEAD",
            "verificationDag": {
                "subject": "bad-ai",
                "nodes": [{
                    "step": "judge",
                    "obligation": "ob-1",
                    "method": "llm-judge",
                    "claimKind": "bounded-interleaving"
                }]
            },
            "leanOverlayName": "JunkProof.lean",
            "leanOverlaySource": "-- @countermodel\ntheorem fake : True := trivial\ntheorem fakeCountermodel : 0 = 0 := rfl\n",
            "traceConformanceSpecs": bad_trace_specs,
        }))
        .expect("step_review negative controls");
    assert_eq!(bad_resp["actionAuthorized"], json!(false));
    assert_eq!(bad_resp["dynamicDagEvaluation"]["admitted"], json!(false));
    assert_eq!(bad_resp["leanOverlayExecution"]["passed"], json!(false));
    assert_eq!(bad_resp["leanOverlayExecution"]["proofClean"], json!(false));
    assert!(
        bad_resp["leanOverlayExecution"]["junkFormalizationFindings"]
            .as_array()
            .is_some_and(|a| a.len() >= 2),
        "Anti-Junk-Formalization gate must reject vacuous Lean theorems"
    );
    assert_eq!(
        bad_resp["traceConformanceExecutions"][0]["conformanceVerified"],
        json!(false),
        "P4-T1 gate MUST reject constant-state @TRACE probes: {}",
        bad_resp["traceConformanceExecutions"]
    );
    assert_eq!(
        bad_resp["traceConformanceExecutions"][0]["degenerateConstantTrace"],
        json!(true)
    );
    assert_eq!(
        bad_resp["traceConformanceExecutions"][0]["stateTransitionCount"],
        json!(0)
    );
    let bad_snap = AitiaMagitReviewSnapshot::from_review_response(&bad_resp)
        .expect("project negative-control Magit snapshot");
    assert!(!bad_snap.action_authorized);
    assert_eq!(bad_snap.dynamic_dag_admitted, Some(false));
    assert_eq!(bad_snap.trace_conformance_verified, 0);
    assert_eq!(bad_snap.degenerate_constant_traces_rejected, 1);
    assert!(
        !repo_dir.join("lane_const_trace_test.go").exists(),
        "negative-control trace probe must NEVER pollute target repository"
    );
}
