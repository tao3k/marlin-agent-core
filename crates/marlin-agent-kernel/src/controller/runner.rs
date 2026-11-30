// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Kernel-side graph-loop controller runner.

use std::{sync::Arc, time::Instant};

use tokio::sync::{mpsc, oneshot};

use marlin_agent_protocol::{
    GraphId, GraphLoopContinuationAction, GraphLoopContinuationDecision,
    GraphLoopContinuationReceipt, GraphLoopEventId, GraphLoopExecutionResult,
    GraphLoopExecutionStatus, GraphLoopIterationId, GraphLoopIterationReport, GraphLoopNextAction,
    GraphLoopRunRequest, GraphLoopStopPolicy, HumanDecision, HumanDecisionReceipt,
    HumanGateReceipt, HumanReviewKind, LoopGraph, RunId,
};
use marlin_agent_runtime::{
    GraphLoopRunProgressUpdate, GraphLoopRunRegistryError, GraphLoopRunStatus, RuntimeFuture,
    RuntimeTask, TokioAgentRuntime,
};

use super::policy_projection::{
    EffectiveGraphLoopPolicy, NextIterationDecision, allows_another_iteration,
    continuation_execution_request, continued_graph, drain_captured_events,
    enforce_continuation_policy, failure_classification_receipt, iteration_report,
    next_action_for_continuation_decision, next_action_for_execution_result,
    policy_profile_defer_receipt, requires_unverified_root_cause_gate,
    terminal_continuation_action_for_execution_result, terminal_continuation_decision,
};
use crate::{
    GraphLoopKernel, TokioGraphLoopKernel,
    loop_program_handoff_executor::{
        LoopProgramRuntimeHandoffExecutor, LoopProgramRuntimeHandoffRouter,
    },
    loop_program_side_effects::LoopProgramRuntimeSideEffectExecutor,
};

const CONTROLLER_EVENT_CAPTURE_BUFFER: usize = 64;

struct HumanReviewRequest {
    decision: HumanDecisionReceipt,
    response: oneshot::Sender<Result<(), GraphLoopRunRegistryError>>,
}

/// Bounded channel for submitting a typed decision to a live graph-loop gate.
pub struct GraphLoopHumanReviewHandle {
    requests: mpsc::Sender<HumanReviewRequest>,
}

/// A review request failed before it could authorize a graph continuation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GraphLoopHumanReviewError {
    Closed,
    Rejected(GraphLoopRunRegistryError),
}

impl GraphLoopHumanReviewHandle {
    /// Returns only after the runtime gate has admitted or rejected the decision.
    pub async fn decide(
        &self,
        decision: HumanDecisionReceipt,
    ) -> Result<(), GraphLoopHumanReviewError> {
        let (response, received) = oneshot::channel();
        self.requests
            .send(HumanReviewRequest { decision, response })
            .await
            .map_err(|_| GraphLoopHumanReviewError::Closed)?;
        received
            .await
            .map_err(|_| GraphLoopHumanReviewError::Closed)?
            .map_err(GraphLoopHumanReviewError::Rejected)
    }
}

/// Controller contract for spawning a bounded graph-loop run.
pub trait GraphLoopController: Send + Sync + 'static {
    fn spawn_loop(
        &self,
        request: GraphLoopRunRequest,
        runtime: &TokioAgentRuntime,
    ) -> RuntimeTask<Vec<GraphLoopIterationReport>>;
}

/// Input passed to a typed graph-loop continuation planner after one iteration.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphLoopContinuationInput {
    pub run_id: RunId,
    pub iteration_id: GraphLoopIterationId,
    pub execution_result: GraphLoopExecutionResult,
}

/// Typed continuation policy boundary for producing the next controller decision.
pub trait GraphLoopContinuationPlanner: Send + Sync + 'static {
    fn decide(
        &self,
        input: GraphLoopContinuationInput,
    ) -> RuntimeFuture<GraphLoopContinuationDecision>;
}

/// Default continuation planner that preserves one-shot graph execution behavior.
#[derive(Clone, Debug, Default)]
pub struct TerminalGraphLoopContinuationPlanner;

impl GraphLoopContinuationPlanner for TerminalGraphLoopContinuationPlanner {
    fn decide(
        &self,
        input: GraphLoopContinuationInput,
    ) -> RuntimeFuture<GraphLoopContinuationDecision> {
        Box::pin(async move {
            GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
                input.run_id,
                input.iteration_id,
                terminal_continuation_action_for_execution_result(&input.execution_result),
            ))
        })
    }
}

