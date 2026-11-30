// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thin adapter routing OpenAI-compatible `/v1/chat/completions` requests
//! through the canonical `weaver-llm` HTTP transport (`Policy::none()` redirect
//! confinement, HTTPS-for-remote / loopback-only HTTP enforcement, userinfo
//! rejection, `no_proxy()`, and 4 MiB bounded response streaming).

use std::{fmt, time::Duration};

use marlin_agent_protocol::{ModelGatewayMessageRole, ModelGatewayRequest};
use weaver_llm::{
    Client as WeaverClient, Endpoint as WeaverEndpoint, Error as WeaverError,
    Message as WeaverMessage, Options as WeaverOptions, Protocol as WeaverProtocol,
    Request as WeaverRequest, Role as WeaverRole,
};

const MAX_OPENAI_HTTP_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const LOOPBACK_FALLBACK_CREDENTIAL: &str = "marlin-loopback-no-key";

/// Configuration for an OpenAI-compatible HTTP/HTTPS chat completions endpoint.
#[derive(Clone, Debug)]
pub struct OpenAiHttpConfig {
    pub base_url: String,
    pub model_override: Option<String>,
    pub api_key: Option<String>,
    pub timeout: Duration,
}

/// OpenAI-compatible chat completions adapter backed by `weaver_llm::Client`.
#[derive(Clone)]
pub struct OpenAiCompatibleHttpClient {
    client: WeaverClient,
    endpoint: WeaverEndpoint,
    completions_url: String,
    model_override: Option<String>,
    api_key: Option<String>,
}

impl fmt::Debug for OpenAiCompatibleHttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompatibleHttpClient")
            .field("completions_url", &self.completions_url)
            .field("model_override", &self.model_override)
            .field("has_api_key", &self.api_key.is_some())
            .finish()
    }
}

impl OpenAiCompatibleHttpClient {
    /// Constructs a validated `weaver-llm`-backed client from `config`.
    ///
    /// Enforces `weaver-llm` endpoint invariants: `https://` required for remote
    /// hosts, `http://` allowed only on explicit loopback (`localhost`, `127.0.0.1`,
    /// `[::1]`), zero URL userinfo/fragments/control characters, no automatic
    /// redirects (`Policy::none()`), and a 4 MiB response body ceiling.
    pub fn new(config: OpenAiHttpConfig) -> Result<Self, String> {
        let completions_url = normalize_completions_url(&config.base_url)?;
        let endpoint = WeaverEndpoint::new(WeaverProtocol::OpenAi, &completions_url).map_err(
            |err| {
                format!(
                    "invalid weaver-llm endpoint {completions_url} (remote hosts require https:// without userinfo): {err:?}"
                )
            },
        )?;
        let timeout = if config.timeout.is_zero() {
            Duration::from_secs(15)
        } else {
            config.timeout
        };
        let client = WeaverClient::new(timeout, MAX_OPENAI_HTTP_RESPONSE_BYTES)
            .map_err(|err| format!("build weaver-llm tls client: {err:?}"))?;
        Ok(Self {
            client,
            endpoint,
            completions_url,
            model_override: config.model_override,
            api_key: config.api_key,
        })
    }

    /// Returns the resolved chat completions endpoint URL.
    pub fn completions_url(&self) -> &str {
        &self.completions_url
    }

    /// Executes one non-streaming OpenAI chat completion request via `weaver-llm`
    /// and returns `choices[0].message.content`.
    pub async fn complete_text(&self, request: &ModelGatewayRequest) -> Result<String, String> {
        let model = self
            .model_override
            .as_deref()
            .unwrap_or_else(|| request.endpoint().model.as_str());
        let messages: Vec<WeaverMessage> = request
            .messages()
            .iter()
            .map(|msg| {
                let role = match msg.role {
                    ModelGatewayMessageRole::System => WeaverRole::System,
                    ModelGatewayMessageRole::Developer => WeaverRole::Developer,
                    ModelGatewayMessageRole::User => WeaverRole::User,
                    ModelGatewayMessageRole::Assistant => WeaverRole::Assistant,
                    ModelGatewayMessageRole::Tool => WeaverRole::Tool,
                };
                WeaverMessage {
                    role,
                    content: msg.content.clone(),
                    images: Vec::new(),
                    name: msg.name.clone(),
                    tool_call_id: msg.tool_call_id.as_ref().map(|id| id.as_str().to_owned()),
                    tool_calls: Vec::new(),
                    responses_output: None,
                    anthropic_output: None,
                }
            })
            .collect();
        let options = WeaverOptions::default();
        let weaver_req = WeaverRequest {
            model,
            messages: &messages,
            options: &options,
        };
        let credential = self
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .unwrap_or(LOOPBACK_FALLBACK_CREDENTIAL);

        let completion = self
            .client
            .complete(&self.endpoint, credential, &weaver_req)
            .await
            .map_err(|err| match err {
                WeaverError::Limit => "llm http response exceeded 4 MiB safety limit".to_owned(),
                other => format!(
                    "weaver-llm http request to {} failed: {other:?}",
                    self.completions_url
                ),
            })?;

        completion
            .choices
            .into_iter()
            .next()
            .map(|choice| choice.message.content)
            .ok_or_else(|| "llm json response missing choices[0].message.content".to_owned())
    }
}

#[doc(hidden)]
pub fn normalize_completions_url(raw_url: &str) -> Result<String, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("MARLIN_SCHEME_LLM_BASE_URL must not be empty".to_owned());
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_ascii_control() || ch.is_whitespace())
    {
        return Err(
            "MARLIN_SCHEME_LLM_BASE_URL must not contain whitespace or control characters"
                .to_owned(),
        );
    }
    WeaverEndpoint::new(WeaverProtocol::OpenAi, trimmed).map_err(|err| {
        format!("MARLIN_SCHEME_LLM_BASE_URL rejected by weaver-llm endpoint policy: {err:?}")
    })?;
    let clean = trimmed.trim_end_matches('/');
    let resolved = if clean.ends_with("/chat/completions") {
        clean.to_owned()
    } else if clean.ends_with("/v1") {
        format!("{clean}/chat/completions")
    } else {
        format!("{clean}/v1/chat/completions")
    };
    WeaverEndpoint::new(WeaverProtocol::OpenAi, &resolved).map_err(|err| {
        format!("MARLIN_SCHEME_LLM_BASE_URL rejected by weaver-llm endpoint policy: {err:?}")
    })?;
    Ok(resolved)
}
