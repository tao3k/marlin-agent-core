// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Per-session progressive evidence-frontier state machine and Turn-1
//! Recency-Peak self-teaching / Turn-2+ compact-mode renderer for
//! `marlin.search.v1.SearchGateway`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use marlin_agent_search_engine::{
    SearchDslExecutionMode, SearchDslSessionId, SearchDslStructuredResult, SearchEpistemicStatus,
    SearchEvidenceChainReceipt, WorkspaceEdbPrefilter, WorkspaceSearchIndex,
};

use crate::search_scheduler::SearchQueryTier;

use super::proto::EvidenceFrontier;

static NEXT_INTERNAL_SCHEME_SESSION: AtomicU64 = AtomicU64::new(1);

fn allocate_scheme_session_id(logical_id: &str) -> SearchDslSessionId {
    let seq = NEXT_INTERNAL_SCHEME_SESSION.fetch_add(1, Ordering::Relaxed);
    let prefix: String = logical_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(48)
        .collect();
    let label = if prefix.is_empty() {
        format!("grpc-search-{seq}")
    } else {
        format!("{prefix}-{seq}")
    };
    match SearchDslSessionId::new(label) {
        Ok(id) => id,
        Err(_) => unreachable!("sanitized non-empty gRPC session id <= 64 bytes is valid"),
    }
}

pub(super) struct SessionFrontierState {
    pub(super) scheme_session_id: SearchDslSessionId,
    pub(super) last_used_seq: u64,
    step_count: u32,
    teaching_emitted: bool,
    evidence_epoch: u64,
    total_m1_claims: u32,
    conflict_count: u32,
    ambiguous_branches: BTreeSet<String>,
    covered_layers: BTreeSet<String>,
    referenced_layers: BTreeSet<String>,
    layer_sample_paths: BTreeMap<String, String>,
    layer_sample_symbols: BTreeMap<String, Vec<String>>,
    discovered_symbols: Vec<String>,
    seen_symbols: BTreeSet<String>,
    read_paths: BTreeSet<String>,
    read_layers: BTreeSet<String>,
    impact_layer_files: BTreeMap<String, (u8, String)>,
    pub(super) read_ranges: HashMap<String, Vec<(usize, usize)>>,
    pub(super) last_frontier: Option<EvidenceFrontier>,
    impact_ran: bool,
    dusa_worlds: Option<usize>,
}

impl SessionFrontierState {
    pub(super) fn new(logical_id: &str, last_used_seq: u64) -> Self {
        Self {
            scheme_session_id: allocate_scheme_session_id(logical_id),
            last_used_seq,
            step_count: 0,
            teaching_emitted: false,
            evidence_epoch: 1,
            total_m1_claims: 0,
            conflict_count: 0,
            ambiguous_branches: BTreeSet::new(),
            covered_layers: BTreeSet::new(),
            referenced_layers: BTreeSet::new(),
            layer_sample_paths: BTreeMap::new(),
            layer_sample_symbols: BTreeMap::new(),
            discovered_symbols: Vec::new(),
            seen_symbols: BTreeSet::new(),
            read_paths: BTreeSet::new(),
            read_layers: BTreeSet::new(),
            impact_layer_files: BTreeMap::new(),
            read_ranges: HashMap::new(),
            last_frontier: None,
            impact_ran: false,
            dusa_worlds: None,
        }
    }

