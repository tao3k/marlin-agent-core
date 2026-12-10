// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use gerbil_scheme::{
    CollectionKind, GerbilRuntime, IdentifierKind, RootedSchemeObject, SchemeScalar,
};
use marlin_agent_runtime::ToolCapabilityId;
use marlin_agent_tooling::decode_tooling;
use std::sync::{OnceLock, mpsc};

#[cfg(feature = "grpc")]
use marlin_agent_protocol::{ModelToolCall, ModelToolCallId, ModelToolName};
#[cfg(feature = "grpc")]
use marlin_agent_runtime::{
    CapabilityToolDeclarationRequest, ModelToolCatalogError, ModelToolDeclaration,
    ModelToolGovernance, ModelToolHandler, ModelToolOutcome, RuntimeContext, RuntimeFuture,
    TokioAgentRuntime, TokioAgentRuntimeBuildRequest, ToolParameterName, ToolParameterSpec,
    ToolRuntime, schema_digest_for_definition,
};
#[cfg(feature = "grpc")]
use marlin_agent_search_engine::{
    SearchDslExecutionRequest, SearchDslSessionExecutionRequest, SearchDslSessionId,
    SearchDslSessionRunner, SearchPlanProjectionError, WorkspaceEdbAttr, WorkspaceEdbEntityFact,
    WorkspaceIndexConfig, WorkspaceOpenEdbIngestBatch, WorkspaceSearchIndex,
    default_marlin_scheme_dir, default_workspace_snapshot_path,
    execute_package_search_dsl_session_structured,
};
#[cfg(feature = "grpc")]
use marlin_agent_tooling::grpc_search::GetToolSchemaRequest;
#[cfg(feature = "grpc")]
use marlin_agent_tooling::{
    AITIA_REVIEW_CAPABILITY_ID, AITIA_REVIEW_TOOL_NAME, AitiaSidecarGrpcClient,
    GrpcSearchToolHandler, LoopbackSearchGrpcServer, SearchGatewayIndexHandle,
    SearchGatewayService, catalog_from_declarations_with_grpc_search,
    catalog_from_declarations_with_registry, declaration_from_tool_schema_entry,
    default_grpc_capability_registry, register_aitia_review_capability,
    tool_schema_entries_from_declarations,
};
#[cfg(feature = "grpc")]
use std::sync::{Arc, RwLock};

type TestVmJob = Box<dyn FnOnce(&GerbilRuntime) + Send>;

pub(crate) fn with_shared_test_gerbil_vm<R: Send + 'static>(
    f: impl FnOnce(&GerbilRuntime) -> R + Send + 'static,
) -> R {
    static WORKER: OnceLock<mpsc::Sender<TestVmJob>> = OnceLock::new();
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<TestVmJob>();
        std::thread::Builder::new()
            .name("tooling-test-gerbil-vm".to_owned())
            .spawn(move || {
                let runtime = GerbilRuntime::initialize().expect("initialize test Gerbil VM");
                while let Ok(job) = rx.recv() {
                    job(&runtime);
                }
            })
            .expect("spawn test Gerbil VM thread");
        tx
    });
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    tx.send(Box::new(move |rt| {
        let _ = reply_tx.send(f(rt));
    }))
    .expect("send test VM job");
    reply_rx.recv().expect("receive test VM result")
}

#[cfg(feature = "grpc")]
pub(crate) fn shared_test_search_dsl_session_runner() -> SearchDslSessionRunner {
    Arc::new(|shared_index, query, output_limit, session_id| {
        let scheme_dir = default_marlin_scheme_dir()
            .ok_or(SearchPlanProjectionError::Invalid("missing scheme dir"))?
            .to_string_lossy()
            .into_owned();
        let query = query.to_owned();
        let sid = session_id.clone();
        with_shared_test_gerbil_vm(move |rt| {
            let guard = shared_index
                .read()
                .map_err(|_| SearchPlanProjectionError::Invalid("index lock poisoned"))?;
            let req = SearchDslSessionExecutionRequest {
                execution: SearchDslExecutionRequest {
                    index: &guard,
                    query: &query,
                    output_limit,
                },
                session_id: &sid,
            };
            execute_package_search_dsl_session_structured(rt, &scheme_dir, &req)
        })
    })
}

fn vector<'a>(
    runtime: &'a GerbilRuntime,
    objects: &[RootedSchemeObject<'a>],
) -> RootedSchemeObject<'a> {
    runtime
        .collection_from_objects(CollectionKind::Vector, &objects.iter().collect::<Vec<_>>())
        .unwrap()
        .into_object()
}

fn symbol<'a>(runtime: &'a GerbilRuntime, value: &str) -> RootedSchemeObject<'a> {
    runtime
        .intern_identifier(IdentifierKind::Symbol, value)
        .unwrap()
}

