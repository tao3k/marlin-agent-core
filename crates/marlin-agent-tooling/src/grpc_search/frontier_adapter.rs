// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thin Anthropic-compatible Frontier HTTP/JSON transport adapter.
//!
//! Built strictly on official workspace libraries (`reqwest`, `serde`,
//! `serde_json`, `url`) with fail-closed validation and zero silent fallback
//! coercions:
//! - [`AnthropicFrontierConsultClient`] ALWAYS marks upstream LLM replies with
//!   `oracle_verified = false` (frontier models never self-certify as M1) and
//!   rejects responses lacking a non-empty `"type": "text"` block (never
//!   silently substituting `"thinking"` reasoning blocks).
//! - All routing, grounding, EDB partitioning, fallback trigger, and R* epoch
//!   compaction policies live in Marlin Scheme (`scheme/policy/graph-kv-routing.ss`).

use std::fmt;
use std::time::{Duration, Instant};

use reqwest::Method;
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use super::kontinuum_bridge::{
    DEFAULT_MAX_RESPONSE_BYTES, DistilledFrontierPacket, KontinuumBridgeError,
};

/// Advisory reply returned by an external Frontier LLM call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontierConsultReply {
    pub finding_value: String,
    pub provider: String,
    pub oracle_verified: bool,
}

pub const ENV_ANTHROPIC_BASE_URL: &str = "ANTHROPIC_BASE_URL";
pub const ENV_ANTHROPIC_API_KEY: &str = "ANTHROPIC_API_KEY";
pub const ENV_ANTHROPIC_AUTH_TOKEN: &str = "ANTHROPIC_AUTH_TOKEN";
pub const ENV_ANTHROPIC_MODEL: &str = "ANTHROPIC_MODEL";
pub const ENV_MARLIN_FRONTIER_MAX_TOKENS: &str = "MARLIN_FRONTIER_MAX_TOKENS";
pub const ENV_MARLIN_FRONTIER_TIMEOUT_MS: &str = "MARLIN_FRONTIER_TIMEOUT_MS";
pub const ENV_MARLIN_FRONTIER_PROVIDER: &str = "MARLIN_FRONTIER_PROVIDER";

pub const DEFAULT_FRONTIER_MAX_TOKENS: u32 = 512;
pub const DEFAULT_FRONTIER_TIMEOUT: Duration = Duration::from_secs(60);
pub const DEFAULT_FRONTIER_PROVIDER: &str = "deepseek";
const ANTHROPIC_API_VERSION: &str = "2023-06-01";

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

fn validate_frontier_base_url(raw: &str) -> Result<(Url, bool), KontinuumBridgeError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(KontinuumBridgeError::InvalidEndpoint(
            "frontier base URL must be non-empty".to_owned(),
        ));
    }
    let url = Url::parse(trimmed).map_err(|e| {
        KontinuumBridgeError::InvalidEndpoint(format!("malformed frontier URL: {e}"))
    })?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(KontinuumBridgeError::InvalidEndpoint(
            "frontier URL must not embed credentials".to_owned(),
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(KontinuumBridgeError::InvalidEndpoint(
            "frontier base URL must not contain query or fragment".to_owned(),
        ));
    }
    let loopback = is_loopback_host(&url);
    match url.scheme() {
        "https" => Ok((url, loopback)),
        "http" if loopback => Ok((url, true)),
        other => Err(KontinuumBridgeError::InvalidEndpoint(format!(
            "frontier base URL requires https (or loopback http for tests), got scheme '{other}'"
        ))),
    }
}

fn resolve_messages_endpoint(base: &Url) -> Result<Url, KontinuumBridgeError> {
    let mut url = base.clone();
    let trimmed_path = url.path().trim_end_matches('/');
    let full_path = if trimmed_path.ends_with("/v1/messages") {
        trimmed_path.to_owned()
    } else if trimmed_path.ends_with("/v1") {
        format!("{trimmed_path}/messages")
    } else if trimmed_path.is_empty() {
        "/v1/messages".to_owned()
    } else {
        format!("{trimmed_path}/v1/messages")
    };
    url.set_path(&full_path);
    Ok(url)
}

