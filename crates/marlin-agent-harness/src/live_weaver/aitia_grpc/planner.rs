// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! `agentic-ai-lab` Scheme `GraphEngine` continuation planner bridging
//! `ExecuteFrontier`, `ConvergeApex`, and anti-split-brain monotonic epochs.

use std::sync::Arc;

use marlin_agent_graph::{
    DispatchRequestId, ExecutionReceiptStatus, GraphDispatchOperation, GraphSubstrateTarget,
    MarlinDispatchEnvelope, MarlinExecutionReceipt,
};
use marlin_agent_kernel::{GraphLoopContinuationInput, GraphLoopContinuationPlanner};
use marlin_agent_protocol::{
    GraphLoopContinuationAction, GraphLoopContinuationDecision, GraphLoopContinuationReceipt,
    user_gateway_message,
};
use marlin_agent_runtime::RuntimeFuture;
use marlin_agent_tooling::AITIA_REVIEW_TOOL_NAME;
use marlin_gerbil_scheme::GraphEngineDispatchProjection;
use tokio::sync::Mutex as AsyncMutex;

use crate::AgentHarnessGraphBuilder;
use super::types::HuntingGraphLoopState;
use crate::live_weaver::scheme_bridge::HarnessSchemeBridge;

pub(super) struct AdaptiveFormalHuntingGraphPlanner {
    pub(super) scheme_bridge: HarnessSchemeBridge,
    pub(super) search_tool_names: Arc<Vec<String>>,
    pub(super) state: Arc<AsyncMutex<HuntingGraphLoopState>>,
}

