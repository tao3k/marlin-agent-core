// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Bidirectional `org-mode` <-> Rust `TaskActorControlPlane` synchronization,
//! workspace restart auto-hydration, and live `org:tasks` projection.

use std::{collections::HashMap, sync::atomic::Ordering};

use crate::wire::marlin::projection::v1::{GraphRecordView, GraphVisibleSurface};

use super::dired_babel::{MAX_SCHEME_BRIDGE_FILE_BYTES, read_bounded_scheme_file};
use super::scheme_bridge::{SCHEME_WRITE_TMP_SEQ, UnifiedSchemeBridge};

impl UnifiedSchemeBridge {
    /// Scans workspace `.org` files once to rehydrate `IN_PROGRESS` headlines that
    /// carry `:TASK_ID:` properties into `org_task_bindings` and `TaskActorControlPlane`,
    /// preserving bidirectional Org <-> TaskActor sync across daemon restarts.
    pub(super) fn rehydrate_org_task_bindings_once(&self) {
        if self.namespace != "org" {
            return;
        }
        let Some(cp) = self.task_actors.as_ref() else {
            return;
        };
        if self
            .org_bindings_hydrated
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let Ok(ws_canon) = self.canonical_workspace_root() else {
            return;
        };
        let files = self.collect_workspace_org_file_paths(&ws_canon);
        let hydrated_any = files.into_iter().fold(false, |any, (rel, path)| {
            self.rehydrate_org_file_tasks(cp, &rel, &path) || any
        });
        if hydrated_any {
            self.ensure_org_task_reverse_sync_watcher();
        }
    }

