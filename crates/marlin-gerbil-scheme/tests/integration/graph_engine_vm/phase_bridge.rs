// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::collections::BTreeMap;
use std::sync::Arc;

use gerbil_scheme::{CollectionKind, GerbilRuntime};
use marlin_agent_app_server::{
    ui_grpc::MyGoBridgeHost,
    wire::marlin::{
        primitives::v1::{DenialCode, TargetKind},
        gate::v1::{
            GateKind, GraphHumanDecision, PendingGate, SubmitGraphHumanDecisionRequest,
            approval_gate_service_client::ApprovalGateServiceClient,
        },
        ui::v1::{OpenWorkbenchRequest, ui_workbench_service_client::UiWorkbenchServiceClient},
    },
};
use marlin_agent_runtime::{
    AtomicEffect, AtomicEffectExecutor, AtomicEffectReceipt, CasGetEffectPayload,
    CasPutEffectPayload, LlmCompleteEffectPayload, SandboxRunEffectPayload,
};
use marlin_gerbil_scheme::{SchemeAtomicEffect, SchemeAtomicReceipt, SchemeFleetSessionDriver};

use super::helpers::{
    decode_effect, encode_receipt, flag, make_prod_turso_executor, read_sym, sym, txt, vec_obj,
};
use super::phase_core::CorePhaseContext;
use super::phase_fleet::FleetPhaseState;

