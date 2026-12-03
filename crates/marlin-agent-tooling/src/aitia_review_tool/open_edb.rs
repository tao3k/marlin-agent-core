// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! ASP Open-EDB structural/concurrency signal extraction for Aitia review payloads.

use std::collections::{BTreeMap, BTreeSet};

use marlin_agent_search_engine::{
    WorkspaceEdbEdgeFact, WorkspaceEdbEntityFact, WorkspaceEdbPrefilter, WorkspaceEdbSnapshot,
    WorkspaceSearchIndex,
};
use serde_json::{Value, json};

use super::constants::OPEN_EDB_REVIEW_SUMMARY_SCHEMA;

const MAX_OPEN_EDB_REVIEW_FILES: usize = 4_096;
const MAX_OPEN_EDB_REVIEW_FACTS: usize = 200_000;
const MAX_OPEN_EDB_EVIDENCE_ITEMS: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenEdbSignalEvidence {
    pub signal: String,
    pub file: String,
    pub line: usize,
    pub symbol: String,
    pub detail: String,
}

/// Deterministic summary of ASP Open EDB concurrency/security signals forwarded
/// into `aitia serve-marlin-grpc` (`StepReview.openEdbSummary`) so Aitia's
/// Scheme recommender selects targeted Deterministic Engineering formal models.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenEdbReviewSummary {
    pub schema: String,
    pub generation_digest: String,
    pub scanned_files: usize,
    pub scanned_entities: usize,
    pub scanned_edges: usize,
    pub signals: Vec<String>,
    pub evidence: Vec<OpenEdbSignalEvidence>,
}

impl OpenEdbReviewSummary {
    /// Render this summary as a JSON [`Value`] compatible with Aitia's
    /// `extract-open-edb-signals` wire parser.
    #[must_use]
    pub fn to_json_value(&self) -> Value {
        let evidence: Vec<Value> = self
            .evidence
            .iter()
            .map(|ev| {
                json!({
                    "signal": ev.signal,
                    "file": ev.file,
                    "line": ev.line,
                    "symbol": ev.symbol,
                    "detail": ev.detail,
                })
            })
            .collect();
        json!({
            "schema": self.schema,
            "generationDigest": self.generation_digest,
            "scannedFiles": self.scanned_files,
            "scannedEntities": self.scanned_entities,
            "scannedEdges": self.scanned_edges,
            "signals": self.signals,
            "evidence": evidence,
        })
    }

    /// Serialize this summary as compact JSON for `StepReview.openEdbSummary`.
    pub fn to_wire_json(&self) -> Result<String, String> {
        serde_json::to_string(&self.to_json_value())
            .map_err(|e| format!("serialize OpenEdbReviewSummary JSON: {e}"))
    }
}

/// Extract structured concurrency/TOCTOU/lock-across-await/reentry and DE
/// defense-pillar review signals directly from a live [`WorkspaceSearchIndex`].
#[must_use]
pub fn extract_open_edb_review_summary_from_index(
    index: &WorkspaceSearchIndex,
    changed_paths: Option<&[String]>,
) -> OpenEdbReviewSummary {
    let prefilter = WorkspaceEdbPrefilter {
        languages: &[],
        documents: &[],
        path_prefix: None,
        extension: None,
        required_tokens: &[],
        max_files: MAX_OPEN_EDB_REVIEW_FILES,
        max_facts: MAX_OPEN_EDB_REVIEW_FACTS,
    };
    let snapshot = index.project_prefiltered_edb(&prefilter);
    summarize_open_edb_review_signals(&snapshot, changed_paths)
}

