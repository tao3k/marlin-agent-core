// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Pure receipt, policy-profile, failure-classification, and continuation helpers for `controller`.

use std::time::{Duration, Instant};

use marlin_agent_protocol::{
    AgentExecutionTrace, FailureClassificationReceipt, GraphId, GraphLoopContinuationAction,
    GraphLoopContinuationDecision, GraphLoopContinuationReceipt, GraphLoopEvidencePolicy,
    GraphLoopExecutionResult, GraphLoopExecutionStatus, GraphLoopFailureKind,
    GraphLoopIterationReport, GraphLoopNextAction, GraphLoopStopPolicy, GraphNodeExecutionStatus,
    HumanGateReceipt, LoopContinuationPolicy, LoopEvidenceCapturePolicy, LoopFailurePolicy,
    LoopGraph, LoopPolicyProfile, RunId,
};

pub(super) struct NextIterationDecision {
    pub(super) next_action: GraphLoopNextAction,
    pub(super) continuation_receipt: GraphLoopContinuationReceipt,
    pub(super) human_gate_receipt: Option<HumanGateReceipt>,
}

#[derive(Clone, Debug)]
pub(super) struct EffectiveGraphLoopPolicy {
    pub(super) profile_id: Option<String>,
    pub(super) evidence_policy: GraphLoopEvidencePolicy,
    pub(super) continuation_policy: LoopContinuationPolicy,
    pub(super) failure_policy: LoopFailurePolicy,
    pub(super) require_human_gate_for_unverified_root_cause: bool,
}

impl EffectiveGraphLoopPolicy {
    pub(super) fn from_request(
        evidence_policy: GraphLoopEvidencePolicy,
        policy_profile: Option<&LoopPolicyProfile>,
    ) -> Self {
        let Some(policy_profile) = policy_profile else {
            return Self {
                profile_id: None,
                evidence_policy,
                continuation_policy: LoopContinuationPolicy::default(),
                failure_policy: LoopFailurePolicy::default(),
                require_human_gate_for_unverified_root_cause: false,
            };
        };

        Self {
            profile_id: Some(policy_profile.profile_id.as_str().to_owned()),
            evidence_policy: evidence_policy_from_profile(&policy_profile.evidence_policy),
            continuation_policy: policy_profile.continuation_policy.clone(),
            failure_policy: policy_profile.failure_policy.clone(),
            require_human_gate_for_unverified_root_cause: policy_profile
                .human_gate_policy
                .require_for_unverified_root_cause,
        }
    }
}

fn evidence_policy_from_profile(
    evidence_policy: &LoopEvidenceCapturePolicy,
) -> GraphLoopEvidencePolicy {
    GraphLoopEvidencePolicy {
        capture_runtime_events: evidence_policy.capture_events,
        capture_node_receipts: evidence_policy.capture_node_receipts,
        capture_trace: evidence_policy.capture_trace,
        replayable: evidence_policy.replayable,
    }
}

pub(super) fn next_action_for_execution_result(
    execution_result: &GraphLoopExecutionResult,
) -> GraphLoopNextAction {
    match &execution_result.status {
        GraphLoopExecutionStatus::Completed => GraphLoopNextAction::StopCompleted,
        GraphLoopExecutionStatus::Cancelled | GraphLoopExecutionStatus::Failed => {
            GraphLoopNextAction::StopFailed
        }
    }
}

pub(super) fn iteration_report(
    iteration: u64,
    execution_result: GraphLoopExecutionResult,
    evidence_policy: &GraphLoopEvidencePolicy,
    captured_events: Vec<marlin_agent_runtime::RuntimeEvent>,
    decision: NextIterationDecision,
    failure_classification_receipt: Option<FailureClassificationReceipt>,
) -> GraphLoopIterationReport {
    let trace = (evidence_policy.capture_trace || evidence_policy.capture_runtime_events)
        .then(|| trace_from_execution_result(&execution_result, captured_events));
    let mut report_result = execution_result;
    if !evidence_policy.capture_node_receipts {
        report_result.node_receipts.clear();
    }

    let mut report = GraphLoopIterationReport::new(iteration, report_result, decision.next_action)
        .with_continuation_receipt(decision.continuation_receipt);
    if let Some(receipt) = decision.human_gate_receipt {
        report = report.with_human_gate_receipt(receipt);
    }
    if let Some(receipt) = failure_classification_receipt {
        report = report.with_failure_classification_receipt(receipt);
    }
    match trace {
        Some(trace) => report.with_trace(trace),
        None => report,
    }
}

pub(super) fn drain_captured_events(
    captured_events: Option<&mut marlin_agent_runtime::RuntimeEventStream>,
) -> Vec<marlin_agent_runtime::RuntimeEvent> {
    let Some(captured_events) = captured_events else {
        return Vec::new();
    };

    let mut events = Vec::new();
    while let Some(event) = captured_events.try_next() {
        events.push(event);
    }
    events
}