    pub(super) fn advance(
        &mut self,
        tier: SearchQueryTier,
        raw_query: &str,
        rendered_body: &str,
        structured: Option<&SearchDslStructuredResult>,
        index: &WorkspaceSearchIndex,
    ) -> (EvidenceFrontier, String) {
        self.step_count = self.step_count.saturating_add(1);
        let newly_harvested = self.ingest_evidence(tier, raw_query, rendered_body, structured);
        let had_zero_hits = detect_zero_hits(rendered_body, structured);
        let teaching_kit_active = !self.teaching_emitted || had_zero_hits;
        if teaching_kit_active && !had_zero_hits {
            self.teaching_emitted = true;
        }
        let open_frontiers = self.compute_open_frontiers(structured, index);
        let epistemic_status = self.compute_epistemic_status(structured, &open_frontiers);
        let workspace_layers = if teaching_kit_active {
            summarize_workspace_layers(index)
        } else {
            String::new()
        };
        let layer_distribution =
            summarize_broad_layer_distribution(raw_query, rendered_body, structured);
        let truncation_templates = build_truncated_symbol_layer_templates(
            raw_query,
            rendered_body,
            structured,
            &self.read_paths,
        );
        let next_dag_templates = self.build_next_dag_templates(
            teaching_kit_active,
            &open_frontiers,
            &truncation_templates,
            raw_query,
        );

        let frontier = EvidenceFrontier {
            step: self.step_count,
            teaching_kit_active,
            compact_mode: !teaching_kit_active,
            epoch: self.evidence_epoch,
            total_m1_claims: self.total_m1_claims,
            newly_harvested: u32::try_from(newly_harvested).unwrap_or(u32::MAX),
            conflict_count: self.conflict_count,
            epistemic_status,
            workspace_layers,
            covered_layers: self.covered_layers.iter().take(10).cloned().collect(),
            open_frontiers,
            ambiguous_branches: self.ambiguous_branches.iter().take(6).cloned().collect(),
            next_dag_templates,
        };
        let footer = format_frontier_footer(&frontier, &layer_distribution, self.impact_ran);
        self.last_frontier = Some(frontier.clone());
        (frontier, footer)
    }

    fn ingest_evidence(
        &mut self,
        tier: SearchQueryTier,
        raw_query: &str,
        rendered_body: &str,
        structured: Option<&SearchDslStructuredResult>,
    ) -> usize {
        if raw_query.contains("find-impact") {
            self.impact_ran = true;
        }
        if let Some(res) = structured {
            return self.ingest_structured_result(raw_query, res);
        }
        self.ingest_l0_evidence(tier, raw_query, rendered_body);
        0
    }

    fn ingest_structured_result(
        &mut self,
        raw_query: &str,
        res: &SearchDslStructuredResult,
    ) -> usize {
        let newly_harvested = res
            .evidence_receipt
            .as_ref()
            .map_or(0, |receipt| self.ingest_receipt(receipt));
        if res.mode == SearchDslExecutionMode::Choice && !res.choice_worlds.is_empty() {
            self.dusa_worlds = Some(res.choice_worlds.len());
        }
        let is_impact_result =
            raw_query.contains("find-impact") || res.rendered_text.contains("[DEFINITIONS]");
        let is_broad_truncated_symbols = raw_query.contains("find-symbols")
            && res
                .rendered_text
                .lines()
                .take(16)
                .any(|l| l.trim() == "truncated: true");
        for row in &res.rows {
            if is_impact_row(row) {
                let role = row.cells[0].as_str();
                let is_prod = row.cells[1] == "prod";
                let sym = row.cells[2].as_str();
                let path = row.path.as_deref().unwrap_or(row.cells[3].as_str());
                if is_prod {
                    self.record_impact_prod_file(path, impact_role_priority(role));
                    self.record_discovered_symbol(sym, Some(path));
                }
                continue;
            }
            let path = row.path.as_deref();
            let sym = row.cells.first().map(String::as_str);
            if let Some(p) = path
                && !is_broad_truncated_symbols
            {
                self.record_referenced_path(p, sym);
            }
            if let Some(s) = sym {
                self.record_discovered_symbol(s, path);
            }
        }
        if is_impact_result {
            self.impact_ran = true;
            ingest_affected_layers(&res.rendered_text, &mut self.covered_layers);
            ingest_cross_ffi_paths(&res.rendered_text)
                .into_iter()
                .for_each(|path| self.record_impact_prod_file(&path, 0));
        }
        newly_harvested
    }

    fn record_impact_prod_file(&mut self, path: &str, role_priority: u8) {
        let Some(layer) = extract_path_layer(path) else {
            return;
        };
        if layer.ends_with("/tests") || is_test_like_frontier_path(path) {
            return;
        }
        self.impact_layer_files
            .entry(layer)
            .and_modify(|cur| {
                if (role_priority, path) < (cur.0, cur.1.as_str()) {
                    *cur = (role_priority, path.to_owned());
                }
            })
            .or_insert_with(|| (role_priority, path.to_owned()));
    }

