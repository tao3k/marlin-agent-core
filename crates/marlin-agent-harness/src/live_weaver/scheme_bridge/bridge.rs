// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thread-safe handle and projected data types for Marlin's Gerbil Scheme policy layer.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use marlin_agent_gitops::working_copy::WorkingCopyIsolationProvider;
use marlin_agent_graph::{
    GovernedContextCapsule, MarlinDispatchEnvelope, MarlinExecutionReceipt,
    ReceiptReconciliationDecision, TaskActorCursor,
};
use marlin_agent_runtime::ModelToolDeclaration;
use marlin_agent_search_engine::{
    HelmIndexPolicyProjection, SearchDslSessionRunner, SearchPlanProjectionError,
    default_marlin_scheme_dir,
};
use marlin_gerbil_scheme::{
    GraphEngineDispatchProjection, GraphEngineGovernedContextProjection,
};

use crate::live_weaver::runner::TrajectoryEvent;

use super::types::{
    OrgContextEvidenceFact, OrgContextSessionProjection, ProjectedHarnessSuite,
    TemporalCausalityVerdict,
};
use super::vm_worker::{SchemeVmCommand, harness_scheme_vm_sender};

/// Thread-safe handle to Marlin's compiled Gerbil Scheme policy & harness layer.
#[derive(Clone, Debug)]
pub struct HarnessSchemeBridge {
    scheme_dir: String,
}

impl HarnessSchemeBridge {
    /// Create a bridge pointing at a compiled Marlin `scheme/` directory.
    pub fn new(scheme_dir: impl AsRef<Path>) -> Result<Self, String> {
        let dir = scheme_dir.as_ref();
        if !dir.join("gerbil.pkg").is_file() {
            return Err(format!(
                "invalid Marlin scheme directory `{}` (missing gerbil.pkg)",
                dir.display()
            ));
        }
        let utf8 = dir
            .to_str()
            .ok_or_else(|| format!("non-UTF-8 scheme directory `{}`", dir.display()))?
            .to_owned();
        Ok(Self { scheme_dir: utf8 })
    }

    /// Resolve the default repository `scheme/` directory.
    pub fn from_workspace(repo_root: &Path) -> Result<Self, String> {
        let candidate: PathBuf = repo_root.join("scheme");
        if candidate.join("gerbil.pkg").is_file() {
            return Self::new(candidate);
        }
        let fallback = default_marlin_scheme_dir().ok_or_else(|| {
            "compiled Marlin scheme/ directory not found (run `just scheme-build` or set MARLIN_SCHEME_DIR)".to_owned()
        })?;
        Self::new(fallback)
    }

    /// Project the live Scheme `ToolingCatalogValue` (`bash`, `workspace_search`, ...).
    pub fn project_tooling_declarations(&self) -> Result<Vec<ModelToolDeclaration>, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        harness_scheme_vm_sender()
            .send(SchemeVmCommand::ProjectTooling {
                scheme_dir: self.scheme_dir.clone(),
                reply: tx,
            })
            .map_err(|_| "harness Scheme VM worker stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "harness Scheme VM reply dropped".to_owned())?
    }

    /// Project Scheme-owned `HelmIndexPolicy.`.
    pub fn project_helm_index_policy(&self) -> Result<HelmIndexPolicyProjection, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        harness_scheme_vm_sender()
            .send(SchemeVmCommand::ProjectHelmIndexPolicy {
                scheme_dir: self.scheme_dir.clone(),
                reply: tx,
            })
            .map_err(|_| "harness Scheme VM worker stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "harness Scheme VM reply dropped".to_owned())?
    }

    /// Project the default declarative POO `SearchTestingSuiteValue` from Scheme.
    pub fn project_harness_suite(&self) -> Result<ProjectedHarnessSuite, String> {
        self.project_harness_suite_named(None)
    }

    /// Project a named declarative POO testing suite (`None` / `"default"` or `"complex"`)
    /// from Scheme `scheme/agent-testing/`.
    pub fn project_harness_suite_named(
        &self,
        suite_selector: Option<&str>,
    ) -> Result<ProjectedHarnessSuite, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        harness_scheme_vm_sender()
            .send(SchemeVmCommand::ProjectHarnessSuite {
                scheme_dir: self.scheme_dir.clone(),
                suite_selector: suite_selector.map(str::to_owned),
                reply: tx,
            })
            .map_err(|_| "harness Scheme VM worker stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "harness Scheme VM reply dropped".to_owned())?
    }

    /// Verify an observed live-agent causal trajectory through Marlin's Scheme
    /// Bi-Temporal Causality & ASCENT Temporal Lens (`evaluate-temporal-causal-governance`).
    pub fn analyze_trajectory(
        &self,
        scenario_id: &str,
        write_allowed: bool,
        events: Vec<TrajectoryEvent>,
    ) -> Result<TemporalCausalityVerdict, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        harness_scheme_vm_sender()
            .send(SchemeVmCommand::AnalyzeTrajectory {
                scheme_dir: self.scheme_dir.clone(),
                scenario_id: scenario_id.to_owned(),
                write_allowed,
                events,
                reply: tx,
            })
            .map_err(|_| "harness Scheme VM worker stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "harness Scheme VM reply dropped".to_owned())?
    }

