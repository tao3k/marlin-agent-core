// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! High-performance Rust-owned filesystem, ASP resident search (`consult-ripgrep`),
//! AST symbol index (`consult-imenu`), and project discovery (`fs:ls`,
//! `fs:project-files`, `fs:grep`, `fs:imenu`, `fs:projects`, `fs:read`) over
//! native HTTP/2 gRPC (`ProjectionQueryService::QueryProjectGraph`).
//!
//! Zero external `rg` subprocess spawning: `fs:grep` and `fs:imenu` run directly
//! in-process against ASP's resident zero-copy mmap `WorkspaceSearchIndex`
//! (3-byte trigram posting lists + SIMD `memchr::memmem` + `regex::Regex` +
//! in-RAM Tantivy BM25 + AST Symbol Extractor), shared with `WorkspaceHelmSearchBridge`.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering as AtomicOrdering},
    },
    time::{Duration, UNIX_EPOCH},
};

use agent_semantic_search::{WorkspaceIndexConfig, WorkspaceSearchIndex, WorkspaceSearchQuery};
use serde::{Deserialize, Serialize};

use crate::wire::marlin::projection::v1::{GraphRecordView, GraphVisibleSurface};

use super::bridge_framework::{PackageBridge, SwrCache};
use super::config::{ParsedHelmQuery, default_snapshot_path};

/// Unified `PackageBridge` adapter for the `fs:*` namespace (files, ASP
/// Trigram+Tantivy grep, AST Imenu symbols, projects, and persistent TOML
/// Emacs bookmarks).
#[derive(Clone, Debug)]
pub struct FsPackageBridge {
    workspace_root: PathBuf,
}

impl FsPackageBridge {
    pub fn new(workspace_root: PathBuf) -> Self {
        Self { workspace_root }
    }
}

#[tonic::async_trait]
impl PackageBridge for FsPackageBridge {
    fn namespace(&self) -> &'static str {
        "fs"
    }

    fn owner_id(&self) -> &'static str {
        "marlin.fs"
    }

    async fn query(
        &self,
        _verb: &str,
        _arg: Option<&str>,
        raw_query: &str,
    ) -> Result<Vec<GraphRecordView>, String> {
        query_fs_records(raw_query, &self.workspace_root)
            .unwrap_or_else(|| Err(format!("unsupported fs query: {raw_query}")))
    }
}

const MAX_DIR_ENTRIES: usize = 512;
const MAX_PROJECT_FILES: usize = 8192;
const MAX_SERVER_FILTER_RESULTS: usize = 256;
const MAX_GREP_HITS: usize = 200;
const MAX_IMENU_HITS: usize = 200;
const MAX_READ_BYTES: usize = 256 * 1024;
const MAX_RESIDENT_SEARCH_INDEXES: usize = 16;
const MAX_GIT_LS_FILES_BYTES: usize = 4 * 1024 * 1024;
const MAX_BOOKMARK_STORE_BYTES: u64 = 256 * 1024;
const PROJECT_INDEX_TTL: Duration = Duration::from_secs(5);
const KNOWN_PROJECTS_TTL: Duration = Duration::from_secs(15);

static BOOKMARK_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".jj",
    "target",
    "node_modules",
    ".gerbil",
    ".cache",
    ".devenv",
    ".direnv",
    "dist",
    "build",
    "__pycache__",
];

#[derive(Clone, Debug)]
struct IndexedProjectFile {
    rel_path: String,
    rel_lower: String,
    abs_path: String,
}

#[derive(Clone, Debug)]
struct DiscoveredProject {
    name: String,
    path: String,
    vcs: &'static str,
}

static PROJECT_INDEX_SWR: OnceLock<SwrCache<PathBuf, Arc<Vec<IndexedProjectFile>>>> =
    OnceLock::new();
static KNOWN_PROJECTS_SWR: OnceLock<SwrCache<PathBuf, Arc<Vec<DiscoveredProject>>>> =
    OnceLock::new();
static RESIDENT_SEARCH_INDEXES: OnceLock<Mutex<HashMap<PathBuf, Arc<WorkspaceSearchIndex>>>> =
    OnceLock::new();

fn project_swr_cache() -> &'static SwrCache<PathBuf, Arc<Vec<IndexedProjectFile>>> {
    PROJECT_INDEX_SWR.get_or_init(|| SwrCache::new(PROJECT_INDEX_TTL))
}

fn known_projects_swr_cache() -> &'static SwrCache<PathBuf, Arc<Vec<DiscoveredProject>>> {
    KNOWN_PROJECTS_SWR.get_or_init(|| SwrCache::new(KNOWN_PROJECTS_TTL))
}

fn resident_search_indexes() -> &'static Mutex<HashMap<PathBuf, Arc<WorkspaceSearchIndex>>> {
    RESIDENT_SEARCH_INDEXES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn insert_bounded_search_index(
    guard: &mut HashMap<PathBuf, Arc<WorkspaceSearchIndex>>,
    canon: PathBuf,
    idx: Arc<WorkspaceSearchIndex>,
) {
    if !guard.contains_key(&canon)
        && guard.len() >= MAX_RESIDENT_SEARCH_INDEXES
        && let Some(evict_key) = guard.keys().next().cloned()
    {
        guard.remove(&evict_key);
    }
    guard.insert(canon, idx);
}

/// Registers an already-opened resident `WorkspaceSearchIndex` (e.g. from
/// `WorkspaceHelmSearchBridge`) so Helm, `consult-ripgrep`, and `consult-imenu`
/// share one zero-copy mmap + in-RAM Tantivy BM25 index with zero duplication.
pub(crate) fn register_resident_search_index(root: PathBuf, idx: Arc<WorkspaceSearchIndex>) {
    let canon = canonical_or_self(&root);
    if let Ok(mut guard) = resident_search_indexes().lock() {
        insert_bounded_search_index(&mut guard, canon, idx);
    }
}

