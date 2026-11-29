// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unified Package Bridge framework (`PackageBridge`, `BridgeRegistry`, and
//! generic `SwrCache<K, V>`) for `marlin-agent-app-server`.
//!
//! All Rust-backed and Scheme-declared workbench packages (e.g. `magit`, `fs`,
//! and future `org-roam`, `lsp`, `treemacs`, `vterm`, `dired`) register into
//! one uniform registry instead of duplicating query routing, command dispatch,
//! background pre-warming, or stale-while-revalidate caching across gRPC
//! handlers. Performance improvements made to `SwrCache` or `BridgeRegistry`
//! automatically accelerate every registered package.

use std::{
    collections::{HashMap, HashSet},
    fs,
    future::Future,
    hash::Hash,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use tokio::io::AsyncReadExt;

/// Hard resident entry cap for `SwrCache` preventing unbounded memory growth.
pub const MAX_SWR_CACHE_ENTRIES: usize = 256;

struct InFlightGuard<K: Eq + Hash> {
    in_flight: Arc<Mutex<HashSet<K>>>,
    key: Option<K>,
}

impl<K: Eq + Hash> Drop for InFlightGuard<K> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            match self.in_flight.lock() {
                Ok(mut guard) => {
                    guard.remove(&key);
                }
                Err(poisoned) => {
                    poisoned.into_inner().remove(&key);
                }
            }
        }
    }
}

use crate::wire::marlin::projection::v1::{
    GraphRecordView, GraphTrajectoryEvent, QueryProjectGraphRequest, WorkspaceDiffSnapshot,
};

/// Uniform typed outcome returned by a `PackageBridge` mutation command.
#[derive(Clone, Debug)]
pub struct BridgeCommandOutcome {
    pub ok: bool,
    pub summary: String,
    pub owner_id: String,
    pub trajectory: Option<GraphTrajectoryEvent>,
}

/// Lock-free telemetry counters shared by every `SwrCache` and `BridgeRegistry`.
#[derive(Debug, Default)]
pub struct BridgeMetrics {
    pub cache_hits: AtomicU64,
    pub cache_misses: AtomicU64,
    pub swr_revalidations: AtomicU64,
    pub queries_dispatched: AtomicU64,
    pub commands_dispatched: AtomicU64,
}

impl BridgeMetrics {
    pub fn snapshot(&self) -> BridgeMetricsSnapshot {
        BridgeMetricsSnapshot {
            cache_hits: self.cache_hits.load(Ordering::Relaxed),
            cache_misses: self.cache_misses.load(Ordering::Relaxed),
            swr_revalidations: self.swr_revalidations.load(Ordering::Relaxed),
            queries_dispatched: self.queries_dispatched.load(Ordering::Relaxed),
            commands_dispatched: self.commands_dispatched.load(Ordering::Relaxed),
        }
    }
}

/// Point-in-time snapshot of `BridgeMetrics`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BridgeMetricsSnapshot {
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub swr_revalidations: u64,
    pub queries_dispatched: u64,
    pub commands_dispatched: u64,
}

/// Generic thread-safe TTL + Stale-While-Revalidate cache with coalesced
/// background refresh deduplication shared across all `PackageBridge` modules.
#[derive(Clone)]
pub struct SwrCache<K, V> {
    ttl: Duration,
    entries: Arc<RwLock<HashMap<K, (Instant, V)>>>,
    in_flight: Arc<Mutex<HashSet<K>>>,
    metrics: Arc<BridgeMetrics>,
}

impl<K, V> SwrCache<K, V>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Arc::new(RwLock::new(HashMap::new())),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            metrics: Arc::new(BridgeMetrics::default()),
        }
    }

    pub fn metrics(&self) -> BridgeMetricsSnapshot {
        self.metrics.snapshot()
    }

    /// Returns the cached value without spawning a refresh.
    pub fn get_cached(&self, key: &K) -> Option<V> {
        self.entries
            .read()
            .ok()
            .and_then(|map| map.get(key).map(|(_, v)| v.clone()))
    }

    /// Inserts `value` under all `keys` sharing the same capture timestamp,
    /// evicting oldest entries once `MAX_SWR_CACHE_ENTRIES` is reached.
    pub fn insert_keys(&self, keys: impl IntoIterator<Item = K>, value: V) {
        let now = Instant::now();
        if let Ok(mut map) = self.entries.write() {
            for k in keys {
                if !map.contains_key(&k) && map.len() >= MAX_SWR_CACHE_ENTRIES {
                    let oldest_key = map
                        .iter()
                        .min_by_key(|(_, (ts, _))| *ts)
                        .map(|(existing_k, _)| existing_k.clone());
                    if let Some(evict_k) = oldest_key {
                        map.remove(&evict_k);
                    }
                }
                map.insert(k, (now, value.clone()));
            }
        }
    }

    /// Invalidates all cached entries (e.g. after a SchemeBridge mutation write-back).
    pub fn clear(&self) {
        if let Ok(mut map) = self.entries.write() {
            map.clear();
        }
    }

    /// Spawns a deduplicated background refresh when a Tokio runtime is active.
    /// Concurrent requests for the same `key` coalesce into a single execution,
    /// and an RAII `InFlightGuard` clears `in_flight` even on task panic/cancel.
    pub fn spawn_background<F, Fut>(&self, key: K, loader: F)
    where
        F: FnOnce(K) -> Fut + Send + 'static,
        Fut: Future<Output = Result<V, String>> + Send + 'static,
    {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        {
            let Ok(mut guard) = self.in_flight.lock() else {
                return;
            };
            if !guard.insert(key.clone()) {
                return;
            }
        }
        let in_flight_guard = InFlightGuard {
            in_flight: Arc::clone(&self.in_flight),
            key: Some(key.clone()),
        };
        let cache = self.clone();
        handle.spawn(async move {
            let _guard = in_flight_guard;
            if let Ok(val) = loader(key.clone()).await {
                cache.insert_keys([key], val);
            }
        });
    }

    /// Synchronous Stale-While-Revalidate lookup for blocking/filesystem bridges:
    /// - `!force_refresh` + fresh entry -> immediate return.
    /// - `!force_refresh` + stale entry -> immediate return + coalesced background
    ///   `spawn_blocking` refresh when a Tokio runtime is active.
    /// - Cache miss or `force_refresh` -> executes `fg_loader` synchronously and caches.
    pub fn get_or_load_sync<Fg, Bg>(&self, key: K, force_refresh: bool, fg_loader: Fg, bg_loader: Bg) -> V
    where
        Fg: FnOnce() -> V,
        Bg: FnOnce(K) -> V + Send + 'static,
    {
        if !force_refresh {
            let cached = self
                .entries
                .read()
                .ok()
                .and_then(|map| map.get(&key).cloned());
            if let Some((captured_at, val)) = cached {
                self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
                if captured_at.elapsed() >= self.ttl {
                    self.metrics
                        .swr_revalidations
                        .fetch_add(1, Ordering::Relaxed);
                    self.spawn_background_blocking(key, bg_loader);
                }
                return val;
            }
        }
        self.metrics.cache_misses.fetch_add(1, Ordering::Relaxed);
        let val = fg_loader();
        self.insert_keys([key], val.clone());
        val
    }

    /// Spawns a deduplicated `spawn_blocking` refresh when a Tokio runtime is active.
    pub fn spawn_background_blocking<F>(&self, key: K, loader: F)
    where
        F: FnOnce(K) -> V + Send + 'static,
    {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        {
            let Ok(mut guard) = self.in_flight.lock() else {
                return;
            };
            if !guard.insert(key.clone()) {
                return;
            }
        }
        let in_flight_guard = InFlightGuard {
            in_flight: Arc::clone(&self.in_flight),
            key: Some(key.clone()),
        };
        let cache = self.clone();
        handle.spawn_blocking(move || {
            let _guard = in_flight_guard;
            let val = loader(key.clone());
            cache.insert_keys([key], val);
        });
    }

    /// Serves a value with Stale-While-Revalidate semantics:
    /// - `!force_refresh` + fresh cached entry -> immediate return (< 50µs).
    /// - `!force_refresh` + stale cached entry -> immediate return + coalesced
    ///   background refresh via `bg_loader`.
    /// - Cache miss or `force_refresh` -> awaits `fg_loader` and caches result.
    pub async fn get_or_load<Fg, FgFut, Bg, BgFut>(
        &self,
        key: K,
        force_refresh: bool,
        fg_loader: Fg,
        bg_loader: Bg,
    ) -> Result<V, String>
    where
        Fg: FnOnce() -> FgFut,
        FgFut: Future<Output = Result<V, String>>,
        Bg: FnOnce(K) -> BgFut + Send + 'static,
        BgFut: Future<Output = Result<V, String>> + Send + 'static,
    {
        if !force_refresh {
            let cached = self
                .entries
                .read()
                .ok()
                .and_then(|map| map.get(&key).cloned());
            if let Some((captured_at, val)) = cached {
                self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
                if captured_at.elapsed() >= self.ttl {
                    self.metrics
                        .swr_revalidations
                        .fetch_add(1, Ordering::Relaxed);
                    self.spawn_background(key, bg_loader);
                }
                return Ok(val);
            }
        }
        self.metrics.cache_misses.fetch_add(1, Ordering::Relaxed);
        let val = fg_loader().await?;
        self.insert_keys([key], val.clone());
        Ok(val)
    }
}

