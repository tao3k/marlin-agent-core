// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Offline gRPC, Cedar, CAS, bi-temporal causality, and dual-component ASP/DE contracts.

use std::fs;
use std::path::Path;

use marlin_agent_harness::live_weaver::aitia_grpc::{
    AitiaMagitReviewSnapshot, ManagedAitiaSidecarServer,
    aitia_dual_component_hunting_readonly_governance_policy,
    aitia_review_readonly_governance_policy,
};
use marlin_agent_harness::live_weaver::{
    CompiledHarnessGovernanceGate, HarnessSchemeBridge, TrajectoryEvent, TrajectoryEventKind,
};
use serde_json::json;

use super::support::{create_sample_defective_git_repo, repo_root, run_git};

#[test]
fn offline_marlin_aitia_grpc_cedar_cas_and_bitemporal_contract() {
    let root = repo_root();
    let aitia_bin = ManagedAitiaSidecarServer::resolve_aitia_binary()
        .expect("aitia binary must be installed at ~/.local/bin/aitia or AITIA_BIN");

    // 1. Verify fail-closed Cedar read-only governance permits ONLY `aitia_review_step`
    //    and denies `bash`, `write_file`, and capability spoofing.
    let gate = CompiledHarnessGovernanceGate::compile(aitia_review_readonly_governance_policy())
        .expect("compile aitia read-only Cedar gate");
    let allow_review =
        gate.evaluate_tool_call("aitia-offline", "c-1", "aitia_review_step", Some("review"));
    assert!(allow_review.permitted && !allow_review.is_write);
    assert_eq!(allow_review.cedar_decision, "Allow");

    let deny_bash = gate.evaluate_tool_call("aitia-offline", "c-2", "bash", Some("review"));
    assert!(!deny_bash.permitted && deny_bash.is_write);
    assert_eq!(deny_bash.cedar_decision, "Forbid");

    let deny_write = gate.evaluate_tool_call("aitia-offline", "c-3", "write_file", Some("review"));
    assert!(!deny_write.permitted && deny_write.is_write);

    let deny_unlisted =
        gate.evaluate_tool_call("aitia-offline", "c-4", "workspace_search", Some("search"));
    assert!(!deny_unlisted.permitted);

    // 2. Spawn process-isolated `aitia serve-marlin-grpc` with fresh Bearer token.
    let token = "marlin-offline-bearer-9f8e7d6c5b4a";
    let server =
        ManagedAitiaSidecarServer::spawn(&aitia_bin, token).expect("spawn aitia serve-marlin-grpc");
    let client = server.client();

    // Negative control: wrong Bearer token MUST fail closed with UNAUTHENTICATED (status 16).
    let bad_auth = client
        .call_rpc_raw("Health", &json!({}), Some("wrong-token"))
        .expect("raw Health call");
    assert_eq!(bad_auth.grpc_status, 16);

    // Health + single-source-of-truth `GetToolSchema` -> Marlin `ModelToolDefinition`.
    let health = client.health().expect("Health RPC");
    assert_eq!(health["status"].as_str(), Some("SERVING"));
    assert_eq!(health["actionAuthorized"].as_bool(), Some(false));

    let tool_def = client.get_tool_definition().expect("GetToolSchema RPC");
    assert_eq!(tool_def.name.as_str(), "aitia_review_step");
    assert!(tool_def.description.contains("aitia-review-plan"));
    assert!(tool_def.parameters["properties"]["planSexp"].is_object());

    // 3. Create temp Git repo with real DE G2 defects and run Turn 1 -> Turn 2 -> Cycle over gRPC!
    let tmp = tempfile::tempdir().expect("tempdir");
    create_sample_defective_git_repo(tmp.path());
    let repo_str = tmp.path().to_string_lossy().into_owned();

    // Turn 1: zero-knowledge discovery `{ "repo": ... }`
    let turn1 = client
        .step_review(&json!({ "repo": repo_str }))
        .expect("Turn 1 StepReview discovery");
    assert_eq!(turn1["actionAuthorized"].as_bool(), Some(false));
    assert_eq!(
        turn1["sharedPrefix"]["sharedPrefixCasHit"].as_bool(),
        Some(false)
    );
    assert!(
        turn1["sharedPrefix"]["totalDiffFindings"]
            .as_u64()
            .unwrap_or(0)
            >= 2
    );
    assert!(
        turn1["dslGrammar"].is_array(),
        "Turn 1 must emit dslGrammar"
    );
    assert!(
        turn1["sexpPlanTemplate"].is_string(),
        "Turn 1 must emit sexpPlanTemplate"
    );
    assert!(
        !turn1["recommendedFormalModels"]
            .as_array()
            .expect("recommendedFormalModels")
            .is_empty()
    );

    // Turn 2: declarative `(aitia-review-plan ...)` S-expr -> hits cross-round FunFlow CAS,
    // converges 2 -> 1 unique-deduction world, and omits bulky teaching kit!
    let plan_sexp = format!(
        "(aitia-review-plan\n\
           (scenario \"marlin-auth-gate-review\")\n\
           (repo \"{repo_str}\")\n\
           (depends-on \"audit-diff\" \"verify-formal\")\n\
           (open-branches \"hyp-real-g2-defect\" \"hyp-false-positive\")\n\
           (probes\n\
             (probe \"hyp-real-g2-defect\" supports \"auth_gate.rs deleted assert and added unwrap_or_default\")\n\
             (probe \"hyp-false-positive\" refutes \"gix diff proves unwrap_or_default is live code\")))"
    );
    let turn2 = client
        .step_review(&json!({ "repo": repo_str, "planSexp": plan_sexp }))
        .expect("Turn 2 StepReview S-expr");
    assert_eq!(turn2["actionAuthorized"].as_bool(), Some(false));
    assert_eq!(
        turn2["sharedPrefix"]["sharedPrefixCasHit"].as_bool(),
        Some(true),
        "Turn 2 over unchanged diff MUST hit cross-round FunFlow CAS"
    );
    assert_eq!(turn2["planValidation"]["validated"].as_bool(), Some(true));
    assert_eq!(turn2["planValidation"]["acyclic"].as_bool(), Some(true));
    assert_eq!(
        turn2["ascentChoiceSolution"]["choiceStatus"].as_str(),
        Some("unique-deduction")
    );
    assert_eq!(
        turn2["ascentChoiceSolution"]["worldCount"].as_u64(),
        Some(1)
    );
    assert!(
        turn2.get("dslGrammar").is_none(),
        "Turn 2 valid plan must omit bulky dslGrammar to save LLM tokens"
    );
    assert_eq!(
        turn2["compactChoices"].as_bool(),
        Some(true),
        "Turn 2 valid plan must enable compactChoices (omitting choices[*].template)"
    );
    assert!(
        turn2["choices"]
            .as_array()
            .expect("choices")
            .iter()
            .all(|c| c.get("template").is_none()),
        "Turn 2 compactChoices must omit nested template objects"
    );
    let turn1_bytes = serde_json::to_string(&turn1).expect("t1 json").len();
    let turn2_bytes = serde_json::to_string(&turn2).expect("t2 json").len();
    assert!(
        turn2_bytes < turn1_bytes,
        "Turn 2 compact response ({turn2_bytes}B) must be smaller than Turn 1 discovery ({turn1_bytes}B)"
    );

    // Turn 2b: Machine-executed Quint 0.33 ephemeral overlay over gRPC:
    //   (a) vacuous overlay without @countermodel MUST fail closed!
    let vacuous_qnt = "module VacuousAuth {\n  var ok: bool\n  action init = ok' = true\n  run trivialTest = init.expect(ok)\n}\n";
    let turn2_vac = client
        .step_review(&json!({
            "repo": repo_str,
            "planSexp": plan_sexp,
            "quintOverlayName": "VacuousAuth.qnt",
            "quintOverlaySource": vacuous_qnt,
        }))
        .expect("Turn 2b vacuous Quint overlay");
    assert_eq!(
        turn2_vac["formalOverlayExecution"]["passed"].as_bool(),
        Some(false)
    );
    assert_eq!(
        turn2_vac["formalOverlayExecution"]["countermodelVerified"].as_bool(),
        Some(false)
    );
    assert_eq!(
        turn2_vac["formalOverlayExecution"]["storedInSidecarVault"].as_bool(),
        Some(true)
    );

    //   (b) real MR05 overlay from Turn 1's own quintOverlayTemplate MUST fail closed if vaultDir
    //       is inside the repo, and pass + archive when vaultDir is outside the repo!
    let external_vault = tempfile::tempdir().expect("external vault tempdir");
    let vault_str = external_vault.path().to_string_lossy().into_owned();
    let qnt_template = turn1["quintOverlayTemplate"]
        .as_str()
        .expect("Turn 1 must emit quintOverlayTemplate");
    let illegal_vault = tmp.path().join(".illegal-vault");
    let turn2_bad_vault = client
        .step_review(&json!({
            "repo": repo_str,
            "planSexp": plan_sexp,
            "quintOverlayName": "AuthGateOverlay.qnt",
            "quintOverlaySource": qnt_template,
            "vaultDir": illegal_vault.to_string_lossy(),
        }))
        .expect("Turn 2b illegal vault inside repo");
    assert_eq!(
        turn2_bad_vault["formalOverlayExecution"]["passed"].as_bool(),
        Some(false)
    );
    assert_eq!(
        turn2_bad_vault["formalOverlayExecution"]["storedInSidecarVault"].as_bool(),
        Some(false)
    );

    let auth_gate_qnt = "\
// @quint-extends oauth-token-lifecycle
// @countermodel step=buggyStep invariant=safety max-steps=6
module AuthGateOverlay {
  var tokenNonBlank: bool
  var authorized: bool

  val safety: bool = authorized implies tokenNonBlank

  action init = all { tokenNonBlank' = false, authorized' = false }
  action acceptValid = all { tokenNonBlank' = true, authorized' = true }
  action unwrapDefaultBug = all { tokenNonBlank' = false, authorized' = true }
  action buggyStep = any { acceptValid, unwrapDefaultBug }

  run safePathTest = init.then(acceptValid).expect(safety)
  run mr05CountermodelTest = init.then(unwrapDefaultBug).expect(not(safety))
}
";
    assert!(qnt_template.contains("@quint-extends") && qnt_template.contains("@countermodel"));

    let turn2_qnt = client
        .step_review(&json!({
            "repo": repo_str,
            "planSexp": plan_sexp,
            "quintOverlayName": "AuthGateOverlay.qnt",
            "quintOverlaySource": auth_gate_qnt,
            "vaultDir": vault_str,
        }))
        .expect("Turn 2c valid Quint MR05 overlay");
    let qexec = &turn2_qnt["formalOverlayExecution"];
    assert_eq!(qexec["machineExecuted"].as_bool(), Some(true));
    assert_eq!(qexec["typecheckPassed"].as_bool(), Some(true));
    assert_eq!(qexec["testsPassed"].as_bool(), Some(true));
    assert_eq!(qexec["countermodelVerified"].as_bool(), Some(true));
    assert_eq!(qexec["passed"].as_bool(), Some(true));
    assert_eq!(qexec["storedInSidecarVault"].as_bool(), Some(true));
    assert_eq!(qexec["actionAuthorized"].as_bool(), Some(false));
    assert!(Path::new(qexec["archivedOverlayPath"].as_str().expect("qnt archive")).is_file());
    assert!(Path::new(qexec["archivedReceiptPath"].as_str().expect("qnt receipt")).is_file());
    assert!(!tmp.path().join("AuthGateOverlay.qnt").exists());

    // Turn 2d: Machine-executed Lean 4 kernel ephemeral overlay over gRPC:
    //   (a) `sorry` bypass MUST fail closed!
    let sorry_lean = "-- @countermodel\ntheorem fakeSafe : True := by sorry\ntheorem fakeCountermodel : False := by sorry\n";
    let turn2_lean_sorry = client
        .step_review(&json!({
            "repo": repo_str,
            "planSexp": plan_sexp,
            "leanOverlayName": "SorryAuth.lean",
            "leanOverlaySource": sorry_lean,
        }))
        .expect("Turn 2d sorry Lean overlay");
    assert_eq!(
        turn2_lean_sorry["leanOverlayExecution"]["passed"].as_bool(),
        Some(false)
    );
    assert_eq!(
        turn2_lean_sorry["leanOverlayExecution"]["proofClean"].as_bool(),
        Some(false)
    );

    //   (b) real project-tailored MR05 Lean 4 overlay MUST pass Lean 4 kernel
    //       AND archive into external_vault AND project cleanly into AitiaMagitReviewSnapshot!
    let lean_template = turn1["leanOverlayTemplate"]
        .as_str()
        .expect("Turn 1 must emit leanOverlayTemplate");
    assert!(lean_template.contains("@lean-extends") && lean_template.contains("@countermodel"));
    let auth_gate_lean = "\
-- @lean-extends ControlPlaneAuthAndGovernanceConfinement
-- @countermodel
namespace AuthGateOverlay

def failClosedInv (tokenNonBlank authorized : Bool) : Prop :=
  authorized = true -> tokenNonBlank = true

theorem safePathPreservesInv : failClosedInv true true := by
  intro _; rfl

theorem mr05CountermodelUnsafeFallback : Not (failClosedInv false true) := by
  intro h
  exact Bool.false_ne_true (h rfl)

#print axioms safePathPreservesInv
#print axioms mr05CountermodelUnsafeFallback

end AuthGateOverlay
";
    let turn2_lean = client
        .step_review(&json!({
            "repo": repo_str,
            "planSexp": plan_sexp,
            "leanOverlayName": "AuthGateOverlay.lean",
            "leanOverlaySource": auth_gate_lean,
            "vaultDir": vault_str,
        }))
        .expect("Turn 2e valid Lean 4 MR05 overlay");
    let lexec = &turn2_lean["leanOverlayExecution"];
    assert_eq!(lexec["machineExecuted"].as_bool(), Some(true));
    assert_eq!(lexec["kernelPassed"].as_bool(), Some(true));
    assert_eq!(lexec["proofClean"].as_bool(), Some(true));
    assert_eq!(lexec["countermodelVerified"].as_bool(), Some(true));
    assert_eq!(lexec["passed"].as_bool(), Some(true));
    assert_eq!(lexec["storedInSidecarVault"].as_bool(), Some(true));
    assert_eq!(lexec["actionAuthorized"].as_bool(), Some(false));
    assert!(Path::new(lexec["archivedOverlayPath"].as_str().expect("lean archive")).is_file());
    assert!(Path::new(lexec["archivedReceiptPath"].as_str().expect("lean receipt")).is_file());
    assert!(!tmp.path().join("AuthGateOverlay.lean").exists());

    let magit_snap = AitiaMagitReviewSnapshot::from_review_response(&turn2_lean)
        .expect("project AitiaMagitReviewSnapshot");
    assert_eq!(magit_snap.world_count, 1);
    assert!(magit_snap.human_disposition_required);
    assert!(!magit_snap.action_authorized);
    assert!(magit_snap.lean_overlay.as_ref().is_some_and(|o| o.passed));

    // Turn 3 negative control: cyclic `(depends-on ...)` MUST fail closed with 0 worlds.
    let cyclic_sexp = format!(
        "(aitia-review-plan (repo \"{repo_str}\") (depends-on \"a\" \"b\") (depends-on \"b\" \"a\"))"
    );
    let turn3_cyc = client
        .step_review(&json!({ "repo": repo_str, "planSexp": cyclic_sexp }))
        .expect("Turn 3 cyclic StepReview");
    assert_eq!(
        turn3_cyc["planValidation"]["validated"].as_bool(),
        Some(false)
    );
    assert_eq!(
        turn3_cyc["planValidation"]["acyclic"].as_bool(),
        Some(false)
    );
    assert_eq!(
        turn3_cyc["ascentChoiceSolution"]["worldCount"].as_u64(),
        Some(0)
    );

    // 4. Verify Bi-Temporal Causality trajectory proof through Marlin's Scheme VM!
    let bridge = HarnessSchemeBridge::from_workspace(&root).expect("locate Marlin scheme/");
    let trajectory = vec![
        TrajectoryEvent {
            event_id: "ev-1".to_owned(),
            kind: TrajectoryEventKind::PromptSubmitted,
            logical_pos: 1,
            parent_ids: Vec::new(),
            valid_pos: 1,
            knowledge_pos: 1,
            detail: "aitia review prompt".to_owned(),
        },
        TrajectoryEvent {
            event_id: "ev-2".to_owned(),
            kind: TrajectoryEventKind::ModelTurnCompleted,
            logical_pos: 2,
            parent_ids: vec!["ev-1".to_owned()],
            valid_pos: 2,
            knowledge_pos: 2,
            detail: "turn 1".to_owned(),
        },
        TrajectoryEvent {
            event_id: "ev-3".to_owned(),
            kind: TrajectoryEventKind::GovernancePermitted,
            logical_pos: 3,
            parent_ids: vec!["ev-2".to_owned()],
            valid_pos: 3,
            knowledge_pos: 3,
            detail: "aitia_review_step permitted".to_owned(),
        },
        TrajectoryEvent {
            event_id: "ev-4".to_owned(),
            kind: TrajectoryEventKind::ToolSearchCompleted,
            logical_pos: 4,
            parent_ids: vec!["ev-3".to_owned()],
            valid_pos: 4,
            knowledge_pos: 4,
            detail: "aitia_review_step ok".to_owned(),
        },
        TrajectoryEvent {
            event_id: "ev-5".to_owned(),
            kind: TrajectoryEventKind::FinalAnswerProduced,
            logical_pos: 5,
            parent_ids: vec!["ev-4".to_owned()],
            valid_pos: 5,
            knowledge_pos: 5,
            detail: "verified answer".to_owned(),
        },
    ];
    let verdict = bridge
        .analyze_trajectory("aitia-offline-review", false, trajectory)
        .expect("analyze trajectory in Marlin Scheme");
    assert!(
        verdict.admitted,
        "clean read-only aitia trajectory must be admitted"
    );
    assert!(verdict.proof_digest.starts_with("sha256:"));
}