fn load_or_open_search_index(root: &Path) -> Arc<WorkspaceSearchIndex> {
    let canon = canonical_or_self(root);
    if let Ok(guard) = resident_search_indexes().lock()
        && let Some(existing) = guard.get(&canon)
    {
        return Arc::clone(existing);
    }
    let snapshot_path = default_snapshot_path(&canon);
    let idx = Arc::new(WorkspaceSearchIndex::open_or_build_cached(
        &canon,
        &snapshot_path,
        WorkspaceIndexConfig::default(),
    ));
    if let Ok(mut guard) = resident_search_indexes().lock() {
        insert_bounded_search_index(&mut guard, canon, Arc::clone(&idx));
    }
    idx
}

/// Handles `fs:ls[@dir]`, `fs:project-files[!][@root][?q=<orderless>]`,
/// `fs:grep[@root]?q=<pattern>`, `fs:imenu[@root][?q=<sym>]`, `fs:projects[@root]`,
/// and `fs:read@<path>` queries against the live host workspace rooted at `default_root`.
pub fn query_fs_records(
    query: &str,
    default_root: &Path,
) -> Option<Result<Vec<GraphRecordView>, String>> {
    let q = query.trim();
    if let Some(rest) = q.strip_prefix("fs:ls") {
        let arg = rest.strip_prefix('@').map(str::trim).unwrap_or("");
        return Some(list_directory_records(arg, default_root));
    }
    if let Some(rest) = q.strip_prefix("fs:project-files") {
        let (force_refresh, after_bang) = match rest.strip_prefix('!') {
            Some(r) => (true, r),
            None => (false, rest),
        };
        let (root_part, filter_query) = match after_bang.split_once("?q=") {
            Some((r, fq)) => (r, Some(fq.trim())),
            None => (after_bang, None),
        };
        let arg = root_part.strip_prefix('@').map(str::trim).unwrap_or("");
        return Some(list_project_file_records(
            arg,
            default_root,
            force_refresh,
            filter_query.filter(|s| !s.is_empty()),
        ));
    }
    if let Some(rest) = q.strip_prefix("fs:grep") {
        let (root_part, pattern) = match rest.split_once("?q=") {
            Some((r, pat)) => (r, pat.trim()),
            None => (rest, ""),
        };
        let arg = root_part.strip_prefix('@').map(str::trim).unwrap_or("");
        return Some(grep_project_records(arg, default_root, pattern));
    }
    if let Some(rest) = q.strip_prefix("fs:imenu") {
        let (root_part, pattern) = match rest.split_once("?q=") {
            Some((r, pat)) => (r, pat.trim()),
            None => (rest, ""),
        };
        let arg = root_part.strip_prefix('@').map(str::trim).unwrap_or("");
        return Some(imenu_symbol_records(arg, default_root, pattern));
    }
    if let Some(rest) = q.strip_prefix("fs:projects") {
        let (force_refresh, after_bang) = match rest.strip_prefix('!') {
            Some(r) => (true, r),
            None => (false, rest),
        };
        let arg = after_bang.strip_prefix('@').map(str::trim).unwrap_or("");
        return Some(list_known_project_records(arg, default_root, force_refresh));
    }
    if q == "fs:bookmarks" {
        return Some(list_bookmark_records(&default_bookmarks_path(), default_root));
    }
    if let Some(spec) = q.strip_prefix("fs:bookmark-set@") {
        return Some(set_bookmark_record(
            &default_bookmarks_path(),
            spec.trim(),
            default_root,
        ));
    }
    if let Some(name) = q.strip_prefix("fs:bookmark-del@") {
        return Some(delete_bookmark_record(
            &default_bookmarks_path(),
            name.trim(),
            default_root,
        ));
    }
    if let Some(path_arg) = q.strip_prefix("fs:read@") {
        return Some(read_file_record(path_arg.trim(), default_root));
    }
    None
}

fn confine_workspace_path(raw: &str, default_root: &Path) -> Result<PathBuf, String> {
    let canon_root = fs::canonicalize(default_root).map_err(|err| {
        format!(
            "canonicalize workspace root {}: {err}",
            default_root.display()
        )
    })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(canon_root);
    }
    if trimmed.chars().any(char::is_control) {
        return Err("workspace path contains forbidden control characters".to_owned());
    }
    if trimmed == "~" || trimmed.starts_with("~/") {
        return Err("workspace path refuses home-directory expansion outside workspace root".to_owned());
    }
    if trimmed.contains('\\') {
        return Err("workspace path refuses backslash separators".to_owned());
    }
    let p = Path::new(trimmed);
    if !p.is_absolute()
        && p.components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(format!(
            "workspace path {trimmed:?} refuses parent-directory traversal"
        ));
    }
    let candidate = if p.is_absolute() {
        p.to_path_buf()
    } else {
        canon_root.join(p)
    };
    if let Ok(lmeta) = fs::symlink_metadata(&candidate)
        && lmeta.file_type().is_symlink()
    {
        return Err(format!(
            "workspace path {} refuses symlink target",
            candidate.display()
        ));
    }
    let canon_target = fs::canonicalize(&candidate)
        .map_err(|err| format!("resolve workspace path {}: {err}", candidate.display()))?;
    if !canon_target.starts_with(&canon_root) {
        return Err(format!(
            "workspace path {} escapes authorized root {}",
            canon_target.display(),
            canon_root.display()
        ));
    }
    Ok(canon_target)
}

fn canonical_or_self(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn discover_project_root_within(start: &Path, boundary_root: &Path) -> PathBuf {
    let base = canonical_or_self(start);
    let boundary = canonical_or_self(boundary_root);
    let mut cur = base.as_path();
    loop {
        if cur.join(".git").exists() || cur.join(".jj").is_dir() {
            return cur.to_path_buf();
        }
        if cur == boundary.as_path() {
            return base;
        }
        match cur.parent() {
            Some(p) if p != cur && p.starts_with(&boundary) => cur = p,
            _ => return base,
        }
    }
}

fn detect_vcs_kind(dir: &Path) -> Option<&'static str> {
    let has_git = dir.join(".git").exists();
    let has_jj = dir.join(".jj").is_dir();
    match (has_jj, has_git) {
        (true, true) => Some("jj+git"),
        (true, false) => Some("jj"),
        (false, true) => Some("git"),
        (false, false) => None,
    }
}

