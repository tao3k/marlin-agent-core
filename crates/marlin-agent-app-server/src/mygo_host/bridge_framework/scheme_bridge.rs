// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Generic `UnifiedSchemeBridge` workspace confinement, atomic write-back, and
//! `PackageBridge` trait implementation for all Gerbil Scheme namespaces.

use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::UNIX_EPOCH,
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use crate::wire::marlin::projection::v1::GraphRecordView;

use super::{
    BridgeCommandOutcome, PackageBridge, SchemeBridgeBackend, SwrCache,
    dired_babel::{
        MAX_SCHEME_BRIDGE_FILE_BYTES, read_bounded_scheme_file, run_confined_org_babel,
    },
};

const MAX_WORKSPACE_ORG_FILES: usize = 128;
const MAX_WORKSPACE_ORG_BUNDLE_BYTES: usize = 512 * 1024;
pub(super) static SCHEME_WRITE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Single generic `PackageBridge` adapter serving ANY namespace declared inside
/// Gerbil Scheme (`scheme/ui-bridge`), backed by one shared `SwrCache` keyed by
/// `(namespace, verb, canonical_path, file_mtime_nanos)`.
#[derive(Clone)]
pub struct UnifiedSchemeBridge {
    pub(super) namespace: String,
    owner_id: String,
    workspace_root: PathBuf,
    pub(super) backend: Arc<dyn SchemeBridgeBackend>,
    pub(super) cache: SwrCache<String, Vec<GraphRecordView>>,
    pub(super) task_actors: Option<crate::TaskActorControlPlane>,
    pub(super) org_task_bindings:
        Arc<Mutex<HashMap<marlin_agent_runtime::TaskActorId, (String, usize)>>>,
    pub(super) reverse_sync_started: Arc<AtomicBool>,
    pub(super) org_bindings_hydrated: Arc<AtomicBool>,
}

