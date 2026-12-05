// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Hook registration types, Aho-Corasick candidate matching, and registry state.

use std::{collections::BTreeMap, sync::Arc};

use aho_corasick::{AhoCorasick, AhoCorasickBuilder};
use marlin_agent_protocol::{
    HookAgentScope, HookConfigurationVersion, HookDecisionContext, HookDispatchPolicyReceipt,
    HookDispatchSelectionInput, HookDispatchSelectionReceipt, HookEventName, HookExecutionMode, HookHandlerType,
    HookMatcherStrategy, HookMatcherToken, HookPolicyDynamicAction, HookRegistryUpdateKind,
    HookRegistryUpdateReceipt, HookRunId, HookRunSummary, HookScope, HookSelectedCandidateInput,
    HookSelectionCandidateReceipt, HookSelectionSkipReason, HookSkippedCandidateInput, HookSource,
    HookSourcePath, HookTrustStatus,
};
use marlin_agent_runtime::{HookRuntime, RuntimeContext, observability};
use tracing::Instrument;

use crate::dynamic_actions::{HookRegistrationCatalog, HookRegistryActionTarget};
use crate::{HookPathFilter, HookTargetPath};

/// Runtime shape accepted by hook registrations.
pub type RegisteredHookRuntime =
    dyn HookRuntime<Request = HookInvocation, Output = HookRunSummary> + Send + Sync + 'static;

/// Runtime-independent source of typed extension proposals.
pub type RegisteredHookActionProvider = dyn HookActionProvider + Send + Sync + 'static;

/// Runtime catalog that resolves extension-requested hook registrations.
pub type RegisteredHookRegistrationCatalog =
    dyn HookRegistrationCatalog<HookRegistration> + Send + Sync + 'static;

/// Maximum concurrent asynchronous hook tasks permitted per dispatch.
pub(super) const MAX_CONCURRENT_ASYNC_HOOKS: usize = 16;

/// Maximum dynamic policy actions accepted from an extension provider per dispatch.
pub(super) const MAX_DYNAMIC_POLICY_ACTIONS: usize = 64;

/// Runtime task boundary for hook dispatch execution.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct HookDispatchTaskOwner;

impl HookDispatchTaskOwner {
    /// Runtime task boundary: owns spawned hook handler execution and returns the join handle.
    fn spawn(
        handler: Arc<RegisteredHookRuntime>,
        invocation: HookInvocation,
        context: RuntimeContext,
        span: tracing::Span,
        concurrency_limiter: Arc<tokio::sync::Semaphore>,
    ) -> tokio::task::JoinHandle<HookRunSummary> {
        tokio::spawn(
            async move {
                let _permit = concurrency_limiter
                    .acquire_owned()
                    .await
                    .expect("hook dispatch semaphore stays open while tasks are in flight");
                handler.run_hook(invocation, context).await
            }
            .instrument(span),
        )
    }
}

/// Input passed to registered hook runtimes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HookInvocation {
    pub event_name: HookEventName,
    pub agent_scope: HookAgentScope,
    pub decision_context: HookDecisionContext,
    pub message: Option<String>,
    pub(super) target_paths: Vec<HookTargetPath>,
}

impl HookInvocation {
    /// Creates a hook invocation for an event.
    pub fn new(event_name: HookEventName) -> Self {
        Self {
            event_name,
            agent_scope: HookAgentScope::Any,
            decision_context: HookDecisionContext::default(),
            message: None,
            target_paths: Vec::new(),
        }
    }

    /// Assigns the invoking agent runtime scope.
    pub fn with_agent_scope(mut self, agent_scope: HookAgentScope) -> Self {
        self.agent_scope = agent_scope;
        self
    }

    /// Assigns typed context facts for policy selection and extension decisions.
    pub fn with_decision_context(mut self, decision_context: HookDecisionContext) -> Self {
        self.decision_context = decision_context;
        self
    }

