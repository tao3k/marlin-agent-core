// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Linked and interpreted Scheme `FleetWorkbenchController.` atomic effect pump drivers.

use std::ops::ControlFlow;

use gerbil_scheme::{
    CollectionKind, GerbilRuntime, RootedSchemeCollection, RootedSchemeObject, SchemeScalar,
};

use super::codec::{
    decode_fleet_audit_capsule_vector, decode_scheme_atomic_effect_vector,
    encode_scheme_atomic_receipt_vector,
};
use super::types::{
    AtomicEffectAbiError, FleetAuditCapsuleProjection, FleetAutoArchiveMode, FleetTaskId,
    SchemeAtomicEffect, SchemeAtomicReceipt, sym, txt, vec_obj,
};
#[cfg(feature = "external-program")]
use super::types::{read_nonneg_usize, read_str, read_sym};

/// Typed configuration for opening a dynamic [`SchemeFleetSessionDriver`].
pub struct FleetSessionOpenRequest<'vm, 'a> {
    pub open_proc: &'a RootedSchemeObject<'vm>,
    pub dispatch_proc: RootedSchemeObject<'vm>,
    pub audit_proc: RootedSchemeObject<'vm>,
    pub fleet: RootedSchemeObject<'vm>,
    pub disclosure_level: &'a str,
}

/// Typed dispatch request for stepping a Scheme `FleetWorkbenchController.`.
#[derive(Clone, Debug)]
pub struct FleetDispatchRequest<'a> {
    pub action_sym: &'a str,
    pub task_id: Option<&'a FleetTaskId>,
    pub arg: Option<&'a str>,
    pub receipts: &'a [SchemeAtomicReceipt],
    pub auto_archive: FleetAutoArchiveMode,
}

/// Decoded step output from one `FleetWorkbenchController.` dispatch call.
#[derive(Clone, Debug, PartialEq)]
pub struct SchemeFleetDispatchStep {
    pub disclosure_level: String,
    pub effects: Vec<SchemeAtomicEffect>,
    pub visible_tab_ids: Vec<String>,
    pub detour_modes: Vec<String>,
    pub active_defeater_counts: Vec<usize>,
    pub ui_element_count: usize,
}

/// Summary of pumping `"task-fleet-step"` until Scheme emits zero pending effects.
#[derive(Clone, Debug, PartialEq)]
pub struct SchemeFleetQuiescentSummary {
    pub rounds: usize,
    pub total_effects_executed: usize,
    pub final_step: SchemeFleetDispatchStep,
}

enum FleetControllerRoot<'vm> {
    Initial(RootedSchemeObject<'vm>),
    Dispatched(gerbil_scheme::RootedSchemeCollection<'vm>),
}

/// Thin, zero-orchestration Rust handle over a live Scheme `FleetWorkbenchController.`
/// rooted in an embedded `GerbilRuntime`.
///
/// Marshals actions, 4-primitive atomic effects/receipts, and non-authorizing audit
/// capsules across the rooted Gambit C-ABI without re-implementing any Scheme semantics.
pub struct SchemeFleetSessionDriver<'vm> {
    runtime: &'vm GerbilRuntime,
    dispatch_proc: RootedSchemeObject<'vm>,
    audit_proc: RootedSchemeObject<'vm>,
    state: FleetControllerRoot<'vm>,
}

impl<'vm> SchemeFleetSessionDriver<'vm> {
    /// Opens a live `FleetWorkbenchController.` over `request.fleet` at `request.disclosure_level`.
    pub fn open(
        runtime: &'vm GerbilRuntime,
        request: FleetSessionOpenRequest<'vm, '_>,
    ) -> Result<Self, AtomicEffectAbiError> {
        let open_in = vec_obj(
            runtime,
            &[request.fleet, sym(runtime, request.disclosure_level)?],
        )?;
        let controller = runtime
            .call_rooted(request.open_proc, &open_in)
            .map_err(|e| AtomicEffectAbiError(format!("open fleet controller: {e}")))?;
        Ok(Self {
            runtime,
            dispatch_proc: request.dispatch_proc,
            audit_proc: request.audit_proc,
            state: FleetControllerRoot::Initial(controller),
        })
    }

