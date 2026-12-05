// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Live TOML model gateway loader (`example.toml` / `MARLIN_CONFIG`) and
//! resident Rust `WorkspaceSearchIndex` HELM bridge for `marlin-mygo-host`.

use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::{self, File},
    io::Read,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tonic::transport::{Identity, ServerTlsConfig};

use agent_semantic_search::{
    WorkspaceIndexConfig, WorkspaceSearchHit, WorkspaceSearchIndex, WorkspaceSearchQuery,
};
use crate::wire::marlin::projection::v1::{
    GraphRecordView, GraphVisibleSurface, QueryProjectGraphRequest,
};
use marlin_agent_protocol::{
    ModelEndpoint, ModelGateway, ModelGatewayCompletionResponse, ModelGatewayFuture,
    ModelGatewayRequest, ModelGatewayResult,
};
use marlin_agent_runtime::TokioAgentRuntime;
use marlin_agent_stream::{
    ModelGatewayEventStream, ModelStreamOutputLimit, ModelStreamingGateway, WeaverModelGateway,
};
use serde::Deserialize;
use weaver_llm::{AnthropicSettings, Client, Endpoint, Protocol};

const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_HELM_MAX_HITS: usize = 64;
const MAX_HOST_CONFIG_BYTES: u64 = 256 * 1024;
const MIN_HOST_TIMEOUT_SECS: u64 = 1;
const MAX_HOST_TIMEOUT_SECS: u64 = 600;
const MAX_HOST_MODEL_ROUTES: usize = 64;
const MAX_TLS_PEM_BYTES: u64 = 256 * 1024;
const MAX_BRIDGE_CHUNK_DELAY_MS: u64 = 5_000;

const AMBIENT_SYSTEM_ENVS: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PWD",
    "OLDPWD",
    "TERM",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LC_ALL",
    "TZ",
    "IFS",
    "ENV",
    "BASH_ENV",
    "PROMPT_COMMAND",
    "CARGO_HOME",
    "RUSTUP_HOME",
];

fn read_bounded_host_config(path: &Path) -> Result<String, String> {
    if path.as_os_str().is_empty() {
        return Err("host config path must not be empty".to_owned());
    }
    let lmeta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat host config {}: {e}", path.display()))?;
    if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() {
        return Err(format!(
            "refuse symlinked or non-regular host config {}",
            path.display()
        ));
    }
    if lmeta.len() > MAX_HOST_CONFIG_BYTES {
        return Err(format!(
            "host config {} exceeds {MAX_HOST_CONFIG_BYTES} byte limit ({} bytes)",
            path.display(),
            lmeta.len()
        ));
    }
    let file = File::open(path)
        .map_err(|e| format!("cannot open host config {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot inspect host config {}: {e}", path.display()))?;
    if !meta.is_file() || meta.len() > MAX_HOST_CONFIG_BYTES {
        return Err(format!(
            "host config {} is not a bounded regular file",
            path.display()
        ));
    }
    let mut buf = Vec::new();
    file.take(MAX_HOST_CONFIG_BYTES.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("cannot read host config {}: {e}", path.display()))?;
    if buf.len() as u64 > MAX_HOST_CONFIG_BYTES {
        return Err(format!(
            "host config {} exceeded {MAX_HOST_CONFIG_BYTES} byte read ceiling",
            path.display()
        ));
    }
    String::from_utf8(buf)
        .map_err(|e| format!("host config {} is not valid UTF-8: {e}", path.display()))
}

fn validate_host_timeout_seconds(timeout_seconds: u64) -> Result<u64, String> {
    if !(MIN_HOST_TIMEOUT_SECS..=MAX_HOST_TIMEOUT_SECS).contains(&timeout_seconds) {
        return Err(format!(
            "timeout_seconds={timeout_seconds} outside allowed range {MIN_HOST_TIMEOUT_SECS}..={MAX_HOST_TIMEOUT_SECS}"
        ));
    }
    Ok(timeout_seconds)
}