/// Uniform contract implemented by every Rust/Scheme package bridge module.
///
/// Adding a new workbench package (e.g. `org-roam`, `lsp`, `treemacs`, `vterm`)
/// only requires implementing this trait and calling `registry.register(Arc::new(...))`.
#[tonic::async_trait]
pub trait PackageBridge: Send + Sync {
    /// Short lowercase namespace routing `<namespace>:*` queries and `<namespace>.*` commands.
    fn namespace(&self) -> &str;

    /// Governance owner identifier emitted in typed denials & receipts (e.g. `"marlin.magit"`).
    fn owner_id(&self) -> &str;

    /// Optional non-blocking background pre-warm invoked when the host boots.
    fn prewarm(&self) {}

    /// Handles a `<namespace>:<verb>[@<arg>]` projection query.
    async fn query(
        &self,
        verb: &str,
        arg: Option<&str>,
        raw_query: &str,
    ) -> Result<Vec<GraphRecordView>, String>;

    /// Handles a `<namespace>.<action> [args]` UI mutation command.
    /// Read-only bridges keep the default `Ok(None)` implementation.
    async fn execute_command(
        &self,
        _raw_command: &str,
    ) -> Result<Option<BridgeCommandOutcome>, String> {
        Ok(None)
    }

    /// Optional fallback handler for untagged free-text projection queries
    /// (e.g. Helm multi-axis search queries without a `<ns>:` prefix).
    async fn fallback_query(
        &self,
        _req: &QueryProjectGraphRequest,
    ) -> Option<Vec<GraphRecordView>> {
        None
    }

    /// Optional live workspace diff projection for `WatchWorkspaceDiff`.
    async fn workspace_diff(&self) -> Option<WorkspaceDiffSnapshot> {
        None
    }
}

/// Typed mutation outcome returned by `SchemeBridgeBackend::dispatch_command`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SchemeCommandResult {
    pub ok: bool,
    pub summary: String,
    pub updated_content: Option<String>,
    pub target_path: Option<String>,
}

/// Resident single-threaded Gerbil Scheme VM backend plugged once into
/// `BridgeRegistry`. Every Scheme-owned package (`org`, `markdown`, `doc`,
/// `emacs`, `roam`, and any future Scheme module registered in `scheme/ui-bridge`)
/// is served through this single uniform trait with zero per-package Rust bridge boilerplate.
pub trait SchemeBridgeBackend: Send + Sync {
    /// Lists all namespaces dynamically exported by `scheme/ui-bridge`.
    fn namespaces(&self) -> Vec<String>;

    /// Invokes `marlin-scheme-bridge-dispatch(#(namespace verb arg payload))`
    /// over native Gerbil C-ABI FFI and returns projected `GraphRecordView` rows.
    fn dispatch_query(
        &self,
        namespace: &str,
        verb: &str,
        arg: Option<&str>,
        payload: &str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<GraphRecordView>, String>> + Send + 'static>,
    >;

    /// Invokes `marlin-scheme-bridge-command(#(namespace action arg extra payload))`
    /// over native Gerbil C-ABI FFI for interactive mutations (Org checkbox/TODO/capture,
    /// Emacs kill-ring/mark-ring/jumper/hooks, etc.).
    fn dispatch_command(
        &self,
        namespace: &str,
        action: &str,
        arg: Option<&str>,
        extra: &str,
        payload: &str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<SchemeCommandResult, String>> + Send + 'static>,
    > {
        let ns = namespace.to_owned();
        let act = action.to_owned();
        let _ = (arg, extra, payload);
        Box::pin(async move {
            Ok(SchemeCommandResult {
                ok: false,
                summary: format!("command {ns}.{act} not implemented by backend"),
                updated_content: None,
                target_path: None,
            })
        })
    }
}

const MAX_SCHEME_BRIDGE_FILE_BYTES: u64 = 512 * 1024;
const MAX_WORKSPACE_ORG_FILES: usize = 128;
const MAX_WORKSPACE_ORG_BUNDLE_BYTES: usize = 512 * 1024;
const SCHEME_BRIDGE_CACHE_TTL: Duration = Duration::from_secs(30);
static SCHEME_WRITE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn read_bounded_scheme_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let lmeta = fs::symlink_metadata(path)
        .map_err(|e| format!("lstat {}: {e}", path.display()))?;
    if lmeta.file_type().is_symlink() {
        return Err(format!(
            "refusing symlink in SchemeBridge read: {}",
            path.display()
        ));
    }
    if !lmeta.is_file() {
        return Err(format!(
            "refusing non-regular file in SchemeBridge read: {}",
            path.display()
        ));
    }
    if lmeta.len() > max_bytes {
        return Err(format!(
            "file exceeds Scheme bridge limit ({} > {} bytes): {}",
            lmeta.len(),
            max_bytes,
            path.display()
        ));
    }
    let file = fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let fmeta = file
        .metadata()
        .map_err(|e| format!("fstat {}: {e}", path.display()))?;
    if !fmeta.is_file() {
        return Err(format!(
            "refusing non-regular file descriptor in SchemeBridge read: {}",
            path.display()
        ));
    }
    let mut buf = Vec::with_capacity(fmeta.len().min(max_bytes) as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "file grew past Scheme bridge limit (> {} bytes): {}",
            max_bytes,
            path.display()
        ));
    }
    Ok(buf)
}

