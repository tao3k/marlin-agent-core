// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Read-only `ToolRuntime` handler and `ToolCapabilityBinder` for `aitia_review_step`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use marlin_agent_protocol::ModelToolCall;
use marlin_agent_runtime::{
    AdmittedToolArguments, ModelToolCatalogError, ModelToolDeclaration, ModelToolHandler,
    ModelToolOutcome, RuntimeContext, RuntimeFuture, ToolCapabilityBinder, ToolCapabilityId,
    ToolParameterType, ToolRuntime,
};
use serde_json::{Map, Value};

use crate::SharedWorkspaceSearchIndex;

use super::constants::{
    AITIA_REVIEW_ALLOWED_PARAMS, AITIA_REVIEW_TOOL_NAME, aitia_review_capability_id,
};
use super::focus_signals::enrich_summary_from_focus_paths;
use super::grpc_client::AitiaSidecarGrpcClient;
use super::open_edb::{OpenEdbReviewSummary, extract_open_edb_review_summary_from_index};

/// Production read-only `ToolRuntime` handler binding Marlin Agent Core
/// `aitia_review_step` tool calls to a process-isolated `aitia serve-marlin-grpc`
/// sidecar over loopback TCP.
#[derive(Clone)]
pub struct AitiaReviewToolHandler {
    bound_declaration: Option<ModelToolDeclaration>,
    client: AitiaSidecarGrpcClient,
    default_repo: PathBuf,
    external_vault_dir: Option<PathBuf>,
    workspace_index: Option<SharedWorkspaceSearchIndex>,
}

impl std::fmt::Debug for AitiaReviewToolHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AitiaReviewToolHandler")
            .field("bound_declaration", &self.bound_declaration)
            .field("client", &self.client)
            .field("default_repo", &self.default_repo)
            .field("external_vault_dir", &self.external_vault_dir)
            .field("has_workspace_index", &self.workspace_index.is_some())
            .finish()
    }
}

impl AitiaReviewToolHandler {
    #[must_use]
    pub fn new(
        client: AitiaSidecarGrpcClient,
        default_repo: PathBuf,
        external_vault_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            bound_declaration: None,
            client,
            default_repo,
            external_vault_dir,
            workspace_index: None,
        }
    }

    /// Construct a handler bound to a Scheme-projected [`ModelToolDeclaration`].
    /// Calls are validated fail-closed via [`ModelToolDeclaration::admit_arguments`]
    /// and projected from typed snake_case arguments into the `StepReview` gRPC envelope.
    #[must_use]
    pub fn from_declaration(
        declaration: ModelToolDeclaration,
        client: AitiaSidecarGrpcClient,
        default_repo: PathBuf,
        external_vault_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            bound_declaration: Some(declaration),
            client,
            default_repo,
            external_vault_dir,
            workspace_index: None,
        }
    }

    /// Attach Marlin's live [`SharedWorkspaceSearchIndex`] so `aitia_review_step`
    /// automatically enriches `StepReview.openEdbSummary` from ASP Open EDB facts
    /// whenever the caller did not supply an explicit `open_edb_summary`.
    #[must_use]
    pub fn with_workspace_index(mut self, workspace_index: SharedWorkspaceSearchIndex) -> Self {
        self.workspace_index = Some(workspace_index);
        self
    }

    #[must_use]
    pub fn client(&self) -> &AitiaSidecarGrpcClient {
        &self.client
    }

    #[must_use]
    pub fn declaration(&self) -> Option<&ModelToolDeclaration> {
        self.bound_declaration.as_ref()
    }

    /// Project typed snake_case [`AdmittedToolArguments`] into the `StepReview`
    /// gRPC JSON request envelope with fail-closed default `repo` and `vaultDir`.
    #[must_use]
    pub fn build_step_review_payload(
        admitted: &AdmittedToolArguments<'_>,
        default_repo: &Path,
        external_vault_dir: Option<&Path>,
    ) -> Value {
        let mut obj = Map::new();
        let repo = admitted
            .get_str("repo")
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != ".")
            .map(str::to_owned)
            .unwrap_or_else(|| default_repo.to_string_lossy().into_owned());
        obj.insert("repo".to_owned(), Value::String(repo));

        for (param_key, wire_key) in [
            ("base_ref", "baseRef"),
            ("plan_sexp", "planSexp"),
            ("quint_overlay_name", "quintOverlayName"),
            ("quint_overlay_source", "quintOverlaySource"),
            ("lean_overlay_name", "leanOverlayName"),
            ("lean_overlay_source", "leanOverlaySource"),
            ("open_edb_summary", "openEdbSummary"),
            ("verification_dag", "verificationDag"),
            ("repro_witnesses", "reproWitnesses"),
            ("repro_witness_specs", "reproWitnessSpecs"),
            ("trace_conformance_specs", "traceConformanceSpecs"),
            ("repro_sandbox", "reproSandbox"),
        ] {
            if let Some(value) = admitted.get_str(param_key) {
                obj.insert(wire_key.to_owned(), Value::String(value.to_owned()));
            }
        }
        if !obj.contains_key("reproSandbox")
            && let Ok(raw_cfg) = std::env::var("MARLIN_REPRO_SANDBOX_CONFIG")
        {
            let trimmed = raw_cfg.trim();
            if !trimmed.is_empty() {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    obj.insert("reproSandbox".to_owned(), parsed);
                } else if let Ok(text) = std::fs::read_to_string(Path::new(trimmed))
                    && let Ok(parsed) = serde_json::from_str::<Value>(&text)
                {
                    obj.insert("reproSandbox".to_owned(), parsed);
                }
            }
        }

        let vault = admitted
            .get_str("vault_dir")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| external_vault_dir.map(|p| p.to_string_lossy().into_owned()));
        if let Some(vault_dir) = vault {
            obj.insert("vaultDir".to_owned(), Value::String(vault_dir));
        }

        Value::Object(obj)
    }
}