/// Zero-allocation ASCII case-insensitive comparison for fast directory sorting.
fn cmp_ignore_ascii_case(a: &str, b: &str) -> Ordering {
    for (ba, bb) in a.bytes().zip(b.bytes()) {
        let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn list_directory_records(
    raw_dir: &str,
    default_root: &Path,
) -> Result<Vec<GraphRecordView>, String> {
    let canon_root = fs::canonicalize(default_root).map_err(|err| {
        format!(
            "canonicalize workspace root {}: {err}",
            default_root.display()
        )
    })?;
    let dir = confine_workspace_path(raw_dir, default_root)?;
    let read_dir =
        fs::read_dir(&dir).map_err(|err| format!("read directory {}: {err}", dir.display()))?;

    let parent = dir
        .parent()
        .filter(|p| p.starts_with(&canon_root))
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| canon_root.display().to_string());
    let root_str = canon_root.display().to_string();

    let mut meta_facets = HashMap::with_capacity(4);
    meta_facets.insert("dir".to_owned(), dir.display().to_string());
    meta_facets.insert("parent".to_owned(), parent);
    meta_facets.insert("home".to_owned(), root_str.clone());
    meta_facets.insert("workspace_root".to_owned(), root_str);

    let mut records = vec![GraphRecordView {
        record_id: "fs.meta".to_owned(),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: "fs.meta".to_owned(),
        title: dir.display().to_string(),
        summary: "Live directory listing".to_owned(),
        source_path: Some(dir.display().to_string()),
        start_line: None,
        end_line: None,
        facets: meta_facets,
    }];

    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            dirs.push((name, path));
        } else if ft.is_file() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let size = meta.len();
            let mod_unix = match meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()) {
                Some(d) => d.as_secs(),
                None => 0,
            };
            files.push((name, path, size, mod_unix));
        }
    }
    dirs.sort_by(|a, b| cmp_ignore_ascii_case(&a.0, &b.0));
    files.sort_by(|a, b| cmp_ignore_ascii_case(&a.0, &b.0));

    for (name, path) in dirs.into_iter().take(MAX_DIR_ENTRIES / 2) {
        let path_str = path.display().to_string();
        let mut facets = HashMap::with_capacity(3);
        facets.insert("name".to_owned(), format!("{name}/"));
        facets.insert("path".to_owned(), path_str.clone());
        facets.insert("is_dir".to_owned(), "true".to_owned());
        records.push(GraphRecordView {
            record_id: format!("fs.dir:{name}"),
            surface: GraphVisibleSurface::Workspace as i32,
            kind: "fs.dir".to_owned(),
            title: format!("{name}/"),
            summary: "dir".to_owned(),
            source_path: Some(path_str),
            start_line: None,
            end_line: None,
            facets,
        });
    }

    let remaining = MAX_DIR_ENTRIES.saturating_sub(records.len());
    for (name, path, size, mod_unix) in files.into_iter().take(remaining) {
        let path_str = path.display().to_string();
        let mut facets = HashMap::with_capacity(5);
        facets.insert("name".to_owned(), name.clone());
        facets.insert("path".to_owned(), path_str.clone());
        facets.insert("is_dir".to_owned(), "false".to_owned());
        facets.insert("size".to_owned(), size.to_string());
        facets.insert("mod_unix".to_owned(), mod_unix.to_string());
        records.push(GraphRecordView {
            record_id: format!("fs.file:{name}"),
            surface: GraphVisibleSurface::Workspace as i32,
            kind: "fs.file".to_owned(),
            title: name,
            summary: format_bytes(size),
            source_path: Some(path_str),
            start_line: None,
            end_line: None,
            facets,
        });
    }

    Ok(records)
}

fn capture_bounded_git_stdout(cmd: &mut Command, max_bytes: usize) -> Option<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let mut buf = Vec::with_capacity(4096);
    let limit = (max_bytes as u64).saturating_add(1);
    let read_res = stdout.by_ref().take(limit).read_to_end(&mut buf);
    if buf.len() > max_bytes {
        drop(child.kill());
        drop(child.wait());
        return None;
    }
    let status = child.wait().ok()?;
    if read_res.is_err() || !status.success() {
        return None;
    }
    Some(buf)
}

/// Fast VCS-native file enumeration (`git ls-files --cached --others --exclude-standard -z`)
/// executed with scrubbed environment and disabled repo-local command hooks
/// (`core.fsmonitor=false`, `core.hooksPath=/dev/null`, `protocol.ext.allow=never`).
fn scan_project_files_git(root: &Path) -> Option<Vec<IndexedProjectFile>> {
    if !root.join(".git").exists() {
        return None;
    }
    let safe_path = std::env::var_os("PATH")
        .unwrap_or_else(|| std::ffi::OsString::from("/usr/bin:/bin:/opt/homebrew/bin"));
    let mut cmd = Command::new("git");
    cmd.env_clear()
        .env("PATH", safe_path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(root)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "protocol.ext.allow=never",
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ]);
    let stdout = capture_bounded_git_stdout(&mut cmd, MAX_GIT_LS_FILES_BYTES)?;
    let root_prefix = {
        let s = root.to_string_lossy();
        let trimmed = s.trim_end_matches('/');
        format!("{trimmed}/")
    };
    let mut files = Vec::with_capacity(1024);
    for raw in stdout.split(|&b| b == 0) {
        if raw.is_empty() {
            continue;
        }
        let rel = String::from_utf8_lossy(raw).into_owned();
        let rel_lower = rel.to_lowercase();
        let abs = format!("{root_prefix}{rel}");
        files.push(IndexedProjectFile {
            rel_path: rel,
            rel_lower,
            abs_path: abs,
        });
        if files.len() >= MAX_PROJECT_FILES {
            break;
        }
    }
    files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Some(files)
}