    fn rehydrate_org_file_tasks(
        &self,
        cp: &crate::TaskActorControlPlane,
        rel: &str,
        path: &std::path::Path,
    ) -> bool {
        let Ok(bytes) = read_bounded_scheme_file(path, MAX_SCHEME_BRIDGE_FILE_BYTES) else {
            return false;
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut hydrated_any = false;
        for (line_num, title, tid) in scan_in_progress_org_task_ids(&text) {
            if self.rehydrate_single_org_task(cp, rel, line_num, title, tid) {
                hydrated_any = true;
            }
        }
        hydrated_any
    }

    fn rehydrate_single_org_task(
        &self,
        cp: &crate::TaskActorControlPlane,
        rel: &str,
        line_num: usize,
        title: String,
        tid: String,
    ) -> bool {
        let Ok(task_id) = marlin_agent_runtime::TaskActorId::new(tid.clone()) else {
            return false;
        };
        let cursor = match cp.register_actor(crate::RegisterTaskActorRequest {
            task_id: task_id.clone(),
            title: if title.is_empty() { tid.clone() } else { title },
            scope_mode: marlin_agent_runtime::TaskActorScopeMode::Project,
        }) {
            Ok(c) => c,
            Err(_) => match cp.snapshot().actors.get(&task_id) {
                Some(rec) => rec.cursor.clone(),
                None => return false,
            },
        };
        if cursor.status == marlin_agent_runtime::TaskActorStatus::OpenFocus {
            let seq = SCHEME_WRITE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            if let Ok(req_id) =
                marlin_agent_runtime::DispatchRequestId::new(format!("org-rehydrate-{tid}-{seq}"))
            {
                let _ = cp.admit_dispatch(marlin_agent_runtime::MarlinDispatchEnvelope {
                    request_id: req_id,
                    task_id: task_id.clone(),
                    operation: marlin_agent_runtime::GraphDispatchOperation::ExecuteFrontier,
                    fencing_epoch: cursor.fencing_epoch,
                    scope_mode: cursor.scope_mode,
                    join_node_id: None,
                    substrate_target: marlin_agent_runtime::GraphSubstrateTarget::PureMemory,
                });
            }
        }
        if let Ok(mut guard) = self.org_task_bindings.lock() {
            guard.insert(task_id, (rel.to_owned(), line_num));
            return true;
        }
        false
    }

    /// Projects live `TaskActorControlPlane` actors for `org:tasks` queries.
    pub(super) fn project_org_task_actor_records(&self) -> Vec<GraphRecordView> {
        self.rehydrate_org_task_bindings_once();
        let Some(cp) = self.task_actors.as_ref() else {
            return Vec::new();
        };
        let snap = cp.snapshot();
        let bindings = self
            .org_task_bindings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let mut records = Vec::with_capacity(snap.actors.len());
        for (tid, rec) in snap.actors {
            let status_str = format!("{:?}", rec.cursor.status);
            let mut facets = HashMap::new();
            facets.insert("task_id".to_owned(), tid.as_str().to_owned());
            facets.insert("status".to_owned(), status_str.clone());
            facets.insert("annotation".to_owned(), status_str.clone());
            facets.insert(
                "fencing_epoch".to_owned(),
                rec.cursor.fencing_epoch.value().to_string(),
            );
            let (source_path, start_line, location_suffix) = match bindings.get(&tid) {
                Some((p, ln)) => {
                    facets.insert("org_path".to_owned(), p.clone());
                    facets.insert("org_line".to_owned(), ln.to_string());
                    facets.insert("action".to_owned(), format!("open:{p}:{ln}"));
                    (Some(p.clone()), Some(*ln as u32), format!(" · {p}:{ln}"))
                }
                None => {
                    facets.insert("action".to_owned(), "view:org:view@tasks".to_owned());
                    (None, None, String::new())
                }
            };
            records.push(GraphRecordView {
                record_id: format!("org:task:{}", tid.as_str()),
                surface: GraphVisibleSurface::Workspace as i32,
                kind: "org.task_actor".to_owned(),
                title: rec.title,
                summary: format!(
                    "{:?} · epoch={}{}",
                    rec.cursor.status,
                    rec.cursor.fencing_epoch.value(),
                    location_suffix
                ),
                source_path,
                start_line,
                end_line: start_line,
                facets,
            });
        }
        records
    }

    /// Synchronizes `org.dispatch-task` and `org.complete-task` with the mounted
    /// Rust `TaskActorControlPlane`, turning `*Org Agenda*` into a live control
    /// surface backed by `TaskActorRuntimeRegistry` & pinned-Index Workbench tabs,
    /// and ensures the reverse watcher auto-syncs terminal actor states back to `.org`.
    pub(super) fn sync_org_task_actor(
        &self,
        action: &str,
        write_target: &str,
        extra: &str,
        updated_org: &str,
    ) -> Option<String> {
        if self.namespace != "org" {
            return None;
        }
        let cp = self.task_actors.as_ref()?;
        if action != "dispatch-task" && action != "complete-task" {
            return None;
        }
        let mut parts = extra.split('\t');
        let line_num = parts
            .next()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(1);
        let arg1 = parts.next().map(str::trim).unwrap_or("");
        let (headline_title, prop_task_id) =
            extract_org_headline_and_task_id(updated_org, line_num);

        match action {
            "dispatch-task" => {
                let raw_tid = if !prop_task_id.is_empty() {
                    prop_task_id
                } else if !arg1.is_empty() {
                    arg1.to_owned()
                } else {
                    format!("task-L{line_num}")
                };
                let task_id = marlin_agent_runtime::TaskActorId::new(raw_tid.clone()).ok()?;
                let title = if headline_title.is_empty() {
                    raw_tid.clone()
                } else {
                    headline_title
                };
                let cursor = match cp.register_actor(crate::RegisterTaskActorRequest {
                    task_id: task_id.clone(),
                    title,
                    scope_mode: marlin_agent_runtime::TaskActorScopeMode::Project,
                }) {
                    Ok(c) => c,
                    Err(_) => cp.snapshot().actors.get(&task_id)?.cursor.clone(),
                };
                let seq = SCHEME_WRITE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
                let req_id = marlin_agent_runtime::DispatchRequestId::new(format!(
                    "org-dispatch-{raw_tid}-{seq}"
                ))
                .ok()?;
                let envelope = marlin_agent_runtime::MarlinDispatchEnvelope {
                    request_id: req_id,
                    task_id: task_id.clone(),
                    operation: marlin_agent_runtime::GraphDispatchOperation::ExecuteFrontier,
                    fencing_epoch: cursor.fencing_epoch,
                    scope_mode: cursor.scope_mode,
                    join_node_id: None,
                    substrate_target: marlin_agent_runtime::GraphSubstrateTarget::PureMemory,
                };
                match cp.admit_dispatch(envelope) {
                    Ok(_) => {
                        if let Ok(mut guard) = self.org_task_bindings.lock() {
                            guard.insert(task_id.clone(), (write_target.to_owned(), line_num));
                        }
                        self.ensure_org_task_reverse_sync_watcher();
                        let epoch = cp
                            .snapshot()
                            .actors
                            .get(&task_id)
                            .map(|r| r.cursor.fencing_epoch.value())
                            .unwrap_or(cursor.fencing_epoch.value());
                        Some(format!("[TaskActor {raw_tid} running epoch={epoch}]"))
                    }
                    Err(err) => Some(format!("[TaskActor {raw_tid} dispatch skipped: {err}]")),
                }
            }
            "complete-task" => {
                let raw_tid = if !prop_task_id.is_empty() {
                    prop_task_id
                } else {
                    parts.next().map(str::trim).unwrap_or("").to_owned()
                };
                if raw_tid.is_empty() {
                    return None;
                }
                let task_id = marlin_agent_runtime::TaskActorId::new(raw_tid.clone()).ok()?;
                if let Ok(mut guard) = self.org_task_bindings.lock() {
                    guard.remove(&task_id);
                }
                let cursor = cp.snapshot().actors.get(&task_id)?.cursor.clone();
                let receipt_status = match arg1.to_ascii_lowercase().as_str() {
                    "failed" | "aborted" | "error" => {
                        marlin_agent_runtime::ExecutionReceiptStatus::Failed
                    }
                    _ => marlin_agent_runtime::ExecutionReceiptStatus::Settled,
                };
                let seq = SCHEME_WRITE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
                let req_id = marlin_agent_runtime::DispatchRequestId::new(format!(
                    "org-complete-{raw_tid}-{seq}"
                ))
                .ok()?;
                let receipt = marlin_agent_runtime::MarlinExecutionReceipt {
                    request_id: req_id,
                    task_id,
                    fencing_epoch: cursor.fencing_epoch,
                    status: receipt_status,
                };
                match cp.reconcile_receipt(&receipt) {
                    Ok(dec) => Some(format!(
                        "[TaskActor {raw_tid} {:?} epoch={}]",
                        dec.next_status,
                        dec.next_epoch.value()
                    )),
                    Err(err) => Some(format!("[TaskActor {raw_tid} reconcile skipped: {err}]")),
                }
            }
            _ => None,
        }
    }

    /// Lazily spawns ONE background Tokio watcher on `TaskActorControlPlane::subscribe_workbench_tabs()`
    /// so external `TaskActor` terminal transitions (`Settled` / `Failed` / `Aborted`) automatically
    /// invoke `org.complete-task`, atomically update the linked `.org` file, and clear SWR cache.
    pub(super) fn ensure_org_task_reverse_sync_watcher(&self) {
        let Some(cp) = self.task_actors.clone() else {
            return;
        };
        if self
            .reverse_sync_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.reverse_sync_started.store(false, Ordering::SeqCst);
            return;
        };
        let bridge = self.clone();
        let mut tabs_rx = cp.subscribe_workbench_tabs();
        handle.spawn(async move {
            while tabs_rx.changed().await.is_ok() {
                let snap = cp.snapshot();
                let mut completed: Vec<(
                    marlin_agent_runtime::TaskActorId,
                    String,
                    usize,
                    &'static str,
                )> = Vec::new();
                if let Ok(mut guard) = bridge.org_task_bindings.lock() {
                    let terminal_keys: Vec<_> = guard
                        .iter()
                        .filter_map(|(tid, (path, line))| {
                            let rec = snap.actors.get(tid)?;
                            let st = match rec.cursor.status {
                                marlin_agent_runtime::TaskActorStatus::Settled => "done",
                                marlin_agent_runtime::TaskActorStatus::Failed => "failed",
                                marlin_agent_runtime::TaskActorStatus::Aborted => "aborted",
                                _ => return None,
                            };
                            Some((tid.clone(), path.clone(), *line, st))
                        })
                        .collect();
                    for item in terminal_keys {
                        guard.remove(&item.0);
                        completed.push(item);
                    }
                }
                for (_tid, org_path, line_num, status_str) in completed {
                    let Ok(confined) = bridge.confine_scheme_workspace_path(&org_path) else {
                        continue;
                    };
                    let Ok(bytes) =
                        read_bounded_scheme_file(&confined, MAX_SCHEME_BRIDGE_FILE_BYTES)
                    else {
                        continue;
                    };
                    let payload = String::from_utf8_lossy(&bytes).into_owned();
                    let extra = format!("{line_num}\t{status_str}");
                    if let Ok(res) = bridge
                        .backend
                        .dispatch_command(super::SchemeBridgeCommandRequest {
                            namespace: "org",
                            action: "complete-task",
                            arg: Some(&org_path),
                            extra: &extra,
                            payload: &payload,
                        })
                        .await
                        && res.ok
                        && let Some(updated) =
                            res.updated_content.as_deref().filter(|s| !s.is_empty())
                    {
                        let _ = bridge.write_workspace_file_atomic(&org_path, updated);
                        bridge.cache.clear();
                    }
                }
            }
        });
    }
}