fn validate_host_credential_env(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(format!("invalid credential_env {name:?}"));
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return Err("credential_env must not be empty".to_owned());
    };
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(format!(
            "credential_env {trimmed:?} contains invalid environment variable characters"
        ));
    }
    let upper = trimmed.to_ascii_uppercase();
    if AMBIENT_SYSTEM_ENVS.contains(&upper.as_str())
        || upper.starts_with("LD_")
        || upper.starts_with("DYLD_")
        || upper.starts_with("XDG_")
        || upper.starts_with("SSH_")
        || upper.starts_with("GIT_")
        || upper.starts_with("LC_")
    {
        return Err(format!(
            "credential_env {trimmed:?} refuses ambient OS/loader/SSH/Git variable"
        ));
    }
    Ok(trimmed)
}

fn validate_host_endpoint_url(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!("invalid model endpoint {raw:?}"));
    }
    let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(format!(
            "model endpoint {trimmed:?} must use https:// (or loopback http://)"
        ));
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return Err(format!(
            "model endpoint {trimmed:?} has invalid or userinfo-bearing authority"
        ));
    }
    if is_https {
        return Ok(());
    }
    let host = if let Some(bracket_end) = authority.strip_prefix('[').and_then(|s| s.find(']')) {
        &authority[..=bracket_end + 1]
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        Ok(())
    } else {
        Err(format!(
            "remote model endpoint {trimmed:?} must use https:// (cleartext http:// restricted to loopback)"
        ))
    }
}

fn read_bounded_pem_file(path: &Path, is_private_key: bool) -> Result<Vec<u8>, String> {
    let label = if is_private_key {
        "TLS private key"
    } else {
        "TLS certificate"
    };
    let lmeta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat {label} {}: {e}", path.display()))?;
    if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() {
        return Err(format!(
            "refuse symlinked or non-regular {label} {}",
            path.display()
        ));
    }
    #[cfg(unix)]
    if is_private_key {
        use std::os::unix::fs::PermissionsExt;
        let mode = lmeta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(format!(
                "{label} {} must have owner-only 0600 permissions, got mode 0o{mode:03o}",
                path.display()
            ));
        }
    }
    if lmeta.len() > MAX_TLS_PEM_BYTES {
        return Err(format!(
            "{label} {} exceeds {MAX_TLS_PEM_BYTES} byte limit",
            path.display()
        ));
    }
    let file =
        File::open(path).map_err(|e| format!("cannot open {label} {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot inspect {label} {}: {e}", path.display()))?;
    if !meta.is_file() || meta.len() > MAX_TLS_PEM_BYTES {
        return Err(format!(
            "{label} {} is not a bounded regular file",
            path.display()
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_TLS_PEM_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {label} {}: {e}", path.display()))?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_TLS_PEM_BYTES {
        return Err(format!(
            "{label} {} is empty or exceeded {MAX_TLS_PEM_BYTES} byte read ceiling",
            path.display()
        ));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| format!("{label} {} is not valid UTF-8 PEM", path.display()))?;
    if !text.contains("-----BEGIN ") {
        return Err(format!(
            "{label} {} missing PEM header marker",
            path.display()
        ));
    }
    Ok(bytes)
}

/// Loads paired TLS PEM identity fail-closed: half-configured cert/key env vars,
/// symlinked/oversize PEM files, or group/world-readable private keys fail closed.
pub fn load_bridge_tls_config(
    cert_env: Option<&str>,
    key_env: Option<&str>,
) -> Result<Option<ServerTlsConfig>, String> {
    let cert_path = cert_env.map(str::trim).filter(|s| !s.is_empty());
    let key_path = key_env.map(str::trim).filter(|s| !s.is_empty());
    match (cert_path, key_path) {
        (None, None) => Ok(None),
        (Some(_), None) | (None, Some(_)) => Err(
            "half-configured TLS refused: both MARLIN_BRIDGE_TLS_CERT and MARLIN_BRIDGE_TLS_KEY must be set"
                .to_owned(),
        ),
        (Some(cert), Some(key)) => {
            let cert_pem = read_bounded_pem_file(Path::new(cert), false)?;
            let key_pem = read_bounded_pem_file(Path::new(key), true)?;
            let identity = Identity::from_pem(cert_pem, key_pem);
            Ok(Some(ServerTlsConfig::new().identity(identity)))
        }
    }
}

/// Parses `MARLIN_BRIDGE_CHUNK_DELAY_MS` with a strict upper bound to prevent
/// indefinite stream stalls.
pub fn parse_bounded_chunk_delay_ms(raw: Option<&str>) -> Result<Duration, String> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Duration::from_millis(5));
    };
    let delay_ms = trimmed
        .parse::<u64>()
        .map_err(|e| format!("invalid MARLIN_BRIDGE_CHUNK_DELAY_MS {trimmed:?}: {e}"))?;
    if delay_ms > MAX_BRIDGE_CHUNK_DELAY_MS {
        return Err(format!(
            "MARLIN_BRIDGE_CHUNK_DELAY_MS={delay_ms} exceeds ceiling {MAX_BRIDGE_CHUNK_DELAY_MS}ms"
        ));
    }
    Ok(Duration::from_millis(delay_ms))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum WireProtocol {
    OpenAi,
    OpenAiResponses,
    Anthropic,
}