    fn with_controller<T>(
        &self,
        f: impl FnOnce(&RootedSchemeObject<'_>) -> Result<T, AtomicEffectAbiError>,
    ) -> Result<T, AtomicEffectAbiError> {
        match &self.state {
            FleetControllerRoot::Initial(ctrl) => f(ctrl),
            FleetControllerRoot::Dispatched(out) => {
                let ctrl = out
                    .element(0)
                    .map_err(|e| AtomicEffectAbiError(format!("output[0] controller: {e}")))?;
                f(&ctrl)
            }
        }
    }

    /// Dispatches one declarative TUI `scheme-action` symbol onto the live Scheme controller
    /// and updates the rooted controller handle in place.
    pub fn dispatch(
        &mut self,
        request: FleetDispatchRequest<'_>,
    ) -> Result<SchemeFleetDispatchStep, AtomicEffectAbiError> {
        let dispatch_in = self
            .with_controller(|ctrl| encode_fleet_dispatch_vector(self.runtime, ctrl, &request))?;
        let out = self
            .runtime
            .call_rooted(&self.dispatch_proc, &dispatch_in)
            .map_err(|e| AtomicEffectAbiError(format!("dispatch `{}`: {e}", request.action_sym)))?
            .into_collection(CollectionKind::Vector)
            .map_err(|e| AtomicEffectAbiError(format!("dispatch output vector: {e}")))?;
        let step = decode_fleet_dispatch_output(&out)?;
        self.state = FleetControllerRoot::Dispatched(out);
        Ok(step)
    }

    /// Projects the current non-authorizing `FleetAuditCapsuleProjection` from Scheme.
    pub fn audit_capsule(&self) -> Result<FleetAuditCapsuleProjection, AtomicEffectAbiError> {
        let out = self.with_controller(|ctrl| {
            self.runtime
                .call_rooted(&self.audit_proc, ctrl)
                .map_err(|e| AtomicEffectAbiError(format!("audit capsule: {e}")))
        })?;
        decode_fleet_audit_capsule_vector(out)
    }

    /// Dispatches `"task-fleet-checkpoint"` and returns the single Scheme-emitted `CasPut` effect.
    pub fn checkpoint(
        &mut self,
        cas_key: &str,
    ) -> Result<SchemeAtomicEffect, AtomicEffectAbiError> {
        let step = self.dispatch(FleetDispatchRequest {
            action_sym: "task-fleet-checkpoint",
            task_id: None,
            arg: Some(cas_key),
            receipts: &[],
            auto_archive: FleetAutoArchiveMode::Disabled,
        })?;
        let mut effects = step.effects.into_iter();
        match (effects.next(), effects.next()) {
            (Some(effect @ SchemeAtomicEffect::CasPut(_)), None) => Ok(effect),
            (Some(other), _) => Err(AtomicEffectAbiError(format!(
                "expected single CasPut checkpoint effect, got {other:?}"
            ))),
            (None, _) => Err(AtomicEffectAbiError(
                "task-fleet-checkpoint emitted zero effects".to_owned(),
            )),
        }
    }

    /// Pumps `"task-fleet-step"` rounds through caller-supplied 4-primitive leaf execution
    /// until Scheme emits zero pending `AtomicEffect`s (quiescent) or `max_rounds` is hit.
    ///
    /// Contains zero orchestration policy: Scheme owns all scheduling, memoization, and halting.
    pub fn pump_until_quiescent<F>(
        &mut self,
        initial_receipts: &[SchemeAtomicReceipt],
        auto_archive: FleetAutoArchiveMode,
        max_rounds: usize,
        execute_batch: F,
    ) -> Result<SchemeFleetQuiescentSummary, AtomicEffectAbiError>
    where
        F: FnMut(Vec<SchemeAtomicEffect>) -> Result<Vec<SchemeAtomicReceipt>, AtomicEffectAbiError>,
    {
        pump_fleet_rounds(
            initial_receipts,
            max_rounds,
            |receipts| {
                self.dispatch(FleetDispatchRequest {
                    action_sym: "task-fleet-step",
                    task_id: None,
                    arg: None,
                    receipts,
                    auto_archive,
                })
            },
            execute_batch,
        )
    }
}

/// Linked native AOT C-ABI function pointers for `FleetWorkbenchController.` exported by
/// `scheme/c-abi/graph-engine.ss`.
#[derive(Clone, Copy, Debug)]
pub struct SchemeFleetLinkedExports {
    /// Exported symbol `marlin_graph_engine_fleet_controller_open_vector`.
    pub open_vector: unsafe extern "C" fn(i64) -> i64,
    /// Exported symbol `marlin_graph_engine_fleet_controller_dispatch_vector`.
    pub dispatch_vector: unsafe extern "C" fn(i64) -> i64,
    /// Exported symbol `marlin_graph_engine_fleet_controller_audit_capsule_vector`.
    pub audit_capsule_vector: unsafe extern "C" fn(i64) -> i64,
}

#[cfg(not(feature = "external-program"))]
fn decode_fleet_dispatch_output(
    out: &RootedSchemeCollection<'_>,
) -> Result<SchemeFleetDispatchStep, AtomicEffectAbiError> {
    if out.len() != 7 {
        return Err(AtomicEffectAbiError(format!(
            "expected 7-slot controller dispatch output, got {}",
            out.len()
        )));
    }
    let disclosure_level: String = crate::scheme_types::project_rooted_scheme_object(
        out.element(1)
            .map_err(|e| AtomicEffectAbiError(format!("output[1] disclosure: {e}")))?,
    )
    .map_err(|e| AtomicEffectAbiError(format!("project output[1] disclosure: {e}")))?;

    let effs_vec = out
        .element(2)
        .map_err(|e| AtomicEffectAbiError(format!("output[2] effects: {e}")))?
        .into_collection(CollectionKind::Vector)
        .map_err(|e| AtomicEffectAbiError(format!("effects vector: {e}")))?;
    let mut effects = Vec::with_capacity(effs_vec.len());
    for i in 0..effs_vec.len() {
        effects.push(decode_scheme_atomic_effect_vector(
            effs_vec
                .element(i)
                .map_err(|e| AtomicEffectAbiError(format!("effect[{i}]: {e}")))?,
        )?);
    }

    let visible_tab_ids: Vec<String> = crate::scheme_types::project_rooted_scheme_object(
        out.element(3)
            .map_err(|e| AtomicEffectAbiError(format!("output[3] visible tabs: {e}")))?,
    )
    .map_err(|e| AtomicEffectAbiError(format!("project output[3] visible tabs: {e}")))?;

    let detour_modes: Vec<String> = crate::scheme_types::project_rooted_scheme_object(
        out.element(4)
            .map_err(|e| AtomicEffectAbiError(format!("output[4] detours: {e}")))?,
    )
    .map_err(|e| AtomicEffectAbiError(format!("project output[4] detours: {e}")))?;

    let active_defeater_counts: Vec<usize> = crate::scheme_types::project_rooted_scheme_object(
        out.element(5)
            .map_err(|e| AtomicEffectAbiError(format!("output[5] defeaters: {e}")))?,
    )
    .map_err(|e| AtomicEffectAbiError(format!("project output[5] defeaters: {e}")))?;

    let ui_elements: Vec<crate::scheme_types::GerbilSchemeValue> =
        crate::scheme_types::project_rooted_scheme_object(
            out.element(6)
                .map_err(|e| AtomicEffectAbiError(format!("output[6] ui elements: {e}")))?,
        )
        .map_err(|e| AtomicEffectAbiError(format!("project output[6] ui elements: {e}")))?;

    Ok(SchemeFleetDispatchStep {
        disclosure_level,
        effects,
        visible_tab_ids,
        detour_modes,
        active_defeater_counts,
        ui_element_count: ui_elements.len(),
    })
}

#[cfg(feature = "external-program")]
fn decode_fleet_dispatch_output(
    out: &RootedSchemeCollection<'_>,
) -> Result<SchemeFleetDispatchStep, AtomicEffectAbiError> {
    if out.len() != 7 {
        return Err(AtomicEffectAbiError(format!(
            "expected 7-slot controller dispatch output, got {}",
            out.len()
        )));
    }
    let disclosure_level = read_sym(
        out.element(1)
            .map_err(|e| AtomicEffectAbiError(format!("output[1] disclosure: {e}")))?,
    )?;

    let effs_vec = out
        .element(2)
        .map_err(|e| AtomicEffectAbiError(format!("output[2] effects: {e}")))?
        .into_collection(CollectionKind::Vector)
        .map_err(|e| AtomicEffectAbiError(format!("effects vector: {e}")))?;
    let mut effects = Vec::with_capacity(effs_vec.len());
    for i in 0..effs_vec.len() {
        effects.push(decode_scheme_atomic_effect_vector(
            effs_vec
                .element(i)
                .map_err(|e| AtomicEffectAbiError(format!("effect[{i}]: {e}")))?,
        )?);
    }

    let vis_vec = out
        .element(3)
        .map_err(|e| AtomicEffectAbiError(format!("output[3] visible tabs: {e}")))?
        .into_collection(CollectionKind::Vector)
        .map_err(|e| AtomicEffectAbiError(format!("visible tabs vector: {e}")))?;
    let mut visible_tab_ids = Vec::with_capacity(vis_vec.len());
    for i in 0..vis_vec.len() {
        visible_tab_ids.push(read_str(
            vis_vec
                .element(i)
                .map_err(|e| AtomicEffectAbiError(format!("visible_tab[{i}]: {e}")))?,
        )?);
    }

    let detours_vec = out
        .element(4)
        .map_err(|e| AtomicEffectAbiError(format!("output[4] detours: {e}")))?
        .into_collection(CollectionKind::Vector)
        .map_err(|e| AtomicEffectAbiError(format!("detours vector: {e}")))?;
    let mut detour_modes = Vec::with_capacity(detours_vec.len());
    for i in 0..detours_vec.len() {
        detour_modes.push(read_sym(
            detours_vec
                .element(i)
                .map_err(|e| AtomicEffectAbiError(format!("detour[{i}]: {e}")))?,
        )?);
    }

    let defs_vec = out
        .element(5)
        .map_err(|e| AtomicEffectAbiError(format!("output[5] defeaters: {e}")))?
        .into_collection(CollectionKind::Vector)
        .map_err(|e| AtomicEffectAbiError(format!("defeaters vector: {e}")))?;
    let mut active_defeater_counts = Vec::with_capacity(defs_vec.len());
    for i in 0..defs_vec.len() {
        active_defeater_counts.push(read_nonneg_usize(
            defs_vec
                .element(i)
                .map_err(|e| AtomicEffectAbiError(format!("defeater[{i}]: {e}")))?,
        )?);
    }

    let ui_element_count = out
        .element(6)
        .map_err(|e| AtomicEffectAbiError(format!("output[6] ui elements: {e}")))?
        .into_collection(CollectionKind::Vector)
        .map_err(|e| AtomicEffectAbiError(format!("ui elements vector: {e}")))?
        .len();

    Ok(SchemeFleetDispatchStep {
        disclosure_level,
        effects,
        visible_tab_ids,
        detour_modes,
        active_defeater_counts,
        ui_element_count,
    })
}

/// Static AOT-linked counterpart to `SchemeFleetSessionDriver` calling the compiled C-ABI
/// function pointers exported by `scheme/c-abi/graph-engine.ss`.
pub struct SchemeFleetLinkedDriver<'vm> {
    runtime: &'vm GerbilRuntime,
    exports: SchemeFleetLinkedExports,
    state: FleetControllerRoot<'vm>,
}

