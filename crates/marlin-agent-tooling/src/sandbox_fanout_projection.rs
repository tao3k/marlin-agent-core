// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thin rooted Scheme-to-Rust C-ABI decoder for `(agent-tooling +sandbox)`
//! fan-out dispatches (RFC 40.186; zero JSON in Scheme, zero duplicated policy).

use std::fmt::Display;

use gerbil_scheme::{
    CollectionKind, GerbilRuntime, IdentifierBuffer, IdentifierKind, ObjectKind,
    RootedSchemeObject, SchemeScalar,
};
use marlin_agent_protocol::{
    SANDBOX_FANOUT_ADMISSION_SCHEMA_ID, SandboxClosureDigest, SandboxFanoutDispatch,
    SandboxFanoutPlanId, SandboxScheduleMode, SandboxWorkerEffectSpec, SubAgentWorkerId,
};

use crate::ToolingProjectionError;

fn native<T>(result: Result<T, impl Display>) -> Result<T, ToolingProjectionError> {
    result.map_err(|error| ToolingProjectionError::Native(error.to_string()))
}

fn decode_symbol(value: RootedSchemeObject<'_>) -> Result<String, ToolingProjectionError> {
    if native(value.as_ref().kind())? != ObjectKind::Symbol {
        return Err(ToolingProjectionError::Invalid("expected symbol"));
    }
    let mut buffer = IdentifierBuffer::default();
    native(value.as_ref().copy_identifier_names(&mut buffer))?;
    let Some((IdentifierKind::Symbol, name)) = buffer.get(0) else {
        return Err(ToolingProjectionError::Invalid("invalid symbol"));
    };
    if buffer.len() != 1 || name.is_empty() || name.len() > 128 {
        return Err(ToolingProjectionError::Invalid("symbol length"));
    }
    Ok(name.to_owned())
}

fn decode_string(value: RootedSchemeObject<'_>) -> Result<String, ToolingProjectionError> {
    let s = native(value.into_string())?;
    if native(s.len().into_result())? > 4096 {
        return Err(ToolingProjectionError::Invalid("string length exceeded"));
    }
    native(s.to_string().into_result())
}

fn decode_nonneg_int(value: RootedSchemeObject<'_>) -> Result<u64, ToolingProjectionError> {
    match native(value.as_ref().scalar())? {
        SchemeScalar::Fixnum(v) if v >= 0 => Ok(v as u64),
        _ => Err(ToolingProjectionError::Invalid("expected non-negative integer")),
    }
}

fn decode_optional_u32(value: RootedSchemeObject<'_>) -> Result<Option<u32>, ToolingProjectionError> {
    match native(value.as_ref().scalar())? {
        SchemeScalar::Boolean(false) => Ok(None),
        SchemeScalar::Fixnum(v) if v >= 0 => u32::try_from(v)
            .map(Some)
            .map_err(|_| ToolingProjectionError::Invalid("cpu_pin_core out of range")),
        _ => Err(ToolingProjectionError::Invalid("expected #f or non-negative integer")),
    }
}

fn decode_string_vector(value: RootedSchemeObject<'_>) -> Result<Vec<String>, ToolingProjectionError> {
    let vec = native(value.into_collection(CollectionKind::Vector))?;
    let len = vec.len();
    let mut out = Vec::with_capacity(len);
    for idx in 0..len {
        out.push(decode_string(native(vec.element(idx))?)?);
    }
    Ok(out)
}

