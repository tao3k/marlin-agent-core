// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Production-grade Marlin MyGo Authority Host daemon serving all 6 orthogonal
//! `marlin.{app,ui,gate,plugin,device,projection}.v1` gRPC services over HTTP/2
//! (loopback sidecar plaintext with ephemeral Bearer token, or TLS 1.3 via
//! `MARLIN_BRIDGE_TLS_CERT` + `MARLIN_BRIDGE_TLS_KEY`).
//!
//! Set `MARLIN_BRIDGE_REAL_SESSION=1` to co-host the full durable `AppServer`
//! (`SessionBinding<S>` + `ConversationJournal` + deterministic local
//! multi-chunk `ModelStreamingGateway`) alongside `MyGoBridgeHost`'s five UI,
//! Gate, Plugin, Device, and Projection services on the same HTTP/2 listener.
//!
//! When built with `--features turso-host`, set `MARLIN_BRIDGE_TURSO_PATH` to
//! persist sessions, checkpoints, and cancellation receipts to a local Turso
//! SQLite database that survives full process restarts.

use super::{
    config as mygo_host_config,
    session_host::{
        DeterministicLocalGateway, HostSessionLookupRequest, MyGoHostError, ResidentSessionTable,
        lookup_host_session,
    },
};

use std::{
    collections::BTreeMap,
    env,
    io::{self, Write},
    sync::Arc,
    time::Duration,
};

use crate::{
    AppServer, CompositeAtomicEffectConfig, CompositeAtomicEffectExecutor, TaskActorControlPlane,
    TaskActorPersistenceHandle,
    ui_grpc::{DispatchedUiCommand, MyGoBridgeHost},
    wire::marlin::{
        gate::v1::{GateKind, PendingGate},
        projection::v1::GraphRecordView,
        ui::v1::{UiCommand, UiKeyBinding, UiTransient},
    },
};
use marlin_agent_kernel::{
    ExecutionCircuitBreaker, GovernanceAdmissionGate, GovernedSubjectName, ToolBudgetUnits,
};
use marlin_agent_protocol::ModelEndpoint;
use marlin_agent_runtime::{
    RuntimeTask, TokioAgentRuntime,
    plugin::{PublisherId, ReleaseTrust},
};
use marlin_agent_storage::{AgentId, InMemoryAgentStorage, ProjectId, SessionEventStore};
#[cfg(feature = "turso-host")]
use marlin_agent_storage::{
    TursoAgentStorage, TursoAgentStorageConfig, TursoBatchTransactionMode, TursoOptimizationProfile,
};
use marlin_agent_stream::ModelStreamingGateway;
use tokio::{net::TcpListener, sync::Mutex};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::{Server, server::Router};

fn build_real_session_router<S>(
    storage: S,
    builder: Server,
    host: MyGoBridgeHost,
    expected_header: Option<Arc<str>>,
    model_endpoint: ModelEndpoint,
    gateway: Arc<dyn ModelStreamingGateway>,
) -> Result<Router, MyGoHostError>
where
    S: SessionEventStore + Clone + 'static,
{
    let project = ProjectId::new("default")?;
    let agent = AgentId::new("assistant")?;
    let bindings = Arc::new(Mutex::new(ResidentSessionTable::<S>::new()));
    let app_server = AppServer::new(model_endpoint, gateway, move |meta| {
        MyGoBridgeHost::check_bearer_header(meta, expected_header.as_deref())
    })?
    .with_task_actors(host.task_actors().clone())
    .with_session_lookup(move |_metadata, id, mode| {
        let bindings = Arc::clone(&bindings);
        let request = HostSessionLookupRequest {
            storage: storage.clone(),
            project: project.clone(),
            agent: agent.clone(),
            id,
            mode,
        };
        async move { lookup_host_session(&bindings, request).await }
    });
    Ok(app_server.into_ui_router_on(builder, host))
}

fn decode_hex_32(hex: &str) -> Result<[u8; 32], String> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        return Err(format!("expected 64 hex chars, got {}", trimmed.len()));
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let byte = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16)
            .map_err(|e| format!("invalid hex at {i}: {e}"))?;
        *slot = byte;
    }
    Ok(out)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