pub(super) fn allows_another_iteration(
    stop_policy: &GraphLoopStopPolicy,
    iteration: u64,
    started_at: Instant,
) -> bool {
    let has_iteration_budget = stop_policy
        .max_iterations
        .is_none_or(|max_iterations| iteration + 1 < max_iterations);
    let has_duration_budget = stop_policy.max_duration_ms.is_none_or(|max_duration_ms| {
        started_at.elapsed() < Duration::from_millis(max_duration_ms)
    });
    has_iteration_budget && has_duration_budget
}

pub(super) fn terminal_continuation_decision(
    base_run_id: &str,
    iteration: u64,
    execution_result: &GraphLoopExecutionResult,
) -> GraphLoopContinuationDecision {
    GraphLoopContinuationDecision::new(GraphLoopContinuationReceipt::new(
        base_run_id,
        iteration,
        terminal_continuation_action_for_execution_result(execution_result),
    ))
}

pub(super) fn terminal_continuation_action_for_execution_result(
    execution_result: &GraphLoopExecutionResult,
) -> GraphLoopContinuationAction {
    match execution_result.status {
        GraphLoopExecutionStatus::Completed => GraphLoopContinuationAction::Accept,
        GraphLoopExecutionStatus::Cancelled => GraphLoopContinuationAction::Deny {
            reason: "graph_loop.execution_cancelled".to_owned(),
        },
        GraphLoopExecutionStatus::Failed => GraphLoopContinuationAction::Deny {
            reason: "graph_loop.execution_failed".to_owned(),
        },
    }
}

pub(super) fn next_action_for_continuation_decision(
    decision: &GraphLoopContinuationDecision,
    execution_result: &GraphLoopExecutionResult,
) -> GraphLoopNextAction {
    match &decision.receipt.action {
        GraphLoopContinuationAction::Accept => next_action_for_execution_result(execution_result),
        GraphLoopContinuationAction::Deny { .. } => GraphLoopNextAction::StopFailed,
        GraphLoopContinuationAction::Defer { reason } => GraphLoopNextAction::EscalateToHuman {
            reason: reason.clone(),
        },
        GraphLoopContinuationAction::Rewrite { graph, .. } => {
            GraphLoopNextAction::ContinueWithGraph(graph.clone())
        }
    }
}

pub(super) fn enforce_continuation_policy(
    decision: GraphLoopContinuationDecision,
    runtime_policy: &EffectiveGraphLoopPolicy,
    base_run_id: &str,
    iteration: u64,
) -> GraphLoopContinuationDecision {
    if runtime_policy.profile_id.is_none()
        || continuation_action_allowed(
            &decision.receipt.action,
            &runtime_policy.continuation_policy,
        )
    {
        return decision;
    }

    let disabled_action = continuation_action_kind(&decision.receipt.action);
    let reason = "graph_loop.policy_profile.continuation_action_disabled";
    let action = fallback_disabled_continuation_action(&runtime_policy.continuation_policy, reason);
    let mut receipt = GraphLoopContinuationReceipt::new(base_run_id, iteration, action)
        .with_diagnostic(format!("disabled_continuation_action={disabled_action}"));
    if let Some(profile_id) = runtime_policy.profile_id.as_deref() {
        receipt = receipt.with_diagnostic(format!("policy_profile={profile_id}"));
    }

    GraphLoopContinuationDecision::new(receipt)
}

fn continuation_action_allowed(
    action: &GraphLoopContinuationAction,
    continuation_policy: &LoopContinuationPolicy,
) -> bool {
    match action {
        GraphLoopContinuationAction::Accept => continuation_policy.allow_accept.as_bool(),
        GraphLoopContinuationAction::Deny { .. } => continuation_policy.allow_deny.as_bool(),
        GraphLoopContinuationAction::Defer { .. } => continuation_policy.allow_defer.as_bool(),
        GraphLoopContinuationAction::Rewrite { .. } => continuation_policy.allow_rewrite.as_bool(),
    }
}

fn continuation_action_kind(action: &GraphLoopContinuationAction) -> &'static str {
    match action {
        GraphLoopContinuationAction::Accept => "accept",
        GraphLoopContinuationAction::Deny { .. } => "deny",
        GraphLoopContinuationAction::Defer { .. } => "defer",
        GraphLoopContinuationAction::Rewrite { .. } => "rewrite",
    }
}

fn fallback_disabled_continuation_action(
    continuation_policy: &LoopContinuationPolicy,
    reason: &str,
) -> GraphLoopContinuationAction {
    if continuation_policy.allow_defer.as_bool() {
        GraphLoopContinuationAction::Defer {
            reason: reason.to_owned(),
        }
    } else if continuation_policy.allow_deny.as_bool() {
        GraphLoopContinuationAction::Deny {
            reason: reason.to_owned(),
        }
    } else {
        GraphLoopContinuationAction::Defer {
            reason: "graph_loop.policy_profile.no_allowed_terminal_action".to_owned(),
        }
    }
}

pub(super) fn requires_unverified_root_cause_gate(
    runtime_policy: &EffectiveGraphLoopPolicy,
    execution_result: &GraphLoopExecutionResult,
    planned: &GraphLoopNextAction,
) -> bool {
    runtime_policy.profile_id.is_some()
        && runtime_policy.require_human_gate_for_unverified_root_cause
        && execution_result.status != GraphLoopExecutionStatus::Completed
        && matches!(planned, GraphLoopNextAction::ContinueWithGraph(_))
}