    /// Adds session and execution facts from a runtime context to the hook decision context.
    pub fn with_runtime_context(mut self, context: &RuntimeContext) -> Self {
        let session = context.session();
        let mut decision_context = self
            .decision_context
            .with_session_id(session.session_id().as_str().to_owned())
            .with_agent_lineage_node(format!(
                "root_session:{}",
                session.root_session_id().as_str()
            ));
        if let Some(parent_session_id) = session.parent_session_id() {
            decision_context = decision_context
                .with_agent_lineage_node(format!("parent_session:{}", parent_session_id.as_str()));
        }
        if let Some(execution) = context.execution_identity() {
            decision_context = decision_context
                .with_workspace_state(format!("run_id={}", execution.run_id()))
                .with_workspace_state(format!("graph_id={}", execution.graph_id()));
        }
        self.decision_context = decision_context;
        self
    }

    /// Adds a human-readable message to the invocation.
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn with_target_paths(mut self, paths: Vec<HookTargetPath>) -> Self {
        self.target_paths = paths;
        self
    }

    pub fn target_paths(&self) -> &[HookTargetPath] {
        &self.target_paths
    }
}

/// Read-only input supplied after Rust selects registrations and evaluates trust.
#[derive(Clone, Copy, Debug)]
pub struct HookActionContext<'a> {
    pub invocation: &'a HookInvocation,
    pub policy_receipt: &'a HookDispatchPolicyReceipt,
}

/// Extensions propose actions. Rust applies them and owns the final receipt.
pub trait HookActionProvider {
    fn propose_actions(&self, input: HookActionContext<'_>) -> Vec<HookPolicyDynamicAction>;
}

/// Registered hook handler and its ordering metadata.
#[derive(Clone)]
pub struct HookRegistration {
    pub id: String,
    pub event_name: HookEventName,
    pub handler_type: HookHandlerType,
    pub execution_mode: HookExecutionMode,
    pub scope: HookScope,
    pub agent_scope: HookAgentScope,
    pub source_path: Option<HookSourcePath>,
    pub source: HookSource,
    pub trust: HookTrustStatus,
    pub enabled: bool,
    pub display_order: i64,
    pub(super) handler: Arc<RegisteredHookRuntime>,
    path_filter: Option<Arc<HookPathFilter>>,
}

impl HookRegistration {
    /// Creates a hook registration with conservative default metadata.
    pub fn new<H>(
        id: impl Into<String>,
        event_name: HookEventName,
        handler_type: HookHandlerType,
        handler: Arc<H>,
    ) -> Self
    where
        H: HookRuntime<Request = HookInvocation, Output = HookRunSummary>,
    {
        let handler: Arc<RegisteredHookRuntime> = handler;
        Self {
            id: id.into(),
            event_name,
            handler_type,
            execution_mode: HookExecutionMode::Sync,
            scope: HookScope::Turn,
            agent_scope: HookAgentScope::Any,
            source_path: None,
            source: HookSource::Unknown,
            trust: HookTrustStatus::Untrusted,
            enabled: true,
            display_order: 0,
            handler,
            path_filter: None,
        }
    }

    pub fn with_path_filter(mut self, filter: Arc<HookPathFilter>) -> Self {
        self.path_filter = Some(filter);
        self
    }

    /// Sets the hook execution mode.
    pub fn with_execution_mode(mut self, execution_mode: HookExecutionMode) -> Self {
        self.execution_mode = execution_mode;
        self
    }

    /// Sets the hook scope.
    pub fn with_scope(mut self, scope: HookScope) -> Self {
        self.scope = scope;
        self
    }

    /// Sets the agent runtime scope for this hook registration.
    pub fn with_agent_scope(mut self, agent_scope: HookAgentScope) -> Self {
        self.agent_scope = agent_scope;
        self
    }

    /// Sets the hook source path.
    pub fn with_source_path(mut self, source_path: impl Into<HookSourcePath>) -> Self {
        self.source_path = Some(source_path.into());
        self
    }

    /// Sets the hook source.
    pub fn with_source(mut self, source: HookSource) -> Self {
        self.source = source;
        self
    }

    /// Sets the hook trust status.
    pub fn with_trust(mut self, trust: HookTrustStatus) -> Self {
        self.trust = trust;
        self
    }