/// Fail-closed configuration for [`AnthropicFrontierConsultClient`].
#[derive(Clone, PartialEq, Eq)]
pub struct AnthropicFrontierConfig {
    pub messages_url: Url,
    pub loopback_endpoint: bool,
    api_key: String,
    pub model: String,
    pub provider: String,
    pub max_tokens: u32,
    pub timeout: Duration,
    pub max_response_bytes: usize,
}

impl fmt::Debug for AnthropicFrontierConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnthropicFrontierConfig")
            .field("messages_url", &self.messages_url.as_str())
            .field("loopback_endpoint", &self.loopback_endpoint)
            .field("api_key", &"<redacted>")
            .field("model", &self.model)
            .field("provider", &self.provider)
            .field("max_tokens", &self.max_tokens)
            .field("timeout", &self.timeout)
            .field("max_response_bytes", &self.max_response_bytes)
            .finish()
    }
}

impl AnthropicFrontierConfig {
    /// Constructs a validated Frontier configuration from explicit parameters.
    pub fn new(
        base_url: &str,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, KontinuumBridgeError> {
        let (base, loopback_endpoint) = validate_frontier_base_url(base_url)?;
        let messages_url = resolve_messages_endpoint(&base)?;
        let api_key = api_key.into();
        if api_key.trim().is_empty() {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "frontier API key must be non-empty".to_owned(),
            ));
        }
        let model = model.into();
        if model.trim().is_empty() {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "frontier model must be non-empty".to_owned(),
            ));
        }
        Ok(Self {
            messages_url,
            loopback_endpoint,
            api_key,
            model,
            provider: DEFAULT_FRONTIER_PROVIDER.to_owned(),
            max_tokens: DEFAULT_FRONTIER_MAX_TOKENS,
            timeout: DEFAULT_FRONTIER_TIMEOUT,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        })
    }

    pub fn with_provider(
        mut self,
        provider: impl Into<String>,
    ) -> Result<Self, KontinuumBridgeError> {
        let provider = provider.into();
        if provider.trim().is_empty() {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "frontier provider must be non-empty".to_owned(),
            ));
        }
        self.provider = provider;
        Ok(self)
    }

    pub fn with_max_tokens(mut self, max_tokens: u32) -> Result<Self, KontinuumBridgeError> {
        if max_tokens == 0 {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "frontier max_tokens must be positive".to_owned(),
            ));
        }
        self.max_tokens = max_tokens;
        Ok(self)
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, KontinuumBridgeError> {
        if timeout.is_zero() {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "frontier timeout must be positive".to_owned(),
            ));
        }
        self.timeout = timeout;
        Ok(self)
    }

    pub fn with_max_response_bytes(
        mut self,
        max_response_bytes: usize,
    ) -> Result<Self, KontinuumBridgeError> {
        if max_response_bytes == 0 {
            return Err(KontinuumBridgeError::InvalidEndpoint(
                "frontier max_response_bytes must be positive".to_owned(),
            ));
        }
        self.max_response_bytes = max_response_bytes;
        Ok(self)
    }

    /// Reads required Frontier credentials and endpoint settings from process
    /// environment. Fails closed on any missing or malformed setting.
    pub fn from_env() -> Result<Self, KontinuumBridgeError> {
        Self::from_env_reader(|key| std::env::var(key).ok())
    }

    /// Deterministic testable environment reader backing [`Self::from_env`].
    pub fn from_env_reader<F>(lookup: F) -> Result<Self, KontinuumBridgeError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let base_url = lookup(ENV_ANTHROPIC_BASE_URL).ok_or_else(|| {
            KontinuumBridgeError::InvalidEndpoint(format!(
                "missing required environment variable {ENV_ANTHROPIC_BASE_URL}"
            ))
        })?;
        let api_key = match lookup(ENV_ANTHROPIC_API_KEY) {
            Some(v) if !v.trim().is_empty() => v,
            _ => lookup(ENV_ANTHROPIC_AUTH_TOKEN)
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| {
                    KontinuumBridgeError::InvalidEndpoint(format!(
                        "missing non-empty {ENV_ANTHROPIC_API_KEY} or {ENV_ANTHROPIC_AUTH_TOKEN}"
                    ))
                })?,
        };
        let model = lookup(ENV_ANTHROPIC_MODEL).ok_or_else(|| {
            KontinuumBridgeError::InvalidEndpoint(format!(
                "missing required environment variable {ENV_ANTHROPIC_MODEL}"
            ))
        })?;

        let mut cfg = Self::new(&base_url, api_key, model)?;

        if let Some(raw_provider) = lookup(ENV_MARLIN_FRONTIER_PROVIDER) {
            cfg = cfg.with_provider(raw_provider)?;
        }
        if let Some(raw_max_tokens) = lookup(ENV_MARLIN_FRONTIER_MAX_TOKENS) {
            let parsed: u32 = raw_max_tokens.trim().parse().map_err(|_| {
                KontinuumBridgeError::InvalidEndpoint(format!(
                    "invalid {ENV_MARLIN_FRONTIER_MAX_TOKENS}: {raw_max_tokens}"
                ))
            })?;
            cfg = cfg.with_max_tokens(parsed)?;
        }
        if let Some(raw_timeout_ms) = lookup(ENV_MARLIN_FRONTIER_TIMEOUT_MS) {
            let parsed: u64 = raw_timeout_ms.trim().parse().map_err(|_| {
                KontinuumBridgeError::InvalidEndpoint(format!(
                    "invalid {ENV_MARLIN_FRONTIER_TIMEOUT_MS}: {raw_timeout_ms}"
                ))
            })?;
            cfg = cfg.with_timeout(Duration::from_millis(parsed))?;
        }

        Ok(cfg)
    }
}