/// Processes dispatched UI hot-swap commands (`model.select`, `thinking.set`)
/// without silently exiting on `broadcast::error::RecvError::Lagged` (SM5c).
pub async fn run_ui_command_router_loop(
    mut cmd_rx: tokio::sync::broadcast::Receiver<DispatchedUiCommand>,
    router_ref: Arc<mygo_host_config::HotSwappableModelGateway>,
    host_for_cmds: MyGoBridgeHost,
) {
    loop {
        match cmd_rx.recv().await {
            Ok(ev) => apply_ui_hot_swap_command(ev.command.trim(), &router_ref, &host_for_cmds),
            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                eprintln!(
                    "marlin-mygo-host: ui command router lagged by {skipped} events; continuing live hot-swap subscription"
                );
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    }
}

fn apply_ui_hot_swap_command(
    cmd: &str,
    router_ref: &mygo_host_config::HotSwappableModelGateway,
    host_for_cmds: &MyGoBridgeHost,
) {
    if let Some(alias) = cmd.strip_prefix("model.select ") {
        if let Some(new_label) = router_ref.select_alias(alias.trim()) {
            host_for_cmds.set_model_label(new_label.clone());
            eprintln!("marlin-mygo-host: hot-switched active LLM route -> {new_label}");
        }
        return;
    }
    if let Some(mode) = cmd.strip_prefix("thinking.set ") {
        let enabled = matches!(
            mode.trim().to_ascii_lowercase().as_str(),
            "on" | "true" | "1" | "enabled"
        );
        router_ref.set_thinking(enabled);
        eprintln!(
            "marlin-mygo-host: updated Deep Think reasoning -> {}",
            if enabled { "on" } else { "off" }
        );
    }
}

/// Authoritative UI surface bundle projected from Gerbil Scheme over native C-ABI FFI.
#[derive(Clone, Debug, Default)]
pub struct SchemeUiSurfaceBundle {
    pub commands: Vec<UiCommand>,
    pub keymap: Vec<UiKeyBinding>,
    pub transients: Vec<UiTransient>,
    pub mode_records: Vec<GraphRecordView>,
}

/// Runs the `marlin-mygo-host` HTTP/2 gRPC authority daemon without embedded Scheme projection.
pub async fn run_mygo_host_cli() -> Result<(), MyGoHostError> {
    run_mygo_host_with_scheme_surface(None).await
}

/// Runs the HTTP/2 gRPC authority daemon with an optional native Gerbil Scheme UI surface bundle.
pub async fn run_mygo_host_with_scheme_surface(
    scheme_surface: Option<SchemeUiSurfaceBundle>,
) -> Result<(), MyGoHostError> {
    run_mygo_host_with_ready_hook(scheme_surface, None).await
}

struct PreparedHostState {
    host: MyGoBridgeHost,
    host_for_hook: MyGoBridgeHost,
    expected_header: Option<Arc<str>>,
    shared_governance_gate: Arc<GovernanceAdmissionGate>,
    host_gov_actor: GovernedSubjectName,
}

struct PreparedRouter {
    router: Router,
    persistence_handle: Option<TaskActorPersistenceHandle>,
    cmd_router_handle: Option<RuntimeTask<()>>,
}

/// Runs the HTTP/2 gRPC authority daemon and notifies `on_host_ready` with a cloned
/// `MyGoBridgeHost` handle right before printing `READY`, enabling non-blocking
/// background/main-thread Scheme C-ABI FFI surface projection with instant gRPC boot.
pub async fn run_mygo_host_with_ready_hook(
    scheme_surface: Option<SchemeUiSurfaceBundle>,
    on_host_ready: Option<std::sync::mpsc::Sender<MyGoBridgeHost>>,
) -> Result<(), MyGoHostError> {
    let bind_addr = env::var("MARLIN_BRIDGE_ADDR").unwrap_or_else(|_| "127.0.0.1:0".to_owned());
    let real_session =
        env::var("MARLIN_BRIDGE_REAL_SESSION").unwrap_or_else(|_| "0".to_owned()) == "1";
    let (host_runtime, _events) = TokioAgentRuntime::new(16);

    let state = prepare_mygo_host_state(&bind_addr, scheme_surface)?;
    let host_for_hook = state.host_for_hook.clone();
    let prepared = prepare_mygo_router(&host_runtime, state, real_session).await?;
    serve_prepared_mygo_host(&bind_addr, host_for_hook, on_host_ready, prepared).await
}

async fn prepare_mygo_router(
    host_runtime: &TokioAgentRuntime,
    state: PreparedHostState,
    real_session: bool,
) -> Result<PreparedRouter, MyGoHostError> {
    let mut builder = build_mygo_tls_server()?;
    if real_session {
        return prepare_real_session_router(host_runtime, builder, state).await;
    }
    Ok(PreparedRouter {
        router: state
            .host
            .attach_ui_services(builder.add_service(state.host.app_service())),
        persistence_handle: None,
        cmd_router_handle: None,
    })
}

async fn serve_prepared_mygo_host(
    bind_addr: &str,
    host_for_hook: MyGoBridgeHost,
    on_host_ready: Option<std::sync::mpsc::Sender<MyGoBridgeHost>>,
    prepared: PreparedRouter,
) -> Result<(), MyGoHostError> {
    let listener = TcpListener::bind(bind_addr).await?;
    let local_addr = listener.local_addr()?;

    if let Some(tx) = on_host_ready {
        let _ = tx.send(host_for_hook);
    }

    println!("READY {local_addr}");
    io::stdout().flush()?;

    prepared
        .router
        .serve_with_incoming_shutdown(TcpListenerStream::new(listener), shutdown_signal())
        .await?;
    if let Some(handle) = prepared.cmd_router_handle {
        handle.abort();
        let _ = handle.join().await;
    }
    if let Some(handle) = prepared.persistence_handle {
        handle.flush_and_stop().await?;
    }
    Ok(())
}

fn prepare_mygo_host_state(
    bind_addr: &str,
    scheme_surface: Option<SchemeUiSurfaceBundle>,
) -> Result<PreparedHostState, MyGoHostError> {
    let expected_header =
        MyGoBridgeHost::resolve_bridge_auth_header(bind_addr, env::var("MARLIN_BRIDGE_TOKEN"))?;
    let publisher_id =
        env::var("MARLIN_BRIDGE_PUBLISHER").unwrap_or_else(|_| "tao3k.official".to_owned());

    let mut keys = BTreeMap::new();
    if let Ok(pub_hex) = env::var("MARLIN_BRIDGE_PUBKEY_HEX")
        && !pub_hex.trim().is_empty()
    {
        let pub_bytes = decode_hex_32(&pub_hex)?;
        let publisher = PublisherId::try_from(publisher_id)
            .map_err(|err| MyGoHostError::Config(err.to_string()))?;
        keys.insert(publisher, pub_bytes);
    }

    let bridge_header = expected_header.clone();
    let shared_breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(4096)));
    let shared_governance_gate = Arc::new(GovernanceAdmissionGate::new(shared_breaker));
    let host_gov_actor = GovernedSubjectName::new("marlin-mygo-host")
        .map_err(|err| MyGoHostError::Config(err.to_string()))?;
    let mut host = MyGoBridgeHost::new(ReleaseTrust::new(keys), move |meta| {
        MyGoBridgeHost::check_bearer_header(meta, bridge_header.as_deref())
    })
    .with_governance_gate(Arc::clone(&shared_governance_gate));

    if let Some(surface) = scheme_surface {
        host = host
            .with_scheme_ui_surface(surface.commands, surface.keymap, surface.transients)
            .with_scheme_mode_records(surface.mode_records);
    }
    let host_for_hook = host.clone();

    let ws_root = env::var("MARLIN_BRIDGE_WORKSPACE_ROOT")
        .ok()
        .map(|s| std::path::PathBuf::from(s.trim()))
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")));
    host = host.with_magit_workspace(ws_root.clone());

    if env::var("MARLIN_BRIDGE_DISABLE_WORKSPACE_SEARCH")
        .unwrap_or_else(|_| "0".to_owned())
        != "1"
    {
        let helm_bridge = mygo_host_config::WorkspaceHelmSearchBridge::spawn_background(ws_root);
        host = host.with_fallback_bridge(Arc::new(helm_bridge));
    }

    if env::var("MARLIN_BRIDGE_SEED_DEMO_GATE").unwrap_or_else(|_| "1".to_owned()) != "0" {
        let gate_id = env::var("MARLIN_BRIDGE_GATE_ID").unwrap_or_else(|_| "gate-e2e-1".to_owned());
        host.enqueue_pending_gate(PendingGate {
            gate_id,
            kind: GateKind::DeviceCapability as i32,
            turn: None,
            call_id: Some("call-e2e-1".to_owned()),
            tool_or_node_name: "device.ios.notify.send".to_owned(),
            prompt: "Approve device notification delivery on iPhone?".to_owned(),
            details_heading: "platform.ios Notifications".to_owned(),
            choices: Vec::new(),
            card: None,
            created_at_unix_ms: 1,
            expires_at_unix_ms: None,
        });
    }

    Ok(PreparedHostState {
        host,
        host_for_hook,
        expected_header,
        shared_governance_gate,
        host_gov_actor,
    })
}

