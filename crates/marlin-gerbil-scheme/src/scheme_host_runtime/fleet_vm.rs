// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Dedicated Scheme fleet VM initialization and linked C-ABI dispatch loop.

use std::{
    env,
    sync::{Arc, mpsc},
    time::Duration,
};

use crate::{
    AtomicEffectAbiError, FleetAuditCapsuleProjection, FleetAutoArchiveMode, FleetDispatchRequest,
    FleetTaskId, GovernancePolicyVectorProjection, GovernancePolicyVectorRequest,
    SchemeAtomicEffect, SchemeAtomicReceipt, SchemeCasGetEffect, SchemeFleetDispatchStep,
    SchemeFleetLinkedDriver, SchemeFleetLinkedExports, SchemeFleetQuiescentSummary,
    encode_scheme_atomic_receipt_vector,
};
#[cfg(not(feature = "external-program"))]
use crate::{FleetSessionOpenRequest, SchemeFleetSessionDriver};
#[cfg(not(feature = "external-program"))]
use gerbil_scheme::RootedSchemeObject;
use gerbil_scheme::{CollectionKind, GerbilRuntime};
use marlin_agent_app_server::{OpenAiCompatibleHttpClient, OpenAiHttpConfig};

#[cfg(unix)]
pub(super) struct ShutdownWatcher {
    sigterm: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl ShutdownWatcher {
    pub(super) fn install() -> Result<Self, String> {
        let sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .map_err(|err| format!("install SIGTERM handler: {err}"))?;
        Ok(Self { sigterm })
    }

    pub(super) async fn wait(mut self) {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        tokio::select! {
            _ = ctrl_c => {}
            _ = self.sigterm.recv() => {}
        }
    }
}

#[cfg(not(unix))]
pub(super) struct ShutdownWatcher;

#[cfg(not(unix))]
impl ShutdownWatcher {
    pub(super) fn install() -> Result<Self, String> {
        Ok(Self)
    }

    async fn wait(self) {
        let _ = tokio::signal::ctrl_c().await;
    }
}

pub(super) struct FleetBootReport {
    pub(super) mode: &'static str,
    pub(super) capsule: FleetAuditCapsuleProjection,
}

pub(super) enum FleetVmCommand {
    Bootstrap {
        checkpoint_key: String,
        reply: mpsc::SyncSender<Result<FleetBootReport, String>>,
    },
    HumanGateApproved {
        gate_id: String,
        note: Option<String>,
        reply: mpsc::SyncSender<Result<FleetAuditCapsuleProjection, String>>,
    },
    HumanGateRejected {
        gate_id: String,
        reply: mpsc::SyncSender<Result<FleetAuditCapsuleProjection, String>>,
    },
    UiAction {
        action_sym: String,
        arg: Option<String>,
        reply: mpsc::SyncSender<
            Result<(SchemeFleetDispatchStep, FleetAuditCapsuleProjection), String>,
        >,
    },
    EvaluateGovernance {
        req: Box<GovernancePolicyVectorRequest>,
        reply: mpsc::SyncSender<Result<GovernancePolicyVectorProjection, String>>,
    },
}

pub(super) struct EffectBatchRequest {
    pub(super) effects: Vec<SchemeAtomicEffect>,
    pub(super) reply: mpsc::SyncSender<Vec<SchemeAtomicReceipt>>,
}

/// All 10 statically linked C-ABI function pointers exported by `scheme/c-abi/graph-engine.ss`
/// required to run `marlin-scheme-host-aot` without dynamic `.o1` `dlopen`.
#[derive(Clone, Copy, Debug)]
pub struct LinkedSchemeHostExports {
    pub dispatch_vector: unsafe extern "C" fn(i64) -> i64,
    pub reconcile_receipt_vector: unsafe extern "C" fn(i64) -> i64,
    pub workbench_tabs_vector: unsafe extern "C" fn(i64) -> i64,
    pub governed_context_vector: unsafe extern "C" fn(i64) -> i64,
    pub make_demo_fleet_vector: unsafe extern "C" fn(i64) -> i64,
    pub fleet_restore_vector: unsafe extern "C" fn(i64) -> i64,
    pub fleet_open_vector: unsafe extern "C" fn(i64) -> i64,
    pub fleet_dispatch_vector: unsafe extern "C" fn(i64) -> i64,
    pub fleet_audit_capsule_vector: unsafe extern "C" fn(i64) -> i64,
    pub governance_project_vector: unsafe extern "C" fn(i64) -> i64,
}

#[derive(Clone, Copy)]
pub(super) struct LinkedFleetBootstrapExports {
    pub(super) make_demo_fleet_vector: unsafe extern "C" fn(i64) -> i64,
    pub(super) fleet_restore_vector: unsafe extern "C" fn(i64) -> i64,
    pub(super) fleet: SchemeFleetLinkedExports,
}

#[cfg(not(feature = "external-program"))]
pub(super) struct FleetSchemeProcs<'vm> {
    pub(super) make_demo_fleet_proc: RootedSchemeObject<'vm>,
    pub(super) restore_fleet_proc: RootedSchemeObject<'vm>,
    pub(super) open_proc: RootedSchemeObject<'vm>,
    pub(super) dispatch_proc: RootedSchemeObject<'vm>,
    pub(super) audit_proc: RootedSchemeObject<'vm>,
}