/// Top-level model routing configuration parsed from the host TOML file.
#[derive(Deserialize)]
pub struct HostModelConfig {
    pub provider: String,
    pub model: Option<String>,
    endpoint: Option<String>,
    protocol: WireProtocol,
    credential_env: String,
    anthropic: Option<AnthropicSettings>,
    #[serde(default)]
    pub models: BTreeMap<String, HostModelProfile>,
    #[serde(default = "default_timeout_seconds")]
    timeout_seconds: u64,
}

/// Named model profile entry under `[models.<alias>]` in the host TOML file.
#[derive(Deserialize)]
pub struct HostModelProfile {
    pub provider: String,
    pub model: Option<String>,
    endpoint: Option<String>,
    protocol: WireProtocol,
    credential_env: String,
    anthropic: Option<AnthropicSettings>,
}

fn default_timeout_seconds() -> u64 {
    120
}

/// Marker supertrait for model gateways supporting both unary and streaming turns.
pub trait LiveRouteGateway: ModelGateway + ModelStreamingGateway {}

impl<T: ModelGateway + ModelStreamingGateway> LiveRouteGateway for T {}

/// Resolved model route binding standard and optional thinking gateways to an endpoint.
pub struct RouteEntry {
    pub label: String,
    pub endpoint: ModelEndpoint,
    pub standard_gateway: Arc<dyn LiveRouteGateway>,
    pub thinking_gateway: Option<Arc<dyn LiveRouteGateway>>,
}

/// Live hot-swappable multi-route `ModelStreamingGateway` built from
/// `example.toml` (`default` + `[models.<alias>]`). Responds immediately to
/// `model.select <alias>` and `thinking.set <on|off>` UI commands without
/// restarting `marlin-mygo-host`.
pub struct HotSwappableModelGateway {
    active_alias: RwLock<String>,
    routes: BTreeMap<String, RouteEntry>,
    thinking_enabled: AtomicBool,
}

impl HotSwappableModelGateway {
    pub fn new(
        initial_alias: String,
        routes: BTreeMap<String, RouteEntry>,
        thinking_enabled: bool,
    ) -> Result<Self, String> {
        if !routes.contains_key(&initial_alias) {
            return Err(format!(
                "initial model alias {initial_alias:?} missing from loaded routes"
            ));
        }
        Ok(Self {
            active_alias: RwLock::new(initial_alias),
            routes,
            thinking_enabled: AtomicBool::new(thinking_enabled),
        })
    }

    pub fn select_alias(&self, alias: &str) -> Option<String> {
        let key = alias.trim();
        let entry = self.routes.get(key)?;
        if let Ok(mut guard) = self.active_alias.write() {
            *guard = key.to_owned();
        }
        Some(entry.label.clone())
    }

    pub fn set_thinking(&self, enabled: bool) -> bool {
        self.thinking_enabled.store(enabled, Ordering::Relaxed);
        enabled
    }


    pub fn active_alias(&self) -> String {
        self.active_alias
            .read()
            .expect("active_alias lock poisoned")
            .clone()
    }

    pub fn active_label(&self) -> String {
        self.current_route()
            .map(|r| r.label.clone())
            .unwrap_or_else(|| "marlin-core".to_owned())
    }

