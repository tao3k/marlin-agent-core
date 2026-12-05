// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Hook dispatch execution engine, policy evaluation, and dynamic action application.

use std::sync::Arc;

use marlin_agent_protocol::{
    HookDispatchPolicyReceipt, HookDispatchPolicyReceiptInput, HookDispatchSelectionReceipt,
    HookEventName, HookExecutionMode, HookPolicyDecision, HookPolicyDecisionReason,
    HookPolicyDecisionReceipt, HookPolicyDynamicActionApplicationReceipt,
    HookPolicyDynamicActionKind, HookPolicyExtension, HookPolicyMode, HookRunStatus,
    HookRunSummary, HookTrustStatus,
};
use marlin_agent_runtime::{RuntimeContext, TokioAgentRuntime, observability};
use tracing::Instrument;

use crate::dynamic_actions::{
    HookRegistrationCatalog, apply_dynamic_policy_actions, apply_dynamic_registry_actions,
};

use super::registry::{
    HookActionContext, HookActionProvider, HookInvocation, HookRegistration, HookRegistry,
    MAX_CONCURRENT_ASYNC_HOOKS, MAX_DYNAMIC_POLICY_ACTIONS, RegisteredHookActionProvider,
    RegisteredHookRegistrationCatalog, hook_run_span,
};

/// Dispatch policy that decides whether selected hook registrations may run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookDispatchPolicy {
    mode: HookPolicyMode,
    extension: HookPolicyExtension,
}

impl HookDispatchPolicy {
    /// Creates a dispatch policy from a protocol policy mode.
    pub fn from_mode(mode: HookPolicyMode) -> Self {
        Self {
            mode,
            extension: HookPolicyExtension::none(),
        }
    }

    /// Creates an observe-only policy that records decisions without blocking.
    pub fn observe_only() -> Self {
        Self::from_mode(HookPolicyMode::ObserveOnly)
    }

    /// Creates a policy that only allows trusted or managed hook sources.
    pub fn enforce_trusted() -> Self {
        Self::from_mode(HookPolicyMode::EnforceTrusted)
    }

    /// Returns the protocol policy mode.
    pub fn mode(&self) -> &HookPolicyMode {
        &self.mode
    }

    /// Returns the optional policy extension boundary.
    pub fn extension(&self) -> &HookPolicyExtension {
        &self.extension
    }

    /// Returns a dispatch policy with a different extension boundary.
    pub fn with_extension(mut self, extension: HookPolicyExtension) -> Self {
        self.extension = extension;
        self
    }

    fn evaluate(
        &self,
        invocation: &HookInvocation,
        registrations: &[HookRegistration],
    ) -> HookDispatchPolicyReceipt {
        HookDispatchPolicyReceipt::new(HookDispatchPolicyReceiptInput {
            event_name: invocation.event_name.clone(),
            invocation_agent_scope: invocation.agent_scope.clone(),
            decision_context: invocation.decision_context.clone(),
            mode: self.mode.clone(),
            extension: self.extension.clone(),
            actions: Vec::new(),
            decisions: registrations
                .iter()
                .map(|registration| self.evaluate_registration(registration))
                .collect(),
        })
    }

    fn evaluate_registration(&self, registration: &HookRegistration) -> HookPolicyDecisionReceipt {
        let (decision, reason) = self.registration_decision(registration);
        HookPolicyDecisionReceipt {
            hook_id: registration.id.clone().into(),
            event_name: registration.event_name.clone(),
            handler_type: registration.handler_type.clone(),
            scope: registration.scope.clone(),
            agent_scope: registration.agent_scope.clone(),
            source_path: registration.source_path.clone(),
            source: registration.source.clone(),
            trust: registration.trust.clone(),
            decision,
            reason,
        }
    }

    fn registration_decision(
        &self,
        registration: &HookRegistration,
    ) -> (HookPolicyDecision, HookPolicyDecisionReason) {
        match (&self.mode, &registration.trust) {
            (_, HookTrustStatus::Managed) => (
                HookPolicyDecision::Allowed,
                HookPolicyDecisionReason::ManagedSource,
            ),
            (_, HookTrustStatus::Trusted) => (
                HookPolicyDecision::Allowed,
                HookPolicyDecisionReason::TrustedSource,
            ),
            (HookPolicyMode::ObserveOnly, HookTrustStatus::Untrusted) => (
                HookPolicyDecision::Allowed,
                HookPolicyDecisionReason::UntrustedAllowedByObserveOnly,
            ),
            (HookPolicyMode::ObserveOnly, HookTrustStatus::Modified) => (
                HookPolicyDecision::Allowed,
                HookPolicyDecisionReason::ModifiedAllowedByObserveOnly,
            ),
            (HookPolicyMode::EnforceTrusted, HookTrustStatus::Untrusted) => (
                HookPolicyDecision::Rejected,
                HookPolicyDecisionReason::UntrustedRejected,
            ),
            (HookPolicyMode::EnforceTrusted, HookTrustStatus::Modified) => (
                HookPolicyDecision::Rejected,
                HookPolicyDecisionReason::ModifiedRejected,
            ),
        }
    }
}

