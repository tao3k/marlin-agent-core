// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Polyglot bounded source-signal extractor for clean-repository `focusPaths`
//! so DE `auto-signal` activates matching verification modules even when AST
//! call-graph edges for a target language (e.g. Go) are sparse.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::open_edb::{OpenEdbReviewSummary, OpenEdbSignalEvidence};

const MAX_FOCUS_FILES: usize = 32;
const MAX_FOCUS_FILE_BYTES: u64 = 256 * 1024;
const MAX_FOCUS_EVIDENCE_ITEMS: usize = 32;

/// Enrich an [`OpenEdbReviewSummary`] with bounded source-level concurrency,
/// defensive-swallow, subprocess, storage, and auth-boundary signals scanned
/// directly from validated repo-relative `focus_paths`.
pub(super) fn enrich_summary_from_focus_paths(
    summary: &mut OpenEdbReviewSummary,
    repo_root: &Path,
    focus_paths: &[String],
) {
    let Ok(repo_canon) = fs::canonicalize(repo_root) else {
        return;
    };
    let mut existing_signals: BTreeSet<String> = summary.signals.iter().cloned().collect();
    for rel in focus_paths.iter().take(MAX_FOCUS_FILES) {
        let trimmed = rel.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('/')
            || trimmed.contains('\\')
            || trimmed.contains("..")
        {
            continue;
        }
        let full = repo_root.join(trimmed);
        let Ok(meta) = fs::symlink_metadata(&full) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_FOCUS_FILE_BYTES {
            continue;
        }
        let Ok(canon) = fs::canonicalize(&full) else {
            continue;
        };
        if !canon.starts_with(&repo_canon) {
            continue;
        }
        let Ok(src) = fs::read_to_string(&canon) else {
            continue;
        };
        scan_focus_file_source(trimmed, &src, summary, &mut existing_signals);
    }
    summary.signals = existing_signals.into_iter().collect();
}

