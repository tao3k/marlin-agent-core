// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Host-side execution of Scheme atomic effects on the single-threaded runtime pump.

use std::{
    collections::HashMap,
    env,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use marlin_agent_app_server::{
    AllowlistSandboxRunner, OpenAiCompatibleHttpClient, RegisterTaskActorRequest, StorageCasStore,
    TaskActorControlPlane,
    ui_grpc::MyGoBridgeHost,
    wire::marlin::projection::v1::{GraphRecordView, GraphTrajectoryEvent, GraphVisibleSurface},
};
use marlin_agent_graph::{
    DetourMode, DisclosureDepth, DispatchRequestId, ExecutionReceiptStatus, FencingEpoch,
    GovernedContextCapsule, GraphDispatchOperation, GraphSubstrateTarget, KvPrefixDigest,
    MarlinDispatchEnvelope, MarlinExecutionReceipt, TaskActorId, TaskActorScopeMode,
};
use marlin_agent_storage::TursoAgentStorage;

use crate::{
    FleetAuditCapsuleProjection, SchemeAtomicEffect, SchemeAtomicReceipt, SchemeFleetDispatchStep,
    governance_host::{
        DEFAULT_GOVERNANCE_CHECKPOINT_KEY, GovernanceHostController, SharedProjectionRecords,
    },
};

static TRAJECTORY_EVENT_SEQ: AtomicU64 = AtomicU64::new(1);

pub(super) fn publish_fleet_audit_projection(
    host: &MyGoBridgeHost,
    records: &SharedProjectionRecords,
    node_id: &str,
    node_kind: &str,
    disclosure_level: &str,
    capsule: &FleetAuditCapsuleProjection,
) {
    let mut facets = HashMap::new();
    facets.insert(
        "active_actor_count".to_owned(),
        capsule.active_actor_count.to_string(),
    );
    facets.insert(
        "archived_actor_count".to_owned(),
        capsule.archived_actor_count.to_string(),
    );
    facets.insert("peek_count".to_owned(), capsule.peek_count.to_string());
    facets.insert(
        "total_active_defeaters".to_owned(),
        capsule.total_active_defeaters.to_string(),
    );
    facets.insert(
        "total_human_inbox_items".to_owned(),
        capsule.total_human_inbox_items.to_string(),
    );
    facets.insert("disclosure_level".to_owned(), disclosure_level.to_owned());
    facets.insert(
        "favored_path_collapsed".to_owned(),
        capsule.favored_path_collapsed.to_string(),
    );
    facets.insert(
        "authenticates_evidence".to_owned(),
        capsule.authenticates_evidence.to_string(),
    );
    facets.insert(
        "authorizes_effect".to_owned(),
        capsule.authorizes_effect.to_string(),
    );

    let record = GraphRecordView {
        record_id: "scheme:fleet:audit-capsule".to_owned(),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: "scheme.fleet.audit_capsule".to_owned(),
        title: "Scheme Fleet Non-Authorizing Audit Capsule".to_owned(),
        summary: format!(
            "active={} archived={} defeaters={} inbox={} disclosure={disclosure_level}",
            capsule.active_actor_count,
            capsule.archived_actor_count,
            capsule.total_active_defeaters,
            capsule.total_human_inbox_items
        ),
        source_path: Some("scheme/graph-engine/fleet-controller.ss".to_owned()),
        start_line: None,
        end_line: None,
        facets: facets.clone(),
    };
    records.upsert_and_publish(host, record);

    let seq = TRAJECTORY_EVENT_SEQ.fetch_add(1, Ordering::Relaxed);
    host.publish_graph_trajectory_event(GraphTrajectoryEvent {
        event_id: format!("scheme-ev-{seq}"),
        run_id: "scheme-fleet-live".to_owned(),
        node_id: node_id.to_owned(),
        node_kind: node_kind.to_owned(),
        status: "completed".to_owned(),
        node_receipt: None,
        metadata: facets,
    });
}

/// Parsed allowlisted declarative UI action and optional argument routed to Scheme.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedSchemeUiCommand {
    pub action: &'static str,
    pub arg: Option<String>,
}

