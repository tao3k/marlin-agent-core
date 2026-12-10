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
    collections::HashMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};


use crate::wire::marlin::projection::v1::{GraphRecordView, GraphVisibleSurface};

use super::confinement::{
    MAX_DIR_ENTRIES, MAX_READ_BYTES, canonical_or_self, cmp_ignore_ascii_case,
    confine_workspace_path,
};
use super::bookmarks::{
    default_bookmarks_path, delete_bookmark_record, list_bookmark_records, set_bookmark_record,
};
use super::search::{
    grep_project_records, imenu_symbol_records, list_known_project_records,
    list_project_file_records,
};
use crate::mygo_host::bridge_framework::{BridgeCommandOutcome, PackageBridge};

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

    async fn execute_command(
        &self,
        raw_command: &str,
    ) -> Result<Option<BridgeCommandOutcome>, String> {
        let trimmed = raw_command.trim();
        if let Some(spec) = trimmed.strip_prefix("fs.bookmark-set ") {
            let records = set_bookmark_record(
                &default_bookmarks_path(),
                spec.trim(),
                &self.workspace_root,
            )?;
            let summary = records
                .first()
                .map_or_else(|| "bookmark saved".to_owned(), |r| format!("bookmark saved: {}", r.title));
            return Ok(Some(BridgeCommandOutcome {
                ok: true,
                summary,
                owner_id: self.owner_id().to_owned(),
                trajectory: None,
            }));
        }
        if let Some(name) = trimmed.strip_prefix("fs.bookmark-del ") {
            let _ = delete_bookmark_record(
                &default_bookmarks_path(),
                name.trim(),
                &self.workspace_root,
            )?;
            return Ok(Some(BridgeCommandOutcome {
                ok: true,
                summary: format!("bookmark deleted: {}", name.trim()),
                owner_id: self.owner_id().to_owned(),
                trajectory: None,
            }));
        }
        Ok(None)
    }
}

/// Handles `fs:ls[@dir]`, `fs:project-files[!][@root][?q=<orderless>]`,
/// `fs:grep[@root]?q=<pattern>`, `fs:imenu[@root][?q=<sym>]`, `fs:projects[@root]`,
/// and `fs:read@<path>` queries against the live host workspace rooted at `default_root`.
pub fn query_fs_records(
    query: &str,
    default_root: &Path,
) -> Option<Result<Vec<GraphRecordView>, String>> {
    let parsed = parse_fs_query(query.trim())?;
    Some(execute_fs_query(parsed, default_root))
}

enum FsQuery<'a> {
    Ls {
        dir: &'a str,
    },
    ProjectFiles {
        root: &'a str,
        force_refresh: bool,
        filter_query: Option<&'a str>,
    },
    Grep {
        root: &'a str,
        pattern: &'a str,
    },
    Imenu {
        root: &'a str,
        pattern: &'a str,
    },
    Projects {
        root: &'a str,
        force_refresh: bool,
    },
    Bookmarks,
    BookmarkSet,
    BookmarkDel,
    Read {
        path: &'a str,
    },
}

fn parse_root_and_filter(rest: &str) -> (&str, Option<&str>) {
    let (root_part, filter_query) = match rest.split_once("?q=") {
        Some((r, fq)) => (r, Some(fq.trim()).filter(|s| !s.is_empty())),
        None => (rest, None),
    };
    let root = root_part.strip_prefix('@').map(str::trim).unwrap_or("");
    (root, filter_query)
}

fn parse_fs_query(q: &str) -> Option<FsQuery<'_>> {
    if let Some(rest) = q.strip_prefix("fs:ls") {
        let dir = rest.strip_prefix('@').map(str::trim).unwrap_or("");
        return Some(FsQuery::Ls { dir });
    }
    if let Some(rest) = q.strip_prefix("fs:project-files") {
        let (force_refresh, after_bang) = rest
            .strip_prefix('!')
            .map_or((false, rest), |r| (true, r));
        let (root, filter_query) = parse_root_and_filter(after_bang);
        return Some(FsQuery::ProjectFiles {
            root,
            force_refresh,
            filter_query,
        });
    }
    if let Some(rest) = q.strip_prefix("fs:grep") {
        let (root, pattern) = parse_root_and_filter(rest);
        return Some(FsQuery::Grep {
            root,
            pattern: pattern.unwrap_or(""),
        });
    }
    if let Some(rest) = q.strip_prefix("fs:imenu") {
        let (root, pattern) = parse_root_and_filter(rest);
        return Some(FsQuery::Imenu {
            root,
            pattern: pattern.unwrap_or(""),
        });
    }
    if let Some(rest) = q.strip_prefix("fs:projects") {
        let (force_refresh, after_bang) = rest
            .strip_prefix('!')
            .map_or((false, rest), |r| (true, r));
        let root = after_bang.strip_prefix('@').map(str::trim).unwrap_or("");
        return Some(FsQuery::Projects {
            root,
            force_refresh,
        });
    }
    if q == "fs:bookmarks" {
        return Some(FsQuery::Bookmarks);
    }
    if q.starts_with("fs:bookmark-set@") {
        return Some(FsQuery::BookmarkSet);
    }
    if q.starts_with("fs:bookmark-del@") {
        return Some(FsQuery::BookmarkDel);
    }
    q.strip_prefix("fs:read@")
        .map(|path| FsQuery::Read { path: path.trim() })
}

fn execute_fs_query(query: FsQuery<'_>, default_root: &Path) -> Result<Vec<GraphRecordView>, String> {
    match query {
        FsQuery::Ls { dir } => list_directory_records(dir, default_root),
        FsQuery::ProjectFiles {
            root,
            force_refresh,
            filter_query,
        } => list_project_file_records(root, default_root, force_refresh, filter_query),
        FsQuery::Grep { root, pattern } => grep_project_records(root, default_root, pattern),
        FsQuery::Imenu { root, pattern } => imenu_symbol_records(root, default_root, pattern),
        FsQuery::Projects {
            root,
            force_refresh,
        } => list_known_project_records(root, default_root, force_refresh),
        FsQuery::Bookmarks => list_bookmark_records(&default_bookmarks_path(), default_root),
        FsQuery::BookmarkSet => Err(
            "fs:bookmark-set is a mutating operation; dispatch `fs.bookmark-set <name>|<path>|<line>` via UiWorkbenchService::DispatchUiEvent".to_owned(),
        ),
        FsQuery::BookmarkDel => Err(
            "fs:bookmark-del is a mutating operation; dispatch `fs.bookmark-del <name>` via UiWorkbenchService::DispatchUiEvent".to_owned(),
        ),
        FsQuery::Read { path } => read_file_record(path, default_root),
    }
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

