// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Declarative `.org` governance work-graph progressive driver powered by
//! `agentic-ai-lab`'s Scheme `OrgContextSession.` (`ObligationGraph × DisclosureGraph`).
//!
//! Zero hardcoded coaching prompts live in Rust: every verification stage,
//! dependency gate, authority floor, and symbolic facet instruction lives inside
//! the `.org` file and is progressively disclosed by Scheme ASCENT as verified
//! `observed-fact` tool receipts discharge obligations.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::live_weaver::scheme_bridge::{
    HarnessSchemeBridge, OrgContextEvidenceFact, OrgContextSessionProjection,
};

/// Minimal read-only observation extracted from a completed tool receipt so
/// `org_driver` stays strictly acyclic relative to `types.rs`.
pub(super) struct OrgReceiptObservation<'a> {
    pub(super) tool_name: &'a str,
    pub(super) completed: bool,
    pub(super) de_enabled_modules: &'a [String],
    pub(super) dynamic_dag_admitted: Option<bool>,
    pub(super) dynamic_dag_waves: usize,
    pub(super) quint_itf_valid: bool,
    pub(super) itf_trace_digest: Option<&'a str>,
    pub(super) trace_conformance_verified_count: usize,
    pub(super) trace_conformance_kernel_confined: bool,
    pub(super) trace_conformance_itf_value_aligned: bool,
    pub(super) repro_witness_confirmed: bool,
    pub(super) repro_witness_summary: Option<String>,
    pub(super) candidate_patch_diffs: Vec<(String, String)>,
    pub(super) raw_response: Option<&'a Value>,
}

/// Ordered gate-to-stage-signal mapping matching the `.org` work-graph `:ID:`s.
const FRONTIER_STAGE_SIGNALS: &[(&str, &str)] = &[
    ("gate-source-discovery", "stage-discovery"),
    ("gate-formal-model", "stage-formal-model"),
    ("gate-native-conformance", "stage-native-conformance"),
    ("gate-repro-patch-witness", "stage-repro-witness"),
    ("gate-human-disposition", ""),
];

/// Stateful progressive Org work-graph driver held inside `HuntingGraphLoopState`.
#[derive(Clone, Debug)]
pub(super) struct OrgWorkgraphDriver {
    entry_path: String,
    entry_org_text: String,
    target_repo_display: String,
    target_repo_name: String,
    external_vault_dir: Option<PathBuf>,
    host_os: &'static str,
    cut: usize,
    observed_evidence: BTreeMap<String, String>,
    dynamic_signals: BTreeSet<String>,
    verified_candidate_diffs: BTreeMap<String, String>,
    dirty: bool,
    progressive_solves: usize,
    consecutive_resumes: usize,
    last_writeback_path: Option<String>,
    last_projection: Option<OrgContextSessionProjection>,
}

impl OrgWorkgraphDriver {
    /// Load a declarative `.org` governance work-graph from disk.
    pub(super) fn from_org_file(
        org_path: &Path,
        target_repo: &Path,
        external_vault_dir: Option<&Path>,
    ) -> Result<Self, String> {
        let entry_org_text = fs::read_to_string(org_path).map_err(|e| {
            format!(
                "failed to read Org governance work-graph `{}`: {e}",
                org_path.display()
            )
        })?;
        let entry_path = org_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("formal-verification-workgraph.org")
            .to_owned();
        let target_repo_name = target_repo
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("target-repo")
            .to_owned();
        Ok(Self {
            entry_path,
            entry_org_text,
            target_repo_display: target_repo.display().to_string(),
            target_repo_name,
            external_vault_dir: external_vault_dir.map(Path::to_path_buf),
            host_os: std::env::consts::OS,
            cut: 1,
            observed_evidence: BTreeMap::new(),
            dynamic_signals: BTreeSet::new(),
            verified_candidate_diffs: BTreeMap::new(),
            dirty: true,
            progressive_solves: 0,
            consecutive_resumes: 0,
            last_writeback_path: None,
            last_projection: None,
        })
    }

    /// Solve the current Org work-graph frontier via Scheme `OrgContextSession.`
    /// and return the progressive context message to deliver to the model.
    pub(super) fn solve_and_render(
        &mut self,
        scheme_bridge: &HarnessSchemeBridge,
    ) -> Result<String, String> {
        let (focus_ids, signals) = self.compute_active_focus_and_signals();
        let evidence: Vec<OrgContextEvidenceFact> = self
            .observed_evidence
            .iter()
            .map(|(id, payload)| OrgContextEvidenceFact {
                evidence_id: id.clone(),
                payload: payload.clone(),
                origin_tier: "observed-fact".to_owned(),
            })
            .collect();
        let proj = scheme_bridge.solve_org_context(
            &self.entry_path,
            &self.entry_org_text,
            evidence,
            focus_ids,
            signals,
            self.cut,
        )?;
        self.cut += 1;
        self.progressive_solves += 1;
        self.dirty = false;
        eprintln!(
            "[scheme-org-session] solve=#{} cut={} mode={} healthy={} discharged={:?} unsatisfied={:?} facets={:?} depth={} bytes={}",
            self.progressive_solves,
            self.cut - 1,
            proj.frontier_mode,
            proj.governance_healthy,
            proj.discharged_obligation_ids,
            proj.unsatisfied_obligation_ids,
            proj.triggered_facets,
            proj.max_disclosure_depth,
            proj.rendered_progressive_org.len(),
        );
        let rendered = self.format_frontier_envelope(&proj);
        self.write_vault_frontier_receipt(&proj);
        self.last_projection = Some(proj);
        Ok(rendered)
    }