/// Rust-owned [`ToolCapabilityBinder`] for read-only Aitia SDLC review tools
/// (`capability = "review"`). Refuses mismatched capabilities and undeclared
/// parameter shapes fail-closed.
#[derive(Clone)]
pub struct AitiaReviewCapabilityBinder {
    capability_id: ToolCapabilityId,
    client: AitiaSidecarGrpcClient,
    default_repo: PathBuf,
    external_vault_dir: Option<PathBuf>,
    workspace_index: Option<SharedWorkspaceSearchIndex>,
}

impl std::fmt::Debug for AitiaReviewCapabilityBinder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AitiaReviewCapabilityBinder")
            .field("capability_id", &self.capability_id)
            .field("client", &self.client)
            .field("default_repo", &self.default_repo)
            .field("external_vault_dir", &self.external_vault_dir)
            .field("has_workspace_index", &self.workspace_index.is_some())
            .finish()
    }
}

impl AitiaReviewCapabilityBinder {
    /// Construct a review capability binder targeting `client` with fallback
    /// `default_repo` and optional `external_vault_dir`.
    #[must_use]
    pub fn new(
        client: AitiaSidecarGrpcClient,
        default_repo: PathBuf,
        external_vault_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            capability_id: aitia_review_capability_id(),
            client,
            default_repo,
            external_vault_dir,
            workspace_index: None,
        }
    }

    /// Attach Marlin's live [`SharedWorkspaceSearchIndex`] to auto-enrich
    /// `StepReview.openEdbSummary` from ASP Open EDB facts.
    #[must_use]
    pub fn with_workspace_index(mut self, workspace_index: SharedWorkspaceSearchIndex) -> Self {
        self.workspace_index = Some(workspace_index);
        self
    }
}

impl ToolCapabilityBinder for AitiaReviewCapabilityBinder {
    fn capability_id(&self) -> &ToolCapabilityId {
        &self.capability_id
    }

    fn bind(
        &self,
        declaration: &ModelToolDeclaration,
    ) -> Result<Arc<ModelToolHandler>, ModelToolCatalogError> {
        if declaration.capability_id() != &self.capability_id {
            return Err(ModelToolCatalogError::UnsupportedCapability);
        }
        for param in declaration.parameters() {
            if param.param_type() != ToolParameterType::String
                || !AITIA_REVIEW_ALLOWED_PARAMS.contains(&param.name().as_str())
            {
                return Err(ModelToolCatalogError::InvalidCallSet);
            }
        }
        let mut handler = AitiaReviewToolHandler::from_declaration(
            declaration.clone(),
            self.client.clone(),
            self.default_repo.clone(),
            self.external_vault_dir.clone(),
        );
        if let Some(ref index) = self.workspace_index {
            handler = handler.with_workspace_index(Arc::clone(index));
        }
        Ok(Arc::new(handler))
    }
}

impl ToolRuntime for AitiaReviewToolHandler {
    type Invocation = ModelToolCall;
    type Output = ModelToolOutcome;

