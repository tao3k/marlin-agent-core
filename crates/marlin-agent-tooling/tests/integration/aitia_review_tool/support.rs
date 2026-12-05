// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Shared mock loopback gRPC server, Git helper, and ASP Open-EDB seed fixtures.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

use marlin_agent_protocol::ModelToolName;
use marlin_agent_runtime::{
    CapabilityToolDeclarationRequest, ModelToolDeclaration, ToolParameterName, ToolParameterSpec,
    ToolParameterSpecRequest, ToolParameterType,
};
use marlin_agent_search_engine::{
    WorkspaceEdbAttr, WorkspaceEdbEdgeFact, WorkspaceEdbEntityFact, WorkspaceOpenEdbIngestBatch,
    WorkspaceSearchIndex,
};
use marlin_agent_tooling::{AITIA_REVIEW_TOOL_NAME, aitia_review_capability_id};
use serde_json::Value;

pub(super) fn optional_string_param(name: &str, desc: &str) -> ToolParameterSpec {
    ToolParameterSpec::from_request(ToolParameterSpecRequest {
        name: ToolParameterName::new(name).expect("param name"),
        param_type: ToolParameterType::String,
        description: desc.to_owned(),
        required: false,
        allowed_values: Vec::new(),
    })
    .expect("param spec")
}

pub(super) fn aitia_review_declaration(output_limit: usize) -> ModelToolDeclaration {
    ModelToolDeclaration::from_capability_request(CapabilityToolDeclarationRequest {
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("tool name"),
        description: "Read-only progressive Aitia SDLC review step.".to_owned(),
        capability_id: aitia_review_capability_id(),
        parameters: vec![
            optional_string_param("repo", "Target repo"),
            optional_string_param("base_ref", "Base ref"),
            optional_string_param("plan_sexp", "Review plan S-expr"),
            optional_string_param("quint_overlay_name", "Quint name"),
            optional_string_param("quint_overlay_source", "Quint source"),
            optional_string_param("lean_overlay_name", "Lean name"),
            optional_string_param("lean_overlay_source", "Lean source"),
            optional_string_param("vault_dir", "External vault dir"),
            optional_string_param("open_edb_summary", "ASP Open EDB summary"),
            optional_string_param("repro_witnesses", "Concrete repro witnesses"),
            optional_string_param("repro_witness_specs", "Isolated worktree repro specs"),
        ],
        timeout_seconds: 60,
        output_limit,
    })
    .expect("aitia review declaration")
}

pub(super) fn spawn_mock_aitia_grpc_server(
    expected_token: &str,
    response_body: Value,
) -> (
    SocketAddr,
    Arc<Mutex<Option<Value>>>,
    thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind mock gRPC");
    let addr = listener.local_addr().expect("local addr");
    let captured = Arc::new(Mutex::new(None));
    let captured_bg = Arc::clone(&captured);
    let expected_auth = format!("authorization: bearer {expected_token}");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept client");
        let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
        let mut request_line = String::new();
        reader.read_line(&mut request_line).expect("request line");
        assert!(
            request_line.starts_with("POST /aitia.marlin.v1.AitiaSidecarGateway/StepReview "),
            "unexpected request line: {request_line}"
        );
        let mut content_len = 0usize;
        let mut saw_auth = false;
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line).expect("header line");
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            let lower = line.trim().to_ascii_lowercase();
            if lower == expected_auth {
                saw_auth = true;
            }
            if let Some(len_str) = lower.strip_prefix("content-length:") {
                content_len = len_str.trim().parse().expect("content-length");
            }
        }
        assert!(saw_auth, "mock server must receive exact Bearer token");
        let mut frame = vec![0u8; content_len];
        reader.read_exact(&mut frame).expect("read frame");
        assert!(frame.len() >= 5 && frame[0] == 0);
        let req_json: Value = serde_json::from_slice(&frame[5..]).expect("decode request JSON");
        *captured_bg.lock().expect("lock captured") = Some(req_json);

        let resp_bytes = serde_json::to_vec(&response_body).expect("encode response JSON");
        let mut resp_frame = Vec::with_capacity(5 + resp_bytes.len());
        resp_frame.push(0u8);
        resp_frame.extend_from_slice(&(u32::try_from(resp_bytes.len()).unwrap()).to_be_bytes());
        resp_frame.extend_from_slice(&resp_bytes);
        let head = format!(
            "HTTP/1.1 200 OK\r\n\
             Content-Type: application/grpc+json\r\n\
             grpc-status: 0\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n\r\n",
            resp_frame.len()
        );
        stream.write_all(head.as_bytes()).expect("write resp head");
        stream.write_all(&resp_frame).expect("write resp frame");
        stream.flush().expect("flush mock resp");
    });
    (addr, captured, handle)
}


