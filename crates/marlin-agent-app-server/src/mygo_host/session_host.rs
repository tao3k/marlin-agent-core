// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Session hosting primitives for `marlin-mygo-host`: typed startup errors,
//! deterministic local streaming gateway, bounded LRU resident session table,
//! and durable session admission/rehydration.

use std::{collections::BTreeMap, fmt, io, time::Duration};

use crate::{SessionBinding, SessionOpen};
use marlin_agent_protocol::{
    ModelGateway, ModelGatewayCompletionChoice, ModelGatewayCompletionResponse, ModelGatewayFuture,
    ModelGatewayRequest, ModelGatewayResult, ModelGatewayTransport, assistant_gateway_message,
};
use marlin_agent_runtime::{TokioAgentRuntime, TokioAgentRuntimeBuildRequest};
use marlin_agent_sessions::{AgentSessionContext, ContextVisibility};
use marlin_agent_storage::{
    AgentId, EventId, ProjectId, SessionEventPageRequest, SessionEventRecord, SessionEventStore,
    StorageError, StoragePageLimit, TurnId,
};
use marlin_agent_stream::{
    ModelGatewayEventStream, ModelStreamChunk, ModelStreamEvent, ModelStreamingGateway,
};
use tokio::sync::Mutex;
use tonic::Status;

const HOLD_AFTER_CHUNK1_PREFIX: &str = "[hold-after-chunk-1]";
const ADMISSION_TURN_ID: &str = "app-session";
const ADMISSION_EVENT_ID: &str = "admitted";
const ADMISSION_EVENT_KIND: &str = "marlin.mygo.session.admitted.v1";

/// Crate-owned typed error boundary for `marlin-mygo-host` startup, configuration, and runtime execution.
#[derive(Debug)]
pub enum MyGoHostError {
    Io(io::Error),
    Transport(tonic::transport::Error),
    Config(String),
    Storage(StorageError),
    TaskActor(marlin_agent_runtime::TaskActorRuntimeError),
    EndpointContract(marlin_agent_protocol::ModelEndpointContractError),
}

impl fmt::Display for MyGoHostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "mygo host I/O error: {err}"),
            Self::Transport(err) => write!(f, "mygo host transport error: {err}"),
            Self::Config(msg) => write!(f, "{msg}"),
            Self::Storage(err) => write!(f, "mygo host storage error: {err}"),
            Self::TaskActor(err) => write!(f, "mygo host task-actor error: {err}"),
            Self::EndpointContract(err) => write!(f, "mygo host model endpoint error: {err}"),
        }
    }
}

impl std::error::Error for MyGoHostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Transport(err) => Some(err),
            Self::Storage(err) => Some(err),
            Self::TaskActor(err) => Some(err),
            Self::EndpointContract(err) => Some(err),
            Self::Config(_) => None,
        }
    }
}

impl From<io::Error> for MyGoHostError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<tonic::transport::Error> for MyGoHostError {
    fn from(err: tonic::transport::Error) -> Self {
        Self::Transport(err)
    }
}

impl From<StorageError> for MyGoHostError {
    fn from(err: StorageError) -> Self {
        Self::Storage(err)
    }
}

impl From<marlin_agent_runtime::TaskActorRuntimeError> for MyGoHostError {
    fn from(err: marlin_agent_runtime::TaskActorRuntimeError) -> Self {
        Self::TaskActor(err)
    }
}

impl From<marlin_agent_protocol::ModelEndpointContractError> for MyGoHostError {
    fn from(err: marlin_agent_protocol::ModelEndpointContractError) -> Self {
        Self::EndpointContract(err)
    }
}

impl From<String> for MyGoHostError {
    fn from(msg: String) -> Self {
        Self::Config(msg)
    }
}

impl From<&str> for MyGoHostError {
    fn from(msg: &str) -> Self {
        Self::Config(msg.to_owned())
    }
}

