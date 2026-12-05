// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Process entry orchestration wiring the Scheme VM thread with the Tokio gRPC host.

#[cfg(not(feature = "external-program"))]
use std::path::PathBuf;
use std::{
    env, fmt,
    io::{self, Write},
    sync::{Arc, mpsc},
    time::Duration,
};

use gerbil_scheme::GerbilRuntime;
#[cfg(not(feature = "external-program"))]
use gerbil_scheme::{IdentifierKind, PackageResolutionProgress, RootedSchemeObject};

use crate::{
    FleetAuditCapsuleProjection, GovernancePolicyVectorProjection, GovernancePolicyVectorRequest,
    GraphEngineLinkedBridge, GraphEngineLinkedExports, SchemeAtomicReceipt,
    SchemeFleetDispatchStep, SchemeFleetLinkedExports, decode_governance_policy_vector,
    encode_governance_policy_request,
    governance_host::{GovernanceHostController, SharedProjectionRecords},
    graph_engine_oracle_channel,
};
#[cfg(not(feature = "external-program"))]
use crate::{
    GraphEngineRootedOracle, GraphEngineRootedProcedures, MARLIN_GOVERNANCE_PROJECT_SYMBOL,
    gerbil_package_root,
};

use super::effects::{parse_sandbox_runner_from_env, resolve_bridge_auth_header};
#[cfg(not(feature = "external-program"))]
use super::fleet_vm::FleetSchemeProcs;
use super::fleet_vm::{
    EffectBatchRequest, FleetVmCommand, HostFleetBootstrap, HostFleetDriver,
    LinkedFleetBootstrapExports, LinkedSchemeHostExports, assert_non_authorizing_capsule,
    bootstrap_scheme_fleet, execute_effects_on_tokio, parse_openai_http_client_from_env,
};
use super::server_thread::{HostServerThreadConfig, spawn_tokio_host_server_thread};

/// Error returned when starting or running the Marlin Scheme Authority Host daemon.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SchemeHostError(pub String);

impl fmt::Display for SchemeHostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SchemeHostError {}

impl From<String> for SchemeHostError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

impl From<&str> for SchemeHostError {
    fn from(message: &str) -> Self {
        Self(message.to_owned())
    }
}

impl From<io::Error> for SchemeHostError {
    fn from(error: io::Error) -> Self {
        Self(error.to_string())
    }
}

impl From<gerbil_scheme::NativeError> for SchemeHostError {
    fn from(error: gerbil_scheme::NativeError) -> Self {
        Self(error.to_string())
    }
}