    pub fn available_aliases(&self) -> Vec<String> {
        self.routes.keys().cloned().collect()
    }

    fn current_route(&self) -> Option<&RouteEntry> {
        let alias = self.active_alias.read().ok()?;
        self.routes.get(alias.as_str()).or_else(|| self.routes.values().next())
    }

    fn active_gateway(&self) -> Arc<dyn LiveRouteGateway> {
        let route = self
            .current_route()
            .expect("HotSwappableModelGateway always has at least one route");
        if self.thinking_enabled.load(Ordering::Relaxed)
            && let Some(gw) = &route.thinking_gateway
        {
            return Arc::clone(gw);
        }
        Arc::clone(&route.standard_gateway)
    }
}

impl ModelGateway for HotSwappableModelGateway {
    fn complete(
        &self,
        request: ModelGatewayRequest,
    ) -> ModelGatewayFuture<ModelGatewayResult<ModelGatewayCompletionResponse>> {
        let gw = self.active_gateway();
        gw.complete(request)
    }
}

impl ModelStreamingGateway for HotSwappableModelGateway {
    fn stream(
        &self,
        request: ModelGatewayRequest,
    ) -> ModelGatewayFuture<ModelGatewayResult<ModelGatewayEventStream>> {
        let gw = self.active_gateway();
        gw.stream(request)
    }
}

/// Initialized live model gateway handle and hot-swappable router for the host.
pub struct ResolvedLiveGateway {
    pub endpoint: ModelEndpoint,
    pub gateway: Arc<dyn ModelStreamingGateway>,
    pub router: Arc<HotSwappableModelGateway>,
    pub label: String,
}

/// Attempt to load a hot-swappable live `WeaverModelGateway` route table from
/// `MARLIN_CONFIG` or `MARLIN_BRIDGE_CONFIG` (compatible with
/// `crates/marlin-agent-tui/example.toml`). Returns `Ok(None)` when no config
/// path is provided so deterministic local tests continue to run without live
/// credentials.
pub fn load_live_gateway_from_env() -> Result<Option<ResolvedLiveGateway>, String> {
    let Some(path) = resolve_live_config_path_from_env() else {
        return Ok(None);
    };
    let cfg = load_host_model_config(&path)?;
    let requested_alias = resolve_requested_model_alias_from_env();
    build_resolved_live_gateway(&path, cfg, requested_alias).map(Some)
}