fn build_mygo_tls_server() -> Result<Server, MyGoHostError> {
    let cert_env = env::var("MARLIN_BRIDGE_TLS_CERT").ok();
    let key_env = env::var("MARLIN_BRIDGE_TLS_KEY").ok();
    let mut builder = Server::builder();
    if let Some(tls_cfg) =
        mygo_host_config::load_bridge_tls_config(cert_env.as_deref(), key_env.as_deref())?
    {
        builder = builder.tls_config(tls_cfg)?;
    }
    Ok(builder)
}

async fn prepare_real_session_router(
    host_runtime: &TokioAgentRuntime,
    builder: Server,
    state: PreparedHostState,
) -> Result<PreparedRouter, MyGoHostError> {
    let delay_env = env::var("MARLIN_BRIDGE_CHUNK_DELAY_MS").ok();
    let chunk_delay = mygo_host_config::parse_bounded_chunk_delay_ms(delay_env.as_deref())?;
    let (model_endpoint, active_gateway, cmd_router_handle) =
        resolve_active_model_gateway(host_runtime, &state.host, chunk_delay)?;
    let turso_path = env::var("MARLIN_BRIDGE_TURSO_PATH")
        .ok()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty());

    if let Some(path) = turso_path {
        prepare_turso_session_router(
            path,
            builder,
            state,
            chunk_delay,
            model_endpoint,
            active_gateway,
            cmd_router_handle,
        )
        .await
    } else {
        let storage = InMemoryAgentStorage::default();
        let task_actors = TaskActorControlPlane::new().with_governance_gate(
            Arc::clone(&state.shared_governance_gate),
            state.host_gov_actor.clone(),
        );
        let atomic_exec = Arc::new(
            CompositeAtomicEffectExecutor::new(CompositeAtomicEffectConfig {
                storage: storage.clone(),
                gateway: DeterministicLocalGateway { chunk_delay },
                project_id: ProjectId::new("default")?,
                session_id: marlin_agent_storage::SessionId::new("marlin-mygo-atomic-pump")?,
                agent_id: AgentId::new("marlin-mygo-host")?,
            })
            .with_governance_gate(
                Arc::clone(&state.shared_governance_gate),
                state.host_gov_actor,
                None,
            ),
        );
        let host = state
            .host
            .with_governance_gate(state.shared_governance_gate)
            .with_task_actors(task_actors)
            .with_atomic_executor(atomic_exec);
        let router = build_real_session_router(
            storage,
            builder,
            host,
            state.expected_header,
            model_endpoint,
            active_gateway,
        )?;
        Ok(PreparedRouter {
            router,
            persistence_handle: None,
            cmd_router_handle,
        })
    }
}

