// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::sync::Arc;

use gerbil_scheme::{CollectionKind, GerbilRuntime, RootedSchemeObject};
use marlin_agent_runtime::{
    AtomicEffect, AtomicEffectReceipt, CasGetEffectPayload, run_atomic_effect_batch,
};
use marlin_gerbil_scheme::decode_fleet_audit_capsule_vector;

use super::helpers::{
    ProdTursoExecutor, decode_effect, encode_receipt, flag, make_prod_turso_executor, read_fx,
    read_str, read_sym, sym, txt, vec_obj,
};
use super::phase_core::CorePhaseContext;

pub(super) struct FleetPhaseState<'vm> {
    pub(super) tmp_dir: tempfile::TempDir,
    pub(super) turso_sub4: Arc<ProdTursoExecutor>,
    pub(super) scheme_ctrl_open: RootedSchemeObject<'vm>,
    pub(super) scheme_ctrl_dispatch: RootedSchemeObject<'vm>,
    pub(super) scheme_ctrl_audit: RootedSchemeObject<'vm>,
    pub(super) scheme_fleet_restore: RootedSchemeObject<'vm>,
    pub(super) ctrl_b4: RootedSchemeObject<'vm>,
}

pub(super) fn run_phases_4_to_6<'vm>(
    runtime: &'vm GerbilRuntime,
    core: &CorePhaseContext<'vm>,
) -> FleetPhaseState<'vm> {
    let scheme_dir_str = core.scheme_dir_str.as_str();
    let rt_tokio = &core.rt_tokio;
    let resolve = |proc_name: &str| {
        let name_sym = sym(runtime, proc_name);
        runtime
            .resolve_package_export(scheme_dir_str, &core.module_sym, &name_sym)
            .unwrap_or_else(|e| panic!("resolve {proc_name}: {e}"))
    };
    // Phase 4 (Round S4): Live Embedded Gerbil VM Multi-Actor Fleet <-> REAL
    // `TursoAgentStorage` SQLite WAL on Disk + Full Crash/Reopen Recovery!
    // -------------------------------------------------------------------------
    let scheme_make_fleet = resolve("marlin-graph-engine-make-demo-fleet-vector");
    let scheme_step_fleet = resolve("marlin-graph-engine-step-fleet-vector");
    let scheme_fleet_checkpoint = resolve("marlin-graph-engine-fleet-checkpoint-vector");
    let scheme_fleet_restore = resolve("marlin-graph-engine-fleet-restore-vector");
    let scheme_fleet_summary = resolve("marlin-graph-engine-fleet-summary-vector");

    #[allow(clippy::too_many_arguments)]
    fn pump_fleet_rounds<'vm>(
        runtime: &'vm GerbilRuntime,
        step_proc: &RootedSchemeObject<'vm>,
        cp_proc: &RootedSchemeObject<'vm>,
        rt_tokio: &tokio::runtime::Runtime,
        substrate: &Arc<ProdTursoExecutor>,
        fleet: RootedSchemeObject<'vm>,
        incoming: Vec<AtomicEffectReceipt>,
        remaining: usize,
        cp_key: &str,
    ) -> (Vec<String>, Vec<String>, AtomicEffect) {
        let rcpt_objs: Vec<RootedSchemeObject<'vm>> = incoming
            .iter()
            .map(|r| encode_receipt(runtime, r))
            .collect();
        let step_in = vec_obj(
            runtime,
            &[fleet, vec_obj(runtime, &rcpt_objs), flag(runtime, true)],
        );
        let step_out = runtime
            .call_rooted(step_proc, &step_in)
            .unwrap()
            .into_collection(CollectionKind::Vector)
            .unwrap();
        let active_vec = step_out
            .element(1)
            .unwrap()
            .into_collection(CollectionKind::Vector)
            .unwrap();
        let settled_vec = step_out
            .element(2)
            .unwrap()
            .into_collection(CollectionKind::Vector)
            .unwrap();
        let effs_vec = step_out
            .element(6)
            .unwrap()
            .into_collection(CollectionKind::Vector)
            .unwrap();
        let next_fleet = step_out.element(0).unwrap();
        if effs_vec.is_empty() || remaining <= 1 {
            let active_ids: Vec<String> = (0..active_vec.len())
                .map(|i| read_str(active_vec.element(i).unwrap()))
                .collect();
            let settled_ids: Vec<String> = (0..settled_vec.len())
                .map(|i| read_str(settled_vec.element(i).unwrap()))
                .collect();
            let cp_in = vec_obj(runtime, &[next_fleet, txt(runtime, cp_key)]);
            let cp_eff_obj = runtime.call_rooted(cp_proc, &cp_in).unwrap();
            return (active_ids, settled_ids, decode_effect(cp_eff_obj));
        }
        let mut effects = Vec::with_capacity(effs_vec.len());
        for i in 0..effs_vec.len() {
            effects.push(decode_effect(effs_vec.element(i).unwrap()));
        }
        let next_receipts =
            rt_tokio.block_on(run_atomic_effect_batch(Arc::clone(substrate), effects));
        pump_fleet_rounds(
            runtime,
            step_proc,
            cp_proc,
            rt_tokio,
            substrate,
            next_fleet,
            next_receipts,
            remaining - 1,
            cp_key,
        )
    }

    let tmp_dir = tempfile::tempdir().expect("tempdir for turso vm");
    let turso_cfg = marlin_agent_storage::TursoAgentStorageConfig {
        path: tmp_dir.path().join("gerbil-vm-fleet.db"),
        optimization_profile: marlin_agent_storage::TursoOptimizationProfile::AsyncIoWithMvcc,
        batch_transaction_mode: marlin_agent_storage::TursoBatchTransactionMode::Concurrent,
    };

    // Boot #1: Open real Turso SQLite WAL on disk, run 2-actor Fleet inside live Gerbil VM,
    // persist full Fleet UTF-8 wire checkpoint into Turso WAL, then DROP storage!
    let storage1 = rt_tokio
        .block_on(marlin_agent_storage::TursoAgentStorage::open_local(
            turso_cfg.clone(),
        ))
        .expect("open turso boot #1");
    let turso_sub1 = make_prod_turso_executor(storage1);
    let fleet_req = vec_obj(
        runtime,
        &[
            txt(runtime, "task-turso-parent"),
            txt(runtime, "task-turso-sib"),
            txt(runtime, "sha256:turso-vm-zone1"),
        ],
    );
    let init_fleet = runtime.call_rooted(&scheme_make_fleet, &fleet_req).unwrap();
    let (active_ids, settled_ids, cp_effect) = pump_fleet_rounds(
        runtime,
        &scheme_step_fleet,
        &scheme_fleet_checkpoint,
        &rt_tokio,
        &turso_sub1,
        init_fleet,
        Vec::new(),
        8,
        "fleet:turso:boot1",
    );
    assert_eq!(active_ids, vec!["task-turso-parent"]);
    assert_eq!(settled_ids, vec!["task-turso-sib"]);

    // Persist Fleet UTF-8 wire checkpoint to REAL Turso SQLite WAL on disk!
    let put_receipts = rt_tokio.block_on(run_atomic_effect_batch(
        Arc::clone(&turso_sub1),
        vec![cp_effect],
    ));
    assert!(matches!(
        put_receipts.as_slice(),
        [AtomicEffectReceipt::CasStored(_)]
    ));
    drop(turso_sub1);

    // Boot #2: Reopen REAL Turso SQLite WAL from disk, read raw UTF-8 wire bytes via CasGet,
    // and rehydrate the live GraphFleetState inside Gerbil VM!
    let storage2 = rt_tokio
        .block_on(marlin_agent_storage::TursoAgentStorage::open_local(
            turso_cfg,
        ))
        .expect("reopen turso boot #2");
    let turso_sub2 = make_prod_turso_executor(storage2);
    let get_receipts = rt_tokio.block_on(run_atomic_effect_batch(
        Arc::clone(&turso_sub2),
        vec![AtomicEffect::CasGet(CasGetEffectPayload {
            effect_id: "restore-fleet-boot2".to_owned(),
            key: "fleet:turso:boot1".to_owned(),
        })],
    ));
    let cas_hit_rcpt = get_receipts.into_iter().next().unwrap();
    assert!(matches!(cas_hit_rcpt, AtomicEffectReceipt::CasHit(_)));

    let encoded_hit = encode_receipt(runtime, &cas_hit_rcpt);
    let restored_fleet = runtime
        .call_rooted(&scheme_fleet_restore, &encoded_hit)
        .unwrap();
    let summary = runtime
        .call_rooted(&scheme_fleet_summary, &restored_fleet)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let r_active = summary
        .element(0)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let r_settled = summary
        .element(1)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let r_detours = summary
        .element(2)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let r_defeaters = summary
        .element(3)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let r_inboxes = summary
        .element(4)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let r_vis = summary
        .element(5)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();

    assert_eq!(read_str(r_active.element(0).unwrap()), "task-turso-parent");
    assert_eq!(read_str(r_settled.element(0).unwrap()), "task-turso-sib");
    assert_eq!(read_sym(r_detours.element(0).unwrap()), "blocker-active");
    assert_eq!(read_fx(r_defeaters.element(0).unwrap()), 1);
    assert_eq!(read_fx(r_inboxes.element(0).unwrap()), 1);
    assert_eq!(r_vis.len(), 3); // index + active task-turso-parent + read-only peek task-turso-sib!
    assert_eq!(read_str(r_vis.element(0).unwrap()), "index");
    assert_eq!(read_str(r_vis.element(1).unwrap()), "task-turso-parent");
    assert_eq!(read_str(r_vis.element(2).unwrap()), "task-turso-sib");

    // -------------------------------------------------------------------------
    // Phase 5 (Round S7): Live Embedded Gerbil VM Interactive Fleet <-> TUI
    // Controller Keystroke Loop + REAL Turso SQLite WAL Boot #2 -> Drop -> Boot #3!
    // -------------------------------------------------------------------------
    let ctrl_mod_sym = sym(runtime, ":marlin-agent-core/graph-engine/fleet-controller");
    let resolve_ctrl = |proc_name: &str| {
        let name_sym = sym(runtime, proc_name);
        runtime
            .resolve_package_export(scheme_dir_str, &ctrl_mod_sym, &name_sym)
            .unwrap_or_else(|e| panic!("resolve {proc_name}: {e}"))
    };
    let scheme_ctrl_open = resolve_ctrl("marlin-fleet-workbench-controller-open-vector");
    let scheme_ctrl_dispatch = resolve_ctrl("marlin-fleet-workbench-controller-dispatch-vector");

    let turso_cfg3 = marlin_agent_storage::TursoAgentStorageConfig {
        path: tmp_dir.path().join("gerbil-vm-fleet.db"),
        optimization_profile: marlin_agent_storage::TursoOptimizationProfile::AsyncIoWithMvcc,
        batch_transaction_mode: marlin_agent_storage::TursoBatchTransactionMode::Concurrent,
    };

    // Open live FleetWorkbenchController directly over Boot #2's restored Fleet!
    let ctrl_open_in = vec_obj(runtime, &[restored_fleet, sym(runtime, "L1")]);
    let ctrl0 = runtime
        .call_rooted(&scheme_ctrl_open, &ctrl_open_in)
        .unwrap();

    // 1. User triggers `SPC o h a` (`task-human-approve`) -> clears defeater & exits blocker-active!
    let approve_in = vec_obj(
        runtime,
        &[
            ctrl0,
            sym(runtime, "task-human-approve"),
            flag(runtime, false),
            flag(runtime, false),
            vec_obj(runtime, &[]),
            flag(runtime, false),
        ],
    );
    let approve_out = runtime
        .call_rooted(&scheme_ctrl_dispatch, &approve_in)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let a1_detours = approve_out
        .element(4)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let a1_defeaters = approve_out
        .element(5)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let a1_ui = approve_out
        .element(6)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    assert_eq!(read_sym(a1_detours.element(0).unwrap()), "mainline");
    assert_eq!(read_fx(a1_defeaters.element(0).unwrap()), 0);
    assert_eq!(a1_ui.len(), 9);
    let ctrl1 = approve_out.element(0).unwrap();

    // 2. User triggers `SPC o d s` (side-quest) -> `SPC o d n` (spawn sibling "task-turso-sib2")!
    let sq_in = vec_obj(
        runtime,
        &[
            ctrl1,
            sym(runtime, "task-detour-sidequest"),
            flag(runtime, false),
            txt(runtime, "sq-tui-boot2"),
            vec_obj(runtime, &[]),
            flag(runtime, false),
        ],
    );
    let sq_out = runtime
        .call_rooted(&scheme_ctrl_dispatch, &sq_in)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let sq_detours = sq_out
        .element(4)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    assert_eq!(
        read_sym(sq_detours.element(0).unwrap()),
        "side-quest-active"
    );
    let ctrl2 = sq_out.element(0).unwrap();

    let sib_in = vec_obj(
        runtime,
        &[
            ctrl2,
            sym(runtime, "task-detour-exit-sibling"),
            flag(runtime, false),
            txt(runtime, "task-turso-sib2"),
            vec_obj(runtime, &[]),
            flag(runtime, false),
        ],
    );
    let sib_out = runtime
        .call_rooted(&scheme_ctrl_dispatch, &sib_in)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let sib_vis = sib_out
        .element(3)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let sib_detours = sib_out
        .element(4)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    assert_eq!(read_sym(sib_detours.element(0).unwrap()), "mainline");
    assert_eq!(sib_vis.len(), 4); // index + task-turso-parent + task-turso-sib2 + peek task-turso-sib!
    assert_eq!(read_str(sib_vis.element(0).unwrap()), "index");
    assert_eq!(read_str(sib_vis.element(1).unwrap()), "task-turso-parent");
    assert_eq!(read_str(sib_vis.element(2).unwrap()), "task-turso-sib2");
    assert_eq!(read_str(sib_vis.element(3).unwrap()), "task-turso-sib");
    let ctrl3 = sib_out.element(0).unwrap();

    // 3. User triggers `SPC o 3` (`task-drill-l3`) -> disclosure elevates to L3 & projects Ratatui vector
    let drill_in = vec_obj(
        runtime,
        &[
            ctrl3,
            sym(runtime, "task-drill-l3"),
            flag(runtime, false),
            flag(runtime, false),
            vec_obj(runtime, &[]),
            flag(runtime, false),
        ],
    );
    let drill_out = runtime
        .call_rooted(&scheme_ctrl_dispatch, &drill_in)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    assert_eq!(read_sym(drill_out.element(1).unwrap()), "L3");
    assert_eq!(
        drill_out
            .element(6)
            .unwrap()
            .into_collection(CollectionKind::Vector)
            .unwrap()
            .len(),
        9
    );
    let ctrl4 = drill_out.element(0).unwrap();

    // 4. User triggers `SPC o f c` (`task-fleet-checkpoint`) -> emits UTF-8 CasPut -> persist to Turso WAL!
    let cp_tui_in = vec_obj(
        runtime,
        &[
            ctrl4,
            sym(runtime, "task-fleet-checkpoint"),
            flag(runtime, false),
            txt(runtime, "fleet:turso:boot2-after-tui"),
            vec_obj(runtime, &[]),
            flag(runtime, false),
        ],
    );
    let cp_tui_out = runtime
        .call_rooted(&scheme_ctrl_dispatch, &cp_tui_in)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let cp_tui_effs = cp_tui_out
        .element(2)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    assert_eq!(cp_tui_effs.len(), 1);
    let cp_tui_effect = decode_effect(cp_tui_effs.element(0).unwrap());
    let put_tui_receipts = rt_tokio.block_on(run_atomic_effect_batch(
        Arc::clone(&turso_sub2),
        vec![cp_tui_effect],
    ));
    assert!(matches!(
        put_tui_receipts.as_slice(),
        [AtomicEffectReceipt::CasStored(_)]
    ));
    drop(turso_sub2);

    // 5. Boot #3: Reopen REAL disk Turso SQLite WAL, restore post-TUI Fleet, open fresh controller!
    let storage3 = rt_tokio
        .block_on(marlin_agent_storage::TursoAgentStorage::open_local(
            turso_cfg3,
        ))
        .expect("reopen turso boot #3");
    let turso_sub3 = make_prod_turso_executor(storage3);
    let get3_receipts = rt_tokio.block_on(run_atomic_effect_batch(
        Arc::clone(&turso_sub3),
        vec![AtomicEffect::CasGet(CasGetEffectPayload {
            effect_id: "restore-fleet-boot3".to_owned(),
            key: "fleet:turso:boot2-after-tui".to_owned(),
        })],
    ));
    let cas_hit3 = get3_receipts.into_iter().next().unwrap();
    assert!(matches!(cas_hit3, AtomicEffectReceipt::CasHit(_)));
    let encoded_hit3 = encode_receipt(runtime, &cas_hit3);
    let restored_fleet3 = runtime
        .call_rooted(&scheme_fleet_restore, &encoded_hit3)
        .unwrap();
    let ctrl_b3_in = vec_obj(runtime, &[restored_fleet3, sym(runtime, "L3")]);
    let ctrl_b3 = runtime.call_rooted(&scheme_ctrl_open, &ctrl_b3_in).unwrap();
    let verify_b3_in = vec_obj(
        runtime,
        &[
            ctrl_b3,
            sym(runtime, "task-drill-l3"),
            flag(runtime, false),
            flag(runtime, false),
            vec_obj(runtime, &[]),
            flag(runtime, false),
        ],
    );
    let b3_out = runtime
        .call_rooted(&scheme_ctrl_dispatch, &verify_b3_in)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let b3_vis = b3_out
        .element(3)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let b3_detours = b3_out
        .element(4)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let b3_defeaters = b3_out
        .element(5)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let b3_ui = b3_out
        .element(6)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();

    assert_eq!(b3_vis.len(), 4);
    assert_eq!(read_str(b3_vis.element(0).unwrap()), "index");
    assert_eq!(read_str(b3_vis.element(1).unwrap()), "task-turso-parent");
    assert_eq!(read_str(b3_vis.element(2).unwrap()), "task-turso-sib2");
    assert_eq!(read_str(b3_vis.element(3).unwrap()), "task-turso-sib");
    assert_eq!(read_sym(b3_detours.element(0).unwrap()), "mainline");
    assert_eq!(read_sym(b3_detours.element(1).unwrap()), "mainline");
    assert_eq!(read_fx(b3_defeaters.element(0).unwrap()), 0);
    assert_eq!(read_fx(b3_defeaters.element(1).unwrap()), 0);
    assert_eq!(b3_ui.len(), 9);

    // -------------------------------------------------------------------------
    // Phase 6 (Round S10): Boot #3 Durable Reopen (`SPC o r`) + Bounded Branch
    // Proposal (`SPC o h b`) + FleetAuditCapsule Vector + Turso WAL Boot #4!
    // -------------------------------------------------------------------------
    let scheme_ctrl_audit = resolve_ctrl("marlin-fleet-workbench-controller-audit-capsule-vector");
    let ctrl_b3_live = b3_out.element(0).unwrap();

    // 1. User triggers `SPC o r` (`task-reopen` "task-turso-sib") -> durably reopens Boot #1's
    //    archived sibling back into active-drivers (active 2 -> 3, archived 1 -> 0)!
    let reopen_in = vec_obj(
        runtime,
        &[
            ctrl_b3_live,
            sym(runtime, "task-reopen"),
            flag(runtime, false),
            txt(runtime, "task-turso-sib"),
            vec_obj(runtime, &[]),
            flag(runtime, false),
        ],
    );
    let reopen_out = runtime
        .call_rooted(&scheme_ctrl_dispatch, &reopen_in)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let ctrl_b3_reopened = reopen_out.element(0).unwrap();

    // 2. User triggers `SPC o h b` (`task-propose-branch`) on focused actor!
    let branch_in = vec_obj(
        runtime,
        &[
            ctrl_b3_reopened,
            sym(runtime, "task-propose-branch"),
            txt(runtime, "task-turso-parent"),
            txt(runtime, "B-vm:Verify offline WAL signature"),
            vec_obj(runtime, &[]),
            flag(runtime, false),
        ],
    );
    let branch_out = runtime
        .call_rooted(&scheme_ctrl_dispatch, &branch_in)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let ctrl_b3_branched = branch_out.element(0).unwrap();

    // 3. Export FleetAuditCapsule vector via production codec & verify all security invariants!
    let audit3 = decode_fleet_audit_capsule_vector(
        runtime
            .call_rooted(&scheme_ctrl_audit, &ctrl_b3_branched)
            .unwrap(),
    )
    .expect("decode audit3");
    assert_eq!(audit3.active_actor_count, 3);
    assert_eq!(audit3.archived_actor_count, 0);
    assert_eq!(audit3.peek_count, 0);
    assert!(!audit3.favored_path_collapsed);
    assert!(!audit3.authenticates_evidence);
    assert!(!audit3.authorizes_effect);

    // 4. Checkpoint post-reopen Fleet via `SPC o f c` -> REAL disk Turso WAL -> Drop -> Boot #4!
    let cp3_in = vec_obj(
        runtime,
        &[
            ctrl_b3_branched,
            sym(runtime, "task-fleet-checkpoint"),
            flag(runtime, false),
            txt(runtime, "fleet:turso:boot3-after-reopen"),
            vec_obj(runtime, &[]),
            flag(runtime, false),
        ],
    );
    let cp3_out = runtime
        .call_rooted(&scheme_ctrl_dispatch, &cp3_in)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    let cp3_effs = cp3_out
        .element(2)
        .unwrap()
        .into_collection(CollectionKind::Vector)
        .unwrap();
    assert_eq!(cp3_effs.len(), 1);
    let put3_rcpts = rt_tokio.block_on(run_atomic_effect_batch(
        Arc::clone(&turso_sub3),
        vec![decode_effect(cp3_effs.element(0).unwrap())],
    ));
    assert!(matches!(
        put3_rcpts.as_slice(),
        [AtomicEffectReceipt::CasStored(_)]
    ));
    drop(turso_sub3);

    // Boot #4: Reopen REAL disk Turso SQLite WAL via production CompositeAtomicEffectExecutor!
    let turso_cfg4 = marlin_agent_storage::TursoAgentStorageConfig {
        path: tmp_dir.path().join("gerbil-vm-fleet.db"),
        optimization_profile: marlin_agent_storage::TursoOptimizationProfile::AsyncIoWithMvcc,
        batch_transaction_mode: marlin_agent_storage::TursoBatchTransactionMode::Concurrent,
    };
    let storage4 = rt_tokio
        .block_on(marlin_agent_storage::TursoAgentStorage::open_local(
            turso_cfg4,
        ))
        .expect("reopen turso boot #4");
    let turso_sub4 = make_prod_turso_executor(storage4);
    let get4_rcpts = rt_tokio.block_on(run_atomic_effect_batch(
        Arc::clone(&turso_sub4),
        vec![AtomicEffect::CasGet(CasGetEffectPayload {
            effect_id: "restore-fleet-boot4".to_owned(),
            key: "fleet:turso:boot3-after-reopen".to_owned(),
        })],
    ));
    let hit4 = get4_rcpts.into_iter().next().unwrap();
    assert!(matches!(hit4, AtomicEffectReceipt::CasHit(_)));
    let restored_fleet4 = runtime
        .call_rooted(&scheme_fleet_restore, &encode_receipt(runtime, &hit4))
        .unwrap();
    let ctrl_b4 = runtime
        .call_rooted(
            &scheme_ctrl_open,
            &vec_obj(runtime, &[restored_fleet4, sym(runtime, "L3")]),
        )
        .unwrap();
    let audit4 = decode_fleet_audit_capsule_vector(
        runtime.call_rooted(&scheme_ctrl_audit, &ctrl_b4).unwrap(),
    )
    .expect("decode audit4");
    assert_eq!(audit4.active_actor_count, 3);
    assert_eq!(audit4.archived_actor_count, 0);
    assert!(!audit4.favored_path_collapsed);
    assert!(!audit4.authenticates_evidence);
    assert!(!audit4.authorizes_effect);


    FleetPhaseState {
        tmp_dir,
        turso_sub4,
        scheme_ctrl_open,
        scheme_ctrl_dispatch,
        scheme_ctrl_audit,
        scheme_fleet_restore,
        ctrl_b4,
    }
}
