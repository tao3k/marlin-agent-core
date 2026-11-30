// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Scheme/Rust vector codec for atomic effects, receipts, and fleet dispatch outputs.

#[cfg(feature = "external-program")]
use gerbil_scheme::CollectionKind;
use gerbil_scheme::{GerbilRuntime, RootedSchemeObject};
use marlin_agent_protocol::{
    ModelEndpoint, ModelGatewayRequest, system_gateway_message, user_gateway_message,
};

use super::types::{
    AtomicEffectAbiError, FleetAuditCapsuleProjection, SchemeAtomicEffect, SchemeAtomicReceipt,
    SchemeCasGetEffect, SchemeCasPutEffect, fx, sym, txt, vec_obj,
};
#[cfg(feature = "external-program")]
use super::types::{read_bool, read_nonneg_usize, read_opt_str, read_str, read_sym};

/// Decodes one Scheme-emitted rooted atomic-effect vector into `SchemeAtomicEffect`.
pub fn decode_scheme_atomic_effect_vector(
    obj: RootedSchemeObject<'_>,
) -> Result<SchemeAtomicEffect, AtomicEffectAbiError> {
    #[cfg(not(feature = "external-program"))]
    {
        decode_scheme_atomic_effect_vector_dynamic(obj)
    }
    #[cfg(feature = "external-program")]
    {
        decode_scheme_atomic_effect_vector_external(obj)
    }
}

#[cfg(not(feature = "external-program"))]
fn decode_scheme_atomic_effect_vector_dynamic(
    obj: RootedSchemeObject<'_>,
) -> Result<SchemeAtomicEffect, AtomicEffectAbiError> {
    use crate::scheme_types::GerbilSchemeValue;

    let raw = GerbilSchemeValue::from_rooted_object(obj)
        .map_err(|e| AtomicEffectAbiError(format!("project atomic effect vector: {e}")))?;
    let GerbilSchemeValue::Vector(items) = raw else {
        return Err(AtomicEffectAbiError(
            "atomic effect must be vector".to_owned(),
        ));
    };
    let text_slot = |idx: usize, label: &str| -> Result<String, AtomicEffectAbiError> {
        match items.get(idx) {
            Some(GerbilSchemeValue::Text(s)) => Ok(s.clone()),
            _ => Err(AtomicEffectAbiError(format!("missing or invalid {label}"))),
        }
    };
    let kind = text_slot(0, "effect kind")?;
    let effect_id = text_slot(1, "effect id")?;
    match kind.as_str() {
        "cas-get" => Ok(SchemeAtomicEffect::CasGet(SchemeCasGetEffect {
            effect_id,
            key: text_slot(2, "cas-get key")?,
        })),
        "cas-put" => Ok(SchemeAtomicEffect::CasPut(SchemeCasPutEffect {
            effect_id,
            key: text_slot(2, "cas-put key")?,
            bytes: text_slot(3, "cas-put payload")?.into_bytes(),
        })),
        "llm-complete" => {
            let endpoint_raw = text_slot(2, "llm endpoint")?;
            let (prov, model) = endpoint_raw
                .split_once('/')
                .unwrap_or(("openai", endpoint_raw.as_str()));
            let Some(GerbilSchemeValue::Vector(msgs_vec)) = items.get(3) else {
                return Err(AtomicEffectAbiError(
                    "llm messages must be vector".to_owned(),
                ));
            };
            let mut messages = Vec::with_capacity(msgs_vec.len());
            for (i, pair) in msgs_vec.iter().enumerate() {
                let GerbilSchemeValue::Vector(slots) = pair else {
                    return Err(AtomicEffectAbiError(format!("message[{i}] must be vector")));
                };
                let (Some(GerbilSchemeValue::Text(role)), Some(GerbilSchemeValue::Text(body))) =
                    (slots.first(), slots.get(1))
                else {
                    return Err(AtomicEffectAbiError(format!(
                        "message[{i}] must be #(role body)"
                    )));
                };
                messages.push(if role == "system" {
                    system_gateway_message(body.clone())
                } else {
                    user_gateway_message(body.clone())
                });
            }
            Ok(SchemeAtomicEffect::LlmComplete {
                effect_id,
                request: ModelGatewayRequest::new(ModelEndpoint::new(prov, model), messages),
            })
        }
        "sandbox-run" => {
            let program = text_slot(2, "sandbox program")?;
            let Some(GerbilSchemeValue::Vector(args_vec)) = items.get(3) else {
                return Err(AtomicEffectAbiError(
                    "sandbox args must be vector".to_owned(),
                ));
            };
            let mut args = Vec::with_capacity(args_vec.len());
            for (i, slot) in args_vec.iter().enumerate() {
                let GerbilSchemeValue::Text(arg) = slot else {
                    return Err(AtomicEffectAbiError(format!(
                        "sandbox arg[{i}] must be string"
                    )));
                };
                args.push(arg.clone());
            }
            let cwd = match items.get(4) {
                Some(GerbilSchemeValue::Text(s)) => Some(s.clone()),
                Some(_) => None,
                None => {
                    return Err(AtomicEffectAbiError("missing sandbox cwd".to_owned()));
                }
            };
            Ok(SchemeAtomicEffect::SandboxRun {
                effect_id,
                program,
                args,
                cwd,
            })
        }
        other => Err(AtomicEffectAbiError(format!(
            "unsupported atomic effect kind `{other}`"
        ))),
    }
}