/// Pure extractor converting Marlin's ASP `semantic-open-edb.v1`
/// [`WorkspaceEdbSnapshot`] into canonical Aitia review signals.
#[must_use]
pub fn summarize_open_edb_review_signals(
    snapshot: &WorkspaceEdbSnapshot,
    changed_paths: Option<&[String]>,
) -> OpenEdbReviewSummary {
    let path_filter: Option<BTreeSet<&str>> = changed_paths
        .filter(|paths| !paths.is_empty())
        .map(|paths| paths.iter().map(String::as_str).collect());

    let path_admitted = |path: &str| -> bool {
        match &path_filter {
            Some(allowed) => allowed.contains(path),
            None => true,
        }
    };

    let scanned_files = snapshot
        .files
        .iter()
        .filter(|f| path_admitted(&f.path))
        .count();

    let mut signals: BTreeSet<String> = BTreeSet::new();
    let mut evidence: Vec<OpenEdbSignalEvidence> = Vec::new();
    let mut record = |sig: &str, file: &str, line: usize, symbol: &str, detail: String| {
        signals.insert(sig.to_owned());
        if evidence.len() < MAX_OPEN_EDB_EVIDENCE_ITEMS {
            let duplicate = evidence
                .iter()
                .any(|e| e.signal == sig && e.file == file && e.symbol == symbol);
            if !duplicate {
                evidence.push(OpenEdbSignalEvidence {
                    signal: sig.to_owned(),
                    file: file.to_owned(),
                    line,
                    symbol: symbol.to_owned(),
                    detail,
                });
            }
        }
    };

    let mut file_acc: BTreeMap<String, FileHazardAcc> = BTreeMap::new();
    let mut scanned_entities = 0usize;
    let mut scanned_edges = 0usize;

    for ent in snapshot.entities.iter().filter(|e| path_admitted(&e.path)) {
        scanned_entities += 1;
        inspect_edb_entity(ent, &mut file_acc, &mut record);
    }

    for edge in snapshot.edges.iter().filter(|e| path_admitted(&e.path)) {
        scanned_edges += 1;
        inspect_edb_edge(edge, &mut file_acc, &mut record);
    }

    for (file, acc) in &file_acc {
        if let (Some((c_line, c_sym)), Some((m_line, m_sym))) = (&acc.has_check, &acc.has_mutate) {
            record(
                "toctou-check-mutate",
                file,
                *c_line,
                c_sym,
                format!(
                    "ASP Open EDB check `{c_sym}` (L{c_line}) paired with mutation `{m_sym}` (L{m_line})"
                ),
            );
        }
        if let (Some((l_line, l_sym)), Some((a_line, a_sym))) =
            (&acc.has_lock, &acc.has_async_or_await)
        {
            record(
                "holds-lock-across-await",
                file,
                *l_line,
                l_sym,
                format!(
                    "ASP Open EDB lock `{l_sym}` (L{l_line}) co-occurs with async/await `{a_sym}` (L{a_line})"
                ),
            );
        }
        if let (Some((e_line, e_sym)), Some((w_line, w_sym))) =
            (&acc.has_external_call, &acc.has_state_write)
        {
            record(
                "state-reentry",
                file,
                *e_line,
                e_sym,
                format!(
                    "ASP Open EDB external callback `{e_sym}` (L{e_line}) co-occurs with state write `{w_sym}` (L{w_line})"
                ),
            );
        }
    }

    OpenEdbReviewSummary {
        schema: OPEN_EDB_REVIEW_SUMMARY_SCHEMA.to_owned(),
        generation_digest: snapshot.generation_digest.as_str().to_owned(),
        scanned_files,
        scanned_entities,
        scanned_edges,
        signals: signals.into_iter().collect(),
        evidence,
    }
}

#[derive(Default)]
struct FileHazardAcc {
    has_check: Option<(usize, String)>,
    has_mutate: Option<(usize, String)>,
    has_async_or_await: Option<(usize, String)>,
    has_lock: Option<(usize, String)>,
    has_external_call: Option<(usize, String)>,
    has_state_write: Option<(usize, String)>,
}

impl FileHazardAcc {
    fn note_check(&mut self, line: usize, sym: &str) {
        if self.has_check.is_none() {
            self.has_check = Some((line, sym.to_owned()));
        }
    }

    fn note_mutate(&mut self, line: usize, sym: &str) {
        if self.has_mutate.is_none() {
            self.has_mutate = Some((line, sym.to_owned()));
        }
    }

    fn note_async(&mut self, line: usize, sym: &str) {
        if self.has_async_or_await.is_none() {
            self.has_async_or_await = Some((line, sym.to_owned()));
        }
    }

    fn note_lock(&mut self, line: usize, sym: &str) {
        if self.has_lock.is_none() {
            self.has_lock = Some((line, sym.to_owned()));
        }
    }

    fn note_external_call(&mut self, line: usize, sym: &str) {
        if self.has_external_call.is_none() {
            self.has_external_call = Some((line, sym.to_owned()));
        }
    }

    fn note_state_write(&mut self, line: usize, sym: &str) {
        if self.has_state_write.is_none() {
            self.has_state_write = Some((line, sym.to_owned()));
        }
    }
}