/// Token accounting and latency telemetry returned by a live Frontier call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontierUsageTelemetry {
    pub input_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub output_tokens: u64,
    pub stop_reason: Option<String>,
    pub latency_ms: u64,
}

#[derive(Serialize)]
struct WireAnthropicMessage<'a> {
    role: &'static str,
    content: &'a str,
}

#[derive(Serialize)]
struct WireAnthropicMessagesRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    temperature: f32,
    system: &'a str,
    messages: [WireAnthropicMessage<'a>; 1],
}

#[derive(Deserialize)]
struct WireAnthropicContentBlock {
    #[serde(rename = "type")]
    block_type: String,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct WireAnthropicUsage {
    input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    output_tokens: u64,
}

#[derive(Deserialize)]
struct WireAnthropicMessagesResponse {
    content: Vec<WireAnthropicContentBlock>,
    usage: WireAnthropicUsage,
    #[serde(default)]
    stop_reason: Option<String>,
}

/// Renders a compact, deterministic user prompt from Kontinuum's
/// [`DistilledFrontierPacket`] without leaking raw repository dumps.
#[must_use]
pub fn render_distilled_packet_prompt(
    packet: &DistilledFrontierPacket,
    task_question: &str,
) -> String {
    let citations = if packet.m1_citations.is_empty() {
        "none".to_owned()
    } else {
        packet.m1_citations.join(", ")
    };
    let frontiers = if packet.open_frontiers.is_empty() {
        "none".to_owned()
    } else {
        packet.open_frontiers.join(", ")
    };
    let slices = if packet.focus_slices.is_empty() {
        "none".to_owned()
    } else {
        packet.focus_slices.join(" | ")
    };
    format!(
        "EPOCH: {epoch}\nBACKBONE_HASH: {hash}\nM1_CITATIONS: {citations}\nOPEN_FRONTIERS: {frontiers}\nFOCUS_SLICES: {slices}\nRAW_BYTES: {raw} -> DISTILLED_BYTES: {dist}\nQUESTION: {question}",
        epoch = packet.consult_epoch,
        hash = packet.backbone_hash,
        raw = packet.raw_bytes,
        dist = packet.distilled_bytes,
        question = task_question.trim(),
    )
}

/// Real Anthropic-compatible HTTP/JSON Frontier consultation client built on
/// official `reqwest::Client`.
#[derive(Clone, Debug)]
pub struct AnthropicFrontierConsultClient {
    config: AnthropicFrontierConfig,
    http: reqwest::Client,
}

impl AnthropicFrontierConsultClient {
    pub fn from_config(config: AnthropicFrontierConfig) -> Result<Self, KontinuumBridgeError> {
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(config.timeout);
        if config.loopback_endpoint {
            builder = builder.no_proxy();
        }
        let http = builder
            .build()
            .map_err(|e| KontinuumBridgeError::Io(format!("build frontier reqwest client: {e}")))?;
        Ok(Self { config, http })
    }

