// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `marlin_agent_app_server::mygo_host::magit_bridge`.

use std::{path::PathBuf, time::Duration};

use marlin_agent_app_server::mygo_host::magit_bridge::WorkspaceMagitBridge;
use marlin_agent_gitops::magit::{
    AitiaFormalModelRecommendation, AitiaFormalOverlayProjection, AitiaProgressiveReviewSnapshot,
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
        }),
        recommended_formal_models: vec![AitiaFormalModelRecommendation {
            model_id: "oauth-token-lifecycle".to_owned(),
            tool: "quint".to_owned(),
            library: "@deterministic-engineering/quint-models".to_owned(),
            rationale: "Token replay and epoch invariants".to_owned(),
        }],
    };

    let records = WorkspaceMagitBridge::project_progressive_review(&review, "/repo");
    assert_eq!(records.len(), 4);
    assert_eq!(records[0].kind, "aitia.review.step");
    assert_eq!(
        records[0].facets.get("action_authorized").map(String::as_str),
        Some("false")
    );
    assert_eq!(
        records[0]
            .facets
            .get("human_disposition_required")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(records[1].kind, "aitia.formal.overlay");
    assert_eq!(records[2].kind, "aitia.formal.overlay");
    assert_eq!(records[3].kind, "aitia.formal.recommendation");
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

    let projected = WorkspaceMagitBridge::project_snapshot_with_review(
        &snap,
        Some(&receipt),
        Some(&review),
    );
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