fn decode_worker(value: RootedSchemeObject<'_>) -> Result<SandboxWorkerEffectSpec, ToolingProjectionError> {
    let tuple = native(value.into_collection(CollectionKind::Vector))?;
    if tuple.len() != 13 {
        return Err(ToolingProjectionError::Invalid(
            "sandbox worker projection must have 13 elements",
        ));
    }
    let scenario_id = decode_string(native(tuple.element(0))?)?;
    let worker_id = SubAgentWorkerId::new(decode_string(native(tuple.element(1))?)?)
        .map_err(|_| ToolingProjectionError::Invalid("invalid worker_id"))?;
    let command = decode_string(native(tuple.element(2))?)?;
    let args = decode_string_vector(native(tuple.element(3))?)?;
    let scratch_dir = decode_string(native(tuple.element(4))?)?;
    let timeout_ms = decode_nonneg_int(native(tuple.element(9))?)?;
    let cpu_pin_core = decode_optional_u32(native(tuple.element(11))?)?;
    Ok(SandboxWorkerEffectSpec {
        scenario_id,
        worker_id,
        command,
        args,
        scratch_dir,
        timeout_ms,
        cpu_pin_core,
    })
}

/// Decodes a rooted Scheme fan-out admission vector emitted by Scheme's
/// `marlin_sandbox_fanout_project` into a thin Rust [`SandboxFanoutDispatch`].
pub fn decode_sandbox_fanout_dispatch(
    value: RootedSchemeObject<'_>,
    base_prefix_tokens: u64,
) -> Result<SandboxFanoutDispatch, ToolingProjectionError> {
    let tuple = native(value.into_collection(CollectionKind::Vector))?;
    if tuple.len() != 16 {
        return Err(ToolingProjectionError::Invalid(
            "sandbox fanout envelope projection must have 16 elements",
        ));
    }
    if decode_symbol(native(tuple.element(0))?)? != SANDBOX_FANOUT_ADMISSION_SCHEMA_ID {
        return Err(ToolingProjectionError::Invalid("unexpected sandbox fanout schema"));
    }
    let plan_id = SandboxFanoutPlanId::new(decode_string(native(tuple.element(1))?)?)
        .map_err(|_| ToolingProjectionError::Invalid("invalid plan_id"))?;
    let closure_digest = SandboxClosureDigest::new(decode_string(native(tuple.element(2))?)?)
        .map_err(|_| ToolingProjectionError::Invalid("invalid closure_digest"))?;
    let schedule_mode = match decode_symbol(native(tuple.element(4))?)?.as_str() {
        "parallel-matrix" => SandboxScheduleMode::ParallelMatrix,
        "serialized-pinned" => SandboxScheduleMode::SerializedPinned,
        _ => return Err(ToolingProjectionError::Invalid("unknown schedule mode")),
    };
    let max_concurrency = usize::try_from(decode_nonneg_int(native(tuple.element(5))?)?)
        .map_err(|_| ToolingProjectionError::Invalid("max_concurrency overflow"))?;
    let kv_prefix_digest = decode_string(native(tuple.element(10))?)?;
    let acl_epoch = decode_nonneg_int(native(tuple.element(11))?)?;

    let workers_vec = native(native(tuple.element(15))?.into_collection(CollectionKind::Vector))?;
    let worker_len = workers_vec.len();
    let mut workers = Vec::with_capacity(worker_len);
    for idx in 0..worker_len {
        workers.push(decode_worker(native(workers_vec.element(idx))?)?);
    }

    Ok(SandboxFanoutDispatch {
        plan_id,
        closure_digest,
        kv_prefix_digest,
        acl_epoch,
        schedule_mode,
        max_concurrency,
        base_prefix_tokens,
        workers,
    })
}

/// Calls a linked Scheme `marlin_sandbox_fanout_project` entry point with a
/// rooted plan handle and decodes the resulting Scheme vector.
///
/// # Safety
/// `entry` must be a valid Gambit `c-define` symbol obeying `marlin-rooted-call`.
pub unsafe fn project_sandbox_fanout_linked(
    runtime: &GerbilRuntime,
    plan_root: &RootedSchemeObject<'_>,
    base_prefix_tokens: u64,
    entry: unsafe extern "C" fn(i64) -> i64,
) -> Result<SandboxFanoutDispatch, ToolingProjectionError> {
    let procedure = native(unsafe { runtime.bind_object_export(entry) })?;
    decode_sandbox_fanout_dispatch(
        native(procedure.call(plan_root).into_result())?,
        base_prefix_tokens,
    )
}