fn resolve_active_model_gateway(
    host_runtime: &TokioAgentRuntime,
    host: &MyGoBridgeHost,
    chunk_delay: Duration,
) -> Result<(ModelEndpoint, Arc<dyn ModelStreamingGateway>, Option<RuntimeTask<()>>), MyGoHostError>
{
    match mygo_host_config::load_live_gateway_from_env() {
        Ok(Some(live)) => {
            eprintln!(
                "marlin-mygo-host: live hot-swappable LLM gateway enabled ({}; routes={:?})",
                live.label,
                live.router.available_aliases()
            );
            host.set_model_label(live.label);
            let router_ref = Arc::clone(&live.router);
            let cmd_rx = host.subscribe_dispatched_ui_commands();
            let host_for_cmds = host.clone();
            let handle = host_runtime.spawn(run_ui_command_router_loop(
                cmd_rx,
                router_ref,
                host_for_cmds,
            ));
            Ok((live.endpoint, live.gateway, Some(handle)))
        }
        Ok(None) => Ok((
            ModelEndpoint::new("openai", "gpt-marlin-local"),
            Arc::new(DeterministicLocalGateway { chunk_delay }),
            None,
        )),
        Err(err) => Err(MyGoHostError::Config(format!(
            "marlin-mygo-host: configured live TOML gateway failed to load (refusing silent local fallback): {err}"
        ))),
    }
}

