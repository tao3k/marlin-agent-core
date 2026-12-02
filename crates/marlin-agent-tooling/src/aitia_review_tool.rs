// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Production read-only `ToolRuntime` handler, loopback gRPC client, and Magit
//! workbench review projection for `aitia serve-marlin-grpc` (RFC 0024 / RFC 0026).
//!
//! Connects Marlin Agent Core over loopback TCP using 5-byte length-prefixed
//! `application/grpc+json` frames + constant-time Bearer authentication, fetches
//! the single-source-of-truth `ModelToolDefinition` (`aitia_review_step`) from
//! Scheme via `GetToolSchema`, enforces fail-closed `actionAuthorized == false`
//! on every response, and projects typed read-only review snapshots for Marlin's
//! human disposition UI (`ui-magit` / `marlin-agent-app-server`).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use marlin_agent_protocol::{ModelToolCall, ModelToolDefinition, ModelToolName};
use marlin_agent_runtime::{
    AdmittedToolArguments, ModelToolCatalogError, ModelToolDeclaration, ModelToolHandler,
    ModelToolOutcome, RuntimeContext, RuntimeFuture, ToolCapabilityBinder, ToolCapabilityId,
    ToolParameterType, ToolRuntime,
};
use marlin_agent_search_engine::{
    WorkspaceEdbEdgeFact, WorkspaceEdbEntityFact, WorkspaceEdbPrefilter, WorkspaceEdbSnapshot,
    WorkspaceSearchIndex,
};
use serde_json::{Map, Value, json};

use crate::SharedWorkspaceSearchIndex;

const SERVICE_PREFIX: &str = "/aitia.marlin.v1.AitiaSidecarGateway/";
const MAX_GRPC_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_OPEN_EDB_REVIEW_FILES: usize = 4_096;
const MAX_OPEN_EDB_REVIEW_FACTS: usize = 200_000;
const MAX_OPEN_EDB_EVIDENCE_ITEMS: usize = 32;
pub const OPEN_EDB_REVIEW_SUMMARY_SCHEMA: &str = "marlin.asp.open-edb-review-summary.v1";
pub const AITIA_REVIEW_TOOL_NAME: &str = "aitia_review_step";
pub const AITIA_REVIEW_CAPABILITY_ID: &str = "review";

const AITIA_REVIEW_ALLOWED_PARAMS: &[&str] = &[
    "repo",
    "base_ref",
    "plan_sexp",
    "verification_dag",
    "quint_overlay_name",
    "quint_overlay_source",
    "lean_overlay_name",
    "lean_overlay_source",
    "vault_dir",
    "open_edb_summary",
    "repro_witnesses",
    "repro_witness_specs",
    "trace_conformance_specs",
];

/// Canonical [`ToolCapabilityId`] (`"review"`) for read-only Aitia SDLC review tools.
#[must_use]
pub fn aitia_review_capability_id() -> ToolCapabilityId {
    match ToolCapabilityId::new(AITIA_REVIEW_CAPABILITY_ID) {
        Ok(id) => id,
        Err(_) => unreachable!("static 'review' capability id is always valid"),
    }
}

/// Raw gRPC-over-HTTP/1.1 response returned by `aitia serve-marlin-grpc`.
#[derive(Clone, Debug)]
pub struct AitiaGrpcRawResponse {
    pub grpc_status: u8,
    pub grpc_message: String,
    pub body: Value,
}

/// Thin loopback gRPC client for `aitia serve-marlin-grpc` (`application/grpc+json`).
///
/// Enforces `actionAuthorized == false` on every successful RPC response so the
/// sidecar oracle can never grant execution authority inside Marlin.
#[derive(Clone, Debug)]
pub struct AitiaSidecarGrpcClient {
    addr: SocketAddr,
    bearer_token: Option<String>,
    timeout: Duration,
}

