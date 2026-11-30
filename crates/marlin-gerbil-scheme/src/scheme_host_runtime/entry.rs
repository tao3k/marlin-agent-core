// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Process entry orchestration wiring the Scheme VM thread with the Tokio gRPC host.

use std::{
    env,
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, mpsc},
    time::Duration,
};

use gerbil_scheme::GerbilRuntime;
#[cfg(not(feature = "external-program"))]
use gerbil_scheme::{IdentifierKind, PackageResolutionProgress, RootedSchemeObject};

use crate::{
    FleetAuditCapsuleProjection, GovernancePolicyVectorProjection, GraphEngineLinkedBridge,
    GraphEngineLinkedExports, SchemeAtomicReceipt, SchemeFleetDispatchStep,
    SchemeFleetLinkedExports, decode_governance_policy_vector, encode_governance_policy_request,
    governance_host::{GovernanceHostController, SharedProjectionRecords},
    graph_engine_oracle_channel,
};
#[cfg(not(feature = "external-program"))]
use crate::{
    GraphEngineRootedOracle, MARLIN_GOVERNANCE_PROJECT_SYMBOL, gerbil_package_root,
};

use super::effects::{parse_sandbox_runner_from_env, resolve_bridge_auth_header};
use super::fleet_vm::{
    EffectBatchRequest, FleetSchemeProcs, FleetVmCommand, HostFleetBootstrap,
    HostFleetDriver, LinkedFleetBootstrapExports, LinkedSchemeHostExports,
    assert_non_authorizing_capsule, bootstrap_scheme_fleet, execute_effects_on_tokio,
    parse_openai_http_client_from_env,
};
use super::server_thread::{HostServerThreadConfig, spawn_tokio_host_server_thread};

pub fn run_dynamic_scheme_host() -> Result<(), Box<dyn std::error::Error>> {
    let fleet_checkpoint_key = env::var("MARLIN_SCHEME_FLEET_CHECKPOINT_KEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let scheme_dir = env::var("MARLIN_SCHEME_DIR")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(gerbil_package_root);

    // 1. Initialize live Gambit/Gerbil Scheme VM strictly on the main OS thread.
    let runtime = GerbilRuntime::initialize()?;
    let _ = runtime.set_package_resolution_progress(PackageResolutionProgress::Quiet);
    let scheme_dir_str = scheme_dir
        .to_str()
        .ok_or("MARLIN_SCHEME_DIR is not valid UTF-8")?;
    let module_sym = runtime.intern_identifier(
        IdentifierKind::Symbol,
        ":marlin-agent-core/graph-engine/funcs",
    )?;
    let resolve_in = |mod_sym: &RootedSchemeObject<'_>, proc_name: &str| {
        let name_sym = runtime.intern_identifier(IdentifierKind::Symbol, proc_name)?;
        runtime.resolve_package_export(scheme_dir_str, mod_sym, &name_sym)
    };
    let live_oracle = GraphEngineRootedOracle::new(
        &runtime,
        resolve_in(&module_sym, "marlin-graph-engine-project-dispatch-vector")?,
        resolve_in(&module_sym, "marlin-graph-engine-reconcile-receipt-vector")?,
        resolve_in(
            &module_sym,
            "marlin-graph-engine-project-workbench-tabs-vector",
        )?,
        resolve_in(
            &module_sym,
            "marlin-graph-engine-project-governed-context-vector",
        )?,
    );

    let fleet_bootstrap = if fleet_checkpoint_key.is_some() {
        let ctrl_mod_sym = runtime.intern_identifier(
            IdentifierKind::Symbol,
            ":marlin-agent-core/graph-engine/fleet-controller",
        )?;
        Some(HostFleetBootstrap::Dynamic(FleetSchemeProcs {
            make_demo_fleet_proc: resolve_in(
                &module_sym,
                "marlin-graph-engine-make-demo-fleet-vector",
            )?,
            restore_fleet_proc: resolve_in(
                &module_sym,
                "marlin-graph-engine-fleet-restore-vector",
            )?,
            open_proc: resolve_in(
                &ctrl_mod_sym,
                "marlin-fleet-workbench-controller-open-vector",
            )?,
            dispatch_proc: resolve_in(
                &ctrl_mod_sym,
                "marlin-fleet-workbench-controller-dispatch-vector",
            )?,
            audit_proc: resolve_in(
                &ctrl_mod_sym,
                "marlin-fleet-workbench-controller-audit-capsule-vector",
            )?,
        }))
    } else {
        None
    };

    run_scheme_host_core(
        &runtime,
        live_oracle,
        fleet_bootstrap,
        fleet_checkpoint_key,
        Some(scheme_dir_str.to_owned()),
        None,
    )
}

