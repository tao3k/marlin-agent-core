// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Governed tool-call Graph-Loop node executor enforcing Cedar read-only policy
//! and R3 Progent/FIDES monotonic argument confinement before ASP/Aitia gRPC calls.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use marlin_agent_kernel::GraphNodeExecutor;
use marlin_agent_protocol::{
    GraphNodeExecutionReceipt, GraphNodeInvocation, ModelToolCall, tool_gateway_message,
};
use marlin_agent_runtime::{ModelToolOutcome, RuntimeContext, RuntimeEvent, RuntimeFuture, ToolRuntime};
use marlin_agent_tooling::{AITIA_REVIEW_TOOL_NAME, AitiaReviewToolHandler, GrpcSearchToolHandler};
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;

use super::org_driver::OrgReceiptObservation;
use super::types::{
    HuntingGraphLoopState, PendingGraphToolNode, empty_call_telemetry, parse_aitia_review_telemetry,
};
use crate::live_weaver::governance::{CompiledHarnessGovernanceGate, GovernanceDecisionReceipt};
use crate::live_weaver::runner::TrajectoryEventKind;

#[derive(Clone)]
pub(super) struct GovernedComponentToolGraphNodeExecutor {
    pub(super) aitia_handler: Arc<AitiaReviewToolHandler>,
    pub(super) search_handlers: Arc<BTreeMap<String, Arc<GrpcSearchToolHandler>>>,
    pub(super) governance_gate: Arc<CompiledHarnessGovernanceGate>,
    pub(super) state: Arc<AsyncMutex<HuntingGraphLoopState>>,
}

impl GraphNodeExecutor for GovernedComponentToolGraphNodeExecutor {
    fn execute_node(
        &self,
        invocation: GraphNodeInvocation,
        context: RuntimeContext,
    ) -> RuntimeFuture<GraphNodeExecutionReceipt> {
        let aitia_handler = Arc::clone(&self.aitia_handler);
        let search_handlers = Arc::clone(&self.search_handlers);
        let governance_gate = Arc::clone(&self.governance_gate);
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            let pending = {
                let mut st = state.lock().await;
                st.pending_tool_nodes.remove(invocation.node_id.as_str())
            };
            let Some(pending) = pending else {
                return GraphNodeExecutionReceipt::failed(
                    invocation.node_id,
                    invocation.executor,
                    vec!["missing pending tool call for graph node".to_owned()],
                );
            };
            execute_pending_tool_node(
                pending,
                invocation,
                context,
                aitia_handler,
                search_handlers,
                governance_gate,
                state,
            )
            .await
        })
    }
}

async fn execute_pending_tool_node(
    pending: PendingGraphToolNode,
    invocation: GraphNodeInvocation,
    context: RuntimeContext,
    aitia_handler: Arc<AitiaReviewToolHandler>,
    search_handlers: Arc<BTreeMap<String, Arc<GrpcSearchToolHandler>>>,
    governance_gate: Arc<CompiledHarnessGovernanceGate>,
    state: Arc<AsyncMutex<HuntingGraphLoopState>>,
) -> GraphNodeExecutionReceipt {
    let PendingGraphToolNode {
        round,
        turn_ev_id,
        call,
    } = pending;
    let tool_name = call.name.as_str().to_owned();
    let call_id_str = call.id.as_str().to_owned();
    let declared_cap = resolve_declared_capability(&tool_name, &search_handlers);

    let (gov_receipt, gov_ev) = evaluate_cedar_gate(
        &state,
        &governance_gate,
        &turn_ev_id,
        &call_id_str,
        &tool_name,
        declared_cap,
    )
    .await;

    let mut effective_call = call.clone();
    let is_aitia_review = tool_name == AITIA_REVIEW_TOOL_NAME;
    if is_aitia_review {
        let sticky_report = {
            let st = state.lock().await;
            st.sticky_de_config
                .inject_sticky_if_absent(&mut effective_call.arguments)
        };
        if sticky_report.carried_de_config || sticky_report.carried_ascent_rules {
            eprintln!(
                "[sticky-de-session] round={round} carried_de_config={} carried_ascent_rules={}",
                sticky_report.carried_de_config, sticky_report.carried_ascent_rules,
            );
        }
    }

    let req_val = Value::Object(effective_call.arguments.clone());
    if !gov_receipt.permitted {
        let denial = gov_receipt.reason.clone();
        return record_denied_tool_call(
            &state,
            &context,
            invocation,
            round,
            call,
            tool_name,
            req_val,
            gov_receipt,
            gov_ev,
            "marlin.graph.cedar_deny",
            "denied",
            denial,
        )
        .await;
    }

    let r3_decision = {
        let mut st = state.lock().await;
        st.r3_confinement.evaluate_tool_arguments(&tool_name, &req_val)
    };
    if !r3_decision.permitted {
        return record_denied_tool_call(
            &state,
            &context,
            invocation,
            round,
            call,
            tool_name,
            req_val,
            gov_receipt,
            gov_ev,
            "marlin.graph.r3_confinement_deny",
            "r3_denied",
            r3_decision.reason,
        )
        .await;
    }

    let call_started = Instant::now();
    let is_asp_search = search_handlers.contains_key(&tool_name);
    let outcome = match search_handlers.get(&tool_name) {
        Some(search_handler) => search_handler.run_tool(effective_call, context.child_context()).await,
        None => aitia_handler.run_tool(effective_call, context.child_context()).await,
    };
    let elapsed_ms = u64::try_from(call_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    emit_tool_completion_event(&context, &invocation, &tool_name, is_asp_search, elapsed_ms).await;

    let mut st = state.lock().await;
    st.r3_confinement.ingest_untrusted_tool_output();
    record_tool_outcome(
        &mut st,
        outcome,
        is_asp_search,
        round,
        call,
        tool_name,
        req_val,
        elapsed_ms,
        gov_receipt,
        gov_ev,
    );
    GraphNodeExecutionReceipt::completed(invocation.node_id, invocation.executor)
}

fn resolve_declared_capability(
    tool_name: &str,
    search_handlers: &BTreeMap<String, Arc<GrpcSearchToolHandler>>,
) -> Option<&'static str> {
    if tool_name == AITIA_REVIEW_TOOL_NAME {
        Some("review")
    } else if search_handlers.contains_key(tool_name) {
        Some("search")
    } else {
        None
    }
}