/// Single generic `PackageBridge` adapter serving ANY namespace declared inside
/// Gerbil Scheme (`scheme/ui-bridge`), backed by one shared `SwrCache` keyed by
/// `(namespace, verb, canonical_path, file_mtime_nanos)`.
#[derive(Clone)]
pub struct UnifiedSchemeBridge {
    namespace: String,
    owner_id: String,
    workspace_root: PathBuf,
    backend: Arc<dyn SchemeBridgeBackend>,
    cache: SwrCache<String, Vec<GraphRecordView>>,
    task_actors: Option<crate::TaskActorControlPlane>,
    org_task_bindings:
        Arc<Mutex<HashMap<marlin_agent_runtime::TaskActorId, (String, usize)>>>,
    reverse_sync_started: Arc<AtomicBool>,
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
        }
    }

    /// Attaches the live Session-free `TaskActorControlPlane` so `org.dispatch-task`
    /// and `org.complete-task` synchronize real `TaskActor` lifecycles with `.org` files.
    pub fn with_task_actors(mut self, task_actors: crate::TaskActorControlPlane) -> Self {
        self.task_actors = Some(task_actors);
        self
    }

    fn canonical_workspace_root(&self) -> Result<PathBuf, String> {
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
    fn confine_scheme_workspace_path(&self, raw: &str) -> Result<PathBuf, String> {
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

    fn collect_confined_dired_listing(&self, raw_dir: &str) -> Result<(String, String, u128), String> {
        let ws_canon = self.canonical_workspace_root()?;
        let trimmed = raw_dir.trim();
        let target_dir = if trimmed.is_empty() || trimmed == "." || trimmed == "*" {
            ws_canon.clone()
        } else {
            self.confine_scheme_workspace_path(trimmed)?
        };
        let meta = fs::symlink_metadata(&target_dir)
            .map_err(|e| format!("lstat {}: {e}", target_dir.display()))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(format!("dired requires a workspace directory: {}", target_dir.display()));
        }
        let mut dirs: Vec<(String, u64, u128)> = Vec::new();
        let mut files: Vec<(String, u64, u128)> = Vec::new();
        let entries = fs::read_dir(&target_dir)
            .map_err(|e| format!("read_dir {}: {e}", target_dir.display()))?;
        for entry in entries.flatten().take(256) {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let p = entry.path();
            let rel = p
                .strip_prefix(&ws_canon)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            let m = entry.metadata().ok();
            let sz = m.as_ref().map(|x| x.len()).unwrap_or(0);
            let mt = m
                .and_then(|x| x.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            if ft.is_dir() {
                dirs.push((rel, 0, mt));
            } else if ft.is_file() {
                files.push((rel, sz, mt));
            }
        }
        dirs.sort_by(|a, b| a.0.cmp(&b.0));
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out = String::new();
        let mut agg: u128 = (dirs.len() + files.len()) as u128;
        for (rel, _, mt) in dirs {
            agg = agg.wrapping_mul(1099511628211).wrapping_add(mt);
            out.push_str("dir\t");
            out.push_str(&rel);
            out.push_str("\t0\n");
        }
        for (rel, sz, mt) in files {
            agg = agg.wrapping_mul(1099511628211).wrapping_add(mt);
            out.push_str("file\t");
            out.push_str(&rel);
            out.push('\t');
            out.push_str(&sz.to_string());
            out.push('\n');
        }
        let rel_dir = target_dir
            .strip_prefix(&ws_canon)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| ".".to_owned());
        Ok((rel_dir, out, agg))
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
    fn write_workspace_file_atomic(&self, target: &str, updated: &str) -> Result<PathBuf, String> {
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

    /// Confined workspace-root Dired filesystem mutation helper (`mkdir`, `touch`,
    /// `rename`, `delete`). Refuses workspace root, `.git`, traversal, and symlinks;
    /// `delete` removes only a regular file or an empty directory (fail-closed).
    fn execute_confined_dired_command(&self, action: &str, rest: &str) -> Result<String, String> {
        let ws_canon = self.canonical_workspace_root()?;
        let guard_not_root_or_git = |p: &Path, label: &str| -> Result<(), String> {
            if !p.starts_with(&ws_canon) || p == ws_canon {
                return Err(format!("refusing dired.{action} on workspace root: {label}"));
            }
            if p.components()
                .any(|c| matches!(c, Component::Normal(part) if part == ".git"))
            {
                return Err(format!("refusing dired.{action} inside .git: {label}"));
            }
            Ok(())
        };

        match action {
            "mkdir" => {
                let raw = rest.trim();
                let confined = self.confine_scheme_workspace_path(raw)?;
                guard_not_root_or_git(&confined, raw)?;
                if let Ok(meta) = fs::symlink_metadata(&confined) {
                    if meta.file_type().is_symlink() {
                        return Err(format!("refusing dired.mkdir over symlink: {raw}"));
                    }
                    if !meta.is_dir() {
                        return Err(format!("dired.mkdir target exists as file: {raw}"));
                    }
                } else {
                    fs::create_dir_all(&confined)
                        .map_err(|e| format!("dired.mkdir {raw}: {e}"))?;
                }
                Ok(format!("Created directory {raw}"))
            }
            "touch" => {
                let raw = rest.trim();
                let confined = self.confine_scheme_workspace_path(raw)?;
                guard_not_root_or_git(&confined, raw)?;
                match fs::symlink_metadata(&confined) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(format!("refusing dired.touch over symlink: {raw}"));
                    }
                    Ok(meta) if meta.is_dir() => {
                        return Err(format!("dired.touch target is a directory: {raw}"));
                    }
                    Ok(_) => return Ok(format!("Touched existing file {raw}")),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(format!("lstat {raw}: {e}")),
                }
                let parent = confined
                    .parent()
                    .ok_or_else(|| format!("invalid dired.touch path: {raw}"))?;
                if !parent.starts_with(&ws_canon) {
                    return Err(format!("refusing dired.touch parent outside root: {raw}"));
                }
                if !parent.exists() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("create parent for {raw}: {e}"))?;
                }
                let parent_canon = fs::canonicalize(parent)
                    .map_err(|e| format!("canonicalize parent for {raw}: {e}"))?;
                if !parent_canon.starts_with(&ws_canon) {
                    return Err(format!("refusing dired.touch canonical parent escape: {raw}"));
                }
                let fname = confined
                    .file_name()
                    .ok_or_else(|| format!("missing filename for dired.touch: {raw}"))?;
                let target = parent_canon.join(fname);
                let mut opts = fs::OpenOptions::new();
                opts.write(true).create_new(true);
                #[cfg(unix)]
                {
                    opts.mode(0o600);
                }
                opts.open(&target)
                    .map_err(|e| format!("dired.touch {raw}: {e}"))?;
                Ok(format!("Created file {raw}"))
            }
            "rename" => {
                let (src_raw, dst_raw) = if let Some((a, b)) = rest.split_once('\t') {
                    (a.trim(), b.trim())
                } else if let Some((a, b)) = rest.split_once(char::is_whitespace) {
                    (a.trim(), b.trim())
                } else {
                    return Err("dired.rename requires `<src>\\t<dst>`".to_owned());
                };
                if src_raw.is_empty() || dst_raw.is_empty() {
                    return Err("dired.rename requires non-empty `<src>` and `<dst>`".to_owned());
                }
                let src = self.confine_scheme_workspace_path(src_raw)?;
                let dst = self.confine_scheme_workspace_path(dst_raw)?;
                guard_not_root_or_git(&src, src_raw)?;
                guard_not_root_or_git(&dst, dst_raw)?;
                let src_meta = fs::symlink_metadata(&src)
                    .map_err(|e| format!("dired.rename source {src_raw}: {e}"))?;
                if src_meta.file_type().is_symlink() {
                    return Err(format!("refusing dired.rename of symlink: {src_raw}"));
                }
                if let Ok(dst_meta) = fs::symlink_metadata(&dst) {
                    if dst_meta.file_type().is_symlink() {
                        return Err(format!("refusing dired.rename over symlink: {dst_raw}"));
                    }
                    return Err(format!("dired.rename destination already exists: {dst_raw}"));
                }
                let dst_parent = dst
                    .parent()
                    .ok_or_else(|| format!("invalid dired.rename destination: {dst_raw}"))?;
                if !dst_parent.starts_with(&ws_canon) {
                    return Err(format!("refusing dired.rename destination parent outside root: {dst_raw}"));
                }
                if !dst_parent.exists() {
                    fs::create_dir_all(dst_parent)
                        .map_err(|e| format!("create dir for {dst_raw}: {e}"))?;
                }
                let dst_parent_canon = fs::canonicalize(dst_parent)
                    .map_err(|e| format!("canonicalize destination parent {dst_raw}: {e}"))?;
                if !dst_parent_canon.starts_with(&ws_canon) {
                    return Err(format!("refusing dired.rename canonical parent escape: {dst_raw}"));
                }
                let dst_name = dst
                    .file_name()
                    .ok_or_else(|| format!("missing filename for dired.rename: {dst_raw}"))?;
                let resolved_dst = dst_parent_canon.join(dst_name);
                fs::rename(&src, &resolved_dst)
                    .map_err(|e| format!("dired.rename {src_raw} -> {dst_raw}: {e}"))?;
                Ok(format!("Renamed {src_raw} -> {dst_raw}"))
            }
            "delete" => {
                let raw = rest.trim();
                let confined = self.confine_scheme_workspace_path(raw)?;
                guard_not_root_or_git(&confined, raw)?;
                let meta = fs::symlink_metadata(&confined)
                    .map_err(|e| format!("dired.delete {raw}: {e}"))?;
                if meta.file_type().is_symlink() {
                    return Err(format!("refusing dired.delete on symlink: {raw}"));
                }
                if meta.is_file() {
                    fs::remove_file(&confined)
                        .map_err(|e| format!("dired.delete file {raw}: {e}"))?;
                    Ok(format!("Deleted file {raw}"))
                } else if meta.is_dir() {
                    fs::remove_dir(&confined).map_err(|e| {
                        format!("dired.delete empty directory {raw} (non-empty dirs refused): {e}")
                    })?;
                    Ok(format!("Deleted directory {raw}"))
                } else {
                    Err(format!("refusing dired.delete on special file: {raw}"))
                }
            }
            _ => Err(format!("unsupported dired action: {action}")),
        }
    }

    /// Synchronizes `org.dispatch-task` and `org.complete-task` with the mounted
    /// Rust `TaskActorControlPlane`, turning `*Org Agenda*` into a live control
    /// surface backed by `TaskActorRuntimeRegistry` & pinned-Index Workbench tabs,
    /// and ensures the reverse watcher auto-syncs terminal actor states back to `.org`.
    fn sync_org_task_actor(
        &self,
        action: &str,
        write_target: &str,
        extra: &str,
        updated_org: &str,
    ) -> Option<String> {
        if self.namespace != "org" {
            return None;
        }
        let cp = self.task_actors.as_ref()?;
        if action != "dispatch-task" && action != "complete-task" {
            return None;
        }
        let mut parts = extra.split('\t');
        let line_num = parts
            .next()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(1);
        let arg1 = parts.next().map(str::trim).unwrap_or("");
        let (headline_title, prop_task_id) =
            extract_org_headline_and_task_id(updated_org, line_num);

        match action {
            "dispatch-task" => {
                let raw_tid = if !prop_task_id.is_empty() {
                    prop_task_id
                } else if !arg1.is_empty() {
                    arg1.to_owned()
                } else {
                    format!("task-L{line_num}")
                };
                let task_id = marlin_agent_runtime::TaskActorId::new(raw_tid.clone()).ok()?;
                let title = if headline_title.is_empty() {
                    raw_tid.clone()
                } else {
                    headline_title
                };
                let cursor = match cp.register_actor(crate::RegisterTaskActorRequest {
                    task_id: task_id.clone(),
                    title,
                    scope_mode: marlin_agent_runtime::TaskActorScopeMode::Project,
                }) {
                    Ok(c) => c,
                    Err(_) => cp.snapshot().actors.get(&task_id)?.cursor.clone(),
                };
                let seq = SCHEME_WRITE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
                let req_id = marlin_agent_runtime::DispatchRequestId::new(format!(
                    "org-dispatch-{raw_tid}-{seq}"
                ))
                .ok()?;
                let envelope = marlin_agent_runtime::MarlinDispatchEnvelope {
                    request_id: req_id,
                    task_id: task_id.clone(),
                    operation: marlin_agent_runtime::GraphDispatchOperation::ExecuteFrontier,
                    fencing_epoch: cursor.fencing_epoch,
                    scope_mode: cursor.scope_mode,
                    join_node_id: None,
                    substrate_target: marlin_agent_runtime::GraphSubstrateTarget::PureMemory,
                };
                match cp.admit_dispatch(envelope) {
                    Ok(_) => {
                        if let Ok(mut guard) = self.org_task_bindings.lock() {
                            guard.insert(task_id.clone(), (write_target.to_owned(), line_num));
                        }
                        self.ensure_org_task_reverse_sync_watcher();
                        let epoch = cp
                            .snapshot()
                            .actors
                            .get(&task_id)
                            .map(|r| r.cursor.fencing_epoch.value())
                            .unwrap_or(cursor.fencing_epoch.value());
                        Some(format!("[TaskActor {raw_tid} running epoch={epoch}]"))
                    }
                    Err(err) => Some(format!("[TaskActor {raw_tid} dispatch skipped: {err}]")),
                }
            }
            "complete-task" => {
                let raw_tid = if !prop_task_id.is_empty() {
                    prop_task_id
                } else {
                    parts.next().map(str::trim).unwrap_or("").to_owned()
                };
                if raw_tid.is_empty() {
                    return None;
                }
                let task_id = marlin_agent_runtime::TaskActorId::new(raw_tid.clone()).ok()?;
                if let Ok(mut guard) = self.org_task_bindings.lock() {
                    guard.remove(&task_id);
                }
                let cursor = cp.snapshot().actors.get(&task_id)?.cursor.clone();
                let receipt_status = match arg1.to_ascii_lowercase().as_str() {
                    "failed" | "aborted" | "error" => {
                        marlin_agent_runtime::ExecutionReceiptStatus::Failed
                    }
                    _ => marlin_agent_runtime::ExecutionReceiptStatus::Settled,
                };
                let seq = SCHEME_WRITE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
                let req_id = marlin_agent_runtime::DispatchRequestId::new(format!(
                    "org-complete-{raw_tid}-{seq}"
                ))
                .ok()?;
                let receipt = marlin_agent_runtime::MarlinExecutionReceipt {
                    request_id: req_id,
                    task_id,
                    fencing_epoch: cursor.fencing_epoch,
                    status: receipt_status,
                };
                match cp.reconcile_receipt(&receipt) {
                    Ok(dec) => Some(format!(
                        "[TaskActor {raw_tid} {:?} epoch={}]",
                        dec.next_status,
                        dec.next_epoch.value()
                    )),
                    Err(err) => Some(format!("[TaskActor {raw_tid} reconcile skipped: {err}]")),
                }
            }
            _ => None,
        }
    }

    /// Lazily spawns ONE background Tokio watcher on `TaskActorControlPlane::subscribe_workbench_tabs()`
    /// so external `TaskActor` terminal transitions (`Settled` / `Failed` / `Aborted`) automatically
    /// invoke `org.complete-task`, atomically update the linked `.org` file, and clear SWR cache.
    fn ensure_org_task_reverse_sync_watcher(&self) {
        let Some(cp) = self.task_actors.clone() else {
            return;
        };
        if self
            .reverse_sync_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.reverse_sync_started.store(false, Ordering::SeqCst);
            return;
        };
        let bridge = self.clone();
        let mut tabs_rx = cp.subscribe_workbench_tabs();
        handle.spawn(async move {
            while tabs_rx.changed().await.is_ok() {
                let snap = cp.snapshot();
                let mut completed: Vec<(marlin_agent_runtime::TaskActorId, String, usize, &'static str)> =
                    Vec::new();
                if let Ok(mut guard) = bridge.org_task_bindings.lock() {
                    let terminal_keys: Vec<_> = guard
                        .iter()
                        .filter_map(|(tid, (path, line))| {
                            let rec = snap.actors.get(tid)?;
                            let st = match rec.cursor.status {
                                marlin_agent_runtime::TaskActorStatus::Settled => "done",
                                marlin_agent_runtime::TaskActorStatus::Failed => "failed",
                                marlin_agent_runtime::TaskActorStatus::Aborted => "aborted",
                                _ => return None,
                            };
                            Some((tid.clone(), path.clone(), *line, st))
                        })
                        .collect();
                    for item in terminal_keys {
                        guard.remove(&item.0);
                        completed.push(item);
                    }
                }
                for (_tid, org_path, line_num, status_str) in completed {
                    let Ok(confined) = bridge.confine_scheme_workspace_path(&org_path) else {
                        continue;
                    };
                    let Ok(bytes) = read_bounded_scheme_file(&confined, MAX_SCHEME_BRIDGE_FILE_BYTES)
                    else {
                        continue;
                    };
                    let payload = String::from_utf8_lossy(&bytes).into_owned();
                    let extra = format!("{line_num}\t{status_str}");
                    if let Ok(res) = bridge
                        .backend
                        .dispatch_command("org", "complete-task", Some(&org_path), &extra, &payload)
                        .await
                        && res.ok
                        && let Some(updated) =
                            res.updated_content.as_deref().filter(|s| !s.is_empty())
                    {
                        let _ = bridge.write_workspace_file_atomic(&org_path, updated);
                        bridge.cache.clear();
                    }
                }
            }
        });
    }
}

