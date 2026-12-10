// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unified Package Bridge framework (`PackageBridge`, `BridgeRegistry`, and
//! generic `SwrCache<K, V>`) for `marlin-agent-app-server`.
//!
//! All Rust-backed and Scheme-declared workbench packages register into one
//! uniform registry instead of duplicating query routing, command dispatch,
//! background pre-warming, or stale-while-revalidate caching across gRPC handlers.

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    hash::Hash,
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use super::scheme_bridge::UnifiedSchemeBridge;

const SCHEME_BRIDGE_CACHE_TTL: Duration = Duration::from_secs(30);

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
        let Ok(mut map) = self.entries.write() else {
            return;
        };
        let now = Instant::now();
        for key in keys {
            Self::evict_oldest_if_full(&mut map, &key);
            map.insert(key, (now, value.clone()));
        }
    }

    fn evict_oldest_if_full(map: &mut HashMap<K, (Instant, V)>, incoming: &K) {
        if map.contains_key(incoming) || map.len() < MAX_SWR_CACHE_ENTRIES {
            return;
        }
        let oldest_key = map
            .iter()
            .min_by_key(|(_, (ts, _))| *ts)
            .map(|(existing_k, _)| existing_k.clone());
        if let Some(evict_k) = oldest_key {
            map.remove(&evict_k);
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
    pub fn get_or_load_sync<Fg, Bg>(
        &self,
        key: K,
        force_refresh: bool,
        fg_loader: Fg,
        bg_loader: Bg,
    ) -> V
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

/// Typed command request dispatched across [`SchemeBridgeBackend::dispatch_command`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SchemeBridgeCommandRequest<'a> {
    pub namespace: &'a str,
    pub action: &'a str,
    pub arg: Option<&'a str>,
    pub extra: &'a str,
    pub payload: &'a str,
}

/// Typed query payload crossing Rust -> Gerbil Scheme C-ABI without text delimiter framing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SchemeBridgeQueryPayload {
    /// Single-file or single-string payload (projected as a Scheme string).
    Text(String),
    /// Multi-file workspace bundle `(relative_path, content)` projected natively
    /// as a Scheme vector `#(#(path content) ...)` — zero delimiter injection.
    Files(Vec<(String, String)>),
}

impl SchemeBridgeQueryPayload {
    /// Total UTF-8 byte size across all payload segments for bounded admission checks.
    pub fn total_bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Files(files) => files
                .iter()
                .map(|(path, content)| path.len().saturating_add(content.len()))
                .sum(),
        }
    }
}

impl From<&str> for SchemeBridgeQueryPayload {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for SchemeBridgeQueryPayload {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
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
        payload: SchemeBridgeQueryPayload,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<Vec<GraphRecordView>, String>> + Send + 'static,
        >,
    >;

    /// Invokes `marlin-scheme-bridge-command(#(namespace action arg extra payload))`
    /// over native Gerbil C-ABI FFI for interactive mutations (Org checkbox/TODO/capture,
    /// Emacs kill-ring/mark-ring/jumper/hooks, etc.).
    fn dispatch_command(
        &self,
        request: SchemeBridgeCommandRequest<'_>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<SchemeCommandResult, String>> + Send + 'static>,
    > {
        let ns = request.namespace.to_owned();
        let act = request.action.to_owned();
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
    pub async fn dispatch_query(
        &self,
        raw_query: &str,
    ) -> Option<Result<Vec<GraphRecordView>, String>> {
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
        let Some(bridge) = self.bridges.read().ok().and_then(|m| m.get(&ns).cloned()) else {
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