    fn ingest_receipt(&mut self, receipt: &SearchEvidenceChainReceipt) -> usize {
        self.evidence_epoch = u64::try_from(receipt.epoch.max(1)).unwrap_or(1);
        self.total_m1_claims = u32::try_from(receipt.total_m1_claims).unwrap_or(u32::MAX);
        self.conflict_count = u32::try_from(receipt.conflict_count).unwrap_or(u32::MAX);
        self.ambiguous_branches
            .extend(receipt.ambiguous_branches.iter().cloned());
        self.covered_layers
            .extend(receipt.covered_layers.iter().cloned());
        receipt.newly_harvested
    }

    fn ingest_l0_evidence(&mut self, tier: SearchQueryTier, raw_query: &str, rendered_body: &str) {
        if tier != SearchQueryTier::BruteForce {
            return;
        }
        if let Some(target_path) = extract_first_quoted_arg(raw_query)
            && !target_path.is_empty()
            && (raw_query.contains("read-file") || raw_query.contains("file-outline"))
            && let Some(layer) = extract_path_layer(target_path)
        {
            if raw_query.contains("read-file") {
                self.read_paths.insert(target_path.to_owned());
                self.read_layers.insert(layer.clone());
            }
            self.covered_layers.insert(layer.clone());
            self.layer_sample_paths
                .entry(layer)
                .or_insert_with(|| target_path.to_owned());
        }
        rendered_body
            .lines()
            .take(80)
            .filter_map(|line| line.strip_prefix("path: "))
            .filter_map(|p| extract_path_layer(p.trim()))
            .for_each(|layer| {
                self.covered_layers.insert(layer);
            });
        if raw_query.contains("file-outline") && !self.impact_ran {
            let outline_syms = extract_outline_anchor_symbols(rendered_body);
            if !outline_syms.is_empty() {
                let mut seen = BTreeSet::new();
                self.discovered_symbols = outline_syms
                    .into_iter()
                    .chain(self.discovered_symbols.iter().cloned())
                    .filter(|sym| seen.insert(sym.clone()))
                    .take(6)
                    .collect();
                self.seen_symbols = seen;
            }
        }
    }

    fn record_referenced_path(&mut self, path: &str, sym: Option<&str>) {
        let Some(layer) = extract_path_layer(path) else {
            return;
        };
        self.referenced_layers.insert(layer.clone());
        self.layer_sample_paths
            .entry(layer.clone())
            .or_insert_with(|| path.to_owned());
        if let Some(symbol) = sym.filter(|s| is_high_signal_anchor_symbol(s, Some(path))) {
            let list = self.layer_sample_symbols.entry(layer).or_default();
            if list.len() < 3 && !list.iter().any(|existing| existing == symbol) {
                list.push(symbol.to_owned());
            }
        }
    }

    fn record_discovered_symbol(&mut self, sym: &str, path: Option<&str>) {
        if self.discovered_symbols.len() >= 6 || !is_high_signal_anchor_symbol(sym, path) {
            return;
        }
        if self.seen_symbols.insert(sym.to_owned()) {
            self.discovered_symbols.push(sym.to_owned());
        }
    }

    fn compute_open_frontiers(
        &self,
        structured: Option<&SearchDslStructuredResult>,
        index: &WorkspaceSearchIndex,
    ) -> Vec<String> {
        let mut ordered = Vec::new();
        let mut seen = BTreeSet::new();
        if let Some(receipt) = structured.and_then(|r| r.evidence_receipt.as_ref()) {
            receipt
                .open_frontiers
                .iter()
                .filter(|f| {
                    let key = extract_path_layer(f).unwrap_or_else(|| (*f).clone());
                    !self.covered_layers.contains(&key)
                })
                .map(|f| resolve_frontier_entry_path(f, index))
                .filter(|resolved| seen.insert(resolved.clone()))
                .for_each(|resolved| ordered.push(resolved));
        }
        let remaining = 4usize.saturating_sub(ordered.len());
        ordered.extend(
            self.referenced_layers
                .iter()
                .filter(|layer| {
                    !self.covered_layers.contains(*layer)
                        && !layer.ends_with("/tests")
                        && seen.insert((*layer).clone())
                })
                .take(remaining)
                .cloned(),
        );
        ordered.truncate(4);
        ordered
    }