#[cfg(feature = "external-program")]
fn decode_scheme_atomic_effect_vector_external(
    obj: RootedSchemeObject<'_>,
) -> Result<SchemeAtomicEffect, AtomicEffectAbiError> {
    let v = obj
        .into_collection(CollectionKind::Vector)
        .map_err(|e| AtomicEffectAbiError(format!("atomic effect must be vector: {e}")))?;
    let kind = read_sym(
        v.element(0)
            .map_err(|e| AtomicEffectAbiError(format!("missing effect kind: {e}")))?,
    )?;
    let effect_id = read_str(
        v.element(1)
            .map_err(|e| AtomicEffectAbiError(format!("missing effect id: {e}")))?,
    )?;
    match kind.as_str() {
        "cas-get" => Ok(SchemeAtomicEffect::CasGet(SchemeCasGetEffect {
            effect_id,
            key: read_str(
                v.element(2)
                    .map_err(|e| AtomicEffectAbiError(format!("missing cas-get key: {e}")))?,
            )?,
        })),
        "cas-put" => Ok(SchemeAtomicEffect::CasPut(SchemeCasPutEffect {
            effect_id,
            key: read_str(
                v.element(2)
                    .map_err(|e| AtomicEffectAbiError(format!("missing cas-put key: {e}")))?,
            )?,
            bytes: read_str(
                v.element(3)
                    .map_err(|e| AtomicEffectAbiError(format!("missing cas-put payload: {e}")))?,
            )?
            .into_bytes(),
        })),
        "llm-complete" => {
            let endpoint_raw = read_str(
                v.element(2)
                    .map_err(|e| AtomicEffectAbiError(format!("missing llm endpoint: {e}")))?,
            )?;
            let (prov, model) = endpoint_raw
                .split_once('/')
                .unwrap_or(("openai", endpoint_raw.as_str()));
            let msgs_vec = v
                .element(3)
                .map_err(|e| AtomicEffectAbiError(format!("missing llm messages: {e}")))?
                .into_collection(CollectionKind::Vector)
                .map_err(|e| AtomicEffectAbiError(format!("llm messages must be vector: {e}")))?;
            let mut messages = Vec::with_capacity(msgs_vec.len());
            for i in 0..msgs_vec.len() {
                let pair = msgs_vec
                    .element(i)
                    .map_err(|e| AtomicEffectAbiError(format!("message[{i}]: {e}")))?
                    .into_collection(CollectionKind::Vector)
                    .map_err(|e| AtomicEffectAbiError(format!("message[{i}] vector: {e}")))?;
                let role = read_sym(
                    pair.element(0)
                        .map_err(|e| AtomicEffectAbiError(format!("message[{i}].role: {e}")))?,
                )?;
                let body = read_str(
                    pair.element(1)
                        .map_err(|e| AtomicEffectAbiError(format!("message[{i}].body: {e}")))?,
                )?;
                messages.push(if role == "system" {
                    system_gateway_message(body)
                } else {
                    user_gateway_message(body)
                });
            }
            Ok(SchemeAtomicEffect::LlmComplete {
                effect_id,
                request: ModelGatewayRequest::new(ModelEndpoint::new(prov, model), messages),
            })
        }
        "sandbox-run" => {
            let program = read_str(
                v.element(2)
                    .map_err(|e| AtomicEffectAbiError(format!("missing sandbox program: {e}")))?,
            )?;
            let args_vec = v
                .element(3)
                .map_err(|e| AtomicEffectAbiError(format!("missing sandbox args: {e}")))?
                .into_collection(CollectionKind::Vector)
                .map_err(|e| AtomicEffectAbiError(format!("sandbox args must be vector: {e}")))?;
            let mut args = Vec::with_capacity(args_vec.len());
            for i in 0..args_vec.len() {
                args.push(read_str(args_vec.element(i).map_err(|e| {
                    AtomicEffectAbiError(format!("sandbox arg[{i}]: {e}"))
                })?)?);
            }
            let cwd = read_opt_str(
                v.element(4)
                    .map_err(|e| AtomicEffectAbiError(format!("missing sandbox cwd: {e}")))?,
            )?;
            Ok(SchemeAtomicEffect::SandboxRun {
                effect_id,
                program,
                args,
                cwd,
            })
        }
        other => Err(AtomicEffectAbiError(format!(
            "unsupported atomic effect kind `{other}`"
        ))),
    }
}