fn inspect_edb_entity<F>(
    ent: &WorkspaceEdbEntityFact,
    file_acc: &mut BTreeMap<String, FileHazardAcc>,
    record: &mut F,
) where
    F: FnMut(&str, &str, usize, &str, String),
{
    let name_lc = ent.name.to_ascii_lowercase();
    let kind_lc = ent.kind.to_ascii_lowercase();
    let lang_kind_lc = ent.language_kind.to_ascii_lowercase();
    let path_lc = ent.path.to_ascii_lowercase();

    for attr in &ent.attrs {
        let k_lc = attr.key.to_ascii_lowercase();
        let v_lc = attr.value.to_ascii_lowercase();
        for direct in [
            "toctou-check-mutate",
            "holds-lock-across-await",
            "unsync-shared-mutation",
            "state-reentry",
            "concurrent-entry",
            "unbounded-channel",
            "blocking-in-async",
            "unbounded-buffer-alloc",
            "resource-lease-unbounded",
            "auth-boundary-check",
            "subprocess-exec",
            "storage-state-mutation",
            "unchecked-lowering-escape",
            "init-escape-boundary",
            "continuation-reentry-boundary",
            "cross-module-ssxi-trust",
            "compiler-self-cert-annotation",
            "debug-only-admission-guard",
        ] {
            if k_lc == direct || v_lc.contains(direct) {
                record(
                    direct,
                    &ent.path,
                    ent.line,
                    &ent.name,
                    format!("explicit ASP Open EDB attr `{}`=`{}`", attr.key, attr.value),
                );
            }
        }
        if (k_lc == "async" && v_lc == "true") || v_lc.contains("async") {
            file_acc
                .entry(ent.path.clone())
                .or_default()
                .note_async(ent.line, &ent.name);
        }
        if (k_lc == "mutable" || k_lc == "shared_mut") && v_lc == "true" {
            record(
                "unsync-shared-mutation",
                &ent.path,
                ent.line,
                &ent.name,
                format!("ASP Open EDB shared mutable entity attr `{}`", attr.key),
            );
        }
    }

    if lang_kind_lc.contains("async") || kind_lc.contains("async") {
        file_acc
            .entry(ent.path.clone())
            .or_default()
            .note_async(ent.line, &ent.name);
    }
    if lang_kind_lc.contains("static_mut")
        || name_lc.contains("unsafe_cell")
        || kind_lc == "static_mut"
    {
        record(
            "unsync-shared-mutation",
            &ent.path,
            ent.line,
            &ent.name,
            format!(
                "ASP Open EDB unsynchronized shared state `{}` ({})",
                ent.name, ent.language_kind
            ),
        );
    }
    if name_lc.contains("rpc_handler")
        || name_lc.contains("grpc_handler")
        || name_lc.contains("http_handler")
        || name_lc.contains("concurrent")
        || kind_lc == "goroutine"
    {
        record(
            "concurrent-entry",
            &ent.path,
            ent.line,
            &ent.name,
            format!("ASP Open EDB concurrent entrypoint `{}`", ent.name),
        );
    }
    for (needle, domain_sig) in [
        ("supply_chain", "supply_chain"),
        ("enclave", "enclave"),
        ("key_rotation", "key_rotation"),
        ("post_quantum", "post_quantum"),
        ("zk_selective", "zk_selective"),
        ("geo_residency", "geo_residency"),
        ("federated_org", "federated_org"),
        ("model_weight", "model_weight"),
    ] {
        if name_lc.contains(needle) || path_lc.contains(needle) {
            record(
                domain_sig,
                &ent.path,
                ent.line,
                &ent.name,
                format!(
                    "ASP Open EDB domain symbol `{}` matched `{domain_sig}`",
                    ent.name
                ),
            );
        }
    }
}