fn param_entry<'a>(
    runtime: &'a GerbilRuntime,
    name: &str,
    param_type: &str,
    description: &str,
    required: bool,
    allowed: Option<&[&str]>,
) -> RootedSchemeObject<'a> {
    let enum_obj = match allowed {
        Some(values) => {
            let items: Vec<_> = values
                .iter()
                .map(|v| runtime.string_from_utf8(v).unwrap().into_object())
                .collect();
            vector(runtime, &items)
        }
        None => runtime.scalar_object(SchemeScalar::Boolean(false)).unwrap(),
    };
    vector(
        runtime,
        &[
            symbol(runtime, name),
            symbol(runtime, param_type),
            runtime.string_from_utf8(description).unwrap().into_object(),
            runtime
                .scalar_object(SchemeScalar::Boolean(required))
                .unwrap(),
            enum_obj,
        ],
    )
}

fn declaration<'a>(
    runtime: &'a GerbilRuntime,
    name: &str,
    governance: &str,
) -> RootedSchemeObject<'a> {
    let params = vector(
        runtime,
        &[param_entry(
            runtime,
            "command",
            "string",
            "Shell command",
            true,
            None,
        )],
    );
    vector(
        runtime,
        &[
            symbol(runtime, name),
            runtime
                .string_from_utf8("bounded command")
                .unwrap()
                .into_object(),
            symbol(runtime, "shell"),
            symbol(runtime, governance),
            params,
            runtime.scalar_object(SchemeScalar::Fixnum(5)).unwrap(),
            runtime.scalar_object(SchemeScalar::Fixnum(1024)).unwrap(),
        ],
    )
}

#[test]
fn native_projection_admits_only_unique_ask_declarations() {
    with_shared_test_gerbil_vm(|runtime| {
        assert_eq!(
            decode_tooling(vector(runtime, &[declaration(runtime, "shell-one", "ask")]))
                .unwrap()
                .len(),
            1
        );
        assert!(
            decode_tooling(vector(
                runtime,
                &[declaration(runtime, "shell-one", "allow")]
            ))
            .is_err()
        );
        assert!(
            decode_tooling(vector(
                runtime,
                &[
                    declaration(runtime, "shell-one", "ask"),
                    declaration(runtime, "shell-one", "ask"),
                ],
            ))
            .is_err()
        );

        let search_params = vector(
            runtime,
            &[
                param_entry(runtime, "query", "string", "Search DSL query", true, None),
                param_entry(
                    runtime,
                    "mode",
                    "string",
                    "Optional search mode",
                    false,
                    Some(&["fast", "deep"]),
                ),
                param_entry(
                    runtime,
                    "threshold",
                    "number",
                    "Confidence threshold",
                    false,
                    None,
                ),
                param_entry(runtime, "max_hits", "integer", "Result cap", false, None),
                param_entry(
                    runtime,
                    "include_tests",
                    "boolean",
                    "Include test files",
                    false,
                    None,
                ),
                param_entry(
                    runtime,
                    "paths",
                    "string-array",
                    "Scoped paths",
                    false,
                    None,
                ),
            ],
        );
        let search_decl = vector(
            runtime,
            &[
                symbol(runtime, "workspace_search"),
                runtime
                    .string_from_utf8("resident search")
                    .unwrap()
                    .into_object(),
                symbol(runtime, "search"),
                symbol(runtime, "ask"),
                search_params,
                runtime.scalar_object(SchemeScalar::Fixnum(10)).unwrap(),
                runtime.scalar_object(SchemeScalar::Fixnum(4096)).unwrap(),
            ],
        );
        let decoded = decode_tooling(vector(runtime, &[search_decl])).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].capability_id(), &ToolCapabilityId::search());
        assert_eq!(decoded[0].primary_argument(), Some("query"));
        assert_eq!(decoded[0].parameters().len(), 6);
        let schema = decoded[0].definition().parameters;
        assert_eq!(schema["required"], serde_json::json!(["query"]));
        assert_eq!(
            schema["properties"]["mode"]["enum"],
            serde_json::json!(["fast", "deep"])
        );
        assert_eq!(
            schema["properties"]["threshold"]["type"],
            serde_json::json!("number")
        );
        assert_eq!(
            schema["properties"]["paths"]["items"]["type"],
            serde_json::json!("string")
        );
        #[cfg(feature = "grpc")]
        {
            let original_digest = schema_digest_for_definition(&decoded[0].definition());
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
                .expect("tokio runtime");
            let (owner, _ev) =
                TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
            let service = SearchGatewayService::with_index_handle(
                SearchGatewayIndexHandle::empty(),
                tool_schema_entries_from_declarations(&decoded),
                shared_test_search_dsl_session_runner(),
                owner.context(),
            );
            let server = LoopbackSearchGrpcServer::spawn_on(rt.handle(), service, &owner)
                .expect("spawn loopback gRPC");
            // Remote HTTP/2 gRPC GetToolSchema -> declaration_from_tool_schema_entry MUST preserve
            // the exact bit-for-bit B11 SHA-256 JSON Schema digest from Scheme FFI!
            let remote_entries = rt
                .block_on(async {
                    let mut client = server.client();
                    client.get_tool_schema(GetToolSchemaRequest {}).await
                })
                .expect("GetToolSchema RPC")
                .into_inner()
                .tools;
            assert_eq!(remote_entries.len(), 1);
            let reconstructed =
                declaration_from_tool_schema_entry(&remote_entries[0]).expect("reconstruct decl");
            assert_eq!(
                schema_digest_for_definition(&reconstructed.definition()),
                original_digest,
                "gRPC GetToolSchema must preserve bit-for-bit B11 SHA-256 schema digest"
            );
            let sid = Arc::new(RwLock::new(SearchDslSessionId::new("proj-decode").unwrap()));
            let catalog = catalog_from_declarations_with_grpc_search(
                decoded,
                std::path::PathBuf::from("."),
                server.client(),
                sid,
            )
            .unwrap();
            assert_eq!(catalog.offer().definitions().len(), 1);
        }
    });
}

