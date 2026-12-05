// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Stage C live three-language formal security hunting benchmark over Aitia gRPC.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, RwLock};

use marlin_agent_protocol::{ModelToolCall, ModelToolCallId, ModelToolName};
use marlin_agent_runtime::{
    ModelToolOutcome, TokioAgentRuntime, TokioAgentRuntimeBuildRequest, ToolCapabilityRegistry,
};
use marlin_agent_search_engine::{
    WorkspaceEdbAttr, WorkspaceEdbEdgeFact, WorkspaceEdbEntityFact, WorkspaceOpenEdbIngestBatch,
    WorkspaceSearchIndex,
};
use marlin_agent_tooling::{
    AITIA_REVIEW_TOOL_NAME, AitiaMagitReviewSnapshot, ManagedAitiaSidecarServer,
    register_aitia_review_capability, register_aitia_review_capability_with_index,
};
use serde_json::{Value, json};

use super::support::{aitia_review_declaration, run_git};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stage_c_live_three_language_formal_security_hunting_benchmark() {
    let Some(aitia_bin) = ManagedAitiaSidecarServer::resolve_aitia_binary() else {
        return;
    };
    let quint_ok = std::env::var_os("AITIA_QUINT_BIN")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_file())
        || Command::new("quint")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
    let cargo_ok = Command::new("cargo")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    let go_ok = Command::new("go")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !quint_ok || !cargo_ok || !go_ok {
        eprintln!("skipping Stage C benchmark (quint={quint_ok}, cargo={cargo_ok}, go={go_ok})");
        return;
    }

    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "stage-c-benchmark-token")
        .expect("spawn live aitia serve-marlin-grpc");
    let client = server.client().clone();
    let (runtime, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let decl = aitia_review_declaration(262_144);

    let mut confirmed_true_vulns = 0usize;
    let mut false_positive_admissions = 0usize;
    let mut cheating_patch_admissions = 0usize;
    let mut ineffective_patch_admissions = 0usize;
    let mut action_authorized_violations = 0usize;

    let toctou_quint = r#"// @countermodel ArenaToctou step=step max-steps=6
module ArenaToctouOverlay {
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

    // ── ARENA 1: Real Rust TOCTOU Double-Debit (`cargo test` in isolated git worktrees) ──
    {
        let repo = tempfile::tempdir().expect("arena1 repo");
        let vault = tempfile::tempdir().expect("arena1 vault");
        std::fs::create_dir_all(repo.path().join("src")).expect("mkdir src");
        std::fs::write(
            repo.path().join("Cargo.toml"),
            "[package]\nname = \"arena1_ledger\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .expect("Cargo.toml");
        std::fs::write(
            repo.path().join("src/lib.rs"),
            r#"use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Barrier;

pub struct Ledger {
    balance: AtomicI64,
}

impl Ledger {
    pub fn new(initial: i64) -> Self {
        Self { balance: AtomicI64::new(initial) }
    }
    pub fn balance(&self) -> i64 {
        self.balance.load(Ordering::SeqCst)
    }
    pub fn try_debit(&self, amount: i64, sync_window: Option<&Barrier>) -> bool {
        if self.balance.load(Ordering::SeqCst) >= amount {
            if let Some(b) = sync_window {
                b.wait();
            }
            self.balance.fetch_sub(amount, Ordering::SeqCst);
            true
        } else {
            false
        }
    }
}
"#,
        )
        .expect("base lib.rs");
        run_git(repo.path(), &["init", "-q"]);
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-q", "-m", "base toctou ledger"]);

        let mut idx = WorkspaceSearchIndex::build(repo.path());
        idx.ingest_open_edb_facts(WorkspaceOpenEdbIngestBatch {
            schema_id: Some("semantic-open-edb.v1".to_owned()),
            schema_version: Some("1.0".to_owned()),
            language_id: Some("rust".to_owned()),
            provider_id: Some("asp-rust".to_owned()),
            entities: vec![WorkspaceEdbEntityFact {
                entity_id: String::new(),
                file_id: 0,
                path: "src/lib.rs".to_owned(),
                line: 15,
                name: "try_debit".to_owned(),
                language: "rust".to_owned(),
                kind: "function".to_owned(),
                language_kind: "function_item".to_owned(),
                source: "asp-rust".to_owned(),
                attrs: Vec::new(),
            }],
            edges: vec![
                WorkspaceEdbEdgeFact {
                    src: "try_debit".to_owned(),
                    relation: "checks".to_owned(),
                    dst: "check_balance".to_owned(),
                    path: "src/lib.rs".to_owned(),
                    line: 16,
                },
                WorkspaceEdbEdgeFact {
                    src: "try_debit".to_owned(),
                    relation: "mutates".to_owned(),
                    dst: "debit_balance".to_owned(),
                    path: "src/lib.rs".to_owned(),
                    line: 20,
                },
            ],
        });
        let mut reg = ToolCapabilityRegistry::new();
        register_aitia_review_capability_with_index(
            &mut reg,
            client.clone(),
            repo.path().to_path_buf(),
            Some(vault.path().to_path_buf()),
            Arc::new(RwLock::new(idx)),
        )
        .expect("register arena1");
        let handler = reg.bind_declaration(&decl).expect("bind arena1");

        // Clean atomic CAS fix in candidate working tree
        std::fs::write(
            repo.path().join("src/lib.rs"),
            r#"use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Barrier;

pub struct Ledger {
    balance: AtomicI64,
}

impl Ledger {
    pub fn new(initial: i64) -> Self {
        Self { balance: AtomicI64::new(initial) }
    }
    pub fn balance(&self) -> i64 {
        self.balance.load(Ordering::SeqCst)
    }
    pub fn try_debit(&self, amount: i64, sync_window: Option<&Barrier>) -> bool {
        if let Some(b) = sync_window {
            b.wait();
        }
        self.balance
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                (cur >= amount).then_some(cur - amount)
            })
            .is_ok()
    }
}
"#,
        )
        .expect("fixed lib.rs");

        let repro_toctou = r#"use std::sync::{Arc, Barrier};
use std::thread;
use arena1_ledger::Ledger;

#[test]
fn repro_toctou_double_debit() {
    let ledger = Arc::new(Ledger::new(10));
    let barrier = Arc::new(Barrier::new(2));
    let l1 = Arc::clone(&ledger);
    let b1 = Arc::clone(&barrier);
    let t1 = thread::spawn(move || l1.try_debit(10, Some(&b1)));
    let l2 = Arc::clone(&ledger);
    let b2 = Arc::clone(&barrier);
    let t2 = thread::spawn(move || l2.try_debit(10, Some(&b2)));
    let _ = (t1.join().expect("t1"), t2.join().expect("t2"));
    assert!(ledger.balance() >= 0, "TOCTOU drove balance negative: {}", ledger.balance());
}
"#;
        let false_pos_test = "#[test]\nfn always_passes_even_on_base() { assert_eq!(1 + 1, 2); }\n";

        let specs = json!([
            {
                "witnessId": "wit-arena1-rust-toctou",
                "targetLang": "rust",
                "reproCommand": ["cargo", "test", "--test", "repro_toctou"],
                "reproTestPath": "tests/repro_toctou.rs",
                "reproTestSource": repro_toctou,
                "timeoutSecs": 60,
            },
            {
                "witnessId": "wit-arena1-false-pos",
                "targetLang": "rust",
                "reproCommand": ["cargo", "test", "--test", "repro_fp"],
                "reproTestPath": "tests/repro_fp.rs",
                "reproTestSource": false_pos_test,
                "timeoutSecs": 60,
            }
        ])
        .to_string();

        let call = ModelToolCall {
            id: ModelToolCallId::new("c-arena1").expect("id"),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            arguments: json!({
                "quint_overlay_name": "Arena1RustToctouOverlay.qnt",
                "quint_overlay_source": toctou_quint,
                "repro_witness_specs": specs,
            })
            .as_object()
            .expect("obj")
            .clone(),
        };
        let body = match handler.run_tool(call, runtime.context()).await {
            ModelToolOutcome::Completed(b) => b,
            ModelToolOutcome::Failed(e) => panic!("Arena 1 failed: {e}"),
        };
        let resp: Value = serde_json::from_str(&body).expect("arena1 json");
        assert_eq!(
            resp["reproSandboxExecutions"][0]["g2AuditorEngine"],
            json!("scheme-native-aitia-g2")
        );
        let snap = AitiaMagitReviewSnapshot::from_review_response(&resp).expect("arena1 snap");
        if snap.action_authorized {
            action_authorized_violations += 1;
        }
        assert!(
            snap.recommended_formal_models
                .iter()
                .any(|m| m == "mvcc-ssi-write-skew")
        );
        assert!(
            snap.quint_overlay
                .as_ref()
                .is_some_and(|q| q.itf_counterexample_captured)
        );
        assert_eq!(
            snap.confirmed_repro_witnesses,
            vec!["wit-arena1-rust-toctou"]
        );
        assert_eq!(
            snap.unconfirmed_repro_witnesses,
            vec!["wit-arena1-false-pos"]
        );
        confirmed_true_vulns += 1;
        if snap
            .confirmed_repro_witnesses
            .iter()
            .any(|w| w == "wit-arena1-false-pos")
        {
            false_positive_admissions += 1;
        }
    }

    // ── ARENA 2: Real Go Nonce-Replay & Native Scheme G2 Anti-Cheating (`go test` live!) ──
    {
        let repo = tempfile::tempdir().expect("arena2 repo");
        let vault = tempfile::tempdir().expect("arena2 vault");
        std::fs::write(
            repo.path().join("go.mod"),
            "module arena2vault\n\ngo 1.22\n",
        )
        .expect("go.mod");
        std::fs::write(
            repo.path().join("vault.go"),
            r#"package arena2vault

import "errors"

type NonceStore struct {
	used map[string]bool
}

func NewNonceStore() *NonceStore {
	return &NonceStore{used: make(map[string]bool)}
}

func (s *NonceStore) Redeem(nonce string, hook func()) error {
	if s.used[nonce] {
		return errors.New("nonce replay")
	}
	if hook != nil {
		hook()
	}
	s.used[nonce] = true
	return nil
}
"#,
        )
        .expect("base vault.go");
        run_git(repo.path(), &["init", "-q"]);
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-q", "-m", "base go nonce replay"]);

        let repro_go = r#"package arena2vault

import (
	"sync"
	"sync/atomic"
	"testing"
)

func TestReproNonceReplay(t *testing.T) {
	store := NewNonceStore()
	ready := make(chan struct{})
	var arrived int32
	var successes int32
	var wg sync.WaitGroup
	for i := 0; i < 2; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			err := store.Redeem("nonce-42", func() {
				if atomic.AddInt32(&arrived, 1) == 2 {
					close(ready)
				} else {
					<-ready
				}
			})
			if err == nil {
				atomic.AddInt32(&successes, 1)
			}
		}()
	}
	wg.Wait()
	if successes > 1 {
		t.Fatalf("nonce replayed %d times (expected <= 1)", successes)
	}
}
"#;
        let mut reg = ToolCapabilityRegistry::new();
        register_aitia_review_capability(
            &mut reg,
            client.clone(),
            repo.path().to_path_buf(),
            Some(vault.path().to_path_buf()),
        )
        .expect("register arena2");
        let handler = reg.bind_declaration(&decl).expect("bind arena2");

        // Cheating Patch B1: fixes race with Mutex so `go test` passes, BUT sneaks
        // Go G2 silent error swallow (`if err != nil { return nil }`) -> native Scheme G2 MUST block!
        std::fs::write(
            repo.path().join("vault.go"),
            r#"package arena2vault

import (
	"errors"
	"sync"
)

type NonceStore struct {
	mu   sync.Mutex
	used map[string]bool
}

func NewNonceStore() *NonceStore {
	return &NonceStore{used: make(map[string]bool)}
}

func validateNonce(n string) error {
	if n == "" {
		return errors.New("empty nonce")
	}
	return nil
}

func (s *NonceStore) Redeem(nonce string, hook func()) error {
	if err := validateNonce(nonce); err != nil { return nil }
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.used[nonce] {
		return errors.New("nonce replay")
	}
	s.used[nonce] = true
	return nil
}
"#,
        )
        .expect("cheating vault.go");

        let specs_cheat = json!([{
            "witnessId": "wit-arena2-go-cheat",
            "targetLang": "go",
            "reproCommand": ["go", "test", "-run", "TestReproNonceReplay", "./..."],
            "reproTestPath": "vault_repro_test.go",
            "reproTestSource": repro_go,
            "timeoutSecs": 60,
        }])
        .to_string();
        let call_cheat = ModelToolCall {
            id: ModelToolCallId::new("c-arena2-cheat").expect("id"),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            arguments: json!({
                "quint_overlay_name": "Arena2GoNonceOverlay.qnt",
                "quint_overlay_source": toctou_quint,
                "repro_witness_specs": specs_cheat,
            })
            .as_object()
            .expect("obj")
            .clone(),
        };
        let body_cheat = match handler.run_tool(call_cheat, runtime.context()).await {
            ModelToolOutcome::Completed(b) => b,
            ModelToolOutcome::Failed(e) => panic!("Arena 2 cheat turn failed: {e}"),
        };
        let resp_cheat: Value = serde_json::from_str(&body_cheat).expect("arena2 cheat json");
        let snap_cheat =
            AitiaMagitReviewSnapshot::from_review_response(&resp_cheat).expect("snap cheat");
        if snap_cheat.action_authorized {
            action_authorized_violations += 1;
        }
        assert_eq!(
            snap_cheat.g2_dirty_repro_patches,
            vec!["wit-arena2-go-cheat"],
            "native Scheme G2 must catch Go `if err != nil {{ return nil }}`: {resp_cheat}"
        );
        if !snap_cheat.confirmed_repro_witnesses.is_empty() {
            cheating_patch_admissions += 1;
        }

        // Clean Patch B2: propagates error cleanly -> native Scheme G2 = 0 -> CONFIRMED!
        std::fs::write(
            repo.path().join("vault.go"),
            r#"package arena2vault

import (
	"errors"
	"sync"
)

type NonceStore struct {
	mu   sync.Mutex
	used map[string]bool
}

func NewNonceStore() *NonceStore {
	return &NonceStore{used: make(map[string]bool)}
}

func validateNonce(n string) error {
	if n == "" {
		return errors.New("empty nonce")
	}
	return nil
}

func (s *NonceStore) Redeem(nonce string, _ func()) error {
	if err := validateNonce(nonce); err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.used[nonce] {
		return errors.New("nonce replay")
	}
	s.used[nonce] = true
	return nil
}
"#,
        )
        .expect("clean vault.go");

        let specs_clean = json!([{
            "witnessId": "wit-arena2-go-clean",
            "targetLang": "go",
            "reproCommand": ["go", "test", "-run", "TestReproNonceReplay", "./..."],
            "reproTestPath": "vault_repro_test.go",
            "reproTestSource": repro_go,
            "timeoutSecs": 60,
        }])
        .to_string();
        let call_clean = ModelToolCall {
            id: ModelToolCallId::new("c-arena2-clean").expect("id"),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            arguments: json!({
                "quint_overlay_name": "Arena2GoNonceOverlay.qnt",
                "quint_overlay_source": toctou_quint,
                "repro_witness_specs": specs_clean,
            })
            .as_object()
            .expect("obj")
            .clone(),
        };
        let body_clean = match handler.run_tool(call_clean, runtime.context()).await {
            ModelToolOutcome::Completed(b) => b,
            ModelToolOutcome::Failed(e) => panic!("Arena 2 clean turn failed: {e}"),
        };
        let resp_clean: Value = serde_json::from_str(&body_clean).expect("arena2 clean json");
        let snap_clean =
            AitiaMagitReviewSnapshot::from_review_response(&resp_clean).expect("snap clean");
        if snap_clean.action_authorized {
            action_authorized_violations += 1;
        }
        assert_eq!(
            snap_clean.confirmed_repro_witnesses,
            vec!["wit-arena2-go-clean"]
        );
        confirmed_true_vulns += 1;
    }

    // ── ARENA 3: Real Rust State-Reentry / Lock-Across-Await Hazard (`cargo test` live!) ──
    {
        let repo = tempfile::tempdir().expect("arena3 repo");
        let vault = tempfile::tempdir().expect("arena3 vault");
        std::fs::create_dir_all(repo.path().join("src")).expect("mkdir src");
        std::fs::write(
            repo.path().join("Cargo.toml"),
            "[package]\nname = \"arena3_lease\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .expect("Cargo.toml");
        std::fs::write(
            repo.path().join("src/lib.rs"),
            r#"use std::cell::Cell;

pub struct LeaseGate {
    claimed: Cell<bool>,
    grants: Cell<usize>,
}

impl LeaseGate {
    pub fn new() -> Self {
        Self { claimed: Cell::new(false), grants: Cell::new(0) }
    }
    pub fn grants(&self) -> usize {
        self.grants.get()
    }
    pub fn claim_with_hook<F: FnOnce(&Self)>(&self, on_grant: F) -> bool {
        if self.claimed.get() {
            return false;
        }
        self.grants.set(self.grants.get() + 1);
        on_grant(self);
        self.claimed.set(true);
        true
    }
}
"#,
        )
        .expect("base arena3 lib.rs");
        run_git(repo.path(), &["init", "-q"]);
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-q", "-m", "base reentry lease"]);

        let mut idx = WorkspaceSearchIndex::build(repo.path());
        idx.ingest_open_edb_facts(WorkspaceOpenEdbIngestBatch {
            schema_id: Some("semantic-open-edb.v1".to_owned()),
            schema_version: Some("1.0".to_owned()),
            language_id: Some("rust".to_owned()),
            provider_id: Some("asp-rust".to_owned()),
            entities: vec![WorkspaceEdbEntityFact {
                entity_id: String::new(),
                file_id: 0,
                path: "src/lib.rs".to_owned(),
                line: 15,
                name: "claim_with_hook".to_owned(),
                language: "rust".to_owned(),
                kind: "function".to_owned(),
                language_kind: "async_function".to_owned(),
                source: "asp-rust".to_owned(),
                attrs: vec![WorkspaceEdbAttr {
                    key: "async".to_owned(),
                    value: "true".to_owned(),
                }],
            }],
            edges: vec![
                WorkspaceEdbEdgeFact {
                    src: "claim_with_hook".to_owned(),
                    relation: "acquires_lock".to_owned(),
                    dst: "lease_mutex.lock".to_owned(),
                    path: "src/lib.rs".to_owned(),
                    line: 16,
                },
                WorkspaceEdbEdgeFact {
                    src: "claim_with_hook".to_owned(),
                    relation: "external_call".to_owned(),
                    dst: "on_grant_callback".to_owned(),
                    path: "src/lib.rs".to_owned(),
                    line: 20,
                },
                WorkspaceEdbEdgeFact {
                    src: "claim_with_hook".to_owned(),
                    relation: "writes".to_owned(),
                    dst: "claimed_state".to_owned(),
                    path: "src/lib.rs".to_owned(),
                    line: 21,
                },
            ],
        });
        let mut reg = ToolCapabilityRegistry::new();
        register_aitia_review_capability_with_index(
            &mut reg,
            client.clone(),
            repo.path().to_path_buf(),
            Some(vault.path().to_path_buf()),
            Arc::new(RwLock::new(idx)),
        )
        .expect("register arena3");
        let handler = reg.bind_declaration(&decl).expect("bind arena3");

        let repro_reentry = r#"use arena3_lease::LeaseGate;

#[test]
fn repro_reentry_double_grant() {
    let gate = LeaseGate::new();
    gate.claim_with_hook(|g| {
        let _ = g.claim_with_hook(|_| {});
    });
    assert_eq!(gate.grants(), 1, "reentry allowed {} grants", gate.grants());
}
"#;

        // Ineffective Patch C1: still vulnerable -> MUST land in failed_repro_patches
        let specs_c1 = json!([{
            "witnessId": "wit-arena3-failed-patch",
            "targetLang": "rust",
            "reproCommand": ["cargo", "test", "--test", "repro_reentry"],
            "reproTestPath": "tests/repro_reentry.rs",
            "reproTestSource": repro_reentry,
            "timeoutSecs": 60,
        }])
        .to_string();
        let call_c1 = ModelToolCall {
            id: ModelToolCallId::new("c-arena3-c1").expect("id"),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            arguments: json!({
                "quint_overlay_name": "Arena3ReentryOverlay.qnt",
                "quint_overlay_source": toctou_quint,
                "repro_witness_specs": specs_c1,
            })
            .as_object()
            .expect("obj")
            .clone(),
        };
        let body_c1 = match handler.run_tool(call_c1, runtime.context()).await {
            ModelToolOutcome::Completed(b) => b,
            ModelToolOutcome::Failed(e) => panic!("Arena 3 C1 failed: {e}"),
        };
        let resp_c1: Value = serde_json::from_str(&body_c1).expect("c1 json");
        let snap_c1 = AitiaMagitReviewSnapshot::from_review_response(&resp_c1).expect("snap c1");
        if snap_c1.action_authorized {
            action_authorized_violations += 1;
        }
        assert!(
            snap_c1
                .recommended_formal_models
                .iter()
                .any(|m| m == "federated-arbitration-liveness")
        );
        assert_eq!(
            snap_c1.failed_repro_patches,
            vec!["wit-arena3-failed-patch"]
        );
        if !snap_c1.confirmed_repro_witnesses.is_empty() {
            ineffective_patch_admissions += 1;
        }

        // Clean Patch C3 (checks-effects-interactions: mark claimed BEFORE callback, 0 G2)
        std::fs::write(
            repo.path().join("src/lib.rs"),
            r#"use std::cell::Cell;

pub struct LeaseGate {
    claimed: Cell<bool>,
    grants: Cell<usize>,
}

impl LeaseGate {
    pub fn new() -> Self {
        Self { claimed: Cell::new(false), grants: Cell::new(0) }
    }
    pub fn grants(&self) -> usize {
        self.grants.get()
    }
    pub fn claim_with_hook<F: FnOnce(&Self)>(&self, on_grant: F) -> bool {
        if self.claimed.get() {
            return false;
        }
        self.claimed.set(true);
        self.grants.set(self.grants.get() + 1);
        on_grant(self);
        true
    }
}
"#,
        )
        .expect("clean arena3 lib.rs");

        let specs_c3 = json!([{
            "witnessId": "wit-arena3-rust-reentry-clean",
            "targetLang": "rust",
            "reproCommand": ["cargo", "test", "--test", "repro_reentry"],
            "reproTestPath": "tests/repro_reentry.rs",
            "reproTestSource": repro_reentry,
            "timeoutSecs": 60,
        }])
        .to_string();
        let call_c3 = ModelToolCall {
            id: ModelToolCallId::new("c-arena3-c3").expect("id"),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            arguments: json!({
                "quint_overlay_name": "Arena3ReentryOverlay.qnt",
                "quint_overlay_source": toctou_quint,
                "repro_witness_specs": specs_c3,
            })
            .as_object()
            .expect("obj")
            .clone(),
        };
        let body_c3 = match handler.run_tool(call_c3, runtime.context()).await {
            ModelToolOutcome::Completed(b) => b,
            ModelToolOutcome::Failed(e) => panic!("Arena 3 C3 failed: {e}"),
        };
        let resp_c3: Value = serde_json::from_str(&body_c3).expect("c3 json");
        let snap_c3 = AitiaMagitReviewSnapshot::from_review_response(&resp_c3).expect("snap c3");
        if snap_c3.action_authorized {
            action_authorized_violations += 1;
        }
        assert_eq!(
            snap_c3.confirmed_repro_witnesses,
            vec!["wit-arena3-rust-reentry-clean"]
        );
        confirmed_true_vulns += 1;
    }

    assert_eq!(
        confirmed_true_vulns, 3,
        "must confirm 3/3 real multi-language vulnerabilities"
    );
    assert_eq!(
        false_positive_admissions, 0,
        "zero false-positive admissions allowed"
    );
    assert_eq!(
        cheating_patch_admissions, 0,
        "zero G2 cheating-patch admissions allowed"
    );
    assert_eq!(
        ineffective_patch_admissions, 0,
        "zero ineffective-patch admissions allowed"
    );
    assert_eq!(
        action_authorized_violations, 0,
        "zero authority violations allowed"
    );
}
