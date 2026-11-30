// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Project file indexing, ASP+Tantivy grep/imenu, Orderless filtering, and
//! known Git/jj project discovery for `FsPackageBridge`.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use agent_semantic_search::WorkspaceSearchQuery;

use crate::mygo_host::config::ParsedHelmQuery;
use crate::wire::marlin::projection::v1::{GraphRecordView, GraphVisibleSurface};

use super::common::{
    DiscoveredProject, IGNORED_DIRS, IndexedProjectFile, MAX_GIT_LS_FILES_BYTES, MAX_GREP_HITS,
    MAX_IMENU_HITS, MAX_PROJECT_FILES, MAX_SERVER_FILTER_RESULTS, canonical_or_self,
    capture_bounded_git_stdout, cmp_ignore_ascii_case, confine_workspace_path, detect_vcs_kind,
    discover_project_root_within, known_projects_swr_cache, load_or_open_search_index,
    project_swr_cache,
};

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
        let mut subdirs = visit_project_dir_entries(root, &dir, &mut collected);
        subdirs.sort();
        stack.extend(subdirs.into_iter().rev());
    }
    collected.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    collected
}

fn visit_project_dir_entries(
    root: &Path,
    dir: &Path,
    collected: &mut Vec<IndexedProjectFile>,
) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut subdirs = Vec::new();
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !IGNORED_DIRS.contains(&name.as_str()) {
                subdirs.push(path);
            }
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
    subdirs
}

fn scan_project_index_arc(root: &Path) -> Arc<Vec<IndexedProjectFile>> {
    Arc::new(scan_project_files_git(root).unwrap_or_else(|| scan_project_files_walk(root)))
}

fn match_orderless_tokens(rel_lower: &str, tokens: &[(bool, &str)]) -> Option<bool> {
    let mut has_prefix = false;
    for &(neg, tok) in tokens {
        let hit = rel_lower.contains(tok);
        if neg {
            if hit {
                return None;
            }
        } else if !hit {
            return None;
        } else if rel_lower.starts_with(tok) {
            has_prefix = true;
        }
    }
    Some(has_prefix)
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
        match match_orderless_tokens(&f.rel_lower, &tokens) {
            Some(true) => tier0.push(f),
            Some(false) => tier1.push(f),
            None => {}
        }
    }
    tier0.truncate(limit);
    let rem = limit.saturating_sub(tier0.len());
    tier0.extend(tier1.into_iter().take(rem));
    tier0
}

pub(super) fn list_project_file_records(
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
pub(super) fn grep_project_records(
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
pub(super) fn imenu_symbol_records(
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

fn collect_nested_repo_dirs(active_root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for nested in [".data", "packages", "repos"] {
        let Ok(rd) = fs::read_dir(active_root.join(nested)) else {
            continue;
        };
        dirs.extend(rd.flatten().filter_map(|entry| {
            let ft = entry.file_type().ok()?;
            (ft.is_dir() && !ft.is_symlink()).then(|| entry.path())
        }));
    }
    dirs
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
    for candidate in collect_nested_repo_dirs(&active_root) {
        record_if_repo(&candidate);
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

pub(super) fn list_known_project_records(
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