#[cfg(feature = "grpc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn grpc_search_gateway_executes_symbol_and_graph_queries_with_generation_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(
        tmp.path().join("src/kernel.rs"),
        "pub fn resident_kernel_entry() -> usize { 7 }\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("src/caller.rs"),
        "use crate::kernel::resident_kernel_entry;\npub fn invoke() { let _ = resident_kernel_entry(); }\n",
    )
    .unwrap();

    let warm = Arc::new(RwLock::new(WorkspaceSearchIndex::build_with_config(
        tmp.path(),
        WorkspaceIndexConfig::default(),
    )));
    let decl = ModelToolDeclaration::from_capability_request(CapabilityToolDeclarationRequest {
        name: ModelToolName::new("workspace_search").unwrap(),
        description: "Resident search tool".into(),
        capability_id: ToolCapabilityId::search(),
        parameters: vec![
            ToolParameterSpec::required_string(ToolParameterName::new("query").unwrap(), "")
                .unwrap(),
        ],
        timeout_seconds: 10,
        output_limit: 8192,
    })
    .unwrap();
    let (owner, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(8));
    let service = SearchGatewayService::new(
        warm.clone(),
        tool_schema_entries_from_declarations(std::slice::from_ref(&decl)),
        shared_test_search_dsl_session_runner(),
        owner.context(),
    );
    let server = LoopbackSearchGrpcServer::spawn(service, &owner).expect("spawn loopback gRPC");
    let handler = GrpcSearchToolHandler::new(
        decl,
        server.client(),
        Arc::new(RwLock::new(SearchDslSessionId::new("proj-sym").unwrap())),
    );

    let sym_call = ModelToolCall {
        id: ModelToolCallId::new("call-sym-1").unwrap(),
        name: ModelToolName::new("workspace_search").unwrap(),
        arguments: serde_json::Map::from_iter([(
            "query".to_owned(),
            serde_json::Value::String(
                "(ascent-fragment (relation answer ((path string?) (line integer?))) ((answer path line) <-- (file f \"rust\" path) (rust_fn id f \"resident_kernel_entry\" line)))"
                    .to_owned(),
            ),
        )]),
    };
    let outcome = handler.run_tool(sym_call, owner.context()).await;
    match outcome {
        ModelToolOutcome::Completed(body) => {
            assert!(body.contains("generation: blake3-256:"), "{body}");
            assert!(body.contains("mode: ascent"), "{body}");
            assert!(body.contains("src/kernel.rs"), "{body}");
        }
        other => panic!("expected Completed, got {other:?}"),
    }

    // Legacy @lang:/@sym: string syntax must be rejected fail-closed (zero compatibility shim).
    let legacy_call = ModelToolCall {
        id: ModelToolCallId::new("call-legacy-1").unwrap(),
        name: ModelToolName::new("workspace_search").unwrap(),
        arguments: serde_json::Map::from_iter([(
            "query".to_owned(),
            serde_json::Value::String("@lang:rust @sym:resident_kernel_entry".to_owned()),
        )]),
    };
    match handler.run_tool(legacy_call, owner.context()).await {
        ModelToolOutcome::Failed(err) => {
            assert!(err.contains("ascent-fragment") && err.contains("retired"), "{err}");
        }
        other => panic!("expected Failed for retired @sym: syntax, got {other:?}"),
    }

    // Real upstream Dusa POPL 2025 `relational-choice-program` joining POO-derived `rust_fn` zero-eval!
    let choice_call = ModelToolCall {
        id: ModelToolCallId::new("call-choice-1").unwrap(),
        name: ModelToolName::new("workspace_search").unwrap(),
        arguments: serde_json::Map::from_iter([(
            "query".to_owned(),
            serde_json::Value::String(
                "(relational-choice-program (choice role (f r)) (rule (closed (role ?f) ((value 'kernel) (value 'caller))) (file ?f (value 'rust) ?_)) (rule (closed (role ?f) ((value 'kernel))) (rust_fn ?_ ?f (value 'resident_kernel_entry) ?_)) (limits 4096 4096 4096))"
                    .to_owned(),
            ),
        )]),
    };
    match handler.run_tool(choice_call, owner.context()).await {
        ModelToolOutcome::Completed(body) => {
            assert!(body.contains("mode: choice"), "{body}");
            assert!(body.contains("kernel"), "{body}");
        }
        other => panic!("expected Completed for choice query, got {other:?}"),
    }

    // Safe Pre-Tool-Call Model AST Repair Hook: heals markdown fence, missing `)`,
    // `<-` arrow, and untyped columns while reporting an auditable `repairs:` receipt!
    let repaired_call = ModelToolCall {
        id: ModelToolCallId::new("call-repair-1").unwrap(),
        name: ModelToolName::new("workspace_search").unwrap(),
        arguments: serde_json::Map::from_iter([(
            "query".to_owned(),
            serde_json::Value::String(
                "```scheme\n(ascent-fragment (relation answer (path line)) ((answer path line) <- (file f \"rust\" path) (rust_fn id f \"resident_kernel_entry\" line))\n```"
                    .to_owned(),
            ),
        )]),
    };
    match handler.run_tool(repaired_call, owner.context()).await {
        ModelToolOutcome::Completed(body) => {
            assert!(body.contains("src/kernel.rs"), "{body}");
            assert!(body.contains("repairs:"), "{body}");
            assert!(body.contains("strip-code-fence"), "{body}");
            assert!(body.contains("close-missing-parens"), "{body}");
            assert!(body.contains("normalize-rule-arrow"), "{body}");
            assert!(body.contains("infer-column-predicates"), "{body}");
        }
        other => panic!("expected Completed after safe AST repair hook, got {other:?}"),
    }

    // Native-parser Open EDB ingestion (`semantic-open-edb.v1`): distinguishes `impl_item`
    // and `macro_rules` cleanly via POO `(rust_impl ...)` and `(rust_macro ...)` zero-regex!
    {
        let mut guard = warm.write().unwrap();
        let receipt = guard.ingest_open_edb_facts(WorkspaceOpenEdbIngestBatch {
            language_id: Some("rust".to_owned()),
            provider_id: Some("asp-rust".to_owned()),
            entities: vec![
                WorkspaceEdbEntityFact {
                    entity_id: String::new(),
                    file_id: 0,
                    path: "src/kernel.rs".to_owned(),
                    line: 1,
                    name: "KernelExecutor".to_owned(),
                    language: "rust".to_owned(),
                    kind: "item".to_owned(),
                    language_kind: "impl_item".to_owned(),
                    source: "native-parser".to_owned(),
                    attrs: vec![WorkspaceEdbAttr {
                        key: "trait".to_owned(),
                        value: "ToolRuntime".to_owned(),
                    }],
                },
                WorkspaceEdbEntityFact {
                    entity_id: String::new(),
                    file_id: 0,
                    path: "src/kernel.rs".to_owned(),
                    line: 2,
                    name: "define_kernel_route".to_owned(),
                    language: "rust".to_owned(),
                    kind: "macro".to_owned(),
                    language_kind: "macro_rules".to_owned(),
                    source: "native-parser".to_owned(),
                    attrs: Vec::new(),
                },
            ],
            ..Default::default()
        });
        assert_eq!(receipt.updated_files, 1);
        assert_eq!(receipt.ingested_entities, 2);
    }

    let native_impl_call = ModelToolCall {
        id: ModelToolCallId::new("call-impl-1").unwrap(),
        name: ModelToolName::new("workspace_search").unwrap(),
        arguments: serde_json::Map::from_iter([(
            "query".to_owned(),
            serde_json::Value::String(
                "((answer name trait_name) <-- (rust_impl id _ name _) (attr id \"trait\" trait_name))"
                    .to_owned(),
            ),
        )]),
    };
    match handler.run_tool(native_impl_call, owner.context()).await {
        ModelToolOutcome::Completed(body) => {
            assert!(body.contains("KernelExecutor"), "{body}");
            assert!(body.contains("ToolRuntime"), "{body}");
            assert!(body.contains("wrap-bare-rule"), "{body}");
            assert!(body.contains("canonical_query:"), "{body}");
            assert!(!body.contains("synthesize-head-relation"), "{body}");
        }
        other => panic!("expected Completed for native impl_item query, got {other:?}"),
    }

    // Repair Hook v2: missing trailing wildcards on known EDB relation `(edge a b "imports")`
    // are safely padded to 5 columns and reported via `pad-relation-wildcards`.
    let padded_edge_call = ModelToolCall {
        id: ModelToolCallId::new("call-pad-edge-1").unwrap(),
        name: ModelToolName::new("workspace_search").unwrap(),
        arguments: serde_json::Map::from_iter([(
            "query".to_owned(),
            serde_json::Value::String(
                "((answer path target) <-- (edge path target \"imports\") (file f \"rust\" path))"
                    .to_owned(),
            ),
        )]),
    };
    match handler.run_tool(padded_edge_call, owner.context()).await {
        ModelToolOutcome::Completed(body) => {
            assert!(body.contains("src/caller.rs"), "{body}");
            assert!(body.contains("resident_kernel_entry"), "{body}");
            assert!(body.contains("pad-relation-wildcards"), "{body}");
        }
        other => panic!("expected Completed for padded 3-col edge query, got {other:?}"),
    }

    // Repair Hook v2 fail-closed diagnostic: unknown relation name rejects with POO
    // registry-backed `"did you mean: ..."` guidance instead of silently succeeding.
    let typo_rel_call = ModelToolCall {
        id: ModelToolCallId::new("call-typo-rel-1").unwrap(),
        name: ModelToolName::new("workspace_search").unwrap(),
        arguments: serde_json::Map::from_iter([(
            "query".to_owned(),
            serde_json::Value::String(
                "((answer path name) <-- (file f \"rust\" path) (rust_function id f name line))"
                    .to_owned(),
            ),
        )]),
    };
    match handler.run_tool(typo_rel_call, owner.context()).await {
        ModelToolOutcome::Failed(err) => {
            assert!(err.contains("did you mean:"), "{err}");
            assert!(err.contains("rust_fn"), "{err}");
        }
        other => panic!("expected Failed with did-you-mean suggestion, got {other:?}"),
    }
}