/// Tokio-backed controller for the kernel graph-loop substrate.
#[derive(Clone)]
pub struct TokioGraphLoopController {
    kernel: TokioGraphLoopKernel,
    continuation_planner: Arc<dyn GraphLoopContinuationPlanner>,
    loop_program_handoff_executor: Arc<dyn LoopProgramRuntimeHandoffExecutor>,
    loop_program_side_effect_executor: LoopProgramRuntimeSideEffectExecutor,
}

impl TokioGraphLoopController {
    pub fn new(kernel: TokioGraphLoopKernel) -> Self {
        Self {
            kernel,
            continuation_planner: Arc::new(TerminalGraphLoopContinuationPlanner),
            loop_program_handoff_executor: Arc::new(LoopProgramRuntimeHandoffRouter::default()),
            loop_program_side_effect_executor: LoopProgramRuntimeSideEffectExecutor::default(),
        }
    }

    pub fn kernel(&self) -> &TokioGraphLoopKernel {
        &self.kernel
    }

    pub fn with_continuation_planner<P>(mut self, continuation_planner: P) -> Self
    where
        P: GraphLoopContinuationPlanner,
    {
        self.continuation_planner = Arc::new(continuation_planner);
        self
    }

    pub fn with_loop_program_handoff_executor<E>(mut self, executor: E) -> Self
    where
        E: LoopProgramRuntimeHandoffExecutor,
    {
        self.loop_program_handoff_executor = Arc::new(executor);
        self
    }

    pub(crate) fn loop_program_handoff_executor(
        &self,
    ) -> Arc<dyn LoopProgramRuntimeHandoffExecutor> {
        Arc::clone(&self.loop_program_handoff_executor)
    }

    pub fn with_loop_program_side_effect_executor(
        mut self,
        executor: LoopProgramRuntimeSideEffectExecutor,
    ) -> Self {
        self.loop_program_side_effect_executor = executor;
        self
    }

    /// Attaches an authoritative `ExecutionCircuitBreaker` ("脱扣" / E-Stop) directly
    /// to the controller's side-effect executor so all projected tool spawns and file writes
    /// are fenced fail-closed.
    pub fn with_execution_breaker(mut self, breaker: Arc<crate::ExecutionCircuitBreaker>) -> Self {
        self.loop_program_side_effect_executor = self
            .loop_program_side_effect_executor
            .with_execution_breaker(breaker);
        self
    }

    /// Configures the CaMeL/FIDES `ToolIfcContext` evaluated by the controller's side-effect executor.
    pub fn with_tool_ifc_context(mut self, ifc: crate::ToolIfcContext) -> Self {
        self.loop_program_side_effect_executor =
            self.loop_program_side_effect_executor.with_ifc_context(ifc);
        self
    }

    /// Attaches a live Scheme-synchronized `GovernanceAdmissionGate` directly
    /// to the controller's side-effect executor.
    pub fn with_governance_gate(
        mut self,
        gate: Arc<crate::GovernanceAdmissionGate>,
        actor: crate::GovernedSubjectName,
        derivation_id: Option<crate::DerivationId>,
    ) -> Self {
        self.loop_program_side_effect_executor = self
            .loop_program_side_effect_executor
            .with_governance_gate(gate, actor, derivation_id);
        self
    }

    pub(crate) fn loop_program_side_effect_executor(&self) -> LoopProgramRuntimeSideEffectExecutor {
        self.loop_program_side_effect_executor.clone()
    }

    /// Runs a graph loop that can wait for and consume matching human decisions.
    pub fn spawn_reviewable_loop(
        &self,
        request: GraphLoopRunRequest,
        runtime: &TokioAgentRuntime,
    ) -> (
        RuntimeTask<Vec<GraphLoopIterationReport>>,
        GraphLoopHumanReviewHandle,
    ) {
        let (requests, receiver) = mpsc::channel(1);
        (
            self.spawn_loop_with_review(request, runtime, Some(receiver)),
            GraphLoopHumanReviewHandle { requests },
        )
    }

    fn spawn_loop_with_review(
        &self,
        request: GraphLoopRunRequest,
        runtime: &TokioAgentRuntime,
        review_requests: Option<mpsc::Receiver<HumanReviewRequest>>,
    ) -> RuntimeTask<Vec<GraphLoopIterationReport>> {
        let controller = self.clone();
        let controller_runtime = runtime.child_runtime();
        let capture_runtime_events = request
            .policy_profile
            .as_ref()
            .map(|profile| profile.evidence_policy.capture_events)
            .unwrap_or(request.evidence_policy.capture_runtime_events);
        let (execution_runtime, captured_events) = if capture_runtime_events {
            let (runtime, events) = controller_runtime
                .child_runtime_with_event_capture(CONTROLLER_EVENT_CAPTURE_BUFFER);
            (runtime, Some(events))
        } else {
            (controller_runtime.child_runtime(), None)
        };
        controller_runtime.spawn(async move {
            controller
                .run_loop(
                    request,
                    &execution_runtime,
                    captured_events,
                    review_requests,
                )
                .await
        })
    }

