// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Shared confinement, cache, and bounded-I/O leaf helpers for `fs_bridge`.

use std::{
    cmp::Ordering,
    collections::HashMap,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock, atomic::AtomicU64},
    time::Duration,
};

use agent_semantic_search::{WorkspaceIndexConfig, WorkspaceSearchIndex};

use crate::mygo_host::bridge_framework::SwrCache;
use crate::mygo_host::config::default_snapshot_path;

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
    let rel_to_root = if let Ok(rel) = candidate.strip_prefix(&canon_root) {
        Some(rel.to_path_buf())
    } else {
        candidate.strip_prefix(default_root).ok().map(Path::to_path_buf)
    };
    if let Some(rel) = rel_to_root {
        let mut cursor = canon_root.clone();
        for comp in rel.components() {
            if matches!(comp, Component::ParentDir | Component::Prefix(_)) {
                return Err(format!(
                    "workspace path {trimmed:?} refuses parent-directory traversal"
                ));
            }
            if matches!(comp, Component::CurDir | Component::RootDir) {
                continue;
            }
            cursor.push(comp);
            if let Ok(lmeta) = fs::symlink_metadata(&cursor)
                && lmeta.file_type().is_symlink()
            {
                return Err(format!(
                    "workspace path {} refuses symlink component {}",
                    candidate.display(),
                    cursor.display()
                ));
            }
        }
    } else if let Ok(lmeta) = fs::symlink_metadata(&candidate)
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

