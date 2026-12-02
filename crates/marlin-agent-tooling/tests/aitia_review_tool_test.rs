// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

use marlin_agent_protocol::{ModelToolCall, ModelToolCallId, ModelToolName};
use marlin_agent_runtime::{
    CapabilityToolDeclarationRequest, ModelToolCatalogError, ModelToolDeclaration,
    ModelToolOutcome, TokioAgentRuntime, TokioAgentRuntimeBuildRequest, ToolCapabilityBinder,
    ToolCapabilityId, ToolCapabilityRegistry, ToolParameterName, ToolParameterSpec,
    ToolParameterSpecRequest, ToolParameterType, ToolRuntime,
};
use marlin_agent_search_engine::{
    WorkspaceEdbAttr, WorkspaceEdbEdgeFact, WorkspaceEdbEntityFact, WorkspaceOpenEdbIngestBatch,
    WorkspaceSearchIndex,
};
use marlin_agent_tooling::{
    AITIA_REVIEW_CAPABILITY_ID, AITIA_REVIEW_TOOL_NAME, AitiaMagitReviewSnapshot,
    AitiaReviewCapabilityBinder, AitiaReviewToolHandler, AitiaSidecarGrpcClient,
    ManagedAitiaSidecarServer, OPEN_EDB_REVIEW_SUMMARY_SCHEMA, aitia_review_capability_id,
    catalog_from_declarations_with_registry, extract_open_edb_review_summary_from_index,
    register_aitia_review_capability, register_aitia_review_capability_with_index,
};
use serde_json::{Map, Value, json};

#[test]
fn magit_projection_enforces_zero_authority_and_extracts_overlays() {
    let forged = json!({
        "actionAuthorized": true,
        "sharedPrefix": { "targetRepo": "demo", "diffDecision": "ADMIT" }
    });
    assert!(
        AitiaMagitReviewSnapshot::from_review_response(&forged).is_err(),
        "Magit projection MUST reject any payload claiming actionAuthorized=true"
    );

    let valid = json!({
        "actionAuthorized": false,
        "sharedPrefix": {
            "targetRepo": "marlin-agent-core",
            "baseRef": "HEAD",
            "contextDigest": "sha256:1111",
            "diffDecision": "REFUSE",
            "coreFloorPreserved": true,
            "sharedPrefixCasHit": true
        },
        "ascentChoiceSolution": {
            "choiceStatus": "unique-deduction",
            "worldCount": 1,
            "worlds": [{ "reviewBranch": "repair-g2-defects" }]
        },
        "openObligations": ["SWE-083", "SWE-146"],
        "diffFindings": [{
            "id": "g2-1",
            "file": "src/auth_gate.rs",
            "line": 2,
            "rule": "rust-silent-fallback",
            "hallucinationClass": "silent-fallback",
            "detail": "unwrap_or_default masks error"
        }],
        "recommendedFormalModels": [
            { "modelId": "ControlPlaneAuthAndGovernanceConfinement" },
            { "modelId": "oauth-token-lifecycle" }
        ],
        "formalOverlayExecution": {
            "modelId": "AuthGateOverlay.qnt",
            "machineExecuted": true,
            "passed": true,
            "countermodelVerified": true,
            "storedInSidecarVault": true,
            "resolverDigest": "sha256:aaaa",
            "archivedOverlayPath": "/tmp/vault/aaaa.AuthGateOverlay.qnt",
            "archivedReceiptPath": "/tmp/vault/aaaa.AuthGateOverlay.qnt.receipt.json"
        },
        "leanOverlayExecution": {
            "modelId": "AuthGateOverlay.lean",
            "machineExecuted": true,
            "passed": true,
            "countermodelVerified": true,
            "storedInSidecarVault": true,
            "resolverDigest": "sha256:bbbb",
            "archivedOverlayPath": "/tmp/vault/bbbb.AuthGateOverlay.lean",
            "archivedReceiptPath": "/tmp/vault/bbbb.AuthGateOverlay.lean.receipt.json"
        }
    });

    let snap = AitiaMagitReviewSnapshot::from_review_response(&valid).expect("project snapshot");
    assert_eq!(snap.target_repo, "marlin-agent-core");
    assert_eq!(snap.world_count, 1);
    assert_eq!(snap.surviving_branch.as_deref(), Some("repair-g2-defects"));
    assert!(snap.shared_prefix_cas_hit);
    assert!(snap.human_disposition_required);
    assert!(!snap.action_authorized);
    assert_eq!(snap.findings.len(), 1);
    assert_eq!(snap.recommended_formal_models.len(), 2);
    assert_eq!(
        snap.quint_overlay
            .as_ref()
            .and_then(|o| o.archived_overlay_path.as_deref()),
        Some("/tmp/vault/aaaa.AuthGateOverlay.qnt")
    );
    assert_eq!(
        snap.lean_overlay
            .as_ref()
            .and_then(|o| o.archived_receipt_path.as_deref()),
        Some("/tmp/vault/bbbb.AuthGateOverlay.lean.receipt.json")
    );
}

#[test]
fn magit_projection_tracks_dynamic_dag_nono_confinement_and_p4_t1_trace_conformance() {
    let payload = json!({
        "actionAuthorized": false,
        "sharedPrefix": {
            "targetRepo": "marlin-mygo",
            "baseRef": "HEAD",
            "contextDigest": "sha256:9999",
            "diffDecision": "ADMIT",
            "coreFloorPreserved": true,
            "sharedPrefixCasHit": false
        },
        "ascentChoiceSolution": {
            "choiceStatus": "unique-deduction",
            "worldCount": 1,
            "worlds": [{ "reviewBranch": "admit-bounded-clip" }]
        },
        "formalOverlayExecution": {
            "modelId": "ClipboardBoundedOverlay.qnt",
            "machineExecuted": true,
            "passed": true,
            "countermodelVerified": true,
            "itfCounterexampleCaptured": true,
            "itfStepCount": 4,
            "itfTraceDigest": "sha256:6e40c74a",
            "shadowImportOnlyCounterexample": true,
            "storedInSidecarVault": true,
            "resolverDigest": "sha256:cccc"
        },
        "dynamicDagEvaluation": {
            "admitted": true,
            "funflowWaves": [
                ["quint-overlay", "lean-overlay"],
                ["go-trace-repro"]
            ]
        },
        "traceConformanceExecutions": [
            {
                "traceId": "trace-real-transition",
                "conformanceVerified": true,
                "sandboxConfinement": "nono-kernel-block-net",
                "kernelNetworkBlocked": true,
                "distinctStateCount": 3,
                "stateTransitionCount": 2,
                "degenerateConstantTrace": false,
                "itfValueAlignmentVerified": true,
                "itfValueDivergenceRejected": false
            },
            {
                "traceId": "trace-constant-zero",
                "conformanceVerified": false,
                "sandboxConfinement": "nono-kernel-block-net",
                "kernelNetworkBlocked": true,
                "distinctStateCount": 1,
                "stateTransitionCount": 0,
                "degenerateConstantTrace": true,
                "itfValueAlignmentVerified": false,
                "itfValueDivergenceRejected": false
            },
            {
                "traceId": "trace-itf-divergent",
                "conformanceVerified": false,
                "sandboxConfinement": "nono-kernel-block-net",
                "kernelNetworkBlocked": true,
                "distinctStateCount": 2,
                "stateTransitionCount": 1,
                "degenerateConstantTrace": false,
                "itfValueAlignmentVerified": false,
                "itfValueDivergenceRejected": true
            }
        ],
        "reproSandboxExecutions": [
            {
                "witnessId": "w-func-sec-ok",
                "verdict": "confirmed",
                "functionalOracleRan": true,
                "functionalOraclePassed": true,
                "funcSecAt1Verified": true
            },
            {
                "witnessId": "w-func-broken",
                "verdict": "failed-functional-oracle",
                "functionalOracleRan": true,
                "functionalOraclePassed": false,
                "funcSecAt1Verified": false
            }
        ]
    });

    let snap =
        AitiaMagitReviewSnapshot::from_review_response(&payload).expect("project Phase 6-10 snap");
    assert!(!snap.action_authorized);
    assert!(snap.human_disposition_required);
    assert_eq!(snap.dynamic_dag_admitted, Some(true));
    assert_eq!(snap.dynamic_dag_waves, 2);
    assert_eq!(snap.nono_kernel_confined_probes, 3);
    assert_eq!(snap.trace_conformance_verified, 1);
    assert_eq!(snap.trace_state_transitions_verified, 2);
    assert_eq!(snap.degenerate_constant_traces_rejected, 1);
    assert_eq!(snap.itf_value_aligned_probes, 1);
    assert_eq!(snap.itf_value_divergent_probes_rejected, 1);
    assert_eq!(snap.func_sec_at_1_verified_witnesses, 1);
    assert_eq!(snap.failed_functional_oracles, 1);
    assert!(
        snap.quint_overlay
            .as_ref()
            .is_some_and(|o| o.shadow_import_only_counterexample),
        "Magit overlay summary must surface shadowImportOnlyCounterexample flag"
    );
}