    /// Enables or disables this hook registration.
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Sets the hook display order. Lower values run first.
    pub fn with_display_order(mut self, display_order: i64) -> Self {
        self.display_order = display_order;
        self
    }

    pub(super) fn run(
        &self,
        context: RuntimeContext,
        invocation: HookInvocation,
        concurrency_limiter: Arc<tokio::sync::Semaphore>,
    ) -> tokio::task::JoinHandle<HookRunSummary> {
        let handler = self.handler.clone();
        let span = hook_run_span(self);
        HookDispatchTaskOwner::spawn(handler, invocation, context, span, concurrency_limiter)
    }
}

/// Ordered registry of hook registrations.
#[derive(Clone)]
pub struct HookRegistry {
    pub(super) registrations: Vec<HookRegistration>,
    event_index: HookEventIndex,
}

impl HookRegistry {
    /// Creates an empty hook registry.
    pub fn new() -> Self {
        Self {
            registrations: Vec::new(),
            event_index: HookEventIndex::default(),
        }
    }

    /// Registers one hook handler, upserting any prior registration with the same identifier.
    pub fn register(&mut self, registration: HookRegistration) {
        self.registrations
            .retain(|existing| existing.id != registration.id);
        self.registrations.push(registration);
        self.sort();
        self.rebuild_event_index();
    }

    /// Registers one hook handler and returns a dynamic update receipt.
    pub fn register_with_receipt(
        &mut self,
        registration: HookRegistration,
        configuration_version: Option<HookConfigurationVersion>,
    ) -> HookRegistryUpdateReceipt {
        let already_registered = self
            .registrations
            .iter()
            .any(|existing| existing.id == registration.id);
        let registration_count = if already_registered {
            self.registrations.len()
        } else {
            self.registrations.len() + 1
        };
        let receipt = hook_registry_update_receipt(
            &registration,
            HookRegistryUpdateKind::Registered,
            registration_count,
            configuration_version,
        );
        self.register(registration);
        receipt
    }

    /// Returns a new registry containing one additional hook registration.
    pub fn with_registration(mut self, registration: HookRegistration) -> Self {
        self.register(registration);
        self
    }

    /// Removes one hook registration by identifier.
    pub fn unregister(
        &mut self,
        hook_id: &HookRunId,
        configuration_version: Option<HookConfigurationVersion>,
    ) -> Option<HookRegistryUpdateReceipt> {
        let index = self
            .registrations
            .iter()
            .position(|registration| registration.id == hook_id.as_str())?;
        let registration = self.registrations.remove(index);
        self.rebuild_event_index();
        Some(hook_registry_update_receipt(
            &registration,
            HookRegistryUpdateKind::Unregistered,
            self.registrations.len(),
            configuration_version,
        ))
    }

    /// Enables or disables one registered hook by identifier.
    pub fn set_enabled(
        &mut self,
        hook_id: &HookRunId,
        enabled: bool,
        configuration_version: Option<HookConfigurationVersion>,
    ) -> Option<HookRegistryUpdateReceipt> {
        let registration_count = self.registrations.len();
        let registration = self
            .registrations
            .iter_mut()
            .find(|registration| registration.id == hook_id.as_str())?;
        registration.enabled = enabled;
        let receipt = hook_registry_update_receipt(
            registration,
            if enabled {
                HookRegistryUpdateKind::Enabled
            } else {
                HookRegistryUpdateKind::Disabled
            },
            registration_count,
            configuration_version,
        );
        self.rebuild_event_index();
        Some(receipt)
    }

    /// Returns all registrations in dispatch order.
    pub fn registrations(&self) -> &[HookRegistration] {
        &self.registrations
    }

