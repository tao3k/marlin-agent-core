// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Governance host controller coordinating Scheme policy evaluation and Rust enforcement.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use marlin_agent_app_server::ui_grpc::MyGoBridgeHost;

use marlin_agent_kernel::{
    CedarContextValue, CedarEntityRef, CedarEvaluationDecision, CedarEvaluationRequest,
    ExecutionCircuitBreaker, GovernanceAdmissionGate, GovernedSubjectName, ToolBudgetUnits,
    ToolIfcContext, infer_actor_roles,
};

use crate::{GovernanceDerivationSpec, GovernancePolicyVectorRequest};

use super::fact_store::{
    CedarProbeResult, GovernanceFactStore, GovernanceNodeId, GovernanceUiCommand,
    MAX_FACT_STORE_ENTRIES, SharedProjectionRecords, ensure_fact_capacity,
};
use super::policy_bridge::{
    HostGovernanceMeta, default_clean_governance_request, default_incident_governance_request,
};

/// Monotonically advancing coordinates for a live Scheme governance evaluation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GovernanceEvaluationCoords {
    pub revocation_epoch: u64,
    pub policy_revision: u64,
}

/// Prepared Scheme governance vector request and trajectory metadata from one fact-graph mutation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GovernanceMutationRequest {
    pub request: GovernancePolicyVectorRequest,
    pub node_id: GovernanceNodeId,
    pub note: String,
}

/// Typed live Cedar authorization probe input evaluated by [`GovernanceHostController::evaluate_cedar_probe`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CedarProbeRequest<'a> {
    pub actor: &'a str,
    pub action: &'a str,
    pub resource: &'a str,
    pub step_up_fresh: bool,
}

/// Thread-safe Rust control-plane controller synchronizing live Gambit Scheme
/// Governance Authority projections with `ExecutionCircuitBreaker`,
/// `ApprovalGateService` one-shot Step-Up Re-Arm gates, and `ProjectionQueryService`.
pub struct GovernanceHostController {
    pub(super) gate: Arc<GovernanceAdmissionGate>,
    pub(super) records: Arc<SharedProjectionRecords>,
    pub(super) meta: Mutex<HostGovernanceMeta>,
}