fn inspect_edb_edge<F>(
    edge: &WorkspaceEdbEdgeFact,
    file_acc: &mut BTreeMap<String, FileHazardAcc>,
    record: &mut F,
) where
    F: FnMut(&str, &str, usize, &str, String),
{
    let rel_lc = edge.relation.to_ascii_lowercase();
    let dst_lc = edge.dst.to_ascii_lowercase();
    let src_lc = edge.src.to_ascii_lowercase();

    for direct in [
        "toctou-check-mutate",
        "holds-lock-across-await",
        "unsync-shared-mutation",
        "state-reentry",
        "concurrent-entry",
        "unbounded-channel",
        "blocking-in-async",
        "unbounded-buffer-alloc",
        "resource-lease-unbounded",
        "auth-boundary-check",
        "subprocess-exec",
        "storage-state-mutation",
        "unchecked-lowering-escape",
        "init-escape-boundary",
        "continuation-reentry-boundary",
        "cross-module-ssxi-trust",
        "compiler-self-cert-annotation",
        "debug-only-admission-guard",
    ] {
        if rel_lc == direct || rel_lc.replace('_', "-") == direct {
            record(
                direct,
                &edge.path,
                edge.line,
                &edge.src,
                format!(
                    "explicit ASP Open EDB edge `{}` -> `{}`",
                    edge.relation, edge.dst
                ),
            );
        }
    }

    if matches_any_stem(
        &dst_lc,
        &[
            "exists",
            "is_file",
            "check_",
            "can_",
            "verify_",
            "has_permission",
            "balance",
            "quota",
            "stat",
        ],
    ) || rel_lc == "checks"
        || rel_lc == "guards"
    {
        file_acc
            .entry(edge.path.clone())
            .or_default()
            .note_check(edge.line, &edge.dst);
    }

    if matches_any_stem(
        &dst_lc,
        &[
            "write",
            "remove",
            "unlink",
            "rename",
            "set_",
            "update_",
            "debit",
            "withdraw",
            "deduct",
            "transfer",
            "delete",
            "commit_state",
        ],
    ) || rel_lc == "mutates"
        || rel_lc == "writes"
    {
        let acc = file_acc.entry(edge.path.clone()).or_default();
        acc.note_mutate(edge.line, &edge.dst);
        if rel_lc == "mutates" || rel_lc == "writes" || dst_lc.contains("state") {
            acc.note_state_write(edge.line, &edge.dst);
        }
    }

    if matches_any_stem(
        &dst_lc,
        &[
            ".lock",
            "::lock",
            "write_lock",
            "read_lock",
            "acquire_lock",
            "mutex",
            "rwlock",
        ],
    ) || rel_lc == "acquires_lock"
        || rel_lc == "holds_lock"
    {
        file_acc
            .entry(edge.path.clone())
            .or_default()
            .note_lock(edge.line, &edge.dst);
    }

    if rel_lc == "awaits" || dst_lc.contains("await") || src_lc.contains("async") {
        file_acc
            .entry(edge.path.clone())
            .or_default()
            .note_async(edge.line, &edge.dst);
    }

    if rel_lc == "spawns"
        || dst_lc.contains("tokio::spawn")
        || dst_lc.contains("thread::spawn")
        || dst_lc.contains("spawn_blocking")
    {
        record(
            "concurrent-entry",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB concurrent spawn `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if rel_lc == "mutates_shared" || rel_lc == "unsync_write" {
        record(
            "unsync-shared-mutation",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB shared mutation `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if rel_lc == "external_call" || dst_lc.contains("callback") || dst_lc.contains("reentrant") {
        file_acc
            .entry(edge.path.clone())
            .or_default()
            .note_external_call(edge.line, &edge.dst);
    }

    if dst_lc.contains("unbounded_channel") || dst_lc.contains("mpsc::unbounded") {
        record(
            "unbounded-channel",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB unbounded channel `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if dst_lc.contains("thread::sleep") || dst_lc.contains("std::thread::sleep") {
        record(
            "blocking-in-async",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB blocking sleep `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if dst_lc.contains("read_to_end") || dst_lc.contains("read_to_string") {
        record(
            "unbounded-buffer-alloc",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB unbounded buffer read `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if matches_any_stem(
        &dst_lc,
        &[
            "verify_token",
            "check_token",
            "validate_nonce",
            "authorize",
            "bearer",
        ],
    ) {
        record(
            "auth-boundary-check",
            &edge.path,
            edge.line,
            &edge.src,
            format!("ASP Open EDB auth boundary `{}` -> `{}`", edge.src, edge.dst),
        );
    }

    if matches_any_stem(
        &dst_lc,
        &["command::new", "exec.command", "open-process", "sh -c"],
    ) {
        record(
            "subprocess-exec",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB subprocess spawn `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if matches_any_stem(&dst_lc, &["wal_append", "cas_put", "fsync", "sqlite"]) {
        record(
            "storage-state-mutation",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB durable storage mutation `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }
}

fn matches_any_stem(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}