pub(super) fn seed_asp_open_edb_concurrency_facts(root: &Path) -> WorkspaceSearchIndex {
    let src_dir = root.join("src");
    std::fs::create_dir_all(&src_dir).expect("create src dir");
    std::fs::write(
        src_dir.join("ledger.rs"),
        "pub fn transfer_funds() { check_balance(); debit_balance(); }\n",
    )
    .expect("write ledger.rs");
    std::fs::write(
        src_dir.join("session.rs"),
        "pub async fn refresh_session() { acquire_lock(); remote_await(); }\n",
    )
    .expect("write session.rs");
    std::fs::write(
        src_dir.join("cache.rs"),
        "pub static mut GLOBAL_CACHE: usize = 0;\n",
    )
    .expect("write cache.rs");
    std::fs::write(
        src_dir.join("callback.rs"),
        "pub fn run_hook() { invoke_callback(); commit_state(); }\n",
    )
    .expect("write callback.rs");
    std::fs::write(
        src_dir.join("worker.rs"),
        "pub fn start_worker() { tokio::spawn(async {}); }\n",
    )
    .expect("write worker.rs");

    let mut index = WorkspaceSearchIndex::build(root);
    let batch = WorkspaceOpenEdbIngestBatch {
        schema_id: Some("semantic-open-edb.v1".to_owned()),
        schema_version: Some("1.0".to_owned()),
        language_id: Some("rust".to_owned()),
        provider_id: Some("asp-rust".to_owned()),
        entities: vec![
            WorkspaceEdbEntityFact {
                entity_id: String::new(),
                file_id: 0,
                path: "src/ledger.rs".to_owned(),
                line: 1,
                name: "transfer_funds".to_owned(),
                language: "rust".to_owned(),
                kind: "function".to_owned(),
                language_kind: "function_item".to_owned(),
                source: "asp-rust".to_owned(),
                attrs: Vec::new(),
            },
            WorkspaceEdbEntityFact {
                entity_id: String::new(),
                file_id: 0,
                path: "src/session.rs".to_owned(),
                line: 1,
                name: "refresh_session".to_owned(),
                language: "rust".to_owned(),
                kind: "function".to_owned(),
                language_kind: "async_function".to_owned(),
                source: "asp-rust".to_owned(),
                attrs: vec![WorkspaceEdbAttr {
                    key: "async".to_owned(),
                    value: "true".to_owned(),
                }],
            },
            WorkspaceEdbEntityFact {
                entity_id: String::new(),
                file_id: 0,
                path: "src/cache.rs".to_owned(),
                line: 1,
                name: "GLOBAL_CACHE".to_owned(),
                language: "rust".to_owned(),
                kind: "static_mut".to_owned(),
                language_kind: "static_mut_item".to_owned(),
                source: "asp-rust".to_owned(),
                attrs: Vec::new(),
            },
        ],
        edges: vec![
            WorkspaceEdbEdgeFact {
                src: "transfer_funds".to_owned(),
                relation: "calls".to_owned(),
                dst: "check_balance".to_owned(),
                path: "src/ledger.rs".to_owned(),
                line: 1,
            },
            WorkspaceEdbEdgeFact {
                src: "transfer_funds".to_owned(),
                relation: "calls".to_owned(),
                dst: "debit_balance".to_owned(),
                path: "src/ledger.rs".to_owned(),
                line: 1,
            },
            WorkspaceEdbEdgeFact {
                src: "refresh_session".to_owned(),
                relation: "acquires_lock".to_owned(),
                dst: "session_mutex.lock".to_owned(),
                path: "src/session.rs".to_owned(),
                line: 1,
            },
            WorkspaceEdbEdgeFact {
                src: "run_hook".to_owned(),
                relation: "external_call".to_owned(),
                dst: "invoke_callback".to_owned(),
                path: "src/callback.rs".to_owned(),
                line: 1,
            },
            WorkspaceEdbEdgeFact {
                src: "run_hook".to_owned(),
                relation: "writes".to_owned(),
                dst: "commit_state".to_owned(),
                path: "src/callback.rs".to_owned(),
                line: 1,
            },
            WorkspaceEdbEdgeFact {
                src: "start_worker".to_owned(),
                relation: "spawns".to_owned(),
                dst: "tokio::spawn".to_owned(),
                path: "src/worker.rs".to_owned(),
                line: 1,
            },
        ],
    };
    let ingest = index.ingest_open_edb_facts(batch);
    assert!(
        ingest.ingested_entities >= 3 && ingest.ingested_edges >= 6,
        "expected ASP Open EDB facts ingested: {ingest:?}"
    );
    index
}


pub(super) fn run_git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(repo)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Marlin Test")
        .env("GIT_AUTHOR_EMAIL", "marlin-test@example.com")
        .env("GIT_COMMITTER_NAME", "Marlin Test")
        .env("GIT_COMMITTER_EMAIL", "marlin-test@example.com")
        .status()
        .expect("spawn git");
    assert!(status.success(), "git {args:?} failed with {status}");
}