impl Default for HookDispatchPolicy {
    fn default() -> Self {
        Self::observe_only()
    }
}

/// Dispatches hook invocations through a registry.
#[derive(Clone, Default)]
pub struct HookDispatcher {
    registry: HookRegistry,
    policy: HookDispatchPolicy,
    action_provider: Option<Arc<RegisteredHookActionProvider>>,
    registration_catalog: Option<Arc<RegisteredHookRegistrationCatalog>>,
}

impl HookDispatcher {
    /// Creates a dispatcher from an ordered registry.
    pub fn new(registry: HookRegistry) -> Self {
        Self {
            registry,
            policy: HookDispatchPolicy::default(),
            action_provider: None,
            registration_catalog: None,
        }
    }

    /// Returns the dispatcher registry.
    pub fn registry(&self) -> &HookRegistry {
        &self.registry
    }

    /// Returns the dispatcher policy.
    pub fn policy(&self) -> &HookDispatchPolicy {
        &self.policy
    }

    /// Returns the optional extension action provider.
    pub fn action_provider(&self) -> Option<&RegisteredHookActionProvider> {
        self.action_provider.as_deref()
    }

    /// Returns the optional runtime registration catalog.
    pub fn registration_catalog(&self) -> Option<&RegisteredHookRegistrationCatalog> {
        self.registration_catalog.as_deref()
    }

    /// Returns a dispatcher with a different policy.
    pub fn with_policy(mut self, policy: HookDispatchPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Returns a dispatcher with an extension action provider.
    pub fn with_action_provider<F>(mut self, provider: Arc<F>) -> Self
    where
        F: HookActionProvider + Send + Sync + 'static,
    {
        self.action_provider = Some(provider);
        self
    }

    /// Returns a dispatcher with an extension-requested registration catalog.
    pub fn with_registration_catalog<C>(mut self, catalog: Arc<C>) -> Self
    where
        C: HookRegistrationCatalog<HookRegistration> + Send + Sync + 'static,
    {
        let catalog: Arc<RegisteredHookRegistrationCatalog> = catalog;
        self.registration_catalog = Some(catalog);
        self
    }

    /// Runs matching hooks and returns their receipts.
    pub async fn dispatch(
        &self,
        runtime: &TokioAgentRuntime,
        invocation: HookInvocation,
    ) -> HookDispatchReport {
        self.dispatch_with_context(runtime.context(), invocation)
            .await
    }

    /// Runs matching hooks with an existing runtime context and returns their receipts.
    pub async fn dispatch_with_context(
        &self,
        context: RuntimeContext,
        invocation: HookInvocation,
    ) -> HookDispatchReport {
        let prepared = self.prepare_dispatch(invocation);
        let runs = run_permitted_hook_registrations(
            context,
            prepared.invocation.clone(),
            prepared.registrations,
        )
        .instrument(observability::hook_dispatch_span(
            &prepared.invocation.event_name,
            prepared.registration_count,
        ))
        .await;

        HookDispatchReport {
            event_name: prepared.invocation.event_name,
            selection: prepared.selection,
            policy: prepared.policy,
            applied_actions: prepared.applied_actions,
            runs,
        }
    }

    fn prepare_dispatch(&self, invocation: HookInvocation) -> PreparedHookDispatch {
        let (mut registrations, mut selection) = self.registry.matching(&invocation);
        let mut policy = self.policy.evaluate(&invocation, &registrations);
        if let Some(provider) = &self.action_provider {
            let mut proposed = provider.propose_actions(HookActionContext {
                invocation: &invocation,
                policy_receipt: &policy,
            });
            proposed.truncate(MAX_DYNAMIC_POLICY_ACTIONS);
            policy.actions = proposed;
        }
        let mut applied_actions = Vec::new();
        if policy.actions.iter().any(|action| {
            matches!(
                action.kind,
                HookPolicyDynamicActionKind::Register | HookPolicyDynamicActionKind::Unregister
            )
        }) {
            let mut dispatch_registry = self.registry.clone();
            let application = apply_dynamic_registry_actions(
                &mut dispatch_registry,
                &policy.actions,
                self.registration_catalog.as_deref(),
            );
            applied_actions = application.receipts;
            if application.changed {
                (registrations, selection) = dispatch_registry.matching(&invocation);
                let mut rechecked = self.policy.evaluate(&invocation, &registrations);
                rechecked.actions = policy.actions;
                policy = rechecked;
            }
        }
        let policy_application = apply_dynamic_policy_actions(invocation.message, policy);
        let invocation = HookInvocation {
            message: policy_application.message,
            ..invocation
        };
        let policy = policy_application.policy;
        applied_actions.extend(policy_application.receipts);
        let registrations = permitted_registrations(registrations, &policy);

        PreparedHookDispatch {
            registration_count: registrations.len(),
            invocation,
            selection,
            policy,
            applied_actions,
            registrations,
        }
    }
}

struct PreparedHookDispatch {
    registration_count: usize,
    invocation: HookInvocation,
    selection: HookDispatchSelectionReceipt,
    policy: HookDispatchPolicyReceipt,
    applied_actions: Vec<HookPolicyDynamicActionApplicationReceipt>,
    registrations: Vec<HookRegistration>,
}

/// Receipt collection for one hook event dispatch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookDispatchReport {
    pub event_name: HookEventName,
    pub selection: HookDispatchSelectionReceipt,
    pub policy: HookDispatchPolicyReceipt,
    pub applied_actions: Vec<HookPolicyDynamicActionApplicationReceipt>,
    pub runs: Vec<HookRunSummary>,
}