impl AitiaSidecarGrpcClient {
    #[must_use]
    pub fn new(addr: SocketAddr, bearer_token: Option<String>) -> Self {
        Self {
            addr,
            bearer_token,
            timeout: Duration::from_secs(60),
        }
    }

    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Invoke any RPC method on `aitia.marlin.v1.AitiaSidecarGateway` and return
    /// the raw gRPC status + decoded JSON envelope (useful for negative controls).
    pub fn call_rpc_raw(
        &self,
        method: &str,
        payload: &Value,
        override_bearer: Option<&str>,
    ) -> Result<AitiaGrpcRawResponse, String> {
        let payload_bytes = serde_json::to_vec(payload)
            .map_err(|e| format!("failed to serialize gRPC JSON payload: {e}"))?;
        let frame = encode_grpc_frame(&payload_bytes)?;

        let mut stream = TcpStream::connect_timeout(&self.addr, self.timeout)
            .map_err(|e| format!("failed to connect to aitia gRPC at {}: {e}", self.addr))?;
        let _ = stream.set_read_timeout(Some(self.timeout));
        let _ = stream.set_write_timeout(Some(self.timeout));

        let mut req_head = format!(
            "POST {SERVICE_PREFIX}{method} HTTP/1.1\r\n\
             Host: {}\r\n\
             Content-Type: application/grpc+json\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n",
            self.addr,
            frame.len()
        );
        let token = override_bearer.or(self.bearer_token.as_deref());
        if let Some(tok) = token {
            req_head.push_str(&format!("Authorization: Bearer {tok}\r\n"));
        }
        req_head.push_str("\r\n");

        stream
            .write_all(req_head.as_bytes())
            .and_then(|()| stream.write_all(&frame))
            .and_then(|()| stream.flush())
            .map_err(|e| format!("failed to send gRPC request `{method}`: {e}"))?;

        let mut reader = BufReader::new(stream);
        let mut status_line = String::new();
        reader
            .read_line(&mut status_line)
            .map_err(|e| format!("failed to read gRPC HTTP status line: {e}"))?;
        if !status_line.starts_with("HTTP/1.1 200") {
            return Err(format!(
                "unexpected HTTP status from aitia gRPC `{method}`: {}",
                status_line.trim()
            ));
        }

        let mut grpc_status: u8 = 2;
        let mut grpc_message = String::new();
        let mut content_len: usize = 0;
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader
                .read_line(&mut line)
                .map_err(|e| format!("failed to read gRPC response header: {e}"))?;
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim();
                match key.as_str() {
                    "grpc-status" => {
                        grpc_status = val.parse::<u8>().unwrap_or(2);
                    }
                    "grpc-message" => {
                        grpc_message = val.to_owned();
                    }
                    "content-length" => {
                        content_len = val.parse::<usize>().unwrap_or(usize::MAX);
                    }
                    _ => {}
                }
            }
        }
        if content_len > MAX_GRPC_RESPONSE_BYTES {
            return Err(format!(
                "aitia gRPC response for `{method}` exceeds maximum size ({content_len} bytes)"
            ));
        }
        let mut raw_body = vec![0u8; content_len];
        reader
            .read_exact(&mut raw_body)
            .map_err(|e| format!("failed to read gRPC frame body for `{method}`: {e}"))?;
        let json_bytes = decode_grpc_frame(&raw_body)?;
        let body: Value = serde_json::from_slice(json_bytes)
            .map_err(|e| format!("invalid JSON inside gRPC frame for `{method}`: {e}"))?;

        Ok(AitiaGrpcRawResponse {
            grpc_status,
            grpc_message,
            body,
        })
    }

    /// Invoke a gRPC method and fail closed unless `grpc-status == 0` AND
    /// `actionAuthorized == false`.
    pub fn call_rpc(&self, method: &str, payload: &Value) -> Result<Value, String> {
        let resp = self.call_rpc_raw(method, payload, None)?;
        if resp.grpc_status != 0 {
            return Err(format!(
                "aitia gRPC `{method}` failed (status={}): {}",
                resp.grpc_status, resp.grpc_message
            ));
        }
        if resp.body.get("actionAuthorized").and_then(Value::as_bool) != Some(false) {
            return Err(format!(
                "fail-closed invariant breach: aitia gRPC `{method}` did not certify actionAuthorized=false"
            ));
        }
        Ok(resp.body)
    }

    /// Check sidecar health (`Health`).
    pub fn health(&self) -> Result<Value, String> {
        self.call_rpc("Health", &json!({}))
    }

    /// Fetch the single-source-of-truth `ModelToolDefinition` (`GetToolSchema`)
    /// projected directly from Scheme (`gitops-review-tool-schema`).
    pub fn get_tool_definition(&self) -> Result<ModelToolDefinition, String> {
        let raw = self.call_rpc("GetToolSchema", &json!({}))?;
        if raw.get("readOnly").and_then(Value::as_bool) != Some(true) {
            return Err("aitia GetToolSchema must certify readOnly=true".to_owned());
        }
        let name_str = raw
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "aitia GetToolSchema missing `name`".to_owned())?;
        let name = ModelToolName::new(name_str)
            .map_err(|e| format!("invalid aitia tool name `{name_str}`: {e}"))?;
        let description = raw
            .get("description")
            .and_then(Value::as_str)
            .ok_or_else(|| "aitia GetToolSchema missing `description`".to_owned())?
            .to_owned();
        let parameters = raw
            .get("parameters")
            .cloned()
            .ok_or_else(|| "aitia GetToolSchema missing `parameters`".to_owned())?;
        Ok(ModelToolDefinition {
            name,
            description,
            parameters,
        })
    }

    /// Execute one progressive FunFlow/ASCENT review step (`StepReview`).
    pub fn step_review(&self, request: &Value) -> Result<Value, String> {
        self.call_rpc("StepReview", request)
    }

    /// Verify DE dual-mode formal evidence (`VerifyFormalEvidence`).
    pub fn verify_formal_evidence(
        &self,
        formal_evidence_json: &str,
        expected_context_digest: &str,
    ) -> Result<Value, String> {
        self.call_rpc(
            "VerifyFormalEvidence",
            &json!({
                "formalEvidenceJson": formal_evidence_json,
                "expectedContextDigest": expected_context_digest,
            }),
        )
    }

    /// Execute a concrete reproduction witness in Aitia's isolated Git worktree
    /// sandbox audited by native Gerbil Scheme G2 (`RunReproWitness`), failing
    /// closed unless `actionAuthorized == false` AND `machineExecuted == true`.
    pub fn run_repro_witness(&self, request: &Value) -> Result<Value, String> {
        let resp = self.call_rpc("RunReproWitness", request)?;
        if resp.get("machineExecuted").and_then(Value::as_bool) != Some(true) {
            return Err(
                "fail-closed invariant breach: aitia RunReproWitness did not certify machineExecuted=true"
                    .to_owned(),
            );
        }
        Ok(resp)
    }
}

/// Process-isolated `aitia serve-marlin-grpc` daemon handle that cleanly stops
/// the sidecar process on drop.
pub struct ManagedAitiaSidecarServer {
    child: Child,
    client: AitiaSidecarGrpcClient,
}