/// Runs the Linked-AOT `marlin-scheme-host-aot` daemon against statically linked C-ABI exports
/// (zero runtime `.o1` `dlopen` and zero external `scheme/.gerbil` tree required).
///
/// # Safety
/// All function pointers in `exports` must belong to `runtime`'s initialized linked program.
pub unsafe fn run_linked_scheme_host(
    runtime: GerbilRuntime,
    exports: LinkedSchemeHostExports,
) -> Result<(), Box<dyn std::error::Error>> {
    let fleet_checkpoint_key = env::var("MARLIN_SCHEME_FLEET_CHECKPOINT_KEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let live_oracle = unsafe {
        GraphEngineLinkedBridge::new(
            &runtime,
            GraphEngineLinkedExports {
                dispatch_vector: exports.dispatch_vector,
                reconcile_receipt_vector: exports.reconcile_receipt_vector,
                workbench_tabs_vector: exports.workbench_tabs_vector,
                governed_context_vector: exports.governed_context_vector,
            },
        )
    };
    let fleet_bootstrap = fleet_checkpoint_key.as_ref().map(|_| {
        HostFleetBootstrap::Linked(
            LinkedFleetBootstrapExports {
                make_demo_fleet_vector: exports.make_demo_fleet_vector,
                fleet_restore_vector: exports.fleet_restore_vector,
                fleet: SchemeFleetLinkedExports {
                    open_vector: exports.fleet_open_vector,
                    dispatch_vector: exports.fleet_dispatch_vector,
                    audit_capsule_vector: exports.fleet_audit_capsule_vector,
                },
            },
            std::marker::PhantomData,
        )
    });
    run_scheme_host_core(
        &runtime,
        live_oracle,
        fleet_bootstrap,
        fleet_checkpoint_key,
        None,
        Some(exports.governance_project_vector),
    )
}