fn resolve_live_config_path_from_env() -> Option<String> {
    env::var("MARLIN_CONFIG")
        .ok()
        .or_else(|| env::var("MARLIN_BRIDGE_CONFIG").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn resolve_requested_model_alias_from_env() -> String {
    env::var("MARLIN_BRIDGE_MODEL_ALIAS")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".to_owned())
}

fn load_host_model_config(path: &str) -> Result<HostModelConfig, String> {
    let raw = read_bounded_host_config(Path::new(path))?;
    let cfg: HostModelConfig =
        toml::from_str(&raw).map_err(|e| format!("invalid TOML config {path}: {e}"))?;
    validate_host_timeout_seconds(cfg.timeout_seconds)?;
    if cfg.models.len() > MAX_HOST_MODEL_ROUTES {
        return Err(format!(
            "TOML config {path} declares {} model routes exceeding limit {MAX_HOST_MODEL_ROUTES}",
            cfg.models.len()
        ));
    }
    Ok(cfg)
}

fn build_resolved_live_gateway(
    path: &str,
    cfg: HostModelConfig,
    requested_alias: String,
) -> Result<ResolvedLiveGateway, String> {
    let default_profile = HostModelProfile {
        provider: cfg.provider,
        model: cfg.model,
        endpoint: cfg.endpoint,
        protocol: cfg.protocol,
        credential_env: cfg.credential_env,
        anthropic: cfg.anthropic,
    };
    let default_has_thinking = default_profile
        .anthropic
        .as_ref()
        .and_then(|a| a.thinking.as_ref())
        .is_some();

    let mut routes = BTreeMap::new();
    insert_optional_route(
        &mut routes,
        "default",
        &default_profile,
        cfg.timeout_seconds,
        &requested_alias,
    )?;
    for (alias, profile) in &cfg.models {
        insert_optional_route(
            &mut routes,
            alias,
            profile,
            cfg.timeout_seconds,
            &requested_alias,
        )?;
    }

    let initial_entry = routes
        .get(&requested_alias)
        .ok_or_else(|| format!("unknown model alias {requested_alias:?} in {path}"))?;
    let endpoint = initial_entry.endpoint.clone();
    let label = initial_entry.label.clone();

    let router = Arc::new(HotSwappableModelGateway::new(
        requested_alias,
        routes,
        default_has_thinking,
    )?);
    let gateway: Arc<dyn ModelStreamingGateway> = router.clone();
    Ok(ResolvedLiveGateway {
        endpoint,
        gateway,
        router,
        label,
    })
}

fn insert_optional_route(
    routes: &mut BTreeMap<String, RouteEntry>,
    alias: &str,
    profile: &HostModelProfile,
    timeout_seconds: u64,
    requested_alias: &str,
) -> Result<(), String> {
    match build_route_entry(alias, profile, timeout_seconds) {
        Ok(entry) => {
            routes.insert(alias.to_owned(), entry);
            Ok(())
        }
        Err(err) if alias == requested_alias => Err(err),
        Err(err) => {
            eprintln!("marlin-mygo-host: skipping optional model route {alias:?} ({err})");
            Ok(())
        }
    }
}

fn build_route_entry(
    alias: &str,
    profile: &HostModelProfile,
    timeout_seconds: u64,
) -> Result<RouteEntry, String> {
    let timeout_seconds = validate_host_timeout_seconds(timeout_seconds)?;
    let cred_env_name = validate_host_credential_env(&profile.credential_env)?;
    let protocol = match profile.protocol {
        WireProtocol::OpenAi => Protocol::OpenAi,
        WireProtocol::OpenAiResponses => Protocol::OpenAiResponses,
        WireProtocol::Anthropic => Protocol::Anthropic,
    };
    let read_env = |name: &str| env::var(name).ok();
    let (resolved_url, resolved_model) = weaver_llm::resolve_direct_target(
        protocol,
        profile.endpoint.as_deref(),
        profile.model.as_deref(),
        read_env,
    )
    .map_err(|_| {
        format!(
            "missing model/endpoint for provider={} (set ANTHROPIC_BASE_URL or endpoint in TOML)",
            profile.provider
        )
    })?;
    validate_host_endpoint_url(&resolved_url)?;
    let credential = env::var(cred_env_name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| {
            format!(
                "credential env {cred_env_name} is missing or empty"
            )
        })?;
    let identity = ModelEndpoint::new(profile.provider.clone(), resolved_model.clone());
    identity.validate_contract().map_err(|e| e.to_string())?;

    let build_one = |anthropic_cfg: Option<AnthropicSettings>| -> Result<Arc<dyn LiveRouteGateway>, String> {
        let options = anthropic_cfg
            .map(|settings| settings.options(protocol))
            .transpose()
            .map_err(|e| format!("invalid [anthropic] settings: {e}"))?
            .unwrap_or_default();
        let client = Client::new(Duration::from_secs(timeout_seconds), 8 * 1024 * 1024)
            .map_err(|e| format!("cannot create HTTP client: {e}"))?;
        let endpoint = Endpoint::new(protocol, &resolved_url)
            .map_err(|e| format!("invalid model endpoint {resolved_url}: {e}"))?;
        let gateway = WeaverModelGateway::new(
            client,
            profile.provider.clone().into(),
            endpoint,
            credential.clone(),
        )
        .with_default_options(options)
        .with_stream_output_limit(ModelStreamOutputLimit::new(
            NonZeroUsize::new(MAX_RESPONSE_BYTES).expect("positive limit"),
        ));
        Ok(Arc::new(gateway))
    };

    let thinking_gateway = if let Some(settings) = profile.anthropic {
        Some(build_one(Some(settings))?)
    } else {
        None
    };

    let mut standard_settings = profile.anthropic;
    if let Some(ref mut s) = standard_settings {
        s.thinking = None;
    }
    let standard_gateway = build_one(standard_settings)?;

    let label = if alias == "default" {
        format!("{}/{}", profile.provider, resolved_model)
    } else {
        format!("{alias} · {resolved_model} ({})", profile.provider)
    };
    Ok(RouteEntry {
        label,
        endpoint: identity,
        standard_gateway,
        thinking_gateway,
    })
}

/// Resident zero-copy mmap `WorkspaceSearchIndex` backing `MyGoBridgeHost::query_project_graph`
/// with authentic Rust HELM multi-axis queries (`@lang:`, `@doc:`, `@prefix:`, `@ext:`, `@sym:`, `@graph:`).
#[derive(Clone)]
pub struct WorkspaceHelmSearchBridge {
    index: Arc<RwLock<Option<Arc<WorkspaceSearchIndex>>>>,
    _runtime: Option<TokioAgentRuntime>,
}

impl WorkspaceHelmSearchBridge {
    /// Creates a bridge backed by an already-opened `WorkspaceSearchIndex`.
    pub fn from_index(idx: WorkspaceSearchIndex) -> Self {
        let arc = Arc::new(idx);
        super::fs_bridge::register_resident_search_index(arc.root().to_path_buf(), Arc::clone(&arc));
        Self {
            index: Arc::new(RwLock::new(Some(arc))),
            _runtime: None,
        }
    }

    pub fn spawn_background(workspace_root: PathBuf) -> Self {
        let (runtime, _events) = TokioAgentRuntime::new(4);
        let index = Arc::new(RwLock::new(None));
        let slot = Arc::clone(&index);
        let _task = runtime.spawn_blocking(move || {
            let snapshot_path = default_snapshot_path(&workspace_root);
            let idx = Arc::new(WorkspaceSearchIndex::open_or_build_cached(
                &workspace_root,
                &snapshot_path,
                WorkspaceIndexConfig::default(),
            ));
            super::fs_bridge::register_resident_search_index(workspace_root, Arc::clone(&idx));
            if let Ok(mut guard) = slot.write() {
                *guard = Some(idx);
            }
        });
        Self {
            index,
            _runtime: Some(runtime),
        }
    }

    pub fn query(&self, req: &QueryProjectGraphRequest) -> Option<Vec<GraphRecordView>> {
        let guard = self.index.read().ok()?;
        let idx = guard.as_ref()?;
        let parsed = ParsedHelmQuery::parse(&req.query);
        let limit = req
            .page
            .as_ref()
            .map(|p| p.max_items as usize)
            .filter(|&n| n > 0)
            .unwrap_or(DEFAULT_HELM_MAX_HITS)
            .min(128);
        let report = idx.query(&WorkspaceSearchQuery {
            pattern: &parsed.pattern,
            languages: &parsed.languages,
            documents: &parsed.documents,
            path_prefix: parsed.path_prefix.as_deref(),
            extension: parsed.extension.as_deref(),
            symbol: parsed.symbol.as_deref(),
            graph_target: parsed.graph_target.as_deref(),
            max_hits: limit,
            context_radius: 3,
        });
        let digest = report.generation_digest.as_str().to_owned();
        let records = report
            .hits
            .into_iter()
            .enumerate()
            .map(|(i, hit)| hit_to_graph_record(i, hit, &digest))
            .collect();
        Some(records)
    }
}

#[tonic::async_trait]
impl super::bridge_framework::PackageBridge for WorkspaceHelmSearchBridge {
    fn namespace(&self) -> &'static str {
        "search"
    }

    fn owner_id(&self) -> &'static str {
        "marlin.search.helm"
    }

    async fn query(
        &self,
        _verb: &str,
        arg: Option<&str>,
        raw_query: &str,
    ) -> Result<Vec<GraphRecordView>, String> {
        let query_text = arg
            .or_else(|| raw_query.split_once(':').map(|(_, rest)| rest))
            .unwrap_or(raw_query)
            .to_owned();
        let req = QueryProjectGraphRequest {
            project_id: "default".to_owned(),
            query: query_text,
            ..Default::default()
        };
        match WorkspaceHelmSearchBridge::query(self, &req) {
            Some(records) => Ok(records),
            None => Err("workspace search index is warming up".to_owned()),
        }
    }

    async fn fallback_query(
        &self,
        req: &QueryProjectGraphRequest,
    ) -> Option<Vec<GraphRecordView>> {
        WorkspaceHelmSearchBridge::query(self, req)
    }
}

