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
    collections::HashMap,
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock, atomic::AtomicU64},
    time::{Duration, UNIX_EPOCH},
};

use agent_semantic_search::{WorkspaceIndexConfig, WorkspaceSearchIndex};

use crate::wire::marlin::projection::v1::{GraphRecordView, GraphVisibleSurface};

use super::bookmarks::{
    default_bookmarks_path, delete_bookmark_record, list_bookmark_records, set_bookmark_record,
};
use super::search::{
    grep_project_records, imenu_symbol_records, list_known_project_records,
    list_project_file_records,
};
use crate::mygo_host::bridge_framework::{PackageBridge, SwrCache};
use crate::mygo_host::config::default_snapshot_path;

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

pub(super) const MAX_DIR_ENTRIES: usize = 512;
pub(super) const MAX_PROJECT_FILES: usize = 8192;
pub(super) const MAX_SERVER_FILTER_RESULTS: usize = 256;
pub(super) const MAX_GREP_HITS: usize = 200;
pub(super) const MAX_IMENU_HITS: usize = 200;
pub(super) const MAX_READ_BYTES: usize = 256 * 1024;
pub(super) const MAX_RESIDENT_SEARCH_INDEXES: usize = 16;
pub(super) const MAX_GIT_LS_FILES_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_BOOKMARK_STORE_BYTES: u64 = 256 * 1024;
const PROJECT_INDEX_TTL: Duration = Duration::from_secs(5);
const KNOWN_PROJECTS_TTL: Duration = Duration::from_secs(15);

pub(super) static BOOKMARK_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) const IGNORED_DIRS: &[&str] = &[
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
pub(super) struct IndexedProjectFile {
    pub(super) rel_path: String,
    pub(super) rel_lower: String,
    pub(super) abs_path: String,
}

#[derive(Clone, Debug)]
pub(super) struct DiscoveredProject {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) vcs: &'static str,
}

static PROJECT_INDEX_SWR: OnceLock<SwrCache<PathBuf, Arc<Vec<IndexedProjectFile>>>> =
    OnceLock::new();
static KNOWN_PROJECTS_SWR: OnceLock<SwrCache<PathBuf, Arc<Vec<DiscoveredProject>>>> =
    OnceLock::new();
static RESIDENT_SEARCH_INDEXES: OnceLock<Mutex<HashMap<PathBuf, Arc<WorkspaceSearchIndex>>>> =
    OnceLock::new();

pub(super) fn project_swr_cache() -> &'static SwrCache<PathBuf, Arc<Vec<IndexedProjectFile>>> {
    PROJECT_INDEX_SWR.get_or_init(|| SwrCache::new(PROJECT_INDEX_TTL))
}

pub(super) fn known_projects_swr_cache() -> &'static SwrCache<PathBuf, Arc<Vec<DiscoveredProject>>> {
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

pub(super) fn load_or_open_search_index(root: &Path) -> Arc<WorkspaceSearchIndex> {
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

pub(super) fn confine_workspace_path(raw: &str, default_root: &Path) -> Result<PathBuf, String> {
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

pub(super) fn canonical_or_self(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

pub(super) fn discover_project_root_within(start: &Path, boundary_root: &Path) -> PathBuf {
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

pub(super) fn detect_vcs_kind(dir: &Path) -> Option<&'static str> {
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
pub(super) fn cmp_ignore_ascii_case(a: &str, b: &str) -> Ordering {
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

pub(super) fn capture_bounded_git_stdout(cmd: &mut Command, max_bytes: usize) -> Option<Vec<u8>> {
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


fn format_bytes(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MiB", n as f64 / (1024.0 * 1024.0))
    } else if n >= 1024 {
        format!("{:.1} KiB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}