async fn prepare_turso_session_router(
    path: String,
    builder: Server,
    state: PreparedHostState,
    chunk_delay: Duration,
    model_endpoint: ModelEndpoint,
    active_gateway: Arc<dyn ModelStreamingGateway>,
    cmd_router_handle: Option<RuntimeTask<()>>,
) -> Result<PreparedRouter, MyGoHostError> {
    #[cfg(feature = "turso-host")]
    {
        let storage = TursoAgentStorage::open_local(TursoAgentStorageConfig {
            path: std::path::PathBuf::from(path),
            optimization_profile: TursoOptimizationProfile::AsyncIoOnlyCompatibility,
            batch_transaction_mode: TursoBatchTransactionMode::Immediate,
        })
        .await?;
        let task_project = ProjectId::new("default")?;
        let task_pointer =
            marlin_agent_storage::ArtifactPointerKey::new("pointer:graph-engine:task-actors")?;
        let task_agent = AgentId::new("marlin-mygo-host")?;
        let task_actors =
            TaskActorControlPlane::rehydrate_or_new(&storage, &task_project, &task_pointer)
                .await?
                .with_governance_gate(
                    Arc::clone(&state.shared_governance_gate),
                    state.host_gov_actor.clone(),
                );
        let atomic_exec = Arc::new(
            CompositeAtomicEffectExecutor::new(CompositeAtomicEffectConfig {
                storage: storage.clone(),
                gateway: DeterministicLocalGateway { chunk_delay },
                project_id: task_project.clone(),
                session_id: marlin_agent_storage::SessionId::new("marlin-mygo-atomic-pump")?,
                agent_id: task_agent.clone(),
            })
            .with_governance_gate(
                Arc::clone(&state.shared_governance_gate),
                state.host_gov_actor,
                None,
            ),
        );
        let persistence_handle = Some(task_actors.spawn_storage_persistence_loop(
            storage.clone(),
            task_project,
            task_pointer,
            task_agent,
        ));
        let host = state
            .host
            .with_governance_gate(state.shared_governance_gate)
            .with_task_actors(task_actors)
            .with_atomic_executor(atomic_exec);
        let router = build_real_session_router(
            storage,
            builder,
            host,
            state.expected_header,
            model_endpoint,
            active_gateway,
        )?;
        Ok(PreparedRouter {
            router,
            persistence_handle,
            cmd_router_handle,
        })
    }
    #[cfg(not(feature = "turso-host"))]
    {
        let _ = (
            path,
            builder,
            state,
            chunk_delay,
            model_endpoint,
            active_gateway,
            cmd_router_handle,
        );
        Err(MyGoHostError::Config(
            "MARLIN_BRIDGE_TURSO_PATH requires building marlin-mygo-host with --features turso-host"
                .to_owned(),
        ))
    }
}