    async fn execute_iteration_with_capture(
        &self,
        execution_request: marlin_agent_protocol::GraphLoopExecutionRequest,
        iteration_budget: Option<marlin_agent_protocol::GraphLoopExecutionBudget>,
        runtime: &TokioAgentRuntime,
        captured_events: Option<&mut marlin_agent_runtime::RuntimeEventStream>,
    ) -> (
        GraphLoopExecutionResult,
        Vec<marlin_agent_runtime::RuntimeEvent>,
    ) {
        let execution = self.execute_iteration(execution_request, iteration_budget, runtime);
        tokio::pin!(execution);
        let mut iteration_events = Vec::new();
        let execution_result = if let Some(capture) = captured_events {
            loop {
                tokio::select! {
                    result = &mut execution => break result,
                    event = capture.recv() => match event {
                        Some(event) => iteration_events.push(event),
                        None => break execution.await,
                    },
                }
            }
        } else {
            execution.await
        };
        (execution_result, iteration_events)
    }

    async fn await_human_gate_decision(
        runtime: &TokioAgentRuntime,
        base_run_id: &str,
        iteration: u64,
        started_at: Instant,
        receiver: &mut mpsc::Receiver<HumanReviewRequest>,
        terminal_report: &mut GraphLoopIterationReport,
    ) -> Option<LoopGraph> {
        loop {
            let Some(request) = receiver.recv().await else {
                runtime.graph_loop_runs().with_registry(|registry| {
                    registry.cancel_run(&RunId::new(base_run_id), elapsed_loop_ms(started_at));
                });
                return None;
            };
            let decision = request.decision;
            let admitted = runtime.graph_loop_runs().with_registry(|registry| {
                registry.decide_human_gate(
                    &RunId::new(base_run_id),
                    &decision,
                    elapsed_loop_ms(started_at),
                    loop_event_id(iteration, "human-decision"),
                )
            });
            let _ = request
                .response
                .send(admitted.as_ref().map(|_| ()).map_err(Clone::clone));
            if let Ok(next_graph) = admitted {
                terminal_report.human_decision_receipt = Some(decision.clone());
                match decision.decision {
                    HumanDecision::Approved => {
                        return Some(next_graph.expect("approved gate admits a graph"));
                    }
                    HumanDecision::Rejected => return None,
                    HumanDecision::NeedsQuestion | HumanDecision::PatchRequested => {}
                }
            }
        }
    }