/// Strictly allowlists declarative UI commands that may be routed to Scheme
/// `FleetWorkbenchController.` via `DispatchUiEvent(RecordCommand)`.
///
/// Security invariant: `task-human-approve` is deliberately EXCLUDED so human approval
/// can NEVER bypass the one-shot `ApprovalGateService::submit_graph_human_decision` gate.
#[doc(hidden)]
pub fn parse_scheme_ui_command(raw: &str) -> Option<ParsedSchemeUiCommand> {
    let body = raw.trim().strip_prefix("scheme:")?.trim();
    let (action_raw, arg) = match body.split_once(char::is_whitespace) {
        Some((head, tail)) => {
            let trimmed_arg = tail.trim();
            let opt_arg = if trimmed_arg.is_empty() {
                None
            } else {
                Some(trimmed_arg.to_owned())
            };
            (head, opt_arg)
        }
        None => (body, None),
    };
    let action = match action_raw {
        "task-drill-l0" => "task-drill-l0",
        "task-drill-l1" => "task-drill-l1",
        "task-drill-l2" => "task-drill-l2",
        "task-drill-l3" => "task-drill-l3",
        "task-propose-branch" => "task-propose-branch",
        "task-detour-blocker" => "task-detour-blocker",
        "task-detour-sidequest" => "task-detour-sidequest",
        "task-detour-exit-return" => "task-detour-exit-return",
        "task-detour-exit-absorb" => "task-detour-exit-absorb",
        "task-detour-exit-abort" => "task-detour-exit-abort",
        "task-detour-exit-sibling" => "task-detour-exit-sibling",
        "task-peek" => "task-peek",
        "task-reopen" => "task-reopen",
        "task-fleet-step" => "task-fleet-step",
        "task-sandbox-verify" => "task-sandbox-verify",
        _ => return None,
    };
    Some(ParsedSchemeUiCommand { action, arg })
}

pub(super) fn parse_disclosure_depth(raw: &str) -> DisclosureDepth {
    match raw {
        "L0" => DisclosureDepth::L0,
        "L1" => DisclosureDepth::L1,
        "L2" => DisclosureDepth::L2,
        _ => DisclosureDepth::L3,
    }
}

#[doc(hidden)]
pub fn parse_detour_mode_or_mainline(raw: &str) -> DetourMode {
    match raw {
        "blocker-active" => DetourMode::BlockerActive,
        "side-quest-active" => DetourMode::SideQuestActive,
        _ => DetourMode::Mainline,
    }
}

pub(super) const MAX_CONCURRENT_SCHEME_EFFECTS: usize = 16;

/// Returns `true` if `key` belongs to the Governance Authority's reserved durable `MGV1`/`MGF1`
/// checkpoint namespace so untrusted `SchemeAtomicEffect::CasPut` effects can NEVER overwrite
/// durable E-Stop latches or security fact graphs (SM30).
pub fn is_reserved_governance_cas_key(key: &str) -> bool {
    let trimmed = key.trim();
    trimmed == DEFAULT_GOVERNANCE_CHECKPOINT_KEY
        || trimmed.starts_with("checkpoint:governance")
        || trimmed.ends_with(":facts")
}

/// Host capability bundle supplied to [`run_one_atomic_effect`].
pub struct AtomicEffectExecutionContext {
    pub cas: Option<Arc<StorageCasStore<TursoAgentStorage>>>,
    pub sandbox: Option<Arc<AllowlistSandboxRunner>>,
    pub governance_host: Arc<GovernanceHostController>,
    pub http_llm: Option<Arc<OpenAiCompatibleHttpClient>>,
    pub loopback_llm_response: Option<Arc<str>>,
}