/// Fallback filesystem walker for non-Git workspaces (zero extra `stat()` syscalls).
fn scan_project_files_walk(root: &Path) -> Vec<IndexedProjectFile> {
    let mut stack = vec![root.to_path_buf()];
    let mut collected = Vec::with_capacity(512);
    while let Some(dir) = stack.pop() {
        if collected.len() >= MAX_PROJECT_FILES {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs = Vec::new();
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if IGNORED_DIRS.contains(&name.as_str()) {
                    continue;
                }
                subdirs.push(path);
            } else if ft.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let rel_lower = rel.to_lowercase();
                collected.push(IndexedProjectFile {
                    rel_path: rel,
                    rel_lower,
                    abs_path: path.display().to_string(),
                });
                if collected.len() >= MAX_PROJECT_FILES {
                    break;
                }
            }
        }
        subdirs.sort();
        for sd in subdirs.into_iter().rev() {
            stack.push(sd);
        }
    }
    collected.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    collected
}

fn scan_project_index_arc(root: &Path) -> Arc<Vec<IndexedProjectFile>> {
    Arc::new(scan_project_files_git(root).unwrap_or_else(|| scan_project_files_walk(root)))
}

fn load_or_refresh_project_index(root: &Path, force_refresh: bool) -> Arc<Vec<IndexedProjectFile>> {
    project_swr_cache().get_or_load_sync(
        root.to_path_buf(),
        force_refresh,
        || scan_project_index_arc(root),
        |dir| scan_project_index_arc(&dir),
    )
}

/// Server-side Rust Orderless filter over the pre-lowercased project index using
/// Rust stdlib's SIMD/Two-Way `str::contains` (supports out-of-order tokens,
/// `!neg` exclusion, and prefix-first ranking with zero per-item allocations).
fn filter_project_files_orderless<'a>(
    files: &'a [IndexedProjectFile],
    query: &str,
    limit: usize,
) -> Vec<&'a IndexedProjectFile> {
    let q_lower = query.trim().to_lowercase();
    let tokens: Vec<(bool, &str)> = q_lower
        .split_whitespace()
        .map(|raw| {
            if let Some(neg) = raw.strip_prefix('!')
                && !neg.is_empty()
            {
                (true, neg)
            } else {
                (false, raw)
            }
        })
        .collect();
    if tokens.is_empty() {
        return files.iter().take(limit).collect();
    }
    let mut tier0 = Vec::new();
    let mut tier1 = Vec::new();
    for f in files {
        let mut matched = true;
        let mut has_prefix = false;
        for &(neg, tok) in &tokens {
            let hit = f.rel_lower.contains(tok);
            if neg {
                if hit {
                    matched = false;
                    break;
                }
            } else if !hit {
                matched = false;
                break;
            } else if f.rel_lower.starts_with(tok) {
                has_prefix = true;
            }
        }
        if !matched {
            continue;
        }
        if has_prefix {
            tier0.push(f);
        } else {
            tier1.push(f);
        }
    }
    tier0.truncate(limit);
    let rem = limit.saturating_sub(tier0.len());
    tier0.extend(tier1.into_iter().take(rem));
    tier0
}

fn list_project_file_records(
    raw_root: &str,
    default_root: &Path,
    force_refresh: bool,
    filter_query: Option<&str>,
) -> Result<Vec<GraphRecordView>, String> {
    let base = confine_workspace_path(raw_root, default_root)?;
    let root = discover_project_root_within(&base, default_root);
    let indexed = load_or_refresh_project_index(&root, force_refresh);

    let mut meta_facets = HashMap::with_capacity(2);
    meta_facets.insert("root".to_owned(), root.display().to_string());
    meta_facets.insert("total".to_owned(), indexed.len().to_string());

    let selected: Vec<&IndexedProjectFile> = match filter_query {
        Some(q) => filter_project_files_orderless(&indexed, q, MAX_SERVER_FILTER_RESULTS),
        None => indexed.iter().collect(),
    };

    let mut records = Vec::with_capacity(selected.len() + 1);
    records.push(GraphRecordView {
        record_id: "fs.project_meta".to_owned(),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: "fs.project_meta".to_owned(),
        title: root.display().to_string(),
        summary: format!("{} files", indexed.len()),
        source_path: Some(root.display().to_string()),
        start_line: None,
        end_line: None,
        facets: meta_facets,
    });

    for item in selected {
        let mut facets = HashMap::with_capacity(2);
        facets.insert("rel_path".to_owned(), item.rel_path.clone());
        facets.insert("path".to_owned(), item.abs_path.clone());
        records.push(GraphRecordView {
            record_id: format!("fs.pf:{}", item.rel_path),
            surface: GraphVisibleSurface::Workspace as i32,
            kind: "fs.project_file".to_owned(),
            title: item.rel_path.clone(),
            summary: String::new(),
            source_path: Some(item.abs_path.clone()),
            start_line: None,
            end_line: None,
            facets,
        });
    }

    Ok(records)
}