    pub fn from_env() -> Result<Self, KontinuumBridgeError> {
        Self::from_config(AnthropicFrontierConfig::from_env()?)
    }

    #[must_use]
    pub fn config(&self) -> &AnthropicFrontierConfig {
        &self.config
    }

    /// Invokes the configured Frontier `/v1/messages` endpoint on a compact
    /// prompt. Fails closed on HTTP errors, byte-ceiling exceedance, malformed
    /// JSON, or responses missing a non-empty `"type": "text"` block.
    ///
    /// Always returns `oracle_verified = false`: upstream LLM output is strictly
    /// advisory M2 until validated by a local sound oracle.
    pub async fn consult_packet(
        &self,
        system_prompt: &str,
        user_prompt: &str,
    ) -> Result<(FrontierConsultReply, FrontierUsageTelemetry), KontinuumBridgeError> {
        if user_prompt.trim().is_empty() {
            return Err(KontinuumBridgeError::Protocol(
                "user_prompt must be non-empty".to_owned(),
            ));
        }

        let wire = WireAnthropicMessagesRequest {
            model: &self.config.model,
            max_tokens: self.config.max_tokens,
            temperature: 0.0,
            system: system_prompt,
            messages: [WireAnthropicMessage {
                role: "user",
                content: user_prompt,
            }],
        };

        let started = Instant::now();
        let mut resp = self
            .http
            .request(Method::POST, self.config.messages_url.clone())
            .header("x-api-key", &self.config.api_key)
            .header("anthropic-version", ANTHROPIC_API_VERSION)
            .json(&wire)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    KontinuumBridgeError::Timeout
                } else {
                    KontinuumBridgeError::Io(e.to_string())
                }
            })?;

        let status = resp.status();
        let max_bytes = self.config.max_response_bytes;
        if let Some(cl) = resp.content_length()
            && cl as usize > max_bytes
        {
            return Err(KontinuumBridgeError::Protocol(format!(
                "frontier response Content-Length {cl} exceeds {max_bytes}-byte ceiling"
            )));
        }

        let mut buf = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| {
            if e.is_timeout() {
                KontinuumBridgeError::Timeout
            } else {
                KontinuumBridgeError::Io(e.to_string())
            }
        })? {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return Err(KontinuumBridgeError::Protocol(format!(
                    "frontier response exceeded {max_bytes}-byte ceiling"
                )));
            }
            buf.extend_from_slice(&chunk);
        }

        let latency_ms = u64::try_from(started.elapsed().as_millis()).map_err(|_| {
            KontinuumBridgeError::Protocol("frontier latency overflowed u64".to_owned())
        })?;

        if !status.is_success() {
            return Err(KontinuumBridgeError::HttpStatus {
                status: status.as_u16(),
                body: String::from_utf8_lossy(&buf).into_owned(),
            });
        }

        let parsed: WireAnthropicMessagesResponse = serde_json::from_slice(&buf).map_err(|e| {
            KontinuumBridgeError::Protocol(format!("invalid frontier response schema: {e}"))
        })?;

        let mut text_parts: Vec<&str> = Vec::new();
        for block in &parsed.content {
            if block.block_type == "text"
                && let Some(text) = block.text.as_deref()
            {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    text_parts.push(trimmed);
                }
            }
        }
        if text_parts.is_empty() {
            return Err(KontinuumBridgeError::Protocol(format!(
                "frontier response contained no non-empty text block (stop_reason={:?})",
                parsed.stop_reason
            )));
        }

        let reply = FrontierConsultReply {
            finding_value: text_parts.join("\n"),
            provider: self.config.provider.clone(),
            oracle_verified: false,
        };
        let usage = FrontierUsageTelemetry {
            input_tokens: parsed.usage.input_tokens,
            cache_creation_input_tokens: parsed.usage.cache_creation_input_tokens,
            cache_read_input_tokens: parsed.usage.cache_read_input_tokens,
            output_tokens: parsed.usage.output_tokens,
            stop_reason: parsed.stop_reason,
            latency_ms,
        };
        Ok((reply, usage))
    }
}