fn scan_focus_file_source(
    rel_path: &str,
    src: &str,
    summary: &mut OpenEdbReviewSummary,
    signals: &mut BTreeSet<String>,
) {
    let mut has_check: Option<(usize, &str)> = None;
    let mut has_mutate: Option<(usize, &str)> = None;
    let mut has_lock: Option<(usize, &str)> = None;
    let mut has_sleep_or_await: Option<(usize, &str)> = None;

    let is_scheme = rel_path.ends_with(".ss") || rel_path.ends_with(".scm");
    for (idx, line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let t = line.trim();
        if t.is_empty()
            || (!is_scheme && (t.starts_with("//") || t.starts_with('#')))
            || (is_scheme && t.starts_with(';'))
        {
            continue;
        }
        let lower = t.to_ascii_lowercase();

        if is_scheme {
            if t.contains("##unchecked-structure-ref")
                || t.contains("##unchecked-structure-set!")
                || t.contains("(declare (not safe))")
                || t.contains("IRCallUnchecked")
                || t.contains("##structure-ref")
                || t.contains("##structure-set!")
            {
                record_focus_signal(
                    summary,
                    signals,
                    "unchecked-lowering-escape",
                    rel_path,
                    line_no,
                    "unchecked_lowering",
                    "focusPath Scheme unchecked Gambit lowering / not-safe boundary",
                );
            }
            if t.contains("ir-lazy-bind!")
                || t.contains("##make-structure")
                || t.contains("make-object")
                || t.contains("rebind:")
                || t.contains("protected:")
            {
                record_focus_signal(
                    summary,
                    signals,
                    "init-escape-boundary",
                    rel_path,
                    line_no,
                    "init_escape",
                    "focusPath Scheme object construction / lazy / rebind initializer boundary",
                );
            }
            if t.contains("call/cc")
                || t.contains("call-with-current-continuation")
                || t.contains("dynamic-wind")
            {
                record_focus_signal(
                    summary,
                    signals,
                    "continuation-reentry-boundary",
                    rel_path,
                    line_no,
                    "continuation_reentry",
                    "focusPath Scheme continuation capture / reentry boundary",
                );
            }
            if t.contains("ir-read-ssxi")
                || t.contains("ir-write-ssxi")
                || lower.contains(".ssxi")
                || lower.contains("ssxi")
            {
                record_focus_signal(
                    summary,
                    signals,
                    "cross-module-ssxi-trust",
                    rel_path,
                    line_no,
                    "ssxi_trust",
                    "focusPath Scheme cross-module SSXI optimizer metadata boundary",
                );
            }
            if t.contains("@unsafe") || t.contains("@effect") || t.contains("@type-assert") {
                record_focus_signal(
                    summary,
                    signals,
                    "compiler-self-cert-annotation",
                    rel_path,
                    line_no,
                    "compiler_escape_hatch",
                    "focusPath Scheme compiler escape-hatch annotation (@unsafe/@effect/@type-assert)",
                );
            }
            if t.contains("(with-debug") {
                record_focus_signal(
                    summary,
                    signals,
                    "debug-only-admission-guard",
                    rel_path,
                    line_no,
                    "with_debug_guard",
                    "focusPath Scheme with-debug conditional guard boundary",
                );
            }
            if t.contains("(with-catch") || t.contains("(ignore-errors") {
                record_focus_signal(
                    summary,
                    signals,
                    "defensive-swallow-candidate",
                    rel_path,
                    line_no,
                    "scheme_catch",
                    "focusPath Scheme with-catch / ignore-errors boundary",
                );
            }
        }

        if t.contains("go func(")
            || t.contains("tokio::spawn")
            || t.contains("thread::spawn")
            || t.contains("spawn_blocking")
            || t.contains("Promise.all(")
            || t.contains("threading.Thread(")
            || t.contains("asyncio.create_task(")
        {
            record_focus_signal(
                summary,
                signals,
                "concurrent-entry",
                rel_path,
                line_no,
                "concurrent_spawn",
                "focusPath concurrent goroutine/task spawn",
            );
        }
        if t.contains("sync.Mutex")
            || t.contains("sync.RWMutex")
            || t.contains(".Lock()")
            || t.contains(".lock()")
            || t.contains("RwLock")
            || t.contains("threading.Lock(")
            || t.contains("asyncio.Lock(")
            || t.contains("pthread_mutex_lock(")
        {
            has_lock.get_or_insert((line_no, "lock"));
        }
        if t.contains("time.Sleep(")
            || t.contains("thread::sleep(")
            || t.contains("time.sleep(")
            || t.contains(".await")
            || t.contains("await ")
        {
            has_sleep_or_await.get_or_insert((line_no, "sleep_or_await"));
            if t.contains("time.Sleep(") || t.contains("thread::sleep(") || t.contains("time.sleep(") {
                record_focus_signal(
                    summary,
                    signals,
                    "blocking-in-async",
                    rel_path,
                    line_no,
                    "blocking_sleep",
                    "focusPath blocking sleep inside worker/goroutine",
                );
            }
        }
        if t.contains("exec.Command")
            || t.contains("Command::new")
            || t.contains("open-process")
            || t.contains("subprocess.")
            || t.contains("spawnSync(")
            || t.contains("execFileSync(")
            || t.contains("Bun.spawn(")
        {
            record_focus_signal(
                summary,
                signals,
                "subprocess-exec",
                rel_path,
                line_no,
                "subprocess",
                "focusPath external subprocess execution",
            );
        }
        if t.contains("io.ReadAll(")
            || t.contains("ioutil.ReadAll(")
            || t.contains("read_to_end(")
            || t.contains("read_to_string(")
            || t.contains("readFileSync(")
            || t.contains(".read_text(")
            || t.contains("malloc(")
            || t.contains("realloc(")
            || t.contains("memcpy(")
            || t.contains("strcpy(")
            || t.contains("sprintf(")
        {
            record_focus_signal(
                summary,
                signals,
                "unbounded-buffer-alloc",
                rel_path,
                line_no,
                "unbounded_read",
                "focusPath unbounded buffer/heap allocation or raw memory copy",
            );
        }
        if t.contains("TransactionContext(")
            || t.contains(".Rollback()")
            || t.contains(".Commit()")
            || t.contains("MetaStore")
            || lower.contains("sqlite")
        {
            record_focus_signal(
                summary,
                signals,
                "storage-state-mutation",
                rel_path,
                line_no,
                "storage_tx",
                "focusPath transactional storage/metadata operation",
            );
        }
        if t.contains("os.Stat(")
            || t.contains("storage.GetInfo(")
            || t.contains(".exists()")
            || t.contains("existsSync(")
        {
            has_check.get_or_insert((line_no, "check"));
        }
        if t.contains("os.Create(")
            || t.contains("os.RemoveAll(")
            || t.contains("storage.Remove(")
            || t.contains("nixBuilder(")
            || t.contains("nix2container.Load(")
            || t.contains("writeFileSync(")
            || t.contains("unlinkSync(")
            || t.contains(".write_text(")
        {
            has_mutate.get_or_insert((line_no, "mutate"));
        }
        if (t.contains("defer func()")
            || t.contains("unwrap_or_default()")
            || t.contains("recover()")
            || t.starts_with("except ")
            || t == "except:"
            || t.contains("catch (")
            || t.contains("catch {"))
            || (t.contains("cerr :=") && t.contains("Close()"))
        {
            record_focus_signal(
                summary,
                signals,
                "defensive-swallow-candidate",
                rel_path,
                line_no,
                "error_swallow_surface",
                "focusPath deferred close/rollback or fallback error-handling boundary",
            );
        }
        if lower.contains("dockerconfig")
            || lower.contains("credential")
            || lower.contains("bearer")
            || lower.contains("authorize")
        {
            record_focus_signal(
                summary,
                signals,
                "auth-boundary-check",
                rel_path,
                line_no,
                "auth_boundary",
                "focusPath credential/authorization boundary",
            );
        }
    }

    if let (Some((c_line, _)), Some((m_line, _))) = (has_check, has_mutate) {
        record_focus_signal(
            summary,
            signals,
            "toctou-check-mutate",
            rel_path,
            c_line,
            "check_then_mutate",
            &format!("focusPath check (L{c_line}) paired with state/fs mutation (L{m_line})"),
        );
    }
    if let (Some((l_line, _)), Some((a_line, _))) = (has_lock, has_sleep_or_await) {
        record_focus_signal(
            summary,
            signals,
            "holds-lock-across-await",
            rel_path,
            l_line,
            "lock_and_blocking",
            &format!("focusPath mutex/lock (L{l_line}) co-occurs with sleep/await (L{a_line})"),
        );
    }
}

fn record_focus_signal(
    summary: &mut OpenEdbReviewSummary,
    signals: &mut BTreeSet<String>,
    signal: &str,
    file: &str,
    line: usize,
    symbol: &str,
    detail: &str,
) {
    signals.insert(signal.to_owned());
    if summary.evidence.len() >= MAX_FOCUS_EVIDENCE_ITEMS {
        return;
    }
    let duplicate = summary
        .evidence
        .iter()
        .any(|e| e.signal == signal && e.file == file && e.symbol == symbol);
    if !duplicate {
        summary.evidence.push(OpenEdbSignalEvidence {
            signal: signal.to_owned(),
            file: file.to_owned(),
            line,
            symbol: symbol.to_owned(),
            detail: detail.to_owned(),
        });
    }
}