    async fn run_loop(
        &self,
        request: GraphLoopRunRequest,
        runtime: &TokioAgentRuntime,
        captured_events: Option<marlin_agent_runtime::RuntimeEventStream>,
        mut review_requests: Option<mpsc::Receiver<HumanReviewRequest>>,
    ) -> Vec<GraphLoopIterationReport> {
        if request.stop_policy.max_iterations == Some(0) {
            return Vec::new();
        }

        let GraphLoopRunRequest {
            initial_request,
            policy_profile,
            governance_policy: _,
            stop_policy,
            iteration_budget,
            evidence_policy,
        } = request;
        let started_at = Instant::now();
        let runtime_policy =
            EffectiveGraphLoopPolicy::from_request(evidence_policy, policy_profile.as_ref());
        let base_run_id = initial_request.run_id.clone();
        let initial_graph_id = initial_request.graph.graph_id.clone();
        let mut captured_events = captured_events;
        let mut execution_request = initial_request;
        let mut reports = Vec::new();
        record_loop_started(runtime, &base_run_id, &initial_graph_id);
        let registered_run_id = RunId::new(&base_run_id);

        'run: loop {
            let run_status = runtime
                .graph_loop_runs()
                .read_registry(|registry| registry.run_status(&registered_run_id));
            if matches!(run_status, Some(GraphLoopRunStatus::Cancelling)) {
                runtime.graph_loop_runs().with_registry(|registry| {
                    let _ = registry.complete_run(
                        &registered_run_id,
                        GraphLoopExecutionStatus::Cancelled,
                        elapsed_loop_ms(started_at),
                        loop_event_id(reports.len() as u64, "cancelled"),
                    );
                });
                break;
            }
            if matches!(run_status, Some(GraphLoopRunStatus::Cancelled)) {
                break;
            }
            let iteration = reports.len() as u64;
            let (execution_result, mut iteration_events) = self
                .execute_iteration_with_capture(
                    execution_request,
                    iteration_budget.clone(),
                    runtime,
                    captured_events.as_mut(),
                )
                .await;
            iteration_events.extend(drain_captured_events(captured_events.as_mut()));
            let decision = self
                .next_iteration_decision(
                    &base_run_id,
                    iteration,
                    &execution_result,
                    &stop_policy,
                    &runtime_policy,
                    started_at,
                )
                .await;
            let failure_classification_receipt = failure_classification_receipt(
                &base_run_id,
                iteration,
                &execution_result,
                &decision.next_action,
                &runtime_policy.failure_policy,
            );
            let next_graph = continued_graph(&decision.next_action);
            let observed_at_ms = elapsed_loop_ms(started_at);
            record_loop_progress(runtime, &base_run_id, iteration, observed_at_ms);

            reports.push(iteration_report(
                iteration,
                execution_result,
                &runtime_policy.evidence_policy,
                iteration_events,
                decision,
                failure_classification_receipt,
            ));

            let Some(next_graph) = next_graph else {
                let terminal_report = reports
                    .last_mut()
                    .expect("terminal report should exist before loop stop");
                if let Some(gate) = terminal_report.human_gate_receipt.clone() {
                    record_loop_deferred(runtime, gate, elapsed_loop_ms(started_at));
                    if let Some(receiver) = review_requests.as_mut()
                        && let Some(approved_graph) = Self::await_human_gate_decision(
                            runtime,
                            &base_run_id,
                            iteration,
                            started_at,
                            receiver,
                            terminal_report,
                        )
                        .await
                    {
                        execution_request = continuation_execution_request(
                            &base_run_id,
                            iteration + 1,
                            approved_graph,
                        );
                        continue 'run;
                    }
                } else {
                    record_loop_completed(
                        runtime,
                        &base_run_id,
                        terminal_report.iteration,
                        &terminal_report.execution_result,
                        elapsed_loop_ms(started_at),
                    );
                }
                break;
            };
            execution_request =
                continuation_execution_request(&base_run_id, iteration + 1, next_graph);
        }

