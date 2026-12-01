// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `marlin_agent_app_server::mygo_host::magit_bridge`.

use std::{path::PathBuf, time::Duration};

use marlin_agent_app_server::mygo_host::magit_bridge::WorkspaceMagitBridge;
use marlin_agent_gitops::magit::{
    AitiaFormalModelRecommendation, AitiaFormalOverlayProjection, AitiaProgressiveReviewSnapshot,
    AitiaStepReviewRequest,
};

#[test]
fn project_progressive_review_emits_zero_authority_disposition_and_vault_rows() {
    let review = AitiaProgressiveReviewSnapshot {
        choice_status: "unique-deduction".to_owned(),
        world_count: 1,
        admissible: false,
        action_authorized: false,
        human_disposition_required: true,
        shared_prefix_cas_hit: true,
        plan_format: "sexp-aitia-review-plan".to_owned(),
        plan_valid: true,
        plan_acyclic: true,
        context_digest: "sha256:ctx-magit-1".to_owned(),
        open_obligations: vec!["SWE-083".to_owned(), "SWE-087".to_owned()],
        active_rule_packs: vec!["de-g2-core".to_owned()],
        findings: Vec::new(),
        quint_overlay: Some(AitiaFormalOverlayProjection {
            tool: "quint".to_owned(),
            passed: true,
            countermodel_verified: true,
            proof_clean: true,
            stored_in_sidecar_vault: true,
            extends_model: Some("oauth-token-lifecycle".to_owned()),
            archived_overlay_path: Some("/tmp/vault/x.qnt".to_owned()),
            archived_receipt_path: Some("/tmp/vault/x.qnt.receipt.json".to_owned()),
            item_count: 2,
            itf_counterexample_captured: true,
            itf_step_count: 5,
            itf_trace_digest: Some(
                "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    .to_owned(),
            ),
            archived_itf_path: Some("/tmp/vault/x.qnt.itf.json".to_owned()),
        }),
        lean_overlay: Some(AitiaFormalOverlayProjection {
            tool: "lean4".to_owned(),
            passed: true,
            countermodel_verified: true,
            proof_clean: true,
            stored_in_sidecar_vault: true,
            extends_model: Some("ControlPlaneAuthAndGovernanceConfinement".to_owned()),
            archived_overlay_path: Some("/tmp/vault/y.lean".to_owned()),
            archived_receipt_path: Some("/tmp/vault/y.lean.receipt.json".to_owned()),
            item_count: 3,
            itf_counterexample_captured: false,
            itf_step_count: 0,
            itf_trace_digest: None,
            archived_itf_path: None,
        }),
        recommended_formal_models: vec![AitiaFormalModelRecommendation {
            model_id: "oauth-token-lifecycle".to_owned(),
            tool: "quint".to_owned(),
            library: "@deterministic-engineering/quint-models".to_owned(),
            rationale: "Token replay and epoch invariants".to_owned(),
        }],
        confirmed_repro_witnesses: vec!["wit-confirmed-1".to_owned()],
        unconfirmed_repro_witnesses: vec!["wit-unconfirmed-2".to_owned()],
        failed_repro_patches: vec!["wit-failed-3".to_owned()],
        g2_dirty_repro_patches: vec!["wit-g2-4".to_owned()],
    };

    let records = WorkspaceMagitBridge::project_progressive_review(&review, "/repo");
    assert_eq!(records.len(), 8);
    assert_eq!(records[0].kind, "aitia.review.step");
    assert_eq!(
        records[0]
            .facets
            .get("action_authorized")
            .map(String::as_str),
        Some("false")
    );
    assert_eq!(
        records[0]
            .facets
            .get("human_disposition_required")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(
        records[0]
            .facets
            .get("confirmed_repro_witnesses")
            .map(String::as_str),
        Some("wit-confirmed-1")
    );
    assert_eq!(
        records[0]
            .facets
            .get("g2_dirty_repro_patches")
            .map(String::as_str),
        Some("wit-g2-4")
    );
    assert_eq!(records[1].kind, "aitia.formal.overlay");
    assert_eq!(
        records[1]
            .facets
            .get("itf_counterexample_captured")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(
        records[1].facets.get("itf_step_count").map(String::as_str),
        Some("5")
    );
    assert_eq!(
        records[1]
            .facets
            .get("archived_itf_path")
            .map(String::as_str),
        Some("/tmp/vault/x.qnt.itf.json")
    );
    assert_eq!(records[2].kind, "aitia.formal.overlay");
    assert_eq!(records[3].kind, "aitia.formal.recommendation");
    let witness_buckets: Vec<(&str, &str)> = records[4..]
        .iter()
        .map(|r| {
            assert_eq!(r.kind, "aitia.repro.witness");
            assert_eq!(
                r.facets.get("action_authorized").map(String::as_str),
                Some("false")
            );
            (
                r.facets.get("bucket").map(String::as_str).unwrap_or(""),
                r.facets.get("witness_id").map(String::as_str).unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        witness_buckets,
        vec![
            ("confirmed", "wit-confirmed-1"),
            ("unconfirmed", "wit-unconfirmed-2"),
            ("failed-patch", "wit-failed-3"),
            ("g2-dirty-patch", "wit-g2-4"),
        ]
    );
}

#[tokio::test]
async fn live_magit_aitia_review_command_projects_real_sidecar_step_without_mutating_git() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let aitia_bin = PathBuf::from(home).join(".local/bin/aitia");
    if !aitia_bin.is_file() {
        return;
    }
    let temp = tempfile::tempdir().expect("tempdir");
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(repo.join("src")).expect("mkdir");
    let run_git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(&repo)
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {:?} failed", args);
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Test"]);
    std::fs::write(
        repo.join("src/auth.rs"),
        "pub fn check(tok: Result<String, &'static str>) -> Result<String, &'static str> {\n    let s = tok?;\n    assert!(!s.is_empty());\n    Ok(s)\n}\n",
    )
    .expect("write baseline");
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "baseline"]);
    std::fs::write(
        repo.join("src/auth.rs"),
        "pub fn check(tok: Result<String, &'static str>) -> Result<String, &'static str> {\n    let s = tok.unwrap_or_default();\n    Ok(s)\n}\n",
    )
    .expect("write defect");

    let bridge = WorkspaceMagitBridge::new(repo.clone());
    let (receipt, snap, traj) = bridge
        .execute_ui_command("magit.aitia.review")
        .await
        .expect("magit.aitia.review must succeed")
        .expect("must recognize magit.aitia.review");
    assert!(receipt.ok);
    assert!(receipt.requires_gate);
    assert_eq!(traj.node_id, "magit.aitia.review");

    let review = bridge
        .latest_progressive_review()
        .expect("bridge must cache progressive review");
    assert!(!review.action_authorized);
    assert!(!review.admissible);
    assert!(review.human_disposition_required);
    assert!(review.world_count >= 1);
    assert!(!review.findings.is_empty());

    let projected =
        WorkspaceMagitBridge::project_snapshot_with_review(&snap, Some(&receipt), Some(&review));
    assert!(projected.iter().any(|r| r.kind == "aitia.review.step"));
    assert!(
        projected
            .iter()
            .any(|r| r.kind == "aitia.formal.recommendation")
    );
}

#[tokio::test]
async fn snapshot_fast_for_serves_warm_cache_submillisecond_and_honors_force_refresh() {
    let temp = tempfile::tempdir().expect("tempdir");
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(&repo).expect("mkdir");
    let run_git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(&repo)
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {:?} failed", args);
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Test"]);
    std::fs::write(repo.join("README.md"), "# fast magit\n").expect("write");
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "initial"]);

    let bridge = WorkspaceMagitBridge::new(repo.clone());
    let first = bridge
        .snapshot_fast_for(None, false)
        .await
        .expect("cold snapshot");
    assert_eq!(first.revision, 1);

    let t0 = std::time::Instant::now();
    let warm = bridge
        .snapshot_fast_for(None, false)
        .await
        .expect("warm cached snapshot");
    let warm_elapsed = t0.elapsed();
    assert_eq!(warm.revision, first.revision);
    assert!(
        warm_elapsed < Duration::from_millis(5),
        "expected sub-5ms cached hit, got {warm_elapsed:?}"
    );

    let forced = bridge
        .snapshot_fast_for(None, true)
        .await
        .expect("forced refresh");
    assert!(forced.revision > first.revision);
}

