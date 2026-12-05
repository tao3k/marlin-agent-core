// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed Rust mirror types for Scheme `AtomicEffect` and `AtomicReceipt` records.

use std::fmt;

use gerbil_scheme::{
    CollectionKind, GerbilRuntime, IdentifierKind, RootedSchemeObject, SchemeScalar,
};
#[cfg(feature = "external-program")]
use gerbil_scheme::{IdentifierBuffer, ObjectKind};
use marlin_agent_protocol::ModelGatewayRequest;

use crate::scheme_types::{
    GerbilSchemeAbiSymbol, GerbilSchemeCAbiContract, GerbilSchemeCAbiId,
    GerbilSchemeCAbiReadinessPlan,
};

/// Native ABI identifier for `scheme/c-abi/graph-engine.ss` atomic-effect & Fleet controller symbols.
pub const MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_ID: &str =
    "marlin.agent.graph-engine.atomic-fleet-projection";

/// Native ABI version for `scheme/c-abi/graph-engine.ss` atomic-effect & Fleet controller symbols.
pub const MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_VERSION: u32 = 1;

/// Linked C-ABI symbol for single-actor driver step.
pub const MARLIN_GRAPH_ENGINE_STEP_DRIVER_SYMBOL: &str = "marlin_graph_engine_step_driver_vector";

/// Linked C-ABI symbol for multi-actor Fleet step.
pub const MARLIN_GRAPH_ENGINE_STEP_FLEET_SYMBOL: &str = "marlin_graph_engine_step_fleet_vector";

/// Linked C-ABI symbol opening a live `FleetWorkbenchController.`.
pub const MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_OPEN_SYMBOL: &str =
    "marlin_graph_engine_fleet_controller_open_vector";

/// Linked C-ABI symbol dispatching a declarative TUI `scheme-action` on `FleetWorkbenchController.`.
pub const MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_DISPATCH_SYMBOL: &str =
    "marlin_graph_engine_fleet_controller_dispatch_vector";

/// Linked C-ABI symbol projecting a non-authorizing `FleetAuditCapsule.` vector.
pub const MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_AUDIT_CAPSULE_SYMBOL: &str =
    "marlin_graph_engine_fleet_controller_audit_capsule_vector";

/// Native AOT C-ABI contract for the 5 atomic-effect & Fleet controller symbols in
/// `scheme/c-abi/graph-engine.ss`.
pub fn marlin_graph_engine_atomic_fleet_abi_contract() -> GerbilSchemeCAbiContract {
    GerbilSchemeCAbiContract::new(
        GerbilSchemeCAbiId::new(MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_ID),
        MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_VERSION,
    )
    .with_exported_symbols([
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_STEP_DRIVER_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_STEP_FLEET_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_OPEN_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_DISPATCH_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_AUDIT_CAPSULE_SYMBOL),
    ])
}

/// Readiness plan verified before invoking the 5 linked atomic-effect & Fleet controller symbols.
pub fn marlin_graph_engine_atomic_fleet_readiness_plan() -> GerbilSchemeCAbiReadinessPlan {
    GerbilSchemeCAbiReadinessPlan::new(
        GerbilSchemeCAbiId::new(MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_ID),
        MARLIN_GRAPH_ENGINE_ATOMIC_FLEET_ABI_VERSION,
    )
    .with_exported_symbols([
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_STEP_DRIVER_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_STEP_FLEET_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_OPEN_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_DISPATCH_SYMBOL),
        GerbilSchemeAbiSymbol::new(MARLIN_GRAPH_ENGINE_FLEET_CONTROLLER_AUDIT_CAPSULE_SYMBOL),
    ])
}

/// Error decoding or encoding rooted Gambit vectors at the atomic-effect C-ABI boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AtomicEffectAbiError(pub String);

impl fmt::Display for AtomicEffectAbiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AtomicEffectAbiError {}

/// Typed payload for a Scheme-emitted `cas-get` atomic effect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SchemeCasGetEffect {
    pub effect_id: String,
    pub key: String,
}

/// Typed payload for a Scheme-emitted `cas-put` atomic effect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SchemeCasPutEffect {
    pub effect_id: String,
    pub key: String,
    pub bytes: Vec<u8>,
}

/// Typed task identifier passed to a Scheme fleet controller dispatch call.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct FleetTaskId(String);

impl FleetTaskId {
    /// Creates a new [`FleetTaskId`].
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Returns the underlying task identifier string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for FleetTaskId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for FleetTaskId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// Controls whether Scheme automatically archives settled tasks after a fleet step.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FleetAutoArchiveMode {
    #[default]
    Disabled,
    Enabled,
}