    pub(super) fn matching(
        &self,
        invocation: &HookInvocation,
    ) -> (Vec<HookRegistration>, HookDispatchSelectionReceipt) {
        let indexed_match = self.event_index.matching_indexes(&invocation.event_name);
        let candidates = indexed_match
            .indexes
            .iter()
            .filter_map(|index| self.registrations.get(*index))
            .map(|registration| hook_selection_candidate(registration, invocation))
            .collect::<Vec<_>>();
        let registrations = candidates
            .iter()
            .zip(indexed_match.indexes.iter())
            .filter(|(candidate, _)| candidate.selected)
            .filter_map(|(_, index)| self.registrations.get(*index))
            .cloned()
            .collect::<Vec<_>>();
        let selection = HookDispatchSelectionReceipt::new(HookDispatchSelectionInput {
            event_name: invocation.event_name.clone(),
            invocation_agent_scope: invocation.agent_scope.clone(),
            decision_context: invocation.decision_context.clone(),
            matcher_strategy: indexed_match.strategy,
            matched_tokens: indexed_match.matched_tokens,
            candidates,
        });
        (registrations, selection)
    }

    fn sort(&mut self) {
        self.registrations
            .sort_by_key(|registration| registration.display_order);
    }

    fn rebuild_event_index(&mut self) {
        self.event_index = HookEventIndex::from_registrations(&self.registrations);
    }
}

impl Default for HookRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl HookRegistryActionTarget<HookRegistration> for HookRegistry {
    fn register_dynamic_hook(
        &mut self,
        registration: HookRegistration,
    ) -> HookRegistryUpdateReceipt {
        self.register_with_receipt(registration, None)
    }