fn run_scheme_host_core<'vm, O: marlin_agent_graph::GraphEngineOracle>(
    runtime: &'vm GerbilRuntime,
    live_oracle: O,
    mut fleet_procs: Option<HostFleetBootstrap<'vm>>,
    fleet_checkpoint_key: Option<String>,
    dynamic_scheme_dir: Option<String>,
    governance_linked_export: Option<unsafe extern "C" fn(i64) -> i64>,
) -> Result<(), Box<dyn std::error::Error>> {
    let _ = &dynamic_scheme_dir;
    #[cfg(not(feature = "external-program"))]
    let projected_ui_surface = dynamic_scheme_dir
        .as_deref()
        .and_then(|dir| match crate::scheme_ui_keymap::project_scheme_ui_surface(runtime, dir) {
            Ok(surface) => Some(surface),
            Err(err) => {
                eprintln!("warning: Scheme UI keymap/transient FFI projection skipped: {err}");
                None
            }
        });
    #[cfg(feature = "external-program")]
    let projected_ui_surface: Option<crate::scheme_ui_keymap::ProjectedSchemeUiSurface> = None;
    let bind_addr = env::var("MARLIN_BRIDGE_ADDR").unwrap_or_else(|_| "127.0.0.1:0".to_owned());
    let expected_header = resolve_bridge_auth_header(&bind_addr, env::var("MARLIN_BRIDGE_TOKEN"))?;
    let turso_path = env::var("MARLIN_BRIDGE_TURSO_PATH")
        .ok()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty());
    let seed_gate_id = env::var("MARLIN_BRIDGE_GATE_ID")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let governance_boot_mode = env::var("MARLIN_SCHEME_GOVERNANCE_MODE")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "off");
    let governance_checkpoint_key_env = env::var("MARLIN_SCHEME_GOVERNANCE_CHECKPOINT_KEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let breaker_budget = env::var("MARLIN_SCHEME_BREAKER_BUDGET")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(64);
    let loopback_llm_response: Option<Arc<str>> = env::var("MARLIN_SCHEME_LLM_LOOPBACK_RESPONSE")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(Arc::from);
    let http_llm_client = parse_openai_http_client_from_env()?;
    let sandbox_runner = parse_sandbox_runner_from_env();

    let (oracle_handle, oracle_server) = graph_engine_oracle_channel(64);
    let oracle_arc: Arc<dyn marlin_agent_graph::GraphEngineOracle + Send + Sync> =
        Arc::new(oracle_handle);
    let (fleet_tx, fleet_rx) = mpsc::sync_channel::<FleetVmCommand>(32);
    let (effect_tx, effect_rx) = tokio::sync::mpsc::channel::<EffectBatchRequest>(64);
    let fleet_checkpoint_key_srv = fleet_checkpoint_key.clone();
    let projection_records = Arc::new(SharedProjectionRecords::new());
    let governance_host = Arc::new(GovernanceHostController::new(
        breaker_budget,
        Arc::clone(&projection_records),
    ));

    // 2. Spawn multi-threaded Tokio HTTP/2 AppServer + MyGoBridgeHost on a background OS thread.
    let server_thread = spawn_tokio_host_server_thread(HostServerThreadConfig {
        bind_addr,
        expected_header,
        turso_path,
        seed_gate_id,
        governance_boot_mode,
        governance_checkpoint_key_env,
        loopback_llm_response,
        http_llm_client,
        sandbox_runner,
        oracle_arc,
        fleet_tx,
        effect_rx,
        fleet_checkpoint_key_srv,
        projection_records,
        governance_host,
        projected_ui_surface,
    });

    // 3. Multiplex live Scheme Oracle + Fleet Controller + Governance Authority commands on the Gambit VM-owner thread.
    let mut active_fleet_driver: Option<HostFleetDriver<'_>> = None;
    let mut active_checkpoint_key = fleet_checkpoint_key;
    #[cfg(not(feature = "external-program"))]
    let mut cached_governance_proc: Option<RootedSchemeObject<'_>> = None;
    loop {
        while let Ok(cmd) = fleet_rx.try_recv() {
            match cmd {
                FleetVmCommand::EvaluateGovernance { req, reply } => {
                    let outcome = if let Some(linked_export) = governance_linked_export {
                        (|| -> Result<GovernancePolicyVectorProjection, String> {
                            // SAFETY: `linked_export` belongs to `runtime`'s initialized linked program.
                            let proc = unsafe { runtime.bind_object_export(linked_export) }
                                .map_err(|e| {
                                    format!("bind linked governance_project_vector: {e}")
                                })?;
                            let in_vec = encode_governance_policy_request(runtime, &req)
                                .map_err(|e| format!("encode governance request: {e}"))?;
                            let out_vec = proc
                                .call(&in_vec)
                                .into_result()
                                .map_err(|e| format!("call linked governance proc: {e}"))?;
                            decode_governance_policy_vector(out_vec)
                                .map_err(|e| format!("decode governance vector: {e}"))
                        })()
                    } else {
                        #[cfg(not(feature = "external-program"))]
                        {
                            (|| -> Result<GovernancePolicyVectorProjection, String> {
                                if cached_governance_proc.is_none() {
                                    let dir = dynamic_scheme_dir.as_deref().ok_or_else(|| {
                                        "dynamic scheme dir unavailable".to_owned()
                                    })?;
                                    let mod_sym = runtime
                                        .intern_identifier(
                                            IdentifierKind::Symbol,
                                            ":marlin-agent-core/policy/governance",
                                        )
                                        .map_err(|e| format!("intern governance module: {e}"))?;
                                    let proc_sym = runtime
                                        .intern_identifier(
                                            IdentifierKind::Symbol,
                                            MARLIN_GOVERNANCE_PROJECT_SYMBOL,
                                        )
                                        .map_err(|e| format!("intern governance export: {e}"))?;
                                    let resolved = runtime
                                        .resolve_package_export(dir, &mod_sym, &proc_sym)
                                        .map_err(|e| format!("resolve governance export: {e}"))?;
                                    cached_governance_proc = Some(resolved);
                                }
                                let proc = cached_governance_proc
                                    .as_ref()
                                    .ok_or_else(|| "governance proc missing".to_owned())?;
                                let in_vec = encode_governance_policy_request(runtime, &req)
                                    .map_err(|e| format!("encode governance request: {e}"))?;
                                let out_vec = runtime
                                    .call_rooted(proc, &in_vec)
                                    .map_err(|e| format!("call governance proc: {e}"))?;
                                decode_governance_policy_vector(out_vec)
                                    .map_err(|e| format!("decode governance vector: {e}"))
                            })()
                        }
                        #[cfg(feature = "external-program")]
                        {
                            let _ = req;
                            Err("governance linked export missing in external-program mode"
                                .to_owned())
                        }
                    };
                    let _ = reply.send(outcome);
                }
                FleetVmCommand::Bootstrap {
                    checkpoint_key,
                    reply,
                } => {
                    let outcome = match fleet_procs.take() {
                        Some(procs) => {
                            bootstrap_scheme_fleet(runtime, procs, &effect_tx, &checkpoint_key).map(
                                |(driver, report)| {
                                    active_fleet_driver = Some(driver);
                                    active_checkpoint_key = Some(checkpoint_key);
                                    report
                                },
                            )
                        }
                        None => Err("fleet procs unavailable for bootstrap".to_owned()),
                    };
                    let _ = reply.send(outcome);
                }
                FleetVmCommand::HumanGateApproved {
                    gate_id,
                    note,
                    reply,
                } => {
                    let outcome = match (
                        active_fleet_driver.as_mut(),
                        active_checkpoint_key.as_deref(),
                    ) {
                        (Some(driver), Some(cp_key)) => {
                            (|| -> Result<FleetAuditCapsuleProjection, String> {
                                let _step = driver
                                    .dispatch(
                                        "task-human-approve",
                                        None,
                                        note.as_deref(),
                                        &[],
                                        true,
                                    )
                                    .map_err(|err| format!("dispatch task-human-approve: {err}"))?;
                                let cp_eff = driver
                                    .checkpoint(cp_key)
                                    .map_err(|err| format!("plan post-gate checkpoint: {err}"))?;
                                let stored = execute_effects_on_tokio(&effect_tx, vec![cp_eff])
                                    .map_err(|err| format!("store post-gate checkpoint: {err}"))?;
                                match stored.into_iter().next() {
                                    Some(SchemeAtomicReceipt::CasStored(_)) => {}
                                    other => {
                                        return Err(format!(
                                            "post-gate checkpoint store failed: {other:?}"
                                        ));
                                    }
                                }
                                let capsule = driver
                                    .audit_capsule()
                                    .map_err(|err| format!("audit post-gate fleet: {err}"))?;
                                assert_non_authorizing_capsule(&capsule)?;
                                println!(
                                    "FLEET_GATE_APPLIED gate={gate_id} active={} archived={} defeaters={} inbox={}",
                                    capsule.active_actor_count,
                                    capsule.archived_actor_count,
                                    capsule.total_active_defeaters,
                                    capsule.total_human_inbox_items
                                );
                                let _ = io::stdout().flush();
                                Ok(capsule)
                            })()
                        }
                        _ => Err("fleet driver not initialized for human gate".to_owned()),
                    };
                    let _ = reply.send(outcome);
                }
                FleetVmCommand::HumanGateRejected { gate_id, reply } => {
                    let outcome = match active_fleet_driver.as_mut() {
                        Some(driver) => (|| -> Result<FleetAuditCapsuleProjection, String> {
                            // Rejection never resolves defeaters or authorizes effects.
                            let capsule = driver
                                .audit_capsule()
                                .map_err(|err| format!("audit rejected-gate fleet: {err}"))?;
                            assert_non_authorizing_capsule(&capsule)?;
                            println!(
                                "FLEET_GATE_REJECTED gate={gate_id} active={} archived={} defeaters={} inbox={}",
                                capsule.active_actor_count,
                                capsule.archived_actor_count,
                                capsule.total_active_defeaters,
                                capsule.total_human_inbox_items
                            );
                            let _ = io::stdout().flush();
                            Ok(capsule)
                        })(),
                        None => Err("fleet driver not initialized for rejected gate".to_owned()),
                    };
                    let _ = reply.send(outcome);
                }
                FleetVmCommand::UiAction {
                    action_sym,
                    arg,
                    reply,
                } => {
                    let outcome = match (
                        active_fleet_driver.as_mut(),
                        active_checkpoint_key.as_deref(),
                    ) {
                        (Some(driver), Some(cp_key)) => (|| -> Result<(SchemeFleetDispatchStep, FleetAuditCapsuleProjection), String> {
                            let mut step = driver
                                .dispatch(&action_sym, None, arg.as_deref(), &[], true)
                                .map_err(|err| format!("dispatch ui action `{action_sym}`: {err}"))?;
                            if !step.effects.is_empty() {
                                let initial_rcpts =
                                    execute_effects_on_tokio(&effect_tx, step.effects)
                                        .map_err(|err| format!("execute ui action effects: {err}"))?;
                                let summary = driver
                                    .pump_until_quiescent(&initial_rcpts, true, 8, |effs| {
                                        execute_effects_on_tokio(&effect_tx, effs)
                                    })
                                    .map_err(|err| format!("pump ui action to quiescence: {err}"))?;
                                step = summary.final_step;
                            }
                            let cp_eff = driver
                                .checkpoint(cp_key)
                                .map_err(|err| format!("plan post-ui-action checkpoint: {err}"))?;
                            let stored = execute_effects_on_tokio(&effect_tx, vec![cp_eff])
                                .map_err(|err| format!("store post-ui-action checkpoint: {err}"))?;
                            match stored.into_iter().next() {
                                Some(SchemeAtomicReceipt::CasStored(_)) => {}
                                other => {
                                    return Err(format!(
                                        "post-ui-action checkpoint store failed: {other:?}"
                                    ));
                                }
                            }
                            let capsule = driver
                                .audit_capsule()
                                .map_err(|err| format!("audit post-ui-action fleet: {err}"))?;
                            assert_non_authorizing_capsule(&capsule)?;
                            println!(
                                "FLEET_UI_ACTION action={action_sym} disclosure={} active={} archived={} defeaters={} inbox={}",
                                step.disclosure_level,
                                capsule.active_actor_count,
                                capsule.archived_actor_count,
                                capsule.total_active_defeaters,
                                capsule.total_human_inbox_items
                            );
                            let _ = io::stdout().flush();
                            Ok((step, capsule))
                        })(),
                        _ => Err("fleet driver not initialized for ui action".to_owned()),
                    };
                    let _ = reply.send(outcome);
                }
            }
        }

        match oracle_server.serve_next_timeout(&live_oracle, Duration::from_millis(5)) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    #[cfg(not(feature = "external-program"))]
    drop(cached_governance_proc);
    drop(active_fleet_driver);
    drop(live_oracle);

    let final_res = match server_thread.join() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(err),
        Err(_) => Err("marlin-scheme-host server thread panicked".to_owned()),
    };
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    // All HTTP/2 servers, Tokio tasks, and Turso WAL checkpoints have already flushed cleanly.
    // Exit directly so Gambit's C `___cleanup()` cannot block process teardown.
    match final_res {
        Ok(()) => std::process::exit(0),
        Err(err) => {
            eprintln!("marlin-scheme-host error: {err}");
            std::process::exit(1);
        }
    }
}