    fn run_tool(
        &self,
        call: ModelToolCall,
        _context: RuntimeContext,
    ) -> RuntimeFuture<ModelToolOutcome> {
        let bound_declaration = self.bound_declaration.clone();
        let client = self.client.clone();
        let default_repo = self.default_repo.clone();
        let external_vault_dir = self.external_vault_dir.clone();
        let workspace_index = self.workspace_index.clone();
        Box::pin(async move {
            let (mut req_val, output_limit) = if let Some(ref declaration) = bound_declaration {
                let admitted = match declaration.admit_arguments(&call) {
                    Ok(args) => args,
                    Err(reason) => {
                        return ModelToolOutcome::Failed(format!(
                            "AitiaReviewToolHandler rejected tool call `{}`: {reason}",
                            call.name.as_str()
                        ));
                    }
                };
                let payload = Self::build_step_review_payload(
                    &admitted,
                    &default_repo,
                    external_vault_dir.as_deref(),
                );
                (payload, Some(declaration.output_limit()))
            } else {
                if call.name.as_str() != AITIA_REVIEW_TOOL_NAME {
                    return ModelToolOutcome::Failed(format!(
                        "AitiaReviewToolHandler refused unexpected tool `{}`",
                        call.name.as_str()
                    ));
                }
                let mut req_val = Value::Object(call.arguments);
                if let Some(obj) = req_val.as_object_mut() {
                    let needs_default_repo = obj
                        .get("repo")
                        .and_then(Value::as_str)
                        .is_none_or(|s| s.trim().is_empty() || s.trim() == ".");
                    if needs_default_repo {
                        obj.insert(
                            "repo".to_owned(),
                            Value::String(default_repo.to_string_lossy().into_owned()),
                        );
                    }
                    if let Some(vault) = external_vault_dir {
                        let missing_vault = obj
                            .get("vaultDir")
                            .and_then(Value::as_str)
                            .is_none_or(|s| s.trim().is_empty());
                        if missing_vault {
                            obj.insert(
                                "vaultDir".to_owned(),
                                Value::String(vault.to_string_lossy().into_owned()),
                            );
                        }
                    }
                }
                (req_val, None)
            };
            if let Some(obj) = req_val.as_object_mut() {
                if let Err(err) = attach_open_edb_summary_if_missing(
                    obj,
                    &default_repo,
                    workspace_index.as_ref(),
                ) {
                    return ModelToolOutcome::Failed(err);
                }
            }
            let res = tokio::task::spawn_blocking(move || client.step_review(&req_val)).await;
            match res {
                Ok(Ok(resp)) => match serde_json::to_string(&resp) {
                    Ok(body) => {
                        if let Some(limit) = output_limit
                            && body.len() > limit
                        {
                            return ModelToolOutcome::Failed(format!(
                                "aitia StepReview response ({} bytes) exceeded declared output_limit ({limit} bytes)",
                                body.len()
                            ));
                        }
                        ModelToolOutcome::Completed(body)
                    }
                    Err(e) => ModelToolOutcome::Failed(format!("serialize StepReview JSON: {e}")),
                },
                Ok(Err(err)) => ModelToolOutcome::Failed(err),
                Err(join_err) => {
                    ModelToolOutcome::Failed(format!("aitia StepReview worker failed: {join_err}"))
                }
            }
        })
    }
}

fn attach_open_edb_summary_if_missing(
    obj: &mut Map<String, Value>,
    default_repo: &Path,
    workspace_index: Option<&SharedWorkspaceSearchIndex>,
) -> Result<(), String> {
    let has_explicit_summary = obj
        .get("openEdbSummary")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if has_explicit_summary {
        return Ok(());
    }
    let focus_paths: Vec<String> = obj
        .get("focusPaths")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let repo_root = obj
        .get("repo")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| default_repo.to_path_buf());

    let mut summary = match workspace_index {
        Some(shared_idx) => {
            let guard = shared_idx
                .read()
                .map_err(|err| format!("ASP Open EDB workspace index lock poisoned: {err}"))?;
            let focus_filter = (!focus_paths.is_empty()).then_some(focus_paths.as_slice());
            let focused = extract_open_edb_review_summary_from_index(&guard, focus_filter);
            if focused.signals.is_empty() && focus_filter.is_some() {
                extract_open_edb_review_summary_from_index(&guard, None)
            } else {
                focused
            }
        }
        None => OpenEdbReviewSummary {
            schema: super::constants::OPEN_EDB_REVIEW_SUMMARY_SCHEMA.to_owned(),
            generation_digest: "focus-paths-only".to_owned(),
            scanned_files: focus_paths.len(),
            scanned_entities: 0,
            scanned_edges: 0,
            signals: Vec::new(),
            evidence: Vec::new(),
        },
    };
    if !focus_paths.is_empty() {
        enrich_summary_from_focus_paths(&mut summary, &repo_root, &focus_paths);
    }
    if !summary.signals.is_empty() {
        let wire = summary.to_wire_json()?;
        obj.insert("openEdbSummary".to_owned(), Value::String(wire));
    }
    Ok(())
}