        reports
    }

    async fn execute_iteration(
        &self,
        mut execution_request: marlin_agent_protocol::GraphLoopExecutionRequest,
        iteration_budget: Option<marlin_agent_protocol::GraphLoopExecutionBudget>,
        runtime: &TokioAgentRuntime,
    ) -> GraphLoopExecutionResult {
        if let Some(iteration_budget) = iteration_budget {
            execution_request = execution_request.with_budget(iteration_budget);
        }

        match self
            .kernel
            .spawn_execution(execution_request, runtime)
            .join()
            .await
        {
            Ok(execution_result) => execution_result,
            Err(error) => GraphLoopExecutionResult::failed(
                self.kernel.snapshot(),
                vec![format!(
                    "graph_loop_controller.execution_task_join_failed:{error}"
                )],
            ),
        }
    }

    async fn next_iteration_decision(
        &self,
        base_run_id: &str,
        iteration: u64,
        execution_result: &GraphLoopExecutionResult,
        stop_policy: &GraphLoopStopPolicy,
        runtime_policy: &EffectiveGraphLoopPolicy,
        started_at: Instant,
    ) -> NextIterationDecision {
        if execution_result.status != GraphLoopExecutionStatus::Completed
            && stop_policy.stop_on_failed_execution
        {
            let terminal_decision =
                terminal_continuation_decision(base_run_id, iteration, execution_result);
            return NextIterationDecision {
                next_action: GraphLoopNextAction::StopFailed,
                continuation_receipt: terminal_decision.receipt,
                human_gate_receipt: None,
            };
        }
        if !allows_another_iteration(stop_policy, iteration, started_at) {
            let terminal_decision =
                terminal_continuation_decision(base_run_id, iteration, execution_result);
            return NextIterationDecision {
                next_action: next_action_for_execution_result(execution_result),
                continuation_receipt: terminal_decision.receipt,
                human_gate_receipt: None,
            };
        }

        let planner_decision = self
            .continuation_planner
            .decide(GraphLoopContinuationInput {
                run_id: RunId::new(base_run_id),
                iteration_id: GraphLoopIterationId::new(iteration),
                execution_result: execution_result.clone(),
            })
            .await;
        let planner_decision =
            enforce_continuation_policy(planner_decision, runtime_policy, base_run_id, iteration);
        let planned = next_action_for_continuation_decision(&planner_decision, execution_result);
        if requires_unverified_root_cause_gate(runtime_policy, execution_result, &planned) {
            let reason = "graph_loop.policy_profile.unverified_root_cause_requires_human_gate";
            return NextIterationDecision {
                next_action: GraphLoopNextAction::EscalateToHuman {
                    reason: reason.to_owned(),
                },
                continuation_receipt: policy_profile_defer_receipt(
                    base_run_id,
                    iteration,
                    reason,
                    runtime_policy.profile_id.as_deref(),
                )
                .with_diagnostic("proposed_next_action=continue_with_graph"),
                human_gate_receipt: Some(
                    HumanGateReceipt::new(
                        format!("human-gate:{base_run_id}:{iteration}"),
                        base_run_id,
                        iteration,
                        reason,
                    )
                    .with_required_review(HumanReviewKind::General)
                    .with_proposed_next_action(planned),
                ),
            };
        }
        if stop_policy.human_gate_required
            && matches!(planned, GraphLoopNextAction::ContinueWithGraph(_))
        {
            let reason = "graph_loop.human_gate_required";
            NextIterationDecision {
                next_action: GraphLoopNextAction::EscalateToHuman {
                    reason: reason.to_owned(),
                },
                continuation_receipt: GraphLoopContinuationReceipt::new(
                    base_run_id,
                    iteration,
                    GraphLoopContinuationAction::Defer {
                        reason: reason.to_owned(),
                    },
                )
                .with_diagnostic("proposed_next_action=continue_with_graph"),
                human_gate_receipt: Some(
                    HumanGateReceipt::new(
                        format!("human-gate:{base_run_id}:{iteration}"),
                        base_run_id,
                        iteration,
                        reason,
                    )
                    .with_required_review(HumanReviewKind::General)
                    .with_proposed_next_action(planned),
                ),
            }
        } else {
            NextIterationDecision {
                next_action: planned,
                continuation_receipt: planner_decision.receipt,
                human_gate_receipt: None,
            }
        }
    }
}

fn record_loop_started(runtime: &TokioAgentRuntime, run_id: &str, graph_id: &str) {
    runtime.graph_loop_runs().with_registry(|registry| {
        let _ = registry.start_run(RunId::new(run_id), GraphId::new(graph_id), 0);
    });
}

fn record_loop_progress(
    runtime: &TokioAgentRuntime,
    run_id: &str,
    iteration: u64,
    observed_at_ms: u64,
) {
    runtime.graph_loop_runs().with_registry(|registry| {
        let _ = registry.record_progress(GraphLoopRunProgressUpdate::new(
            RunId::new(run_id),
            GraphLoopIterationId::new(iteration),
            observed_at_ms,
            loop_event_id(iteration, "progress"),
        ));
    });
}

fn record_loop_completed(
    runtime: &TokioAgentRuntime,
    run_id: &str,
    iteration: u64,
    execution_result: &GraphLoopExecutionResult,
    observed_at_ms: u64,
) {
    runtime.graph_loop_runs().with_registry(|registry| {
        let _ = registry.complete_run(
            &RunId::new(run_id),
            execution_result.status.clone(),
            observed_at_ms,
            loop_event_id(iteration, "terminal"),
        );
    });
}

fn record_loop_deferred(runtime: &TokioAgentRuntime, gate: HumanGateReceipt, observed_at_ms: u64) {
    let iteration = gate.iteration_id.get();
    runtime.graph_loop_runs().with_registry(|registry| {
        registry
            .defer_run(gate, observed_at_ms, loop_event_id(iteration, "human-gate"))
            .expect("controller-produced gate must match active run iteration");
    });
}

fn loop_event_id(iteration: u64, kind: &str) -> GraphLoopEventId {
    GraphLoopEventId::new(format!("loop.iteration.{iteration}.{kind}"))
}

fn elapsed_loop_ms(started_at: Instant) -> u64 {
    let elapsed_ms = started_at.elapsed().as_millis();
    elapsed_ms.min(u128::from(u64::MAX)) as u64
}

impl GraphLoopController for TokioGraphLoopController {
    fn spawn_loop(
        &self,
        request: GraphLoopRunRequest,
        runtime: &TokioAgentRuntime,
    ) -> RuntimeTask<Vec<GraphLoopIterationReport>> {
        self.spawn_loop_with_review(request, runtime, None)
    }
}