impl<'vm> SchemeFleetLinkedDriver<'vm> {
    /// Opens a live `FleetWorkbenchController.` via the statically linked AOT `open_vector` symbol.
    ///
    /// # Safety
    /// All symbols in `exports` must belong to `runtime`'s initialized linked programme.
    pub unsafe fn open(
        runtime: &'vm GerbilRuntime,
        exports: SchemeFleetLinkedExports,
        fleet: RootedSchemeObject<'vm>,
        disclosure_level: &str,
    ) -> Result<Self, AtomicEffectAbiError> {
        let open_proc = unsafe { runtime.bind_object_export(exports.open_vector) }
            .map_err(|e| AtomicEffectAbiError(format!("bind linked open_vector: {e}")))?;
        let open_in = vec_obj(runtime, &[fleet, sym(runtime, disclosure_level)?])?;
        let controller = open_proc
            .call(&open_in)
            .into_result()
            .map_err(|e| AtomicEffectAbiError(format!("linked open fleet controller: {e}")))?;
        Ok(Self {
            runtime,
            exports,
            state: FleetControllerRoot::Initial(controller),
        })
    }

    fn with_controller<T>(
        &self,
        f: impl FnOnce(&RootedSchemeObject<'_>) -> Result<T, AtomicEffectAbiError>,
    ) -> Result<T, AtomicEffectAbiError> {
        match &self.state {
            FleetControllerRoot::Initial(ctrl) => f(ctrl),
            FleetControllerRoot::Dispatched(out) => {
                let ctrl = out
                    .element(0)
                    .map_err(|e| AtomicEffectAbiError(format!("output[0] controller: {e}")))?;
                f(&ctrl)
            }
        }
    }

    /// Dispatches one declarative TUI `scheme-action` via the linked `dispatch_vector` symbol.
    pub fn dispatch(
        &mut self,
        request: FleetDispatchRequest<'_>,
    ) -> Result<SchemeFleetDispatchStep, AtomicEffectAbiError> {
        let dispatch_proc = unsafe {
            self.runtime
                .bind_object_export(self.exports.dispatch_vector)
        }
        .map_err(|e| AtomicEffectAbiError(format!("bind linked dispatch_vector: {e}")))?;
        let dispatch_in = self
            .with_controller(|ctrl| encode_fleet_dispatch_vector(self.runtime, ctrl, &request))?;
        let out = dispatch_proc
            .call(&dispatch_in)
            .into_result()
            .map_err(|e| {
                AtomicEffectAbiError(format!("linked dispatch `{}`: {e}", request.action_sym))
            })?
            .into_collection(CollectionKind::Vector)
            .map_err(|e| AtomicEffectAbiError(format!("dispatch output vector: {e}")))?;
        let step = decode_fleet_dispatch_output(&out)?;
        self.state = FleetControllerRoot::Dispatched(out);
        Ok(step)
    }

    /// Projects the current non-authorizing `FleetAuditCapsuleProjection` via linked C-ABI.
    pub fn audit_capsule(&self) -> Result<FleetAuditCapsuleProjection, AtomicEffectAbiError> {
        let audit_proc = unsafe {
            self.runtime
                .bind_object_export(self.exports.audit_capsule_vector)
        }
        .map_err(|e| AtomicEffectAbiError(format!("bind linked audit_capsule_vector: {e}")))?;
        let out = self.with_controller(|ctrl| {
            audit_proc
                .call(ctrl)
                .into_result()
                .map_err(|e| AtomicEffectAbiError(format!("linked audit capsule: {e}")))
        })?;
        decode_fleet_audit_capsule_vector(out)
    }

    /// Requests a pure Scheme `CasPut` checkpoint effect for the current Fleet state.
    pub fn checkpoint(
        &mut self,
        cas_key: &str,
    ) -> Result<SchemeAtomicEffect, AtomicEffectAbiError> {
        let step = self.dispatch(FleetDispatchRequest {
            action_sym: "task-fleet-checkpoint",
            task_id: None,
            arg: Some(cas_key),
            receipts: &[],
            auto_archive: FleetAutoArchiveMode::Disabled,
        })?;
        step.effects
            .into_iter()
            .next()
            .ok_or_else(|| AtomicEffectAbiError("checkpoint produced no CasPut effect".to_owned()))
    }

    /// Pumps the live linked-AOT Scheme Fleet controller through Rust-executed atomic effect
    /// batches until Scheme emits zero further effects (quiescent fixed-point) or `max_rounds`
    /// is exhausted.
    pub fn pump_until_quiescent<F>(
        &mut self,
        initial_receipts: &[SchemeAtomicReceipt],
        auto_archive: FleetAutoArchiveMode,
        max_rounds: usize,
        execute_batch: F,
    ) -> Result<SchemeFleetQuiescentSummary, AtomicEffectAbiError>
    where
        F: FnMut(Vec<SchemeAtomicEffect>) -> Result<Vec<SchemeAtomicReceipt>, AtomicEffectAbiError>,
    {
        pump_fleet_rounds(
            initial_receipts,
            max_rounds,
            |receipts| {
                self.dispatch(FleetDispatchRequest {
                    action_sym: "task-fleet-step",
                    task_id: None,
                    arg: None,
                    receipts,
                    auto_archive,
                })
            },
            execute_batch,
        )
    }
}

fn encode_fleet_dispatch_vector<'vm>(
    rt: &'vm GerbilRuntime,
    ctrl: &RootedSchemeObject<'_>,
    request: &FleetDispatchRequest<'_>,
) -> Result<RootedSchemeObject<'vm>, AtomicEffectAbiError> {
    let task_obj = match request.task_id {
        Some(t) => txt(rt, t.as_str())?,
        None => rt
            .scalar_object(SchemeScalar::Boolean(false))
            .map_err(|e| AtomicEffectAbiError(format!("alloc false: {e}")))?,
    };
    let arg_obj = match request.arg {
        Some(a) => txt(rt, a)?,
        None => rt
            .scalar_object(SchemeScalar::Boolean(false))
            .map_err(|e| AtomicEffectAbiError(format!("alloc false: {e}")))?,
    };
    let rcpt_objs = request
        .receipts
        .iter()
        .map(|rcpt| encode_scheme_atomic_receipt_vector(rt, rcpt))
        .collect::<Result<Vec<_>, _>>()?;
    let rcpts_vec = vec_obj(rt, &rcpt_objs)?;
    let auto_obj = rt
        .scalar_object(SchemeScalar::Boolean(request.auto_archive.is_enabled()))
        .map_err(|e| AtomicEffectAbiError(format!("alloc bool: {e}")))?;
    let action_obj = sym(rt, request.action_sym)?;
    rt.collection_from_objects(
        CollectionKind::Vector,
        &[
            ctrl,
            &action_obj,
            &task_obj,
            &arg_obj,
            &rcpts_vec,
            &auto_obj,
        ],
    )
    .map(|c| c.into_object())
    .map_err(|e| AtomicEffectAbiError(format!("construct dispatch vector: {e}")))
}