/// Live Doom Emacs `consult-ripgrep` (`fs:grep[@root]?q=<pattern>`) executed
/// 100% in-process against ASP's resident zero-copy mmap `WorkspaceSearchIndex`
/// (Trigram + SIMD `memchr::memmem` + `regex::Regex` + in-RAM Tantivy BM25) —
/// ZERO external `rg` subprocess overhead!
fn grep_project_records(
    raw_root: &str,
    default_root: &Path,
    pattern: &str,
) -> Result<Vec<GraphRecordView>, String> {
    let base = confine_workspace_path(raw_root, default_root)?;
    let root = discover_project_root_within(&base, default_root);

    let mut meta_facets = HashMap::with_capacity(4);
    meta_facets.insert("root".to_owned(), root.display().to_string());
    meta_facets.insert("query".to_owned(), pattern.to_owned());
    meta_facets.insert("engine".to_owned(), "asp-trigram+tantivy".to_owned());

    if pattern.is_empty() {
        return Ok(vec![GraphRecordView {
            record_id: "fs.grep_meta".to_owned(),
            surface: GraphVisibleSurface::Workspace as i32,
            kind: "fs.grep_meta".to_owned(),
            title: root.display().to_string(),
            summary: "consult-ripgrep (ASP Trigram + Tantivy BM25)".to_owned(),
            source_path: Some(root.display().to_string()),
            start_line: None,
            end_line: None,
            facets: meta_facets,
        }]);
    }

    let idx = load_or_open_search_index(&root);
    let parsed = ParsedHelmQuery::parse(pattern);
    let report = idx.query(&WorkspaceSearchQuery {
        pattern: &parsed.pattern,
        languages: &parsed.languages,
        documents: &parsed.documents,
        path_prefix: parsed.path_prefix.as_deref(),
        extension: parsed.extension.as_deref(),
        symbol: parsed.symbol.as_deref(),
        graph_target: parsed.graph_target.as_deref(),
        max_hits: 64,
        context_radius: 0,
    });
    meta_facets.insert("elapsed_us".to_owned(), report.elapsed_micros.to_string());

    let mut records = Vec::with_capacity(report.hits.len().saturating_mul(2) + 1);
    records.push(GraphRecordView {
        record_id: "fs.grep_meta".to_owned(),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: "fs.grep_meta".to_owned(),
        title: root.display().to_string(),
        summary: format!(
            "ASP+Tantivy: {} files ({}µs)",
            report.matched_files, report.elapsed_micros
        ),
        source_path: Some(root.display().to_string()),
        start_line: None,
        end_line: None,
        facets: meta_facets,
    });

    let root_prefix = {
        let s = root.to_string_lossy();
        format!("{}/", s.trim_end_matches('/'))
    };

    let mut emitted = 0usize;
    'outer: for hit in report.hits {
        let abs = if Path::new(&hit.path).is_absolute() {
            hit.path.clone()
        } else {
            format!("{root_prefix}{}", hit.path)
        };
        let axes = hit.matched_axes.join("+");
        if !hit.line_matches.is_empty() {
            for lm in hit.line_matches {
                let line_num = lm.line_number.max(1) as u32;
                let snippet = trim_snippet(&lm.line_text, 200);
                let mut facets = HashMap::with_capacity(6);
                facets.insert("rel_path".to_owned(), hit.path.clone());
                facets.insert("path".to_owned(), abs.clone());
                facets.insert("line".to_owned(), line_num.to_string());
                facets.insert("col".to_owned(), "1".to_owned());
                facets.insert("snippet".to_owned(), snippet.clone());
                facets.insert("axes".to_owned(), axes.clone());
                records.push(GraphRecordView {
                    record_id: format!("fs.grep:{emitted}:{}:{line_num}", hit.path),
                    surface: GraphVisibleSurface::Workspace as i32,
                    kind: "fs.grep_hit".to_owned(),
                    title: format!("{}:{line_num}", hit.path),
                    summary: snippet,
                    source_path: Some(abs.clone()),
                    start_line: Some(line_num),
                    end_line: Some(line_num),
                    facets,
                });
                emitted += 1;
                if emitted >= MAX_GREP_HITS {
                    break 'outer;
                }
            }
        } else {
            let line_num = hit.first_line.unwrap_or(1).max(1) as u32;
            let snippet = trim_snippet(&hit.first_line_text, 200);
            let mut facets = HashMap::with_capacity(6);
            facets.insert("rel_path".to_owned(), hit.path.clone());
            facets.insert("path".to_owned(), abs.clone());
            facets.insert("line".to_owned(), line_num.to_string());
            facets.insert("col".to_owned(), "1".to_owned());
            facets.insert("snippet".to_owned(), snippet.clone());
            facets.insert("axes".to_owned(), axes);
            records.push(GraphRecordView {
                record_id: format!("fs.grep:{emitted}:{}:{line_num}", hit.path),
                surface: GraphVisibleSurface::Workspace as i32,
                kind: "fs.grep_hit".to_owned(),
                title: format!("{}:{line_num}", hit.path),
                summary: snippet,
                source_path: Some(abs),
                start_line: Some(line_num),
                end_line: Some(line_num),
                facets,
            });
            emitted += 1;
            if emitted >= MAX_GREP_HITS {
                break;
            }
        }
    }

    Ok(records)
}

/// Live Doom Emacs `consult-imenu` / `consult-imenu-multi` (`fs:imenu[@root][?q=<sym>]`)
/// executed 100% in-process against ASP's resident AST Symbol Index (`hit.symbols`).
fn imenu_symbol_records(
    raw_root: &str,
    default_root: &Path,
    raw_query: &str,
) -> Result<Vec<GraphRecordView>, String> {
    let base = confine_workspace_path(raw_root, default_root)?;
    let root = discover_project_root_within(&base, default_root);
    let idx = load_or_open_search_index(&root);
    let parsed = ParsedHelmQuery::parse(raw_query);

    let sym_filter = parsed
        .symbol
        .as_deref()
        .or_else(|| (!parsed.pattern.is_empty()).then_some(parsed.pattern.as_str()));

    let report = idx.query(&WorkspaceSearchQuery {
        pattern: "",
        languages: &parsed.languages,
        documents: &parsed.documents,
        path_prefix: parsed.path_prefix.as_deref(),
        extension: parsed.extension.as_deref(),
        symbol: sym_filter,
        graph_target: None,
        max_hits: 96,
        context_radius: 0,
    });

    let mut meta_facets = HashMap::with_capacity(3);
    meta_facets.insert("root".to_owned(), root.display().to_string());
    meta_facets.insert("engine".to_owned(), "asp-symbol-index".to_owned());
    meta_facets.insert("elapsed_us".to_owned(), report.elapsed_micros.to_string());

    let mut records = Vec::with_capacity(report.hits.len().saturating_mul(2) + 1);
    records.push(GraphRecordView {
        record_id: "fs.imenu_meta".to_owned(),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: "fs.imenu_meta".to_owned(),
        title: root.display().to_string(),
        summary: format!("ASP Imenu ({}µs)", report.elapsed_micros),
        source_path: Some(root.display().to_string()),
        start_line: None,
        end_line: None,
        facets: meta_facets,
    });

    let root_prefix = {
        let s = root.to_string_lossy();
        format!("{}/", s.trim_end_matches('/'))
    };

    let mut emitted = 0usize;
    'outer: for hit in report.hits {
        let abs = if Path::new(&hit.path).is_absolute() {
            hit.path.clone()
        } else {
            format!("{root_prefix}{}", hit.path)
        };
        let lang = hit.language.as_deref().unwrap_or("");
        for sym in hit.symbols {
            let line_num = sym.line_number.max(1) as u32;
            let sym_kind = sym.kind.as_str();
            let mut facets = HashMap::with_capacity(6);
            facets.insert("symbol".to_owned(), sym.name.clone());
            facets.insert("sym_kind".to_owned(), sym_kind.to_owned());
            facets.insert("rel_path".to_owned(), hit.path.clone());
            facets.insert("path".to_owned(), abs.clone());
            facets.insert("line".to_owned(), line_num.to_string());
            if !lang.is_empty() {
                facets.insert("language".to_owned(), lang.to_owned());
            }
            records.push(GraphRecordView {
                record_id: format!("fs.imenu:{emitted}:{}:{}:{line_num}", hit.path, sym.name),
                surface: GraphVisibleSurface::Workspace as i32,
                kind: "fs.symbol_hit".to_owned(),
                title: sym.name,
                summary: format!("{sym_kind} · {}:{line_num}", hit.path),
                source_path: Some(abs.clone()),
                start_line: Some(line_num),
                end_line: Some(line_num),
                facets,
            });
            emitted += 1;
            if emitted >= MAX_IMENU_HITS {
                break 'outer;
            }
        }
    }

    Ok(records)
}