/// Extracts the Org headline title at 1-based `target_line` and any `:TASK_ID:`
/// property in the `:PROPERTIES:` drawer immediately following that headline.
fn extract_org_headline_and_task_id(org_text: &str, target_line: usize) -> (String, String) {
    let lines: Vec<&str> = org_text.lines().collect();
    if target_line == 0 || target_line > lines.len() {
        return (String::new(), String::new());
    }
    let idx = target_line - 1;
    let raw_headline = lines[idx].trim_start_matches('*').trim();
    let title = raw_headline
        .split_whitespace()
        .skip_while(|tok| {
            matches!(
                *tok,
                "TODO" | "NEXT" | "IN_PROGRESS" | "WAITING" | "DONE" | "CANCELED"
            ) || (tok.starts_with("[#") && tok.ends_with(']'))
        })
        .take_while(|tok| !(tok.starts_with(':') && tok.ends_with(':') && tok.len() > 2))
        .collect::<Vec<_>>()
        .join(" ");

    let mut task_id = String::new();
    let mut in_drawer = false;
    for &ln in &lines[(idx + 1)..] {
        let trimmed = ln.trim();
        if trimmed.starts_with('*') && trimmed.trim_start_matches('*').starts_with(' ') {
            break;
        }
        if trimmed.eq_ignore_ascii_case(":PROPERTIES:") {
            in_drawer = true;
            continue;
        }
        if in_drawer {
            if trimmed.eq_ignore_ascii_case(":END:") {
                break;
            }
            if let Some(rest) = trimmed
                .strip_prefix(":TASK_ID:")
                .or_else(|| trimmed.strip_prefix(":task_id:"))
            {
                task_id = rest.trim().to_owned();
                break;
            }
        }
    }
    (title, task_id)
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

const MAX_ORG_BABEL_OUTPUT_BYTES: usize = 16 * 1024;
const ORG_BABEL_TIMEOUT: Duration = Duration::from_secs(5);
const ORG_BABEL_ALLOWED_ENV: &[&str] = &["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL"];

async fn read_async_pipe_bounded<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> std::io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    let mut scratch = [0u8; 4096];
    loop {
        let n = reader.read(&mut scratch).await?;
        if n == 0 {
            break;
        }
        if kept.len() < max_bytes {
            let room = max_bytes - kept.len();
            kept.extend_from_slice(&scratch[..n.min(room)]);
        }
    }
    Ok(kept)
}

