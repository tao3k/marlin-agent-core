// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Model-turn Graph-Loop node executor and bounded streaming retry helpers.

use std::sync::Arc;
use std::time::Instant;

use marlin_agent_kernel::GraphNodeExecutor;
use marlin_agent_protocol::{
    GraphNodeExecutionReceipt, GraphNodeInvocation, ModelEndpoint, ModelGatewayCompletionChoice,
    ModelGatewayCompletionOptions, ModelGatewayError, ModelGatewayMessageRole, ModelGatewayRequest,
    user_gateway_message,
};
use marlin_agent_runtime::{RuntimeContext, RuntimeEvent, RuntimeFuture};
use marlin_agent_stream::{ModelStreamEvent, ModelStreamingGateway};
use tokio::sync::Mutex as AsyncMutex;
use tokio_stream::StreamExt;

use super::types::{HuntingGraphLoopState, PendingGraphToolNode};
use crate::live_weaver::runner::{TrajectoryEventKind, TurnTelemetry};
use crate::live_weaver::scheme_bridge::HarnessSchemeBridge;

pub(super) struct WeaverModelGraphNodeExecutor<G: ModelStreamingGateway> {
    pub(super) endpoint: ModelEndpoint,
    pub(super) gateway: Arc<G>,
    pub(super) tool_options: ModelGatewayCompletionOptions,
    pub(super) scheme_bridge: HarnessSchemeBridge,
    pub(super) state: Arc<AsyncMutex<HuntingGraphLoopState>>,
}

impl<G: ModelStreamingGateway> Clone for WeaverModelGraphNodeExecutor<G> {
    fn clone(&self) -> Self {
        Self {
            endpoint: self.endpoint.clone(),
            gateway: Arc::clone(&self.gateway),
            tool_options: self.tool_options.clone(),
            scheme_bridge: self.scheme_bridge.clone(),
            state: Arc::clone(&self.state),
        }
    }
}