/// Deterministic local multi-chunk streaming gateway used when
/// `MARLIN_BRIDGE_REAL_SESSION=1` is enabled without any live external LLM calls.
/// Prompts prefixed with `[hold-after-chunk-1]` emit chunk 1 durably and then
/// wait deterministically so callers can exercise authoritative cancellation.
#[derive(Clone, Copy)]
pub struct DeterministicLocalGateway {
    pub chunk_delay: Duration,
}

impl ModelGateway for DeterministicLocalGateway {
    fn complete(
        &self,
        request: ModelGatewayRequest,
    ) -> ModelGatewayFuture<ModelGatewayResult<ModelGatewayCompletionResponse>> {
        let prompt = request
            .messages()
            .last()
            .map(|msg| msg.content.clone())
            .unwrap_or_default();
        Box::pin(async move {
            let reply =
                format!("[marlin-core] processed \"{prompt}\" via durable ConversationJournal.");
            Ok(ModelGatewayCompletionResponse::new(
                "marlin-local-deterministic",
                "gpt-marlin-local",
                vec![ModelGatewayCompletionChoice::new(
                    0,
                    assistant_gateway_message(reply),
                    None,
                )],
            ))
        })
    }
}

impl ModelStreamingGateway for DeterministicLocalGateway {
    fn stream(
        &self,
        request: ModelGatewayRequest,
    ) -> ModelGatewayFuture<ModelGatewayResult<ModelGatewayEventStream>> {
        let prompt = request
            .messages()
            .last()
            .map(|msg| msg.content.clone())
            .unwrap_or_default();
        let hold_after_first = prompt.starts_with(HOLD_AFTER_CHUNK1_PREFIX);
        let delay = self.chunk_delay;
        Box::pin(async move {
            let chunk1 = "[marlin-core] ".to_owned();
            let chunk2 = format!("processed \"{prompt}\" ");
            let chunk3 = "via durable ConversationJournal.".to_owned();
            let full_reply = format!("{chunk1}{chunk2}{chunk3}");
            let stream = async_stream::try_stream! {
                yield ModelStreamEvent::Started {
                    transport: ModelGatewayTransport::Sse,
                };
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                yield ModelStreamEvent::Chunk(ModelStreamChunk::new(1, chunk1));
                if hold_after_first {
                    tokio::time::sleep(Duration::from_secs(15)).await;
                } else if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                yield ModelStreamEvent::Chunk(ModelStreamChunk::new(2, chunk2));
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                yield ModelStreamEvent::Chunk(ModelStreamChunk::new(3, chunk3));
                yield ModelStreamEvent::Completed {
                    response: ModelGatewayCompletionResponse::new(
                        "marlin-local-deterministic",
                        "gpt-marlin-local",
                        vec![ModelGatewayCompletionChoice::new(
                            0,
                            assistant_gateway_message(full_reply),
                            None,
                        )],
                    ),
                };
            };
            Ok(Box::pin(stream) as ModelGatewayEventStream)
        })
    }
}

/// Maximum number of active `SessionBinding` entries retained in memory before LRU eviction.
pub const MAX_RESIDENT_SESSIONS: usize = 64;

/// Bounded LRU cache of resident `SessionBinding<S>` handles refining
/// `BoundedProjectionEviction` (SM3c). Durable session admissions live in `S`,
/// so evicting an idle resident runtime never loses session state and prevents
/// permanent 64-slot host lockout.
pub struct ResidentSessionTable<S> {
    entries: BTreeMap<String, SessionBinding<S>>,
    lru_order: std::collections::VecDeque<String>,
}

impl<S> Default for ResidentSessionTable<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> ResidentSessionTable<S> {
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            lru_order: std::collections::VecDeque::with_capacity(MAX_RESIDENT_SESSIONS),
        }
    }

    fn contains_key(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn get_and_touch(&mut self, id: &str) -> Option<SessionBinding<S>>
    where
        S: Clone,
    {
        let binding = self.entries.get(id)?.clone();
        self.touch_lru(id);
        Some(binding)
    }

    fn insert_bounded(&mut self, id: String, binding: SessionBinding<S>) {
        if self.entries.contains_key(&id) {
            self.touch_lru(&id);
        } else {
            while self.entries.len() >= MAX_RESIDENT_SESSIONS {
                if let Some(oldest) = self.lru_order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    let _ = self.entries.pop_first();
                }
            }
            self.lru_order.push_back(id.clone());
        }
        self.entries.insert(id, binding);
    }

    fn touch_lru(&mut self, id: &str) {
        if let Some(pos) = self.lru_order.iter().position(|k| k == id) {
            self.lru_order.remove(pos);
        }
        self.lru_order.push_back(id.to_owned());
    }
}