impl GovernanceHostController {
    pub fn new(budget_limit: u32, records: Arc<SharedProjectionRecords>) -> Self {
        let breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(
            budget_limit.max(1),
        )));
        Self {
            gate: Arc::new(GovernanceAdmissionGate::new(breaker)),
            records,
            meta: Mutex::new(HostGovernanceMeta {
                active_rearm_gate_id: None,
                rearm_gate_seq: 0,
                policy_revision_seq: 1,
                cedar_probe_seq: 0,
                last_cedar_probe: None,
                last_event_note: "initialized".to_owned(),
                facts: GovernanceFactStore::default(),
            }),
        }
    }

    pub fn gate(&self) -> Arc<GovernanceAdmissionGate> {
        Arc::clone(&self.gate)
    }

    pub fn active_rearm_gate_id(&self) -> Option<String> {
        self.meta
            .lock()
            .ok()
            .and_then(|m| m.active_rearm_gate_id.clone())
    }

    /// Synchronizes the internal dynamic fact graph from a baseline evaluation request.
    pub fn seed_fact_store(&self, req: &GovernancePolicyVectorRequest) {
        let mut meta = self.meta.lock().expect("host governance meta poisoned");
        meta.facts.reset_from_request(req);
        drop(meta);
        self.sync_gate_resource_scopes();
    }

    pub(super) fn sync_gate_resource_scopes(&self) {
        let scopes = {
            let meta = self.meta.lock().expect("host governance meta poisoned");
            meta.facts
                .target_scopes
                .iter()
                .filter_map(|(target, scope)| {
                    GovernedSubjectName::new(target.clone())
                        .ok()
                        .map(|name| (name, scope.clone()))
                })
                .collect::<BTreeMap<_, _>>()
        };
        let _ = self.gate.replace_resource_scopes(scopes);
    }

    /// Applies one dynamic runtime governance mutation to the live fact store and returns
    /// a freshly timestamped [`GovernanceMutationRequest`] ready for immediate Linked-AOT/VM
    /// Scheme evaluation.
    pub fn mutate_facts_and_build_request(
        &self,
        cmd: &GovernanceUiCommand,
    ) -> Result<Option<GovernanceMutationRequest>, String> {
        let coords = self.next_evaluation_coords()?;
        let mut meta = self.meta.lock().expect("host governance meta poisoned");
        apply_governance_ui_mutation(&mut meta.facts, cmd, coords)
    }

    /// Allocates strictly advancing [`GovernanceEvaluationCoords`] for the next live
    /// Gambit Scheme VM evaluation.
    pub fn next_evaluation_coords(&self) -> Result<GovernanceEvaluationCoords, String> {
        let revocation_epoch = self
            .gate
            .next_revocation_epoch()
            .map_err(|e| format!("next revocation epoch: {e}"))?;
        let policy_revision = {
            let mut meta = self.meta.lock().expect("host governance meta poisoned");
            meta.policy_revision_seq = meta.policy_revision_seq.saturating_add(1);
            meta.policy_revision_seq
        };
        Ok(GovernanceEvaluationCoords {
            revocation_epoch,
            policy_revision,
        })
    }

    /// Evaluates a live compiled-Cedar authorization probe directly against the
    /// synchronized `GovernanceAdmissionGate` policies (`forbid`-overrides-`permit`),
    /// records the structured decision on the host, and publishes it over gRPC.
    pub fn evaluate_cedar_probe(
        &self,
        host: &MyGoBridgeHost,
        probe: CedarProbeRequest<'_>,
    ) -> Result<CedarProbeResult, String> {
        let req = self.build_cedar_probe_request(probe);
        let eval = self
            .gate
            .evaluate_cedar_request(&req)
            .map_err(|e| format!("evaluate compiled Cedar probe: {e}"))?;
        let (decision, matched_policy_ids) = format_cedar_probe_decision(eval);
        let result = self.record_cedar_probe_result(probe, &decision, matched_policy_ids);
        let note = format!(
            "cedar probe #{}: ({}, {}, {}, step_up={}) -> {decision}",
            result.seq, probe.actor, probe.action, probe.resource, probe.step_up_fresh
        );
        let node_id = GovernanceNodeId::new(format!("governance_cedar_probe:{decision}"));
        let _ = self.publish_snapshot(host, &node_id, &note)?;
        Ok(result)
    }

    fn build_cedar_probe_request(&self, probe: CedarProbeRequest<'_>) -> CedarEvaluationRequest {
        let mut principal_roles = infer_actor_roles(probe.actor);
        if principal_roles.is_empty() && probe.step_up_fresh {
            principal_roles.push(CedarEntityRef::role("VerifiedHuman"));
        }
        let (resource_groups, declassified_resource, tainted_resource) = {
            let meta = self.meta.lock().expect("host governance meta poisoned");
            let mut groups = Vec::new();
            if let Some(scope) = meta.facts.target_scopes.get(probe.resource) {
                groups.push(CedarEntityRef::scope(scope.clone()));
            }
            let declassified = meta.facts.declassified_entries.contains(probe.resource)
                || meta.facts.context_flows.iter().any(|(entry, target)| {
                    target == probe.resource && meta.facts.declassified_entries.contains(entry)
                });
            let tainted = meta.facts.taint_sinks.contains(probe.resource)
                && !meta.facts.taint_sanitizers.contains(probe.resource);
            (groups, declassified, tainted)
        };
        let mut context = BTreeMap::new();
        context.insert(
            "step_up_fresh".to_owned(),
            CedarContextValue::Bool(probe.step_up_fresh),
        );
        context.insert(
            "declassified".to_owned(),
            CedarContextValue::Bool(declassified_resource),
        );
        context.insert(
            "tainted".to_owned(),
            CedarContextValue::Bool(tainted_resource),
        );
        CedarEvaluationRequest {
            principal: CedarEntityRef::actor(probe.actor),
            principal_roles,
            action: CedarEntityRef::action(probe.action),
            resource: CedarEntityRef::resource(probe.resource),
            resource_groups,
            context,
        }
    }

    fn record_cedar_probe_result(
        &self,
        probe: CedarProbeRequest<'_>,
        decision: &str,
        matched_policy_ids: Vec<String>,
    ) -> CedarProbeResult {
        let mut meta = self.meta.lock().expect("host governance meta poisoned");
        meta.cedar_probe_seq = meta.cedar_probe_seq.saturating_add(1);
        let result = CedarProbeResult {
            seq: meta.cedar_probe_seq,
            actor: probe.actor.to_owned(),
            action: probe.action.to_owned(),
            resource: probe.resource.to_owned(),
            step_up_fresh: probe.step_up_fresh,
            decision: decision.to_owned(),
            matched_policy_ids,
        };
        meta.last_cedar_probe = Some(result.clone());
        result
    }

    /// Gates a real OS `SandboxRun` atomic effect through `GovernanceAdmissionGate`,
    /// enforcing ASCENT fencing, breaker blocks, pinpoint Cedar forbids, AND registered
    /// `Marlin::Scope::"..."` `unless`-clause policies on the target program/resource.
    pub fn authorize_sandbox_effect(&self, actor: &str, program: &str) -> Result<(), String> {
        self.authorize_sandbox_effect_on_resource(actor, program, program)
    }

    /// Resource-explicit variant of `authorize_sandbox_effect` for callers passing a
    /// target resource identity distinct from the executable program name.
    pub fn authorize_sandbox_effect_on_resource(
        &self,
        actor: &str,
        program: &str,
        resource: &str,
    ) -> Result<(), String> {
        let actor_id = GovernedSubjectName::new(if actor.trim().is_empty() {
            "scheme-sandbox-worker"
        } else {
            actor.trim()
        })
        .map_err(|e| format!("invalid sandbox actor: {e}"))?;
        let tool_id = GovernedSubjectName::new(if program.trim().is_empty() {
            "os-shell"
        } else {
            program.trim()
        })
        .map_err(|e| format!("invalid sandbox tool: {e}"))?;
        let resource_id = GovernedSubjectName::new(if resource.trim().is_empty() {
            tool_id.as_str()
        } else {
            resource.trim()
        })
        .map_err(|e| format!("invalid sandbox resource: {e}"))?;
        self.gate
            .authorize_side_effect_on_resource(marlin_agent_kernel::ResourceSideEffectRequest {
                derivation_id: None,
                actor: &actor_id,
                tool: &tool_id,
                resource: &resource_id,
                ifc: &ToolIfcContext::clean_trusted(),
            })
            .map(|_| ())
            .map_err(|e| format!("governance denied sandbox execution: {e}"))
    }

    /// Gates an external `LlmComplete` atomic effect through `GovernanceAdmissionGate`,
    /// failing closed under active Operator E-Stop, ASCENT fences, or Cedar forbids (SM30).
    pub fn authorize_llm_effect(&self, actor: &str, tool: &str) -> Result<(), String> {
        let actor_id = GovernedSubjectName::new(if actor.trim().is_empty() {
            "scheme-llm-worker"
        } else {
            actor.trim()
        })
        .map_err(|e| format!("invalid llm actor: {e}"))?;
        let tool_id = GovernedSubjectName::new(if tool.trim().is_empty() {
            "llm-complete"
        } else {
            tool.trim()
        })
        .map_err(|e| format!("invalid llm tool: {e}"))?;
        self.gate
            .authorize_side_effect_on_resource(marlin_agent_kernel::ResourceSideEffectRequest {
                derivation_id: None,
                actor: &actor_id,
                tool: &tool_id,
                resource: &tool_id,
                ifc: &ToolIfcContext::clean_trusted(),
            })
            .map(|_| ())
            .map_err(|e| format!("governance denied llm completion: {e}"))
    }
}