impl GraphLoopContinuationPlanner for AdaptiveFormalHuntingGraphPlanner {
    fn decide(
        &self,
        input: GraphLoopContinuationInput,
    ) -> RuntimeFuture<GraphLoopContinuationDecision> {
        let scheme_bridge = self.scheme_bridge.clone();
        let search_tool_names = Arc::clone(&self.search_tool_names);
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            let mut st = state.lock().await;
            let iter_status = if st.aborted_reason.is_some() {
                ExecutionReceiptStatus::Failed
            } else {
                ExecutionReceiptStatus::Ok
            };
            let iter_receipt = MarlinExecutionReceipt {
                request_id: st.active_request_id.clone(),
                task_id: st.task_actor_cursor.task_id.clone(),
                fencing_epoch: st.task_actor_cursor.fencing_epoch,
                status: iter_status,
            };
            match scheme_bridge
                .reconcile_graph_engine_receipt(&st.task_actor_cursor, &iter_receipt)
            {
                Ok(decision) if decision.accepted => {
                    st.task_actor_cursor.fencing_epoch = decision.next_epoch;
                    st.task_actor_cursor.status = decision.next_status;
                    st.graph_engine_reconciled_receipts += 1;
                }
                Ok(decision) => {
                    let msg = format!(
                        "Scheme LabGraphEngine rejected execution receipt (reason={:?}, epoch={})",
                        decision.reason,
                        st.task_actor_cursor.fencing_epoch.value()
                    );
                    st.aborted_reason.get_or_insert_with(|| msg.clone());
                    return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                        input.run_id,
                        input.iteration_id,
                        GraphLoopContinuationAction::Deny { reason: msg },
                    ));
                }
                Err(err) => {
                    let msg = format!("Scheme LabGraphEngine reconcile bridge error: {err}");
                    st.aborted_reason.get_or_insert_with(|| msg.clone());
                    return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                        input.run_id,
                        input.iteration_id,
                        GraphLoopContinuationAction::Deny { reason: msg },
                    ));
                }
            }

            if let Some(ref reason) = st.aborted_reason {
                return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                    input.run_id,
                    input.iteration_id,
                    GraphLoopContinuationAction::Deny {
                        reason: reason.clone(),
                    },
                ));
            }
            if !st.final_answer.trim().is_empty() && st.pending_tool_order.is_empty() {
                let open_machine_gates = st
                    .org_driver
                    .as_ref()
                    .is_some_and(|d| d.can_resume_open_frontier());
                if open_machine_gates && st.next_round < st.max_iterations {
                    if let Some(driver) = st.org_driver.as_mut() {
                        match driver.render_open_frontier_continuation(&scheme_bridge) {
                            Ok(continuation_org) => {
                                st.final_answer.clear();
                                st.messages.push(user_gateway_message(continuation_org));
                                let next_round = st.next_round;
                                let next_req_id = DispatchRequestId::new(format!(
                                    "req-{}-org-resume-r{next_round}-e{}",
                                    st.scenario_id,
                                    st.task_actor_cursor.fencing_epoch.value()
                                ))
                                .expect("valid org resume dispatch request id");
                                let next_env = MarlinDispatchEnvelope {
                                    request_id: next_req_id.clone(),
                                    task_id: st.task_actor_cursor.task_id.clone(),
                                    operation: GraphDispatchOperation::ExecuteFrontier,
                                    fencing_epoch: st.task_actor_cursor.fencing_epoch,
                                    scope_mode: st.task_actor_cursor.scope_mode,
                                    join_node_id: None,
                                    substrate_target: GraphSubstrateTarget::PureMemory,
                                };
                                match scheme_bridge.project_graph_engine_dispatch(&next_env) {
                                    Ok(GraphEngineDispatchProjection::Admitted(admitted)) => {
                                        st.graph_engine_admitted_dispatches += 1;
                                        st.active_request_id = next_req_id;
                                        let ep = admitted.envelope().fencing_epoch.value();
                                        eprintln!(
                                            "[scheme-graph-engine] op=org-frontier-resume round={next_round} epoch={ep} admitted={}",
                                            st.graph_engine_admitted_dispatches,
                                        );
                                        let next_graph = AgentHarnessGraphBuilder::new(format!(
                                            "{}-iter-{next_round}",
                                            st.scenario_id
                                        ))
                                        .node(format!("model-turn-{next_round}"), "weaver-model")
                                        .build();
                                        return GraphLoopContinuationDecision::new(
                                            GraphLoopContinuationReceipt::new(
                                                input.run_id,
                                                input.iteration_id,
                                                GraphLoopContinuationAction::Rewrite {
                                                    graph: next_graph,
                                                    reason: format!(
                                                        "scheme-org-context-unsatisfied-frontier(round={next_round},epoch={ep})"
                                                    ),
                                                },
                                            ),
                                        );
                                    }
                                    Ok(GraphEngineDispatchProjection::Rejected { reason }) => {
                                        let msg = format!(
                                            "Scheme LabGraphEngine rejected org-frontier-resume dispatch: {reason}"
                                        );
                                        st.aborted_reason = Some(msg.clone());
                                        return GraphLoopContinuationDecision::new(
                                            GraphLoopContinuationReceipt::new(
                                                input.run_id,
                                                input.iteration_id,
                                                GraphLoopContinuationAction::Deny { reason: msg },
                                            ),
                                        );
                                    }
                                    Err(err) => {
                                        let msg = format!(
                                            "Scheme LabGraphEngine org-frontier-resume bridge error: {err}"
                                        );
                                        st.aborted_reason = Some(msg.clone());
                                        return GraphLoopContinuationDecision::new(
                                            GraphLoopContinuationReceipt::new(
                                                input.run_id,
                                                input.iteration_id,
                                                GraphLoopContinuationAction::Deny { reason: msg },
                                            ),
                                        );
                                    }
                                }
                            }
                            Err(err) => {
                                let msg = format!("Scheme OrgContextSession resume error: {err}");
                                st.aborted_reason = Some(msg.clone());
                                return GraphLoopContinuationDecision::new(
                                    GraphLoopContinuationReceipt::new(
                                        input.run_id,
                                        input.iteration_id,
                                        GraphLoopContinuationAction::Deny { reason: msg },
                                    ),
                                );
                            }
                        }
                    }
                }
                let converge_req_id = DispatchRequestId::new(format!(
                    "req-{}-converge-e{}",
                    st.scenario_id,
                    st.task_actor_cursor.fencing_epoch.value()
                ))
                .expect("valid converge request id");
                let converge_env = MarlinDispatchEnvelope {
                    request_id: converge_req_id.clone(),
                    task_id: st.task_actor_cursor.task_id.clone(),
                    operation: GraphDispatchOperation::ConvergeApex,
                    fencing_epoch: st.task_actor_cursor.fencing_epoch,
                    scope_mode: st.task_actor_cursor.scope_mode,
                    join_node_id: None,
                    substrate_target: GraphSubstrateTarget::PureMemory,
                };
                match scheme_bridge.project_graph_engine_dispatch(&converge_env) {
                    Ok(GraphEngineDispatchProjection::Admitted(_)) => {
                        st.graph_engine_admitted_dispatches += 1;
                        st.active_request_id = converge_req_id.clone();
                        let converge_receipt = MarlinExecutionReceipt {
                            request_id: converge_req_id,
                            task_id: st.task_actor_cursor.task_id.clone(),
                            fencing_epoch: st.task_actor_cursor.fencing_epoch,
                            status: ExecutionReceiptStatus::Ok,
                        };
                        match scheme_bridge.reconcile_graph_engine_receipt(
                            &st.task_actor_cursor,
                            &converge_receipt,
                        ) {
                            Ok(dec) if dec.accepted => {
                                st.task_actor_cursor.fencing_epoch = dec.next_epoch;
                                st.task_actor_cursor.status = dec.next_status;
                                st.graph_engine_reconciled_receipts += 1;
                                eprintln!(
                                    "[scheme-graph-engine] op=converge-apex final_epoch={} admitted={} reconciled={}",
                                    st.task_actor_cursor.fencing_epoch.value(),
                                    st.graph_engine_admitted_dispatches,
                                    st.graph_engine_reconciled_receipts,
                                );
                            }
                            Ok(dec) => {
                                let msg = format!(
                                    "Scheme LabGraphEngine rejected ConvergeApex receipt: {:?}",
                                    dec.reason
                                );
                                st.aborted_reason = Some(msg.clone());
                                return GraphLoopContinuationDecision::new(
                                    GraphLoopContinuationReceipt::new(
                                        input.run_id,
                                        input.iteration_id,
                                        GraphLoopContinuationAction::Deny { reason: msg },
                                    ),
                                );
                            }
                            Err(err) => {
                                let msg = format!(
                                    "Scheme LabGraphEngine ConvergeApex reconcile error: {err}"
                                );
                                st.aborted_reason = Some(msg.clone());
                                return GraphLoopContinuationDecision::new(
                                    GraphLoopContinuationReceipt::new(
                                        input.run_id,
                                        input.iteration_id,
                                        GraphLoopContinuationAction::Deny { reason: msg },
                                    ),
                                );
                            }
                        }
                    }
                    Ok(GraphEngineDispatchProjection::Rejected { reason }) => {
                        let msg =
                            format!("Scheme LabGraphEngine rejected ConvergeApex dispatch: {reason}");
                        st.aborted_reason = Some(msg.clone());
                        return GraphLoopContinuationDecision::new(
                            GraphLoopContinuationReceipt::new(
                                input.run_id,
                                input.iteration_id,
                                GraphLoopContinuationAction::Deny { reason: msg },
                            ),
                        );
                    }
                    Err(err) => {
                        let msg = format!("Scheme LabGraphEngine ConvergeApex bridge error: {err}");
                        st.aborted_reason = Some(msg.clone());
                        return GraphLoopContinuationDecision::new(
                            GraphLoopContinuationReceipt::new(
                                input.run_id,
                                input.iteration_id,
                                GraphLoopContinuationAction::Deny { reason: msg },
                            ),
                        );
                    }
                }
                if !st.final_answer_emitted && !st.final_answer.trim().is_empty() {
                    let chars = st.final_answer.chars().count();
                    let parents = st.last_frontier.clone();
                    let final_ev = st.trajectory.push(
                        crate::live_weaver::TrajectoryEventKind::FinalAnswerProduced,
                        parents,
                        format!("chars={chars}"),
                    );
                    st.last_frontier = vec![final_ev];
                    st.final_answer_emitted = true;
                }
                return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                    input.run_id,
                    input.iteration_id,
                    GraphLoopContinuationAction::Accept,
                ));
            }
            if st.pending_tool_order.is_empty() {
                return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                    input.run_id,
                    input.iteration_id,
                    GraphLoopContinuationAction::Deny {
                        reason: "graph iteration completed with neither final answer nor tool calls"
                            .to_owned(),
                    },
                ));
            }

            let next_round = st.next_round;
            let next_req_id = DispatchRequestId::new(format!(
                "req-{}-r{next_round}-e{}",
                st.scenario_id,
                st.task_actor_cursor.fencing_epoch.value()
            ))
            .expect("valid frontier dispatch request id");
            let next_envelope = MarlinDispatchEnvelope {
                request_id: next_req_id.clone(),
                task_id: st.task_actor_cursor.task_id.clone(),
                operation: GraphDispatchOperation::ExecuteFrontier,
                fencing_epoch: st.task_actor_cursor.fencing_epoch,
                scope_mode: st.task_actor_cursor.scope_mode,
                join_node_id: None,
                substrate_target: GraphSubstrateTarget::PureMemory,
            };
            let admitted_epoch = match scheme_bridge.project_graph_engine_dispatch(&next_envelope) {
                Ok(GraphEngineDispatchProjection::Admitted(admitted)) => {
                    st.graph_engine_admitted_dispatches += 1;
                    st.active_request_id = next_req_id;
                    let ep = admitted.envelope().fencing_epoch.value();
                    eprintln!(
                        "[scheme-graph-engine] op=execute-frontier round={next_round} epoch={ep} admitted={} reconciled={} next_tools={}",
                        st.graph_engine_admitted_dispatches,
                        st.graph_engine_reconciled_receipts,
                        st.pending_tool_order.len(),
                    );
                    ep
                }
                Ok(GraphEngineDispatchProjection::Rejected { reason }) => {
                    let msg = format!(
                        "Scheme LabGraphEngine rejected ExecuteFrontier dispatch (round={next_round}): {reason}"
                    );
                    st.aborted_reason = Some(msg.clone());
                    return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                        input.run_id,
                        input.iteration_id,
                        GraphLoopContinuationAction::Deny { reason: msg },
                    ));
                }
                Err(err) => {
                    let msg = format!(
                        "Scheme LabGraphEngine ExecuteFrontier bridge error (round={next_round}): {err}"
                    );
                    st.aborted_reason = Some(msg.clone());
                    return GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                        input.run_id,
                        input.iteration_id,
                        GraphLoopContinuationAction::Deny { reason: msg },
                    ));
                }
            };

            let mut builder = AgentHarnessGraphBuilder::new(format!(
                "{}-iter-{}",
                st.scenario_id, next_round
            ));
            let next_model_node = format!("model-turn-{next_round}");
            let mut tool_node_ids = Vec::with_capacity(st.pending_tool_order.len());
            for node_id in std::mem::take(&mut st.pending_tool_order) {
                let executor = st
                    .pending_tool_nodes
                    .get(&node_id)
                    .map(|p| {
                        let name = p.call.name.as_str();
                        if name == AITIA_REVIEW_TOOL_NAME {
                            "aitia-grpc-component"
                        } else if search_tool_names.iter().any(|s| s == name) {
                            "asp-grpc-component"
                        } else {
                            "cedar-governance-deny"
                        }
                    })
                    .unwrap_or("cedar-governance-deny");
                builder = builder.node(node_id.clone(), executor);
                tool_node_ids.push(node_id);
            }
            builder = builder.node(next_model_node.clone(), "weaver-model");
            for tid in tool_node_ids {
                builder = builder.edge(tid, next_model_node.clone());
            }
            let next_graph = builder.build();
            GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                input.run_id,
                input.iteration_id,
                GraphLoopContinuationAction::Rewrite {
                    graph: next_graph,
                    reason: format!(
                        "scheme-lab-graph-engine-admitted(op=execute-frontier,round={next_round},epoch={admitted_epoch})"
                    ),
                },
            ))
        })
    }
}