    fn unregister_dynamic_hook(
        &mut self,
        hook_id: &HookRunId,
    ) -> Option<HookRegistryUpdateReceipt> {
        self.unregister(hook_id, None)
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct HookEventIndex {
    automaton: Option<AhoCorasick>,
    registrations_by_pattern: Vec<Vec<usize>>,
}

#[derive(Clone, Debug)]
pub(super) struct HookEventIndexMatch {
    pub(super) strategy: HookMatcherStrategy,
    matched_tokens: Vec<HookMatcherToken>,
    indexes: Vec<usize>,
}

impl HookEventIndex {
    fn from_registrations(registrations: &[HookRegistration]) -> Self {
        let registrations_by_token = hook_registrations_by_event_token(registrations);
        if registrations_by_token.is_empty() {
            return Self::default();
        }

        let patterns = registrations_by_token.keys().cloned().collect::<Vec<_>>();
        let registrations_by_pattern = patterns
            .iter()
            .map(|pattern| {
                registrations_by_token
                    .get(pattern)
                    .cloned()
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>();
        let automaton = AhoCorasickBuilder::new()
            .ascii_case_insensitive(false)
            .build(&patterns)
            .expect("hook event tokens are generated from stable enum variants");

        Self {
            automaton: Some(automaton),
            registrations_by_pattern,
        }
    }

    fn matching_indexes(&self, event_name: &HookEventName) -> HookEventIndexMatch {
        let Some(automaton) = &self.automaton else {
            return HookEventIndexMatch {
                strategy: HookMatcherStrategy::LinearScan,
                matched_tokens: Vec::new(),
                indexes: Vec::new(),
            };
        };
        let event_token = hook_event_token(event_name);
        let matches = automaton
            .find_iter(event_token.as_str())
            .collect::<Vec<_>>();
        let matched_tokens = matches
            .iter()
            .map(|_| HookMatcherToken::new(event_token.clone()))
            .collect::<Vec<_>>();
        let indexes = matches
            .into_iter()
            .flat_map(|matched| {
                self.registrations_by_pattern[matched.pattern().as_usize()]
                    .iter()
                    .copied()
            })
            .collect::<Vec<_>>();
        HookEventIndexMatch {
            strategy: HookMatcherStrategy::AhoCorasickEventIndex,
            matched_tokens,
            indexes,
        }
    }
}

pub(super) fn hook_selection_candidate(
    registration: &HookRegistration,
    invocation: &HookInvocation,
) -> HookSelectionCandidateReceipt {
    if !registration.enabled {
        HookSelectionCandidateReceipt::skipped(HookSkippedCandidateInput {
            hook_id: registration.id.clone().into(),
            event_name: registration.event_name.clone(),
            registration_agent_scope: registration.agent_scope.clone(),
            invocation_agent_scope: invocation.agent_scope.clone(),
            skip_reason: HookSelectionSkipReason::Disabled,
        })
    } else if registration.event_name != invocation.event_name {
        HookSelectionCandidateReceipt::skipped(HookSkippedCandidateInput {
            hook_id: registration.id.clone().into(),
            event_name: registration.event_name.clone(),
            registration_agent_scope: registration.agent_scope.clone(),
            invocation_agent_scope: invocation.agent_scope.clone(),
            skip_reason: HookSelectionSkipReason::EventMismatch,
        })
    } else if !registration
        .agent_scope
        .matches_invocation(&invocation.agent_scope)
    {
        HookSelectionCandidateReceipt::skipped(HookSkippedCandidateInput {
            hook_id: registration.id.clone().into(),
            event_name: registration.event_name.clone(),
            registration_agent_scope: registration.agent_scope.clone(),
            invocation_agent_scope: invocation.agent_scope.clone(),
            skip_reason: HookSelectionSkipReason::AgentScopeMismatch,
        })
    } else if registration
        .path_filter
        .as_ref()
        .is_some_and(|filter| !filter.matches(invocation.target_paths()))
    {
        HookSelectionCandidateReceipt::skipped(HookSkippedCandidateInput {
            hook_id: registration.id.clone().into(),
            event_name: registration.event_name.clone(),
            registration_agent_scope: registration.agent_scope.clone(),
            invocation_agent_scope: invocation.agent_scope.clone(),
            skip_reason: HookSelectionSkipReason::PathFilterMismatch,
        })
    } else {
        HookSelectionCandidateReceipt::selected(HookSelectedCandidateInput {
            hook_id: registration.id.clone().into(),
            event_name: registration.event_name.clone(),
            registration_agent_scope: registration.agent_scope.clone(),
            invocation_agent_scope: invocation.agent_scope.clone(),
        })
    }
}

pub(super) fn hook_registry_update_receipt(
    registration: &HookRegistration,
    kind: HookRegistryUpdateKind,
    registration_count: usize,
    configuration_version: Option<HookConfigurationVersion>,
) -> HookRegistryUpdateReceipt {
    HookRegistryUpdateReceipt {
        hook_id: registration.id.clone().into(),
        kind,
        agent_scope: registration.agent_scope.clone(),
        enabled: registration.enabled,
        registration_count,
        configuration_version,
    }
}

pub(super) fn hook_registrations_by_event_token(
    registrations: &[HookRegistration],
) -> BTreeMap<String, Vec<usize>> {
    let mut registrations_by_token = BTreeMap::<String, Vec<usize>>::new();
    registrations
        .iter()
        .enumerate()
        .for_each(|(index, registration)| {
            registrations_by_token
                .entry(hook_event_token(&registration.event_name))
                .or_default()
                .push(index);
        });
    registrations_by_token
}

pub(super) fn hook_event_token(event_name: &HookEventName) -> String {
    format!("|{}|", hook_event_key(event_name))
}

pub(super) fn hook_event_key(event_name: &HookEventName) -> &'static str {
    match event_name {
        HookEventName::PreToolUse => "PreToolUse",
        HookEventName::PermissionRequest => "PermissionRequest",
        HookEventName::PostToolUse => "PostToolUse",
        HookEventName::PreCompact => "PreCompact",
        HookEventName::PostCompact => "PostCompact",
        HookEventName::SessionStart => "SessionStart",
        HookEventName::UserPromptSubmit => "UserPromptSubmit",
        HookEventName::SubAgentStart => "SubAgentStart",
        HookEventName::SubAgentStop => "SubAgentStop",
        HookEventName::Stop => "Stop",
    }
}

pub(super) fn hook_run_span(registration: &HookRegistration) -> tracing::Span {
    observability::hook_run_span(
        observability::HookRegistrationId::borrowed(&registration.id),
        &registration.event_name,
        &registration.execution_mode,
        &registration.handler_type,
    )
}