impl<G: ModelStreamingGateway> GraphNodeExecutor for WeaverModelGraphNodeExecutor<G> {
    fn execute_node(
        &self,
        invocation: GraphNodeInvocation,
        context: RuntimeContext,
    ) -> RuntimeFuture<GraphNodeExecutionReceipt> {
        let endpoint = self.endpoint.clone();
        let gateway = Arc::clone(&self.gateway);
        let tool_options = self.tool_options.clone();
        let scheme_bridge = self.scheme_bridge.clone();
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            let (round, request, is_final_safety_cap) = {
                let mut st = state.lock().await;
                if !st.round_events.is_empty() {
                    let prev = std::mem::take(&mut st.round_events);
                    st.last_frontier = prev;
                }
                if let Some(driver) = st.org_driver.as_mut() {
                    match driver.maybe_advance_frontier(&scheme_bridge) {
                        Ok(Some(org_update)) => {
                            st.messages.push(user_gateway_message(org_update));
                        }
                        Ok(None) => {}
                        Err(err) => {
                            let msg = format!("Scheme OrgContextSession solve failed: {err}");
                            st.aborted_reason = Some(msg.clone());
                            return GraphNodeExecutionReceipt::failed(
                                invocation.node_id,
                                invocation.executor,
                                vec![msg],
                            );
                        }
                    }
                }
                let round = st.next_round;
                st.next_round += 1;
                let is_final_safety_cap =
                    st.max_iterations > 1 && round >= st.max_iterations && !st.tool_calls.is_empty();
                if is_final_safety_cap {
                    st.messages.push(user_gateway_message(
                        "Safety iteration ceiling reached (tools disabled). Write your concise, verified Markdown report directly from all evidence gathered so far.",
                    ));
                }
                let req = if is_final_safety_cap {
                    ModelGatewayRequest::new(endpoint.clone(), st.messages.clone())
                } else {
                    ModelGatewayRequest::new(endpoint.clone(), st.messages.clone())
                        .with_options(tool_options.clone())
                };
                (round, req, is_final_safety_cap)
            };

            let turn_started = Instant::now();
            let stream_res = collect_streaming_turn_with_retry(
                gateway.as_ref(),
                request,
                round,
            )
            .await;
            let turn_ms = u64::try_from(turn_started.elapsed().as_millis()).unwrap_or(u64::MAX);

            let (mut text, mut thinking, mut choice_opt, mut tool_requested) = match stream_res {
                Ok(v) => v,
                Err(err) => {
                    let mut st = state.lock().await;
                    st.aborted_reason = Some(format!("graph iteration {round} gateway error: {err}"));
                    return GraphNodeExecutionReceipt::failed(
                        invocation.node_id,
                        invocation.executor,
                        vec![format!("weaver gateway error: {err}")],
                    );
                }
            };
            // Recover once when a reasoning model exhausts max_tokens during thinking
            // before emitting its tool call or text answer.
            if !is_final_safety_cap
                && !tool_requested
                && let Some(ref c) = choice_opt
                && c.finish_reason.as_deref() == Some("max_tokens")
                && c.message.tool_calls.is_empty()
                && text.trim().is_empty()
                && c.message.content.trim().is_empty()
            {
                eprintln!(
                    "[graph-loop] round={round} exhausted max_tokens during thinking (thinking_bytes={}); retrying once with concise-reasoning nudge",
                    thinking.len()
                );
                let mut retry_msgs = { state.lock().await.messages.clone() };
                retry_msgs.push(user_gateway_message(
                    "Your previous thinking hit max_tokens before emitting a tool call. Keep your reasoning brief (<= 300 words) and immediately emit your next tool call now.",
                ));
                let retry_req = ModelGatewayRequest::new(endpoint.clone(), retry_msgs)
                    .with_options(tool_options.clone());
                if let Ok((r_text, r_thinking, r_choice, r_tool_req)) =
                    collect_streaming_turn_with_retry(gateway.as_ref(), retry_req, round).await
                    && r_choice.is_some()
                {
                    text = r_text;
                    thinking = r_thinking;
                    choice_opt = r_choice;
                    tool_requested = r_tool_req;
                }
            }
            let Some(choice) = choice_opt else {
                let mut st = state.lock().await;
                st.aborted_reason = Some(format!(
                    "graph iteration {round} returned no assistant choice"
                ));
                return GraphNodeExecutionReceipt::failed(
                    invocation.node_id,
                    invocation.executor,
                    vec!["empty assistant choice".to_owned()],
                );
            };

            let assistant_msg = choice.message;
            let requested_calls = if is_final_safety_cap {
                Vec::new()
            } else {
                assistant_msg.tool_calls.clone()
            };
            let text_bytes = text.len().max(assistant_msg.content.len());
            eprintln!(
                "[graph-loop] node={} round={} ms={} thinking_bytes={} text_bytes={} tool_calls={} finish={:?}",
                invocation.node_id.as_str(),
                round,
                turn_ms,
                thinking.len(),
                text_bytes,
                requested_calls.len(),
                choice.finish_reason,
            );

            let _ = context
                .emit(RuntimeEvent::new(
                    "marlin.graph.model",
                    format!(
                        "node={} round={} tools={} ms={}",
                        invocation.node_id.as_str(),
                        round,
                        requested_calls.len(),
                        turn_ms
                    ),
                ))
                .await;

            let mut st = state.lock().await;
            st.turns.push(TurnTelemetry {
                round,
                turn_ms,
                thinking_bytes: thinking.len(),
                text_bytes,
                tool_calls: requested_calls.len(),
                finish_reason: choice.finish_reason.clone(),
                thinking_verified: true,
            });
            let parent_frontier = st.last_frontier.clone();
            let turn_ev = st.trajectory.push(
                TrajectoryEventKind::ModelTurnCompleted,
                parent_frontier,
                format!("round={round} tools={}", requested_calls.len()),
            );

            if is_final_safety_cap || (!tool_requested && requested_calls.is_empty()) {
                let mut answer = if assistant_msg.content.is_empty() {
                    text
                } else {
                    assistant_msg.content
                };
                if answer.trim().is_empty() && is_final_safety_cap {
                    let mut retry_msgs = st.messages.clone();
                    retry_msgs.push(user_gateway_message(
                        "Provide your concise final Markdown findings summary in plain text now (no tool calls).",
                    ));
                    drop(st);
                    let retry_req = ModelGatewayRequest::new(endpoint.clone(), retry_msgs);
                    if let Ok((retry_text, _, Some(retry_choice), _)) =
                        collect_streaming_turn(gateway.as_ref(), retry_req).await
                    {
                        answer = if retry_choice.message.content.is_empty() {
                            retry_text
                        } else {
                            retry_choice.message.content
                        };
                    }
                    st = state.lock().await;
                }
                st.final_answer = answer;
                st.pending_tool_order.clear();
                st.pending_tool_nodes.clear();
                if st.final_answer.trim().is_empty() {
                    st.aborted_reason =
                        Some(format!("graph iteration {round} returned empty final answer"));
                    return GraphNodeExecutionReceipt::failed(
                        invocation.node_id,
                        invocation.executor,
                        vec!["empty final answer".to_owned()],
                    );
                }
                st.last_frontier = vec![turn_ev];
                return GraphNodeExecutionReceipt::completed(
                    invocation.node_id,
                    invocation.executor,
                );
            }

            st.messages.push(assistant_msg);
            st.pending_tool_nodes.clear();
            st.pending_tool_order.clear();
            for (idx, call) in requested_calls.into_iter().enumerate() {
                let node_id = format!("tool-r{round}-{idx}");
                st.pending_tool_order.push(node_id.clone());
                st.pending_tool_nodes.insert(
                    node_id,
                    PendingGraphToolNode {
                        round,
                        turn_ev_id: turn_ev.clone(),
                        call,
                    },
                );
            }
            GraphNodeExecutionReceipt::completed(invocation.node_id, invocation.executor)
        })
    }
}