fn trim_snippet(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let mut out: String = trimmed.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

/// Discovers real Git/jj repositories around `default_root` (active repo, nested
/// `.data/*` / `packages/*` repos, and sibling repos in `parent`) for Doom Emacs
/// `project-switch-project` (`SPC p p` / `C-c p p`), backed by unified `SwrCache`.
fn discover_known_projects(anchor: &Path, force_refresh: bool) -> Arc<Vec<DiscoveredProject>> {
    known_projects_swr_cache().get_or_load_sync(
        anchor.to_path_buf(),
        force_refresh,
        || scan_known_projects(anchor),
        |dir| scan_known_projects(&dir),
    )
}

fn scan_known_projects(anchor: &Path) -> Arc<Vec<DiscoveredProject>> {
    let mut found: BTreeMap<String, DiscoveredProject> = BTreeMap::new();
    let mut record_if_repo = |dir: &Path| {
        let canon = canonical_or_self(dir);
        if let Some(vcs) = detect_vcs_kind(&canon) {
            let path_str = canon.display().to_string();
            let name = canon
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path_str.clone());
            found.entry(path_str.clone()).or_insert(DiscoveredProject {
                name,
                path: path_str,
                vcs,
            });
        }
    };

    let active_root = discover_project_root_within(anchor, anchor);
    record_if_repo(&active_root);

    // Inspect nested companion repos inside `active_root` (e.g. `.data/*`, `packages/*`, `repos/*`).
    for nested in [".data", "packages", "repos"] {
        let sub = active_root.join(nested);
        if let Ok(rd) = fs::read_dir(&sub) {
            for entry in rd.flatten() {
                if let Ok(ft) = entry.file_type()
                    && ft.is_dir()
                    && !ft.is_symlink()
                {
                    record_if_repo(&entry.path());
                }
            }
        }
    }

    let active_str = active_root.display().to_string();
    let mut list: Vec<DiscoveredProject> = found.into_values().collect();
    list.sort_by(|a, b| {
        let a_active = a.path == active_str;
        let b_active = b.path == active_str;
        b_active
            .cmp(&a_active)
            .then_with(|| cmp_ignore_ascii_case(&a.name, &b.name))
    });

    Arc::new(list)
}

fn list_known_project_records(
    raw_root: &str,
    default_root: &Path,
    force_refresh: bool,
) -> Result<Vec<GraphRecordView>, String> {
    let base = confine_workspace_path(raw_root, default_root)?;
    let projects = discover_known_projects(&base, force_refresh);
    let mut records = Vec::with_capacity(projects.len());
    for proj in projects.iter() {
        let mut facets = HashMap::with_capacity(3);
        facets.insert("name".to_owned(), proj.name.clone());
        facets.insert("path".to_owned(), proj.path.clone());
        facets.insert("vcs".to_owned(), proj.vcs.to_owned());
        records.push(GraphRecordView {
            record_id: format!("fs.project:{}", proj.path),
            surface: GraphVisibleSurface::Workspace as i32,
            kind: "fs.project".to_owned(),
            title: proj.name.clone(),
            summary: proj.vcs.to_owned(),
            source_path: Some(proj.path.clone()),
            start_line: None,
            end_line: None,
            facets,
        });
    }
    Ok(records)
}

fn read_bounded_workspace_file(path: &Path, max_bytes: usize) -> Result<(Vec<u8>, u64, bool), String> {
    let lmeta = fs::symlink_metadata(path)
        .map_err(|err| format!("stat file {}: {err}", path.display()))?;
    if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() {
        return Err(format!(
            "refuse non-regular or symlink file {}",
            path.display()
        ));
    }
    let file = File::open(path).map_err(|err| format!("open file {}: {err}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|err| format!("metadata file {}: {err}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("refuse non-regular file {}", path.display()));
    }
    let total_size = meta.len();
    let limit = (max_bytes as u64).saturating_add(1);
    let mut bytes = Vec::with_capacity(usize::try_from(total_size.min(max_bytes as u64)).unwrap_or(max_bytes));
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("read file {}: {err}", path.display()))?;
    let truncated = bytes.len() > max_bytes || total_size > max_bytes as u64;
    if bytes.len() > max_bytes {
        bytes.truncate(max_bytes);
    }
    Ok((bytes, total_size, truncated))
}