impl UnifiedSchemeBridge {
    pub fn new(
        namespace: String,
        workspace_root: PathBuf,
        backend: Arc<dyn SchemeBridgeBackend>,
        shared_cache: SwrCache<String, Vec<GraphRecordView>>,
    ) -> Self {
        let owner_id = format!("marlin.scheme.{namespace}");
        Self {
            namespace,
            owner_id,
            workspace_root,
            backend,
            cache: shared_cache,
            task_actors: None,
            org_task_bindings: Arc::new(Mutex::new(HashMap::new())),
            reverse_sync_started: Arc::new(AtomicBool::new(false)),
            org_bindings_hydrated: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Attaches the live Session-free `TaskActorControlPlane` so `org.dispatch-task`
    /// and `org.complete-task` synchronize real `TaskActor` lifecycles with `.org` files.
    pub fn with_task_actors(mut self, task_actors: crate::TaskActorControlPlane) -> Self {
        self.task_actors = Some(task_actors);
        self
    }

    pub(super) fn canonical_workspace_root(&self) -> Result<PathBuf, String> {
        fs::canonicalize(&self.workspace_root).map_err(|e| {
            format!(
                "canonicalize SchemeBridge workspace root {}: {e}",
                self.workspace_root.display()
            )
        })
    }

    /// Confines `raw` strictly inside canonical `self.workspace_root`, refusing
    /// `~/`, control chars, backslashes, `..` traversal, out-of-root absolute
    /// paths, and any symlink ancestor or leaf component (SM42).
    pub(super) fn confine_scheme_workspace_path(&self, raw: &str) -> Result<PathBuf, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("refusing empty SchemeBridge path".to_owned());
        }
        if trimmed.chars().any(char::is_control) {
            return Err("refusing control character in SchemeBridge path".to_owned());
        }
        if trimmed.contains('\\') {
            return Err(format!(
                "refusing backslash separator in SchemeBridge path: {trimmed}"
            ));
        }
        if trimmed == "~" || trimmed.starts_with("~/") {
            return Err(format!(
                "refusing home-directory expansion outside workspace root: {trimmed}"
            ));
        }

        let ws_canon = self.canonical_workspace_root()?;
        let candidate_raw = Path::new(trimmed);
        let rel_path: PathBuf = if candidate_raw.is_absolute() {
            if let Ok(stripped) = candidate_raw.strip_prefix(&ws_canon) {
                stripped.to_path_buf()
            } else if let Ok(stripped) = candidate_raw.strip_prefix(&self.workspace_root) {
                stripped.to_path_buf()
            } else {
                return Err(format!(
                    "refusing SchemeBridge absolute path outside workspace root: {trimmed}"
                ));
            }
        } else {
            candidate_raw.to_path_buf()
        };

        let mut cur = ws_canon.clone();
        let mut saw_missing = false;
        for comp in rel_path.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(part) => {
                    cur.push(part);
                    if !saw_missing {
                        match fs::symlink_metadata(&cur) {
                            Ok(meta) => {
                                if meta.file_type().is_symlink() {
                                    return Err(format!(
                                        "refusing symlink component in SchemeBridge path: {}",
                                        cur.display()
                                    ));
                                }
                            }
                            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                                saw_missing = true;
                            }
                            Err(err) => {
                                return Err(format!("lstat {}: {err}", cur.display()));
                            }
                        }
                    }
                }
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(format!(
                        "refusing traversal component in SchemeBridge path: {trimmed}"
                    ));
                }
            }
        }

        if !cur.starts_with(&ws_canon) {
            return Err(format!(
                "refusing SchemeBridge path escaping workspace root: {}",
                cur.display()
            ));
        }
        if !saw_missing {
            let canon = fs::canonicalize(&cur)
                .map_err(|e| format!("canonicalize {}: {e}", cur.display()))?;
            if !canon.starts_with(&ws_canon) {
                return Err(format!(
                    "refusing SchemeBridge canonical escape outside workspace root: {}",
                    canon.display()
                ));
            }
            return Ok(canon);
        }
        Ok(cur)
    }

    /// Collects workspace `.org` files into a multi-file manifest for workspace-wide
    /// `org:agenda`, `org:view`, and `roam:*` queries, skipping every symlink file or
    /// directory and bounding every read (SM42).
    fn collect_workspace_org_bundle(&self) -> (String, u128) {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf, u128)>) {
            if out.len() >= MAX_WORKSPACE_ORG_FILES {
                return;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            let mut dirs = Vec::new();
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                let path = entry.path();
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with('.')
                    || matches!(
                        name_str.as_ref(),
                        "target" | "node_modules" | "dist" | "build" | "vendor"
                    )
                {
                    continue;
                }
                if ft.is_dir() {
                    dirs.push(path);
                } else if ft.is_file()
                    && path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("org"))
                {
                    let mtime = fs::symlink_metadata(&path)
                        .ok()
                        .filter(|m| !m.file_type().is_symlink() && m.is_file())
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos())
                        .unwrap_or(0);
                    let rel = path
                        .strip_prefix(root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .into_owned();
                    out.push((rel, path, mtime));
                    if out.len() >= MAX_WORKSPACE_ORG_FILES {
                        return;
                    }
                }
            }
            dirs.sort();
            for sub in dirs {
                walk(root, &sub, out);
                if out.len() >= MAX_WORKSPACE_ORG_FILES {
                    return;
                }
            }
        }

        let Ok(ws_canon) = self.canonical_workspace_root() else {
            return (String::new(), 0);
        };
        let mut files = Vec::new();
        walk(&ws_canon, &ws_canon, &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));

        let mut bundle = String::new();
        let mut agg_hash: u128 = files.len() as u128;
        for (rel, path, mtime) in files {
            let overhead = rel.len().saturating_add(32);
            let remaining = MAX_WORKSPACE_ORG_BUNDLE_BYTES
                .saturating_sub(bundle.len())
                .saturating_sub(overhead);
            if remaining == 0 {
                break;
            }
            let Ok(bytes) = read_bounded_scheme_file(
                &path,
                (remaining as u64).min(MAX_SCHEME_BRIDGE_FILE_BYTES),
            ) else {
                continue;
            };
            if bundle.len() + bytes.len() + overhead > MAX_WORKSPACE_ORG_BUNDLE_BYTES {
                break;
            }
            agg_hash = agg_hash.wrapping_mul(1099511628211).wrapping_add(mtime);
            bundle.push_str("<<<MARLIN-FILE:");
            bundle.push_str(&rel);
            bundle.push_str(">>>\n");
            bundle.push_str(&String::from_utf8_lossy(&bytes));
            if !bundle.ends_with('\n') {
                bundle.push('\n');
            }
        }
        (bundle, agg_hash)
    }

    fn needs_workspace_org_bundle(&self, verb: &str, arg: Option<&str>) -> bool {
        let _ = arg;
        self.namespace == "org" && matches!(verb, "agenda" | "view" | "backlinks")
    }


    /// Lists confined non-symlink `.org` files under `ws_canon` for workspace-wide
    /// rehydration and bundle collection.
    pub(super) fn collect_workspace_org_file_paths(&self, ws_canon: &Path) -> Vec<(String, PathBuf)> {
        fn walk_paths(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
            if out.len() >= MAX_WORKSPACE_ORG_FILES {
                return;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            let mut dirs = Vec::new();
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                let path = entry.path();
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with('.')
                    || matches!(
                        name_str.as_ref(),
                        "target" | "node_modules" | "dist" | "build" | "vendor"
                    )
                {
                    continue;
                }
                if ft.is_dir() {
                    dirs.push(path);
                } else if ft.is_file()
                    && path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("org"))
                {
                    let rel = path
                        .strip_prefix(root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .into_owned();
                    out.push((rel, path));
                    if out.len() >= MAX_WORKSPACE_ORG_FILES {
                        return;
                    }
                }
            }
            dirs.sort();
            for sub in dirs {
                walk_paths(root, &sub, out);
                if out.len() >= MAX_WORKSPACE_ORG_FILES {
                    return;
                }
            }
        }
        let mut out = Vec::new();
        walk_paths(ws_canon, ws_canon, &mut out);
        out
    }

    fn resolve_file_payload(
        &self,
        verb: &str,
        arg: Option<&str>,
    ) -> Result<(String, String, u128), String> {
        if self.namespace == "dired" {
            return self.collect_confined_dired_listing(arg.unwrap_or("."));
        }
        if self.needs_workspace_org_bundle(verb, arg) {
            let (bundle, hash) = self.collect_workspace_org_bundle();
            let display_arg = arg.map(str::trim).unwrap_or("*").to_owned();
            return Ok((display_arg, bundle, hash));
        }
        let Some(raw) = arg.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok((String::new(), String::new(), 0));
        };
        let confined = self.confine_scheme_workspace_path(raw)?;
        let meta = match fs::symlink_metadata(&confined) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(format!(
                    "refusing symlink in SchemeBridge query: {}",
                    confined.display()
                ));
            }
            Ok(m) if m.is_file() => m,
            Ok(_) => return Ok((raw.to_owned(), String::new(), 0)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((raw.to_owned(), String::new(), 0));
            }
            Err(e) => return Err(format!("lstat {}: {e}", confined.display())),
        };
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let bytes = read_bounded_scheme_file(&confined, MAX_SCHEME_BRIDGE_FILE_BYTES)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let display_path = confined.to_string_lossy().into_owned();
        Ok((display_path, text, mtime_nanos))
    }

    /// Safely resolves `target` strictly inside `self.workspace_root` (refusing
    /// traversal, out-of-root paths, and symlinks BEFORE creating directories)
    /// and durably persists `updated` via unique `create_new(true)` + `sync_all()` + rename.
    pub(super) fn write_workspace_file_atomic(&self, target: &str, updated: &str) -> Result<PathBuf, String> {
        if updated.len() as u64 > MAX_SCHEME_BRIDGE_FILE_BYTES {
            return Err(format!(
                "SchemeBridge write exceeds limit ({} > {} bytes)",
                updated.len(),
                MAX_SCHEME_BRIDGE_FILE_BYTES
            ));
        }
        let ws_canon = self.canonical_workspace_root()?;
        let confined = self.confine_scheme_workspace_path(target)?;
        if !confined.starts_with(&ws_canon) || confined == ws_canon {
            return Err(format!(
                "refusing SchemeBridge write outside workspace root: {}",
                confined.display()
            ));
        }
        let parent = confined
            .parent()
            .ok_or_else(|| format!("invalid target path: {target}"))?;
        if !parent.starts_with(&ws_canon) {
            return Err(format!(
                "refusing SchemeBridge parent dir outside workspace root: {}",
                parent.display()
            ));
        }
        if !parent.exists() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create dir {}: {e}", parent.display()))?;
        }
        let parent_canon = fs::canonicalize(parent)
            .map_err(|e| format!("canonicalize parent {}: {e}", parent.display()))?;
        if !parent_canon.starts_with(&ws_canon) {
            return Err(format!(
                "refusing SchemeBridge canonical parent escape: {}",
                parent_canon.display()
            ));
        }
        let fname = confined
            .file_name()
            .ok_or_else(|| format!("missing filename: {target}"))?;
        let resolved = parent_canon.join(fname);
        if let Ok(meta) = fs::symlink_metadata(&resolved)
            && meta.file_type().is_symlink()
        {
            return Err(format!(
                "refusing SchemeBridge write through leaf symlink: {}",
                resolved.display()
            ));
        }

        let seq = SCHEME_WRITE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(
            ".{}.marlin-tmp-{}-{}",
            fname.to_str().unwrap_or("org"),
            std::process::id(),
            seq
        );
        let tmp_path = parent_canon.join(tmp_name);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            opts.mode(0o600);
        }
        let mut tmp_file = opts
            .open(&tmp_path)
            .map_err(|e| format!("create temp {}: {e}", tmp_path.display()))?;
        if let Err(e) = tmp_file
            .write_all(updated.as_bytes())
            .and_then(|()| tmp_file.sync_all())
        {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("write temp {}: {e}", tmp_path.display()));
        }
        drop(tmp_file);

        if let Ok(meta) = fs::symlink_metadata(&resolved)
            && meta.file_type().is_symlink()
        {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "refusing SchemeBridge atomic rename over symlink: {}",
                resolved.display()
            ));
        }
        if let Err(e) = fs::rename(&tmp_path, &resolved) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("atomic rename {}: {e}", resolved.display()));
        }
        if let Ok(dir) = fs::File::open(&parent_canon) {
            let _ = dir.sync_all();
        }
        Ok(resolved)
    }

}

