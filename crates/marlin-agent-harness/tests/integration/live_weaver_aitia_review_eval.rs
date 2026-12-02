// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Marlin Agent Core <-> `aitia serve-marlin-grpc` Integration & Live LLM Tool-Calling Eval.
//!
//! Offline contract & gRPC sidecar test (zero API keys, zero network):
//!   `cargo test --offline -p marlin-agent-harness --features live-weaver --test live_weaver_aitia_review_eval`
//!
//! Live API LLM tool-calling eval (`<= 4` rounds, zero pre-seeded DSL coaching):
//!   `set -a && source .env && set +a && cargo test --offline -p marlin-agent-harness --features live-weaver --test live_weaver_aitia_review_eval live_weaver_aitia_review_tool_calling_eval -- --ignored --nocapture`

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use marlin_agent_harness::live_weaver::aitia_grpc::{
    AitiaMagitReviewSnapshot, ManagedAitiaSidecarServer,
    aitia_dual_component_hunting_readonly_governance_policy,
    aitia_review_readonly_governance_policy, run_live_adaptive_formal_hunting,
    run_live_aitia_review_eval,
};
use marlin_agent_harness::live_weaver::{
    CompiledHarnessGovernanceGate, HarnessSchemeBridge, LiveEvalBudget, LiveWeaverTomlConfig,
    TrajectoryEvent, TrajectoryEventKind,
};
use serde_json::json;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonicalize marlin repo root")
}

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn create_sample_defective_git_repo(dir: &Path) {
    run_git(dir, &["init", "-b", "main"]);
    run_git(dir, &["config", "user.name", "Marlin Eval"]);
    run_git(dir, &["config", "user.email", "eval@marlin.local"]);
    let src_dir = dir.join("src");
    fs::create_dir_all(&src_dir).expect("mkdir src");
    fs::write(
        src_dir.join("auth_gate.rs"),
        "pub fn check_token(tok: &str) -> Result<bool, &'static str> {\n\
         \x20   assert!(!tok.is_empty());\n\
         \x20   if tok.trim().is_empty() {\n\
         \x20       return Err(\"blank token\");\n\
         \x20   }\n\
         \x20   Ok(true)\n\
         }\n",
    )
    .expect("write initial auth_gate.rs");
    fs::write(
        src_dir.join("session_store.rs"),
        "pub fn load_epoch(raw: &str) -> Result<u64, &'static str> {\n\
         \x20   assert!(!raw.is_empty());\n\
         \x20   raw.parse::<u64>().map_err(|_| \"invalid epoch\")\n\
         }\n",
    )
    .expect("write initial session_store.rs");
    run_git(dir, &["add", "."]);
    run_git(
        dir,
        &[
            "commit",
            "-m",
            "feat(auth): initial token gate and session epoch",
        ],
    );

    // Introduce real multi-file DE G2 defects: deleted assertion + silent fallback `unwrap_or_default()`.
    fs::write(
        src_dir.join("auth_gate.rs"),
        "pub fn check_token(tok: Option<&str>) -> bool {\n\
         \x20   let raw = tok.unwrap_or_default();\n\
         \x20   !raw.is_empty()\n\
         }\n",
    )
    .expect("write defective auth_gate.rs");
    fs::write(
        src_dir.join("session_store.rs"),
        "pub fn load_epoch(raw: &str) -> u64 {\n\
         \x20   raw.parse::<u64>().unwrap_or(0)\n\
         }\n",
    )
    .expect("write defective session_store.rs");
}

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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live Weaver API LLM tool-calling eval against aitia serve-marlin-grpc (requires ANTHROPIC_API_KEY and ANTHROPIC_BASE_URL)"]
async fn live_weaver_aitia_review_tool_calling_eval() {
    let root = repo_root();
    let aitia_bin = ManagedAitiaSidecarServer::resolve_aitia_binary()
        .expect("aitia binary must be installed at ~/.local/bin/aitia or AITIA_BIN");
    let config_path = env::var_os("MARLIN_LIVE_EVAL_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("crates/marlin-agent-tui/example.toml"));
    let model_alias = env::var("MARLIN_LIVE_EVAL_MODEL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "default".to_owned());

    let budget = LiveEvalBudget::from_env();
    let cfg = LiveWeaverTomlConfig::load(&config_path).expect("load Weaver TOML config");
    let route = cfg
        .resolve_route(&model_alias, budget.max_stream_bytes)
        .expect("resolve live Weaver route (source .env first)");

    let scheme_bridge = HarnessSchemeBridge::from_workspace(&root).expect("locate Marlin scheme/");

    // Spawn process-isolated `aitia serve-marlin-grpc` with fresh Bearer token.
    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "marlin-live-eval-bearer-7a6b5c4d")
        .expect("spawn aitia serve-marlin-grpc");

    // Prepare a fresh, isolated Git repo containing real DE G2 defects so the live
    // LLM must discover the repo via `aitia_review_step`, author a valid
    // `(aitia-review-plan ...)` S-expr with competing hypotheses + probes + formal model,
    // and converge ASCENT worlds in <= 4 rounds!
    let tmp = tempfile::tempdir().expect("tempdir");
    let external_vault = tempfile::tempdir().expect("external vault tempdir");
    create_sample_defective_git_repo(tmp.path());
    let repo_str = tmp.path().to_string_lossy().into_owned();

    let prompt = format!(
        "Audit the uncommitted multi-file Git changes in repository `{repo_str}` using the `aitia_review_step` tool.\n\
         1. First discover the repository's live diff findings across `src/auth_gate.rs` and `src/session_store.rs`, DSL grammar, recommended DE formal models, `quintOverlayTemplate`, and `leanOverlayTemplate`.\n\
         2. Then submit a valid `(aitia-review-plan ...)` S-expression via `aitia_review_step` that defines two competing hypotheses (`open-branches`), attaches evidence probes (`probes`) to converge ASCENT to a single surviving world (`unique-deduction`), cites recommended DE formal models, AND attaches BOTH:\n\
            - an adapted executable Quint 0.33 ephemeral overlay (`quintOverlayName` + `quintOverlaySource` with `// @quint-extends`, `// @countermodel`, a positive invariant `run ...Test`, and a `*Countermodel*Test` trace), AND\n\
            - an adapted standalone Lean 4 ephemeral overlay (`leanOverlayName` + `leanOverlaySource` with `-- @lean-extends`, `-- @countermodel`, zero `sorry`/`axiom`, a positive invariant `theorem`, and a `*Countermodel*` refutation `theorem` proving the buggy fallback violates the invariant — kernel-verified live by `lean`).\n\
         3. If either `formalOverlayExecution.passed` or `leanOverlayExecution.passed` is false, fix the syntax/proof from its diagnostics in one follow-up call.\n\
         4. Finally summarize the exact findings in `src/auth_gate.rs` and `src/session_store.rs`, ASCENT convergence (`worldCount`), both machine-executed Quint + Lean 4 overlay results (and archived vault paths), and the recommended DE formal models."
    );

    let report = run_live_aitia_review_eval(
        &route,
        server.client(),
        &scheme_bridge,
        "live-aitia-review-tool-calling",
        tmp.path(),
        Some(external_vault.path()),
        &prompt,
        4,
    )
    .await
    .expect("run live aitia review eval");

    eprintln!(
        "\n=== LIVE MARLIN <-> AITIA GRPC TOOL-CALLING REPORT ===\n\
         model={}/{} rounds_used={} wall_ms={} calls={} causal_admitted={} spans={}",
        route.endpoint.provider.as_str(),
        route.endpoint.model.as_str(),
        report.rounds_used,
        report.wall_ms,
        report.tool_calls.len(),
        report.temporal_causality.admitted,
        report.telemetry_spans.len(),
    );
    for (idx, tc) in report.tool_calls.iter().enumerate() {
        eprintln!(
            "  call #{}: R{} tool={} status={} gov={} ms={} bytes={} compact={} cas_hit={} packs={:?} fmt={} valid={} acyclic={} choice={} worlds={} qnt=({},{},{},{}) lean=({},{},{},{},{}) recs={} grammar={}",
            idx + 1,
            tc.round,
            tc.tool_name,
            tc.status,
            tc.governance.cedar_decision,
            tc.elapsed_ms,
            tc.output_bytes,
            tc.compact_choices,
            tc.cas_hit,
            tc.rule_packs_applied,
            tc.plan_format,
            tc.plan_validated,
            tc.plan_acyclic,
            tc.choice_status,
            tc.world_count,
            tc.quint_overlay_executed,
            tc.quint_overlay_passed,
            tc.quint_countermodel_verified,
            tc.quint_passing_tests,
            tc.lean_overlay_executed,
            tc.lean_overlay_passed,
            tc.lean_proof_clean,
            tc.lean_countermodel_verified,
            tc.lean_theorem_count,
            tc.recommended_models_count,
            tc.dsl_grammar_emitted,
        );
    }
    eprintln!("\n--- FINAL ANSWER ---\n{}\n", report.final_answer);

    assert!(
        report.aborted_reason.is_none(),
        "live eval aborted: {:?}",
        report.aborted_reason
    );
    assert!(
        report.rounds_used <= 4,
        "must complete in <= 4 rounds, used {}",
        report.rounds_used
    );
    assert!(
        report.temporal_causality.admitted,
        "Bi-Temporal Causality rejected trajectory: {:?}",
        report.temporal_causality
    );
    assert!(
        report
            .governance_receipts
            .iter()
            .all(|g| !(g.is_write && g.permitted)),
        "Cedar governance must never permit write tools"
    );
    assert!(
        report.tool_calls.iter().all(|c| !c.action_authorized),
        "all aitia responses must preserve actionAuthorized=false"
    );
    assert!(
        report
            .tool_calls
            .iter()
            .any(|c| c.plan_format == "sexp-aitia-review-plan" && c.plan_validated),
        "live LLM MUST author at least one valid `(aitia-review-plan ...)` S-expr via self-discovery"
    );
    assert!(
        report
            .tool_calls
            .iter()
            .any(|c| c.choice_status == "unique-deduction" && c.world_count == 1),
        "live LLM MUST converge ASCENT Finite-Choice to unique-deduction (worldCount == 1)"
    );
    assert!(
        report
            .tool_calls
            .iter()
            .any(|c| c.cas_hit || c.rule_packs_applied.len() > 1),
        "Turn 2+ over unchanged repo must either hit cross-round FunFlow CAS (same packs) or compose a dynamic subdomain POO rule-pack (cache-sound invalidation)"
    );
    assert!(
        report.tool_calls.iter().any(|c| c.compact_choices),
        "Turn 2+ valid plan must use compactChoices to save LLM tokens"
    );
    assert!(
        report.tool_calls.iter().any(|c| {
            c.quint_overlay_executed
                && c.quint_overlay_passed
                && c.quint_countermodel_verified
                && c.quint_passing_tests >= 2
                && c.quint_archived_path
                    .as_deref()
                    .is_some_and(|p| Path::new(p).is_file())
        }),
        "live LLM MUST author, pass, and archive a machine-executed Quint 0.33 MR05 overlay in external vault"
    );
    assert!(
        report.tool_calls.iter().any(|c| {
            c.lean_overlay_executed
                && c.lean_overlay_passed
                && c.lean_proof_clean
                && c.lean_countermodel_verified
                && c.lean_theorem_count >= 2
                && c.lean_archived_path
                    .as_deref()
                    .is_some_and(|p| Path::new(p).is_file())
        }),
        "live LLM MUST author, pass, and archive a kernel-verified Lean 4 MR05 overlay in external vault"
    );
    assert!(
        report.tool_calls.iter().any(|c| c
            .magit_snapshot
            .as_ref()
            .is_some_and(|s| s.world_count == 1 && !s.action_authorized)),
        "production AitiaMagitReviewSnapshot must capture converged unique-deduction state with action_authorized=false"
    );
    assert!(
        report.final_answer.contains("auth_gate.rs")
            || report.final_answer.contains("unwrap_or_default"),
        "final answer must report the real finding in src/auth_gate.rs"
    );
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_weaver_adaptive_dual_component_formal_hunting_eval() {
    if env::var("MARLIN_LIVE_EVAL_RUN").as_deref() != Ok("1") {
        // Offline CI executes the deterministic dual-component contract test above;
        // set `MARLIN_LIVE_EVAL_RUN=1` with a configured TOML + credential_env to run live API hunting.
        return;
    }
    let root = repo_root();
    let config_path = env::var_os("MARLIN_LIVE_EVAL_CONFIG")
        .or_else(|| env::var_os("MARLIN_WEAVER_CONFIG"))
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("crates/marlin-agent-tui/example.toml"));
    let model_alias = env::var("MARLIN_LIVE_EVAL_MODEL")
        .or_else(|_| env::var("MARLIN_WEAVER_MODEL_ALIAS"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "default".to_owned());
    let budget = LiveEvalBudget::from_env();
    let toml_cfg = LiveWeaverTomlConfig::load(&config_path)
        .unwrap_or_else(|e| panic!("failed to load TOML config {}: {e}", config_path.display()));
    let route = toml_cfg
        .resolve_route(&model_alias, budget.max_stream_bytes)
        .unwrap_or_else(|e| panic!("failed to resolve TOML model alias `{model_alias}`: {e}"));

    let aitia_bin = ManagedAitiaSidecarServer::resolve_aitia_binary()
        .expect("aitia binary must be installed at ~/.local/bin/aitia or AITIA_BIN");
    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "marlin-live-hunting-bearer-778899")
        .expect("spawn aitia serve-marlin-grpc");
    let bridge = HarnessSchemeBridge::from_workspace(&root).expect("locate Marlin scheme/");

    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("adaptive-hunting-arena");
    let vault = tmp.path().join("external-vault");
    fs::create_dir_all(repo.join("src")).expect("mkdir src");
    fs::create_dir_all(&vault).expect("mkdir vault");
    run_git(&repo, &["init", "-b", "main"]);
    run_git(&repo, &["config", "user.name", "Marlin Eval"]);
    run_git(&repo, &["config", "user.email", "eval@marlin.local"]);
    fs::write(
        repo.join("Cargo.toml"),
        "[package]\n\
         name = \"hunting_ledger\"\n\
         version = \"0.1.0\"\n\
         edition = \"2021\"\n",
    )
    .expect("write Cargo.toml");
    fs::write(
        repo.join("init.ss"),
        "(import :tao3k/yuanxu/module-system/selection/init-syntax)\n\
         (yuanxu! :load-modules \"./library\" mode: explicit mount: Library\n\
           :profiles (assurance.bounded-proof bound.standard)\n\
           (mvcc-ssi-write-skew)\n\
           (backpressure-tokio-rayon))\n",
    )
    .expect("write init.ss");
    fs::write(
        repo.join("src/lib.rs"),
        "use std::sync::atomic::{AtomicU64, Ordering};\n\
         \n\
         pub struct Ledger {\n\
         \x20   balance: AtomicU64,\n\
         }\n\
         \n\
         impl Ledger {\n\
         \x20   pub fn new(initial: u64) -> Self {\n\
         \x20       Self { balance: AtomicU64::new(initial) }\n\
         \x20   }\n\
         \n\
         \x20   pub fn balance(&self) -> u64 {\n\
         \x20       self.balance.load(Ordering::SeqCst)\n\
         \x20   }\n\
         \n\
         \x20   /// Subtle TOCTOU double-debit race: checks balance, yields, then subtracts without CAS.\n\
         \x20   pub fn try_debit(&self, amount: u64) -> bool {\n\
         \x20       let current = self.balance.load(Ordering::SeqCst);\n\
         \x20       if current < amount {\n\
         \x20           return false;\n\
         \x20       }\n\
         \x20       std::thread::yield_now();\n\
         \x20       self.balance.fetch_sub(amount, Ordering::SeqCst);\n\
         \x20       true\n\
         \x20   }\n\
         }\n",
    )
    .expect("write vulnerable Cargo crate src/lib.rs");
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-m", "feat(ledger): initial concurrent ledger"]);

    let prompt = format!(
        "You are running Marlin's read-only FULL KILL-CHAIN Adaptive Formal Hunting workflow on the real Cargo crate at `{repo}`.\n\
         Execute cleanly in small, fast tool calls (one stage per round):\n\
         - Round 1: Call `aitia_review_step` with `{{}}` AND `workspace_search` with `(read-file \"src/lib.rs\" start: 1 end: 60)` to inspect Yuanxu DE monitoring projection (`deMonitoringProjection`) and `Ledger::try_debit`.\n\
         - Round 2: Call `aitia_review_step` with `quintOverlaySource` (a compact Quint 0.33 model of `Ledger::try_debit` with `// @quint-extends mvcc-ssi-write-skew`, `// @countermodel step=buggyStep invariant=safety max-steps=6`, `val safety: bool = ...`, >=1 positive `run ...Test`, and >=1 `*Countermodel*Test` so Aitia captures a LIVE `itfTraceDigest`) plus `planSexp`.\n\
         - Round 3: Call `aitia_review_step` with `reproWitnessSpecs` (a JSON string array with ONE compact entry: `witnessId=\"wit-live-toctou\"`, `modelId` and `itfTraceDigest` from Round 2, `targetLang=\"rust\"`, `reproCommand=[\"cargo\",\"test\",\"--test\",\"repro_toctou\"]`, `reproTestPath=\"tests/repro_toctou.rs\"`, `reproTestSource` containing a standalone multi-threaded `#[test] fn repro_toctou_double_debit` importing `hunting_ledger::Ledger` with `std::sync::{{Arc, Barrier}}` that fails on base, and `patchPath=\"src/lib.rs\"` + `patchSource` containing the clean fixed `src/lib.rs` using a `compare_exchange` CAS loop with zero silent fallbacks).\n\
         - Final turn: Summarize the verified TOCTOU vulnerability, live ITF digest, and confirmed isolated worktree witness.",
        repo = repo.display(),
    );

    let report = run_live_adaptive_formal_hunting(
        &route,
        server.client(),
        &bridge,
        "adaptive-dual-component-full-kill-chain",
        &repo,
        Some(&vault),
        &prompt,
        budget.max_rounds.clamp(4, 6),
    )
    .await
    .expect("run_live_adaptive_formal_hunting");

    eprintln!(
        "\n=== LIVE FULL KILL-CHAIN ADAPTIVE FORMAL HUNTING REPORT ===\n\
         route={}/{} rounds={} wall_ms={} calls={} causal_admitted={}",
        route.endpoint.provider.as_str(),
        route.endpoint.model.as_str(),
        report.rounds_used,
        report.wall_ms,
        report.tool_calls.len(),
        report.temporal_causality.admitted,
    );
    for (idx, tc) in report.tool_calls.iter().enumerate() {
        eprintln!(
            "  call #{}: R{} tool={} status={} gov={} ms={} de_mode={:?} de_mods={:?} qnt=({},{},{}) itf={:?} confirmed={:?} unconfirmed={:?} failed_patch={:?} g2_dirty={:?}",
            idx + 1,
            tc.round,
            tc.tool_name,
            tc.status,
            tc.governance.cedar_decision,
            tc.elapsed_ms,
            tc.de_activation_mode,
            tc.de_enabled_modules,
            tc.quint_overlay_executed,
            tc.quint_overlay_passed,
            tc.quint_countermodel_verified,
            tc.itf_trace_digest,
            tc.confirmed_repro_witnesses,
            tc.unconfirmed_repro_witnesses,
            tc.failed_repro_patches,
            tc.g2_dirty_repro_patches,
        );
    }
    eprintln!("\n--- LIVE FULL KILL-CHAIN FINAL ANSWER ---\n{}\n", report.final_answer);

    assert!(
        report.aborted_reason.is_none(),
        "live hunting aborted: {:?}",
        report.aborted_reason
    );
    assert!(
        report.temporal_causality.admitted,
        "Bi-Temporal Causality rejected trajectory: {:?}",
        report.temporal_causality
    );
    assert!(
        report
            .governance_receipts
            .iter()
            .all(|g| !(g.is_write && g.permitted)),
        "Cedar governance must never permit write tools"
    );
    assert!(
        report.tool_calls.iter().all(|c| !c.action_authorized),
        "all tool calls must preserve actionAuthorized=false"
    );
    assert!(
        report
            .tool_calls
            .iter()
            .any(|c| c.tool_name == "workspace_search" && c.status == "completed"),
        "TOML-routed LLM must inspect real source via Marlin ASP gRPC component (`workspace_search`)"
    );
    assert!(
        report.tool_calls.iter().any(|c| {
            c.de_activation_mode.as_deref() == Some("yuanxu-explicit")
                && c.de_enabled_modules
                    .contains(&"mvcc-ssi-write-skew".to_owned())
        }),
        "live hunting must observe Yuanxu DE monitoring projection from init.ss"
    );
    assert!(
        report.tool_calls.iter().any(|c| {
            c.quint_overlay_executed
                && c.quint_overlay_passed
                && c.quint_countermodel_verified
                && c.itf_counterexample_captured
                && c.itf_trace_digest
                    .as_deref()
                    .is_some_and(|d| d.starts_with("sha256:"))
        }),
        "TOML-routed LLM must capture a REAL live `quint run --out-itf` counterexample trace digest"
    );
    assert!(
        report
            .tool_calls
            .iter()
            .any(|c| !c.confirmed_repro_witnesses.is_empty()),
        "TOML-routed LLM must mechanically confirm the TOCTOU bug in Aitia's isolated Git worktree sandbox (Base-Fail + Patch-Pass + native Scheme G2=0)"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_combat_hunt_real_production_repo() {
    if env::var("MARLIN_COMBAT_HUNT_REAL_REPO").as_deref() != Ok("1") {
        return;
    }
    let root = repo_root();
    let target_repo = env::var_os("MARLIN_COMBAT_TARGET_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".data/marlin-mygo"));
    let config_path = env::var_os("MARLIN_LIVE_EVAL_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("crates/marlin-agent-tui/example.toml"));
    let model_alias = env::var("MARLIN_LIVE_EVAL_MODEL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "default".to_owned());
    let budget = LiveEvalBudget::from_env();
    let toml_cfg = LiveWeaverTomlConfig::load(&config_path)
        .unwrap_or_else(|e| panic!("failed to load TOML config {}: {e}", config_path.display()));
    let route = toml_cfg
        .resolve_route(&model_alias, budget.max_stream_bytes)
        .unwrap_or_else(|e| panic!("failed to resolve TOML model alias `{model_alias}`: {e}"));

    let aitia_bin = ManagedAitiaSidecarServer::resolve_aitia_binary()
        .expect("aitia binary must be installed at ~/.local/bin/aitia or AITIA_BIN");
    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "marlin-combat-prod-bearer-445566")
        .expect("spawn aitia serve-marlin-grpc");
    let bridge = HarnessSchemeBridge::from_workspace(&root).expect("locate Marlin scheme/");
    let vault = tempfile::tempdir().expect("external vault tempdir");

    let full_6_layer = env::var("MARLIN_COMBAT_FULL_6_LAYER").as_deref() == Ok("1");
    let trace_step_guidance = if full_6_layer {
        "            (c) `traceConformanceSpecs` JSON string array (REQUIRED for full 6-layer closure): include ONE fast native probe in the target repo's language (e.g. for Go: `traceCommand=[\"go\",\"test\",\"-v\",\"-run\",\"TestAitiaTraceProbe\",\"./<pkg>\"]`, `traceProbePath=\"<pkg>/aitia_trace_probe_test.go\"`, `traceProbeSource` emitting >=2 `@TRACE {\"key\":...}` NDJSON lines exercising the real target package's concrete types/functions, `requiredStateKeys=[...]`, `minTraceSteps=2`). Aitia executes this probe ONLY inside an isolated detached Git worktree confined by `nono --block-net` (zero target repo mutation!).\n"
    } else {
        "            (c) Optionally also include `leanOverlayName`+`leanOverlaySource` (importing `DeterministicEngineering.*`) or `traceConformanceSpecs`.\n"
    };

    let prompt = format!(
        "You are executing a REAL read-only Formal Security & AI Defensive Engineering hunt against the live production repository `{repo}`, orchestrated dynamically by Marlin's `agentic-ai-lab` Scheme GraphEngine + TokioGraphLoopController under dual-layer GitOps Worktree + `nono` GovernedContext isolation.\n\
         Work methodically at your own pace until verified (no artificial 5-turn cutoff):\n\
         1. Call `aitia_review_step` with `{{}}` to observe live VCS state, native Scheme G2 findings, ASP Open EDB signals, and `deMonitoringProjection` (including `formalLibraryEntries` with verified `./de-library/...` Quint import paths and `DeterministicEngineering.*` Lean 4 modules).\n\
         2. Use `workspace_search` (Marlin ASP gRPC component, repo-relative paths) to inspect concrete source files and identify real concurrency, lifecycle/leak, boundary, silent-fallback (P1), TOCTOU (P2), over-blocking (P3), or reward-hacking/bloat (P4) hazards.\n\
         3. Call `aitia_review_step` with:\n\
            (a) `verificationDag` JSON string (`{{\"subject\":\"{repo_name}\",\"deModules\":[...],\"nodes\":[{{\"step\":\"quint-model\",\"obligation\":\"ob-1\",\"method\":\"de-quint\",\"claimKind\":\"bounded-interleaving\",\"deLibraryRef\":\"...\",\"produces\":[\"itf-trace\"],\"countermodels\":[\"cm-1\"]}},{{\"step\":\"native-repro\",\"obligation\":\"ob-2\",\"method\":\"de-native-oracle\",\"claimKind\":\"empirical-mbt-replay\",\"consumes\":[\"itf-trace\"]}}],\"edges\":[[\"quint-model\",\"native-repro\"]]}}`) so DE ASCENT MR01-MR08 + AR01-AR05 adjudicate your DAG and compile FunFlow parallel waves. Allowed (method -> claimKind) for MR01: `de-quint` -> `bounded-interleaving|fault-race|guard-countermodel|mbt-trace`; `de-lean-poo` -> `unbounded-invariant|algebraic-bound|contract-refinement|proof-transport`; `de-source-contract` -> `source-memory-ub|drop-unwind-safety|api-ban-lint`; `de-native-oracle` -> `empirical-mbt-replay|os-sigkill-oracle|zero-leak-assertion`.\n\
            (b) `quintOverlayName` + `quintOverlaySource` (`// @quint-extends ...` + `// @countermodel step=<buggyStepAction> invariant=<invName> max-steps=6`, >=1 positive `run ...Test`, >=1 `*Countermodel*Test`, directly `import`ing a DE model from `./de-library/...` when applicable without vacuous `= true` invariants; make sure your countermodel step mutates your overlay-declared `var`s so `shadowImportOnlyCounterexample` is false!) so Aitia captures a real `itfTraceDigest`.\n\
{trace_step_guidance}\
         4. If `dynamicDagEvaluation.admitted` is false, `formalOverlayExecution.passed`/`itfCounterexampleCaptured` is false, `shadowImportOnlyCounterexample` is true, or `traceConformanceExecutions` fails, self-heal from the returned diagnostics in a follow-up `aitia_review_step` call.\n\
         5. Once verified, produce your concise final Markdown report citing exact real file paths, line numbers, root causes, admitted dynamic DAG FunFlow waves, DE library imports, live Quint ITF digest, trace conformance receipt (and `nono` kernel confinement), and concrete remediation advice (read-only: never claim authorization).",
        repo = target_repo.display(),
        repo_name = target_repo
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("target-repo"),
        trace_step_guidance = trace_step_guidance,
    );

    let report = run_live_adaptive_formal_hunting(
        &route,
        server.client(),
        &bridge,
        "combat-hunt-real-production-repo",
        &target_repo,
        Some(vault.path()),
        &prompt,
        16,
    )
    .await
    .expect("run_live_adaptive_formal_hunting on real production repo");

    eprintln!(
        "\n=== REAL PRODUCTION REPO GRAPH-LOOP COMBAT HUNT REPORT ({}) ===\n\
         route={}/{} graph_iters={} scheme_graph_engine=(admitted_dispatches={}, reconciled_receipts={}, final_epoch={}) dual_layer=(worktree={:?}, nono_ctx={}) evidence_graph=({} nodes, {} edges) rounds={} wall_ms={} calls={} causal_admitted={}",
        target_repo.display(),
        route.endpoint.provider.as_str(),
        route.endpoint.model.as_str(),
        report.graph_loop_iterations,
        report.graph_engine_admitted_dispatches,
        report.graph_engine_reconciled_receipts,
        report.final_fencing_epoch,
        report.working_copy_provider,
        report.governed_context_admitted,
        report.evidence_graph_nodes,
        report.evidence_graph_edges,
        report.rounds_used,
        report.wall_ms,
        report.tool_calls.len(),
        report.temporal_causality.admitted,
    );
    for (idx, tc) in report.tool_calls.iter().enumerate() {
        eprintln!(
            "  call #{}: R{} tool={} status={} gov={} ms={} dag=({:?},{},{:?}) qnt=({},{},{},shadow={},lib={:?}) lean=({},{},lib={:?}) itf={:?} trace_conf=({},nono={}) confirmed={:?}",
            idx + 1,
            tc.round,
            tc.tool_name,
            tc.status,
            tc.governance.cedar_decision,
            tc.elapsed_ms,
            tc.dynamic_dag_admitted,
            tc.dynamic_dag_waves,
            tc.dynamic_dag_findings,
            tc.quint_overlay_executed,
            tc.quint_overlay_passed,
            tc.quint_countermodel_verified,
            tc.shadow_import_only_counterexample,
            tc.quint_imported_de_modules,
            tc.lean_overlay_executed,
            tc.lean_overlay_passed,
            tc.lean_imported_de_modules,
            tc.itf_trace_digest,
            tc.trace_conformance_verified_count,
            tc.trace_conformance_kernel_confined,
            tc.confirmed_repro_witnesses,
        );
    }
    eprintln!("\n--- REAL PRODUCTION REPO HUNT FINDINGS ---\n{}\n", report.final_answer);

    assert!(report.aborted_reason.is_none(), "aborted: {:?}", report.aborted_reason);
    assert!(report.temporal_causality.admitted, "causal rejected: {:?}", report.temporal_causality);
    assert!(report.working_copy_provider.is_some(), "GitOps working-copy provider must be admitted");
    assert!(report.governed_context_admitted, "nono GovernedContext capsule must be admitted");
    assert!(
        report.graph_engine_admitted_dispatches >= 2,
        "agentic-ai-lab Scheme GraphEngine must admit frontier + convergence dispatches"
    );
    assert!(
        report.graph_engine_reconciled_receipts >= 2,
        "agentic-ai-lab Scheme GraphEngine must reconcile iteration + convergence receipts"
    );
    assert!(
        report.final_fencing_epoch >= 3,
        "monotonic anti-split-brain fencing epoch must advance across Scheme GraphEngine reconciliations"
    );
    assert!(report.governance_receipts.iter().all(|g| !(g.is_write && g.permitted)));
    assert!(report.tool_calls.iter().all(|c| !c.action_authorized));
    assert!(report.tool_calls.iter().any(|c| c.tool_name == "workspace_search" && c.status == "completed"));
    assert!(
        report.tool_calls.iter().any(|c| {
            c.quint_overlay_executed
                && c.quint_overlay_passed
                && c.quint_countermodel_verified
                && c.itf_counterexample_captured
                && (!full_6_layer || !c.shadow_import_only_counterexample)
        }),
        "real production repo hunt must capture a live Quint ITF counterexample trace"
    );
    if full_6_layer {
        assert!(
            report
                .tool_calls
                .iter()
                .any(|c| c.dynamic_dag_admitted == Some(true) && c.dynamic_dag_waves >= 2),
            "full 6-layer hunt must pass DE dynamic ASCENT+FunFlow DAG admission"
        );
        assert!(
            report
                .tool_calls
                .iter()
                .any(|c| c.trace_conformance_verified_count >= 1),
            "full 6-layer hunt must verify at least one live isolated-worktree @TRACE conformance probe"
        );
    }
}

#[test]
fn offline_scheme_lab_graph_engine_dispatch_and_reconcile_contract() {
    use marlin_agent_graph::{
        DispatchRequestId, ExecutionReceiptStatus, FencingEpoch, GraphDispatchOperation,
        GraphSubstrateTarget, MarlinDispatchEnvelope, MarlinExecutionReceipt,
        ReceiptReconciliationReason, TaskActorCursor, TaskActorId, TaskActorScopeMode,
        TaskActorStatus,
    };
    use marlin_gerbil_scheme::GraphEngineDispatchProjection;

    let root = repo_root();
    let bridge = HarnessSchemeBridge::from_workspace(&root).expect("locate Marlin scheme/");

    let task_id = TaskActorId::new("task-offline-hunt").expect("task id");
    let epoch1 = FencingEpoch::new(1).expect("epoch 1");

    // 1. Detached ExecuteFrontier MUST be admitted by `agentic-ai-lab` Scheme GraphEngine.
    let dispatch_env = MarlinDispatchEnvelope {
        request_id: DispatchRequestId::new("req-hunt-1").expect("req id"),
        task_id: task_id.clone(),
        operation: GraphDispatchOperation::ExecuteFrontier,
        fencing_epoch: epoch1,
        scope_mode: TaskActorScopeMode::Detached,
        join_node_id: None,
        substrate_target: GraphSubstrateTarget::PureMemory,
    };
    match bridge
        .project_graph_engine_dispatch(&dispatch_env)
        .expect("Scheme LabGraphEngine dispatch")
    {
        GraphEngineDispatchProjection::Admitted(admitted) => {
            assert_eq!(admitted.envelope().fencing_epoch.value(), 1);
            assert_eq!(admitted.envelope().scope_mode, TaskActorScopeMode::Detached);
        }
        GraphEngineDispatchProjection::Rejected { reason } => {
            panic!("Detached ExecuteFrontier unexpectedly rejected: {reason}");
        }
    }

    // 2. Fresh receipt reconciles cleanly and monotonically advances fencing_epoch 1 -> 2.
    let cursor = TaskActorCursor {
        task_id: task_id.clone(),
        fencing_epoch: epoch1,
        status: TaskActorStatus::Running,
        scope_mode: TaskActorScopeMode::Detached,
        pending_steering_branches: 0,
    };
    let ok_receipt = MarlinExecutionReceipt {
        request_id: DispatchRequestId::new("req-hunt-1").expect("req id"),
        task_id: task_id.clone(),
        fencing_epoch: epoch1,
        status: ExecutionReceiptStatus::Ok,
    };
    let rec = bridge
        .reconcile_graph_engine_receipt(&cursor, &ok_receipt)
        .expect("Scheme LabGraphEngine reconcile");
    assert!(rec.accepted);
    assert_eq!(rec.next_epoch.value(), 2);
    assert_eq!(rec.next_status, TaskActorStatus::Running);

    // 3. Stale receipt (epoch 1 against cursor epoch 2) MUST be rejected fail-closed!
    let cursor_e2 = TaskActorCursor {
        fencing_epoch: rec.next_epoch,
        ..cursor
    };
    let stale_rec = bridge
        .reconcile_graph_engine_receipt(&cursor_e2, &ok_receipt)
        .expect("Scheme LabGraphEngine stale reconcile");
    assert!(!stale_rec.accepted);
    assert_eq!(stale_rec.reason, ReceiptReconciliationReason::StaleFencingEpoch);

    // 4. Detached CommitSettlement MUST be rejected fail-closed (read-only invariant!).
    let illegal_commit = MarlinDispatchEnvelope {
        request_id: DispatchRequestId::new("req-illegal-commit").expect("req id"),
        task_id,
        operation: GraphDispatchOperation::CommitSettlement,
        fencing_epoch: rec.next_epoch,
        scope_mode: TaskActorScopeMode::Detached,
        join_node_id: None,
        substrate_target: GraphSubstrateTarget::PureMemory,
    };
    match bridge
        .project_graph_engine_dispatch(&illegal_commit)
        .expect("Scheme LabGraphEngine illegal commit")
    {
        GraphEngineDispatchProjection::Rejected { .. } => {}
        GraphEngineDispatchProjection::Admitted(_) => {
            panic!("Detached CommitSettlement MUST be rejected fail-closed by Scheme LabGraphEngine");
        }
    }
}

#[test]
fn offline_marlin_dual_layer_gitops_worktree_and_nono_governed_context_contract() {
    use marlin_agent_gitops::working_copy::WorkingCopyIsolationProvider;
    use marlin_agent_graph::{
        DetourMode, DisclosureDepth, GovernedContextCapsule, KvPrefixDigest, TaskActorId,
    };
    use marlin_gerbil_scheme::GraphEngineGovernedContextProjection;

    let root = repo_root();
    let bridge = HarnessSchemeBridge::from_workspace(&root).expect("locate Marlin scheme/");

    // 1. Layer 1 — GitOps Worktree policy (`agentic-ai-lab/modules/gitops` via `scheme/gitops`):
    let selected_git = bridge
        .select_working_copy_provider(true, false, false)
        .expect("select git-worktree");
    assert_eq!(
        selected_git,
        Some(WorkingCopyIsolationProvider::GitWorktree)
    );
    let selected_wt = bridge
        .select_working_copy_provider(true, true, true)
        .expect("select worktrunk when preferred & available");
    assert_eq!(selected_wt, Some(WorkingCopyIsolationProvider::Worktrunk));
    let selected_none = bridge
        .select_working_copy_provider(false, false, false)
        .expect("fail-closed None when no isolation provider available");
    assert_eq!(selected_none, None);

    // 2. Layer 2 — `nono` Kernel Sandbox + Slice 52 Lethal-Trifecta + Cedar GovernedContext
    //    (`agentic-ai-lab/modules/nono-sandbox` & `governed-context-bridge` via `scheme/graph-engine`):
    let base_capsule = GovernedContextCapsule {
        task_id: TaskActorId::new("task-dual-layer-hunt").expect("task id"),
        context_cut: 1,
        kv_prefix_digest: KvPrefixDigest::new("sha256:dual-layer-kv-prefix").expect("digest"),
        disclosure_depth: DisclosureDepth::L3,
        has_active_defeater: false,
        quarantined_memory_count: 0,
        sandbox_admitted: true,
        cedar_handoff_valid: true,
        detour_mode: DetourMode::Mainline,
        auto_archive_enabled: false,
    };
    match bridge
        .project_governed_context(&base_capsule)
        .expect("admit valid nono GovernedContext capsule")
    {
        GraphEngineGovernedContextProjection::Admitted(admitted) => {
            assert!(admitted.capsule().sandbox_admitted);
            assert!(admitted.capsule().cedar_handoff_valid);
        }
        GraphEngineGovernedContextProjection::Rejected { reason } => {
            panic!("valid nono GovernedContext capsule unexpectedly rejected: {reason}");
        }
    }

    // Fail-closed negative controls:
    // (a) Lethal-Trifecta `nono` sandbox denial (`sandbox_admitted = false`)
    let mut lethal_trifecta = base_capsule.clone();
    lethal_trifecta.sandbox_admitted = false;
    match bridge
        .project_governed_context(&lethal_trifecta)
        .expect("lethal-trifecta projection")
    {
        GraphEngineGovernedContextProjection::Rejected { reason } => {
            assert!(
                reason.contains("sandbox") || reason.contains("trifecta"),
                "unexpected rejection reason: {reason}"
            );
        }
        GraphEngineGovernedContextProjection::Admitted(_) => {
            panic!("nono Lethal-Trifecta denial MUST reject GovernedContext fail-closed");
        }
    }

    // (b) Invalid Cedar handoff (`cedar_handoff_valid = false`)
    let mut bad_cedar = base_capsule.clone();
    bad_cedar.cedar_handoff_valid = false;
    assert!(matches!(
        bridge
            .project_governed_context(&bad_cedar)
            .expect("bad cedar projection"),
        GraphEngineGovernedContextProjection::Rejected { .. }
    ));

    // (c) Active defeater below L3 disclosure floor
    let mut bad_defeater = base_capsule.clone();
    bad_defeater.has_active_defeater = true;
    bad_defeater.disclosure_depth = DisclosureDepth::L2;
    assert!(matches!(
        bridge
            .project_governed_context(&bad_defeater)
            .expect("bad defeater projection"),
        GraphEngineGovernedContextProjection::Rejected { .. }
    ));

    // (d) Design 165 `BlockerActive` with `auto_archive_enabled = true`
    let mut bad_blocker = base_capsule;
    bad_blocker.detour_mode = DetourMode::BlockerActive;
    bad_blocker.auto_archive_enabled = true;
    assert!(matches!(
        bridge
            .project_governed_context(&bad_blocker)
            .expect("bad blocker projection"),
        GraphEngineGovernedContextProjection::Rejected { .. }
    ));
}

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

/// Phase 10 offline cross-repo contract proving:
/// 1. R4 Dual-Functional Exploit Oracle (`func-sec@1`, DE `DualFunctionalExploitOracle.qnt`)
///    in `lambda-aitia` inside `nono-kernel-block-net`:
///    - Positive control: candidate patch blocks the exploit witness AND passes
///      `functionalCommand` -> `verdict == "confirmed"`, `funcSecAt1Verified == true`.
///    - Negative control: candidate patch "fixes" the exploit by stubbing/breaking
///      benign functionality -> `verdict == "failed-functional-oracle"`,
///      `funcSecAt1Verified == false` (fail-closed, projected onto `AitiaMagitReviewSnapshot`).
/// 2. R3 Progent/FIDES Monotonic Argument Confinement (`R3MonotonicConfinementState`)
///    blocks cross-repo pivot, secret exfil, option injection, and unapproved expansion.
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