    fn compute_epistemic_status(
        &self,
        structured: Option<&SearchDslStructuredResult>,
        open_frontiers: &[String],
    ) -> String {
        if self.conflict_count > 0 {
            return "epistemic-conflict".to_owned();
        }
        if let Some(receipt) = structured.and_then(|r| r.evidence_receipt.as_ref())
            && matches!(
                receipt.epistemic_status,
                SearchEpistemicStatus::UniqueDeduction | SearchEpistemicStatus::CompetingWorlds
            )
        {
            return receipt.epistemic_status.as_str().to_owned();
        }
        if open_frontiers.is_empty()
            && (self.total_m1_claims > 0
                || self.dusa_worlds.is_some()
                || !self.covered_layers.is_empty())
        {
            return "converged-evidence".to_owned();
        }
        "exploring".to_owned()
    }

    fn build_next_dag_templates(
        &self,
        teaching_active: bool,
        open_frontiers: &[String],
        truncation_templates: &[String],
        raw_query: &str,
    ) -> Vec<String> {
        let mut out = Vec::new();
        if !self.impact_ran && !self.discovered_symbols.is_empty() {
            let quoted: Vec<String> = self
                .discovered_symbols
                .iter()
                .take(3)
                .map(|s| format!("\"{s}\""))
                .collect();
            let arg = if quoted.len() == 1 {
                quoted[0].clone()
            } else {
                format!("({})", quoted.join(" "))
            };
            out.push(format!("workspace_search: (find-impact {arg} limit: 120)"));
        }
        out.extend(truncation_templates.iter().take(3).cloned());
        if self.impact_ran {
            let impact_room = 5usize.saturating_sub(out.len());
            let mut candidates: Vec<(bool, u8, &str)> = self
                .impact_layer_files
                .iter()
                .filter(|(_, (_, path))| !self.read_paths.contains(path.as_str()))
                .map(|(layer, (prio, path))| {
                    (
                        self.read_layers.contains(layer.as_str()),
                        *prio,
                        path.as_str(),
                    )
                })
                .collect();
            // Prioritize completely unhydrated layers (e.g. a 1-file TUI or Scheme FFI layer)
            // ahead of secondary files in layers that already have a `read-file` hydration.
            candidates.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.cmp(&b.1))
                    .then_with(|| a.2.cmp(b.2))
            });
            out.extend(
                candidates
                    .into_iter()
                    .take(impact_room)
                    .map(|(_, _, path)| {
                        format!("workspace_search: (read-file \"{path}\" signature-only?: #t)")
                    }),
            );
        }
        let frontier_room = 5usize.saturating_sub(out.len());
        out.extend(open_frontiers.iter().take(frontier_room).map(|frontier| {
            format_open_frontier_template(
                frontier,
                &self.layer_sample_paths,
                &self.layer_sample_symbols,
            )
        }));
        if out.is_empty() && teaching_active && raw_query.contains("workspace-map") {
            out.push(
                "workspace_search: (find-symbols name-contains: (\"<stemA>\" \"<stemB>\") lang: \"any\" limit: 60)"
                    .to_owned(),
            );
        }
        out
    }
}

fn impact_role_priority(role: &str) -> u8 {
    match role {
        "def" => 0,
        "caller" => 1,
        "impl" => 2,
        "ffi" => 3,
        "import" => 4,
        _ => 5,
    }
}

fn is_test_like_frontier_path(path: &str) -> bool {
    let lc = path.to_ascii_lowercase();
    lc.contains("/tests/")
        || lc.starts_with("tests/")
        || lc.contains("/benches/")
        || lc.starts_with("scheme/t/")
        || lc.contains("/t/")
        || lc.ends_with("/tests.rs")
        || lc.contains("_test.")
        || lc.contains("-test.")
}

fn is_impact_row(row: &marlin_agent_search_engine::SearchDslStructuredRow) -> bool {
    row.cells.len() == 5 && matches!(row.cells[1].as_str(), "prod" | "test")
}

fn ingest_cross_ffi_paths(rendered_text: &str) -> Vec<String> {
    rendered_text
        .lines()
        .filter_map(|line| {
            let after_at = line.split(" @ ").nth(1)?;
            let path = after_at.split(":L").next()?.trim();
            (!path.is_empty() && path.contains('/')).then(|| path.to_owned())
        })
        .collect()
}

fn ingest_affected_layers(rendered_text: &str, referenced_layers: &mut BTreeSet<String>) {
    rendered_text
        .lines()
        .take(120)
        .filter_map(|line| line.strip_prefix("affected_layers:"))
        .flat_map(|rest| rest.split(','))
        .map(|item| item.split('(').next().unwrap_or(item).trim())
        .filter(|s| !s.is_empty())
        .for_each(|layer| {
            referenced_layers.insert(layer.to_owned());
        });
}