impl ManagedAitiaSidecarServer {
    /// Locate the installed `aitia` binary (`AITIA_BIN` or `~/.local/bin/aitia`).
    #[must_use]
    pub fn resolve_aitia_binary() -> Option<PathBuf> {
        if let Some(explicit) = env::var_os("AITIA_BIN").filter(|v| !v.is_empty()) {
            let p = PathBuf::from(explicit);
            if p.is_file() {
                return Some(p);
            }
        }
        if let Some(home) = env::var_os("HOME") {
            let local = PathBuf::from(home).join(".local/bin/aitia");
            if local.is_file() {
                return Some(local);
            }
        }
        None
    }

    /// Spawn `aitia serve-marlin-grpc --bind 127.0.0.1:0 --bearer-token <token>`
    /// and wait for its ready JSON handshake.
    pub fn spawn(aitia_bin: &Path, bearer_token: &str) -> Result<Self, String> {
        if bearer_token.trim().is_empty() {
            return Err("bearer_token must be non-blank".to_owned());
        }
        let mut child = Command::new(aitia_bin)
            .args([
                "serve-marlin-grpc",
                "--bind",
                "127.0.0.1:0",
                "--bearer-token",
                bearer_token,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to spawn `{}`: {e}", aitia_bin.display()))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "aitia sidecar stdout pipe missing".to_owned())?;
        let mut reader = BufReader::new(stdout);
        let mut ready_line = String::new();
        reader
            .read_line(&mut ready_line)
            .map_err(|e| format!("failed to read aitia ready handshake: {e}"))?;
        if ready_line.trim().is_empty() {
            let _ = child.kill();
            let out = child.wait_with_output().ok();
            let stderr = out
                .as_ref()
                .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
                .unwrap_or_default();
            return Err(format!(
                "aitia serve-marlin-grpc exited without ready banner: {}",
                stderr.trim()
            ));
        }
        let ready: Value = serde_json::from_str(ready_line.trim())
            .map_err(|e| format!("invalid aitia ready JSON `{}`: {e}", ready_line.trim()))?;
        let addr_str = ready
            .get("listenAddr")
            .and_then(Value::as_str)
            .ok_or_else(|| "aitia ready JSON missing `listenAddr`".to_owned())?;
        let addr: SocketAddr = addr_str
            .parse()
            .map_err(|e| format!("invalid aitia listenAddr `{addr_str}`: {e}"))?;
        if !addr.ip().is_loopback() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "refused non-loopback aitia listenAddr `{addr}` in tooling client"
            ));
        }
        Ok(Self {
            child,
            client: AitiaSidecarGrpcClient::new(addr, Some(bearer_token.to_owned())),
        })
    }

    #[must_use]
    pub fn client(&self) -> &AitiaSidecarGrpcClient {
        &self.client
    }
}

impl Drop for ManagedAitiaSidecarServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One bounded structural concurrency or security signal extracted from Marlin's
/// native ASP `semantic-open-edb.v1` workspace index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenEdbSignalEvidence {
    pub signal: String,
    pub file: String,
    pub line: usize,
    pub symbol: String,
    pub detail: String,
}

/// Deterministic summary of ASP Open EDB concurrency/security signals forwarded
/// into `aitia serve-marlin-grpc` (`StepReview.openEdbSummary`) so Aitia's
/// Scheme recommender selects targeted Deterministic Engineering formal models.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenEdbReviewSummary {
    pub schema: String,
    pub generation_digest: String,
    pub scanned_files: usize,
    pub scanned_entities: usize,
    pub scanned_edges: usize,
    pub signals: Vec<String>,
    pub evidence: Vec<OpenEdbSignalEvidence>,
}

impl OpenEdbReviewSummary {
    /// Render this summary as a JSON [`Value`] compatible with Aitia's
    /// `extract-open-edb-signals` wire parser.
    #[must_use]
    pub fn to_json_value(&self) -> Value {
        let evidence: Vec<Value> = self
            .evidence
            .iter()
            .map(|ev| {
                json!({
                    "signal": ev.signal,
                    "file": ev.file,
                    "line": ev.line,
                    "symbol": ev.symbol,
                    "detail": ev.detail,
                })
            })
            .collect();
        json!({
            "schema": self.schema,
            "generationDigest": self.generation_digest,
            "scannedFiles": self.scanned_files,
            "scannedEntities": self.scanned_entities,
            "scannedEdges": self.scanned_edges,
            "signals": self.signals,
            "evidence": evidence,
        })
    }

    /// Serialize this summary as compact JSON for `StepReview.openEdbSummary`.
    pub fn to_wire_json(&self) -> Result<String, String> {
        serde_json::to_string(&self.to_json_value())
            .map_err(|e| format!("serialize OpenEdbReviewSummary JSON: {e}"))
    }
}

/// Extract structured concurrency/TOCTOU/lock-across-await/reentry and DE
/// defense-pillar review signals directly from a live [`WorkspaceSearchIndex`].
#[must_use]
pub fn extract_open_edb_review_summary_from_index(
    index: &WorkspaceSearchIndex,
    changed_paths: Option<&[String]>,
) -> OpenEdbReviewSummary {
    let prefilter = WorkspaceEdbPrefilter {
        languages: &[],
        documents: &[],
        path_prefix: None,
        extension: None,
        required_tokens: &[],
        max_files: MAX_OPEN_EDB_REVIEW_FILES,
        max_facts: MAX_OPEN_EDB_REVIEW_FACTS,
    };
    let snapshot = index.project_prefiltered_edb(&prefilter);
    summarize_open_edb_review_signals(&snapshot, changed_paths)
}