impl FleetAutoArchiveMode {
    /// Returns `true` when auto-archiving is enabled.
    pub const fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

/// Wire-decoded 4-primitive atomic effect emitted by Scheme.
#[derive(Clone, Debug, PartialEq)]
pub enum SchemeAtomicEffect {
    LlmComplete {
        effect_id: String,
        request: ModelGatewayRequest,
    },
    CasGet(SchemeCasGetEffect),
    CasPut(SchemeCasPutEffect),
    SandboxRun {
        effect_id: String,
        program: String,
        args: Vec<String>,
        cwd: Option<String>,
    },
}

/// Raw substrate receipt encoded back into a rooted Gambit vector for Scheme.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SchemeAtomicReceipt {
    LlmCompleted {
        effect_id: String,
        content: String,
    },
    CasHit {
        effect_id: String,
        bytes: Vec<u8>,
    },
    CasMiss(String),
    CasStored(String),
    SandboxExited {
        effect_id: String,
        exit_code: i32,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
    EffectError {
        effect_id: String,
        message: String,
    },
}

/// Decoded non-authorizing `FleetAuditCapsule.` summary projected from Scheme.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FleetAuditCapsuleProjection {
    pub active_actor_count: usize,
    pub archived_actor_count: usize,
    pub peek_count: usize,
    pub total_active_defeaters: usize,
    pub total_human_inbox_items: usize,
    pub favored_path_collapsed: bool,
    pub authenticates_evidence: bool,
    pub authorizes_effect: bool,
}

#[cfg(feature = "external-program")]
pub(super) fn read_sym(obj: RootedSchemeObject<'_>) -> Result<String, AtomicEffectAbiError> {
    let kind = obj
        .as_ref()
        .kind()
        .map_err(|e| AtomicEffectAbiError(format!("read symbol kind: {e}")))?;
    if kind != ObjectKind::Symbol {
        return Err(AtomicEffectAbiError(format!(
            "expected symbol, got {kind:?}"
        )));
    }
    let mut buf = IdentifierBuffer::default();
    obj.as_ref()
        .copy_identifier_names(&mut buf)
        .map_err(|e| AtomicEffectAbiError(format!("copy symbol name: {e}")))?;
    match buf.get(0) {
        Some((IdentifierKind::Symbol, name)) => Ok(name.to_owned()),
        other => Err(AtomicEffectAbiError(format!(
            "unexpected identifier entry: {other:?}"
        ))),
    }
}

#[cfg(feature = "external-program")]
pub(super) fn read_str(obj: RootedSchemeObject<'_>) -> Result<String, AtomicEffectAbiError> {
    obj.into_string()
        .map_err(|e| AtomicEffectAbiError(format!("expected string: {e}")))?
        .to_string()
        .into_result()
        .map_err(|e| AtomicEffectAbiError(format!("decode utf-8 string: {e}")))
}

#[cfg(feature = "external-program")]
pub(super) fn read_opt_str(
    obj: RootedSchemeObject<'_>,
) -> Result<Option<String>, AtomicEffectAbiError> {
    match obj
        .as_ref()
        .kind()
        .map_err(|e| AtomicEffectAbiError(format!("read opt string kind: {e}")))?
    {
        ObjectKind::String => Ok(Some(read_str(obj)?)),
        _ => Ok(None),
    }
}

#[cfg(feature = "external-program")]
pub(super) fn read_nonneg_usize(
    obj: RootedSchemeObject<'_>,
) -> Result<usize, AtomicEffectAbiError> {
    match obj
        .as_ref()
        .scalar()
        .map_err(|e| AtomicEffectAbiError(format!("read fixnum: {e}")))?
    {
        SchemeScalar::Fixnum(n) if n >= 0 => Ok(n as usize),
        other => Err(AtomicEffectAbiError(format!(
            "expected non-negative fixnum, got {other:?}"
        ))),
    }
}

#[cfg(feature = "external-program")]
pub(super) fn read_bool(obj: RootedSchemeObject<'_>) -> Result<bool, AtomicEffectAbiError> {
    match obj
        .as_ref()
        .scalar()
        .map_err(|e| AtomicEffectAbiError(format!("read boolean: {e}")))?
    {
        SchemeScalar::Boolean(b) => Ok(b),
        other => Err(AtomicEffectAbiError(format!(
            "expected boolean, got {other:?}"
        ))),
    }
}

pub(super) fn vec_obj<'vm>(
    rt: &'vm GerbilRuntime,
    items: &[RootedSchemeObject<'vm>],
) -> Result<RootedSchemeObject<'vm>, AtomicEffectAbiError> {
    let refs: Vec<&RootedSchemeObject<'vm>> = items.iter().collect();
    rt.collection_from_objects(CollectionKind::Vector, &refs)
        .map(|c| c.into_object())
        .map_err(|e| AtomicEffectAbiError(format!("construct vector: {e}")))
}

pub(super) fn sym<'vm>(
    rt: &'vm GerbilRuntime,
    name: &str,
) -> Result<RootedSchemeObject<'vm>, AtomicEffectAbiError> {
    rt.intern_identifier(IdentifierKind::Symbol, name)
        .map_err(|e| AtomicEffectAbiError(format!("intern symbol {name}: {e}")))
}

pub(super) fn txt<'vm>(
    rt: &'vm GerbilRuntime,
    s: &str,
) -> Result<RootedSchemeObject<'vm>, AtomicEffectAbiError> {
    rt.string_from_utf8(s)
        .map(|v| v.into_object())
        .map_err(|e| AtomicEffectAbiError(format!("allocate string: {e}")))
}

pub(super) fn fx<'vm>(
    rt: &'vm GerbilRuntime,
    n: isize,
) -> Result<RootedSchemeObject<'vm>, AtomicEffectAbiError> {
    rt.scalar_object(SchemeScalar::Fixnum(n))
        .map_err(|e| AtomicEffectAbiError(format!("allocate fixnum: {e}")))
}