/// Governed Org Babel runner confined to `workspace_root` with a strict
/// interpreter allowlist, scrubbed env allowlist (SM24), 5-second timeout, and
/// bounded concurrent 16KB pipe drain (SM20).
async fn run_confined_org_babel(
    workspace_root: &Path,
    lang: &str,
    code: &str,
) -> Result<String, String> {
    let (program, args): (&str, Vec<&str>) = match lang {
        "sh" | "shell" => ("/bin/sh", vec!["-c", code]),
        "bash" => ("/bin/bash", vec!["-c", code]),
        "python" | "python3" => ("python3", vec!["-c", code]),
        other => {
            return Err(format!(
                "org.babel-run denied unsupported language '{other}' (allowed: sh, bash, python3)"
            ));
        }
    };
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(workspace_root)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for key in ORG_BABEL_ALLOWED_ENV {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("org.babel-run failed to launch {program}: {e}"))?;
    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "org.babel-run missing stdout pipe".to_owned())?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| "org.babel-run missing stderr pipe".to_owned())?;

    let (status, stdout, stderr) = tokio::time::timeout(ORG_BABEL_TIMEOUT, async {
        let (wait_res, out_res, err_res) = tokio::join!(
            child.wait(),
            read_async_pipe_bounded(stdout_pipe, MAX_ORG_BABEL_OUTPUT_BYTES),
            read_async_pipe_bounded(stderr_pipe, MAX_ORG_BABEL_OUTPUT_BYTES),
        );
        let status = wait_res.map_err(|e| format!("org.babel-run wait failed: {e}"))?;
        let out = out_res.map_err(|e| format!("org.babel-run stdout read failed: {e}"))?;
        let err = err_res.map_err(|e| format!("org.babel-run stderr read failed: {e}"))?;
        Ok::<_, String>((status, out, err))
    })
    .await
    .map_err(|_| {
        format!(
            "org.babel-run timed out after {}s",
            ORG_BABEL_TIMEOUT.as_secs()
        )
    })??;

    let mut combined = stdout;
    if !stderr.is_empty() && combined.len() < MAX_ORG_BABEL_OUTPUT_BYTES {
        if !combined.is_empty() && !combined.ends_with(b"\n") {
            combined.push(b'\n');
        }
        let room = MAX_ORG_BABEL_OUTPUT_BYTES.saturating_sub(combined.len());
        combined.extend_from_slice(&stderr[..stderr.len().min(room)]);
    }
    let text = String::from_utf8_lossy(&combined).trim_end().to_owned();
    if !status.success() {
        return Err(if text.is_empty() {
            format!("org.babel-run exited with {status}")
        } else {
            format!("org.babel-run failed ({status}): {text}")
        });
    }
    Ok(text)
}