pub(super) enum HostFleetBootstrap<'vm> {
    #[cfg(not(feature = "external-program"))]
    Dynamic(FleetSchemeProcs<'vm>),
    Linked(
        LinkedFleetBootstrapExports,
        std::marker::PhantomData<&'vm ()>,
    ),
}

pub(super) enum HostFleetDriver<'vm> {
    #[cfg(not(feature = "external-program"))]
    Dynamic(SchemeFleetSessionDriver<'vm>),
    Linked(SchemeFleetLinkedDriver<'vm>),
}

impl<'vm> HostFleetDriver<'vm> {
    pub(super) fn dispatch(
        &mut self,
        action_sym: &str,
        task_id: Option<&str>,
        arg: Option<&str>,
        receipts: &[SchemeAtomicReceipt],
        auto_archive: bool,
    ) -> Result<SchemeFleetDispatchStep, AtomicEffectAbiError> {
        let task_id_owned = task_id.map(FleetTaskId::from);
        let request = FleetDispatchRequest {
            action_sym,
            task_id: task_id_owned.as_ref(),
            arg,
            receipts,
            auto_archive: if auto_archive {
                FleetAutoArchiveMode::Enabled
            } else {
                FleetAutoArchiveMode::Disabled
            },
        };
        match self {
            #[cfg(not(feature = "external-program"))]
            Self::Dynamic(d) => d.dispatch(request),
            Self::Linked(d) => d.dispatch(request),
        }
    }

    pub(super) fn checkpoint(
        &mut self,
        cas_key: &str,
    ) -> Result<SchemeAtomicEffect, AtomicEffectAbiError> {
        match self {
            #[cfg(not(feature = "external-program"))]
            Self::Dynamic(d) => d.checkpoint(cas_key),
            Self::Linked(d) => d.checkpoint(cas_key),
        }
    }

    pub(super) fn pump_until_quiescent<F>(
        &mut self,
        initial_receipts: &[SchemeAtomicReceipt],
        auto_archive: bool,
        max_rounds: usize,
        execute_batch: F,
    ) -> Result<SchemeFleetQuiescentSummary, AtomicEffectAbiError>
    where
        F: FnMut(Vec<SchemeAtomicEffect>) -> Result<Vec<SchemeAtomicReceipt>, AtomicEffectAbiError>,
    {
        let archive_mode = if auto_archive {
            FleetAutoArchiveMode::Enabled
        } else {
            FleetAutoArchiveMode::Disabled
        };
        match self {
            #[cfg(not(feature = "external-program"))]
            Self::Dynamic(d) => {
                d.pump_until_quiescent(initial_receipts, archive_mode, max_rounds, execute_batch)
            }
            Self::Linked(d) => {
                d.pump_until_quiescent(initial_receipts, archive_mode, max_rounds, execute_batch)
            }
        }
    }

    pub(super) fn audit_capsule(
        &self,
    ) -> Result<FleetAuditCapsuleProjection, AtomicEffectAbiError> {
        match self {
            #[cfg(not(feature = "external-program"))]
            Self::Dynamic(d) => d.audit_capsule(),
            Self::Linked(d) => d.audit_capsule(),
        }
    }
}

pub(super) fn execute_effects_on_tokio(
    effect_tx: &tokio::sync::mpsc::Sender<EffectBatchRequest>,
    effects: Vec<SchemeAtomicEffect>,
) -> Result<Vec<SchemeAtomicReceipt>, AtomicEffectAbiError> {
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    effect_tx
        .blocking_send(EffectBatchRequest {
            effects,
            reply: reply_tx,
        })
        .map_err(|_| AtomicEffectAbiError("tokio atomic effect worker closed".to_owned()))?;
    reply_rx
        .recv()
        .map_err(|_| AtomicEffectAbiError("tokio atomic effect worker dropped reply".to_owned()))
}

pub(super) fn assert_non_authorizing_capsule(
    capsule: &FleetAuditCapsuleProjection,
) -> Result<(), String> {
    if capsule.favored_path_collapsed || capsule.authenticates_evidence || capsule.authorizes_effect
    {
        return Err(format!(
            "fleet audit capsule violated non-authorizing invariants: {capsule:?}"
        ));
    }
    Ok(())
}

pub(super) fn bootstrap_scheme_fleet<'vm>(
    runtime: &'vm GerbilRuntime,
    bootstrap: HostFleetBootstrap<'vm>,
    effect_tx: &tokio::sync::mpsc::Sender<EffectBatchRequest>,
    checkpoint_key: &str,
) -> Result<(HostFleetDriver<'vm>, FleetBootReport), String> {
    let probe = execute_effects_on_tokio(
        effect_tx,
        vec![SchemeAtomicEffect::CasGet(SchemeCasGetEffect {
            effect_id: "scheme-host-boot-probe".to_owned(),
            key: checkpoint_key.to_owned(),
        })],
    )
    .map_err(|err| format!("boot cas probe: {err}"))?;

    match probe.into_iter().next() {
        Some(SchemeAtomicReceipt::CasHit { bytes, .. }) => {
            let rcpt_vec = encode_scheme_atomic_receipt_vector(
                runtime,
                &SchemeAtomicReceipt::CasHit {
                    effect_id: "scheme-host-restore".to_owned(),
                    bytes,
                },
            )
            .map_err(|err| format!("encode restore receipt: {err}"))?;
            let driver = match bootstrap {
                #[cfg(not(feature = "external-program"))]
                HostFleetBootstrap::Dynamic(procs) => {
                    let restored_fleet = runtime
                        .call_rooted(&procs.restore_fleet_proc, &rcpt_vec)
                        .map_err(|err| format!("restore scheme fleet from cas: {err}"))?;
                    HostFleetDriver::Dynamic(
                        SchemeFleetSessionDriver::open(
                            runtime,
                            FleetSessionOpenRequest {
                                open_proc: &procs.open_proc,
                                dispatch_proc: procs.dispatch_proc,
                                audit_proc: procs.audit_proc,
                                fleet: restored_fleet,
                                disclosure_level: "L3",
                            },
                        )
                        .map_err(|err| format!("open restored fleet driver: {err}"))?,
                    )
                }
                HostFleetBootstrap::Linked(exports, _) => {
                    // SAFETY: exports belong to `runtime`'s initialized linked program.
                    let restore_proc =
                        unsafe { runtime.bind_object_export(exports.fleet_restore_vector) }
                            .map_err(|err| format!("bind linked fleet_restore_vector: {err}"))?;
                    let restored_fleet = restore_proc
                        .call(&rcpt_vec)
                        .into_result()
                        .map_err(|err| format!("linked restore scheme fleet from cas: {err}"))?;
                    HostFleetDriver::Linked(
                        unsafe {
                            SchemeFleetLinkedDriver::open(
                                runtime,
                                exports.fleet,
                                restored_fleet,
                                "L3",
                            )
                        }
                        .map_err(|err| format!("open linked restored fleet driver: {err}"))?,
                    )
                }
            };
            let capsule = driver
                .audit_capsule()
                .map_err(|err| format!("audit restored fleet: {err}"))?;
            assert_non_authorizing_capsule(&capsule)?;
            Ok((
                driver,
                FleetBootReport {
                    mode: "restored",
                    capsule,
                },
            ))
        }
        Some(SchemeAtomicReceipt::CasMiss(_)) => {
            let p_str = runtime
                .string_from_utf8("fleet-host-parent")
                .map_err(|err| format!("alloc parent id: {err}"))?
                .into_object();
            let s_str = runtime
                .string_from_utf8("fleet-host-sib")
                .map_err(|err| format!("alloc sibling id: {err}"))?
                .into_object();
            let kv_str = runtime
                .string_from_utf8("sha256:scheme-host-kv")
                .map_err(|err| format!("alloc kv digest: {err}"))?
                .into_object();
            let demo_in = runtime
                .collection_from_objects(CollectionKind::Vector, &[&p_str, &s_str, &kv_str])
                .map_err(|err| format!("build demo fleet input: {err}"))?
                .into_object();
            let mut driver = match bootstrap {
                #[cfg(not(feature = "external-program"))]
                HostFleetBootstrap::Dynamic(procs) => {
                    let fleet = runtime
                        .call_rooted(&procs.make_demo_fleet_proc, &demo_in)
                        .map_err(|err| format!("construct scheme demo fleet: {err}"))?;
                    HostFleetDriver::Dynamic(
                        SchemeFleetSessionDriver::open(
                            runtime,
                            FleetSessionOpenRequest {
                                open_proc: &procs.open_proc,
                                dispatch_proc: procs.dispatch_proc,
                                audit_proc: procs.audit_proc,
                                fleet,
                                disclosure_level: "L1",
                            },
                        )
                        .map_err(|err| format!("open cold fleet driver: {err}"))?,
                    )
                }
                HostFleetBootstrap::Linked(exports, _) => {
                    // SAFETY: exports belong to `runtime`'s initialized linked program.
                    let demo_proc =
                        unsafe { runtime.bind_object_export(exports.make_demo_fleet_vector) }
                            .map_err(|err| format!("bind linked make_demo_fleet_vector: {err}"))?;
                    let fleet = demo_proc
                        .call(&demo_in)
                        .into_result()
                        .map_err(|err| format!("linked construct scheme demo fleet: {err}"))?;
                    HostFleetDriver::Linked(
                        unsafe {
                            SchemeFleetLinkedDriver::open(runtime, exports.fleet, fleet, "L1")
                        }
                        .map_err(|err| format!("open linked cold fleet driver: {err}"))?,
                    )
                }
            };
            let _summary = driver
                .pump_until_quiescent(&[], true, 8, |effects| {
                    execute_effects_on_tokio(effect_tx, effects)
                })
                .map_err(|err| format!("pump scheme fleet to quiescence: {err}"))?;
            let cp_eff = driver
                .checkpoint(checkpoint_key)
                .map_err(|err| format!("plan cold fleet checkpoint: {err}"))?;
            let stored = execute_effects_on_tokio(effect_tx, vec![cp_eff])
                .map_err(|err| format!("store cold fleet checkpoint: {err}"))?;
            match stored.into_iter().next() {
                Some(SchemeAtomicReceipt::CasStored(_)) => {}
                other => {
                    return Err(format!(
                        "cold fleet checkpoint store failed with unexpected receipt: {other:?}"
                    ));
                }
            }
            let capsule = driver
                .audit_capsule()
                .map_err(|err| format!("audit cold fleet: {err}"))?;
            assert_non_authorizing_capsule(&capsule)?;
            Ok((
                driver,
                FleetBootReport {
                    mode: "cold",
                    capsule,
                },
            ))
        }
        other => Err(format!("unexpected boot cas probe receipt: {other:?}")),
    }
}

pub(super) fn parse_openai_http_client_from_env()
-> Result<Option<Arc<OpenAiCompatibleHttpClient>>, String> {
    let Ok(raw_url) = env::var("MARLIN_SCHEME_LLM_BASE_URL") else {
        return Ok(None);
    };
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let model_override = env::var("MARLIN_SCHEME_LLM_MODEL")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let api_key = env::var("MARLIN_SCHEME_LLM_API_KEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let timeout_ms = env::var("MARLIN_SCHEME_LLM_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .unwrap_or(15_000);
    let client = OpenAiCompatibleHttpClient::new(OpenAiHttpConfig {
        base_url: trimmed.to_owned(),
        model_override,
        api_key,
        timeout: Duration::from_millis(timeout_ms),
    })?;
    Ok(Some(Arc::new(client)))
}