#[tokio::test]
async fn live_magit_bridge_step_progressive_review_projects_itf_and_repro_witness_cards() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let aitia_bin = PathBuf::from(home).join(".local/bin/aitia");
    if !aitia_bin.is_file() {
        return;
    }
    let quint_present = std::env::var_os("AITIA_QUINT_BIN")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_file())
        || std::process::Command::new("quint")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
    if !quint_present {
        return;
    }

    let temp = tempfile::tempdir().expect("tempdir");
    let vault = tempfile::tempdir().expect("vault");
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(repo.join("src")).expect("mkdir");
    let run_git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(&repo)
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {:?} failed", args);
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Test"]);
    std::fs::write(repo.join("src/ledger.rs"), "pub fn debit() {}\n").expect("write");
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "baseline"]);
    std::fs::write(
        repo.join("src/ledger.rs"),
        "pub fn debit() { let _x = 1; }\n",
    )
    .expect("modify");

    let quint_src = r#"// @countermodel LedgerRace step=step max-steps=6
module LedgerRaceOverlay {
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

    let bridge = WorkspaceMagitBridge::new(repo.clone());
    let turn1 = bridge
        .step_progressive_review(&AitiaStepReviewRequest {
            repo_dir: repo.clone(),
            base_ref: "HEAD".to_owned(),
            vault_dir: Some(vault.path().to_path_buf()),
            plan_dsl: None,
            formal_overlay_source: Some(quint_src.to_owned()),
            formal_overlay_name: Some("LedgerRaceOverlay.qnt".to_owned()),
            lean_overlay_source: None,
            lean_overlay_name: None,
            open_edb_summary: Some("toctou-check-mutate,holds-lock-across-await".to_owned()),
            repro_witnesses: None,
            repro_witness_specs: None,
        })
        .await
        .expect("Turn 1 step_progressive_review");
    let q1 = turn1
        .quint_overlay
        .as_ref()
        .expect("Turn 1 Quint overlay projection");
    assert!(q1.passed && q1.countermodel_verified && q1.itf_counterexample_captured);
    let itf_digest = q1
        .itf_trace_digest
        .as_deref()
        .expect("live itf_trace_digest");
    assert!(
        turn1
            .recommended_formal_models
            .iter()
            .any(|m| m.model_id == "mvcc-ssi-write-skew" && m.tool == "quint"),
        "expected mvcc-ssi-write-skew with real tool=quint, got {:?}",
        turn1.recommended_formal_models
    );

