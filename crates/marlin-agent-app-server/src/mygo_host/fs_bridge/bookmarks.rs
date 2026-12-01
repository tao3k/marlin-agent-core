// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed TOML persistent Emacs bookmarks (`C-x r m` / `C-x r b`) for `FsPackageBridge`.

use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::Ordering as AtomicOrdering,
};

use serde::{Deserialize, Serialize};

use crate::wire::marlin::projection::v1::{GraphRecordView, GraphVisibleSurface};

use super::confinement::{BOOKMARK_TMP_SEQ, MAX_BOOKMARK_STORE_BYTES, confine_workspace_path};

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

pub(super) fn default_bookmarks_path() -> PathBuf {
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

/// Loads persisted workspace bookmarks and projects them as `GraphRecordView` rows.
pub fn list_bookmark_records(
    store_path: &Path,
    default_root: &Path,
) -> Result<Vec<GraphRecordView>, String> {
    let env = load_bookmarks_envelope(store_path)?;
    Ok(bookmarks_to_records(&env, default_root))
}

/// Persists or updates a bounded workspace bookmark specified as `<name>|<path>|<line>`.
pub fn set_bookmark_record(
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

/// Removes a named bookmark from the persisted store and returns the updated records.
pub fn delete_bookmark_record(
    store_path: &Path,
    name: &str,
    default_root: &Path,
) -> Result<Vec<GraphRecordView>, String> {
    let mut env = load_bookmarks_envelope(store_path)?;
    env.bookmarks.retain(|b| b.name != name);
    write_bookmarks_envelope(store_path, &env)?;
    Ok(bookmarks_to_records(&env, default_root))
}