/// Runs the dynamic embedded-VM `marlin-scheme-host` daemon by resolving Scheme exports at boot.
#[cfg(not(feature = "external-program"))]
pub fn run_dynamic_scheme_host() -> Result<(), SchemeHostError> {
    let fleet_checkpoint_key = env::var("MARLIN_SCHEME_FLEET_CHECKPOINT_KEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let scheme_dir = env::var("MARLIN_SCHEME_DIR")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(gerbil_package_root);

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
        GraphEngineRootedProcedures {
            dispatch_proc: resolve_in(&module_sym, "marlin-graph-engine-project-dispatch-vector")?,
            reconcile_proc: resolve_in(
                &module_sym,
                "marlin-graph-engine-reconcile-receipt-vector",
            )?,
            workbench_tabs_proc: resolve_in(
                &module_sym,
                "marlin-graph-engine-project-workbench-tabs-vector",
            )?,
            governed_context_proc: resolve_in(
                &module_sym,
                "marlin-graph-engine-project-governed-context-vector",
            )?,
        },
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
) -> Result<(), SchemeHostError> {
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

struct SchemeVmLoopState<'vm> {
    runtime: &'vm GerbilRuntime,
    fleet_procs: Option<HostFleetBootstrap<'vm>>,
    active_fleet_driver: Option<HostFleetDriver<'vm>>,
    active_checkpoint_key: Option<String>,
    dynamic_scheme_dir: Option<String>,
    governance_linked_export: Option<unsafe extern "C" fn(i64) -> i64>,
    #[cfg(not(feature = "external-program"))]
    cached_governance_proc: Option<RootedSchemeObject<'vm>>,
    effect_tx: tokio::sync::mpsc::Sender<EffectBatchRequest>,
}

impl<'vm> SchemeVmLoopState<'vm> {
    fn handle_command(&mut self, cmd: FleetVmCommand) {
        match cmd {
            FleetVmCommand::EvaluateGovernance { req, reply } => {
                let outcome = self.evaluate_governance(&req);
                let _ = reply.send(outcome);
            }
            FleetVmCommand::Bootstrap {
                checkpoint_key,
                reply,
            } => {
                let outcome = self.bootstrap_fleet(checkpoint_key);
                let _ = reply.send(outcome);
            }
            FleetVmCommand::HumanGateApproved {
                gate_id,
                note,
                reply,
            } => {
                let outcome = self.handle_human_gate_approved(&gate_id, note.as_deref());
                let _ = reply.send(outcome);
            }
            FleetVmCommand::HumanGateRejected { gate_id, reply } => {
                let outcome = self.handle_human_gate_rejected(&gate_id);
                let _ = reply.send(outcome);
            }
            FleetVmCommand::UiAction {
                action_sym,
                arg,
                reply,
            } => {
                let outcome = self.handle_ui_action(&action_sym, arg.as_deref());
                let _ = reply.send(outcome);
            }
        }
    }

    fn evaluate_governance(
        &mut self,
        req: &GovernancePolicyVectorRequest,
    ) -> Result<GovernancePolicyVectorProjection, String> {
        if let Some(linked_export) = self.governance_linked_export {
            // SAFETY: `linked_export` belongs to `self.runtime`'s initialized linked program.
            let proc = unsafe { self.runtime.bind_object_export(linked_export) }
                .map_err(|e| format!("bind linked governance_project_vector: {e}"))?;
            let in_vec = encode_governance_policy_request(self.runtime, req)
                .map_err(|e| format!("encode governance request: {e}"))?;
            let out_vec = proc
                .call(&in_vec)
                .into_result()
                .map_err(|e| format!("call linked governance proc: {e}"))?;
            return decode_governance_policy_vector(out_vec)
                .map_err(|e| format!("decode governance vector: {e}"));
        }

        #[cfg(not(feature = "external-program"))]
        {
            if self.cached_governance_proc.is_none() {
                let dir = self
                    .dynamic_scheme_dir
                    .as_deref()
                    .ok_or_else(|| "dynamic scheme dir unavailable".to_owned())?;
                let mod_sym = self
                    .runtime
                    .intern_identifier(
                        IdentifierKind::Symbol,
                        ":marlin-agent-core/policy/governance",
                    )
                    .map_err(|e| format!("intern governance module: {e}"))?;
                let proc_sym = self
                    .runtime
                    .intern_identifier(IdentifierKind::Symbol, MARLIN_GOVERNANCE_PROJECT_SYMBOL)
                    .map_err(|e| format!("intern governance export: {e}"))?;
                let resolved = self
                    .runtime
                    .resolve_package_export(dir, &mod_sym, &proc_sym)
                    .map_err(|e| format!("resolve governance export: {e}"))?;
                self.cached_governance_proc = Some(resolved);
            }
            let proc = self
                .cached_governance_proc
                .as_ref()
                .ok_or_else(|| "governance proc missing".to_owned())?;
            let in_vec = encode_governance_policy_request(self.runtime, req)
                .map_err(|e| format!("encode governance request: {e}"))?;
            let out_vec = self
                .runtime
                .call_rooted(proc, &in_vec)
                .map_err(|e| format!("call governance proc: {e}"))?;
            decode_governance_policy_vector(out_vec)
                .map_err(|e| format!("decode governance vector: {e}"))
        }
        #[cfg(feature = "external-program")]
        {
            let _ = req;
            Err("governance linked export missing in external-program mode".to_owned())
        }
    }

    fn bootstrap_fleet(
        &mut self,
        checkpoint_key: String,
    ) -> Result<super::fleet_vm::FleetBootReport, String> {
        let procs = self
            .fleet_procs
            .take()
            .ok_or_else(|| "fleet procs unavailable for bootstrap".to_owned())?;
        let (driver, report) =
            bootstrap_scheme_fleet(self.runtime, procs, &self.effect_tx, &checkpoint_key)?;
        self.active_fleet_driver = Some(driver);
        self.active_checkpoint_key = Some(checkpoint_key);
        Ok(report)
    }

    fn persist_driver_checkpoint(
        effect_tx: &tokio::sync::mpsc::Sender<EffectBatchRequest>,
        driver: &mut HostFleetDriver<'vm>,
        cp_key: &str,
        stage: &str,
    ) -> Result<(), String> {
        let cp_eff = driver
            .checkpoint(cp_key)
            .map_err(|err| format!("plan {stage} checkpoint: {err}"))?;
        let stored = execute_effects_on_tokio(effect_tx, vec![cp_eff])
            .map_err(|err| format!("store {stage} checkpoint: {err}"))?;
        match stored.into_iter().next() {
            Some(SchemeAtomicReceipt::CasStored(_)) => Ok(()),
            other => Err(format!("{stage} checkpoint store failed: {other:?}")),
        }
    }

    fn handle_human_gate_approved(
        &mut self,
        gate_id: &str,
        note: Option<&str>,
    ) -> Result<FleetAuditCapsuleProjection, String> {
        let (Some(driver), Some(cp_key)) = (
            self.active_fleet_driver.as_mut(),
            self.active_checkpoint_key.as_deref(),
        ) else {
            return Err("fleet driver not initialized for human gate".to_owned());
        };
        let _step = driver
            .dispatch("task-human-approve", None, note, &[], true)
            .map_err(|err| format!("dispatch task-human-approve: {err}"))?;
        Self::persist_driver_checkpoint(&self.effect_tx, driver, cp_key, "post-gate")?;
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
    }

    fn handle_human_gate_rejected(
        &mut self,
        gate_id: &str,
    ) -> Result<FleetAuditCapsuleProjection, String> {
        let Some(driver) = self.active_fleet_driver.as_mut() else {
            return Err("fleet driver not initialized for rejected gate".to_owned());
        };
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
    }

    fn handle_ui_action(
        &mut self,
        action_sym: &str,
        arg: Option<&str>,
    ) -> Result<(SchemeFleetDispatchStep, FleetAuditCapsuleProjection), String> {
        let (Some(driver), Some(cp_key)) = (
            self.active_fleet_driver.as_mut(),
            self.active_checkpoint_key.as_deref(),
        ) else {
            return Err("fleet driver not initialized for ui action".to_owned());
        };
        let mut step = driver
            .dispatch(action_sym, None, arg, &[], true)
            .map_err(|err| format!("dispatch ui action `{action_sym}`: {err}"))?;
        if !step.effects.is_empty() {
            let initial_rcpts = execute_effects_on_tokio(&self.effect_tx, step.effects)
                .map_err(|err| format!("execute ui action effects: {err}"))?;
            let summary = driver
                .pump_until_quiescent(&initial_rcpts, true, 8, |effs| {
                    execute_effects_on_tokio(&self.effect_tx, effs)
                })
                .map_err(|err| format!("pump ui action to quiescence: {err}"))?;
            step = summary.final_step;
        }
        Self::persist_driver_checkpoint(&self.effect_tx, driver, cp_key, "post-ui-action")?;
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
    }
}

fn run_scheme_host_core<'vm, O: marlin_agent_graph::GraphEngineOracle>(
    runtime: &'vm GerbilRuntime,
    live_oracle: O,
    fleet_procs: Option<HostFleetBootstrap<'vm>>,
    fleet_checkpoint_key: Option<String>,
    dynamic_scheme_dir: Option<String>,
    governance_linked_export: Option<unsafe extern "C" fn(i64) -> i64>,
) -> Result<(), SchemeHostError> {
    let _ = &dynamic_scheme_dir;
    #[cfg(not(feature = "external-program"))]
    let projected_ui_surface = dynamic_scheme_dir.as_deref().and_then(|dir| {
        match crate::scheme_ui_keymap::project_scheme_ui_surface(runtime, dir) {
            Ok(surface) => Some(surface),
            Err(err) => {
                eprintln!("warning: Scheme UI keymap/transient FFI projection skipped: {err}");
                None
            }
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

    let mut vm_state = SchemeVmLoopState {
        runtime,
        fleet_procs,
        active_fleet_driver: None,
        active_checkpoint_key: fleet_checkpoint_key,
        dynamic_scheme_dir,
        governance_linked_export,
        #[cfg(not(feature = "external-program"))]
        cached_governance_proc: None,
        effect_tx,
    };

    loop {
        while let Ok(cmd) = fleet_rx.try_recv() {
            vm_state.handle_command(cmd);
        }
        match oracle_server.serve_next_timeout(&live_oracle, Duration::from_millis(5)) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(vm_state);
    drop(live_oracle);

    let final_res = match server_thread.join() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(err),
        Err(_) => Err("marlin-scheme-host server thread panicked".to_owned()),
    };
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    match final_res {
        Ok(()) => std::process::exit(0),
        Err(err) => {
            eprintln!("marlin-scheme-host error: {err}");
            std::process::exit(1);
        }
    }
}