fn format_frontier_footer(
    frontier: &EvidenceFrontier,
    layer_distribution: &str,
    impact_ran: bool,
) -> String {
    let mut out = String::new();
    let mode_tag = if frontier.teaching_kit_active {
        "teaching_kit: active"
    } else {
        "compact_mode: true"
    };
    let _ = writeln!(
        out,
        "\n[evidence_frontier | step: {} | {mode_tag} | epoch: {} | m1_claims: {} (+{}) | status: {}]",
        frontier.step,
        frontier.epoch,
        frontier.total_m1_claims,
        frontier.newly_harvested,
        frontier.epistemic_status
    );
    if !frontier.workspace_layers.is_empty() {
        let _ = writeln!(out, "workspace_layers: {}", frontier.workspace_layers);
    }
    if frontier.teaching_kit_active {
        let _ = writeln!(
            out,
            "dsl_tips: for cross-layer change impact, run ONE (find-impact (\"SymA\" \"SymB\") limit: 120) — auto-follows cross-FFI C-ABI boundaries & returns [DEFINITIONS], affected_layers, [PROD] & [TEST]; read all file signatures in 1 call via (read-file \"<path>\" signature-only?: #t) (avoid 360-line shard loops); Turn 2+ auto-unloads this kit"
        );
    }
    if !layer_distribution.is_empty() {
        let _ = writeln!(out, "matched_layer_distribution: {layer_distribution}");
    }
    if !frontier.covered_layers.is_empty() {
        let _ = writeln!(
            out,
            "covered_layers: {}",
            frontier.covered_layers.join(", ")
        );
    }
    if !frontier.ambiguous_branches.is_empty() {
        let _ = writeln!(
            out,
            "open_branches: {}",
            frontier.ambiguous_branches.join(", ")
        );
    }
    if frontier.open_frontiers.is_empty() {
        if matches!(
            frontier.epistemic_status.as_str(),
            "converged-evidence" | "unique-deduction"
        ) {
            let stop_hint = if impact_ran {
                "all cross-layer definitions and prod/test call sites verified; stop calling tools and synthesize final answer now"
            } else {
                "referenced cross-layer boundaries covered; synthesize once task requirements are met"
            };
            let _ = writeln!(out, "open_frontiers: none ({stop_hint})");
        }
    } else {
        let _ = writeln!(
            out,
            "open_frontiers: {}",
            frontier.open_frontiers.join(", ")
        );
    }
    if !frontier.next_dag_templates.is_empty() {
        let label = if frontier.teaching_kit_active {
            "next_dag_templates"
        } else {
            "next_dag"
        };
        let _ = writeln!(out, "{label}: {}", frontier.next_dag_templates.join(" | "));
    }
    out
}