/// Named request for [`lookup_host_session`].
pub struct HostSessionLookupRequest<S> {
    pub storage: S,
    pub project: ProjectId,
    pub agent: AgentId,
    pub id: marlin_agent_storage::SessionId,
    pub mode: SessionOpen,
}

/// Resolves, creates, or rehydrates a `SessionBinding` from the bounded LRU table.
pub async fn lookup_host_session<S>(
    bindings: &Mutex<ResidentSessionTable<S>>,
    request: HostSessionLookupRequest<S>,
) -> Result<SessionBinding<S>, Status>
where
    S: SessionEventStore + Clone + 'static,
{
    let HostSessionLookupRequest {
        storage,
        project,
        agent,
        id,
        mode,
    } = request;
    let mut guard = bindings.lock().await;
    match mode {
        SessionOpen::Create => {
            if guard.contains_key(id.as_str()) {
                return Err(Status::already_exists("session already exists"));
            }
            storage
                .append_session_event(SessionEventRecord {
                    project_id: project.clone(),
                    session_id: id.clone(),
                    agent_id: agent.clone(),
                    turn_id: TurnId::new(ADMISSION_TURN_ID)
                        .map_err(|_| Status::internal("invalid admission turn id"))?,
                    event_id: EventId::new(ADMISSION_EVENT_ID)
                        .map_err(|_| Status::internal("invalid admission event id"))?,
                    event_kind: marlin_agent_storage::SessionEventKind::new(ADMISSION_EVENT_KIND)
                        .map_err(|_| Status::internal("invalid admission event kind"))?,
                    causality_parent_event_id: None,
                    body: b"admitted".to_vec(),
                    created_at_unix_ms: 0,
                })
                .await
                .map_err(|error| match error {
                    StorageError::DuplicateSessionEvent { .. } => {
                        Status::already_exists("session already exists")
                    }
                    _ => Status::internal("failed to persist session admission"),
                })?;
            let (runtime, _events) = TokioAgentRuntime::from_build_request(
                TokioAgentRuntimeBuildRequest::runtime_root(16).with_session(
                    AgentSessionContext::root(
                        id.as_str(),
                        ContextVisibility::default_runtime(),
                    ),
                ),
            );
            let binding = SessionBinding::new(storage, project, agent, runtime)
                .map_err(|_| Status::internal("failed to bind session runtime"))?;
            guard.insert_bounded(id.as_str().to_owned(), binding.clone());
            Ok(binding)
        }
        SessionOpen::Existing => {
            if let Some(existing) = guard.get_and_touch(id.as_str()) {
                return Ok(existing);
            }
            let page = storage
                .list_session_events_page(SessionEventPageRequest::new(
                    project.clone(),
                    id.clone(),
                    StoragePageLimit::new(1).expect("page limit 1 is valid"),
                ))
                .await
                .map_err(|_| Status::internal("failed to query session storage"))?;
            if page.items.is_empty() {
                return Err(Status::not_found("session not opened"));
            }
            let (runtime, _events) = TokioAgentRuntime::from_build_request(
                TokioAgentRuntimeBuildRequest::runtime_root(16).with_session(
                    AgentSessionContext::root(
                        id.as_str(),
                        ContextVisibility::default_runtime(),
                    ),
                ),
            );
            let binding = SessionBinding::new(storage, project, agent, runtime)
                .map_err(|_| Status::internal("failed to rehydrate session runtime"))?;
            guard.insert_bounded(id.as_str().to_owned(), binding.clone());
            Ok(binding)
        }
    }
}
