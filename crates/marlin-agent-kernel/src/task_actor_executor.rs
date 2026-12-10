// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Session-free `TaskActor` kernel execution driver uniting
//! `marlin_agent_runtime::TaskActorRuntimeRegistry` (anti-split-brain fencing
//! epochs + Scoped Detours + optional Scheme `GraphEngineOracle` cross-check)
//! with async step execution inside `marlin-agent-kernel`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use marlin_agent_runtime::{
    AdmittedMarlinDispatch, GraphEngineOracle, MarlinDispatchEnvelope, MarlinExecutionReceipt,
    ReceiptReconciliationDecision, TaskActorRuntimeError, TaskActorRuntimeRegistry,
};

use crate::{
    DerivationId, ExecutionCircuitBreaker, GovernanceAdmissionGate, GovernedSubjectName,
    ToolBudgetUnits, ToolIfcContext,
};

const DEFAULT_TASK_ACTOR_TOOL_BUDGET: u32 = 1024;

/// Async step handler executing an admitted Session-free `MarlinDispatchEnvelope`
/// inside Marlin's native runtime (FunFlow / ModelGateway / Tool / NonoSandbox).
pub trait TaskActorStepHandler: Send + Sync {
    /// Executes `admitted` and returns the typed `MarlinExecutionReceipt` echoing
    /// the observed `request_id`, `task_id`, and `fencing_epoch`.
    fn execute<'a>(
        &'a self,
        admitted: AdmittedMarlinDispatch,
    ) -> Pin<Box<dyn Future<Output = MarlinExecutionReceipt> + Send + 'a>>;
}

/// Kernel execution driver coupling a Session-free `TaskActorRuntimeRegistry`
/// with a native `TaskActorStepHandler` and fail-closed `GovernanceAdmissionGate`
/// mediation (SM25).
#[derive(Clone)]
pub struct TaskActorKernelExecutor<H> {
    registry: TaskActorRuntimeRegistry,
    handler: Arc<H>,
    governance_gate: Arc<GovernanceAdmissionGate>,
    governance_actor: GovernedSubjectName,
    derivation_id: Option<DerivationId>,
    ifc_context: ToolIfcContext,
}

impl<H: TaskActorStepHandler> TaskActorKernelExecutor<H> {
    /// Creates a new kernel executor over `registry` and `handler`, backed by a
    /// live fail-closed `GovernanceAdmissionGate` (`ExecutionCircuitBreaker` +
    /// Cedar/ASCENT/TMS mediation).
    pub fn new(registry: TaskActorRuntimeRegistry, handler: Arc<H>) -> Self {
        let breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(
            DEFAULT_TASK_ACTOR_TOOL_BUDGET,
        )));
        let governance_gate = Arc::new(GovernanceAdmissionGate::new(breaker));
        let governance_actor =
            GovernedSubjectName::new("agent-task-actor").expect("valid static actor name");
        Self {
            registry,
            handler,
            governance_gate,
            governance_actor,
            derivation_id: None,
            ifc_context: ToolIfcContext::clean_trusted(),
        }
    }

    /// Mounts a shared authoritative `GovernanceAdmissionGate` onto this GraphEngine
    /// executor so operator E-Stop, Cedar `forbid` rules, ASCENT actor fencing, and
    /// Bi-Temporal TMS retractions block step execution fail-closed (SM25).
    pub fn with_governance_gate(
        mut self,
        gate: Arc<GovernanceAdmissionGate>,
        actor: GovernedSubjectName,
        derivation_id: Option<DerivationId>,
    ) -> Self {
        self.governance_gate = gate;
        self.governance_actor = actor;
        self.derivation_id = derivation_id;
        self
    }

    /// Configures the CaMeL/FIDES `ToolIfcContext` evaluated before each GraphEngine dispatch.
    pub fn with_ifc_context(mut self, ifc_context: ToolIfcContext) -> Self {
        self.ifc_context = ifc_context;
        self
    }

    /// Borrows the authoritative `GovernanceAdmissionGate` governing this executor.
    pub fn governance_gate(&self) -> &Arc<GovernanceAdmissionGate> {
        &self.governance_gate
    }

    /// Borrows the underlying Session-free `TaskActorRuntimeRegistry`.
    pub fn registry(&self) -> &TaskActorRuntimeRegistry {
        &self.registry
    }

    fn authorize_dispatch(
        &self,
        envelope: &MarlinDispatchEnvelope,
    ) -> Result<(), TaskActorRuntimeError> {
        let tool_name =
            GovernedSubjectName::new(format!("graph_dispatch:{:?}", envelope.operation))
                .unwrap_or_else(|_| GovernedSubjectName::new("graph_dispatch").unwrap());
        let resource_name = GovernedSubjectName::new(envelope.task_id.as_str())
            .unwrap_or_else(|_| GovernedSubjectName::new("task_actor").unwrap());
        self.governance_gate
            .authorize_side_effect_on_resource(crate::ResourceSideEffectRequest {
                derivation_id: self.derivation_id.as_ref(),
                actor: &self.governance_actor,
                tool: &tool_name,
                resource: &resource_name,
                ifc: &self.ifc_context,
            })
            .map(|_| ())
            .map_err(|err| TaskActorRuntimeError::GovernanceDenied {
                reason: err.to_string(),
            })
    }

    /// Admits `envelope`, enforces `GovernanceAdmissionGate` fail-closed, runs it
    /// through `self.handler`, and reconciles the resulting `MarlinExecutionReceipt`
    /// against the actor's `FencingEpoch`.
    pub async fn dispatch_and_reconcile(
        &self,
        envelope: MarlinDispatchEnvelope,
    ) -> Result<(AdmittedMarlinDispatch, ReceiptReconciliationDecision), TaskActorRuntimeError>
    {
        self.authorize_dispatch(&envelope)?;
        let handler = self.handler.clone();
        self.registry
            .execute_and_reconcile(envelope, move |admitted| async move {
                handler.execute(admitted).await
            })
            .await
    }

    /// Cross-checks `envelope` AND its resulting receipt through an authoritative
    /// Scheme `GraphEngineOracle` (e.g. `GraphEngineLinkedBridge`) AND enforces
    /// `GovernanceAdmissionGate` fail-closed!
    pub async fn dispatch_and_reconcile_with_oracle<O: GraphEngineOracle>(
        &self,
        oracle: &O,
        envelope: MarlinDispatchEnvelope,
    ) -> Result<(AdmittedMarlinDispatch, ReceiptReconciliationDecision), TaskActorRuntimeError>
    {
        self.authorize_dispatch(&envelope)?;
        let admitted = self.registry.admit_dispatch_with_oracle(oracle, envelope)?;
        let receipt = self.handler.execute(admitted.clone()).await;
        let decision = self
            .registry
            .reconcile_receipt_with_oracle(oracle, &receipt)?;
        Ok((admitted, decision))
    }
}

#[cfg(test)]
#[path = "../tests/unit/inline/task_actor_executor.rs"]
mod tests;