/// Unified `PackageBridge` serving Scheme-projected Major/Minor/Polymode &
/// Consult virtual-source registry records under the `modes:*` namespace.
#[derive(Clone, Default)]
pub struct SchemeModesBridge {
    records: Arc<RwLock<Vec<GraphRecordView>>>,
}

impl SchemeModesBridge {
    pub fn new(records: Vec<GraphRecordView>) -> Self {
        Self {
            records: Arc::new(RwLock::new(records)),
        }
    }

    pub fn replace_records(&self, records: Vec<GraphRecordView>) {
        if let Ok(mut guard) = self.records.write() {
            *guard = records;
        }
    }
}

#[tonic::async_trait]
impl PackageBridge for SchemeModesBridge {
    fn namespace(&self) -> &'static str {
        "modes"
    }

    fn owner_id(&self) -> &'static str {
        "marlin.scheme.modes"
    }

    async fn query(
        &self,
        _verb: &str,
        _arg: Option<&str>,
        _raw_query: &str,
    ) -> Result<Vec<GraphRecordView>, String> {
        let recs = self
            .records
            .read()
            .map_err(|_| "scheme modes bridge lock poisoned".to_owned())?
            .clone();
        Ok(recs)
    }
}

/// Central thread-safe registry routing all package projection queries
/// (`<ns>:<verb>[@<arg>]`), untagged fallback searches, workspace diffs,
/// and UI mutation commands (`<ns>.<action> ...`).
#[derive(Clone, Default)]
pub struct BridgeRegistry {
    bridges: Arc<RwLock<HashMap<String, Arc<dyn PackageBridge>>>>,
    fallback: Arc<RwLock<Option<Arc<dyn PackageBridge>>>>,
    metrics: Arc<BridgeMetrics>,
}