/// Multi-axis Helm workspace search query parsed into typed filter facets.
pub struct ParsedHelmQuery {
    pub pattern: String,
    pub languages: Vec<String>,
    pub documents: Vec<String>,
    pub path_prefix: Option<String>,
    pub extension: Option<String>,
    pub symbol: Option<String>,
    pub graph_target: Option<String>,
}

impl ParsedHelmQuery {
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        let stage = trimmed.split('#').next().unwrap_or(trimmed).trim();
        let mut parsed = Self {
            pattern: String::new(),
            languages: Vec::new(),
            documents: Vec::new(),
            path_prefix: None,
            extension: None,
            symbol: None,
            graph_target: None,
        };
        let mut terms = Vec::new();
        for tok in stage.split_whitespace() {
            parsed.apply_token(tok, &mut terms);
        }
        parsed.pattern = terms.join(" ");
        parsed
    }

    fn apply_token<'a>(&mut self, token: &'a str, terms: &mut Vec<&'a str>) {
        match token.split_once(':') {
            Some(("@lang", v)) if !v.is_empty() => self.languages.push(v.to_ascii_lowercase()),
            Some(("@doc", v)) if !v.is_empty() => self.documents.push(v.to_owned()),
            Some(("@prefix", v)) if !v.is_empty() => self.path_prefix = Some(v.to_owned()),
            Some(("@ext", v)) if !v.is_empty() => {
                self.extension = Some(v.trim_start_matches('.').to_ascii_lowercase());
            }
            Some(("@sym", v)) if !v.is_empty() => self.symbol = Some(v.to_owned()),
            Some(("@graph", v)) if !v.is_empty() => self.graph_target = Some(v.to_owned()),
            Some(("@lang" | "@doc" | "@prefix" | "@ext" | "@sym" | "@graph", _)) => {}
            _ => terms.push(token),
        }
    }
}