    /// Return a session-aware `SearchDslSessionRunner` backing the loopback
    /// `marlin.search.v1.SearchGateway` gRPC service on this single thread-affine
    /// Scheme VM worker.
    #[must_use]
    pub fn search_session_dsl_runner(&self) -> SearchDslSessionRunner {
        let scheme_dir = self.scheme_dir.clone();
        Arc::new(move |index, query, output_limit, session_id| {
            let (tx, rx) = mpsc::sync_channel(1);
            harness_scheme_vm_sender()
                .send(SchemeVmCommand::ExecuteSearchDslSession {
                    scheme_dir: scheme_dir.clone(),
                    index,
                    query: query.to_owned(),
                    output_limit,
                    session_id: session_id.clone(),
                    reply: tx,
                })
                .map_err(|_| {
                    SearchPlanProjectionError::Invalid("harness Scheme VM worker stopped")
                })?;
            rx.recv().map_err(|_| {
                SearchPlanProjectionError::Invalid("harness Scheme VM reply dropped")
            })?
        })
    }

    /// Admit a GraphEngine `TaskActor` dispatch envelope through `agentic-ai-lab`'s
    /// Scheme `GraphEngine` library composed by `marlin-agent-core/scheme/graph-engine`
    /// (`:marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-dispatch-vector`).
    pub fn project_graph_engine_dispatch(
        &self,
        envelope: &MarlinDispatchEnvelope,
    ) -> Result<GraphEngineDispatchProjection, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        harness_scheme_vm_sender()
            .send(SchemeVmCommand::ProjectGraphEngineDispatch {
                scheme_dir: self.scheme_dir.clone(),
                envelope: envelope.clone(),
                reply: tx,
            })
            .map_err(|_| "harness Scheme VM worker stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "harness Scheme VM reply dropped".to_owned())?
    }

    /// Reconcile a GraphEngine execution receipt against the live `TaskActorCursor`
    /// (anti-split-brain monotonic `fencing_epoch` check) through `agentic-ai-lab`'s
    /// Scheme `GraphEngine` library composed by `marlin-agent-core/scheme/graph-engine`
    /// (`:marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-reconcile-receipt-vector-abi`).
    pub fn reconcile_graph_engine_receipt(
        &self,
        cursor: &TaskActorCursor,
        receipt: &MarlinExecutionReceipt,
    ) -> Result<ReceiptReconciliationDecision, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        harness_scheme_vm_sender()
            .send(SchemeVmCommand::ReconcileGraphEngineReceipt {
                scheme_dir: self.scheme_dir.clone(),
                cursor: cursor.clone(),
                receipt: receipt.clone(),
                reply: tx,
            })
            .map_err(|_| "harness Scheme VM worker stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "harness Scheme VM reply dropped".to_owned())?
    }

    /// Admit a `GovernedContextCapsule` (Slice 52 Lethal-Trifecta `nono` kernel
    /// sandbox gate + L3 defeater floor + Cedar policy handoff + Design 165 detour)
    /// through `agentic-ai-lab`'s Scheme `nono-sandbox` & `governed-context-bridge`
    /// composed by `marlin-agent-core/scheme/graph-engine`.
    pub fn project_governed_context(
        &self,
        capsule: &GovernedContextCapsule,
    ) -> Result<GraphEngineGovernedContextProjection, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        harness_scheme_vm_sender()
            .send(SchemeVmCommand::ProjectGovernedContext {
                scheme_dir: self.scheme_dir.clone(),
                capsule: capsule.clone(),
                reply: tx,
            })
            .map_err(|_| "harness Scheme VM worker stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "harness Scheme VM reply dropped".to_owned())?
    }

    /// Select the GitOps working-copy isolation provider (`git-worktree` or
    /// `worktrunk`) through `agentic-ai-lab`'s Scheme `gitops` library composed
    /// by `marlin-agent-core/scheme/gitops` (`:marlin-agent-core/gitops/bridge`).
    pub fn select_working_copy_provider(
        &self,
        git_worktree_available: bool,
        worktrunk_available: bool,
        prefer_worktrunk: bool,
    ) -> Result<Option<WorkingCopyIsolationProvider>, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        harness_scheme_vm_sender()
            .send(SchemeVmCommand::SelectWorkingCopyProvider {
                scheme_dir: self.scheme_dir.clone(),
                git_worktree_available,
                worktrunk_available,
                prefer_worktrunk,
                reply: tx,
            })
            .map_err(|_| "harness Scheme VM worker stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "harness Scheme VM reply dropped".to_owned())?
    }

    /// Solve a pure Org Context governance work-graph via `agentic-ai-lab`'s
    /// fused ASCENT `OrgContextSession.` (`ObligationGraph × DisclosureGraph`).
    pub fn solve_org_context(
        &self,
        entry_path: &str,
        entry_org_text: &str,
        evidence: Vec<OrgContextEvidenceFact>,
        focus_ids: Vec<String>,
        case_signals: Vec<String>,
        cut: usize,
    ) -> Result<OrgContextSessionProjection, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        harness_scheme_vm_sender()
            .send(SchemeVmCommand::SolveOrgContext {
                scheme_dir: self.scheme_dir.clone(),
                entry_path: entry_path.to_owned(),
                entry_org_text: entry_org_text.to_owned(),
                evidence,
                focus_ids,
                case_signals,
                cut,
                reply: tx,
            })
            .map_err(|_| "harness Scheme VM worker stopped".to_owned())?;
        rx.recv()
            .map_err(|_| "harness Scheme VM reply dropped".to_owned())?
    }
}