    /// Re-solve and render ONLY if new verified tool evidence or case signals
    /// arrived AND actually changed the discharged obligation frontier or
    /// triggered custom facets (preventing noisy duplicate Org dumps).
    pub(super) fn maybe_advance_frontier(
        &mut self,
        scheme_bridge: &HarnessSchemeBridge,
    ) -> Result<Option<String>, String> {
        if !self.dirty {
            return Ok(None);
        }
        let prev_discharged = self
            .last_projection
            .as_ref()
            .map(|p| p.discharged_obligation_ids.clone())
            .unwrap_or_default();
        let prev_facets = self
            .last_projection
            .as_ref()
            .map(|p| p.triggered_facets.clone())
            .unwrap_or_default();
        let rendered = self.solve_and_render(scheme_bridge)?;
        let changed = self.last_projection.as_ref().is_some_and(|p| {
            p.discharged_obligation_ids != prev_discharged || p.triggered_facets != prev_facets
        });
        if changed {
            Ok(Some(rendered))
        } else {
            Ok(None)
        }
    }

    /// True while Scheme `OrgContextSession.` still holds unsatisfied
    /// machine-verifiable (`observed-fact`) obligations before human disposition
    /// and the bounded consecutive-resume budget (`<= 2`) is not exhausted.
    pub(super) fn can_resume_open_frontier(&self) -> bool {
        self.consecutive_resumes < 2
            && self.last_projection.as_ref().is_some_and(|p| {
                p.unsatisfied_obligation_ids
                    .iter()
                    .any(|id| id != "gate-human-disposition")
            })
    }

    /// Re-solve the open Org obligation frontier when the model pauses early
    /// while machine-verifiable gates remain undischarged.
    pub(super) fn render_open_frontier_continuation(
        &mut self,
        scheme_bridge: &HarnessSchemeBridge,
    ) -> Result<String, String> {
        self.consecutive_resumes += 1;
        self.solve_and_render(scheme_bridge)
    }

    /// Observe a verified tool receipt (strictly `observed-fact` authority tier)
    /// and record any newly satisfied evidence IDs or dynamic case signals.
    pub(super) fn observe_tool_receipt(&mut self, obs: &OrgReceiptObservation<'_>) {
        self.consecutive_resumes = 0;
        if !obs.completed {
            return;
        }
        if obs.tool_name == "workspace_search" {
            self.record_evidence("ev:source-discovery-ok", "workspace_search completed");
            return;
        }
        if !obs.de_enabled_modules.is_empty() {
            self.record_evidence(
                "ev:de-modules-activated",
                &format!("de_modules={}", obs.de_enabled_modules.join(",")),
            );
        }
        if obs.dynamic_dag_admitted == Some(true) && obs.dynamic_dag_waves >= 2 {
            self.record_evidence(
                "ev:verification-dag-admitted",
                &format!("dag_waves={}", obs.dynamic_dag_waves),
            );
        }
        if obs.quint_itf_valid {
            let digest = obs.itf_trace_digest.unwrap_or("itf-captured");
            self.record_evidence("ev:quint-itf-captured", digest);
        }
        if obs.trace_conformance_verified_count >= 1 && obs.trace_conformance_itf_value_aligned {
            self.record_evidence(
                "ev:native-trace-aligned",
                &format!(
                    "verified={} nono={} itf_aligned=true",
                    obs.trace_conformance_verified_count,
                    obs.trace_conformance_kernel_confined
                ),
            );
        }
        for (witness_id, diff) in &obs.candidate_patch_diffs {
            if !diff.trim().is_empty() {
                self.verified_candidate_diffs
                    .insert(witness_id.clone(), diff.clone());
            }
        }
        if obs.repro_witness_confirmed {
            let summary = obs
                .repro_witness_summary
                .as_deref()
                .unwrap_or("confirmed=true func_sec=true g2=0");
            self.record_evidence("ev:repro-witness-confirmed", summary);
        }
        if let Some(resp) = obs.raw_response {
            if resp["cargoWorkspaceMembers"]
                .as_array()
                .is_some_and(|arr| !arr.is_empty())
            {
                self.record_signal("rust-cargo-workspace");
            }
            if has_host_os_build_constraint_failure(resp) {
                self.record_signal("host-os-build-constraint");
            }
        }
    }

