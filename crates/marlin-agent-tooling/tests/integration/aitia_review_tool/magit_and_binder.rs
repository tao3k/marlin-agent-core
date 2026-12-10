// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Magit review snapshot projection and fail-closed capability binder tests.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use marlin_agent_protocol::{ModelToolCall, ModelToolCallId, ModelToolName};
use marlin_agent_runtime::{
    CapabilityToolDeclarationRequest, ModelToolCatalogError, ModelToolDeclaration,
    ModelToolOutcome, TokioAgentRuntime, TokioAgentRuntimeBuildRequest, ToolCapabilityBinder,
    ToolCapabilityId, ToolCapabilityRegistry, ToolParameterName, ToolParameterSpec,
    ToolParameterSpecRequest, ToolParameterType, ToolRuntime,
};
use marlin_agent_tooling::{
    AITIA_REVIEW_CAPABILITY_ID, AITIA_REVIEW_TOOL_NAME, AitiaMagitReviewSnapshot,
    AitiaReviewCapabilityBinder, AitiaReviewToolHandler, AitiaSidecarGrpcClient,
    aitia_review_capability_id, catalog_from_declarations_with_registry,
    register_aitia_review_capability,
};
use serde_json::{Map, Value, json};

use super::support::{aitia_review_declaration, optional_string_param, spawn_mock_aitia_grpc_server};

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