impl BridgeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers (or replaces) a package bridge under its `namespace()` and
    /// immediately triggers its non-blocking `prewarm()` hook.
    pub fn register(&self, bridge: Arc<dyn PackageBridge>) {
        let ns = bridge.namespace().to_ascii_lowercase();
        bridge.prewarm();
        if let Ok(mut map) = self.bridges.write() {
            map.insert(ns, bridge);
        }
    }

    /// Registers a package bridge as both its `<namespace>:*` owner AND the
    /// fallback handler for untagged free-text projection queries (e.g. Helm).
    pub fn register_fallback(&self, bridge: Arc<dyn PackageBridge>) {
        self.register(Arc::clone(&bridge));
        if let Ok(mut slot) = self.fallback.write() {
            *slot = Some(bridge);
        }
    }

    /// Dispatches an untagged free-text projection query to the registered
    /// fallback search bridge (if any).
    pub async fn dispatch_fallback_query(
        &self,
        req: &QueryProjectGraphRequest,
    ) -> Option<Vec<GraphRecordView>> {
        let fb = self.fallback.read().ok()?.clone()?;
        self.metrics
            .queries_dispatched
            .fetch_add(1, Ordering::Relaxed);
        fb.fallback_query(req).await
    }

    /// Queries registered bridges for a live `WorkspaceDiffSnapshot` without
    /// coupling `MyGoBridgeHost` to any concrete VCS bridge type.
    pub async fn workspace_diff(&self) -> Option<WorkspaceDiffSnapshot> {
        let snapshot_list: Vec<Arc<dyn PackageBridge>> = match self.bridges.read() {
            Ok(m) => m.values().cloned().collect(),
            Err(_) => return None,
        };
        for bridge in snapshot_list {
            if let Some(diff) = bridge.workspace_diff().await {
                return Some(diff);
            }
        }
        None
    }

    /// Dynamically wires EVERY namespace exported by a resident Gerbil Scheme
    /// `SchemeBridgeBackend` into this registry behind one shared `SwrCache`.
    pub fn register_scheme_backend(
        &self,
        workspace_root: PathBuf,
        backend: Arc<dyn SchemeBridgeBackend>,
    ) -> Vec<String> {
        self.register_scheme_backend_with_task_actors(workspace_root, backend, None)
    }

    /// Dynamically wires EVERY namespace exported by a resident Gerbil Scheme
    /// `SchemeBridgeBackend`, optionally binding the live `TaskActorControlPlane`
    /// so `org.dispatch-task` / `org.complete-task` drive real `TaskActor` cursors.
    pub fn register_scheme_backend_with_task_actors(
        &self,
        workspace_root: PathBuf,
        backend: Arc<dyn SchemeBridgeBackend>,
        task_actors: Option<crate::TaskActorControlPlane>,
    ) -> Vec<String> {
        let shared_cache = SwrCache::new(SCHEME_BRIDGE_CACHE_TTL);
        let namespaces = backend.namespaces();
        for ns in &namespaces {
            let mut bridge = UnifiedSchemeBridge::new(
                ns.clone(),
                workspace_root.clone(),
                Arc::clone(&backend),
                shared_cache.clone(),
            );
            if let Some(cp) = task_actors.as_ref() {
                bridge = bridge.with_task_actors(cp.clone());
            }
            self.register(Arc::new(bridge));
        }
        namespaces
    }

    /// Lists all currently registered package namespaces (sorted deterministically).
    pub fn namespaces(&self) -> Vec<String> {
        let mut names: Vec<String> = match self.bridges.read() {
            Ok(m) => m.keys().cloned().collect(),
            Err(poisoned) => poisoned.into_inner().keys().cloned().collect(),
        };
        names.sort();
        names
    }

    pub fn metrics(&self) -> BridgeMetricsSnapshot {
        self.metrics.snapshot()
    }

    /// Parses `<namespace>:<verb>[@<arg>]` and dispatches to the matching
    /// registered `PackageBridge`. Returns `None` when no bridge owns the prefix.
    pub async fn dispatch_query(&self, raw_query: &str) -> Option<Result<Vec<GraphRecordView>, String>> {
        let trimmed = raw_query.trim();
        let (ns_raw, rest) = trimmed.split_once(':')?;
        let ns = ns_raw.trim().to_ascii_lowercase();
        let bridge = self.bridges.read().ok()?.get(&ns).cloned()?;
        self.metrics
            .queries_dispatched
            .fetch_add(1, Ordering::Relaxed);

        let (verb, arg) = match rest.split_once('@') {
            Some((v, a)) => {
                let a = a.trim();
                (v.trim(), if a.is_empty() { None } else { Some(a) })
            }
            None => (rest.trim(), None),
        };
        Some(bridge.query(verb, arg, trimmed).await)
    }

    /// Parses `<namespace>.<action> ...` and dispatches to the matching
    /// registered `PackageBridge`. Returns `Ok(None)` when no bridge owns the command.
    pub async fn dispatch_command(
        &self,
        raw_command: &str,
    ) -> Result<Option<BridgeCommandOutcome>, (String, String)> {
        let trimmed = raw_command.trim();
        let first_tok = trimmed.split_whitespace().next().unwrap_or("");
        let Some((ns_raw, _)) = first_tok.split_once('.') else {
            return Ok(None);
        };
        let ns = ns_raw.trim().to_ascii_lowercase();
        let Some(bridge) = self
            .bridges
            .read()
            .ok()
            .and_then(|m| m.get(&ns).cloned())
        else {
            return Ok(None);
        };
        self.metrics
            .commands_dispatched
            .fetch_add(1, Ordering::Relaxed);
        let owner = bridge.owner_id().to_owned();
        bridge
            .execute_command(trimmed)
            .await
            .map_err(|err| (owner, err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::marlin::projection::v1::GraphVisibleSurface;

    struct EchoPackageBridge {
        cache: SwrCache<String, String>,
        calls: Arc<AtomicU64>,
    }

    impl EchoPackageBridge {
        fn new() -> Self {
            Self {
                cache: SwrCache::new(Duration::from_secs(5)),
                calls: Arc::new(AtomicU64::new(0)),
            }
        }
    }

    #[tonic::async_trait]
    impl PackageBridge for EchoPackageBridge {
        fn namespace(&self) -> &'static str {
            "demo"
        }

        fn owner_id(&self) -> &'static str {
            "marlin.demo"
        }

        async fn query(
            &self,
            verb: &str,
            arg: Option<&str>,
            _raw_query: &str,
        ) -> Result<Vec<GraphRecordView>, String> {
            let key = format!("{verb}:{}", arg.unwrap_or(""));
            let force = verb == "refresh";
            let calls = Arc::clone(&self.calls);
            let bg_calls = Arc::clone(&self.calls);
            let val = self
                .cache
                .get_or_load(
                    key.clone(),
                    force,
                    || async move {
                        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                        Ok(format!("v{n}"))
                    },
                    move |_| async move {
                        let n = bg_calls.fetch_add(1, Ordering::SeqCst) + 1;
                        Ok(format!("v{n}"))
                    },
                )
                .await?;
            Ok(vec![GraphRecordView {
                record_id: format!("demo:{key}"),
                surface: GraphVisibleSurface::Workspace as i32,
                kind: "demo.item".to_owned(),
                title: val,
                summary: arg.unwrap_or("").to_owned(),
                source_path: None,
                start_line: None,
                end_line: None,
                facets: HashMap::new(),
            }])
        }

        async fn execute_command(
            &self,
            raw_command: &str,
        ) -> Result<Option<BridgeCommandOutcome>, String> {
            if raw_command == "demo.ping" {
                return Ok(Some(BridgeCommandOutcome {
                    ok: true,
                    summary: "pong".to_owned(),
                    owner_id: self.owner_id().to_owned(),
                    trajectory: None,
                }));
            }
            Ok(None)
        }
    }

    #[tokio::test]
    async fn unified_registry_routes_queries_commands_and_swr_cache() {
        let reg = BridgeRegistry::new();
        let demo = Arc::new(EchoPackageBridge::new());
        reg.register(demo.clone());
        assert_eq!(reg.namespaces(), vec!["demo".to_owned()]);

        // First query misses cache -> v1
        let r1 = reg
            .dispatch_query("demo:status@/repo")
            .await
            .expect("handled")
            .expect("ok");
        assert_eq!(r1[0].title, "v1");

        // Second query hits SwrCache -> still v1 without re-invoking loader
        let r2 = reg
            .dispatch_query("demo:status@/repo")
            .await
            .expect("handled")
            .expect("ok");
        assert_eq!(r2[0].title, "v1");
        assert_eq!(demo.cache.metrics().cache_hits, 1);

        // Command dispatch routes cleanly to demo.ping
        let out = reg
            .dispatch_command("demo.ping")
            .await
            .expect("ok")
            .expect("handled");
        assert!(out.ok);
        assert_eq!(out.summary, "pong");
        assert_eq!(out.owner_id, "marlin.demo");

        // Unregistered namespace returns None cleanly
        assert!(reg.dispatch_query("unknown:foo").await.is_none());
        assert!(reg.dispatch_command("unknown.bar").await.expect("ok").is_none());
    }

    struct MockOrgTaskBackend;

    impl SchemeBridgeBackend for MockOrgTaskBackend {
        fn namespaces(&self) -> Vec<String> {
            vec!["org".to_owned()]
        }

        fn dispatch_query(
            &self,
            _namespace: &str,
            _verb: &str,
            _arg: Option<&str>,
            _payload: &str,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<Vec<GraphRecordView>, String>> + Send + 'static>,
        > {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn dispatch_command(
            &self,
            _namespace: &str,
            action: &str,
            arg: Option<&str>,
            _extra: &str,
            _payload: &str,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<SchemeCommandResult, String>> + Send + 'static>,
        > {
            let act = action.to_owned();
            let target = arg.unwrap_or("roadmap.org").to_owned();
            Box::pin(async move {
                let updated = if act == "dispatch-task" {
                    "#+title: Demo\n* IN_PROGRESS Ship N1\n:PROPERTIES:\n:TASK_ID: task-n1\n:WORKTREE: wt/task-n1\n:TASK_STATUS: running\n:END:\n"
                } else {
                    "#+title: Demo\n* DONE Ship N1\n:PROPERTIES:\n:TASK_ID: task-n1\n:WORKTREE: wt/task-n1\n:TASK_STATUS: done\n:END:\n"
                };
                Ok(SchemeCommandResult {
                    ok: true,
                    summary: format!("mock {act}"),
                    updated_content: Some(updated.to_owned()),
                    target_path: Some(target),
                })
            })
        }
    }

    #[tokio::test]
    async fn org_dispatch_and_complete_sync_live_task_actor_control_plane() {
        let dir = std::env::temp_dir().join(format!(
            "marlin-org-task-sync-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        fs::write(dir.join("roadmap.org"), "#+title: Demo\n* TODO Ship N1\n").expect("write");

        let cp = crate::TaskActorControlPlane::new();
        let reg = BridgeRegistry::new();
        reg.register_scheme_backend_with_task_actors(
            dir.clone(),
            Arc::new(MockOrgTaskBackend),
            Some(cp.clone()),
        );

        let disp = reg
            .dispatch_command("org.dispatch-task roadmap.org\t2\ttask-n1")
            .await
            .expect("ok")
            .expect("handled");
        assert!(disp.ok);
        assert!(
            disp.summary.contains("[TaskActor task-n1 running"),
            "unexpected dispatch summary: {}",
            disp.summary
        );
        let tid = marlin_agent_runtime::TaskActorId::new("task-n1").unwrap();
        let snap1 = cp.snapshot();
        assert_eq!(
            snap1.actors.get(&tid).expect("registered").cursor.status,
            marlin_agent_runtime::TaskActorStatus::Running
        );

        let comp = reg
            .dispatch_command("org.complete-task roadmap.org\t2\tdone")
            .await
            .expect("ok")
            .expect("handled");
        assert!(comp.ok);
        assert!(
            comp.summary.contains("[TaskActor task-n1 Settled"),
            "unexpected complete summary: {}",
            comp.summary
        );
        let snap2 = cp.snapshot();
        assert_eq!(
            snap2.actors.get(&tid).expect("settled").cursor.status,
            marlin_agent_runtime::TaskActorStatus::Settled
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn external_task_actor_settlement_auto_syncs_org_file_on_disk() {
        let dir = std::env::temp_dir().join(format!(
            "marlin-org-task-reverse-sync-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        let org_file = dir.join("roadmap.org");
        fs::write(&org_file, "#+title: Demo\n* TODO Ship Reverse\n").expect("write");

        let cp = crate::TaskActorControlPlane::new();
        let reg = BridgeRegistry::new();
        reg.register_scheme_backend_with_task_actors(
            dir.clone(),
            Arc::new(MockOrgTaskBackend),
            Some(cp.clone()),
        );

        let disp = reg
            .dispatch_command("org.dispatch-task roadmap.org\t2\ttask-n1")
            .await
            .expect("ok")
            .expect("handled");
        assert!(disp.ok);

        // External runtime settles the TaskActor without calling Org UI.
        let tid = marlin_agent_runtime::TaskActorId::new("task-n1").unwrap();
        let epoch = cp.snapshot().actors.get(&tid).unwrap().cursor.fencing_epoch;
        cp.reconcile_receipt(&marlin_agent_runtime::MarlinExecutionReceipt {
            request_id: marlin_agent_runtime::DispatchRequestId::new("ext-settle-1").unwrap(),
            task_id: tid,
            fencing_epoch: epoch,
            status: marlin_agent_runtime::ExecutionReceiptStatus::Settled,
        })
        .expect("reconcile");

        // Reverse watcher should auto-sync DONE + :TASK_STATUS: done back to disk.
        let mut synced = false;
        for _ in 0..40 {
            if let Ok(text) = fs::read_to_string(&org_file)
                && text.contains("* DONE Ship N1")
                && text.contains(":TASK_STATUS: done")
            {
                synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            synced,
            "expected external TaskActor settlement to auto-sync roadmap.org, got: {:?}",
            fs::read_to_string(&org_file)
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