pub(super) fn policy_profile_defer_receipt(
    base_run_id: &str,
    iteration: u64,
    reason: &str,
    profile_id: Option<&str>,
) -> GraphLoopContinuationReceipt {
    let mut receipt = GraphLoopContinuationReceipt::new(
        base_run_id,
        iteration,
        GraphLoopContinuationAction::Defer {
            reason: reason.to_owned(),
        },
    );
    if let Some(profile_id) = profile_id {
        receipt = receipt.with_diagnostic(format!("policy_profile={profile_id}"));
    }
    receipt
}

pub(super) fn failure_classification_receipt(
    base_run_id: &str,
    iteration: u64,
    execution_result: &GraphLoopExecutionResult,
    next_action: &GraphLoopNextAction,
    failure_policy: &LoopFailurePolicy,
) -> Option<FailureClassificationReceipt> {
    if !failure_policy.classify_failure {
        return None;
    }
    if execution_result.status == GraphLoopExecutionStatus::Completed {
        return None;
    }

    let mut diagnostics = execution_result.diagnostics.clone();
    diagnostics.extend(
        execution_result
            .node_receipts
            .iter()
            .flat_map(|receipt| receipt.diagnostics.iter().cloned()),
    );
    let failure_kind = classify_failure(&diagnostics);
    let mut receipt = FailureClassificationReceipt::new(
        format!("failure:{base_run_id}:{iteration}"),
        base_run_id,
        iteration,
        failure_kind.clone(),
    )
    .with_retryable(matches!(
        failure_kind,
        GraphLoopFailureKind::TransientFailure
            | GraphLoopFailureKind::ToolUsageFailure
            | GraphLoopFailureKind::ContextFailure
    ))
    .with_requires_human(matches!(failure_kind, GraphLoopFailureKind::PolicyFailure));

    for node_receipt in execution_result
        .node_receipts
        .iter()
        .filter(|node_receipt| node_receipt.status == GraphNodeExecutionStatus::Failed)
    {
        receipt = receipt.with_source_node(node_receipt.node_id.clone());
    }
    for diagnostic in diagnostics {
        receipt = receipt.with_diagnostic(diagnostic);
    }
    if let GraphLoopNextAction::ContinueWithGraph(graph) = next_action {
        receipt = receipt.with_suggested_recovery_graph(graph.clone());
    }

    Some(receipt)
}

fn classify_failure(diagnostics: &[String]) -> GraphLoopFailureKind {
    let normalized = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.to_ascii_lowercase())
        .collect::<Vec<_>>();
    if normalized
        .iter()
        .any(|diagnostic| diagnostic.contains("sandbox") || diagnostic.contains("denied"))
    {
        GraphLoopFailureKind::PolicyFailure
    } else if normalized.iter().any(|diagnostic| {
        diagnostic.contains("process-command")
            || diagnostic.contains("tool")
            || diagnostic.contains("executor")
    }) {
        GraphLoopFailureKind::ToolUsageFailure
    } else if normalized
        .iter()
        .any(|diagnostic| diagnostic.contains("verify") || diagnostic.contains("assert"))
    {
        GraphLoopFailureKind::VerificationFailure
    } else if normalized
        .iter()
        .any(|diagnostic| diagnostic.contains("content") || diagnostic.contains("context"))
    {
        GraphLoopFailureKind::ContextFailure
    } else if normalized
        .iter()
        .any(|diagnostic| diagnostic.contains("join_failed") || diagnostic.contains("timeout"))
    {
        GraphLoopFailureKind::TransientFailure
    } else {
        GraphLoopFailureKind::Unknown
    }
}

pub(super) fn continued_graph(next_action: &GraphLoopNextAction) -> Option<LoopGraph> {
    match next_action {
        GraphLoopNextAction::ContinueWithGraph(graph) => Some(graph.clone()),
        GraphLoopNextAction::StopCompleted
        | GraphLoopNextAction::StopFailed
        | GraphLoopNextAction::EscalateToHuman { .. } => None,
    }
}

pub(super) fn continuation_execution_request(
    base_run_id: &str,
    iteration: u64,
    graph: LoopGraph,
) -> marlin_agent_protocol::GraphLoopExecutionRequest {
    marlin_agent_protocol::GraphLoopExecutionRequest::new(
        format!("{base_run_id}:iteration-{iteration}"),
        graph,
    )
}

fn trace_from_execution_result(
    execution_result: &GraphLoopExecutionResult,
    captured_events: Vec<marlin_agent_runtime::RuntimeEvent>,
) -> AgentExecutionTrace {
    AgentExecutionTrace::new(
        RunId::new(execution_result.snapshot.run_id.clone()),
        GraphId::new(execution_result.snapshot.graph_id.clone()),
        execution_result.status.clone(),
    )
    .with_events(captured_events)
    .with_diagnostics(execution_result.diagnostics.clone())
}