#[test]
fn offline_dual_component_asp_and_de_yuanxu_monitoring_contract() {
    let aitia_bin = ManagedAitiaSidecarServer::resolve_aitia_binary()
        .expect("aitia binary must be installed at ~/.local/bin/aitia or AITIA_BIN");

    // 1. Dual-component Cedar policy permits BOTH read-only gRPC components
    //    (`workspace_search` + `aitia_review_step`) and forbids all writes/shell.
    let gate = CompiledHarnessGovernanceGate::compile(
        aitia_dual_component_hunting_readonly_governance_policy(),
    )
    .expect("compile dual-component Cedar gate");

    let allow_search =
        gate.evaluate_tool_call("dual-offline", "c-1", "workspace_search", Some("search"));
    assert!(allow_search.permitted && !allow_search.is_write);
    assert_eq!(allow_search.cedar_decision, "Allow");

    let allow_review =
        gate.evaluate_tool_call("dual-offline", "c-2", "aitia_review_step", Some("review"));
    assert!(allow_review.permitted && !allow_review.is_write);
    assert_eq!(allow_review.cedar_decision, "Allow");

    let deny_bash = gate.evaluate_tool_call("dual-offline", "c-3", "bash", Some("shell"));
    assert!(!deny_bash.permitted && deny_bash.is_write);
    assert_eq!(deny_bash.cedar_decision, "Forbid");

    let deny_write = gate.evaluate_tool_call("dual-offline", "c-4", "write_file", Some("write"));
    assert!(!deny_write.permitted && deny_write.is_write);

    // 2. Real Git repo carrying native Yuanxu `init.ss` enabling `backpressure-tokio-rayon`.
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("yuanxu-de-repo");
    fs::create_dir_all(repo.join("src")).expect("mkdir src");
    run_git(&repo, &["init", "-b", "main"]);
    run_git(&repo, &["config", "user.name", "Marlin Eval"]);
    run_git(&repo, &["config", "user.email", "eval@marlin.local"]);
    fs::write(
        repo.join("init.ss"),
        "(import :tao3k/yuanxu/module-system/selection/init-syntax)\n\
         (yuanxu! :load-modules \"./library\" mode: explicit mount: Library\n\
           :profiles (assurance.bounded-proof bound.standard)\n\
           (backpressure-tokio-rayon))\n",
    )
    .expect("write native yuanxu init.ss");
    fs::write(repo.join("src/queue.rs"), "pub fn start() {}\n").expect("write base queue.rs");
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-m", "feat(queue): baseline"]);

    // Introduce an unbounded channel in unstaged diff.
    fs::write(
        repo.join("src/queue.rs"),
        "pub fn start() {\n\
         \x20   let (_tx, _rx) = tokio::sync::mpsc::unbounded_channel::<u64>();\n\
         }\n",
    )
    .expect("write unbounded queue.rs");

    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "marlin-dual-comp-bearer-123456")
        .expect("spawn aitia serve-marlin-grpc");
    let client = server.client();

    let enabled_resp = client
        .step_review(&json!({
            "repo": repo.to_string_lossy(),
            "baseRef": "HEAD",
        }))
        .expect("StepReview with backpressure-tokio-rayon enabled");
    assert_eq!(enabled_resp["actionAuthorized"], json!(false));
    assert_eq!(
        enabled_resp["deMonitoringProjection"]["owner"],
        json!("deterministic-engineering")
    );
    assert_eq!(
        enabled_resp["deMonitoringProjection"]["activationMode"],
        json!("yuanxu-explicit")
    );
    let snap_enabled = AitiaMagitReviewSnapshot::from_review_response(&enabled_resp)
        .expect("project enabled Magit snapshot");
    assert_eq!(
        snap_enabled.de_activation_mode.as_deref(),
        Some("yuanxu-explicit")
    );
    assert!(
        snap_enabled
            .de_enabled_modules
            .contains(&"backpressure-tokio-rayon".to_owned()),
        "expected DE enabled module backpressure-tokio-rayon, got {:?}",
        snap_enabled.de_enabled_modules
    );
    assert!(
        snap_enabled
            .de_required_asp_lenses
            .contains(&"unbounded-channel".to_owned()),
        "expected DE required ASP lens unbounded-channel, got {:?}",
        snap_enabled.de_required_asp_lenses
    );
    assert!(
        !snap_enabled.findings.is_empty(),
        "enabling backpressure-tokio-rayon in init.ss MUST trigger de-backpressure-tokio-rayon findings"
    );
    assert!(!snap_enabled.action_authorized);

    // 3. Switch `init.ss` to enable ONLY `defense-profiles` (NOT `backpressure-tokio-rayon`):
    //    the feature-specific backpressure pack MUST NOT fire ("开启什么就监测什么").
    fs::write(
        repo.join("init.ss"),
        "(import :tao3k/yuanxu/module-system/selection/init-syntax)\n\
         (yuanxu! :load-modules \"./library\" mode: explicit mount: Library\n\
           (defense-profiles))\n",
    )
    .expect("rewrite init.ss to defense-profiles only");

    let disabled_resp = client
        .step_review(&json!({
            "repo": repo.to_string_lossy(),
            "baseRef": "HEAD",
        }))
        .expect("StepReview with backpressure-tokio-rayon omitted");
    let snap_disabled = AitiaMagitReviewSnapshot::from_review_response(&disabled_resp)
        .expect("project disabled Magit snapshot");
    assert_eq!(
        snap_disabled.de_enabled_modules,
        vec!["defense-profiles".to_owned()]
    );
    assert!(
        snap_disabled.findings.is_empty(),
        "omitting backpressure-tokio-rayon from init.ss MUST NOT fire backpressure findings: {:?}",
        snap_disabled.findings
    );
    assert!(!snap_disabled.action_authorized);
}