#[tonic::async_trait]
impl PackageBridge for UnifiedSchemeBridge {
    fn namespace(&self) -> &str {
        &self.namespace
    }

    fn owner_id(&self) -> &str {
        &self.owner_id
    }

    async fn query(
        &self,
        verb: &str,
        arg: Option<&str>,
        _raw_query: &str,
    ) -> Result<Vec<GraphRecordView>, String> {
        if self.namespace == "org" {
            self.rehydrate_org_task_bindings_once();
            if verb == "tasks" {
                return Ok(self.project_org_task_actor_records());
            }
        }
        let (resolved_arg, payload, mtime_nanos) = self.resolve_file_payload(verb, arg)?;
        let cache_key = format!("{}|{}|{}|{}", self.namespace, verb, resolved_arg, mtime_nanos);
        let ns = self.namespace.clone();
        let verb_owned = verb.to_owned();
        let arg_for_fg = resolved_arg.clone();
        let payload_for_fg = payload.clone();
        let backend_fg = Arc::clone(&self.backend);
        let ns_bg = self.namespace.clone();
        let verb_bg = verb.to_owned();
        let arg_bg = resolved_arg;
        let payload_bg = payload;
        let backend_bg = Arc::clone(&self.backend);

        self.cache
            .get_or_load(
                cache_key,
                false,
                || async move {
                    let arg_opt = if arg_for_fg.is_empty() {
                        None
                    } else {
                        Some(arg_for_fg.as_str())
                    };
                    backend_fg
                        .dispatch_query(&ns, &verb_owned, arg_opt, &payload_for_fg)
                        .await
                },
                move |_| async move {
                    let arg_opt = if arg_bg.is_empty() {
                        None
                    } else {
                        Some(arg_bg.as_str())
                    };
                    backend_bg
                        .dispatch_query(&ns_bg, &verb_bg, arg_opt, &payload_bg)
                        .await
                },
            )
            .await
    }