fn format_cedar_probe_decision(eval: CedarEvaluationDecision) -> (String, Vec<String>) {
    match eval {
        CedarEvaluationDecision::Allow { matching_permits } => (
            "allow".to_owned(),
            matching_permits
                .into_iter()
                .map(|p| p.as_str().to_owned())
                .collect(),
        ),
        CedarEvaluationDecision::Deny { matching_forbids } => (
            "deny".to_owned(),
            matching_forbids
                .into_iter()
                .map(|p| p.as_str().to_owned())
                .collect(),
        ),
        CedarEvaluationDecision::ImplicitDeny => ("implicit_deny".to_owned(), Vec::new()),
    }
}

fn apply_governance_ui_mutation(
    facts: &mut GovernanceFactStore,
    cmd: &GovernanceUiCommand,
    coords: GovernanceEvaluationCoords,
) -> Result<Option<GovernanceMutationRequest>, String> {
    let (node_id, note) = match cmd {
        GovernanceUiCommand::EvaluateIncident => {
            let request = default_incident_governance_request(
                coords.revocation_epoch,
                coords.policy_revision,
            );
            facts.reset_from_request(&request);
            return Ok(Some(GovernanceMutationRequest {
                request,
                node_id: GovernanceNodeId::new("governance_eval_incident"),
                note: "live scheme governance incident evaluated".to_owned(),
            }));
        }
        GovernanceUiCommand::EvaluateClean => {
            let request =
                default_clean_governance_request(coords.revocation_epoch, coords.policy_revision);
            facts.reset_from_request(&request);
            return Ok(Some(GovernanceMutationRequest {
                request,
                node_id: GovernanceNodeId::new("governance_eval_clean"),
                note: "live scheme governance clean baseline evaluated".to_owned(),
            }));
        }
        GovernanceUiCommand::DelegateActor { parent, child } => {
            let pair = (parent.clone(), child.clone());
            ensure_fact_capacity(
                facts.delegation_edges.len(),
                MAX_FACT_STORE_ENTRIES,
                facts.delegation_edges.contains(&pair),
                "delegation_edges",
            )?;
            facts.delegation_edges.insert(pair);
            (
                format!("governance_delegate:{parent}->{child}"),
                format!("delegated {parent} -> {child} (live ASCENT re-eval)"),
            )
        }
        GovernanceUiCommand::RevokeActor { actor } => {
            ensure_fact_capacity(
                facts.revoked_actors.len(),
                MAX_FACT_STORE_ENTRIES,
                facts.revoked_actors.contains(actor),
                "revoked_actors",
            )?;
            facts.revoked_actors.insert(actor.clone());
            (
                format!("governance_revoke:{actor}"),
                format!("revoked {actor} (live ASCENT transitive closure)"),
            )
        }
        GovernanceUiCommand::ContextFlow {
            entry,
            src_scope,
            target,
            dst_scope,
        } => {
            let flow_pair = (entry.clone(), target.clone());
            ensure_fact_capacity(
                facts.context_entries.len(),
                MAX_FACT_STORE_ENTRIES,
                facts.context_entries.contains_key(entry),
                "context_entries",
            )?;
            ensure_fact_capacity(
                facts.context_flows.len(),
                MAX_FACT_STORE_ENTRIES,
                facts.context_flows.contains(&flow_pair),
                "context_flows",
            )?;
            ensure_fact_capacity(
                facts.target_scopes.len(),
                MAX_FACT_STORE_ENTRIES,
                facts.target_scopes.contains_key(target),
                "target_scopes",
            )?;
            facts
                .context_entries
                .insert(entry.clone(), src_scope.clone());
            facts.context_flows.insert(flow_pair);
            facts
                .target_scopes
                .insert(target.clone(), dst_scope.clone());
            (
                format!("governance_context_flow:{entry}->{target}"),
                format!("context flow {entry}({src_scope}) -> {target}({dst_scope})"),
            )
        }
        GovernanceUiCommand::DeclassifyContext { entry } => {
            ensure_fact_capacity(
                facts.declassified_entries.len(),
                MAX_FACT_STORE_ENTRIES,
                facts.declassified_entries.contains(entry),
                "declassified_entries",
            )?;
            facts.declassified_entries.insert(entry.clone());
            (
                format!("governance_declassify:{entry}"),
                format!("declassified shared context entry {entry}"),
            )
        }
        GovernanceUiCommand::RetractPremise { subject } => {
            ensure_fact_capacity(
                facts.retracted_subjects.len(),
                MAX_FACT_STORE_ENTRIES,
                facts.retracted_subjects.contains(subject),
                "retracted_subjects",
            )?;
            facts.retracted_subjects.insert(subject.clone());
            (
                format!("governance_retract:{subject}"),
                format!("retracted bi-temporal premise {subject}"),
            )
        }
        GovernanceUiCommand::AddTaintEdge {
            src,
            dst,
            mark_source,
            mark_sink,
        } => {
            let edge = (src.clone(), dst.clone());
            ensure_fact_capacity(
                facts.taint_edges.len(),
                MAX_FACT_STORE_ENTRIES,
                facts.taint_edges.contains(&edge),
                "taint_edges",
            )?;
            if *mark_source {
                ensure_fact_capacity(
                    facts.taint_sources.len(),
                    MAX_FACT_STORE_ENTRIES,
                    facts.taint_sources.contains(src),
                    "taint_sources",
                )?;
            }
            if *mark_sink {
                ensure_fact_capacity(
                    facts.taint_sinks.len(),
                    MAX_FACT_STORE_ENTRIES,
                    facts.taint_sinks.contains(dst),
                    "taint_sinks",
                )?;
            }
            facts.taint_edges.insert(edge);
            if *mark_source {
                facts.taint_sources.insert(src.clone());
            }
            if *mark_sink {
                facts.taint_sinks.insert(dst.clone());
            }
            (
                format!("governance_taint_edge:{src}->{dst}"),
                format!("recorded CaMeL taint edge {src} -> {dst}"),
            )
        }
        GovernanceUiCommand::AddTaintSanitizer { node } => {
            ensure_fact_capacity(
                facts.taint_sanitizers.len(),
                MAX_FACT_STORE_ENTRIES,
                facts.taint_sanitizers.contains(node),
                "taint_sanitizers",
            )?;
            facts.taint_sanitizers.insert(node.clone());
            (
                format!("governance_sanitize:{node}"),
                format!("registered CaMeL sanitizer {node}"),
            )
        }
        GovernanceUiCommand::RegisterDerivation(payload) => {
            ensure_fact_capacity(
                facts.derivations.len(),
                MAX_FACT_STORE_ENTRIES,
                facts.derivations.contains_key(&payload.derivation_id),
                "derivations",
            )?;
            facts.derivations.insert(
                payload.derivation_id.clone(),
                GovernanceDerivationSpec {
                    derivation_id: payload.derivation_id.clone(),
                    policy_id: payload.policy_id.clone(),
                    subject_premises: payload.subject_premises.clone(),
                    parent_derivations: payload.parent_derivations.clone(),
                },
            );
            (
                format!("governance_register_derivation:{}", payload.derivation_id),
                format!(
                    "registered bi-temporal derivation {} ({})",
                    payload.derivation_id, payload.policy_id
                ),
            )
        }
        GovernanceUiCommand::OperatorEStop { .. } | GovernanceUiCommand::CheckCedar { .. } => {
            return Ok(None);
        }
    };
    let request = facts.to_vector_request(coords.revocation_epoch, coords.policy_revision);
    Ok(Some(GovernanceMutationRequest {
        request,
        node_id: GovernanceNodeId::new(node_id),
        note,
    }))
}