    let witnesses = format!(
        r#"[{{"witnessId":"wit-magit-confirmed","modelId":"LedgerRaceOverlay.qnt","contextDigest":"{ctx}","itfTraceDigest":"{itf}","machineExecuted":true,"baseReproFailed":true,"patchReproPassed":true,"patchG2Findings":0}},{{"witnessId":"wit-magit-g2-dirty","modelId":"LedgerRaceOverlay.qnt","contextDigest":"{ctx}","itfTraceDigest":"{itf}","machineExecuted":true,"baseReproFailed":true,"patchReproPassed":true,"patchG2Findings":1}}]"#,
        ctx = turn1.context_digest,
        itf = itf_digest,
    );

    let turn2 = bridge
        .step_progressive_review(&AitiaStepReviewRequest {
            repo_dir: repo.clone(),
            base_ref: "HEAD".to_owned(),
            vault_dir: Some(vault.path().to_path_buf()),
            plan_dsl: None,
            formal_overlay_source: Some(quint_src.to_owned()),
            formal_overlay_name: Some("LedgerRaceOverlay.qnt".to_owned()),
            lean_overlay_source: None,
            lean_overlay_name: None,
            open_edb_summary: Some("toctou-check-mutate".to_owned()),
            repro_witnesses: Some(witnesses),
            repro_witness_specs: None,
        })
        .await
        .expect("Turn 2 step_progressive_review");

    let cards = WorkspaceMagitBridge::project_progressive_review(&turn2, &repo.to_string_lossy());
    let overlay_card = cards
        .iter()
        .find(|c| c.kind == "aitia.formal.overlay")
        .expect("aitia.formal.overlay card");
    assert_eq!(
        overlay_card
            .facets
            .get("itf_counterexample_captured")
            .map(String::as_str),
        Some("true")
    );
    let turn2_itf_digest = turn2
        .quint_overlay
        .as_ref()
        .and_then(|q| q.itf_trace_digest.as_deref())
        .expect("Turn 2 live itf_trace_digest");
    assert!(turn2_itf_digest.starts_with("sha256:") && turn2_itf_digest.len() == 71);
    assert_eq!(
        overlay_card
            .facets
            .get("itf_trace_digest")
            .map(String::as_str),
        Some(turn2_itf_digest)
    );
    let witness_cards: Vec<(&str, &str)> = cards
        .iter()
        .filter(|c| c.kind == "aitia.repro.witness")
        .map(|c| {
            assert_eq!(
                c.facets.get("action_authorized").map(String::as_str),
                Some("false")
            );
            (
                c.facets.get("bucket").map(String::as_str).unwrap_or(""),
                c.facets.get("witness_id").map(String::as_str).unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        witness_cards,
        vec![
            ("confirmed", "wit-magit-confirmed"),
            ("g2-dirty-patch", "wit-magit-g2-dirty"),
        ]
    );
}