    async fn execute_command(
        &self,
        raw_command: &str,
    ) -> Result<Option<BridgeCommandOutcome>, String> {
        let trimmed = raw_command.trim();
        let prefix = format!("{}.", self.namespace);
        let Some(after_ns) = trimmed.strip_prefix(&prefix) else {
            return Ok(None);
        };
        let mut parts = after_ns.splitn(2, char::is_whitespace);
        let action = parts.next().unwrap_or("").trim();
        if action.is_empty() {
            return Ok(None);
        }
        let rest = parts.next().unwrap_or("").trim();
        // Governed workspace-confined Dired mutations:
        //   - `dired.mkdir <rel>`
        //   - `dired.touch <rel>`
        //   - `dired.rename <src>\t<dst>`
        //   - `dired.delete <rel>` (regular file or empty directory only — fail-closed)
        if self.namespace == "dired"
            && matches!(action, "mkdir" | "touch" | "rename" | "delete")
        {
            let summary = self.execute_confined_dired_command(action, rest)?;
            self.cache.clear();
            return Ok(Some(BridgeCommandOutcome {
                ok: true,
                summary,
                owner_id: self.owner_id.clone(),
                trajectory: None,
            }));
        }

        // Governed Org Babel execution: `org.babel-run <path>\t<block-name>\t<lang>\t<code>`
        // Confines `bpath` inside workspace_root before executing, runs inside scrubbed env
        // with strict 5s timeout & bounded 16KB concurrent pipe capture, then delegates to
        // Scheme `org.write-results` for parser-verified atomic `#+RESULTS:` persistence.
        if self.namespace == "org" && action == "babel-run" {
            let parts: Vec<&str> = rest.splitn(4, '\t').collect();
            if parts.len() < 4 {
                return Err(
                    "org.babel-run requires `<path>\\t<block-name>\\t<lang>\\t<code>`".to_owned(),
                );
            }
            let (bpath, bname, blang, bcode) = (
                parts[0].trim(),
                parts[1].trim(),
                parts[2].trim().to_ascii_lowercase(),
                parts[3],
            );
            let confined = self.confine_scheme_workspace_path(bpath)?;
            let payload_bytes = read_bounded_scheme_file(&confined, MAX_SCHEME_BRIDGE_FILE_BYTES)?;
            let payload = String::from_utf8(payload_bytes)
                .map_err(|e| format!("read {}: invalid UTF-8: {e}", confined.display()))?;
            let ws_canon = self.canonical_workspace_root()?;
            let output_text = run_confined_org_babel(&ws_canon, &blang, bcode).await?;
            let extra_payload = format!("{bname}\n{output_text}");
            let res = self
                .backend
                .dispatch_command("org", "write-results", Some(bpath), &extra_payload, &payload)
                .await?;
            if res.ok
                && let Some(updated) = res.updated_content.as_deref().filter(|s| !s.is_empty())
            {
                self.write_workspace_file_atomic(bpath, updated)?;
                self.cache.clear();
            }
            return Ok(Some(BridgeCommandOutcome {
                ok: res.ok,
                summary: res.summary,
                owner_id: self.owner_id.clone(),
                trajectory: None,
            }));
        }

        let (arg_str, extra_str) = if let Some((a, b)) = rest.split_once('\t') {
            (a.trim(), b.trim())
        } else if let Some((a, b)) = rest.split_once(char::is_whitespace) {
            (a.trim(), b.trim())
        } else {
            (rest, "")
        };

        let (resolved_arg, payload) = if !arg_str.is_empty() {
            let confined = self.confine_scheme_workspace_path(arg_str)?;
            match fs::symlink_metadata(&confined) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(format!(
                        "refusing symlink in SchemeBridge command read: {}",
                        confined.display()
                    ));
                }
                Ok(meta) if meta.is_file() => {
                    let bytes = read_bounded_scheme_file(&confined, MAX_SCHEME_BRIDGE_FILE_BYTES)?;
                    (
                        arg_str.to_owned(),
                        String::from_utf8_lossy(&bytes).into_owned(),
                    )
                }
                Ok(_) => (arg_str.to_owned(), String::new()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    (arg_str.to_owned(), String::new())
                }
                Err(e) => return Err(format!("lstat {}: {e}", confined.display())),
            }
        } else {
            (String::new(), String::new())
        };

        let arg_opt = if resolved_arg.is_empty() {
            None
        } else {
            Some(resolved_arg.as_str())
        };
        let res = self
            .backend
            .dispatch_command(&self.namespace, action, arg_opt, extra_str, &payload)
            .await?;

        let mut summary = res.summary;
        if res.ok
            && let Some(updated) = res.updated_content.as_deref().filter(|s| !s.is_empty())
        {
            let write_target = res
                .target_path
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(arg_opt)
                .ok_or_else(|| {
                    "SchemeBridge command returned content without target path".to_owned()
                })?;
            self.write_workspace_file_atomic(write_target, updated)?;
            self.cache.clear();
            if let Some(note) = self.sync_org_task_actor(action, write_target, extra_str, updated) {
                if !summary.is_empty() {
                    summary.push(' ');
                }
                summary.push_str(&note);
            }
        }

        Ok(Some(BridgeCommandOutcome {
            ok: res.ok,
            summary,
            owner_id: self.owner_id.clone(),
            trajectory: None,
        }))
    }
}