async fn evaluate_cedar_gate(
    state: &Arc<AsyncMutex<HuntingGraphLoopState>>,
    governance_gate: &CompiledHarnessGovernanceGate,
    turn_ev_id: &str,
    call_id: &str,
    tool_name: &str,
    declared_cap: Option<&str>,
) -> (GovernanceDecisionReceipt, String) {
    let mut st = state.lock().await;
    let scenario_id = st.scenario_id.clone();
    let gov_receipt =
        governance_gate.evaluate_tool_call(&scenario_id, call_id, tool_name, declared_cap);
    let gov_ev = st.trajectory.push(
        if gov_receipt.permitted {
            TrajectoryEventKind::GovernancePermitted
        } else {
            TrajectoryEventKind::GovernanceDenied
        },
        vec![turn_ev_id.to_owned()],
        format!(
            "tool={tool_name} cap={} cedar={}",
            gov_receipt.capability, gov_receipt.cedar_decision
        ),
    );
    st.governance_receipts.push(gov_receipt.clone());
    (gov_receipt, gov_ev)
}

#[allow(clippy::too_many_arguments)]
async fn record_denied_tool_call(
    state: &Arc<AsyncMutex<HuntingGraphLoopState>>,
    context: &RuntimeContext,
    invocation: GraphNodeInvocation,
    round: usize,
    call: ModelToolCall,
    tool_name: String,
    req_val: Value,
    gov_receipt: GovernanceDecisionReceipt,
    gov_ev: String,
    event_kind: &'static str,
    status: &'static str,
    denial: String,
) -> GraphNodeExecutionReceipt {
    let _ = context
        .emit(RuntimeEvent::new(
            event_kind,
            format!("node={} tool={tool_name}", invocation.node_id.as_str()),
        ))
        .await;
    let mut st = state.lock().await;
    let ev = st.trajectory.push(
        TrajectoryEventKind::ToolDenied,
        vec![gov_ev],
        format!("tool={tool_name} {status}={denial}"),
    );
    st.round_events.push(ev);
    st.tool_calls.push(empty_call_telemetry(
        round,
        call.id.as_str().to_owned(),
        tool_name,
        req_val,
        0,
        denial.len(),
        status,
        gov_receipt,
    ));
    st.messages.push(tool_gateway_message(call.id, denial));
    GraphNodeExecutionReceipt::completed(invocation.node_id, invocation.executor)
}

async fn emit_tool_completion_event(
    context: &RuntimeContext,
    invocation: &GraphNodeInvocation,
    tool_name: &str,
    is_asp_search: bool,
    elapsed_ms: u64,
) {
    let (event_kind, component) = if is_asp_search {
        ("marlin.graph.asp_grpc", "asp-grpc")
    } else {
        ("marlin.graph.aitia_grpc", "aitia-grpc")
    };
    eprintln!(
        "[graph-loop] tool_node={} tool={tool_name} component={component} ms={elapsed_ms}",
        invocation.node_id.as_str(),
    );
    let _ = context
        .emit(RuntimeEvent::new(
            event_kind,
            format!("node={} tool={tool_name} ms={elapsed_ms}", invocation.node_id.as_str()),
        ))
        .await;
}

