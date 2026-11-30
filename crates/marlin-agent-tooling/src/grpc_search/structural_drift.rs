// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Comment- and line-number-invariant workspace structural drift classifier
//! projected directly from Marlin's native [`WorkspaceSearchIndex`] Open EDB
//! (zero custom regexes or language mini-parsers).

use std::collections::{BTreeMap, BTreeSet};

use marlin_agent_search_engine::{WorkspaceEdbPrefilter, WorkspaceSearchIndex};

use super::kontinuum_bridge::ReconcileReclaimResponse;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CanonicalStructuralEntity {
    kind: String,
    language_kind: String,
    name: String,
    attrs: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CanonicalStructuralEdge {
    src: String,
    relation: String,
    dst: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStructuralSignature {
    language: Option<String>,
    entities: Vec<CanonicalStructuralEntity>,
    edges: Vec<CanonicalStructuralEdge>,
}

/// Comment- and line-number-invariant workspace structural snapshot projected
/// directly from Marlin's native [`WorkspaceSearchIndex`] Open EDB.
///
/// Tracks per-file AST entities `(kind, language_kind, name, attrs)` and
/// structural relation edges `(src, relation, dst)` alongside the raw content
/// `generation_digest`. Comment/whitespace-only edits advance `generation_digest`
/// while leaving per-file structural signatures identical, preventing spurious
/// Kontinuum KV cache invalidations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceStructuralSnapshot {
    pub generation_digest: String,
    files: BTreeMap<String, FileStructuralSignature>,
}

impl WorkspaceStructuralSnapshot {
    /// Captures a lossless structural snapshot over every live file currently in `index`.
    #[must_use]
    pub fn capture(index: &WorkspaceSearchIndex) -> Self {
        let prefilter = WorkspaceEdbPrefilter {
            languages: &[],
            documents: &[],
            path_prefix: None,
            extension: None,
            required_tokens: &[],
            max_files: index.file_count().max(1),
            max_facts: usize::MAX,
        };
        let edb = index.project_prefiltered_edb(&prefilter);
        let mut files: BTreeMap<String, FileStructuralSignature> = edb
            .files
            .into_iter()
            .map(|f| {
                (
                    f.path,
                    FileStructuralSignature {
                        language: f.language,
                        entities: Vec::new(),
                        edges: Vec::new(),
                    },
                )
            })
            .collect();

        for ent in edb.entities {
            let mut attrs: Vec<(String, String)> = ent
                .attrs
                .into_iter()
                .map(|a| (a.key, a.value))
                .collect();
            attrs.sort();
            let entry = files
                .entry(ent.path)
                .or_insert_with(|| FileStructuralSignature {
                    language: (!ent.language.is_empty()).then_some(ent.language),
                    entities: Vec::new(),
                    edges: Vec::new(),
                });
            entry.entities.push(CanonicalStructuralEntity {
                kind: ent.kind,
                language_kind: ent.language_kind,
                name: ent.name,
                attrs,
            });
        }

        for edge in edb.edges {
            let entry = files
                .entry(edge.path)
                .or_insert_with(|| FileStructuralSignature {
                    language: None,
                    entities: Vec::new(),
                    edges: Vec::new(),
                });
            entry.edges.push(CanonicalStructuralEdge {
                src: edge.src,
                relation: edge.relation,
                dst: edge.dst,
            });
        }

        for sig in files.values_mut() {
            sig.entities.sort();
            sig.edges.sort();
        }

        Self {
            generation_digest: edb.generation_digest.as_str().to_owned(),
            files,
        }
    }

    /// Number of indexed files tracked in this snapshot.
    #[must_use]
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Classifies raw vs structural drift between `self` (previous) and `next`.
    #[must_use]
    pub fn diff_structural_drift(&self, next: &Self) -> WorkspaceStructuralDrift {
        let structural_drifted_paths: Vec<String> = self
            .files
            .iter()
            .filter(|(path, prev_sig)| next.files.get(*path) != Some(*prev_sig))
            .map(|(path, _)| path.clone())
            .chain(
                next.files
                    .keys()
                    .filter(|path| !self.files.contains_key(*path))
                    .cloned(),
            )
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        WorkspaceStructuralDrift {
            previous_generation_digest: self.generation_digest.clone(),
            current_generation_digest: next.generation_digest.clone(),
            raw_content_changed: self.generation_digest != next.generation_digest,
            structural_drifted_paths,
        }
    }
}

/// Deterministic diff classifying raw disk content changes vs structural AST drift.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceStructuralDrift {
    pub previous_generation_digest: String,
    pub current_generation_digest: String,
    pub raw_content_changed: bool,
    pub structural_drifted_paths: Vec<String>,
}

/// End-to-end report returned by [`super::SearchGatewayService::sync_and_reconcile_structural_drift`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceDriftReconcileReport {
    pub drift: WorkspaceStructuralDrift,
    /// `None` when no file exhibited structural drift (comment/whitespace-only edit
    /// or unchanged workspace -> zero Kontinuum invalidation RPC sent).
    pub reclaim: Option<ReconcileReclaimResponse>,
}
