// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Shared Git fixture and workspace-root helpers for Aitia review integration suites.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonicalize marlin repo root")
}

pub(super) fn run_git(dir: &Path, args: &[&str]) {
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

pub(super) fn create_sample_defective_git_repo(dir: &Path) {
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