pub(super) fn run_phase_7<'vm>(
    runtime: &'vm GerbilRuntime,
    core: &CorePhaseContext<'vm>,
    fleet: FleetPhaseState<'vm>,
) -> tempfile::TempDir {
    let rt_tokio = &core.rt_tokio;
    let FleetPhaseState {
        tmp_dir,
        turso_sub4,
        scheme_ctrl_open,
        scheme_ctrl_dispatch,
        scheme_ctrl_audit,
        scheme_fleet_restore,
        ctrl_b4,
    } = fleet;
    // Phase 7 (Round S15): Full Closed Loop — Embedded Gerbil Scheme Fleet
    // Controller <-> C-ABI atomic_effect_abi <-> Live HTTP/2 MyGoBridgeHost
    // (UiWorkbenchService + one-shot ApprovalGateService + run_atomic_effects)
    // <-> Real Disk Turso WAL Boot #4 -> Boot #5 Cold Restart!
    // -------------------------------------------------------------------------
    let unmounted_bridge = MyGoBridgeHost::new(
        marlin_agent_runtime::plugin::ReleaseTrust::new(BTreeMap::new()),
        |_meta| Ok(()),
    );
    let unmounted_err =
        rt_tokio.block_on(
            unmounted_bridge.run_atomic_effects(vec![AtomicEffect::CasGet(CasGetEffectPayload {
                effect_id: "unmounted-check".to_owned(),
                key: "fleet:turso:boot3-after-reopen".to_owned(),
            })]),
        );
    assert!(
        unmounted_err.is_err(),
        "unmounted MyGoBridgeHost must fail closed on run_atomic_effects"
    );

    let bridge4 = MyGoBridgeHost::new(
        marlin_agent_runtime::plugin::ReleaseTrust::new(BTreeMap::new()),
        |_meta| Ok(()),
    )
    .with_atomic_executor(turso_sub4.clone() as Arc<dyn AtomicEffectExecutor>);
    bridge4.enqueue_pending_gate(PendingGate {
        gate_id: "gate-vm-s15".to_owned(),
        kind: GateKind::GraphHumanGate as i32,
        turn: None,
        call_id: None,
        tool_or_node_name: "task-turso-parent".to_owned(),
        prompt: "Approve Scheme Fleet blocker detour release?".to_owned(),
        details_heading: "Scheme Fleet Human Gate".to_owned(),
        choices: Vec::new(),
        card: None,
        created_at_unix_ms: 15,
        expires_at_unix_ms: None,
    });

    // 1. Live HTTP/2 gRPC round-trip: locked host.gate + one-shot GraphHumanGate claim + replay denial.
    let (minted_receipt_id, server_handle4) = rt_tokio.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_bridge = bridge4.clone();
        let handle = tokio::spawn(async move {
            let _ = srv_bridge.serve_standalone_on(listener).await;
        });
        let endpoint = format!("http://{addr}");

        let mut ui_client = UiWorkbenchServiceClient::connect(endpoint.clone())
            .await
            .unwrap();
        let wb = ui_client
            .open_workbench(OpenWorkbenchRequest {
                session_id: "s15-vm-live".to_owned(),
                client_target_kind: TargetKind::DesktopMacos as i32,
                preferred_profile: None,
            })
            .await
            .unwrap()
            .into_inner()
            .workbench
            .unwrap();
        assert!(wb.slots.iter().any(|s| {
            s.slot_id == "approval.gate"
                && s.fallback_renderer == "host.gate"
                && !s.allow_untrusted_plugin
        }));

        let mut gate_client = ApprovalGateServiceClient::connect(endpoint).await.unwrap();
        let first_claim = gate_client
            .submit_graph_human_decision(SubmitGraphHumanDecisionRequest {
                turn: None,
                gate_id: "gate-vm-s15".to_owned(),
                decision: GraphHumanDecision::Approve as i32,
                idempotency_key: "idem-s15-1".to_owned(),
                note: Some("verified live gRPC approval for Scheme VM".to_owned()),
            })
            .await
            .unwrap()
            .into_inner()
            .receipt
            .unwrap();
        assert!(first_claim.claimed);
        assert_eq!(first_claim.kind, GateKind::GraphHumanGate as i32);
        assert!(first_claim.denial.is_none());
        let receipt_id = first_claim.receipt.unwrap().receipt_id;
        assert!(!receipt_id.is_empty());

        let replay = gate_client
            .submit_graph_human_decision(SubmitGraphHumanDecisionRequest {
                turn: None,
                gate_id: "gate-vm-s15".to_owned(),
                decision: GraphHumanDecision::Approve as i32,
                idempotency_key: "idem-s15-2".to_owned(),
                note: None,
            })
            .await
            .unwrap()
            .into_inner()
            .receipt
            .unwrap();
        assert!(!replay.claimed);
        assert_eq!(replay.denial.unwrap().code, DenialCode::StaleOrdinal as i32);

        (receipt_id, handle)
    });
    assert!(!minted_receipt_id.is_empty());

    // 2. Drive the REAL embedded Gerbil Scheme FleetWorkbenchController:
    //    blocker detour -> gRPC-authorized human-approve -> return-to-origin -> branch proposal -> checkpoint!
    let blk_out = runtime
        .call_rooted(
            &scheme_ctrl_dispatch,
            &vec_obj(
                runtime,
                &[
                    ctrl_b4,
                    sym(runtime, "task-detour-blocker"),
                    txt(runtime, "task-turso-parent"),
                    txt(runtime, "blk-s15-gate"),
                    vec_obj(runtime, &[]),
                    flag(runtime, false),
                ],
            ),
        )
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let blk_detours = blk_out
        .element(4)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    assert_eq!(read_sym(blk_detours.element(0).unwrap()), "blocker-active");

    let appr_s15_out = runtime
        .call_rooted(
            &scheme_ctrl_dispatch,
            &vec_obj(
                runtime,
                &[
                    blk_out.element(0).unwrap(),
                    sym(runtime, "task-human-approve"),
                    txt(runtime, "task-turso-parent"),
                    txt(runtime, &minted_receipt_id),
                    vec_obj(runtime, &[]),
                    flag(runtime, false),
                ],
            ),
        )
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();

    let ret_s15_out = runtime
        .call_rooted(
            &scheme_ctrl_dispatch,
            &vec_obj(
                runtime,
                &[
                    appr_s15_out.element(0).unwrap(),
                    sym(runtime, "task-detour-exit-return"),
                    txt(runtime, "task-turso-parent"),
                    flag(runtime, false),
                    vec_obj(runtime, &[]),
                    flag(runtime, false),
                ],
            ),
        )
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let ret_detours = ret_s15_out
        .element(4)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    assert_eq!(read_sym(ret_detours.element(0).unwrap()), "mainline");

    let br_s15_out = runtime
        .call_rooted(
            &scheme_ctrl_dispatch,
            &vec_obj(
                runtime,
                &[
                    ret_s15_out.element(0).unwrap(),
                    sym(runtime, "task-propose-branch"),
                    txt(runtime, "task-turso-parent"),
                    txt(runtime, "B-s15:Verify live HTTP/2 gate receipt lineage"),
                    vec_obj(runtime, &[]),
                    flag(runtime, false),
                ],
            ),
        )
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();

    let cp4_out = runtime
        .call_rooted(
            &scheme_ctrl_dispatch,
            &vec_obj(
                runtime,
                &[
                    br_s15_out.element(0).unwrap(),
                    sym(runtime, "task-fleet-checkpoint"),
                    flag(runtime, false),
                    txt(runtime, "fleet:turso:boot4-after-grpc-gate"),
                    vec_obj(runtime, &[]),
                    flag(runtime, false),
                ],
            ),
        )
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let cp4_effs = cp4_out
        .element(2)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    assert_eq!(cp4_effs.len(), 1);

    // 3. Dispatch Scheme-emitted CasPut through the EXACT SAME live MyGoBridgeHost::run_atomic_effects!
    let put4_rcpts = rt_tokio
        .block_on(bridge4.run_atomic_effects(vec![decode_effect(cp4_effs.element(0).unwrap())]))
        .expect("live MyGoBridgeHost runs Scheme CasPut");
    assert!(matches!(
        put4_rcpts.as_slice(),
        [AtomicEffectReceipt::CasStored(_)]
    ));

    server_handle4.abort();
    drop(bridge4);
    drop(turso_sub4);

    // 4. Boot #5 Cold Restart: Reopen disk Turso WAL -> fresh MyGoBridgeHost -> CasGet -> Scheme restore!
    let turso_cfg5 = marlin_agent_storage::TursoAgentStorageConfig {
        path: tmp_dir.path().join("gerbil-vm-fleet.db"),
        optimization_profile: marlin_agent_storage::TursoOptimizationProfile::AsyncIoWithMvcc,
        batch_transaction_mode: marlin_agent_storage::TursoBatchTransactionMode::Concurrent,
    };
    let storage5 = rt_tokio
        .block_on(marlin_agent_storage::TursoAgentStorage::open_local(
            turso_cfg5,
        ))
        .expect("reopen turso boot #5");
    let bridge5 = MyGoBridgeHost::new(
        marlin_agent_runtime::plugin::ReleaseTrust::new(BTreeMap::new()),
        |_meta| Ok(()),
    )
    .with_atomic_executor(make_prod_turso_executor(storage5));

    let get5_rcpts = rt_tokio
        .block_on(
            bridge5.run_atomic_effects(vec![AtomicEffect::CasGet(CasGetEffectPayload {
                effect_id: "restore-fleet-boot5".to_owned(),
                key: "fleet:turso:boot4-after-grpc-gate".to_owned(),
            })]),
        )
        .expect("boot #5 host CasGet");
    let hit5 = get5_rcpts.into_iter().next().unwrap();
    assert!(matches!(hit5, AtomicEffectReceipt::CasHit(_)));

    let restored_fleet5 = runtime
        .call_rooted(&scheme_fleet_restore, &encode_receipt(runtime, &hit5))
        .unwrap();
    // Drive Boot #5 via the production thin `SchemeFleetSessionDriver` handle!
    let mut driver5 = SchemeFleetSessionDriver::open(
        runtime,
        marlin_gerbil_scheme::FleetSessionOpenRequest {
            open_proc: &scheme_ctrl_open,
            dispatch_proc: scheme_ctrl_dispatch,
            audit_proc: scheme_ctrl_audit,
            fleet: restored_fleet5,
            disclosure_level: "L3",
        },
    )
    .expect("open SchemeFleetSessionDriver on Boot #5");
    let step5 = driver5
        .dispatch(marlin_gerbil_scheme::FleetDispatchRequest {
            action_sym: "task-drill-l3",
            task_id: None,
            arg: None,
            receipts: &[],
            auto_archive: marlin_gerbil_scheme::FleetAutoArchiveMode::Disabled,
        })
        .expect("dispatch L3 via SchemeFleetSessionDriver");
    assert_eq!(step5.disclosure_level, "L3");
    assert_eq!(step5.visible_tab_ids.len(), 4);
    assert_eq!(step5.ui_element_count, 9);

    // Pump Boot #5 to quiescence via production `pump_until_quiescent` + live `bridge5`!
    let pump5 = driver5
        .pump_until_quiescent(
            &[],
            marlin_gerbil_scheme::FleetAutoArchiveMode::Disabled,
            8,
            |scheme_effs| {
                let runtime_effs: Vec<AtomicEffect> = scheme_effs
                    .into_iter()
                    .map(|eff| match eff {
                        SchemeAtomicEffect::CasGet(payload) => {
                            AtomicEffect::CasGet(CasGetEffectPayload {
                                effect_id: payload.effect_id,
                                key: payload.key,
                            })
                        }
                        SchemeAtomicEffect::CasPut(payload) => {
                            AtomicEffect::CasPut(CasPutEffectPayload {
                                effect_id: payload.effect_id,
                                key: payload.key,
                                bytes: payload.bytes,
                            })
                        }
                        SchemeAtomicEffect::LlmComplete { effect_id, request } => {
                            AtomicEffect::LlmComplete(LlmCompleteEffectPayload {
                                effect_id,
                                request,
                            })
                        }
                        SchemeAtomicEffect::SandboxRun {
                            effect_id,
                            program,
                            args,
                            cwd,
                        } => AtomicEffect::SandboxRun(SandboxRunEffectPayload {
                            effect_id,
                            program,
                            args,
                            cwd,
                        }),
                    })
                    .collect();
                let raw_rcpts = rt_tokio
                    .block_on(bridge5.run_atomic_effects(runtime_effs))
                    .map_err(|s| marlin_gerbil_scheme::AtomicEffectAbiError(s.to_string()))?;
                Ok(raw_rcpts
                    .into_iter()
                    .map(|r| match r {
                        AtomicEffectReceipt::CasHit(p) => SchemeAtomicReceipt::CasHit {
                            effect_id: p.effect_id,
                            bytes: p.bytes,
                        },
                        AtomicEffectReceipt::CasMiss(id) => SchemeAtomicReceipt::CasMiss(id),
                        AtomicEffectReceipt::CasStored(id) => SchemeAtomicReceipt::CasStored(id),
                        AtomicEffectReceipt::LlmCompleted(p) => SchemeAtomicReceipt::LlmCompleted {
                            effect_id: p.effect_id,
                            content: p.content,
                        },
                        AtomicEffectReceipt::SandboxExited(p) => {
                            SchemeAtomicReceipt::SandboxExited {
                                effect_id: p.effect_id,
                                exit_code: p.exit_code,
                                stdout: p.stdout,
                                stderr: p.stderr,
                            }
                        }
                        AtomicEffectReceipt::EffectError(p) => SchemeAtomicReceipt::EffectError {
                            effect_id: p.effect_id,
                            message: p.message,
                        },
                    })
                    .collect())
            },
        )
        .expect("Boot #5 pump_until_quiescent");
    assert!(pump5.rounds >= 1);
    assert!(pump5.final_step.effects.is_empty());

    // Emit & store a Boot #5 checkpoint via `SchemeFleetSessionDriver::checkpoint` -> Turso WAL!
    let cp5_eff = driver5
        .checkpoint("fleet:turso:boot5-driver-quiescent")
        .expect("emit Boot #5 CasPut via driver.checkpoint");
    let SchemeAtomicEffect::CasPut(payload) = cp5_eff else {
        panic!("expected CasPut from driver.checkpoint");
    };
    let cp5_put = rt_tokio
        .block_on(
            bridge5.run_atomic_effects(vec![AtomicEffect::CasPut(CasPutEffectPayload {
                effect_id: payload.effect_id,
                key: payload.key.clone(),
                bytes: payload.bytes.clone(),
            })]),
        )
        .expect("store Boot #5 checkpoint");
    assert!(matches!(
        cp5_put.as_slice(),
        [AtomicEffectReceipt::CasStored(_)]
    ));
    let cp5_get = rt_tokio
        .block_on(
            bridge5.run_atomic_effects(vec![AtomicEffect::CasGet(CasGetEffectPayload {
                effect_id: "verify-boot5-cp".to_owned(),
                key: payload.key,
            })]),
        )
        .expect("read back Boot #5 checkpoint");
    assert!(matches!(
        cp5_get.as_slice(),
        [AtomicEffectReceipt::CasHit(p)] if p.bytes == payload.bytes
    ));

    let audit5 = driver5.audit_capsule().expect("decode audit5 via driver");
    assert_eq!(audit5.active_actor_count, 3);
    assert_eq!(audit5.archived_actor_count, 0);
    assert_eq!(audit5.peek_count, 0);
    assert!(!audit5.favored_path_collapsed);
    assert!(!audit5.authenticates_evidence);
    assert!(!audit5.authorizes_effect);

    tmp_dir
}