#[cfg(feature = "grpc")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspace_search_auto_syncs_disk_edits_across_grpc_gateway_and_offer_governance() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(
        tmp.path().join("src/kernel.rs"),
        "pub fn initial_kernel_symbol() -> usize { 42 }\n",
    )
    .unwrap();

    let declarations = vec![
        ModelToolDeclaration::from_capability_request(CapabilityToolDeclarationRequest {
            name: ModelToolName::new("bash").unwrap(),
            description: "bounded shell".into(),
            capability_id: ToolCapabilityId::shell(),
            parameters: vec![
                ToolParameterSpec::required_string(ToolParameterName::new("command").unwrap(), "")
                    .unwrap(),
            ],
            timeout_seconds: 10,
            output_limit: 4096,
        })
        .unwrap(),
        ModelToolDeclaration::from_capability_request(CapabilityToolDeclarationRequest {
            name: ModelToolName::new("workspace_search").unwrap(),
            description: "resident search".into(),
            capability_id: ToolCapabilityId::search(),
            parameters: vec![
                ToolParameterSpec::required_string(ToolParameterName::new("query").unwrap(), "")
                    .unwrap(),
            ],
            timeout_seconds: 10,
            output_limit: 8192,
        })
        .unwrap(),
    ];
    assert_eq!(declarations.len(), 2);

    let warm = Arc::new(RwLock::new(WorkspaceSearchIndex::build_with_config(
        tmp.path(),
        WorkspaceIndexConfig::default(),
    )));
    let initial_generation = warm.read().unwrap().generation_digest().as_str().to_owned();
    let handle = SearchGatewayIndexHandle::with_sync_debounce(
        Some(tmp.path().to_path_buf()),
        Some(warm.clone()),
        std::time::Duration::ZERO,
    );
    let (owner, _events) =
        TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(8));
    let service = SearchGatewayService::with_index_handle(
        handle,
        tool_schema_entries_from_declarations(&declarations[1..]),
        shared_test_search_dsl_session_runner(),
        owner.context(),
    );
    let server = LoopbackSearchGrpcServer::spawn(service, &owner).expect("spawn loopback gRPC");
    let session_cell = Arc::new(RwLock::new(
        SearchDslSessionId::new("proj-sync").unwrap(),
    ));

    let catalog = catalog_from_declarations_with_grpc_search(
        declarations.clone(),
        tmp.path().to_path_buf(),
        server.client(),
        Arc::clone(&session_cell),
    )
    .unwrap();
    let offer = catalog.offer();
    let defs = offer.definitions();
    assert_eq!(defs[0].name.as_str(), "bash");
    assert_eq!(defs[1].name.as_str(), "workspace_search");
    assert_eq!(
        offer.governance(&ModelToolName::new("bash").unwrap()),
        Some(ModelToolGovernance::Ask)
    );
    assert_eq!(
        offer.governance(&ModelToolName::new("workspace_search").unwrap()),
        Some(ModelToolGovernance::Ask)
    );

    let handler =
        GrpcSearchToolHandler::new(declarations[1].clone(), server.client(), session_cell);

    // Mutate workspace on disk after warm-up (simulating a committed bash tool edit or external save).
    std::fs::write(
        tmp.path().join("src/fresh_caller.rs"),
        "use crate::kernel::initial_kernel_symbol;\npub fn live_synced_symbol() -> usize { initial_kernel_symbol() }\n",
    )
    .unwrap();

    let sym_call = ModelToolCall {
        id: ModelToolCallId::new("call-sync-sym").unwrap(),
        name: ModelToolName::new("workspace_search").unwrap(),
        arguments: serde_json::Map::from_iter([(
            "query".to_owned(),
            serde_json::Value::String(
                "(ascent-fragment (relation answer ((path string?) (line integer?))) ((answer path line) <-- (file f \"rust\" path) (rust_fn id f \"live_synced_symbol\" line)))"
                    .to_owned(),
            ),
        )]),
    };
    let sym_outcome = handler.run_tool(sym_call, owner.context()).await;
    let body = match sym_outcome {
        ModelToolOutcome::Completed(body) => body,
        other => panic!("expected Completed, got {other:?}"),
    };
    assert!(body.contains("src/fresh_caller.rs"), "{body}");
    assert!(body.contains("2"), "{body}");

    // Verify shared TUI Helm index handle saw the exact same generation bump and persisted snapshot.
    let updated_generation = warm.read().unwrap().generation_digest().as_str().to_owned();
    assert_ne!(initial_generation, updated_generation);
    assert!(body.contains(&updated_generation), "{body}");
    assert!(
        default_workspace_snapshot_path(tmp.path()).exists(),
        "expected incremental sync to persist cached mmap snapshot"
    );

    // Verify real upstream `:gerbil-ascent` import edge query immediately resolves the newly added importer.
    let graph_call = ModelToolCall {
        id: ModelToolCallId::new("call-sync-graph").unwrap(),
        name: ModelToolName::new("workspace_search").unwrap(),
        arguments: serde_json::Map::from_iter([(
            "query".to_owned(),
            serde_json::Value::String(
                "(ascent-fragment (relation answer ((path string?) (target string?))) ((answer path target) <-- (edge path target \"imports\" _ _) (file f \"rust\" path)))"
                    .to_owned(),
            ),
        )]),
    };
    match handler.run_tool(graph_call, owner.context()).await {
        ModelToolOutcome::Completed(graph_body) => {
            assert!(graph_body.contains("src/fresh_caller.rs"), "{graph_body}");
            assert!(graph_body.contains("initial_kernel_symbol"), "{graph_body}");
        }
        other => panic!("expected Completed, got {other:?}"),
    }
}