fn hit_to_graph_record(idx: usize, hit: WorkspaceSearchHit, digest: &str) -> GraphRecordView {
    let start_line = hit.first_line.map(|l| l as u32);
    let end_line = start_line.map(|l| l.saturating_add(hit.context_lines.len().min(8) as u32));
    let title = if let Some(sym) = hit.symbols.first() {
        format!("{} · {}", sym.name, hit.path)
    } else {
        hit.path.clone()
    };
    let mut summary_lines = Vec::new();
    if !hit.first_line_text.trim().is_empty() {
        summary_lines.push(hit.first_line_text.trim().to_owned());
    }
    for ctx in hit.context_lines.iter().take(6) {
        let line = ctx.text.trim_end();
        if !line.is_empty() {
            summary_lines.push(format!("L{}: {}", ctx.line_number, line));
        }
    }
    let lang = hit.language.as_deref().filter(|s| !s.is_empty());
    let kind = if !hit.symbols.is_empty() {
        lang.map_or_else(|| "symbol".to_owned(), |l| format!("symbol.{l}"))
    } else if let Some(l) = lang {
        format!("file.{l}")
    } else {
        "workspace.file".to_owned()
    };
    let mut facets = HashMap::new();
    facets.insert("generation_digest".to_owned(), digest.to_owned());
    if let Some(l) = lang {
        facets.insert("language".to_owned(), l.to_owned());
    }
    GraphRecordView {
        record_id: format!("ws-{idx}-{}", hit.path),
        surface: GraphVisibleSurface::Workspace as i32,
        kind,
        title,
        summary: summary_lines.join("\n"),
        source_path: Some(hit.path),
        start_line,
        end_line,
        facets,
    }
}

pub(crate) fn default_snapshot_path(workspace_root: &Path) -> PathBuf {
    let canonical =
        fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in canonical.to_string_lossy().as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let cache_base = env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })
        .unwrap_or_else(env::temp_dir);
    cache_base
        .join("marlin")
        .join("search")
        .join(format!("workspace-{hash:016x}.asp-index.bin"))
}

