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

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::live_weaver::scheme_bridge::{
    HarnessSchemeBridge, OrgContextEvidenceFact, OrgContextSessionProjection,
};

/// Stateful progressive Org work-graph driver held inside `HuntingGraphLoopState`.
/// All stage-gate ordering, `:DEPENDS_ON:` frontier computation, `:REQUIRED_EVIDENCE:`
/// satisfaction, tool-receipt -> evidence/signal derivation, and `:RULE_SIGNALS:` facet
/// dispatch live strictly inside Scheme (`org-session-abi.ss` + `agentic-ai-lab`
/// `OrgContextSession.`) and the `.org` file. Rust only forwards compact tool receipt
/// JSON envelopes and persists vault audit receipts.
#[derive(Clone, Debug)]
pub(super) struct OrgWorkgraphDriver {
    entry_path: String,
    entry_org_text: String,
    target_repo_display: String,
    target_repo_name: String,
    external_vault_dir: Option<PathBuf>,
    host_os: &'static str,
    cut: usize,
    observed_receipts: Vec<String>,
    verified_candidate_diffs: BTreeMap<String, String>,
    dirty: bool,
    progressive_solves: usize,
    consecutive_resumes: usize,
    target_commit_oid: Option<String>,
    de_library_rev: Option<String>,
    de_catalog_digest: Option<String>,
    de_dynamic_matched_modules: Vec<String>,
    last_engineering_metrics: Option<Value>,
    active_library_mount_org: Option<String>,
    last_delivered_library_mount_org: Option<String>,
    first_zone1_prefix_digest: Option<String>,
    zone1_prefix_stable: bool,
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
            observed_receipts: Vec::new(),
            verified_candidate_diffs: BTreeMap::new(),
            dirty: true,
            progressive_solves: 0,
            consecutive_resumes: 0,
            target_commit_oid: None,
            de_library_rev: None,
            de_catalog_digest: None,
            de_dynamic_matched_modules: Vec::new(),
            last_engineering_metrics: None,
            active_library_mount_org: None,
            last_delivered_library_mount_org: None,
            first_zone1_prefix_digest: None,
            zone1_prefix_stable: true,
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
        // Pass empty `focus_ids` and `signals` so Scheme `org-session-abi.ss` derives
        // every `ev:*` fact, dynamic signal (`rust-cargo-workspace`, `host-os-build-constraint`,
        // `lean-proof-enabled`), active frontier focus ID, and `:RULE_SIGNALS:` purely
        // from the forwarded tool receipts and the `.org` work-graph.
        let focus_ids: Vec<String> = Vec::new();
        let signals: Vec<String> = Vec::new();
        let evidence: Vec<OrgContextEvidenceFact> = self
            .observed_receipts
            .iter()
            .enumerate()
            .map(|(idx, payload)| OrgContextEvidenceFact {
                evidence_id: format!("ev:tool-receipt-json:{idx}"),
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
        if !proj.zone1_prefix_digest.is_empty() {
            match &self.first_zone1_prefix_digest {
                None => self.first_zone1_prefix_digest = Some(proj.zone1_prefix_digest.clone()),
                Some(first) if first != &proj.zone1_prefix_digest => {
                    self.zone1_prefix_stable = false;
                }
                _ => {}
            }
        }
        eprintln!(
            "[scheme-org-session] solve=#{} cut={} mode={} healthy={} discharged={:?} unsatisfied={:?} facets={:?} depth={} bytes={} comp={}% z1={} stable={} gql_ready={:?} org_graph={}n/{}e cone_dirty={} stage16=(root_inv={:?},cascade_inv={:?},adv={})",
            self.progressive_solves,
            self.cut - 1,
            proj.frontier_mode,
            proj.governance_healthy,
            proj.discharged_obligation_ids,
            proj.unsatisfied_obligation_ids,
            proj.triggered_facets,
            proj.max_disclosure_depth,
            proj.rendered_progressive_org.len(),
            proj.compression_ratio_pct,
            proj.zone1_prefix_digest.chars().take(19).collect::<String>(),
            self.zone1_prefix_stable,
            proj.gql_ready_slice_ids,
            proj.org_graph_nodes,
            proj.org_graph_edges,
            proj.bitemporal_cone_dirty,
            proj.bitemporal_root_invalidated_ids,
            proj.bitemporal_cascade_invalidated_ids,
            proj.contract_advisories.len(),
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
        let prev_advisories = self
            .last_projection
            .as_ref()
            .map(|p| p.contract_advisories.clone())
            .unwrap_or_default();
        let rendered = self.solve_and_render(scheme_bridge)?;
        let mount_newly_disclosed = self.active_library_mount_org.is_some()
            && self.active_library_mount_org != self.last_delivered_library_mount_org;
        let changed = mount_newly_disclosed
            || self.last_projection.as_ref().is_some_and(|p| {
                p.discharged_obligation_ids != prev_discharged
                    || p.triggered_facets != prev_facets
                    || p.contract_advisories != prev_advisories
            });
        if changed {
            if mount_newly_disclosed {
                self.last_delivered_library_mount_org = self.active_library_mount_org.clone();
            }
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

    /// Extract the declarative `#+begin_src json :evidence-chain-frontier ... #+end_src`
    /// JSON block from the loaded `.org` work-graph so Marlin can forward it transparently
    /// to AITIA on `aitia_review_step` (zero policy logic in Rust).
    pub(super) fn embedded_evidence_chain_json(&self) -> Option<Value> {
        const MARKER: &str = "#+begin_src json :evidence-chain-frontier";
        const END_MARKER: &str = "#+end_src";
        let start = self.entry_org_text.find(MARKER)?;
        let after_marker = start + MARKER.len();
        let body_start = self.entry_org_text[after_marker..]
            .find('\n')
            .map(|off| after_marker + off + 1)
            .unwrap_or(after_marker);
        let body_end = self.entry_org_text[body_start..].find(END_MARKER)?;
        let body = self.entry_org_text[body_start..body_start + body_end].trim();
        serde_json::from_str::<Value>(body).ok()
    }

    /// Extract declarative `:MERGE_BASE:` or `:BASE_REF:` from the loaded `.org`
    /// work-graph (with `MARLIN_COMBAT_BASE_REF` env fallback) so AITIA computes
    /// PR diff scope (`git diff <baseRef>..HEAD`) even on clean PR checkouts.
    pub(super) fn embedded_base_ref(&self) -> Option<String> {
        for key in [":MERGE_BASE:", ":BASE_REF:"] {
            for line in self.entry_org_text.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix(key) {
                    let val = rest.trim();
                    if !val.is_empty()
                        && !val.chars().any(char::is_whitespace)
                        && !val.starts_with('-')
                    {
                        return Some(val.to_owned());
                    }
                }
            }
        }
        std::env::var("MARLIN_COMBAT_BASE_REF")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && !s.starts_with('-'))
    }

    /// Forward a completed tool receipt to Scheme (`org-session-abi.ss`) for pure-Scheme
    /// evidence/signal projection and record audit/vault telemetry metadata.
    pub(super) fn observe_tool_receipt(
        &mut self,
        tool_name: &str,
        completed: bool,
        request_args: Option<&Value>,
        raw_response: Option<&Value>,
    ) {
        self.consecutive_resumes = 0;
        if !completed {
            return;
        }
        let compact_request = request_args.map(|req| {
            json!({
                "query": req.get("query").cloned().unwrap_or(Value::Null),
                "focusPaths": req.get("focusPaths").cloned().unwrap_or(Value::Null),
                "mode": req.get("mode").cloned().unwrap_or(Value::Null),
            })
        });
        let compact_receipt = if let Some(resp) = raw_response {
            json!({
                "tool": tool_name,
                "completed": true,
                "request": compact_request.unwrap_or(Value::Null),
                "response": {
                    "deConfigResolution": resp.get("deConfigResolution").cloned().unwrap_or(Value::Null),
                    "deMonitoringProjection": {
                        "enabledModules": resp["deMonitoringProjection"]["enabledModules"].clone(),
                    },
                    "dynamicDagEvaluation": {
                        "admitted": resp["dynamicDagEvaluation"]["admitted"].clone(),
                        "funflowWaves": resp["dynamicDagEvaluation"]["funflowWaves"].clone(),
                    },
                    "formalOverlayExecution": {
                        "machineExecuted": resp["formalOverlayExecution"]["machineExecuted"].clone(),
                        "passed": resp["formalOverlayExecution"]["passed"].clone(),
                        "countermodelVerified": resp["formalOverlayExecution"]["countermodelVerified"].clone(),
                        "itfCounterexampleCaptured": resp["formalOverlayExecution"]["itfCounterexampleCaptured"].clone(),
                        "shadowImportOnlyCounterexample": resp["formalOverlayExecution"]["shadowImportOnlyCounterexample"].clone(),
                        "itfTraceDigest": resp["formalOverlayExecution"]["itfTraceDigest"].clone(),
                    },
                    "formalOverlaySemanticGate": resp.get("formalOverlaySemanticGate").cloned().unwrap_or(Value::Null),
                    "leanOverlayExecution": {
                        "machineExecuted": resp["leanOverlayExecution"]["machineExecuted"].clone(),
                        "passed": resp["leanOverlayExecution"]["passed"].clone(),
                        "zeroSorry": resp["leanOverlayExecution"]["zeroSorry"].clone(),
                        "proofVerified": resp["leanOverlayExecution"]["proofVerified"].clone(),
                    },
                    "traceConformanceExecutions": resp.get("traceConformanceExecutions").cloned().unwrap_or(Value::Null),
                    "confirmedReproWitnesses": resp.get("confirmedReproWitnesses").cloned().unwrap_or(Value::Null),
                    "g2DirtyReproPatches": resp.get("g2DirtyReproPatches").cloned().unwrap_or(Value::Null),
                    "reproSandboxExecutions": resp.get("reproSandboxExecutions").cloned().unwrap_or(Value::Null),
                    "cargoWorkspaceMembers": resp.get("cargoWorkspaceMembers").cloned().unwrap_or(Value::Null),
                }
            })
        } else {
            json!({
                "tool": tool_name,
                "completed": true,
                "request": compact_request.unwrap_or(Value::Null),
            })
        };
        if let Ok(encoded) = serde_json::to_string(&compact_receipt) {
            self.observed_receipts.push(encoded);
            self.dirty = true;
        }
        if let Some(resp) = raw_response {
            if let Some(repros) = resp.get("reproSandboxExecutions").and_then(Value::as_array) {
                for entry in repros {
                    if let (Some(wid), Some(diff)) = (
                        entry.get("witnessId").and_then(Value::as_str),
                        entry
                            .get("candidatePatchDiff")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty()),
                    ) {
                        self.verified_candidate_diffs
                            .insert(wid.to_owned(), diff.to_owned());
                    }
                }
            }
            if let Some(oid) = resp["vcsObservation"]["headCommit"]
                .as_str()
                .filter(|s| !s.is_empty())
            {
                self.target_commit_oid = Some(oid.to_owned());
            }
            if let Some(rev) = resp["deLibraryRev"]
                .as_str()
                .or_else(|| resp["deMonitoringProjection"]["deLibraryRev"].as_str())
                .filter(|s| !s.is_empty())
            {
                self.de_library_rev = Some(rev.to_owned());
            }
            if let Some(dig) = resp["deCatalogDigest"]
                .as_str()
                .or_else(|| resp["deMonitoringProjection"]["deCatalogDigest"].as_str())
                .filter(|s| !s.is_empty())
            {
                self.de_catalog_digest = Some(dig.to_owned());
            }
            if let Some(arr) = resp["deMonitoringProjection"]["deDynamicMatchedModules"].as_array()
            {
                let mods: Vec<String> = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                if !mods.is_empty() {
                    self.de_dynamic_matched_modules = mods;
                }
            }
            if let Some(metrics) = resp.get("engineeringMetrics").filter(|v| v.is_object()) {
                eprintln!(
                    "[de-engineering-metrics] files={} loc={} adp_total={} sd={} lenses={} density={}/kLOC grade={} cov={}%({}/{}) P1={} P2={} P3={} P4={} hotspots={}",
                    metrics["filesScanned"].as_u64().unwrap_or(0),
                    metrics["totalLocScanned"].as_u64().unwrap_or(0),
                    metrics["adpFindingsTotal"].as_u64().unwrap_or(0),
                    metrics["staticDetectorFindingsTotal"].as_u64().unwrap_or(0),
                    metrics["aspLensHitsTotal"].as_u64().unwrap_or(0),
                    metrics["adpDensityPerKloc"].as_str().unwrap_or("0.00"),
                    metrics["robustnessGrade"].as_str().unwrap_or("?"),
                    metrics["deCatalogCoveragePct"].as_u64().unwrap_or(0),
                    metrics["deCatalogActivatedModules"].as_u64().unwrap_or(0),
                    metrics["deCatalogTotalModules"].as_u64().unwrap_or(0),
                    metrics["adpByPathology"]["P1-masking"].as_u64().unwrap_or(0),
                    metrics["adpByPathology"]["P2-misplaced"].as_u64().unwrap_or(0),
                    metrics["adpByPathology"]["P3-over-blocking"].as_u64().unwrap_or(0),
                    metrics["adpByPathology"]["P4-bloat"].as_u64().unwrap_or(0),
                    metrics["adpTopHotspots"].as_array().map_or(0, Vec::len),
                );
                self.last_engineering_metrics = Some(metrics.clone());
            }
            if let Some(dcr) = resp.get("deConfigResolution").filter(|v| v.is_object()) {
                eprintln!(
                    "[de-config-resolution] valid={} schema={} fmt={} mode={} proj={}({}) subs={:?} quint=(en={},bound={},steps={},dis={}) lean=(en={},dis={})",
                    dcr["valid"].as_bool().unwrap_or(false),
                    dcr["schemaValidated"].as_bool().unwrap_or(false),
                    dcr["sourceFormat"].as_str().unwrap_or("none"),
                    dcr["activationMode"].as_str().unwrap_or("?"),
                    dcr["projectConfigLoaded"].as_bool().unwrap_or(false),
                    dcr["projectConfigSource"].as_str().unwrap_or(""),
                    dcr["enabledSubdomains"].as_array().map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).collect()),
                    dcr["formalLibraries"]["quint"]["enable"].as_bool().unwrap_or(false),
                    dcr["formalLibraries"]["quint"]["bound"].as_str().unwrap_or(""),
                    dcr["formalLibraries"]["quint"]["maxSteps"].as_u64().unwrap_or(0),
                    dcr["formalLibraries"]["quint"]["discharged"].as_bool().unwrap_or(false),
                    dcr["formalLibraries"]["lean"]["enable"].as_bool().unwrap_or(false),
                    dcr["formalLibraries"]["lean"]["discharged"].as_bool().unwrap_or(false),
                );
            }
            if let Some(ao) = resp.get("ascentOverlayEvaluation").filter(|v| v.is_object()) {
                eprintln!(
                    "[ai-ascent-overlay] valid={} anti_downgrade={} floor={} fmt={} derived={:?} discharged={:?} open={:?} lenses={:?} depth={}",
                    ao["valid"].as_bool().unwrap_or(false),
                    ao["antiDowngradeIntact"].as_bool().unwrap_or(false),
                    ao["coreFloorPreserved"].as_bool().unwrap_or(false),
                    ao["sourceFormat"].as_str().unwrap_or("none"),
                    ao["derivedObligations"].as_array().map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).collect()),
                    ao["dischargedObligations"].as_array().map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).collect()),
                    ao["openObligations"].as_array().map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).collect()),
                    ao["tunedLenses"].as_array().map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).collect()),
                    ao["tunedFocusDepth"].as_u64().unwrap_or(0),
                );
            }
            if let Some(odv) = resp.get("orgDossierValidation").filter(|v| v.is_object()) {
                eprintln!(
                    "[org-dossier-validation] valid={} orgize_checks={} det={} rule={} sub={} violations={:?}",
                    odv["valid"].as_bool().unwrap_or(false),
                    odv["orgizeAssertionsChecked"].as_u64().unwrap_or(0),
                    odv["detectionId"].as_str().unwrap_or(""),
                    odv["resolvedRuleId"].as_str().unwrap_or(""),
                    odv["resolvedSubdomain"].as_str().unwrap_or(""),
                    odv["violations"].as_array().map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).collect()),
                );
            }
            if let Some(sc) = resp.get("stickySessionCarried").filter(|v| v.is_object())
                && (sc["deConfigCarried"].as_bool().unwrap_or(false)
                    || sc["ascentRulesCarried"].as_bool().unwrap_or(false))
            {
                eprintln!(
                    "[scheme-sticky-session] session={} de_carried={} ascent_carried={}",
                    sc["sessionId"].as_str().unwrap_or(""),
                    sc["deConfigCarried"].as_bool().unwrap_or(false),
                    sc["ascentRulesCarried"].as_bool().unwrap_or(false),
                );
            }
            if let Some(pm) = resp.get("progressiveLibraryMount").filter(|v| v.is_object())
                && pm["disclosed"].as_bool().unwrap_or(false)
                && let Some(mount_org) = pm["mountOrg"].as_str().filter(|s| !s.trim().is_empty())
            {
                let mods: Vec<String> = pm["mountedModules"]
                    .as_array()
                    .map_or_else(Vec::new, |a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    });
                let q_cnt = pm["mountedQuintCount"].as_u64().unwrap_or(0);
                let l_cnt = pm["mountedLeanCount"].as_u64().unwrap_or(0);
                eprintln!(
                    "[progressive-library-mount] disclosed=true quint={q_cnt} lean={l_cnt} mods={mods:?} bytes={}",
                    mount_org.len(),
                );
                // Forward pure-Scheme `mountPointerOrg` directly (zero hardcoded Quint/Lean prose in Rust).
                let pointer_opt = pm["mountPointerOrg"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned);
                if self.active_library_mount_org != pointer_opt {
                    self.active_library_mount_org = pointer_opt;
                    self.dirty = true;
                }
            } else {
                self.active_library_mount_org = None;
            }
            if let Some(gate) = resp.get("formalOverlaySemanticGate").filter(|v| v.is_object()) {
                eprintln!(
                    "[scheme-formal-overlay-gate] valid={} qnt=(valid={},de_imp={:?}) lean=(valid={},de_imp={:?})",
                    gate["valid"].as_bool().unwrap_or(true),
                    gate["quint"]["valid"].as_bool().unwrap_or(true),
                    gate["quint"]["importedDeModules"].as_array().map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).collect()),
                    gate["lean"]["valid"].as_bool().unwrap_or(true),
                    gate["lean"]["importedDeModules"].as_array().map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).collect()),
                );
            }
            if let Some(pr) = resp.get("progressReview").filter(|v| v.is_object()) {
                eprintln!(
                    "[aitia-progress-review] subjects={}/{}({}%) loc={}/{}({}%) unexplored={} backtrack_violations={} weak_rejected={} exit_gate={}({}%) decision={}",
                    pr["coveredScopeSubjects"].as_u64().unwrap_or(0),
                    pr["totalScopeSubjects"].as_u64().unwrap_or(0),
                    pr["subjectCoveragePct"].as_u64().unwrap_or(0),
                    pr["coveredLoc"].as_u64().unwrap_or(0),
                    pr["totalLoc"].as_u64().unwrap_or(0),
                    pr["locCoveragePct"].as_u64().unwrap_or(0),
                    pr["unexploredCount"].as_u64().unwrap_or(0),
                    pr["backtrackViolationCount"].as_u64().unwrap_or(0),
                    pr["weakEvidenceRejectedCount"].as_u64().unwrap_or(0),
                    pr["exitGateReached"].as_bool().unwrap_or(false),
                    pr["exitGateTargetPct"].as_u64().unwrap_or(90),
                    pr["reviewPhaseDecision"].as_str().unwrap_or("?"),
                );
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
        doc.push_str("\n* Org Audit Ledger (Temporal Causality x ASCENT Relational Logic x ISO GQL)\n");
        doc.push_str(":PROPERTIES:\n");
        doc.push_str(&format!(":ORG_AUDIT_CUT: {}\n", self.cut.saturating_sub(1)));
        doc.push_str(&format!(":ENTRY_DOC_DIGEST: {}\n", proj.entry_doc_digest));
        doc.push_str(&format!(":ZONE1_PREFIX_DIGEST: {}\n", proj.zone1_prefix_digest));
        doc.push_str(&format!(":ZONE1_PREFIX_STABLE: {}\n", self.zone1_prefix_stable));
        doc.push_str(&format!(
            ":TARGET_COMMIT_OID: {}\n",
            self.target_commit_oid.as_deref().unwrap_or("unobserved")
        ));
        doc.push_str(&format!(
            ":DE_LIBRARY_REV: {}\n",
            self.de_library_rev.as_deref().unwrap_or("static-default")
        ));
        doc.push_str(&format!(
            ":DE_CATALOG_DIGEST: {}\n",
            self.de_catalog_digest.as_deref().unwrap_or("none")
        ));
        doc.push_str(&format!(
            ":BITEMPORAL_CONE_DIGEST: {}\n",
            proj.bitemporal_cone_digest
        ));
        doc.push_str(&format!(
            ":BITEMPORAL_CONE_DIRTY: {}\n",
            proj.bitemporal_cone_dirty
        ));
        doc.push_str(&format!(
            ":BITEMPORAL_CONE_UNCERTAIN: {}\n",
            proj.bitemporal_cone_uncertain
        ));
        doc.push_str(&format!(":FRONTIER_MODE: {}\n", proj.frontier_mode));
        doc.push_str(&format!(":COMPRESSION_RATIO_PCT: {}\n", proj.compression_ratio_pct));
        doc.push_str(&format!(":BUDGET_SHED_COUNT: {}\n", proj.budget_shed_count));
        doc.push_str(&format!(":ORG_GRAPH_NODES: {}\n", proj.org_graph_nodes));
        doc.push_str(&format!(":ORG_GRAPH_EDGES: {}\n", proj.org_graph_edges));
        doc.push_str(&format!(
            ":GQL_READY_SLICES: {}\n",
            proj.gql_ready_slice_ids.join(", ")
        ));
        doc.push_str(&format!(
            ":DYNAMIC_DE_MODULES: {}\n",
            self.de_dynamic_matched_modules.join(", ")
        ));
        doc.push_str(":ACTION_AUTHORIZED: false\n");
        doc.push_str(":END:\n");
        if !proj.gql_query_text.is_empty() {
            doc.push_str("** ISO GQL Ready-Task Slice Query\n#+begin_src gql\n");
            doc.push_str(&proj.gql_query_text);
            doc.push_str("\n#+end_src\n");
        }
        if !proj.omission_summaries.is_empty() {
            doc.push_str("** Stage 13 Omission Receipt\n");
            for item in &proj.omission_summaries {
                doc.push_str("- ");
                doc.push_str(item);
                doc.push('\n');
            }
        }
        if let Some(ref metrics) = self.last_engineering_metrics {
            doc.push_str("** Pillar 4 — Deterministic Engineering Metrics & Nine-Pillar Scorecard (PR01-PR09)\n");
            doc.push_str(":PROPERTIES:\n");
            doc.push_str(&format!(
                ":FILES_SCANNED: {}\n",
                metrics["filesScanned"].as_u64().unwrap_or(0)
            ));
            doc.push_str(&format!(
                ":TOTAL_LOC_SCANNED: {}\n",
                metrics["totalLocScanned"].as_u64().unwrap_or(0)
            ));
            doc.push_str(&format!(
                ":ADP_FINDINGS_TOTAL: {}\n",
                metrics["adpFindingsTotal"].as_u64().unwrap_or(0)
            ));
            doc.push_str(&format!(
                ":ADP_DENSITY_PER_KLOC: {}\n",
                metrics["adpDensityPerKloc"].as_str().unwrap_or("0.00")
            ));
            doc.push_str(&format!(
                ":ROBUSTNESS_GRADE: {}\n",
                metrics["robustnessGrade"].as_str().unwrap_or("?")
            ));
            doc.push_str(&format!(
                ":DE_CATALOG_COVERAGE_PCT: {}\n",
                metrics["deCatalogCoveragePct"].as_u64().unwrap_or(0)
            ));
            doc.push_str(&format!(
                ":ADP_P1_MASKING: {}\n",
                metrics["adpByPathology"]["P1-masking"].as_u64().unwrap_or(0)
            ));
            doc.push_str(&format!(
                ":ADP_P2_MISPLACED: {}\n",
                metrics["adpByPathology"]["P2-misplaced"].as_u64().unwrap_or(0)
            ));
            doc.push_str(&format!(
                ":ADP_P3_OVER_BLOCKING: {}\n",
                metrics["adpByPathology"]["P3-over-blocking"].as_u64().unwrap_or(0)
            ));
            doc.push_str(&format!(
                ":ADP_P4_BLOAT: {}\n",
                metrics["adpByPathology"]["P4-bloat"].as_u64().unwrap_or(0)
            ));
            doc.push_str(":END:\n");
            if let Some(pillars) = metrics["ninePillarScorecard"].as_array() {
                doc.push_str("| Pillar | Name | Status | Measured Evidence |\n|---+---+---+---|\n");
                for p in pillars {
                    doc.push_str(&format!(
                        "| {} | {} | {} | {} |\n",
                        p["pillarId"].as_str().unwrap_or(""),
                        p["name"].as_str().unwrap_or(""),
                        p["status"].as_str().unwrap_or(""),
                        p["evidence"].as_str().unwrap_or(""),
                    ));
                }
            }
            if let Some(hotspots) = metrics["adpTopHotspots"].as_array()
                && !hotspots.is_empty()
            {
                doc.push_str("*** Top AI Anti-Defensive-Programming Hotspots\n");
                for h in hotspots {
                    doc.push_str(&format!(
                        "- [{}][{}] `{}:{}` ({}) `{}`\n",
                        h["pathology"].as_str().unwrap_or(""),
                        h["ruleId"].as_str().unwrap_or(""),
                        h["path"].as_str().unwrap_or(""),
                        h["line"].as_u64().unwrap_or(0),
                        h["deModule"].as_str().unwrap_or(""),
                        h["excerpt"].as_str().unwrap_or(""),
                    ));
                }
            }
        }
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

    fn format_frontier_envelope(&self, proj: &OrgContextSessionProjection) -> String {
        let mut out = format!(
            "Target repository: `{}` (`{}`) | host_os=`{}`\n\
             OrgContextSession frontier: doc=`{}` mode=`{}` discharged={:?} unsatisfied={:?}\n\
             OrgAudit(Stage13): zone1_digest=`{}` stable={} comp={}% gql_ready={:?} org_graph={}n/{}e cone_dirty={} de_rev=`{}`\n\n",
            self.target_repo_display,
            self.target_repo_name,
            self.host_os,
            self.entry_path,
            proj.frontier_mode,
            proj.discharged_obligation_ids,
            proj.unsatisfied_obligation_ids,
            proj.zone1_prefix_digest,
            self.zone1_prefix_stable,
            proj.compression_ratio_pct,
            proj.gql_ready_slice_ids,
            proj.org_graph_nodes,
            proj.org_graph_edges,
            proj.bitemporal_cone_dirty,
            self.de_library_rev.as_deref().unwrap_or("dynamic-auto"),
        );
        // Stage 13 Two-Zone Turn Packet: Scheme renders Zone-1 stable prefix +
        // Zone-2 volatile frontier (including active facet guidance & omission
        // receipts) directly — Rust only forwards it without duplicating facets.
        let has_zone2 = !proj.zone2_frontier_text.trim().is_empty();
        if self.progressive_solves <= 1 {
            if !proj.zone1_prefix_text.trim().is_empty() || has_zone2 {
                if !proj.zone1_prefix_text.trim().is_empty() {
                    out.push_str(&proj.zone1_prefix_text);
                    out.push_str("\n\n");
                }
                out.push_str(&proj.zone2_frontier_text);
            } else {
                out.push_str(&proj.rendered_progressive_org);
            }
        } else if has_zone2 {
            out.push_str(&proj.zone2_frontier_text);
        } else {
            out.push_str(&proj.rendered_progressive_org);
        }
        if !has_zone2 && !proj.omission_summaries.is_empty() {
            out.push_str("\n\nOmission Receipt (folded sections): ");
            out.push_str(&proj.omission_summaries.join(", "));
        }
        // Progressive DE Formal Library Mount pointer (synthesized & auto-folded in pure Scheme).
        if let Some(ref mount_org) = self.active_library_mount_org {
            out.push_str("\n\n");
            out.push_str(mount_org);
        }
        out
    }
}
