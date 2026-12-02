// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Live Weaver LLM tool-calling evaluations and real-repository combat hunts.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use marlin_agent_harness::live_weaver::aitia_grpc::{
    ManagedAitiaSidecarServer, run_live_adaptive_formal_hunting, run_live_aitia_review_eval,
};
use marlin_agent_harness::live_weaver::{
    HarnessSchemeBridge, LiveEvalBudget, LiveWeaverTomlConfig,
};

use super::support::{create_sample_defective_git_repo, repo_root, run_git};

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

    let full_6_layer = env::var("MARLIN_COMBAT_FULL_6_LAYER").as_deref() == Ok("1")
        || env::var("MARLIN_COMBAT_FULL_8_LAYER").as_deref() == Ok("1");
    let full_8_layer = env::var("MARLIN_COMBAT_FULL_8_LAYER").as_deref() == Ok("1");
    let trace_step_guidance = if full_8_layer {
        "            (c) Keep calls compact: FIRST submit (a) `focusPaths` (the repo-relative source files you inspected via `workspace_search`, so DE domain modules & formal libraries activate automatically on a clean repository) + `verificationDag` + (b) `quintOverlayName`/`quintOverlaySource` to observe `formalOverlayExecution.itfNormalizedStates` and `itfTraceDigest`. THEN in the NEXT `aitia_review_step` call, pass the same `quintOverlayName`/`quintOverlaySource` TOGETHER with `traceConformanceSpecs` JSON string array (REQUIRED for full 8-layer closure): ONE fast native unit probe in the target repo's language (for Go: `traceCommand=[\"go\",\"test\",\"-v\",\"-run\",\"TestAitiaTraceProbe\",\"./<pkg>\"]`, `traceProbePath=\"<pkg>/aitia_trace_probe_test.go\"`; for Rust: `traceCommand=[\"cargo\",\"test\",\"--offline\",\"--test\",\"aitia_trace_probe\",\"--\",\"--nocapture\"]`, `traceProbePath=\"tests/aitia_trace_probe.rs\"`, `timeoutSecs=120`) emitting >=2 DISTINCT `@TRACE {\"key\":...}` NDJSON states exercising real state transitions of the target package — P4-T1 rejects constant snapshots! — AND `requireItfValueAlignment: true` so P4-T2 LCS-aligns your `@TRACE` values step-for-step against `itfNormalizedStates` including the terminal counterexample state!). Aitia runs this probe ONLY inside an isolated detached Git worktree confined by `nono --block-net`.\n\
            (d) If you find a concrete reproducible correctness, error-handling, or concurrency defect, ALSO submit `reproWitnessSpecs` with BOTH `reproCommand` (prefer `go test -race -count=2 ...` for Go or `cargo test --offline ...` for Rust) AND `functionalCommand` (R4 Dual-Functional Oracle unit test proving `func-sec@1`) + `patchPath`/`patchSource` so Aitia verifies Base-Fail + Patch-Pass + G2=0 + `func-sec@1` and projects the verified candidate diff to Magit (`actionAuthorized=false`).\n"
    } else if full_6_layer {
        "            (c) `traceConformanceSpecs` JSON string array (REQUIRED for full 6-layer closure): include ONE fast native probe in the target repo's language (e.g. for Go: `traceCommand=[\"go\",\"test\",\"-v\",\"-run\",\"TestAitiaTraceProbe\",\"./<pkg>\"]`, `traceProbePath=\"<pkg>/aitia_trace_probe_test.go\"`, `traceProbeSource` emitting >=2 DISTINCT `@TRACE {\"key\":...}` NDJSON lines exercising real state transitions of the target package's concrete types/functions — P4-T1 rejects identical constant states!, `requiredStateKeys=[...]`, `minTraceSteps=2`). Aitia executes this probe ONLY inside an isolated detached Git worktree confined by `nono --block-net` (zero target repo mutation!).\n"
    } else {
        "            (c) Optionally also include `leanOverlayName`+`leanOverlaySource` (importing `DeterministicEngineering.*`) or `traceConformanceSpecs`.\n"
    };

    let prompt = format!(
        "Perform a read-only 8-layer Formal Verification & Software Reliability code review on `{repo}` (`{repo_name}`).\n\
         Keep each turn fast and compact (1 tool call per turn):\n\
         1. Use `workspace_search` (repo-relative, using `find-files` / `read-file` / `symbol-search`) to inspect source files and locate one concrete software reliability, concurrency, lifecycle/cancellation, error-propagation (silent fallback), or state-machine invariant defect.\n\
         2. Call `aitia_review_step` with `focusPaths` set to the key repo-relative files you inspected so DE `auto-signal` activates matching DE verification modules and returns `deMonitoringProjection` + `formalLibraryEntries`.\n\
         3. Call `aitia_review_step` with:\n\
            (a) `verificationDag` JSON string (`{{\"subject\":\"{repo_name}\",\"deModules\":[...],\"nodes\":[{{\"step\":\"quint-model\",\"obligation\":\"ob-1\",\"method\":\"de-quint\",\"claimKind\":\"bounded-interleaving\",\"deLibraryRef\":\"...\",\"produces\":[\"itf-trace\"],\"countermodels\":[\"cm-1\"]}},{{\"step\":\"native-repro\",\"obligation\":\"ob-2\",\"method\":\"de-native-oracle\",\"claimKind\":\"empirical-mbt-replay\",\"consumes\":[\"itf-trace\"]}}],\"edges\":[[\"quint-model\",\"native-repro\"]]}}`).\n\
            (b) `quintOverlayName` + `quintOverlaySource` (`// @quint-extends ...`, `// @countermodel step=<buggyAction> invariant=<invName> max-steps=6`, >=1 positive `run ...Test`, >=1 `*Countermodel*Test`, importing from `./de-library/...` when applicable and mutating overlay `var`s so `shadowImportOnlyCounterexample` is false) to obtain `itfTraceDigest` and `itfNormalizedStates`.\n\
{trace_step_guidance}\
         4. If any check fails (`dynamicDagEvaluation.admitted != true`, `formalOverlayExecution.passed != true`, `traceConformanceExecutions` fails P4-T1 constant-state or P4-T2 ITF value alignment, or `reproSandboxExecutions` fails — including host OS build-tag exclusions on `{host_os}`), DO NOT stop early: pivot to a package in `{repo_name}` that compiles and runs natively on `{host_os}` and iterate with `aitia_review_step` until ALL checks pass (DE modules activated via `focusPaths`, `dynamicDagEvaluation.admitted == true`, `formalOverlayExecution` passing with `itfTraceDigest`, `traceConformanceExecutions` passing P4-T1 + P4-T2 `requireItfValueAlignment: true` inside `nono --block-net`, AND if a concrete bug is confirmed, `reproWitnessSpecs` with `go test -race -count=2` + `functionalCommand` confirming `func-sec@1` and projecting a Magit candidate patch diff).\n\
         5. Finish with a concise Markdown report citing exact file paths, line numbers, root cause, DE activated modules, admitted DAG waves, Quint ITF digest, `nono` trace conformance / `go test -race` + `func-sec@1` results, and read-only fix advice (`actionAuthorized=false`).",
        repo = target_repo.display(),
        repo_name = target_repo
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("target-repo"),
        host_os = std::env::consts::OS,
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
         route={}/{} graph_iters={} scheme_graph_engine=(admitted_dispatches={}, reconciled_receipts={}, final_epoch={}) dual_layer=(worktree={:?}, nono_ctx={}) r3_confinement=(denials={}, final_policy_level={}) evidence_graph=({} nodes, {} edges) rounds={} wall_ms={} calls={} causal_admitted={}",
        target_repo.display(),
        route.endpoint.provider.as_str(),
        route.endpoint.model.as_str(),
        report.graph_loop_iterations,
        report.graph_engine_admitted_dispatches,
        report.graph_engine_reconciled_receipts,
        report.final_fencing_epoch,
        report.working_copy_provider,
        report.governed_context_admitted,
        report.r3_confinement_denials,
        report.r3_final_policy_level,
        report.evidence_graph_nodes,
        report.evidence_graph_edges,
        report.rounds_used,
        report.wall_ms,
        report.tool_calls.len(),
        report.temporal_causality.admitted,
    );
    for (idx, tc) in report.tool_calls.iter().enumerate() {
        let (func_sec, race_verified, cand_diffs) = tc
            .magit_snapshot
            .as_ref()
            .map_or((0, 0, 0), |m| {
                (
                    m.func_sec_at_1_verified_witnesses,
                    m.race_detector_verified_witnesses,
                    m.candidate_patch_diffs.len(),
                )
            });
        eprintln!(
            "  call #{}: R{} tool={} status={} gov={} ms={} de=({:?},{:?},{:?}) dag=({:?},{},{:?}) qnt=({},{},{},shadow={},lib={:?}) lean=({},{},lib={:?}) itf={:?} trace_conf=({},nono={},itf_aligned={}) confirmed={:?} func_sec={} race={} magit_diffs={}",
            idx + 1,
            tc.round,
            tc.tool_name,
            tc.status,
            tc.governance.cedar_decision,
            tc.elapsed_ms,
            tc.de_activation_mode,
            tc.de_enabled_modules,
            tc.de_required_asp_lenses,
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
            tc.trace_conformance_itf_value_aligned,
            tc.confirmed_repro_witnesses,
            func_sec,
            race_verified,
            cand_diffs,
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
    assert!(
        report.r3_final_policy_level <= 2,
        "R3 Progent/FIDES monotonic policy must narrow upon untrusted repository tool output (final_policy_level={})",
        report.r3_final_policy_level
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
    if full_8_layer {
        assert!(
            report
                .tool_calls
                .iter()
                .any(|c| c.trace_conformance_itf_value_aligned),
            "full 8-layer hunt must pass P4-T2 step-level Quint ITF LCS value alignment on a live @TRACE probe"
        );
        if Path::new("/opt/homebrew/bin/nono").is_file() {
            assert!(
                report
                    .tool_calls
                    .iter()
                    .any(|c| c.trace_conformance_kernel_confined),
                "full 8-layer hunt must execute @TRACE probe under real nono-kernel-block-net confinement"
            );
        }
    }
}