fn read_file_record(raw_path: &str, default_root: &Path) -> Result<Vec<GraphRecordView>, String> {
    if raw_path.is_empty() {
        return Err("fs:read requires a file path".to_owned());
    }
    let abs = confine_workspace_path(raw_path, default_root)?;
    let (bytes, total_size, truncated) = read_bounded_workspace_file(&abs, MAX_READ_BYTES)?;
    let is_binary = bytes.iter().take(4096).any(|&b| b == 0);
    let content = if is_binary {
        format!(
            "[Binary file: {} ({}) — cannot render raw bytes as text]",
            abs.display(),
            format_bytes(total_size)
        )
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let line_count = content.lines().count();
    let canon_root = canonical_or_self(default_root);
    let rel = abs
        .strip_prefix(&canon_root)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| abs.display().to_string());

    let mut facets = HashMap::with_capacity(7);
    facets.insert("path".to_owned(), abs.display().to_string());
    facets.insert("rel_path".to_owned(), rel.clone());
    facets.insert("size".to_owned(), total_size.to_string());
    facets.insert("lines".to_owned(), line_count.to_string());
    facets.insert("truncated".to_owned(), truncated.to_string());
    facets.insert("binary".to_owned(), is_binary.to_string());
    facets.insert("content".to_owned(), content);

    Ok(vec![GraphRecordView {
        record_id: format!("fs.content:{rel}"),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: "fs.content".to_owned(),
        title: abs
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| rel.clone()),
        summary: format!("{} · {} lines", format_bytes(total_size), line_count),
        source_path: Some(abs.display().to_string()),
        start_line: Some(1),
        end_line: Some(line_count as u32),
        facets,
    }])
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BookmarkFileEnvelope {
    #[serde(default)]
    bookmarks: Vec<PersistedBookmark>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct PersistedBookmark {
    name: String,
    path: String,
    line: u32,
}

fn default_bookmarks_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("MARLIN_EMACS_BOOKMARKS_PATH") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })
        .unwrap_or_else(std::env::temp_dir)
        .join("marlin")
        .join("emacs-bookmarks.toml")
}

fn verify_non_symlink_bookmark_path(store_path: &Path) -> Result<(), String> {
    if let Some(parent) = store_path.parent()
        && !parent.as_os_str().is_empty()
        && let Ok(pmeta) = fs::symlink_metadata(parent)
        && (pmeta.file_type().is_symlink() || !pmeta.file_type().is_dir())
    {
        return Err(format!(
            "refuse symlinked or non-directory bookmark parent {}",
            parent.display()
        ));
    }
    match fs::symlink_metadata(store_path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => Err(format!(
            "refuse symlinked or non-regular bookmark store {}",
            store_path.display()
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("stat bookmark store {}: {err}", store_path.display())),
    }
}

fn load_bookmarks_envelope(store_path: &Path) -> Result<BookmarkFileEnvelope, String> {
    verify_non_symlink_bookmark_path(store_path)?;
    let file = match File::open(store_path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(BookmarkFileEnvelope::default()),
        Err(err) => return Err(format!("open bookmarks {}: {err}", store_path.display())),
    };
    let meta = file
        .metadata()
        .map_err(|err| format!("metadata bookmarks {}: {err}", store_path.display()))?;
    if !meta.is_file() || meta.len() > MAX_BOOKMARK_STORE_BYTES {
        return Err(format!(
            "bookmark store {} exceeds size cap ({MAX_BOOKMARK_STORE_BYTES} bytes) or is not a regular file",
            store_path.display()
        ));
    }
    let mut raw = Vec::new();
    file.take(MAX_BOOKMARK_STORE_BYTES.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|err| format!("read bookmarks {}: {err}", store_path.display()))?;
    if raw.len() as u64 > MAX_BOOKMARK_STORE_BYTES {
        return Err(format!(
            "bookmark store {} exceeded {MAX_BOOKMARK_STORE_BYTES} byte read ceiling",
            store_path.display()
        ));
    }
    let text = String::from_utf8(raw)
        .map_err(|err| format!("decode bookmarks UTF-8 {}: {err}", store_path.display()))?;
    toml::from_str::<BookmarkFileEnvelope>(&text)
        .map_err(|err| format!("parse bookmarks TOML {}: {err}", store_path.display()))
}

fn write_bookmarks_envelope(
    store_path: &Path,
    env: &BookmarkFileEnvelope,
) -> Result<(), String> {
    verify_non_symlink_bookmark_path(store_path)?;
    let parent = store_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("bookmark store {} has no parent directory", store_path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("create bookmark dir {}: {e}", parent.display()))?;
    verify_non_symlink_bookmark_path(store_path)?;
    let body = toml::to_string_pretty(env)
        .map_err(|e| format!("encode bookmarks TOML: {e}"))?;
    let seq = BOOKMARK_TMP_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    let tmp_name = format!(
        ".emacs-bookmarks.{}.{}.tmp",
        std::process::id(),
        seq
    );
    let tmp_path = parent.join(tmp_name);
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut tmp_file = opts
        .open(&tmp_path)
        .map_err(|e| format!("create bookmark staging {}: {e}", tmp_path.display()))?;
    if let Err(err) = tmp_file
        .write_all(body.as_bytes())
        .and_then(|()| tmp_file.sync_all())
    {
        drop(tmp_file);
        drop(fs::remove_file(&tmp_path));
        return Err(format!("write bookmark staging {}: {err}", tmp_path.display()));
    }
    drop(tmp_file);
    if let Err(err) = verify_non_symlink_bookmark_path(store_path) {
        drop(fs::remove_file(&tmp_path));
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, store_path) {
        drop(fs::remove_file(&tmp_path));
        return Err(format!("rename bookmarks {}: {err}", store_path.display()));
    }
    if let Ok(dir) = File::open(parent) {
        drop(dir.sync_all());
    }
    Ok(())
}

fn bookmarks_to_records(env: &BookmarkFileEnvelope, default_root: &Path) -> Vec<GraphRecordView> {
    let mut records = Vec::with_capacity(env.bookmarks.len());
    for bm in &env.bookmarks {
        let abs = Path::new(&bm.path);
        let rel = abs
            .strip_prefix(default_root)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| bm.path.clone());
        let mut facets = HashMap::with_capacity(4);
        facets.insert("name".to_owned(), bm.name.clone());
        facets.insert("path".to_owned(), bm.path.clone());
        facets.insert("rel_path".to_owned(), rel.clone());
        facets.insert("line".to_owned(), bm.line.max(1).to_string());
        records.push(GraphRecordView {
            record_id: format!("fs.bookmark:{}", bm.name),
            surface: GraphVisibleSurface::Workspace as i32,
            kind: "fs.bookmark".to_owned(),
            title: bm.name.clone(),
            summary: format!("{rel}:{}", bm.line.max(1)),
            source_path: Some(bm.path.clone()),
            start_line: Some(bm.line.max(1)),
            end_line: Some(bm.line.max(1)),
            facets,
        });
    }
    records
}