#[cfg(feature = "grpc")]
struct SchemeCustomCapabilityHandler {
    declaration: ModelToolDeclaration,
}

#[cfg(feature = "grpc")]
impl ToolRuntime for SchemeCustomCapabilityHandler {
    type Invocation = ModelToolCall;
    type Output = ModelToolOutcome;

    fn run_tool(
        &self,
        call: ModelToolCall,
        _context: RuntimeContext,
    ) -> RuntimeFuture<Self::Output> {
        let declaration = self.declaration.clone();
        Box::pin(async move {
            let args = match declaration.admit_arguments(&call) {
                Ok(args) => args,
                Err(err) => return ModelToolOutcome::Failed(err.into()),
            };
            if declaration.parameters().is_empty() {
                return ModelToolOutcome::Completed("ok:zero-param".into());
            }
            let limit = args.require_i64("limit").unwrap_or(-1);
            let include_stats = args.get_bool("include_stats").unwrap_or(false);
            ModelToolOutcome::Completed(format!("git-inspect:limit={limit},stats={include_stats}"))
        })
    }
}

#[cfg(feature = "grpc")]
#[test]
fn scheme_ffi_projects_extensible_custom_capabilities_and_binds_via_registry() {
    with_shared_test_gerbil_vm(|runtime| {
        let git_params = vector(
            runtime,
            &[
                param_entry(runtime, "limit", "integer", "Max commits", true, None),
                param_entry(
                    runtime,
                    "include_stats",
                    "boolean",
                    "Include diffstat",
                    false,
                    None,
                ),
            ],
        );
        let git_decl = vector(
            runtime,
            &[
                symbol(runtime, "git_recent_commits"),
                runtime
                    .string_from_utf8("Inspect recent commits")
                    .unwrap()
                    .into_object(),
                symbol(runtime, "git-inspect"),
                symbol(runtime, "ask"),
                git_params,
                runtime.scalar_object(SchemeScalar::Fixnum(10)).unwrap(),
                runtime.scalar_object(SchemeScalar::Fixnum(4096)).unwrap(),
            ],
        );
        let status_decl = vector(
            runtime,
            &[
                symbol(runtime, "workspace_status"),
                runtime
                    .string_from_utf8("Zero-param workspace status")
                    .unwrap()
                    .into_object(),
                symbol(runtime, "workspace-status"),
                symbol(runtime, "ask"),
                vector(runtime, &[]),
                runtime.scalar_object(SchemeScalar::Fixnum(5)).unwrap(),
                runtime.scalar_object(SchemeScalar::Fixnum(2048)).unwrap(),
            ],
        );
        let decoded = decode_tooling(vector(
            runtime,
            &[
                declaration(runtime, "bash", "ask"),
                git_decl,
                status_decl,
            ],
        ))
        .expect("decode mixed built-in + custom Scheme tool declarations");
        assert_eq!(decoded.len(), 3);
        assert_eq!(decoded[0].capability_id(), &ToolCapabilityId::shell());
        assert_eq!(decoded[1].capability_id().as_str(), "git-inspect");
        assert_eq!(decoded[1].primary_argument(), None);
        assert_eq!(decoded[2].capability_id().as_str(), "workspace-status");
        assert_eq!(decoded[2].primary_argument(), None);
        assert!(decoded[2].parameters().is_empty());

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (owner, _ev) =
            TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
        let service = SearchGatewayService::with_index_handle(
            SearchGatewayIndexHandle::empty(),
            tool_schema_entries_from_declarations(&decoded[1..]),
            shared_test_search_dsl_session_runner(),
            owner.context(),
        );
        let server = LoopbackSearchGrpcServer::spawn_on(rt.handle(), service, &owner)
            .expect("spawn loopback gRPC");
        // Verify HTTP/2 gRPC GetToolSchema round-trips custom multi-param (`git-inspect`)
        // AND 0-param (`workspace-status`) tools with exact B11 SHA-256 preservation!
        let remote_entries = rt
            .block_on(async {
                let mut client = server.client();
                client.get_tool_schema(GetToolSchemaRequest {}).await
            })
            .expect("GetToolSchema RPC")
            .into_inner()
            .tools;
        assert_eq!(remote_entries.len(), 2);
        let remote_status = declaration_from_tool_schema_entry(&remote_entries[1])
            .expect("reconstruct 0-param declaration from gRPC GetToolSchema");
        assert_eq!(remote_status.capability_id().as_str(), "workspace-status");
        assert_eq!(remote_status.primary_argument(), None);
        assert!(remote_status.parameters().is_empty());
        assert_eq!(
            schema_digest_for_definition(&remote_status.definition()),
            schema_digest_for_definition(&decoded[2].definition()),
            "remote GetToolSchema must preserve exact B11 SHA-256 digest for 0-param custom tool"
        );
        let session_id = Arc::new(RwLock::new(
            SearchDslSessionId::new("ext-cap-test").unwrap(),
        ));
        let tmp = tempfile::tempdir().unwrap();

        // Default registry ONLY has shell + search: custom Scheme capabilities fail closed!
        let mut registry = default_grpc_capability_registry(
            tmp.path().to_path_buf(),
            server.client(),
            Arc::clone(&session_id),
        );
        assert_eq!(
            catalog_from_declarations_with_registry(decoded.clone(), &registry).err(),
            Some(ModelToolCatalogError::UnsupportedCapability)
        );

        // Register Rust-owned binders for `git-inspect` and `workspace-status` without any dispatcher match!
        registry
            .register_fn(ToolCapabilityId::new("git-inspect").unwrap(), |decl| {
                let handler: Arc<ModelToolHandler> = Arc::new(SchemeCustomCapabilityHandler {
                    declaration: decl.clone(),
                });
                Ok(handler)
            })
            .unwrap();
        registry
            .register_fn(ToolCapabilityId::new("workspace-status").unwrap(), |decl| {
                let handler: Arc<ModelToolHandler> = Arc::new(SchemeCustomCapabilityHandler {
                    declaration: decl.clone(),
                });
                Ok(handler)
            })
            .unwrap();

        let catalog = catalog_from_declarations_with_registry(decoded.clone(), &registry)
            .expect("bind built-in + custom capabilities through registry");
        let offer = catalog.offer();
        assert_eq!(offer.definitions().len(), 3);
        assert_eq!(offer.pinned_schema_digests().len(), 3);

        let git_call = ModelToolCall {
            id: ModelToolCallId::new("ffi-git-1").unwrap(),
            name: ModelToolName::new("git_recent_commits").unwrap(),
            arguments: serde_json::json!({ "limit": 7, "include_stats": true })
                .as_object()
                .unwrap()
                .clone(),
        };
        let status_call = ModelToolCall {
            id: ModelToolCallId::new("ffi-status-1").unwrap(),
            name: ModelToolName::new("workspace_status").unwrap(),
            arguments: serde_json::Map::new(),
        };
        assert_eq!(
            offer.admit_calls(&[git_call.clone(), status_call.clone()]),
            Ok(())
        );
        let git_handler = registry.bind_declaration(&decoded[1]).unwrap();
        let status_handler = registry.bind_declaration(&decoded[2]).unwrap();
        let (git_out, status_out) = rt.block_on(async {
            (
                git_handler.run_tool(git_call, owner.context()).await,
                status_handler.run_tool(status_call, owner.context()).await,
            )
        });
        assert_eq!(
            git_out,
            ModelToolOutcome::Completed("git-inspect:limit=7,stats=true".into())
        );
        assert_eq!(
            status_out,
            ModelToolOutcome::Completed("ok:zero-param".into())
        );
    });
}