#[allow(clippy::too_many_arguments)]
fn record_tool_outcome(
    st: &mut HuntingGraphLoopState,
    outcome: ModelToolOutcome,
    is_asp_search: bool,
    round: usize,
    call: ModelToolCall,
    tool_name: String,
    req_val: Value,
    elapsed_ms: u64,
    gov_receipt: GovernanceDecisionReceipt,
    gov_ev: String,
) {
    let call_id_str = call.id.as_str().to_owned();
    match outcome {
        ModelToolOutcome::Completed(body) if is_asp_search => {
            let ev = st.trajectory.push(
                TrajectoryEventKind::ToolSearchCompleted,
                vec![gov_ev],
                format!("tool={tool_name} component=asp-grpc bytes={} ms={elapsed_ms}", body.len()),
            );
            st.round_events.push(ev);
            let mut tel = empty_call_telemetry(
                round,
                call_id_str,
                tool_name.clone(),
                req_val,
                elapsed_ms,
                body.len(),
                "completed",
                gov_receipt,
            );
            tel.action_authorized = false;
            if let Some(driver) = st.org_driver.as_mut() {
                driver.observe_tool_receipt(&OrgReceiptObservation {
                    tool_name: &tool_name,
                    completed: true,
                    de_enabled_modules: &tel.de_enabled_modules,
                    dynamic_dag_admitted: tel.dynamic_dag_admitted,
                    dynamic_dag_waves: tel.dynamic_dag_waves,
                    quint_itf_valid: false,
                    itf_trace_digest: None,
                    trace_conformance_verified_count: 0,
                    trace_conformance_kernel_confined: false,
                    trace_conformance_itf_value_aligned: false,
                    repro_witness_confirmed: false,
                    repro_witness_summary: None,
                    candidate_patch_diffs: Vec::new(),
                    raw_response: None,
                });
            }
            st.tool_calls.push(tel);
            st.messages.push(tool_gateway_message(call.id, body));
        }
        ModelToolOutcome::Completed(body) => {
            let resp: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            if tool_name == AITIA_REVIEW_TOOL_NAME {
                st.sticky_de_config
                    .record_validated_from_call(&call.arguments, &resp);
            }
            let (telemetry, summary) = parse_aitia_review_telemetry(
                round,
                call_id_str,
                tool_name.clone(),
                req_val,
                elapsed_ms,
                body.len(),
                gov_receipt,
                &resp,
            );
            let ev = st
                .trajectory
                .push(TrajectoryEventKind::ToolSearchCompleted, vec![gov_ev], summary);
            st.round_events.push(ev);
            if let Some(driver) = st.org_driver.as_mut() {
                let (func_sec, race_verified, candidate_patch_diffs) = telemetry
                    .magit_snapshot
                    .as_ref()
                    .map_or((0, 0, Vec::new()), |m| {
                        (
                            m.func_sec_at_1_verified_witnesses,
                            m.race_detector_verified_witnesses,
                            m.candidate_patch_diffs
                                .iter()
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect(),
                        )
                    });
                let repro_witness_confirmed = !telemetry.confirmed_repro_witnesses.is_empty()
                    && telemetry.g2_dirty_repro_patches.is_empty()
                    && func_sec >= 1
                    && !candidate_patch_diffs.is_empty();
                let repro_witness_summary = repro_witness_confirmed.then(|| {
                    format!(
                        "confirmed={} func_sec={} race={} magit_diffs={} g2=0",
                        telemetry.confirmed_repro_witnesses.join(","),
                        func_sec,
                        race_verified,
                        candidate_patch_diffs.len(),
                    )
                });
                driver.observe_tool_receipt(&OrgReceiptObservation {
                    tool_name: &tool_name,
                    completed: telemetry.status == "completed",
                    de_enabled_modules: &telemetry.de_enabled_modules,
                    dynamic_dag_admitted: telemetry.dynamic_dag_admitted,
                    dynamic_dag_waves: telemetry.dynamic_dag_waves,
                    quint_itf_valid: telemetry.quint_overlay_executed
                        && telemetry.quint_overlay_passed
                        && telemetry.quint_countermodel_verified
                        && telemetry.itf_counterexample_captured
                        && !telemetry.shadow_import_only_counterexample,
                    itf_trace_digest: telemetry.itf_trace_digest.as_deref(),
                    trace_conformance_verified_count: telemetry.trace_conformance_verified_count,
                    trace_conformance_kernel_confined: telemetry.trace_conformance_kernel_confined,
                    trace_conformance_itf_value_aligned: telemetry
                        .trace_conformance_itf_value_aligned,
                    repro_witness_confirmed,
                    repro_witness_summary,
                    candidate_patch_diffs,
                    raw_response: Some(&resp),
                });
            }
            st.tool_calls.push(telemetry);
            st.messages.push(tool_gateway_message(call.id, body));
        }
        ModelToolOutcome::Failed(err_msg) => {
            let ev = st.trajectory.push(
                TrajectoryEventKind::ToolSearchFailed,
                vec![gov_ev],
                format!("tool={tool_name} err={err_msg}"),
            );
            st.round_events.push(ev);
            st.tool_calls.push(empty_call_telemetry(
                round,
                call_id_str,
                tool_name,
                req_val,
                elapsed_ms,
                err_msg.len(),
                "failed",
                gov_receipt,
            ));
            st.messages.push(tool_gateway_message(call.id, err_msg));
        }
    }
}