    pub(super) fn summary(
        &self,
    ) -> (
        Option<String>,
        Vec<String>,
        Vec<String>,
        usize,
        Vec<String>,
        Option<String>,
        usize,
    ) {
        match &self.last_projection {
            Some(p) => {
                let done_count = p
                    .projected_writeback_org
                    .lines()
                    .filter(|line| line.starts_with("* DONE "))
                    .count();
                (
                    Some(p.entry_doc_digest.clone()),
                    p.discharged_obligation_ids.clone(),
                    p.unsatisfied_obligation_ids.clone(),
                    self.progressive_solves,
                    p.triggered_facets.clone(),
                    self.last_writeback_path.clone(),
                    done_count,
                )
            }
            None => (
                None,
                Vec::new(),
                Vec::new(),
                self.progressive_solves,
                Vec::new(),
                self.last_writeback_path.clone(),
                0,
            ),
        }
    }

    fn write_vault_frontier_receipt(&mut self, proj: &OrgContextSessionProjection) {
        let Some(ref vault_dir) = self.external_vault_dir else {
            return;
        };
        let out_path = vault_dir.join("org-frontier-receipt.org");
        let mut doc = proj.projected_writeback_org.clone();
        if !self.verified_candidate_diffs.is_empty() {
            doc.push_str("\n* Magit Verified Candidate Patch Diffs (actionAuthorized=false)\n");
            for (wid, diff) in &self.verified_candidate_diffs {
                doc.push_str(&format!("** Witness `{wid}`\n#+begin_src diff\n{diff}\n#+end_src\n"));
            }
        }
        if fs::write(&out_path, doc).is_ok() {
            self.last_writeback_path = Some(out_path.display().to_string());
        }
    }

    fn record_evidence(&mut self, evidence_id: &str, payload: &str) {
        if !self.observed_evidence.contains_key(evidence_id) {
            self.observed_evidence
                .insert(evidence_id.to_owned(), payload.to_owned());
            self.dirty = true;
        }
    }

    fn record_signal(&mut self, signal: &str) {
        if self.dynamic_signals.insert(signal.to_owned()) {
            self.dirty = true;
        }
    }

    fn compute_active_focus_and_signals(&self) -> (Vec<String>, Vec<String>) {
        let mut focus_ids = Vec::new();
        let mut signals: Vec<String> = self.dynamic_signals.iter().cloned().collect();

        let next_gate = if let Some(prev) = &self.last_projection {
            FRONTIER_STAGE_SIGNALS
                .iter()
                .find(|(gate, _)| {
                    !prev.discharged_obligation_ids.iter().any(|d| d == gate)
                        && !self.gate_now_satisfied(gate)
                })
                .copied()
                .unwrap_or(("gate-human-disposition", ""))
        } else {
            FRONTIER_STAGE_SIGNALS[0]
        };

        focus_ids.push(next_gate.0.to_owned());
        if !next_gate.1.is_empty() && !signals.iter().any(|s| s == next_gate.1) {
            signals.push(next_gate.1.to_owned());
        }
        (focus_ids, signals)
    }

    fn gate_now_satisfied(&self, gate: &str) -> bool {
        match gate {
            "gate-source-discovery" => {
                self.observed_evidence.contains_key("ev:source-discovery-ok")
                    && self.observed_evidence.contains_key("ev:de-modules-activated")
            }
            "gate-formal-model" => {
                self.observed_evidence.contains_key("ev:verification-dag-admitted")
                    && self.observed_evidence.contains_key("ev:quint-itf-captured")
            }
            "gate-native-conformance" => {
                self.observed_evidence.contains_key("ev:native-trace-aligned")
            }
            "gate-repro-patch-witness" => {
                self.observed_evidence.contains_key("ev:repro-witness-confirmed")
            }
            _ => false,
        }
    }

    fn format_frontier_envelope(&self, proj: &OrgContextSessionProjection) -> String {
        let mut out = format!(
            "Target repository: `{}` (`{}`) | host_os=`{}`\n\
             OrgContextSession frontier: doc=`{}` mode=`{}` discharged={:?} unsatisfied={:?}\n\n",
            self.target_repo_display,
            self.target_repo_name,
            self.host_os,
            self.entry_path,
            proj.frontier_mode,
            proj.discharged_obligation_ids,
            proj.unsatisfied_obligation_ids,
        );
        let custom_facets: Vec<&(String, String)> = proj
            .triggered_facet_instructions
            .iter()
            .filter(|(fid, instr)| fid.starts_with("facet-") && !instr.trim().is_empty())
            .collect();
        if !custom_facets.is_empty() {
            out.push_str("Active Org Facets:\n");
            for (fid, instr) in custom_facets {
                out.push_str("- [");
                out.push_str(fid);
                out.push_str("] ");
                out.push_str(instr);
                out.push('\n');
            }
            out.push('\n');
        }
        out.push_str(&proj.rendered_progressive_org);
        out
    }
}

fn has_host_os_build_constraint_failure(resp: &Value) -> bool {
    let Some(arr) = resp["traceConformanceExecutions"].as_array() else {
        return false;
    };
    arr.iter().any(|entry| {
        if entry["passed"].as_bool().unwrap_or(false) {
            return false;
        }
        let serialized = serde_json::to_string(entry).unwrap_or_default();
        serialized.contains("build constraints exclude")
            || serialized.contains("no buildable Go source files")
            || serialized.contains("only supported on linux")
    })
}