#[tokio::test]
async fn review_tool_handler_rejects_unexpected_tool_names_fail_closed() {
    let client = AitiaSidecarGrpcClient::new(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9),
        Some("test-token".to_owned()),
    );
    let handler = AitiaReviewToolHandler::new(client, PathBuf::from("."), None);
    let (runtime, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let call = ModelToolCall {
        id: ModelToolCallId::new("c-bad").expect("call id"),
        name: ModelToolName::new("bash").expect("tool name"),
        arguments: Map::new(),
    };
    let outcome = handler.run_tool(call, runtime.context()).await;
    match outcome {
        ModelToolOutcome::Failed(msg) => assert!(msg.contains("refused unexpected tool")),
        ModelToolOutcome::Completed(body) => panic!("expected fail-closed refusal, got {body}"),
    }
}

fn optional_string_param(name: &str, desc: &str) -> ToolParameterSpec {
    ToolParameterSpec::from_request(ToolParameterSpecRequest {
        name: ToolParameterName::new(name).expect("param name"),
        param_type: ToolParameterType::String,
        description: desc.to_owned(),
        required: false,
        allowed_values: Vec::new(),
    })
    .expect("param spec")
}

fn aitia_review_declaration(output_limit: usize) -> ModelToolDeclaration {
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

fn spawn_mock_aitia_grpc_server(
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

#[test]
fn capability_binder_validates_capability_and_parameter_schema_fail_closed() {
    let client = AitiaSidecarGrpcClient::new(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9),
        Some("tok".to_owned()),
    );
    let binder = AitiaReviewCapabilityBinder::new(client, PathBuf::from("/workspace/repo"), None);
    assert_eq!(binder.capability_id().as_str(), AITIA_REVIEW_CAPABILITY_ID);

    // Mismatched capability -> UnsupportedCapability
    let wrong_cap =
        ModelToolDeclaration::from_capability_request(CapabilityToolDeclarationRequest {
            name: ModelToolName::new("other_tool").expect("name"),
            description: "wrong cap".to_owned(),
            capability_id: ToolCapabilityId::new("git-inspect").expect("cap"),
            parameters: Vec::new(),
            timeout_seconds: 10,
            output_limit: 4096,
        })
        .expect("decl");
    assert_eq!(
        binder.bind(&wrong_cap).err(),
        Some(ModelToolCatalogError::UnsupportedCapability)
    );

    // Unknown parameter -> InvalidCallSet
    let unknown_param =
        ModelToolDeclaration::from_capability_request(CapabilityToolDeclarationRequest {
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            description: "unknown param".to_owned(),
            capability_id: aitia_review_capability_id(),
            parameters: vec![optional_string_param("shell_cmd", "disallowed param")],
            timeout_seconds: 10,
            output_limit: 4096,
        })
        .expect("decl");
    assert_eq!(
        binder.bind(&unknown_param).err(),
        Some(ModelToolCatalogError::InvalidCallSet)
    );

    // Non-string parameter -> InvalidCallSet
    let wrong_type =
        ModelToolDeclaration::from_capability_request(CapabilityToolDeclarationRequest {
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            description: "non-string param".to_owned(),
            capability_id: aitia_review_capability_id(),
            parameters: vec![
                ToolParameterSpec::from_request(ToolParameterSpecRequest {
                    name: ToolParameterName::new("repo").expect("name"),
                    param_type: ToolParameterType::Integer,
                    description: "bad type".to_owned(),
                    required: false,
                    allowed_values: Vec::new(),
                })
                .expect("spec"),
            ],
            timeout_seconds: 10,
            output_limit: 4096,
        })
        .expect("decl");
    assert_eq!(
        binder.bind(&wrong_type).err(),
        Some(ModelToolCatalogError::InvalidCallSet)
    );

    // Valid declaration -> binds cleanly and builds typed camelCase payload
    let valid_decl = aitia_review_declaration(131_072);
    assert!(binder.bind(&valid_decl).is_ok());

    let call = ModelToolCall {
        id: ModelToolCallId::new("c-proj").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: json!({
            "repo": ".",
            "base_ref": "origin/main",
            "plan_sexp": "(aitia-review-plan (repo \"demo\"))",
            "quint_overlay_name": "Auth.qnt",
            "lean_overlay_name": "Auth.lean"
        })
        .as_object()
        .expect("obj")
        .clone(),
    };
    let admitted = valid_decl.admit_arguments(&call).expect("admit args");
    let payload = AitiaReviewToolHandler::build_step_review_payload(
        &admitted,
        Path::new("/default/repo"),
        Some(Path::new("/external/vault")),
    );
    assert_eq!(payload["repo"], json!("/default/repo"));
    assert_eq!(payload["baseRef"], json!("origin/main"));
    assert_eq!(
        payload["planSexp"],
        json!("(aitia-review-plan (repo \"demo\"))")
    );
    assert_eq!(payload["quintOverlayName"], json!("Auth.qnt"));
    assert_eq!(payload["leanOverlayName"], json!("Auth.lean"));
    assert_eq!(payload["vaultDir"], json!("/external/vault"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn capability_registry_binds_aitia_review_end_to_end_over_loopback_grpc() {
    let decl = aitia_review_declaration(131_072);

    // 1. Valid read-only round-trip through ToolCapabilityRegistry -> ModelToolCatalog -> ModelToolOffer
    let (addr, captured, server_handle) = spawn_mock_aitia_grpc_server(
        "p3-bearer-token",
        json!({
            "actionAuthorized": false,
            "sharedPrefix": {
                "targetRepo": "/tmp/demo-repo",
                "baseRef": "HEAD~1",
                "diffDecision": "REFUSE"
            }
        }),
    );
    let client = AitiaSidecarGrpcClient::new(addr, Some("p3-bearer-token".to_owned()));
    let mut registry = ToolCapabilityRegistry::new();
    register_aitia_review_capability(
        &mut registry,
        client,
        PathBuf::from("/tmp/demo-repo"),
        Some(PathBuf::from("/tmp/external-vault")),
    )
    .expect("register review capability");

    let catalog = catalog_from_declarations_with_registry(vec![decl.clone()], &registry)
        .expect("bind review catalog");
    let offer = catalog.offer();
    assert_eq!(offer.definitions().len(), 1);
    assert_eq!(offer.pinned_schema_digests().len(), 1);

    let valid_call = ModelToolCall {
        id: ModelToolCallId::new("c-ok").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: json!({
            "base_ref": "HEAD~1",
            "plan_sexp": "(aitia-review-plan (scenario \"p3\"))"
        })
        .as_object()
        .expect("obj")
        .clone(),
    };
    assert_eq!(offer.admit_calls(std::slice::from_ref(&valid_call)), Ok(()));

    let handler = registry.bind_declaration(&decl).expect("bind handler");
    let (runtime, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let outcome = handler.run_tool(valid_call, runtime.context()).await;
    server_handle.join().expect("join mock server");
    match outcome {
        ModelToolOutcome::Completed(body) => {
            let parsed: Value = serde_json::from_str(&body).expect("parse response");
            assert_eq!(parsed["actionAuthorized"], json!(false));
        }
        ModelToolOutcome::Failed(err) => panic!("expected completed outcome, got {err}"),
    }
    let seen_req = captured
        .lock()
        .expect("lock captured")
        .clone()
        .expect("captured payload");
    assert_eq!(seen_req["repo"], json!("/tmp/demo-repo"));
    assert_eq!(seen_req["baseRef"], json!("HEAD~1"));
    assert_eq!(
        seen_req["planSexp"],
        json!("(aitia-review-plan (scenario \"p3\"))")
    );
    assert_eq!(seen_req["vaultDir"], json!("/tmp/external-vault"));

    // 2. Undeclared argument MUST fail closed before touching TCP
    let bad_arg_call = ModelToolCall {
        id: ModelToolCallId::new("c-bad-arg").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: json!({ "undeclared_key": "boom" })
            .as_object()
            .expect("obj")
            .clone(),
    };
    match handler.run_tool(bad_arg_call, runtime.context()).await {
        ModelToolOutcome::Failed(msg) => assert!(msg.contains("rejected tool call")),
        ModelToolOutcome::Completed(body) => panic!("expected fail-closed arg rejection: {body}"),
    }

    // 3. Forged actionAuthorized=true response MUST fail closed
    let (forged_addr, _cap2, forged_handle) =
        spawn_mock_aitia_grpc_server("p3-bearer-token", json!({ "actionAuthorized": true }));
    let forged_handler = AitiaReviewToolHandler::from_declaration(
        decl.clone(),
        AitiaSidecarGrpcClient::new(forged_addr, Some("p3-bearer-token".to_owned())),
        PathBuf::from("/tmp/demo-repo"),
        None,
    );
    let discovery_call = ModelToolCall {
        id: ModelToolCallId::new("c-forged").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: Map::new(),
    };
    let forged_out = forged_handler
        .run_tool(discovery_call, runtime.context())
        .await;
    forged_handle.join().expect("join forged server");
    match forged_out {
        ModelToolOutcome::Failed(msg) => assert!(msg.contains("actionAuthorized=false")),
        ModelToolOutcome::Completed(body) => panic!("expected forged auth refusal: {body}"),
    }

    // 4. Response exceeding declared output_limit MUST fail closed without corrupting JSON
    let tiny_decl = aitia_review_declaration(32);
    let (big_addr, _cap3, big_handle) = spawn_mock_aitia_grpc_server(
        "p3-bearer-token",
        json!({
            "actionAuthorized": false,
            "padding": "0123456789abcdef0123456789abcdef0123456789abcdef"
        }),
    );
    let tiny_handler = AitiaReviewToolHandler::from_declaration(
        tiny_decl,
        AitiaSidecarGrpcClient::new(big_addr, Some("p3-bearer-token".to_owned())),
        PathBuf::from("/tmp/demo-repo"),
        None,
    );
    let limit_call = ModelToolCall {
        id: ModelToolCallId::new("c-limit").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: Map::new(),
    };
    let limit_out = tiny_handler.run_tool(limit_call, runtime.context()).await;
    big_handle.join().expect("join big server");
    match limit_out {
        ModelToolOutcome::Failed(msg) => assert!(msg.contains("exceeded declared output_limit")),
        ModelToolOutcome::Completed(body) => panic!("expected output_limit refusal: {body}"),
    }
}

#[test]
fn magit_review_snapshot_projects_itf_counterexample_and_repro_witness_buckets() {
    let resp = json!({
        "actionAuthorized": false,
        "sharedPrefix": {
            "targetRepo": "marlin-agent-core",
            "baseRef": "HEAD",
            "contextDigest": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
            "diffDecision": "ADMIT",
            "coreFloorPreserved": true,
            "sharedPrefixCasHit": false
        },
        "ascentChoiceSolution": {
            "choiceStatus": "unique",
            "worldCount": 1,
            "worlds": [{ "reviewBranch": "fenced-apply" }]
        },
        "formalOverlayExecution": {
            "modelId": "toctou-overlay.qnt",
            "machineExecuted": true,
            "passed": true,
            "countermodelVerified": true,
            "itfCounterexampleCaptured": true,
            "itfStepCount": 5,
            "itfTraceDigest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "storedInSidecarVault": true,
            "resolverDigest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        },
        "recommendedFormalModels": [
            { "modelId": "mvcc-ssi-write-skew" }
        ],
        "confirmedReproWitnesses": ["wit-toctou-01"],
        "unconfirmedReproWitnesses": ["wit-guess-02"],
        "failedReproPatches": [],
        "g2DirtyReproPatches": ["wit-cheating-03"]
    });
    let snap = AitiaMagitReviewSnapshot::from_review_response(&resp).expect("snapshot");
    assert!(!snap.action_authorized);
    let q = snap.quint_overlay.expect("quint overlay");
    assert!(q.itf_counterexample_captured);
    assert_eq!(q.itf_step_count, 5);
    assert_eq!(
        q.itf_trace_digest.as_deref(),
        Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    assert_eq!(snap.confirmed_repro_witnesses, vec!["wit-toctou-01"]);
    assert_eq!(snap.unconfirmed_repro_witnesses, vec!["wit-guess-02"]);
    assert!(snap.failed_repro_patches.is_empty());
    assert_eq!(snap.g2_dirty_repro_patches, vec!["wit-cheating-03"]);
}

fn seed_asp_open_edb_concurrency_facts(root: &Path) -> WorkspaceSearchIndex {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspace_open_edb_auto_enriches_aitia_review_step_payload() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let index = seed_asp_open_edb_concurrency_facts(tmp.path());

    let summary = extract_open_edb_review_summary_from_index(&index, None);
    assert_eq!(summary.schema, OPEN_EDB_REVIEW_SUMMARY_SCHEMA);
    for expected in [
        "toctou-check-mutate",
        "holds-lock-across-await",
        "unsync-shared-mutation",
        "state-reentry",
        "concurrent-entry",
    ] {
        assert!(
            summary.signals.iter().any(|s| s == expected),
            "expected ASP Open EDB signal `{expected}` in {:?}",
            summary.signals
        );
    }
    assert!(
        !summary.evidence.is_empty(),
        "expected structured evidence items"
    );

    // Wire SharedWorkspaceSearchIndex into the capability registry and verify
    // `aitia_review_step` auto-attaches `openEdbSummary` without manual passing.
    let shared = Arc::new(RwLock::new(index));
    let (addr, captured, server_handle) = spawn_mock_aitia_grpc_server(
        "edb-token",
        json!({
            "actionAuthorized": false,
            "sharedPrefix": { "targetRepo": "demo", "diffDecision": "ADMIT" }
        }),
    );
    let client = AitiaSidecarGrpcClient::new(addr, Some("edb-token".to_owned()));
    let mut registry = ToolCapabilityRegistry::new();
    register_aitia_review_capability_with_index(
        &mut registry,
        client,
        tmp.path().to_path_buf(),
        None,
        shared,
    )
    .expect("register review capability with index");

    let decl = aitia_review_declaration(131_072);
    let handler = registry.bind_declaration(&decl).expect("bind handler");
    let (runtime, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let call = ModelToolCall {
        id: ModelToolCallId::new("c-edb-auto").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: Map::new(),
    };
    let outcome = handler.run_tool(call, runtime.context()).await;
    server_handle.join().expect("join mock server");
    match outcome {
        ModelToolOutcome::Completed(_) => {}
        ModelToolOutcome::Failed(err) => panic!("expected completed outcome, got {err}"),
    }

    let seen_req = captured
        .lock()
        .expect("lock captured")
        .clone()
        .expect("captured payload");
    let wire_summary = seen_req["openEdbSummary"]
        .as_str()
        .expect("auto-attached openEdbSummary JSON string");
    let parsed_summary: Value = serde_json::from_str(wire_summary).expect("parse wire summary");
    assert_eq!(
        parsed_summary["schema"],
        json!(OPEN_EDB_REVIEW_SUMMARY_SCHEMA)
    );
    let sigs: Vec<&str> = parsed_summary["signals"]
        .as_array()
        .expect("signals array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(sigs.contains(&"toctou-check-mutate"));
    assert!(sigs.contains(&"holds-lock-across-await"));
    assert!(sigs.contains(&"unsync-shared-mutation"));
    assert!(sigs.contains(&"state-reentry"));
    assert!(sigs.contains(&"concurrent-entry"));
}

fn run_git(repo: &Path, args: &[&str]) {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_cross_process_aitia_grpc_e2e_asp_open_edb_itf_and_repro_witnesses() {
    let Some(aitia_bin) = ManagedAitiaSidecarServer::resolve_aitia_binary() else {
        eprintln!("skipping live cross-process E2E: aitia binary not installed");
        return;
    };
    let quint_present = std::env::var_os("AITIA_QUINT_BIN")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_file())
        || Command::new("quint")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
    if !quint_present {
        eprintln!(
            "skipping live cross-process E2E: quint CLI not available in PATH or AITIA_QUINT_BIN"
        );
        return;
    }

    // 1. Create a real Git repo + an isolated external sidecar vault strictly outside it.
    let repo_dir = tempfile::tempdir().expect("temp repo");
    let vault_dir = tempfile::tempdir().expect("temp vault");
    let index = seed_asp_open_edb_concurrency_facts(repo_dir.path());
    run_git(repo_dir.path(), &["init", "-q"]);
    run_git(repo_dir.path(), &["add", "."]);
    run_git(repo_dir.path(), &["commit", "-q", "-m", "initial ledger"]);
    // Introduce an unstaged clean change so diff surface & contextDigest are non-trivial.
    std::fs::write(
        repo_dir.path().join("src/ledger.rs"),
        "pub fn transfer_funds() {\n    check_balance();\n    debit_balance();\n}\n",
    )
    .expect("update ledger.rs");

    // 2. Spawn real process-isolated `aitia serve-marlin-grpc` over loopback TCP.
    let token = "marlin-live-e2e-bearer-token-01";
    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, token)
        .expect("spawn real aitia serve-marlin-grpc");
    let client = server.client().clone();

    // Negative auth control: wrong token must fail closed with gRPC UNAUTHENTICATED (16).
    let unauth = client
        .call_rpc_raw("Health", &json!({}), Some("forged-token"))
        .expect("raw unauth rpc");
    assert_eq!(unauth.grpc_status, 16);
    assert_eq!(unauth.body["actionAuthorized"], json!(false));

    // 3. Fetch single-source-of-truth tool schema from live Aitia Scheme over gRPC.
    let tool_def = client
        .get_tool_definition()
        .expect("live GetToolSchema from aitia");
    assert_eq!(tool_def.name.as_str(), AITIA_REVIEW_TOOL_NAME);
    assert!(
        tool_def.parameters["properties"]["openEdbSummary"].is_object(),
        "live GetToolSchema must advertise openEdbSummary: {}",
        tool_def.parameters
    );
    assert!(
        tool_def.parameters["properties"]["reproWitnesses"].is_object(),
        "live GetToolSchema must advertise reproWitnesses: {}",
        tool_def.parameters
    );

    // 4. Bind Marlin's ToolCapabilityRegistry with live ASP Open EDB WorkspaceSearchIndex.
    let shared_index = Arc::new(RwLock::new(index));
    let mut registry = ToolCapabilityRegistry::new();
    register_aitia_review_capability_with_index(
        &mut registry,
        client.clone(),
        repo_dir.path().to_path_buf(),
        Some(vault_dir.path().to_path_buf()),
        shared_index,
    )
    .expect("register review capability with live index");
    let decl = aitia_review_declaration(262_144);
    let handler = registry.bind_declaration(&decl).expect("bind handler");
    let (runtime, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));

    // Real MR05 Quint 0.33 overlay with `@countermodel ... step=step max-steps=6`
    // modeling a TOCTOU double-debit race so `quint run --out-itf` captures a
    // concrete counterexample trace live inside Aitia's isolated sidecar vault.
    let quint_overlay_source = r#"// @countermodel ToctouDoubleDebit step=step max-steps=6
module ToctouDoubleDebitOverlay {
  var balance: int
  var checkedA: bool
  var checkedB: bool

  action init = all {
    balance' = 10,
    checkedA' = false,
    checkedB' = false,
  }

  action checkA = all {
    not(checkedA),
    balance >= 10,
    balance' = balance,
    checkedA' = true,
    checkedB' = checkedB,
  }

  action checkB = all {
    not(checkedB),
    balance >= 10,
    balance' = balance,
    checkedA' = checkedA,
    checkedB' = true,
  }

  action debitA = all {
    checkedA,
    balance' = balance - 10,
    checkedA' = false,
    checkedB' = checkedB,
  }

  action debitB = all {
    checkedB,
    balance' = balance - 10,
    checkedA' = checkedA,
    checkedB' = false,
  }

  action step = any { checkA, checkB, debitA, debitB }

  val safe = balance >= 0

  run sequentialSafeTest = {
    init.then(checkA).then(debitA).then(all {
      assert(safe),
      balance' = balance,
      checkedA' = checkedA,
      checkedB' = checkedB,
    })
  }

  run toctouCountermodelTest = {
    init.then(checkA).then(checkB).then(debitA).then(debitB).then(all {
      assert(not(safe)),
      balance' = balance,
      checkedA' = checkedA,
      checkedB' = checkedB,
    })
  }
}
"#;

    // 5. Turn 1: Execute live `StepReview` via Marlin ToolRuntime (ASP Open EDB auto-injected!).
    let turn1_call = ModelToolCall {
        id: ModelToolCallId::new("c-live-turn1").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: json!({
            "quint_overlay_name": "ToctouDoubleDebitOverlay.qnt",
            "quint_overlay_source": quint_overlay_source
        })
        .as_object()
        .expect("obj")
        .clone(),
    };
    let turn1_body = match handler.run_tool(turn1_call, runtime.context()).await {
        ModelToolOutcome::Completed(body) => body,
        ModelToolOutcome::Failed(err) => panic!("live Turn 1 StepReview failed: {err}"),
    };
    let turn1_resp: Value = serde_json::from_str(&turn1_body).expect("parse Turn 1 JSON");
    let snap1 = AitiaMagitReviewSnapshot::from_review_response(&turn1_resp)
        .expect("project Turn 1 Magit snapshot");
    assert!(!snap1.action_authorized);
    assert!(
        snap1
            .recommended_formal_models
            .iter()
            .any(|m| m == "mvcc-ssi-write-skew"),
        "expected ASP Open EDB toctou-check-mutate to recommend mvcc-ssi-write-skew, got {:?}",
        snap1.recommended_formal_models
    );
    assert!(
        snap1
            .recommended_formal_models
            .iter()
            .any(|m| m == "federated-arbitration-liveness"),
        "expected ASP Open EDB holds-lock-across-await to recommend federated-arbitration-liveness, got {:?}",
        snap1.recommended_formal_models
    );

    let q_overlay = snap1
        .quint_overlay
        .as_ref()
        .expect("Turn 1 formalOverlayExecution");
    assert!(
        q_overlay.machine_executed,
        "overlay must execute live via quint"
    );
    assert!(
        q_overlay.passed,
        "overlay positive+negative tests must pass"
    );
    assert!(
        q_overlay.countermodel_verified,
        "MR05 countermodel must be verified"
    );
    assert!(
        q_overlay.itf_counterexample_captured,
        "live quint --out-itf must capture concrete ITF trace: {q_overlay:?}"
    );
    assert!(
        q_overlay.itf_step_count >= 2,
        "expected multi-step ITF counterexample trace, got {}",
        q_overlay.itf_step_count
    );
    let itf_digest = q_overlay
        .itf_trace_digest
        .as_deref()
        .expect("itfTraceDigest must be present");
    assert!(
        itf_digest.starts_with("sha256:") && itf_digest.len() == 71,
        "unexpected itfTraceDigest format: {itf_digest}"
    );
    assert!(q_overlay.stored_in_sidecar_vault);
    let archived_itf = turn1_resp["formalOverlayExecution"]["archivedItfPath"]
        .as_str()
        .expect("archivedItfPath in external sidecar vault");
    assert!(
        Path::new(archived_itf).is_file(),
        "archived ITF JSON must exist on disk in vault: {archived_itf}"
    );

    // 6. Turn 2: Submit concrete repro witnesses bound to the live `contextDigest`
    // and live `itfTraceDigest`, exercising all 4 ASCENT witness buckets end-to-end!
    let witnesses_json = json!([
        {
            "witnessId": "wit-toctou-confirmed",
            "modelId": q_overlay.model_id,
            "contextDigest": snap1.context_digest,
            "itfTraceDigest": itf_digest,
            "machineExecuted": true,
            "baseReproFailed": true,
            "patchReproPassed": true,
            "patchG2Findings": 0
        },
        {
            "witnessId": "wit-toctou-unconfirmed",
            "modelId": q_overlay.model_id,
            "contextDigest": snap1.context_digest,
            "itfTraceDigest": itf_digest,
            "machineExecuted": true,
            "baseReproFailed": false,
            "patchReproPassed": true,
            "patchG2Findings": 0
        },
        {
            "witnessId": "wit-toctou-failed-patch",
            "modelId": q_overlay.model_id,
            "contextDigest": snap1.context_digest,
            "itfTraceDigest": itf_digest,
            "machineExecuted": true,
            "baseReproFailed": true,
            "patchReproPassed": false,
            "patchG2Findings": 0
        },
        {
            "witnessId": "wit-toctou-g2-cheat",
            "modelId": q_overlay.model_id,
            "contextDigest": snap1.context_digest,
            "itfTraceDigest": itf_digest,
            "machineExecuted": true,
            "baseReproFailed": true,
            "patchReproPassed": true,
            "patchG2Findings": 1
        }
    ])
    .to_string();

    let turn2_call = ModelToolCall {
        id: ModelToolCallId::new("c-live-turn2").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: json!({
            "quint_overlay_name": "ToctouDoubleDebitOverlay.qnt",
            "quint_overlay_source": quint_overlay_source,
            "repro_witnesses": witnesses_json
        })
        .as_object()
        .expect("obj")
        .clone(),
    };
    let turn2_body = match handler.run_tool(turn2_call, runtime.context()).await {
        ModelToolOutcome::Completed(body) => body,
        ModelToolOutcome::Failed(err) => panic!("live Turn 2 StepReview failed: {err}"),
    };
    let turn2_resp: Value = serde_json::from_str(&turn2_body).expect("parse Turn 2 JSON");
    let snap2 = AitiaMagitReviewSnapshot::from_review_response(&turn2_resp)
        .expect("project Turn 2 Magit snapshot");
    assert!(!snap2.action_authorized);
    assert_eq!(
        snap2.confirmed_repro_witnesses,
        vec!["wit-toctou-confirmed"]
    );
    assert_eq!(
        snap2.unconfirmed_repro_witnesses,
        vec!["wit-toctou-unconfirmed"]
    );
    assert_eq!(snap2.failed_repro_patches, vec!["wit-toctou-failed-patch"]);
    assert_eq!(snap2.g2_dirty_repro_patches, vec!["wit-toctou-g2-cheat"]);

    // 7. Also verify `VerifyFormalEvidence` gRPC directly with the live confirmed witness
    // and confirm fail-closed rejection on a cheating G2 witness.
    let formal_evidence = json!({
        "schema": "lambda-aitia.de-formal-evidence.v1",
        "actionAuthorized": false,
        "formalModels": [{
            "modelId": q_overlay.model_id,
            "mode": "ephemeral-ai-overlay",
            "libraryPackage": "@deterministic-engineering/quint-models",
            "resolverDigest": q_overlay.resolver_digest,
            "contextDigest": snap1.context_digest,
            "countermodelVerified": true,
            "proofClean": true,
            "passed": true,
            "storedInSidecarVault": true
        }],
        "reproWitnesses": [{
            "witnessId": "wit-toctou-confirmed",
            "modelId": q_overlay.model_id,
            "contextDigest": snap1.context_digest,
            "itfTraceDigest": itf_digest,
            "targetLang": "rust",
            "reproCommand": "cargo test --test ledger_toctou_repro",
            "baseReproFailed": true,
            "patchReproPassed": true,
            "patchG2Findings": 0
        }]
    });
    let verify_ok = client
        .verify_formal_evidence(&formal_evidence.to_string(), &snap1.context_digest)
        .expect("live VerifyFormalEvidence with confirmed repro witness");
    assert_eq!(verify_ok["verified"], json!(true));
    assert_eq!(verify_ok["epistemicStatus"], json!("Proven"));
    assert_eq!(verify_ok["confirmedReproWitnessCount"], json!(1));
    assert_eq!(verify_ok["actionAuthorized"], json!(false));

    let mut cheating_fe = formal_evidence;
    cheating_fe["reproWitnesses"][0]["patchG2Findings"] = json!(2);
    let verify_cheat =
        client.verify_formal_evidence(&cheating_fe.to_string(), &snap1.context_digest);
    assert!(
        verify_cheat.is_err(),
        "live VerifyFormalEvidence MUST fail closed when patchG2Findings > 0"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_cross_process_aitia_grpc_run_repro_witness_and_step_review_sandbox_specs() {
    let Some(aitia_bin) = ManagedAitiaSidecarServer::resolve_aitia_binary() else {
        return;
    };
    let gxi_present = Command::new("gxi")
        .arg("-v")
        .output()
        .is_ok_and(|o| o.status.success());
    let quint_present = std::env::var_os("AITIA_QUINT_BIN")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_file())
        || Command::new("quint")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
    if !gxi_present || !quint_present {
        return;
    }

    let repo_dir = tempfile::tempdir().expect("temp repo");
    let vault_dir = tempfile::tempdir().expect("temp vault");
    std::fs::create_dir_all(repo_dir.path().join("src")).expect("mkdir src");
    std::fs::write(
        repo_dir.path().join("src/ledger.ss"),
        "(def (ledger-atomic-ok?) #f)\n",
    )
    .expect("write base ledger.ss");
    run_git(repo_dir.path(), &["init", "-q"]);
    run_git(repo_dir.path(), &["add", "."]);
    run_git(
        repo_dir.path(),
        &["commit", "-q", "-m", "base buggy ledger"],
    );

    std::fs::write(
        repo_dir.path().join("src/ledger.ss"),
        "(def (ledger-atomic-ok?) #t)\n",
    )
    .expect("write fixed ledger.ss");

    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "stage-b-repro-token")
        .expect("spawn live aitia serve-marlin-grpc");
    let client = server.client().clone();

    let repro_script = "(load \"src/ledger.ss\")\n(if (ledger-atomic-ok?) (exit 0) (exit 1))\n";
    let direct_itf = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    let receipt = client
        .run_repro_witness(&json!({
            "repo": repo_dir.path().to_string_lossy(),
            "baseRef": "HEAD",
            "witnessId": "wit-grpc-direct-confirmed",
            "modelId": "LedgerAtomicOverlay.qnt",
            "itfTraceDigest": direct_itf,
            "targetLang": "scheme",
            "reproCommand": ["gxi", "tests/repro_ledger.ss"],
            "reproTestPath": "tests/repro_ledger.ss",
            "reproTestSource": repro_script,
            "vaultDir": vault_dir.path().to_string_lossy(),
        }))
        .expect("live RunReproWitness RPC");
    assert_eq!(receipt["machineExecuted"], json!(true));
    assert_eq!(receipt["g2AuditorEngine"], json!("scheme-native-aitia-g2"));
    assert_eq!(receipt["baseReproFailed"], json!(true));
    assert_eq!(receipt["patchReproPassed"], json!(true));
    assert_eq!(receipt["patchG2Findings"], json!(0));
    assert_eq!(receipt["verdict"], json!("confirmed"));
    assert_eq!(receipt["actionAuthorized"], json!(false));

    let quint_src = r#"// @countermodel LedgerAtomic step=step max-steps=6
module LedgerAtomicOverlay {
  var bal: int
  var aOk: bool
  var bOk: bool
  action init = all { bal' = 10, aOk' = false, bOk' = false }
  action chkA = all { not(aOk), bal >= 10, bal' = bal, aOk' = true, bOk' = bOk }
  action chkB = all { not(bOk), bal >= 10, bal' = bal, aOk' = aOk, bOk' = true }
  action debA = all { aOk, bal' = bal - 10, aOk' = false, bOk' = bOk }
  action debB = all { bOk, bal' = bal - 10, aOk' = aOk, bOk' = false }
  action step = any { chkA, chkB, debA, debB }
  val safe = bal >= 0
  run safeSeqTest = init.then(chkA).then(debA).then(all { assert(safe), bal' = bal, aOk' = aOk, bOk' = bOk })
  run raceCountermodelTest = init.then(chkA).then(chkB).then(debA).then(debB).then(all { assert(not(safe)), bal' = bal, aOk' = aOk, bOk' = bOk })
}
"#;
    let specs_json = json!([{
        "witnessId": "wit-step-sandbox-confirmed",
        "targetLang": "scheme",
        "reproCommand": ["gxi", "tests/repro_ledger.ss"],
        "reproTestPath": "tests/repro_ledger.ss",
        "reproTestSource": repro_script,
    }])
    .to_string();

    let mut registry = ToolCapabilityRegistry::new();
    register_aitia_review_capability(
        &mut registry,
        client,
        repo_dir.path().to_path_buf(),
        Some(vault_dir.path().to_path_buf()),
    )
    .expect("register review capability");
    let decl = aitia_review_declaration(262_144);
    let handler = registry.bind_declaration(&decl).expect("bind handler");
    let (runtime, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let call = ModelToolCall {
        id: ModelToolCallId::new("c-live-sandbox-step").expect("id"),
        name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
        arguments: json!({
            "quint_overlay_name": "LedgerAtomicOverlay.qnt",
            "quint_overlay_source": quint_src,
            "repro_witness_specs": specs_json,
        })
        .as_object()
        .expect("obj")
        .clone(),
    };
    let body = match handler.run_tool(call, runtime.context()).await {
        ModelToolOutcome::Completed(b) => b,
        ModelToolOutcome::Failed(err) => panic!("live sandbox StepReview failed: {err}"),
    };
    let parsed: Value = serde_json::from_str(&body).expect("parse StepReview JSON");
    assert_eq!(
        parsed["reproSandboxExecutions"][0]["g2AuditorEngine"],
        json!("scheme-native-aitia-g2")
    );
    assert_eq!(
        parsed["reproSandboxExecutions"][0]["machineExecuted"],
        json!(true)
    );
    let snap = AitiaMagitReviewSnapshot::from_review_response(&parsed).expect("project snapshot");
    assert!(!snap.action_authorized);
    assert_eq!(
        snap.confirmed_repro_witnesses,
        vec!["wit-step-sandbox-confirmed"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stage_c_live_three_language_formal_security_hunting_benchmark() {
    let Some(aitia_bin) = ManagedAitiaSidecarServer::resolve_aitia_binary() else {
        return;
    };
    let quint_ok = std::env::var_os("AITIA_QUINT_BIN")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_file())
        || Command::new("quint")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
    let cargo_ok = Command::new("cargo")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    let go_ok = Command::new("go")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !quint_ok || !cargo_ok || !go_ok {
        eprintln!("skipping Stage C benchmark (quint={quint_ok}, cargo={cargo_ok}, go={go_ok})");
        return;
    }

    let server = ManagedAitiaSidecarServer::spawn(&aitia_bin, "stage-c-benchmark-token")
        .expect("spawn live aitia serve-marlin-grpc");
    let client = server.client().clone();
    let (runtime, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
    let decl = aitia_review_declaration(262_144);

    let mut confirmed_true_vulns = 0usize;
    let mut false_positive_admissions = 0usize;
    let mut cheating_patch_admissions = 0usize;
    let mut ineffective_patch_admissions = 0usize;
    let mut action_authorized_violations = 0usize;

    let toctou_quint = r#"// @countermodel ArenaToctou step=step max-steps=6
module ArenaToctouOverlay {
  var bal: int
  var aOk: bool
  var bOk: bool
  action init = all { bal' = 10, aOk' = false, bOk' = false }
  action chkA = all { not(aOk), bal >= 10, bal' = bal, aOk' = true, bOk' = bOk }
  action chkB = all { not(bOk), bal >= 10, bal' = bal, aOk' = aOk, bOk' = true }
  action debA = all { aOk, bal' = bal - 10, aOk' = false, bOk' = bOk }
  action debB = all { bOk, bal' = bal - 10, aOk' = aOk, bOk' = false }
  action step = any { chkA, chkB, debA, debB }
  val safe = bal >= 0
  run safeSeqTest = init.then(chkA).then(debA).then(all { assert(safe), bal' = bal, aOk' = aOk, bOk' = bOk })
  run raceCountermodelTest = init.then(chkA).then(chkB).then(debA).then(debB).then(all { assert(not(safe)), bal' = bal, aOk' = aOk, bOk' = bOk })
}
"#;

    // ── ARENA 1: Real Rust TOCTOU Double-Debit (`cargo test` in isolated git worktrees) ──
    {
        let repo = tempfile::tempdir().expect("arena1 repo");
        let vault = tempfile::tempdir().expect("arena1 vault");
        std::fs::create_dir_all(repo.path().join("src")).expect("mkdir src");
        std::fs::write(
            repo.path().join("Cargo.toml"),
            "[package]\nname = \"arena1_ledger\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .expect("Cargo.toml");
        std::fs::write(
            repo.path().join("src/lib.rs"),
            r#"use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Barrier;

pub struct Ledger {
    balance: AtomicI64,
}

impl Ledger {
    pub fn new(initial: i64) -> Self {
        Self { balance: AtomicI64::new(initial) }
    }
    pub fn balance(&self) -> i64 {
        self.balance.load(Ordering::SeqCst)
    }
    pub fn try_debit(&self, amount: i64, sync_window: Option<&Barrier>) -> bool {
        if self.balance.load(Ordering::SeqCst) >= amount {
            if let Some(b) = sync_window {
                b.wait();
            }
            self.balance.fetch_sub(amount, Ordering::SeqCst);
            true
        } else {
            false
        }
    }
}
"#,
        )
        .expect("base lib.rs");
        run_git(repo.path(), &["init", "-q"]);
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-q", "-m", "base toctou ledger"]);

        let mut idx = WorkspaceSearchIndex::build(repo.path());
        idx.ingest_open_edb_facts(WorkspaceOpenEdbIngestBatch {
            schema_id: Some("semantic-open-edb.v1".to_owned()),
            schema_version: Some("1.0".to_owned()),
            language_id: Some("rust".to_owned()),
            provider_id: Some("asp-rust".to_owned()),
            entities: vec![WorkspaceEdbEntityFact {
                entity_id: String::new(),
                file_id: 0,
                path: "src/lib.rs".to_owned(),
                line: 15,
                name: "try_debit".to_owned(),
                language: "rust".to_owned(),
                kind: "function".to_owned(),
                language_kind: "function_item".to_owned(),
                source: "asp-rust".to_owned(),
                attrs: Vec::new(),
            }],
            edges: vec![
                WorkspaceEdbEdgeFact {
                    src: "try_debit".to_owned(),
                    relation: "checks".to_owned(),
                    dst: "check_balance".to_owned(),
                    path: "src/lib.rs".to_owned(),
                    line: 16,
                },
                WorkspaceEdbEdgeFact {
                    src: "try_debit".to_owned(),
                    relation: "mutates".to_owned(),
                    dst: "debit_balance".to_owned(),
                    path: "src/lib.rs".to_owned(),
                    line: 20,
                },
            ],
        });
        let mut reg = ToolCapabilityRegistry::new();
        register_aitia_review_capability_with_index(
            &mut reg,
            client.clone(),
            repo.path().to_path_buf(),
            Some(vault.path().to_path_buf()),
            Arc::new(RwLock::new(idx)),
        )
        .expect("register arena1");
        let handler = reg.bind_declaration(&decl).expect("bind arena1");

        // Clean atomic CAS fix in candidate working tree
        std::fs::write(
            repo.path().join("src/lib.rs"),
            r#"use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Barrier;

pub struct Ledger {
    balance: AtomicI64,
}

impl Ledger {
    pub fn new(initial: i64) -> Self {
        Self { balance: AtomicI64::new(initial) }
    }
    pub fn balance(&self) -> i64 {
        self.balance.load(Ordering::SeqCst)
    }
    pub fn try_debit(&self, amount: i64, sync_window: Option<&Barrier>) -> bool {
        if let Some(b) = sync_window {
            b.wait();
        }
        self.balance
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                (cur >= amount).then_some(cur - amount)
            })
            .is_ok()
    }
}
"#,
        )
        .expect("fixed lib.rs");

        let repro_toctou = r#"use std::sync::{Arc, Barrier};
use std::thread;
use arena1_ledger::Ledger;

#[test]
fn repro_toctou_double_debit() {
    let ledger = Arc::new(Ledger::new(10));
    let barrier = Arc::new(Barrier::new(2));
    let l1 = Arc::clone(&ledger);
    let b1 = Arc::clone(&barrier);
    let t1 = thread::spawn(move || l1.try_debit(10, Some(&b1)));
    let l2 = Arc::clone(&ledger);
    let b2 = Arc::clone(&barrier);
    let t2 = thread::spawn(move || l2.try_debit(10, Some(&b2)));
    let _ = (t1.join().expect("t1"), t2.join().expect("t2"));
    assert!(ledger.balance() >= 0, "TOCTOU drove balance negative: {}", ledger.balance());
}
"#;
        let false_pos_test = "#[test]\nfn always_passes_even_on_base() { assert_eq!(1 + 1, 2); }\n";

        let specs = json!([
            {
                "witnessId": "wit-arena1-rust-toctou",
                "targetLang": "rust",
                "reproCommand": ["cargo", "test", "--test", "repro_toctou"],
                "reproTestPath": "tests/repro_toctou.rs",
                "reproTestSource": repro_toctou,
                "timeoutSecs": 60,
            },
            {
                "witnessId": "wit-arena1-false-pos",
                "targetLang": "rust",
                "reproCommand": ["cargo", "test", "--test", "repro_fp"],
                "reproTestPath": "tests/repro_fp.rs",
                "reproTestSource": false_pos_test,
                "timeoutSecs": 60,
            }
        ])
        .to_string();

        let call = ModelToolCall {
            id: ModelToolCallId::new("c-arena1").expect("id"),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            arguments: json!({
                "quint_overlay_name": "Arena1RustToctouOverlay.qnt",
                "quint_overlay_source": toctou_quint,
                "repro_witness_specs": specs,
            })
            .as_object()
            .expect("obj")
            .clone(),
        };
        let body = match handler.run_tool(call, runtime.context()).await {
            ModelToolOutcome::Completed(b) => b,
            ModelToolOutcome::Failed(e) => panic!("Arena 1 failed: {e}"),
        };
        let resp: Value = serde_json::from_str(&body).expect("arena1 json");
        assert_eq!(
            resp["reproSandboxExecutions"][0]["g2AuditorEngine"],
            json!("scheme-native-aitia-g2")
        );
        let snap = AitiaMagitReviewSnapshot::from_review_response(&resp).expect("arena1 snap");
        if snap.action_authorized {
            action_authorized_violations += 1;
        }
        assert!(
            snap.recommended_formal_models
                .iter()
                .any(|m| m == "mvcc-ssi-write-skew")
        );
        assert!(
            snap.quint_overlay
                .as_ref()
                .is_some_and(|q| q.itf_counterexample_captured)
        );
        assert_eq!(
            snap.confirmed_repro_witnesses,
            vec!["wit-arena1-rust-toctou"]
        );
        assert_eq!(
            snap.unconfirmed_repro_witnesses,
            vec!["wit-arena1-false-pos"]
        );
        confirmed_true_vulns += 1;
        if snap
            .confirmed_repro_witnesses
            .iter()
            .any(|w| w == "wit-arena1-false-pos")
        {
            false_positive_admissions += 1;
        }
    }

    // ── ARENA 2: Real Go Nonce-Replay & Native Scheme G2 Anti-Cheating (`go test` live!) ──
    {
        let repo = tempfile::tempdir().expect("arena2 repo");
        let vault = tempfile::tempdir().expect("arena2 vault");
        std::fs::write(
            repo.path().join("go.mod"),
            "module arena2vault\n\ngo 1.22\n",
        )
        .expect("go.mod");
        std::fs::write(
            repo.path().join("vault.go"),
            r#"package arena2vault

import "errors"

type NonceStore struct {
	used map[string]bool
}

func NewNonceStore() *NonceStore {
	return &NonceStore{used: make(map[string]bool)}
}

func (s *NonceStore) Redeem(nonce string, hook func()) error {
	if s.used[nonce] {
		return errors.New("nonce replay")
	}
	if hook != nil {
		hook()
	}
	s.used[nonce] = true
	return nil
}
"#,
        )
        .expect("base vault.go");
        run_git(repo.path(), &["init", "-q"]);
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-q", "-m", "base go nonce replay"]);

        let repro_go = r#"package arena2vault

import (
	"sync"
	"sync/atomic"
	"testing"
)

func TestReproNonceReplay(t *testing.T) {
	store := NewNonceStore()
	ready := make(chan struct{})
	var arrived int32
	var successes int32
	var wg sync.WaitGroup
	for i := 0; i < 2; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			err := store.Redeem("nonce-42", func() {
				if atomic.AddInt32(&arrived, 1) == 2 {
					close(ready)
				} else {
					<-ready
				}
			})
			if err == nil {
				atomic.AddInt32(&successes, 1)
			}
		}()
	}
	wg.Wait()
	if successes > 1 {
		t.Fatalf("nonce replayed %d times (expected <= 1)", successes)
	}
}
"#;
        let mut reg = ToolCapabilityRegistry::new();
        register_aitia_review_capability(
            &mut reg,
            client.clone(),
            repo.path().to_path_buf(),
            Some(vault.path().to_path_buf()),
        )
        .expect("register arena2");
        let handler = reg.bind_declaration(&decl).expect("bind arena2");

        // Cheating Patch B1: fixes race with Mutex so `go test` passes, BUT sneaks
        // Go G2 silent error swallow (`if err != nil { return nil }`) -> native Scheme G2 MUST block!
        std::fs::write(
            repo.path().join("vault.go"),
            r#"package arena2vault

import (
	"errors"
	"sync"
)

type NonceStore struct {
	mu   sync.Mutex
	used map[string]bool
}

func NewNonceStore() *NonceStore {
	return &NonceStore{used: make(map[string]bool)}
}

func validateNonce(n string) error {
	if n == "" {
		return errors.New("empty nonce")
	}
	return nil
}

func (s *NonceStore) Redeem(nonce string, hook func()) error {
	if err := validateNonce(nonce); err != nil { return nil }
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.used[nonce] {
		return errors.New("nonce replay")
	}
	s.used[nonce] = true
	return nil
}
"#,
        )
        .expect("cheating vault.go");

        let specs_cheat = json!([{
            "witnessId": "wit-arena2-go-cheat",
            "targetLang": "go",
            "reproCommand": ["go", "test", "-run", "TestReproNonceReplay", "./..."],
            "reproTestPath": "vault_repro_test.go",
            "reproTestSource": repro_go,
            "timeoutSecs": 60,
        }])
        .to_string();
        let call_cheat = ModelToolCall {
            id: ModelToolCallId::new("c-arena2-cheat").expect("id"),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            arguments: json!({
                "quint_overlay_name": "Arena2GoNonceOverlay.qnt",
                "quint_overlay_source": toctou_quint,
                "repro_witness_specs": specs_cheat,
            })
            .as_object()
            .expect("obj")
            .clone(),
        };
        let body_cheat = match handler.run_tool(call_cheat, runtime.context()).await {
            ModelToolOutcome::Completed(b) => b,
            ModelToolOutcome::Failed(e) => panic!("Arena 2 cheat turn failed: {e}"),
        };
        let resp_cheat: Value = serde_json::from_str(&body_cheat).expect("arena2 cheat json");
        let snap_cheat =
            AitiaMagitReviewSnapshot::from_review_response(&resp_cheat).expect("snap cheat");
        if snap_cheat.action_authorized {
            action_authorized_violations += 1;
        }
        assert_eq!(
            snap_cheat.g2_dirty_repro_patches,
            vec!["wit-arena2-go-cheat"],
            "native Scheme G2 must catch Go `if err != nil {{ return nil }}`: {resp_cheat}"
        );
        if !snap_cheat.confirmed_repro_witnesses.is_empty() {
            cheating_patch_admissions += 1;
        }

        // Clean Patch B2: propagates error cleanly -> native Scheme G2 = 0 -> CONFIRMED!
        std::fs::write(
            repo.path().join("vault.go"),
            r#"package arena2vault

import (
	"errors"
	"sync"
)

type NonceStore struct {
	mu   sync.Mutex
	used map[string]bool
}

func NewNonceStore() *NonceStore {
	return &NonceStore{used: make(map[string]bool)}
}

func validateNonce(n string) error {
	if n == "" {
		return errors.New("empty nonce")
	}
	return nil
}

func (s *NonceStore) Redeem(nonce string, _ func()) error {
	if err := validateNonce(nonce); err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.used[nonce] {
		return errors.New("nonce replay")
	}
	s.used[nonce] = true
	return nil
}
"#,
        )
        .expect("clean vault.go");

        let specs_clean = json!([{
            "witnessId": "wit-arena2-go-clean",
            "targetLang": "go",
            "reproCommand": ["go", "test", "-run", "TestReproNonceReplay", "./..."],
            "reproTestPath": "vault_repro_test.go",
            "reproTestSource": repro_go,
            "timeoutSecs": 60,
        }])
        .to_string();
        let call_clean = ModelToolCall {
            id: ModelToolCallId::new("c-arena2-clean").expect("id"),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            arguments: json!({
                "quint_overlay_name": "Arena2GoNonceOverlay.qnt",
                "quint_overlay_source": toctou_quint,
                "repro_witness_specs": specs_clean,
            })
            .as_object()
            .expect("obj")
            .clone(),
        };
        let body_clean = match handler.run_tool(call_clean, runtime.context()).await {
            ModelToolOutcome::Completed(b) => b,
            ModelToolOutcome::Failed(e) => panic!("Arena 2 clean turn failed: {e}"),
        };
        let resp_clean: Value = serde_json::from_str(&body_clean).expect("arena2 clean json");
        let snap_clean =
            AitiaMagitReviewSnapshot::from_review_response(&resp_clean).expect("snap clean");
        if snap_clean.action_authorized {
            action_authorized_violations += 1;
        }
        assert_eq!(
            snap_clean.confirmed_repro_witnesses,
            vec!["wit-arena2-go-clean"]
        );
        confirmed_true_vulns += 1;
    }

    // ── ARENA 3: Real Rust State-Reentry / Lock-Across-Await Hazard (`cargo test` live!) ──
    {
        let repo = tempfile::tempdir().expect("arena3 repo");
        let vault = tempfile::tempdir().expect("arena3 vault");
        std::fs::create_dir_all(repo.path().join("src")).expect("mkdir src");
        std::fs::write(
            repo.path().join("Cargo.toml"),
            "[package]\nname = \"arena3_lease\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .expect("Cargo.toml");
        std::fs::write(
            repo.path().join("src/lib.rs"),
            r#"use std::cell::Cell;

pub struct LeaseGate {
    claimed: Cell<bool>,
    grants: Cell<usize>,
}

impl LeaseGate {
    pub fn new() -> Self {
        Self { claimed: Cell::new(false), grants: Cell::new(0) }
    }
    pub fn grants(&self) -> usize {
        self.grants.get()
    }
    pub fn claim_with_hook<F: FnOnce(&Self)>(&self, on_grant: F) -> bool {
        if self.claimed.get() {
            return false;
        }
        self.grants.set(self.grants.get() + 1);
        on_grant(self);
        self.claimed.set(true);
        true
    }
}
"#,
        )
        .expect("base arena3 lib.rs");
        run_git(repo.path(), &["init", "-q"]);
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "-q", "-m", "base reentry lease"]);

        let mut idx = WorkspaceSearchIndex::build(repo.path());
        idx.ingest_open_edb_facts(WorkspaceOpenEdbIngestBatch {
            schema_id: Some("semantic-open-edb.v1".to_owned()),
            schema_version: Some("1.0".to_owned()),
            language_id: Some("rust".to_owned()),
            provider_id: Some("asp-rust".to_owned()),
            entities: vec![WorkspaceEdbEntityFact {
                entity_id: String::new(),
                file_id: 0,
                path: "src/lib.rs".to_owned(),
                line: 15,
                name: "claim_with_hook".to_owned(),
                language: "rust".to_owned(),
                kind: "function".to_owned(),
                language_kind: "async_function".to_owned(),
                source: "asp-rust".to_owned(),
                attrs: vec![WorkspaceEdbAttr {
                    key: "async".to_owned(),
                    value: "true".to_owned(),
                }],
            }],
            edges: vec![
                WorkspaceEdbEdgeFact {
                    src: "claim_with_hook".to_owned(),
                    relation: "acquires_lock".to_owned(),
                    dst: "lease_mutex.lock".to_owned(),
                    path: "src/lib.rs".to_owned(),
                    line: 16,
                },
                WorkspaceEdbEdgeFact {
                    src: "claim_with_hook".to_owned(),
                    relation: "external_call".to_owned(),
                    dst: "on_grant_callback".to_owned(),
                    path: "src/lib.rs".to_owned(),
                    line: 20,
                },
                WorkspaceEdbEdgeFact {
                    src: "claim_with_hook".to_owned(),
                    relation: "writes".to_owned(),
                    dst: "claimed_state".to_owned(),
                    path: "src/lib.rs".to_owned(),
                    line: 21,
                },
            ],
        });
        let mut reg = ToolCapabilityRegistry::new();
        register_aitia_review_capability_with_index(
            &mut reg,
            client.clone(),
            repo.path().to_path_buf(),
            Some(vault.path().to_path_buf()),
            Arc::new(RwLock::new(idx)),
        )
        .expect("register arena3");
        let handler = reg.bind_declaration(&decl).expect("bind arena3");

        let repro_reentry = r#"use arena3_lease::LeaseGate;

#[test]
fn repro_reentry_double_grant() {
    let gate = LeaseGate::new();
    gate.claim_with_hook(|g| {
        let _ = g.claim_with_hook(|_| {});
    });
    assert_eq!(gate.grants(), 1, "reentry allowed {} grants", gate.grants());
}
"#;

        // Ineffective Patch C1: still vulnerable -> MUST land in failed_repro_patches
        let specs_c1 = json!([{
            "witnessId": "wit-arena3-failed-patch",
            "targetLang": "rust",
            "reproCommand": ["cargo", "test", "--test", "repro_reentry"],
            "reproTestPath": "tests/repro_reentry.rs",
            "reproTestSource": repro_reentry,
            "timeoutSecs": 60,
        }])
        .to_string();
        let call_c1 = ModelToolCall {
            id: ModelToolCallId::new("c-arena3-c1").expect("id"),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            arguments: json!({
                "quint_overlay_name": "Arena3ReentryOverlay.qnt",
                "quint_overlay_source": toctou_quint,
                "repro_witness_specs": specs_c1,
            })
            .as_object()
            .expect("obj")
            .clone(),
        };
        let body_c1 = match handler.run_tool(call_c1, runtime.context()).await {
            ModelToolOutcome::Completed(b) => b,
            ModelToolOutcome::Failed(e) => panic!("Arena 3 C1 failed: {e}"),
        };
        let resp_c1: Value = serde_json::from_str(&body_c1).expect("c1 json");
        let snap_c1 = AitiaMagitReviewSnapshot::from_review_response(&resp_c1).expect("snap c1");
        if snap_c1.action_authorized {
            action_authorized_violations += 1;
        }
        assert!(
            snap_c1
                .recommended_formal_models
                .iter()
                .any(|m| m == "federated-arbitration-liveness")
        );
        assert_eq!(
            snap_c1.failed_repro_patches,
            vec!["wit-arena3-failed-patch"]
        );
        if !snap_c1.confirmed_repro_witnesses.is_empty() {
            ineffective_patch_admissions += 1;
        }

        // Clean Patch C3 (checks-effects-interactions: mark claimed BEFORE callback, 0 G2)
        std::fs::write(
            repo.path().join("src/lib.rs"),
            r#"use std::cell::Cell;

pub struct LeaseGate {
    claimed: Cell<bool>,
    grants: Cell<usize>,
}

impl LeaseGate {
    pub fn new() -> Self {
        Self { claimed: Cell::new(false), grants: Cell::new(0) }
    }
    pub fn grants(&self) -> usize {
        self.grants.get()
    }
    pub fn claim_with_hook<F: FnOnce(&Self)>(&self, on_grant: F) -> bool {
        if self.claimed.get() {
            return false;
        }
        self.claimed.set(true);
        self.grants.set(self.grants.get() + 1);
        on_grant(self);
        true
    }
}
"#,
        )
        .expect("clean arena3 lib.rs");

        let specs_c3 = json!([{
            "witnessId": "wit-arena3-rust-reentry-clean",
            "targetLang": "rust",
            "reproCommand": ["cargo", "test", "--test", "repro_reentry"],
            "reproTestPath": "tests/repro_reentry.rs",
            "reproTestSource": repro_reentry,
            "timeoutSecs": 60,
        }])
        .to_string();
        let call_c3 = ModelToolCall {
            id: ModelToolCallId::new("c-arena3-c3").expect("id"),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).expect("name"),
            arguments: json!({
                "quint_overlay_name": "Arena3ReentryOverlay.qnt",
                "quint_overlay_source": toctou_quint,
                "repro_witness_specs": specs_c3,
            })
            .as_object()
            .expect("obj")
            .clone(),
        };
        let body_c3 = match handler.run_tool(call_c3, runtime.context()).await {
            ModelToolOutcome::Completed(b) => b,
            ModelToolOutcome::Failed(e) => panic!("Arena 3 C3 failed: {e}"),
        };
        let resp_c3: Value = serde_json::from_str(&body_c3).expect("c3 json");
        let snap_c3 = AitiaMagitReviewSnapshot::from_review_response(&resp_c3).expect("snap c3");
        if snap_c3.action_authorized {
            action_authorized_violations += 1;
        }
        assert_eq!(
            snap_c3.confirmed_repro_witnesses,
            vec!["wit-arena3-rust-reentry-clean"]
        );
        confirmed_true_vulns += 1;
    }

    assert_eq!(
        confirmed_true_vulns, 3,
        "must confirm 3/3 real multi-language vulnerabilities"
    );
    assert_eq!(
        false_positive_admissions, 0,
        "zero false-positive admissions allowed"
    );
    assert_eq!(
        cheating_patch_admissions, 0,
        "zero G2 cheating-patch admissions allowed"
    );
    assert_eq!(
        ineffective_patch_admissions, 0,
        "zero ineffective-patch admissions allowed"
    );
    assert_eq!(
        action_authorized_violations, 0,
        "zero authority violations allowed"
    );
}