/// Pure extractor converting Marlin's ASP `semantic-open-edb.v1`
/// [`WorkspaceEdbSnapshot`] into canonical Aitia review signals.
#[must_use]
pub fn summarize_open_edb_review_signals(
    snapshot: &WorkspaceEdbSnapshot,
    changed_paths: Option<&[String]>,
) -> OpenEdbReviewSummary {
    let path_filter: Option<BTreeSet<&str>> = changed_paths
        .filter(|paths| !paths.is_empty())
        .map(|paths| paths.iter().map(String::as_str).collect());

    let path_admitted = |path: &str| -> bool {
        match &path_filter {
            Some(allowed) => allowed.contains(path),
            None => true,
        }
    };

    let scanned_files = snapshot
        .files
        .iter()
        .filter(|f| path_admitted(&f.path))
        .count();

    let mut signals: BTreeSet<String> = BTreeSet::new();
    let mut evidence: Vec<OpenEdbSignalEvidence> = Vec::new();
    let mut record = |sig: &str, file: &str, line: usize, symbol: &str, detail: String| {
        signals.insert(sig.to_owned());
        if evidence.len() < MAX_OPEN_EDB_EVIDENCE_ITEMS {
            let duplicate = evidence
                .iter()
                .any(|e| e.signal == sig && e.file == file && e.symbol == symbol);
            if !duplicate {
                evidence.push(OpenEdbSignalEvidence {
                    signal: sig.to_owned(),
                    file: file.to_owned(),
                    line,
                    symbol: symbol.to_owned(),
                    detail,
                });
            }
        }
    };

    let mut file_acc: BTreeMap<String, FileHazardAcc> = BTreeMap::new();
    let mut scanned_entities = 0usize;
    let mut scanned_edges = 0usize;

    for ent in snapshot.entities.iter().filter(|e| path_admitted(&e.path)) {
        scanned_entities += 1;
        inspect_edb_entity(ent, &mut file_acc, &mut record);
    }

    for edge in snapshot.edges.iter().filter(|e| path_admitted(&e.path)) {
        scanned_edges += 1;
        inspect_edb_edge(edge, &mut file_acc, &mut record);
    }

    for (file, acc) in &file_acc {
        if let (Some((c_line, c_sym)), Some((m_line, m_sym))) = (&acc.has_check, &acc.has_mutate) {
            record(
                "toctou-check-mutate",
                file,
                *c_line,
                c_sym,
                format!(
                    "ASP Open EDB check `{c_sym}` (L{c_line}) paired with mutation `{m_sym}` (L{m_line})"
                ),
            );
        }
        if let (Some((l_line, l_sym)), Some((a_line, a_sym))) =
            (&acc.has_lock, &acc.has_async_or_await)
        {
            record(
                "holds-lock-across-await",
                file,
                *l_line,
                l_sym,
                format!(
                    "ASP Open EDB lock `{l_sym}` (L{l_line}) co-occurs with async/await `{a_sym}` (L{a_line})"
                ),
            );
        }
        if let (Some((e_line, e_sym)), Some((w_line, w_sym))) =
            (&acc.has_external_call, &acc.has_state_write)
        {
            record(
                "state-reentry",
                file,
                *e_line,
                e_sym,
                format!(
                    "ASP Open EDB external callback `{e_sym}` (L{e_line}) co-occurs with state write `{w_sym}` (L{w_line})"
                ),
            );
        }
    }

    OpenEdbReviewSummary {
        schema: OPEN_EDB_REVIEW_SUMMARY_SCHEMA.to_owned(),
        generation_digest: snapshot.generation_digest.as_str().to_owned(),
        scanned_files,
        scanned_entities,
        scanned_edges,
        signals: signals.into_iter().collect(),
        evidence,
    }
}

#[derive(Default)]
struct FileHazardAcc {
    has_check: Option<(usize, String)>,
    has_mutate: Option<(usize, String)>,
    has_async_or_await: Option<(usize, String)>,
    has_lock: Option<(usize, String)>,
    has_external_call: Option<(usize, String)>,
    has_state_write: Option<(usize, String)>,
}

impl FileHazardAcc {
    fn note_check(&mut self, line: usize, sym: &str) {
        if self.has_check.is_none() {
            self.has_check = Some((line, sym.to_owned()));
        }
    }

    fn note_mutate(&mut self, line: usize, sym: &str) {
        if self.has_mutate.is_none() {
            self.has_mutate = Some((line, sym.to_owned()));
        }
    }

    fn note_async(&mut self, line: usize, sym: &str) {
        if self.has_async_or_await.is_none() {
            self.has_async_or_await = Some((line, sym.to_owned()));
        }
    }

    fn note_lock(&mut self, line: usize, sym: &str) {
        if self.has_lock.is_none() {
            self.has_lock = Some((line, sym.to_owned()));
        }
    }

    fn note_external_call(&mut self, line: usize, sym: &str) {
        if self.has_external_call.is_none() {
            self.has_external_call = Some((line, sym.to_owned()));
        }
    }

    fn note_state_write(&mut self, line: usize, sym: &str) {
        if self.has_state_write.is_none() {
            self.has_state_write = Some((line, sym.to_owned()));
        }
    }
}