impl HookDispatchReport {
    /// Returns true when every hook completed successfully.
    pub fn is_success(&self) -> bool {
        self.policy.is_success()
            && self
                .runs
                .iter()
                .all(|run| run.status == HookRunStatus::Completed)
    }
}

struct AbortOnDropHandle<T>(Option<tokio::task::JoinHandle<T>>);

impl<T> AbortOnDropHandle<T> {
    fn new(handle: tokio::task::JoinHandle<T>) -> Self {
        Self(Some(handle))
    }

    async fn join(mut self) -> Result<T, tokio::task::JoinError> {
        let result = self
            .0
            .as_mut()
            .expect("abort-on-drop hook handle awaited once")
            .await;
        // Disarm only after the task resolves; if `join` is cancelled mid-await,
        // `self.0` stays `Some(handle)` so `Drop` aborts the in-flight task.
        self.0 = None;
        result
    }
}

impl<T> Drop for AbortOnDropHandle<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

async fn run_permitted_hook_registrations(
    context: RuntimeContext,
    invocation: HookInvocation,
    registrations: Vec<HookRegistration>,
) -> Vec<HookRunSummary> {
    let mut runs = Vec::new();
    let mut async_runs = Vec::new();
    let concurrency_limiter = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_ASYNC_HOOKS));

    for registration in registrations {
        match registration.execution_mode {
            HookExecutionMode::Sync => {
                let span = hook_run_span(&registration);
                let summary = registration
                    .handler
                    .run_hook(invocation.clone(), context.child_context())
                    .instrument(span)
                    .await;
                runs.push(apply_registration_metadata(&registration, summary));
            }
            HookExecutionMode::Async => {
                let task = AbortOnDropHandle::new(registration.run(
                    context.child_context(),
                    invocation.clone(),
                    Arc::clone(&concurrency_limiter),
                ));
                async_runs.push((registration, task));
            }
        }
    }

    for (registration, task) in async_runs {
        let summary = match task.join().await {
            Ok(summary) => summary,
            Err(error) => {
                tracing::warn!(
                    hook_id = %registration.id,
                    hook_event = ?registration.event_name,
                    error = %error,
                    "async hook task join failed"
                );
                failed_join_summary(&registration, &invocation, error.to_string())
            }
        };
        runs.push(apply_registration_metadata(&registration, summary));
    }

    runs
}

fn permitted_registrations(
    registrations: Vec<HookRegistration>,
    policy: &HookDispatchPolicyReceipt,
) -> Vec<HookRegistration> {
    registrations
        .into_iter()
        .zip(policy.decisions.iter())
        .filter(|(_, decision)| decision.decision == HookPolicyDecision::Allowed)
        .map(|(registration, _)| registration)
        .collect()
}

fn apply_registration_metadata(
    registration: &HookRegistration,
    mut summary: HookRunSummary,
) -> HookRunSummary {
    summary.event_name = registration.event_name.clone();
    summary.handler_type = registration.handler_type.clone();
    summary.execution_mode = registration.execution_mode.clone();
    summary.scope = registration.scope.clone();
    summary.agent_scope = registration.agent_scope.clone();
    summary.source_path = registration.source_path.clone();
    summary.source = registration.source.clone();
    summary.trust = registration.trust.clone();
    summary.display_order = registration.display_order;
    summary
}

fn failed_join_summary(
    registration: &HookRegistration,
    invocation: &HookInvocation,
    status_message: String,
) -> HookRunSummary {
    let mut summary = HookRunSummary::running(
        registration.id.clone(),
        invocation.event_name.clone(),
        registration.handler_type.clone(),
    );
    summary.status = HookRunStatus::Failed;
    summary.status_message = Some(status_message);
    summary
}