async fn collect_streaming_turn_with_retry<G: ModelStreamingGateway>(
    gateway: &G,
    request: ModelGatewayRequest,
    round: usize,
) -> Result<(String, String, Option<ModelGatewayCompletionChoice>, bool), String> {
    const STREAM_TURN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
    let max_attempts: usize = std::env::var("MARLIN_LIVE_EVAL_STREAM_MAX_ATTEMPTS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .map(|n| n.clamp(1, 15))
        .unwrap_or(5);
    for attempt in 1..=max_attempts {
        let attempt_started = Instant::now();
        match tokio::time::timeout(
            STREAM_TURN_TIMEOUT,
            collect_streaming_turn(gateway, request.clone()),
        )
        .await
        {
            Ok(Ok(result)) => return Ok(result),
            Ok(Err(err)) if attempt < max_attempts => {
                let elapsed_ms =
                    u64::try_from(attempt_started.elapsed().as_millis()).unwrap_or(u64::MAX);
                let backoff = std::time::Duration::from_secs((attempt * 2).min(5) as u64);
                let msg_summary: Vec<String> = request
                    .messages()
                    .iter()
                    .map(|m| format!("{:?}:{}B(tc={})", m.role, m.content.len(), m.tool_calls.len()))
                    .collect();
                eprintln!(
                    "[graph-loop] round={round} attempt={attempt}/{max_attempts} stream error after {elapsed_ms}ms ({err}) msgs={msg_summary:?}; retrying after {}s",
                    backoff.as_secs()
                );
                tokio::time::sleep(backoff).await;
            }
            Ok(Err(err)) => return Err(err.to_string()),
            Err(_) if attempt < max_attempts => {
                let backoff = std::time::Duration::from_secs((attempt * 2).min(5) as u64);
                eprintln!(
                    "[graph-loop] round={round} attempt={attempt}/{max_attempts} stream timed out after {}s; retrying after {}s",
                    STREAM_TURN_TIMEOUT.as_secs(),
                    backoff.as_secs()
                );
                tokio::time::sleep(backoff).await;
            }
            Err(_) => {
                return Err(format!(
                    "streaming turn timed out after {}s across {max_attempts} attempts",
                    STREAM_TURN_TIMEOUT.as_secs()
                ));
            }
        }
    }
    unreachable!("retry loop always returns on final attempt")
}

async fn collect_streaming_turn<G: ModelStreamingGateway>(
    gateway: &G,
    request: ModelGatewayRequest,
) -> Result<(String, String, Option<ModelGatewayCompletionChoice>, bool), ModelGatewayError> {
    let mut stream = gateway.stream(request).await?;
    let mut text = String::new();
    let mut thinking = String::new();
    let mut terminal_choice = None;
    let mut tool_requested = false;
    while let Some(item) = stream.next().await {
        match item? {
            ModelStreamEvent::Started { .. } => {}
            ModelStreamEvent::Chunk(chunk) => text.push_str(&chunk.content),
            ModelStreamEvent::Thinking(chunk) => thinking.push_str(&chunk.content),
            ModelStreamEvent::Completed { response } => {
                terminal_choice = response
                    .choices
                    .into_iter()
                    .find(|c| c.message.role == ModelGatewayMessageRole::Assistant);
                tool_requested = false;
                break;
            }
            ModelStreamEvent::ToolRequested { response } => {
                terminal_choice = response
                    .choices
                    .into_iter()
                    .find(|c| c.message.role == ModelGatewayMessageRole::Assistant);
                tool_requested = true;
                break;
            }
        }
    }
    Ok((text, thinking, terminal_choice, tool_requested))
}