/// Extracts the Org headline title at 1-based `target_line` and any `:TASK_ID:`
/// property in the `:PROPERTIES:` drawer immediately following that headline.
fn extract_org_headline_and_task_id(org_text: &str, target_line: usize) -> (String, String) {
    let lines: Vec<&str> = org_text.lines().collect();
    if target_line == 0 || target_line > lines.len() {
        return (String::new(), String::new());
    }
    let idx = target_line - 1;
    let raw_headline = lines[idx].trim_start_matches('*').trim();
    let title = raw_headline
        .split_whitespace()
        .skip_while(|tok| {
            matches!(
                *tok,
                "TODO" | "NEXT" | "IN_PROGRESS" | "WAITING" | "DONE" | "CANCELED"
            ) || (tok.starts_with("[#") && tok.ends_with(']'))
        })
        .take_while(|tok| !(tok.starts_with(':') && tok.ends_with(':') && tok.len() > 2))
        .collect::<Vec<_>>()
        .join(" ");

    let mut task_id = String::new();
    let mut in_drawer = false;
    for &ln in &lines[(idx + 1)..] {
        let trimmed = ln.trim();
        if trimmed.starts_with('*') && trimmed.trim_start_matches('*').starts_with(' ') {
            break;
        }
        if trimmed.eq_ignore_ascii_case(":PROPERTIES:") {
            in_drawer = true;
            continue;
        }
        if in_drawer {
            if trimmed.eq_ignore_ascii_case(":END:") {
                break;
            }
            if let Some(rest) = trimmed
                .strip_prefix(":TASK_ID:")
                .or_else(|| trimmed.strip_prefix(":task_id:"))
            {
                task_id = rest.trim().to_owned();
                break;
            }
        }
    }
    (title, task_id)
}

/// Scans an Org file for all `IN_PROGRESS` headlines that carry a `:TASK_ID:` property.
fn scan_in_progress_org_task_ids(org_text: &str) -> Vec<(usize, String, String)> {
    let mut out = Vec::new();
    for (idx, line) in org_text.lines().enumerate() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with('*') {
            continue;
        }
        let after_stars = trimmed.trim_start_matches('*');
        if !after_stars.starts_with(' ') {
            continue;
        }
        if !after_stars.trim_start().starts_with("IN_PROGRESS") {
            continue;
        }
        let line_num = idx + 1;
        let (title, tid) = extract_org_headline_and_task_id(org_text, line_num);
        if !tid.is_empty() {
            out.push((line_num, title, tid));
        }
    }
    out
}