fn list_bookmark_records(
    store_path: &Path,
    default_root: &Path,
) -> Result<Vec<GraphRecordView>, String> {
    let env = load_bookmarks_envelope(store_path)?;
    Ok(bookmarks_to_records(&env, default_root))
}

fn set_bookmark_record(
    store_path: &Path,
    spec: &str,
    default_root: &Path,
) -> Result<Vec<GraphRecordView>, String> {
    let mut parts = spec.splitn(3, '|');
    let name = parts.next().map(str::trim).unwrap_or("");
    let raw_path = parts.next().map(str::trim).unwrap_or("");
    let line = parts
        .next()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(1)
        .max(1);
    if name.is_empty() || raw_path.is_empty() {
        return Err("fs:bookmark-set expects `<name>|<path>|<line>`".to_owned());
    }
    let abs = confine_workspace_path(raw_path, default_root)?
        .display()
        .to_string();
    let mut env = load_bookmarks_envelope(store_path)?;
    env.bookmarks.retain(|b| b.name != name);
    env.bookmarks.insert(
        0,
        PersistedBookmark {
            name: name.to_owned(),
            path: abs,
            line,
        },
    );
    env.bookmarks.truncate(200);
    write_bookmarks_envelope(store_path, &env)?;
    Ok(bookmarks_to_records(&env, default_root))
}

fn delete_bookmark_record(
    store_path: &Path,
    name: &str,
    default_root: &Path,
) -> Result<Vec<GraphRecordView>, String> {
    let mut env = load_bookmarks_envelope(store_path)?;
    env.bookmarks.retain(|b| b.name != name);
    write_bookmarks_envelope(store_path, &env)?;
    Ok(bookmarks_to_records(&env, default_root))
}

fn format_bytes(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MiB", n as f64 / (1024.0 * 1024.0))
    } else if n >= 1024 {
        format!("{:.1} KiB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn fs_bridge_asp_tantivy_grep_imenu_projects_and_orderless_perf() {
        let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root")
            .to_path_buf();

        // Warm the resident ASP Trigram + Tantivy BM25 + AST Symbol index once.
        let t_open = Instant::now();
        let idx = load_or_open_search_index(&ws);
        let index_open_ms = t_open.elapsed().as_secs_f64() * 1000.0;
        assert!(idx.file_count() > 0, "expected indexed files in ASP index");

        // 1. In-process ASP Trigram + Tantivy BM25 consult-ripgrep (`fs:grep?q=...`).
        let t_grep = Instant::now();
        let mut grep_hits = 0usize;
        for _ in 0..20 {
            let grep_recs = query_fs_records("fs:grep?q=query_fs_records", &ws)
                .expect("grep handled")
                .expect("grep ok");
            grep_hits = grep_recs
                .iter()
                .filter(|r| r.kind == "fs.grep_hit")
                .count();
        }
        let asp_grep_ms = (t_grep.elapsed().as_secs_f64() * 1000.0) / 20.0;
        assert!(
            grep_hits > 0,
            "expected live ASP+Tantivy grep hits for query_fs_records"
        );

        // 2. In-process ASP AST Symbol Index consult-imenu (`fs:imenu?q=...`).
        let t_imenu = Instant::now();
        let mut sym_hits = 0usize;
        for _ in 0..20 {
            let imenu_recs = query_fs_records("fs:imenu?q=query_fs_records", &ws)
                .expect("imenu handled")
                .expect("imenu ok");
            sym_hits = imenu_recs
                .iter()
                .filter(|r| r.kind == "fs.symbol_hit")
                .count();
        }
        let asp_imenu_ms = (t_imenu.elapsed().as_secs_f64() * 1000.0) / 20.0;
        assert!(
            sym_hits > 0,
            "expected live ASP Imenu symbol hit for query_fs_records"
        );

        // 3. VCS-native project index + warm TTL cache + SIMD Orderless.
        let warm = load_or_refresh_project_index(&ws, false);
        let t_ord = Instant::now();
        let hits = filter_project_files_orderless(&warm, "ui-emacs funcs !test", 64);
        let ord_us = t_ord.elapsed().as_secs_f64() * 1_000_000.0;
        assert!(!hits.is_empty(), "expected ui-emacs/funcs.ss in project index");

        // 4. Project discovery (`fs:projects`).
        let proj_recs = query_fs_records("fs:projects", &ws)
            .expect("projects handled")
            .expect("projects ok");
        assert!(proj_recs.iter().any(|r| r.kind == "fs.project"));

        // 5. Typed TOML persistent bookmarks round-trip (`set` -> `list` -> `del`).
        let tmp = tempfile::tempdir().expect("tempdir");
        let bm_store = tmp.path().join("emacs-bookmarks.toml");
        let saved = set_bookmark_record(&bm_store, "entry|crates/marlin-agent-app-server/src/lib.rs|12", &ws)
            .expect("save bookmark");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].title, "entry");
        let reloaded = list_bookmark_records(&bm_store, &ws).expect("reload bookmarks");
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].start_line, Some(12));
        let after_del = delete_bookmark_record(&bm_store, "entry", &ws).expect("delete bookmark");
        assert!(after_del.is_empty());

        eprintln!(
            "[fs_bridge ASP+Tantivy bench] indexed_files={} index_open={:.1}ms asp_grep={}hits/{:.2}ms asp_imenu={}syms/{:.2}ms orderless={:.1}µs projects={}",
            idx.file_count(),
            index_open_ms,
            grep_hits,
            asp_grep_ms,
            sym_hits,
            asp_imenu_ms,
            ord_us,
            proj_recs.len()
        );
    }
}