fn inspect_edb_entity<F>(
    ent: &WorkspaceEdbEntityFact,
    file_acc: &mut BTreeMap<String, FileHazardAcc>,
    record: &mut F,
) where
    F: FnMut(&str, &str, usize, &str, String),
{
    let name_lc = ent.name.to_ascii_lowercase();
    let kind_lc = ent.kind.to_ascii_lowercase();
    let lang_kind_lc = ent.language_kind.to_ascii_lowercase();
    let path_lc = ent.path.to_ascii_lowercase();

    for attr in &ent.attrs {
        let k_lc = attr.key.to_ascii_lowercase();
        let v_lc = attr.value.to_ascii_lowercase();
        for direct in [
            "toctou-check-mutate",
            "holds-lock-across-await",
            "unsync-shared-mutation",
            "state-reentry",
            "concurrent-entry",
            "unbounded-channel",
            "blocking-in-async",
            "unbounded-buffer-alloc",
            "resource-lease-unbounded",
            "auth-boundary-check",
            "subprocess-exec",
            "storage-state-mutation",
        ] {
            if k_lc == direct || v_lc.contains(direct) {
                record(
                    direct,
                    &ent.path,
                    ent.line,
                    &ent.name,
                    format!("explicit ASP Open EDB attr `{}`=`{}`", attr.key, attr.value),
                );
            }
        }
        if (k_lc == "async" && v_lc == "true") || v_lc.contains("async") {
            file_acc
                .entry(ent.path.clone())
                .or_default()
                .note_async(ent.line, &ent.name);
        }
        if (k_lc == "mutable" || k_lc == "shared_mut") && v_lc == "true" {
            record(
                "unsync-shared-mutation",
                &ent.path,
                ent.line,
                &ent.name,
                format!("ASP Open EDB shared mutable entity attr `{}`", attr.key),
            );
        }
    }

    if lang_kind_lc.contains("async") || kind_lc.contains("async") {
        file_acc
            .entry(ent.path.clone())
            .or_default()
            .note_async(ent.line, &ent.name);
    }
    if lang_kind_lc.contains("static_mut")
        || name_lc.contains("unsafe_cell")
        || kind_lc == "static_mut"
    {
        record(
            "unsync-shared-mutation",
            &ent.path,
            ent.line,
            &ent.name,
            format!(
                "ASP Open EDB unsynchronized shared state `{}` ({})",
                ent.name, ent.language_kind
            ),
        );
    }
    if name_lc.contains("rpc_handler")
        || name_lc.contains("grpc_handler")
        || name_lc.contains("http_handler")
        || name_lc.contains("concurrent")
        || kind_lc == "goroutine"
    {
        record(
            "concurrent-entry",
            &ent.path,
            ent.line,
            &ent.name,
            format!("ASP Open EDB concurrent entrypoint `{}`", ent.name),
        );
    }
    for (needle, domain_sig) in [
        ("supply_chain", "supply_chain"),
        ("enclave", "enclave"),
        ("key_rotation", "key_rotation"),
        ("post_quantum", "post_quantum"),
        ("zk_selective", "zk_selective"),
        ("geo_residency", "geo_residency"),
        ("federated_org", "federated_org"),
        ("model_weight", "model_weight"),
    ] {
        if name_lc.contains(needle) || path_lc.contains(needle) {
            record(
                domain_sig,
                &ent.path,
                ent.line,
                &ent.name,
                format!(
                    "ASP Open EDB domain symbol `{}` matched `{domain_sig}`",
                    ent.name
                ),
            );
        }
    }
}