/// Encodes one raw substrate `SchemeAtomicReceipt` into a rooted Gambit vector for Scheme.
pub fn encode_scheme_atomic_receipt_vector<'vm>(
    rt: &'vm GerbilRuntime,
    receipt: &SchemeAtomicReceipt,
) -> Result<RootedSchemeObject<'vm>, AtomicEffectAbiError> {
    match receipt {
        SchemeAtomicReceipt::CasHit { effect_id, bytes } => vec_obj(
            rt,
            &[
                sym(rt, "cas-hit")?,
                txt(rt, effect_id)?,
                txt(rt, &String::from_utf8_lossy(bytes))?,
            ],
        ),
        SchemeAtomicReceipt::CasMiss(id) => vec_obj(rt, &[sym(rt, "cas-miss")?, txt(rt, id)?]),
        SchemeAtomicReceipt::CasStored(id) => vec_obj(rt, &[sym(rt, "cas-stored")?, txt(rt, id)?]),
        SchemeAtomicReceipt::LlmCompleted { effect_id, content } => vec_obj(
            rt,
            &[
                sym(rt, "llm-completed")?,
                txt(rt, effect_id)?,
                txt(rt, content)?,
            ],
        ),
        SchemeAtomicReceipt::SandboxExited {
            effect_id,
            exit_code,
            stdout,
            stderr,
        } => vec_obj(
            rt,
            &[
                sym(rt, "sandbox-exited")?,
                txt(rt, effect_id)?,
                fx(rt, *exit_code as isize)?,
                txt(rt, &String::from_utf8_lossy(stdout))?,
                txt(rt, &String::from_utf8_lossy(stderr))?,
            ],
        ),
        SchemeAtomicReceipt::EffectError { effect_id, message } => vec_obj(
            rt,
            &[
                sym(rt, "effect-error")?,
                txt(rt, effect_id)?,
                txt(rt, message)?,
            ],
        ),
    }
}

/// Decodes an 8-slot rooted `FleetAuditCapsule.` vector from `marlin-fleet-workbench-controller-audit-capsule-vector`.
pub fn decode_fleet_audit_capsule_vector(
    obj: RootedSchemeObject<'_>,
) -> Result<FleetAuditCapsuleProjection, AtomicEffectAbiError> {
    #[cfg(not(feature = "external-program"))]
    {
        decode_fleet_audit_capsule_vector_dynamic(obj)
    }
    #[cfg(feature = "external-program")]
    {
        decode_fleet_audit_capsule_vector_external(obj)
    }
}

#[cfg(not(feature = "external-program"))]
fn decode_fleet_audit_capsule_vector_dynamic(
    obj: RootedSchemeObject<'_>,
) -> Result<FleetAuditCapsuleProjection, AtomicEffectAbiError> {
    let raw: (usize, usize, usize, usize, usize, bool, bool, bool) =
        crate::scheme_types::project_rooted_scheme_object(obj)
            .map_err(|e| AtomicEffectAbiError(format!("project 8-slot audit capsule: {e}")))?;
    Ok(FleetAuditCapsuleProjection {
        active_actor_count: raw.0,
        archived_actor_count: raw.1,
        peek_count: raw.2,
        total_active_defeaters: raw.3,
        total_human_inbox_items: raw.4,
        favored_path_collapsed: raw.5,
        authenticates_evidence: raw.6,
        authorizes_effect: raw.7,
    })
}

#[cfg(feature = "external-program")]
fn decode_fleet_audit_capsule_vector_external(
    obj: RootedSchemeObject<'_>,
) -> Result<FleetAuditCapsuleProjection, AtomicEffectAbiError> {
    let v = obj
        .into_collection(CollectionKind::Vector)
        .map_err(|e| AtomicEffectAbiError(format!("audit capsule must be vector: {e}")))?;
    if v.len() != 8 {
        return Err(AtomicEffectAbiError(format!(
            "expected 8-slot audit capsule vector, got {}",
            v.len()
        )));
    }
    Ok(FleetAuditCapsuleProjection {
        active_actor_count: read_nonneg_usize(v.element(0).unwrap())?,
        archived_actor_count: read_nonneg_usize(v.element(1).unwrap())?,
        peek_count: read_nonneg_usize(v.element(2).unwrap())?,
        total_active_defeaters: read_nonneg_usize(v.element(3).unwrap())?,
        total_human_inbox_items: read_nonneg_usize(v.element(4).unwrap())?,
        favored_path_collapsed: read_bool(v.element(5).unwrap())?,
        authenticates_evidence: read_bool(v.element(6).unwrap())?,
        authorizes_effect: read_bool(v.element(7).unwrap())?,
    })
}