#[cfg(feature = "grpc")]
#[test]
fn native_projection_binds_aitia_review_capability_fail_closed_until_registered() {
    with_shared_test_gerbil_vm(|runtime| {
        let review_params = vector(
            runtime,
            &[
                param_entry(runtime, "repo", "string", "Target repo", false, None),
                param_entry(runtime, "base_ref", "string", "Base ref", false, None),
                param_entry(runtime, "plan_sexp", "string", "Plan S-expr", false, None),
                param_entry(
                    runtime,
                    "quint_overlay_name",
                    "string",
                    "Quint name",
                    false,
                    None,
                ),
                param_entry(
                    runtime,
                    "quint_overlay_source",
                    "string",
                    "Quint source",
                    false,
                    None,
                ),
                param_entry(
                    runtime,
                    "lean_overlay_name",
                    "string",
                    "Lean name",
                    false,
                    None,
                ),
                param_entry(
                    runtime,
                    "lean_overlay_source",
                    "string",
                    "Lean source",
                    false,
                    None,
                ),
                param_entry(runtime, "vault_dir", "string", "Vault dir", false, None),
            ],
        );
        let review_decl = vector(
            runtime,
            &[
                symbol(runtime, AITIA_REVIEW_TOOL_NAME),
                runtime
                    .string_from_utf8("Read-only progressive Aitia SDLC review step.")
                    .unwrap()
                    .into_object(),
                symbol(runtime, AITIA_REVIEW_CAPABILITY_ID),
                symbol(runtime, "ask"),
                review_params,
                runtime.scalar_object(SchemeScalar::Fixnum(60)).unwrap(),
                runtime.scalar_object(SchemeScalar::Fixnum(131072)).unwrap(),
            ],
        );
        let search_params = vector(
            runtime,
            &[param_entry(
                runtime,
                "query",
                "string",
                "Search DSL query",
                true,
                None,
            )],
        );
        let search_decl = vector(
            runtime,
            &[
                symbol(runtime, "workspace_search"),
                runtime
                    .string_from_utf8("Resident search")
                    .unwrap()
                    .into_object(),
                symbol(runtime, "search"),
                symbol(runtime, "ask"),
                search_params,
                runtime.scalar_object(SchemeScalar::Fixnum(15)).unwrap(),
                runtime.scalar_object(SchemeScalar::Fixnum(65536)).unwrap(),
            ],
        );
        let decoded = decode_tooling(vector(
            runtime,
            &[declaration(runtime, "bash", "ask"), search_decl, review_decl],
        ))
        .expect("decode bash + workspace_search + aitia_review_step");
        assert_eq!(decoded.len(), 3);
        assert_eq!(decoded[2].name().as_str(), AITIA_REVIEW_TOOL_NAME);
        assert_eq!(decoded[2].capability_id().as_str(), AITIA_REVIEW_CAPABILITY_ID);
        assert_eq!(decoded[2].primary_argument(), None);
        assert_eq!(decoded[2].parameters().len(), 8);

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (owner, _ev) =
            TokioAgentRuntime::from_build_request(TokioAgentRuntimeBuildRequest::runtime_root(4));
        let service = SearchGatewayService::with_index_handle(
            SearchGatewayIndexHandle::empty(),
            tool_schema_entries_from_declarations(&decoded[1..]),
            shared_test_search_dsl_session_runner(),
            owner.context(),
        );
        let server = LoopbackSearchGrpcServer::spawn_on(rt.handle(), service, &owner)
            .expect("spawn loopback gRPC");
        // Verify HTTP/2 gRPC GetToolSchema round-trips BOTH `workspace_search` (capability="search")
        // AND `aitia_review_step` (capability="review", 0 required params) with exact B11 SHA-256 digests!
        let remote_entries = rt
            .block_on(async {
                let mut client = server.client();
                client.get_tool_schema(GetToolSchemaRequest {}).await
            })
            .expect("GetToolSchema RPC")
            .into_inner()
            .tools;
        assert_eq!(remote_entries.len(), 2);
        let remote_review = declaration_from_tool_schema_entry(&remote_entries[1])
            .expect("reconstruct review declaration from gRPC GetToolSchema");
        assert_eq!(remote_review.capability_id().as_str(), AITIA_REVIEW_CAPABILITY_ID);
        assert_eq!(remote_review.primary_argument(), None);
        assert_eq!(
            schema_digest_for_definition(&remote_review.definition()),
            schema_digest_for_definition(&decoded[2].definition()),
            "remote GetToolSchema must preserve exact B11 SHA-256 digest for optional-param review tool"
        );
        let session_id = Arc::new(RwLock::new(
            SearchDslSessionId::new("p3-aitia-ffi").unwrap(),
        ));
        let tmp = tempfile::tempdir().unwrap();

        // Default registry (shell + search) MUST fail closed on `review` capability!
        let mut registry = default_grpc_capability_registry(
            tmp.path().to_path_buf(),
            server.client(),
            Arc::clone(&session_id),
        );
        assert_eq!(
            catalog_from_declarations_with_registry(decoded.clone(), &registry).err(),
            Some(ModelToolCatalogError::UnsupportedCapability)
        );

        // Register AitiaReviewCapabilityBinder -> catalog binds all 3 tools cleanly!
        let aitia_client = AitiaSidecarGrpcClient::new(
            std::net::SocketAddr::from(([127, 0, 0, 1], 9)),
            Some("test-token".to_owned()),
        );
        register_aitia_review_capability(
            &mut registry,
            aitia_client,
            tmp.path().to_path_buf(),
            None,
        )
        .expect("register aitia review capability");

        let catalog = catalog_from_declarations_with_registry(decoded, &registry)
            .expect("bind bash + workspace_search + aitia_review_step");
        let offer = catalog.offer();
        assert_eq!(offer.definitions().len(), 3);
        assert_eq!(offer.pinned_schema_digests().len(), 3);
        assert!(
            offer
                .pinned_schema_digests()
                .contains_key(AITIA_REVIEW_TOOL_NAME)
        );

        // Zero-arg discovery call and multi-param overlay call both admitted; unknown arg rejected!
        let discovery = ModelToolCall {
            id: ModelToolCallId::new("aitia-1").unwrap(),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).unwrap(),
            arguments: serde_json::Map::new(),
        };
        let overlay = ModelToolCall {
            id: ModelToolCallId::new("aitia-2").unwrap(),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).unwrap(),
            arguments: serde_json::json!({
                "base_ref": "HEAD",
                "plan_sexp": "(aitia-review-plan (repo \"demo\"))",
                "lean_overlay_name": "Auth.lean"
            })
            .as_object()
            .unwrap()
            .clone(),
        };
        let unknown = ModelToolCall {
            id: ModelToolCallId::new("aitia-bad").unwrap(),
            name: ModelToolName::new(AITIA_REVIEW_TOOL_NAME).unwrap(),
            arguments: serde_json::json!({ "unknown_flag": true })
                .as_object()
                .unwrap()
                .clone(),
        };
        assert_eq!(offer.admit_calls(&[discovery, overlay]), Ok(()));
        assert_eq!(
            offer.admit_calls(&[unknown]),
            Err(ModelToolCatalogError::InvalidCallSet)
        );
    });
}