fn summarize_broad_layer_distribution(
    raw_query: &str,
    rendered_body: &str,
    structured: Option<&SearchDslStructuredResult>,
) -> String {
    let Some(res) = structured else {
        return String::new();
    };
    if !raw_query.contains("find-symbols") || res.rows.len() < 12 {
        return String::new();
    }
    let is_broad = rendered_body
        .lines()
        .take(16)
        .any(|l| l.trim() == "truncated: true");
    if !is_broad {
        return String::new();
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    res.rows
        .iter()
        .filter_map(|r| r.path.as_deref())
        .filter_map(extract_path_layer)
        .for_each(|layer| {
            *counts.entry(layer).or_insert(0) += 1;
        });
    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked
        .into_iter()
        .take(6)
        .map(|(layer, n)| format!("{layer}({n})"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn build_truncated_symbol_layer_templates(
    raw_query: &str,
    rendered_body: &str,
    structured: Option<&SearchDslStructuredResult>,
    read_paths: &BTreeSet<String>,
) -> Vec<String> {
    let Some(res) = structured else {
        return Vec::new();
    };
    if !raw_query.contains("find-symbols") || res.rows.is_empty() {
        return Vec::new();
    }
    let is_truncated = rendered_body
        .lines()
        .take(16)
        .any(|l| l.trim() == "truncated: true");
    if !is_truncated {
        return Vec::new();
    }
    // `res.rows` is already ranked by directory-niche round-robin, so scanning
    // in order selects the highest-signal unread representative file from
    // distinct production layers across polyglot roots with zero extra I/O.
    let mut seen_layers = BTreeSet::new();
    let mut templates = Vec::new();
    for row in &res.rows {
        let Some(path) = row.path.as_deref() else {
            continue;
        };
        let Some(layer) = extract_path_layer(path) else {
            continue;
        };
        if layer.ends_with("/tests")
            || is_test_like_frontier_path(path)
            || read_paths.contains(path)
            || !seen_layers.insert(layer)
        {
            continue;
        }
        templates.push(format!(
            "workspace_search: (read-file \"{path}\" signature-only?: #t)"
        ));
        if templates.len() >= 3 {
            break;
        }
    }
    templates
}

fn is_generic_entrypoint_path(path: &str) -> bool {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    matches!(
        file_name,
        "lib.rs"
            | "mod.rs"
            | "main.rs"
            | "funcs.ss"
            | "index.ts"
            | "index.js"
            | "__init__.py"
            | "main.go"
    )
}

fn resolve_frontier_entry_path(frontier: &str, index: &WorkspaceSearchIndex) -> String {
    if frontier.contains('.') {
        return frontier.to_owned();
    }
    let prefix = if frontier.ends_with('/') {
        frontier.to_owned()
    } else {
        format!("{frontier}/")
    };
    let prefilter = WorkspaceEdbPrefilter {
        languages: &[],
        documents: &[],
        path_prefix: Some(&prefix),
        extension: None,
        required_tokens: &[],
        max_files: 16,
        max_facts: 1,
    };
    let snapshot = index.project_prefiltered_edb(&prefilter);
    if let Some(preferred) = snapshot
        .files
        .iter()
        .find(|f| is_generic_entrypoint_path(&f.path))
    {
        return preferred.path.clone();
    }
    if snapshot.files.len() == 1 {
        return snapshot.files[0].path.clone();
    }
    frontier.to_owned()
}

fn format_open_frontier_template(
    frontier: &str,
    layer_sample_paths: &BTreeMap<String, String>,
    layer_sample_symbols: &BTreeMap<String, Vec<String>>,
) -> String {
    if let Some(path) = layer_sample_paths.get(frontier) {
        if let Some(sym_list) = layer_sample_symbols.get(frontier).filter(|v| !v.is_empty()) {
            let quoted: Vec<String> = sym_list.iter().map(|s| format!("\"{s}\"")).collect();
            return format!(
                "workspace_search: (read-file \"{path}\" symbols: ({}) signature-only?: #t)",
                quoted.join(" ")
            );
        }
        return format!("workspace_search: (read-file \"{path}\" signature-only?: #t)");
    }
    if frontier.contains('.') {
        return format!("workspace_search: (read-file \"{frontier}\" signature-only?: #t)");
    }
    format!(
        "workspace_search: (file-outline \"{frontier}/\" projection: \"kind-summary\" limit: 60)"
    )
}

fn extract_outline_anchor_symbols(rendered_body: &str) -> Vec<String> {
    let parsed: Vec<(bool, &str)> = rendered_body
        .lines()
        .take(160)
        .filter_map(parse_outline_symbol_from_line)
        .filter(|&(_, sym)| is_high_signal_anchor_symbol(sym, None))
        .collect();
    let mut seen = BTreeSet::new();
    // Prioritize functions ahead of small helper enums/structs so `find-impact`
    // immediately fans out to cross-crate callers and consumers.
    parsed
        .iter()
        .filter(|&&(is_fn, _)| is_fn)
        .chain(parsed.iter().filter(|&&(is_fn, _)| !is_fn))
        .map(|&(_, sym)| sym)
        .filter(|sym| seen.insert((*sym).to_owned()))
        .take(4)
        .map(str::to_owned)
        .collect()
}

fn parse_outline_symbol_from_line(line: &str) -> Option<(bool, &str)> {
    let trimmed = line.trim_start();
    [
        (true, "[function] "),
        (false, "[struct] "),
        (false, "[trait] "),
        (false, "[enum] "),
        (false, "[type] "),
    ]
    .iter()
    .find_map(|&(is_fn, tag)| trimmed.split_once(tag).map(|(_, rest)| (is_fn, rest)))
    .map(|(is_fn, rest)| {
        let ident = rest
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .next()
            .unwrap_or("");
        (is_fn, ident)
    })
    .filter(|&(_, ident)| !ident.is_empty())
}

fn is_high_signal_anchor_symbol(sym: &str, path: Option<&str>) -> bool {
    if sym.len() < 6
        || sym.contains('/')
        || sym.contains(' ')
        || sym.contains(':')
        || is_generic_symbol(sym)
    {
        return false;
    }
    if let Some(p) = path {
        let lc = p.to_ascii_lowercase();
        if lc.contains("/tests/") || lc.starts_with("tests/") || lc.contains("/t/") {
            return false;
        }
    }
    let has_upper = sym.bytes().any(|b| b.is_ascii_uppercase());
    let has_sep = sym.contains('_') || sym.contains('-');
    has_upper || has_sep
}

fn detect_zero_hits(rendered_body: &str, structured: Option<&SearchDslStructuredResult>) -> bool {
    if let Some(res) = structured {
        return res.rows.is_empty() && res.choice_worlds.is_empty();
    }
    rendered_body
        .lines()
        .take(12)
        .any(|line| line.trim() == "hits: 0" || line.trim() == "results: 0")
}

fn extract_first_quoted_arg(raw_query: &str) -> Option<&str> {
    let start = raw_query.find('"')? + 1;
    let rest = raw_query.get(start..)?;
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn is_generic_symbol(sym: &str) -> bool {
    matches!(
        sym,
        "new" | "default" | "from" | "into" | "clone" | "fmt" | "build" | "run" | "init" | "main"
    )
}

fn extract_path_layer(path: &str) -> Option<String> {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return None;
    }
    if segs[0] == "crates" && segs.len() >= 3 && matches!(segs[2], "tests" | "benches") {
        return Some(format!("crates/{}/tests", segs[1]));
    }
    if matches!(segs[0], "crates" | "scheme" | "packages") && segs.len() >= 2 {
        return Some(format!("{}/{}", segs[0], segs[1]));
    }
    (segs.len() >= 2).then(|| segs[0].to_owned())
}

fn summarize_workspace_layers(index: &WorkspaceSearchIndex) -> String {
    let prefilter = WorkspaceEdbPrefilter {
        languages: &[],
        documents: &[],
        path_prefix: None,
        extension: None,
        required_tokens: &[],
        max_files: 4096,
        max_facts: 1,
    };
    let snapshot = index.project_prefiltered_edb(&prefilter);
    if snapshot.files.is_empty() {
        return String::new();
    }
    let mut groups: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    for file in &snapshot.files {
        let mut segs = file.path.split('/').filter(|s| !s.is_empty());
        let (Some(root), Some(second), Some(_)) = (segs.next(), segs.next(), segs.next()) else {
            continue;
        };
        *groups
            .entry(root.to_owned())
            .or_default()
            .entry(second.to_owned())
            .or_insert(0) += 1;
    }
    let mut root_ranks: Vec<(String, usize, BTreeMap<String, usize>)> = groups
        .into_iter()
        .map(|(root, subs)| {
            let total: usize = subs.values().sum();
            (root, total, subs)
        })
        .collect();
    root_ranks.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    root_ranks
        .into_iter()
        .take(4)
        .map(|(root, _, subs)| format_root_layer_group(&root, subs))
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_root_layer_group(root: &str, subs: BTreeMap<String, usize>) -> String {
    let mut sub_ranks: Vec<(String, usize)> = subs.into_iter().collect();
    sub_ranks.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let names: Vec<String> = sub_ranks.into_iter().take(10).map(|(n, _)| n).collect();
    format!("{root}/({})", names.join(", "))
}

#[cfg(test)]
mod frontier_tests {
    use super::*;
    use marlin_agent_search_engine::{SearchDslStructuredRow, WorkspaceIndexConfig};

    fn empty_index() -> WorkspaceSearchIndex {
        let dir = tempfile::tempdir().expect("tempdir");
        WorkspaceSearchIndex::build_with_config(dir.path(), WorkspaceIndexConfig::default())
    }

    fn make_test_result(
        rendered_text: &str,
        rows: Vec<SearchDslStructuredRow>,
    ) -> SearchDslStructuredResult {
        SearchDslStructuredResult {
            generation_digest: "blake3-256:test".to_owned(),
            elapsed_micros: 10,
            indexed_files: 16,
            matched_files: 3,
            mode: SearchDslExecutionMode::Ascent,
            relation: "answer".to_owned(),
            repairs: Vec::new(),
            canonical_query: None,
            rows,
            choice_worlds: Vec::new(),
            budget_exhausted: None,
            evidence_receipt: None,
            rendered_text: rendered_text.to_owned(),
        }
    }

    #[test]
    fn impact_frontier_prefers_def_over_ref_and_prioritizes_unread_layers() {
        let index = empty_index();
        let mut state = SessionFrontierState::new("p6-impact-frontier", 1);

        // Pre-read one file inside `crates/engine` so `crates/engine` is already hydrated.
        state.advance(
            SearchQueryTier::BruteForce,
            "(read-file \"crates/engine/src/other.rs\" signature-only?: #t)",
            "path: crates/engine/src/other.rs\nhits: 1\n",
            None,
            &index,
        );

        let structured = make_test_result(
            "affected_layers: crates/engine(2), crates/tui(1)\n[DEFINITIONS]\n",
            vec![
                SearchDslStructuredRow {
                    cells: vec![
                        "ref".to_owned(),
                        "prod".to_owned(),
                        "SearchReq".to_owned(),
                        "crates/engine/src/reexport.rs".to_owned(),
                        "5".to_owned(),
                    ],
                    display: String::new(),
                    path: Some("crates/engine/src/reexport.rs".to_owned()),
                    line: Some(5),
                },
                SearchDslStructuredRow {
                    cells: vec![
                        "def".to_owned(),
                        "prod".to_owned(),
                        "SearchReq".to_owned(),
                        "crates/engine/src/types.rs".to_owned(),
                        "20".to_owned(),
                    ],
                    display: String::new(),
                    path: Some("crates/engine/src/types.rs".to_owned()),
                    line: Some(20),
                },
                SearchDslStructuredRow {
                    cells: vec![
                        "caller".to_owned(),
                        "prod".to_owned(),
                        "dispatch_tui".to_owned(),
                        "crates/tui/src/app.rs".to_owned(),
                        "42".to_owned(),
                    ],
                    display: String::new(),
                    path: Some("crates/tui/src/app.rs".to_owned()),
                    line: Some(42),
                },
            ],
        );

        let (frontier, _footer) = state.advance(
            SearchQueryTier::FastAscent,
            "(find-impact \"SearchReq\" limit: 120)",
            &structured.rendered_text,
            Some(&structured),
            &index,
        );
        assert_eq!(frontier.next_dag_templates.len(), 2);
        assert_eq!(
            frontier.next_dag_templates[0],
            "workspace_search: (read-file \"crates/tui/src/app.rs\" signature-only?: #t)",
            "completely unread impact layer `crates/tui` must rank first in next_dag"
        );
        assert_eq!(
            frontier.next_dag_templates[1],
            "workspace_search: (read-file \"crates/engine/src/types.rs\" signature-only?: #t)",
            "within `crates/engine`, def file (`types.rs`) must beat earlier ref file (`reexport.rs`)"
        );
    }

    #[test]
    fn truncated_symbol_layer_templates_skip_scheme_t_and_rust_test_files() {
        let structured = make_test_result(
            "results: 80\nreturned: 3\ntruncated: true\n",
            vec![
                SearchDslStructuredRow {
                    cells: vec!["cedar_test".to_owned()],
                    display: String::new(),
                    path: Some("scheme/t/governance-test.ss".to_owned()),
                    line: Some(10),
                },
                SearchDslStructuredRow {
                    cells: vec!["stream_unit_test".to_owned()],
                    display: String::new(),
                    path: Some("crates/stream/src/gateway_test.rs".to_owned()),
                    line: Some(20),
                },
                SearchDslStructuredRow {
                    cells: vec!["validate_turn".to_owned()],
                    display: String::new(),
                    path: Some("crates/stream/src/gateway.rs".to_owned()),
                    line: Some(30),
                },
            ],
        );
        let templates = build_truncated_symbol_layer_templates(
            "(find-symbols name-contains: \"stream\" limit: 60)",
            &structured.rendered_text,
            Some(&structured),
            &BTreeSet::new(),
        );
        assert_eq!(
            templates,
            vec![
                "workspace_search: (read-file \"crates/stream/src/gateway.rs\" signature-only?: #t)"
            ]
        );
    }
}