fn pump_fleet_rounds<D, F>(
    initial_receipts: &[SchemeAtomicReceipt],
    max_rounds: usize,
    mut dispatch_step: D,
    mut execute_batch: F,
) -> Result<SchemeFleetQuiescentSummary, AtomicEffectAbiError>
where
    D: FnMut(&[SchemeAtomicReceipt]) -> Result<SchemeFleetDispatchStep, AtomicEffectAbiError>,
    F: FnMut(Vec<SchemeAtomicEffect>) -> Result<Vec<SchemeAtomicReceipt>, AtomicEffectAbiError>,
{
    if max_rounds == 0 {
        return Err(AtomicEffectAbiError(
            "max_rounds must be >= 1 for pump_until_quiescent".to_owned(),
        ));
    }
    let outcome = (1..=max_rounds).try_fold(
        (0usize, initial_receipts.to_vec()),
        |(total_effects_executed, pending_receipts), round| match dispatch_step(&pending_receipts) {
            Err(err) => ControlFlow::Break(Err(err)),
            Ok(step) if step.effects.is_empty() => {
                ControlFlow::Break(Ok(SchemeFleetQuiescentSummary {
                    rounds: round,
                    total_effects_executed,
                    final_step: step,
                }))
            }
            Ok(step) => {
                let next_total = total_effects_executed + step.effects.len();
                match execute_batch(step.effects) {
                    Ok(next_receipts) => ControlFlow::Continue((next_total, next_receipts)),
                    Err(err) => ControlFlow::Break(Err(err)),
                }
            }
        },
    );
    match outcome {
        ControlFlow::Break(result) => result,
        ControlFlow::Continue(_) => Err(AtomicEffectAbiError(format!(
            "fleet pump exceeded max_rounds ({max_rounds}) without reaching quiescence"
        ))),
    }
}