fn inspect_edb_edge<F>(
    edge: &WorkspaceEdbEdgeFact,
    file_acc: &mut BTreeMap<String, FileHazardAcc>,
    record: &mut F,
) where
    F: FnMut(&str, &str, usize, &str, String),
{
    let rel_lc = edge.relation.to_ascii_lowercase();
    let dst_lc = edge.dst.to_ascii_lowercase();
    let src_lc = edge.src.to_ascii_lowercase();

    for direct in [
        "toctou-check-mutate",
        "holds-lock-across-await",
        "unsync-shared-mutation",
        "state-reentry",
        "concurrent-entry",
        "unbounded-channel",
        "blocking-in-async",
        "unbounded-buffer-alloc",
        "resource-lease-unbounded",
        "auth-boundary-check",
        "subprocess-exec",
        "storage-state-mutation",
    ] {
        if rel_lc == direct || rel_lc.replace('_', "-") == direct {
            record(
                direct,
                &edge.path,
                edge.line,
                &edge.src,
                format!(
                    "explicit ASP Open EDB edge `{}` -> `{}`",
                    edge.relation, edge.dst
                ),
            );
        }
    }

    if matches_any_stem(
        &dst_lc,
        &[
            "exists",
            "is_file",
            "check_",
            "can_",
            "verify_",
            "has_permission",
            "balance",
            "quota",
            "stat",
        ],
    ) || rel_lc == "checks"
        || rel_lc == "guards"
    {
        file_acc
            .entry(edge.path.clone())
            .or_default()
            .note_check(edge.line, &edge.dst);
    }

    if matches_any_stem(
        &dst_lc,
        &[
            "write",
            "remove",
            "unlink",
            "rename",
            "set_",
            "update_",
            "debit",
            "withdraw",
            "deduct",
            "transfer",
            "delete",
            "commit_state",
        ],
    ) || rel_lc == "mutates"
        || rel_lc == "writes"
    {
        let acc = file_acc.entry(edge.path.clone()).or_default();
        acc.note_mutate(edge.line, &edge.dst);
        if rel_lc == "mutates" || rel_lc == "writes" || dst_lc.contains("state") {
            acc.note_state_write(edge.line, &edge.dst);
        }
    }

    if matches_any_stem(
        &dst_lc,
        &[
            ".lock",
            "::lock",
            "write_lock",
            "read_lock",
            "acquire_lock",
            "mutex",
            "rwlock",
        ],
    ) || rel_lc == "acquires_lock"
        || rel_lc == "holds_lock"
    {
        file_acc
            .entry(edge.path.clone())
            .or_default()
            .note_lock(edge.line, &edge.dst);
    }

    if rel_lc == "awaits" || dst_lc.contains("await") || src_lc.contains("async") {
        file_acc
            .entry(edge.path.clone())
            .or_default()
            .note_async(edge.line, &edge.dst);
    }

    if rel_lc == "spawns"
        || dst_lc.contains("tokio::spawn")
        || dst_lc.contains("thread::spawn")
        || dst_lc.contains("spawn_blocking")
    {
        record(
            "concurrent-entry",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB concurrent spawn `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if rel_lc == "mutates_shared" || rel_lc == "unsync_write" {
        record(
            "unsync-shared-mutation",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB shared mutation `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if rel_lc == "external_call" || dst_lc.contains("callback") || dst_lc.contains("reentrant") {
        file_acc
            .entry(edge.path.clone())
            .or_default()
            .note_external_call(edge.line, &edge.dst);
    }

    if dst_lc.contains("unbounded_channel") || dst_lc.contains("mpsc::unbounded") {
        record(
            "unbounded-channel",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB unbounded channel `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if dst_lc.contains("thread::sleep") || dst_lc.contains("std::thread::sleep") {
        record(
            "blocking-in-async",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB blocking sleep `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if dst_lc.contains("read_to_end") || dst_lc.contains("read_to_string") {
        record(
            "unbounded-buffer-alloc",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB unbounded buffer read `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if matches_any_stem(
        &dst_lc,
        &[
            "verify_token",
            "check_token",
            "validate_nonce",
            "authorize",
            "bearer",
        ],
    ) {
        record(
            "auth-boundary-check",
            &edge.path,
            edge.line,
            &edge.src,
            format!("ASP Open EDB auth boundary `{}` -> `{}`", edge.src, edge.dst),
        );
    }

    if matches_any_stem(
        &dst_lc,
        &["command::new", "exec.command", "open-process", "sh -c"],
    ) {
        record(
            "subprocess-exec",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB subprocess spawn `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }

    if matches_any_stem(&dst_lc, &["wal_append", "cas_put", "fsync", "sqlite"]) {
        record(
            "storage-state-mutation",
            &edge.path,
            edge.line,
            &edge.src,
            format!(
                "ASP Open EDB durable storage mutation `{}` -> `{}`",
                edge.src, edge.dst
            ),
        );
    }
}

fn matches_any_stem(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

/// Production read-only `ToolRuntime` handler binding Marlin Agent Core's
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
        ] {
            if let Some(value) = admitted.get_str(param_key) {
                obj.insert(wire_key.to_owned(), Value::String(value.to_owned()));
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
            if let Some(ref shared_idx) = workspace_index
                && let Some(obj) = req_val.as_object_mut()
            {
                let has_explicit_summary = obj
                    .get("openEdbSummary")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                if !has_explicit_summary {
                    let summary_wire = match shared_idx.read() {
                        Ok(guard) => {
                            let summary = extract_open_edb_review_summary_from_index(&guard, None);
                            if summary.signals.is_empty() {
                                Ok(None)
                            } else {
                                summary.to_wire_json().map(Some)
                            }
                        }
                        Err(err) => {
                            Err(format!("ASP Open EDB workspace index lock poisoned: {err}"))
                        }
                    };
                    match summary_wire {
                        Ok(Some(wire)) => {
                            obj.insert("openEdbSummary".to_owned(), Value::String(wire));
                        }
                        Ok(None) => {}
                        Err(err) => return ModelToolOutcome::Failed(err),
                    }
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

/// One typed diff finding projected for Marlin's Magit human disposition panel.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AitiaMagitFinding {
    pub id: String,
    pub file: String,
    pub line: usize,
    pub rule: String,
    pub hallucination_class: String,
    pub detail: String,
}

/// Summary of one machine-executed Quint or Lean 4 ephemeral overlay projected
/// for Marlin's Magit workbench.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AitiaMagitOverlaySummary {
    pub model_id: String,
    pub formal_kind: String,
    pub machine_executed: bool,
    pub passed: bool,
    pub countermodel_verified: bool,
    pub itf_counterexample_captured: bool,
    pub itf_step_count: usize,
    pub itf_trace_digest: Option<String>,
    pub shadow_import_only_counterexample: bool,
    pub stored_in_sidecar_vault: bool,
    pub resolver_digest: String,
    pub archived_overlay_path: Option<String>,
    pub archived_receipt_path: Option<String>,
}

/// Typed read-only human-disposition snapshot projected from `StepReview` JSON
/// for Marlin's `ui-magit` / `marlin-agent-app-server` review workbench.
///
/// Strictly enforces `action_authorized == false`: the UI displays verified
/// evidence and competing hypotheses, while explicit human confirmation gates
/// any subsequent sidecar commit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AitiaMagitReviewSnapshot {
    pub target_repo: String,
    pub base_ref: String,
    pub context_digest: String,
    pub diff_decision: String,
    pub core_floor_preserved: bool,
    pub shared_prefix_cas_hit: bool,
    pub ascent_choice_status: String,
    pub world_count: usize,
    pub surviving_branch: Option<String>,
    pub open_obligations: Vec<String>,
    pub findings: Vec<AitiaMagitFinding>,
    pub quint_overlay: Option<AitiaMagitOverlaySummary>,
    pub lean_overlay: Option<AitiaMagitOverlaySummary>,
    pub recommended_formal_models: Vec<String>,
    pub confirmed_repro_witnesses: Vec<String>,
    pub unconfirmed_repro_witnesses: Vec<String>,
    pub failed_repro_patches: Vec<String>,
    pub g2_dirty_repro_patches: Vec<String>,
    pub de_activation_mode: Option<String>,
    pub de_enabled_modules: Vec<String>,
    pub de_required_asp_lenses: Vec<String>,
    pub de_adversarial_obligations: Vec<String>,
    pub dynamic_dag_admitted: Option<bool>,
    pub dynamic_dag_waves: usize,
    pub nono_kernel_confined_probes: usize,
    pub trace_conformance_verified: usize,
    pub trace_state_transitions_verified: usize,
    pub degenerate_constant_traces_rejected: usize,
    pub itf_value_aligned_probes: usize,
    pub itf_value_divergent_probes_rejected: usize,
    pub func_sec_at_1_verified_witnesses: usize,
    pub failed_functional_oracles: usize,
    pub human_disposition_required: bool,
    pub action_authorized: bool,
}

impl AitiaMagitReviewSnapshot {
    /// Project a raw `StepReview` JSON envelope into a typed Magit review panel
    /// snapshot, failing closed unless `actionAuthorized == false`.
    pub fn from_review_response(resp: &Value) -> Result<Self, String> {
        if resp.get("actionAuthorized").and_then(Value::as_bool) != Some(false) {
            return Err(
                "fail-closed Magit projection: StepReview response must certify actionAuthorized=false"
                    .to_owned(),
            );
        }
        let sp = &resp["sharedPrefix"];
        let target_repo = sp["targetRepo"]
            .as_str()
            .unwrap_or("external-repo")
            .to_owned();
        let base_ref = sp["baseRef"].as_str().unwrap_or("HEAD").to_owned();
        let context_digest = sp["contextDigest"].as_str().unwrap_or("").to_owned();
        let diff_decision = sp["diffDecision"].as_str().unwrap_or("REFUSE").to_owned();
        let core_floor_preserved = sp["coreFloorPreserved"].as_bool().unwrap_or(false);
        let shared_prefix_cas_hit = sp["sharedPrefixCasHit"].as_bool().unwrap_or(false);

        let sol = &resp["ascentChoiceSolution"];
        let ascent_choice_status = sol["choiceStatus"]
            .as_str()
            .unwrap_or("unsatisfiable")
            .to_owned();
        let world_count = json_u64_to_usize(&sol["worldCount"]);
        let surviving_branch = sol["worlds"]
            .as_array()
            .and_then(|arr| {
                (arr.len() == 1)
                    .then(|| arr[0]["reviewBranch"].as_str())
                    .flatten()
            })
            .map(str::to_owned);

        let open_obligations = resp["openObligations"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let findings = match resp["diffFindings"].as_array() {
            Some(arr) => arr
                .iter()
                .map(|f| AitiaMagitFinding {
                    id: f["id"].as_str().unwrap_or("").to_owned(),
                    file: f["file"].as_str().unwrap_or("").to_owned(),
                    line: json_u64_to_usize(&f["line"]),
                    rule: f["rule"].as_str().unwrap_or("").to_owned(),
                    hallucination_class: f["hallucinationClass"].as_str().unwrap_or("").to_owned(),
                    detail: f["detail"].as_str().unwrap_or("").to_owned(),
                })
                .collect(),
            None => Vec::new(),
        };

        let recommended_formal_models = resp["recommendedFormalModels"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| m["modelId"].as_str())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let quint_overlay = resp
            .get("formalOverlayExecution")
            .filter(|v| v.is_object())
            .map(|v| parse_overlay_summary(v, "quint"));
        let lean_overlay = resp
            .get("leanOverlayExecution")
            .filter(|v| v.is_object())
            .map(|v| parse_overlay_summary(v, "lean4"));

        let string_array = |key: &str| -> Vec<String> {
            resp.get(key)
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let confirmed_repro_witnesses = string_array("confirmedReproWitnesses");
        let unconfirmed_repro_witnesses = string_array("unconfirmedReproWitnesses");
        let failed_repro_patches = string_array("failedReproPatches");
        let g2_dirty_repro_patches = string_array("g2DirtyReproPatches");

        let de_proj = resp.get("deMonitoringProjection");
        let de_activation_mode = de_proj
            .and_then(|v| v.get("activationMode"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let de_proj_str_array = |key: &str| -> Vec<String> {
            de_proj
                .and_then(|v| v.get(key))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let de_enabled_modules = de_proj_str_array("enabledModules");
        let de_required_asp_lenses = de_proj_str_array("requiredAspLenses");
        let de_adversarial_obligations = de_proj_str_array("adversarialObligations");

        let dag_eval = resp.get("dynamicDagEvaluation");
        let dynamic_dag_admitted = dag_eval
            .and_then(|v| v.get("admitted"))
            .and_then(Value::as_bool);
        let dynamic_dag_waves = dag_eval
            .and_then(|v| v.get("funflowWaves"))
            .and_then(Value::as_array)
            .map_or(0, Vec::len);

        let mut nono_kernel_confined_probes = 0usize;
        let mut trace_conformance_verified = 0usize;
        let mut trace_state_transitions_verified = 0usize;
        let mut degenerate_constant_traces_rejected = 0usize;
        let mut itf_value_aligned_probes = 0usize;
        let mut itf_value_divergent_probes_rejected = 0usize;
        if let Some(traces) = resp
            .get("traceConformanceExecutions")
            .and_then(Value::as_array)
        {
            for entry in traces {
                if entry.get("kernelNetworkBlocked").and_then(Value::as_bool) == Some(true) {
                    nono_kernel_confined_probes = nono_kernel_confined_probes.saturating_add(1);
                }
                let verified =
                    entry.get("conformanceVerified").and_then(Value::as_bool) == Some(true);
                if verified {
                    trace_conformance_verified = trace_conformance_verified.saturating_add(1);
                    trace_state_transitions_verified = trace_state_transitions_verified
                        .saturating_add(json_u64_to_usize(&entry["stateTransitionCount"]));
                    if entry
                        .get("itfValueAlignmentVerified")
                        .and_then(Value::as_bool)
                        == Some(true)
                    {
                        itf_value_aligned_probes = itf_value_aligned_probes.saturating_add(1);
                    }
                } else {
                    if entry
                        .get("degenerateConstantTrace")
                        .and_then(Value::as_bool)
                        == Some(true)
                    {
                        degenerate_constant_traces_rejected =
                            degenerate_constant_traces_rejected.saturating_add(1);
                    }
                    if entry
                        .get("itfValueDivergenceRejected")
                        .and_then(Value::as_bool)
                        == Some(true)
                    {
                        itf_value_divergent_probes_rejected =
                            itf_value_divergent_probes_rejected.saturating_add(1);
                    }
                }
            }
        }

        let mut func_sec_at_1_verified_witnesses = 0usize;
        let mut failed_functional_oracles = 0usize;
        if let Some(repros) = resp
            .get("reproSandboxExecutions")
            .and_then(Value::as_array)
        {
            for entry in repros {
                if entry.get("funcSecAt1Verified").and_then(Value::as_bool) == Some(true) {
                    func_sec_at_1_verified_witnesses =
                        func_sec_at_1_verified_witnesses.saturating_add(1);
                } else if entry.get("verdict").and_then(Value::as_str)
                    == Some("failed-functional-oracle")
                    || (entry.get("functionalOracleRan").and_then(Value::as_bool) == Some(true)
                        && entry
                            .get("functionalOraclePassed")
                            .and_then(Value::as_bool)
                            == Some(false))
                {
                    failed_functional_oracles = failed_functional_oracles.saturating_add(1);
                }
            }
        }

        Ok(Self {
            target_repo,
            base_ref,
            context_digest,
            diff_decision,
            core_floor_preserved,
            shared_prefix_cas_hit,
            ascent_choice_status,
            world_count,
            surviving_branch,
            open_obligations,
            findings,
            quint_overlay,
            lean_overlay,
            recommended_formal_models,
            confirmed_repro_witnesses,
            unconfirmed_repro_witnesses,
            failed_repro_patches,
            g2_dirty_repro_patches,
            de_activation_mode,
            de_enabled_modules,
            de_required_asp_lenses,
            de_adversarial_obligations,
            dynamic_dag_admitted,
            dynamic_dag_waves,
            nono_kernel_confined_probes,
            trace_conformance_verified,
            trace_state_transitions_verified,
            degenerate_constant_traces_rejected,
            itf_value_aligned_probes,
            itf_value_divergent_probes_rejected,
            func_sec_at_1_verified_witnesses,
            failed_functional_oracles,
            human_disposition_required: true,
            action_authorized: false,
        })
    }
}

fn json_u64_to_usize(v: &Value) -> usize {
    match v.as_u64() {
        Some(n) => match usize::try_from(n) {
            Ok(parsed) => parsed,
            Err(_) => usize::MAX,
        },
        None => 0,
    }
}

fn parse_overlay_summary(v: &Value, kind: &str) -> AitiaMagitOverlaySummary {
    AitiaMagitOverlaySummary {
        model_id: v["modelId"].as_str().unwrap_or("").to_owned(),
        formal_kind: kind.to_owned(),
        machine_executed: v["machineExecuted"].as_bool().unwrap_or(false),
        passed: v["passed"].as_bool().unwrap_or(false),
        countermodel_verified: v["countermodelVerified"].as_bool().unwrap_or(false),
        itf_counterexample_captured: v["itfCounterexampleCaptured"].as_bool().unwrap_or(false),
        itf_step_count: json_u64_to_usize(&v["itfStepCount"]),
        itf_trace_digest: v["itfTraceDigest"].as_str().map(str::to_owned),
        shadow_import_only_counterexample: v["shadowImportOnlyCounterexample"]
            .as_bool()
            .unwrap_or(false),
        stored_in_sidecar_vault: v["storedInSidecarVault"].as_bool().unwrap_or(false),
        resolver_digest: v["resolverDigest"].as_str().unwrap_or("").to_owned(),
        archived_overlay_path: v["archivedOverlayPath"].as_str().map(str::to_owned),
        archived_receipt_path: v["archivedReceiptPath"].as_str().map(str::to_owned),
    }
}

fn encode_grpc_frame(payload: &[u8]) -> Result<Vec<u8>, String> {
    let len = u32::try_from(payload.len())
        .map_err(|_| "gRPC request payload exceeds u32 frame limit".to_owned())?;
    let mut frame = Vec::with_capacity(5 + payload.len());
    frame.push(0u8);
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

fn decode_grpc_frame(body: &[u8]) -> Result<&[u8], String> {
    if body.len() < 5 {
        return Err("aitia gRPC response shorter than 5-byte frame prefix".to_owned());
    }
    if body[0] != 0 {
        return Err("compressed aitia gRPC frames are not supported".to_owned());
    }
    let declared = u32::from_be_bytes([body[1], body[2], body[3], body[4]]) as usize;
    if declared != body.len() - 5 {
        return Err(format!(
            "aitia gRPC frame length mismatch: declared={declared}, actual={}",
            body.len() - 5
        ));
    }
    Ok(&body[5..])
}