/// Executes one Scheme-emitted atomic effect against the mounted host substrate capabilities.
pub async fn run_one_atomic_effect(
    context: AtomicEffectExecutionContext,
    effect: SchemeAtomicEffect,
) -> SchemeAtomicReceipt {
    let AtomicEffectExecutionContext {
        cas,
        sandbox,
        governance_host,
        http_llm,
        loopback_llm_response,
    } = context;
    match effect {
        SchemeAtomicEffect::CasGet(payload) => {
            let crate::SchemeCasGetEffect { effect_id, key } = payload;
            let Some(store) = cas else {
                return SchemeAtomicReceipt::EffectError {
                    effect_id,
                    message: "turso cas store not mounted on marlin-scheme-host".to_owned(),
                };
            };
            match store.get_blob(&key).await {
                Ok(Some(bytes)) => SchemeAtomicReceipt::CasHit { effect_id, bytes },
                Ok(None) => SchemeAtomicReceipt::CasMiss(effect_id),
                Err(message) => SchemeAtomicReceipt::EffectError { effect_id, message },
            }
        }
        SchemeAtomicEffect::CasPut(payload) => {
            let crate::SchemeCasPutEffect {
                effect_id,
                key,
                bytes,
            } = payload;
            if is_reserved_governance_cas_key(&key) {
                return SchemeAtomicReceipt::EffectError {
                    effect_id,
                    message: format!(
                        "cas-put-denied: cannot overwrite reserved governance checkpoint key {key:?}"
                    ),
                };
            }
            let Some(store) = cas else {
                return SchemeAtomicReceipt::EffectError {
                    effect_id,
                    message: "turso cas store not mounted on marlin-scheme-host".to_owned(),
                };
            };
            match store.put_blob(&key, bytes).await {
                Ok(()) => SchemeAtomicReceipt::CasStored(effect_id),
                Err(message) => SchemeAtomicReceipt::EffectError { effect_id, message },
            }
        }
        SchemeAtomicEffect::SandboxRun {
            effect_id,
            program,
            args,
            cwd,
        } => {
            if let Err(err) =
                governance_host.authorize_sandbox_effect("scheme-sandbox-worker", &program)
            {
                return SchemeAtomicReceipt::SandboxExited {
                    effect_id,
                    exit_code: 126,
                    stdout: Vec::new(),
                    stderr: err.into_bytes(),
                };
            }
            match sandbox {
                Some(runner) => match runner.run_command(program, args, cwd).await {
                    Ok((exit_code, stdout, stderr)) => SchemeAtomicReceipt::SandboxExited {
                        effect_id,
                        exit_code,
                        stdout,
                        stderr,
                    },
                    Err(message) => SchemeAtomicReceipt::SandboxExited {
                        effect_id,
                        exit_code: 126,
                        stdout: Vec::new(),
                        stderr: format!("sandbox-denied: {message}").into_bytes(),
                    },
                },
                None => SchemeAtomicReceipt::SandboxExited {
                    effect_id,
                    exit_code: 126,
                    stdout: Vec::new(),
                    stderr: b"sandbox-denied: no authorized sandbox policy mounted".to_vec(),
                },
            }
        }
        SchemeAtomicEffect::LlmComplete { effect_id, request } => {
            if let Err(err) =
                governance_host.authorize_llm_effect("scheme-llm-worker", "llm-complete")
            {
                return SchemeAtomicReceipt::EffectError {
                    effect_id,
                    message: err,
                };
            }
            if let Some(client) = http_llm {
                match client.complete_text(&request).await {
                    Ok(content) => SchemeAtomicReceipt::LlmCompleted { effect_id, content },
                    Err(message) => SchemeAtomicReceipt::EffectError { effect_id, message },
                }
            } else if let Some(content) = loopback_llm_response {
                SchemeAtomicReceipt::LlmCompleted {
                    effect_id,
                    content: content.as_ref().to_owned(),
                }
            } else {
                SchemeAtomicReceipt::EffectError {
                    effect_id,
                    message: "llm gateway not configured on marlin-scheme-host".to_owned(),
                }
            }
        }
    }
}

