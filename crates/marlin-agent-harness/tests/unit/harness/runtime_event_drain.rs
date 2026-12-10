// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Regression test verifying `AgentHarnessRuntime::execute_graph_loop` drains
//! bounded event channels concurrently without self-deadlocking.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use marlin_agent_harness::{AgentHarnessGraphBuilder, AgentHarnessRuntime, AgentHarnessScenario};
use marlin_agent_kernel::{
    GraphLoopContinuationInput, GraphLoopContinuationPlanner, GraphNodeExecutor,
    TokioGraphLoopController, TokioGraphLoopKernel,
};
use marlin_agent_protocol::{
    GraphLoopContinuationAction, GraphLoopContinuationDecision, GraphLoopContinuationReceipt,
    GraphLoopEvidencePolicy, GraphLoopExecutionRequest, GraphLoopRunRequest, GraphLoopStopPolicy,
    GraphNodeExecutionReceipt, GraphNodeInvocation,
};
use marlin_agent_runtime::{RuntimeContext, RuntimeEvent, RuntimeFuture};

#[derive(Clone)]
struct ChattyExecutor {
    events_per_node: usize,
}

impl GraphNodeExecutor for ChattyExecutor {
    fn execute_node(
        &self,
        invocation: GraphNodeInvocation,
        context: RuntimeContext,
    ) -> RuntimeFuture<GraphNodeExecutionReceipt> {
        let count = self.events_per_node;
        Box::pin(async move {
            for idx in 0..count {
                let _ = context
                    .emit(RuntimeEvent::new(
                        "marlin.harness.regression.burst",
                        format!("node={} idx={idx}", invocation.node_id.as_str()),
                    ))
                    .await;
            }
            GraphNodeExecutionReceipt::completed(invocation.node_id, invocation.executor)
        })
    }
}

struct MultiIterPlanner {
    remaining: Arc<AtomicUsize>,
}

impl GraphLoopContinuationPlanner for MultiIterPlanner {
    fn decide(
        &self,
        input: GraphLoopContinuationInput,
    ) -> RuntimeFuture<GraphLoopContinuationDecision> {
        let remaining = Arc::clone(&self.remaining);
        Box::pin(async move {
            let left = remaining.fetch_sub(1, Ordering::SeqCst);
            let action = if left <= 1 {
                GraphLoopContinuationAction::Accept
            } else {
                let next_graph = AgentHarnessGraphBuilder::new(format!("iter-left-{left}"))
                    .node("chatty-node", "chatty")
                    .build();
                GraphLoopContinuationAction::Rewrite {
                    graph: next_graph,
                    reason: "continue-burst".to_owned(),
                }
            };
            GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                input.run_id,
                input.iteration_id,
                action,
            ))
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn execute_graph_loop_drains_events_concurrently_without_bounded_channel_deadlock() {
    // Event buffer of 2 with 6 iterations * 8 events = 48+ events would immediately
    // self-deadlock if `execute_graph_loop` only drained after `task.join().await`.
    let mut harness = AgentHarnessRuntime::new(2);
    let initial_graph = AgentHarnessGraphBuilder::new("iter-1")
        .node("chatty-node", "chatty")
        .build();
    let kernel = TokioGraphLoopKernel::new("run-deadlock-guard", initial_graph.graph_id.clone())
        .with_executor("chatty", ChattyExecutor { events_per_node: 8 });
    let controller = TokioGraphLoopController::new(kernel).with_continuation_planner(
        MultiIterPlanner {
            remaining: Arc::new(AtomicUsize::new(6)),
        },
    );
    let scenario = AgentHarnessScenario::new("bounded-event-channel-deadlock-guard");
    let run_request = GraphLoopRunRequest::new(GraphLoopExecutionRequest::new(
        "run-deadlock-guard",
        initial_graph,
    ))
    .with_stop_policy(GraphLoopStopPolicy::max_iterations(10))
    .with_evidence_policy(GraphLoopEvidencePolicy::replayable_runtime());

    let report = tokio::time::timeout(
        Duration::from_secs(5),
        harness.execute_graph_loop(&scenario, &controller, run_request),
    )
    .await
    .expect("execute_graph_loop must drain events concurrently and never deadlock");

    assert_eq!(report.summary.iteration_count, 6);
    assert!(
        report.events.len() >= 48,
        "expected all >=48 burst events to be preserved, got {}",
        report.events.len()
    );
}