pub(super) fn parse_sandbox_runner_from_env() -> Option<Arc<AllowlistSandboxRunner>> {
    let raw = env::var("MARLIN_SCHEME_SANDBOX_ALLOWLIST").ok()?;
    let allowed: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if allowed.is_empty() {
        return None;
    }
    let timeout_ms = env::var("MARLIN_SCHEME_SANDBOX_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .unwrap_or(5_000);
    let mut runner =
        AllowlistSandboxRunner::new(Duration::from_millis(timeout_ms), 65_536, allowed);
    if let Ok(root) = env::var("MARLIN_SCHEME_SANDBOX_ROOT") {
        let trimmed = root.trim();
        if !trimmed.is_empty() {
            runner = runner.with_confined_root(trimmed);
        }
    }
    Some(Arc::new(runner))
}

pub(super) fn sync_boot_fleet_to_control_plane(
    task_actors: &TaskActorControlPlane,
    capsule: &FleetAuditCapsuleProjection,
) -> Result<(), String> {
    let parent_id = TaskActorId::new("fleet-host-parent").map_err(|e| format!("{e}"))?;
    let sib_id = TaskActorId::new("fleet-host-sib").map_err(|e| format!("{e}"))?;
    let kv_digest = KvPrefixDigest::new("sha256:scheme-host-kv").map_err(|e| format!("{e}"))?;
    let snap = task_actors.snapshot();
    if !snap.actors.contains_key(&parent_id) {
        task_actors
            .register_actor(RegisterTaskActorRequest {
                task_id: parent_id.clone(),
                title: "Turso Fleet Parent".to_owned(),
                scope_mode: TaskActorScopeMode::Project,
            })
            .map_err(|e| format!("register fleet parent actor: {e}"))?;
    }
    if capsule.active_actor_count >= 2 && snap.actors.len() < capsule.active_actor_count {
        if !snap.actors.contains_key(&sib_id) {
            task_actors
                .register_actor(RegisterTaskActorRequest {
                    task_id: sib_id.clone(),
                    title: "Turso Fleet Sibling".to_owned(),
                    scope_mode: TaskActorScopeMode::Project,
                })
                .map_err(|e| format!("register reopened fleet sibling actor: {e}"))?;
        }
        let _ = task_actors.close_read_only_peek(&sib_id);
    } else if !snap.actors.contains_key(&sib_id) {
        let _ = task_actors.open_read_only_peek(sib_id);
    }
    let has_defeater = capsule.total_active_defeaters > 0;
    task_actors
        .bind_governed_context(GovernedContextCapsule {
            task_id: parent_id,
            context_cut: 1,
            kv_prefix_digest: kv_digest,
            disclosure_depth: DisclosureDepth::L3,
            has_active_defeater: has_defeater,
            quarantined_memory_count: 0,
            sandbox_admitted: true,
            cedar_handoff_valid: true,
            detour_mode: if has_defeater {
                DetourMode::BlockerActive
            } else {
                DetourMode::Mainline
            },
            auto_archive_enabled: !has_defeater,
        })
        .map_err(|e| format!("bind fleet governed context: {e}"))?;
    Ok(())
}

pub(super) fn sync_ui_action_fleet_to_control_plane(
    task_actors: &TaskActorControlPlane,
    action_sym: &str,
    arg: Option<&str>,
    step: &SchemeFleetDispatchStep,
    capsule: &FleetAuditCapsuleProjection,
) -> Result<(), String> {
    // Mirror Scheme's authoritative `visible_tab_ids` (`["index", active..., peeks...]`)
    // onto `TaskActorControlPlane` so `GetWorkbenchTabs` / `WatchWorkbenchTabs` reflect
    // live reopened, sandbox-spawned, and detour-spawned sibling actors.
    let active_tab_ids = step
        .visible_tab_ids
        .iter()
        .skip(1)
        .take(capsule.active_actor_count);
    let snap = task_actors.snapshot();
    for raw_id in active_tab_ids {
        if let Ok(actor_id) = TaskActorId::new(raw_id) {
            if !snap.actors.contains_key(&actor_id) {
                task_actors
                    .register_actor(RegisterTaskActorRequest {
                        task_id: actor_id.clone(),
                        title: format!("Scheme Actor {raw_id}"),
                        scope_mode: TaskActorScopeMode::Project,
                    })
                    .map_err(|e| format!("register scheme actor {raw_id}: {e}"))?;
            }
            let _ = task_actors.close_read_only_peek(&actor_id);
        }
    }
    if action_sym == "task-reopen" {
        let sib_raw = arg.unwrap_or("fleet-host-sib");
        let sib_id = TaskActorId::new(sib_raw).map_err(|e| format!("{e}"))?;
        let snap_after = task_actors.snapshot();
        if !snap_after.actors.contains_key(&sib_id) {
            task_actors
                .register_actor(RegisterTaskActorRequest {
                    task_id: sib_id.clone(),
                    title: "Turso Fleet Sibling".to_owned(),
                    scope_mode: TaskActorScopeMode::Project,
                })
                .map_err(|e| format!("register reopened actor {sib_raw}: {e}"))?;
        }
        let _ = task_actors.close_read_only_peek(&sib_id);
    }
    let snap_peeks = task_actors.snapshot();
    for peek_raw in step
        .visible_tab_ids
        .iter()
        .skip(1 + capsule.active_actor_count)
    {
        if let Ok(peek_id) = TaskActorId::new(peek_raw)
            && !snap_peeks.actors.contains_key(&peek_id)
        {
            let _ = task_actors.open_read_only_peek(peek_id);
        }
    }
    let parent_id = TaskActorId::new("fleet-host-parent").map_err(|e| format!("{e}"))?;
    let kv_digest = KvPrefixDigest::new("sha256:scheme-host-kv").map_err(|e| format!("{e}"))?;
    let has_defeater = capsule.total_active_defeaters > 0;
    let requested_depth = parse_disclosure_depth(&step.disclosure_level);
    let effective_depth = if has_defeater {
        DisclosureDepth::L3
    } else {
        requested_depth
    };
    let scheme_detour = step
        .detour_modes
        .first()
        .map(|s| parse_detour_mode_or_mainline(s))
        .unwrap_or(DetourMode::Mainline);
    let effective_detour = if has_defeater {
        DetourMode::BlockerActive
    } else {
        scheme_detour
    };
    task_actors
        .bind_governed_context(GovernedContextCapsule {
            task_id: parent_id,
            context_cut: 1,
            kv_prefix_digest: kv_digest,
            disclosure_depth: effective_depth,
            has_active_defeater: has_defeater,
            quarantined_memory_count: 0,
            sandbox_admitted: true,
            cedar_handoff_valid: true,
            detour_mode: effective_detour,
            auto_archive_enabled: !has_defeater && effective_detour != DetourMode::BlockerActive,
        })
        .map_err(|e| format!("rebind ui action governed context: {e}"))?;
    Ok(())
}

pub(super) fn sync_post_gate_fleet_to_control_plane(
    task_actors: &TaskActorControlPlane,
    gate_id: &str,
    capsule: &FleetAuditCapsuleProjection,
) -> Result<(), String> {
    let parent_id = TaskActorId::new("fleet-host-parent").map_err(|e| format!("{e}"))?;
    let kv_digest = KvPrefixDigest::new("sha256:scheme-host-kv").map_err(|e| format!("{e}"))?;
    let current_epoch = task_actors
        .snapshot()
        .actors
        .get(&parent_id)
        .map(|rec| rec.cursor.fencing_epoch)
        .unwrap_or_else(|| FencingEpoch::new(1).expect("epoch 1"));
    let req_id = DispatchRequestId::new(format!(
        "req:scheme-gate:{gate_id}:e{}",
        current_epoch.value()
    ))
    .map_err(|e| format!("{e}"))?;
    task_actors
        .admit_dispatch(MarlinDispatchEnvelope {
            request_id: req_id.clone(),
            task_id: parent_id.clone(),
            operation: GraphDispatchOperation::ExecuteFrontier,
            fencing_epoch: current_epoch,
            scope_mode: TaskActorScopeMode::Project,
            join_node_id: None,
            substrate_target: GraphSubstrateTarget::SqliteTurso,
        })
        .map_err(|e| format!("admit post-gate dispatch: {e}"))?;
    task_actors
        .reconcile_receipt(&MarlinExecutionReceipt {
            request_id: req_id,
            task_id: parent_id.clone(),
            fencing_epoch: current_epoch,
            status: ExecutionReceiptStatus::Ok,
        })
        .map_err(|e| format!("reconcile post-gate receipt: {e}"))?;
    let has_defeater = capsule.total_active_defeaters > 0;
    task_actors
        .bind_governed_context(GovernedContextCapsule {
            task_id: parent_id,
            context_cut: 1,
            kv_prefix_digest: kv_digest,
            disclosure_depth: DisclosureDepth::L3,
            has_active_defeater: has_defeater,
            quarantined_memory_count: 0,
            sandbox_admitted: true,
            cedar_handoff_valid: true,
            detour_mode: if has_defeater {
                DetourMode::BlockerActive
            } else {
                DetourMode::Mainline
            },
            auto_archive_enabled: !has_defeater,
        })
        .map_err(|e| format!("rebind post-gate governed context: {e}"))?;
    Ok(())
}

pub(super) fn is_loopback_bind_addr(bind_addr: &str) -> bool {
    let trimmed = bind_addr.trim();
    if let Ok(sock) = trimmed.parse::<std::net::SocketAddr>() {
        return sock.ip().is_loopback();
    }
    let host = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        trimmed.split(':').next().unwrap_or("")
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

#[doc(hidden)]
pub fn resolve_bridge_auth_header(
    bind_addr: &str,
    token_env: Result<String, env::VarError>,
) -> Result<Option<Arc<str>>, String> {
    match token_env {
        Ok(raw) => {
            let token = raw.trim();
            if token.is_empty() {
                if is_loopback_bind_addr(bind_addr) {
                    Ok(None)
                } else {
                    Err(format!(
                        "refusing to bind non-loopback address {bind_addr:?} with empty MARLIN_BRIDGE_TOKEN"
                    ))
                }
            } else {
                Ok(Some(Arc::from(format!("Bearer {token}"))))
            }
        }
        Err(env::VarError::NotPresent) => {
            if is_loopback_bind_addr(bind_addr) {
                Ok(None)
            } else {
                Err(format!(
                    "refusing to bind non-loopback address {bind_addr:?} without MARLIN_BRIDGE_TOKEN"
                ))
            }
        }
        Err(env::VarError::NotUnicode(_)) => {
            Err("MARLIN_BRIDGE_TOKEN contains invalid UTF-8".to_owned())
        }
    }
}
