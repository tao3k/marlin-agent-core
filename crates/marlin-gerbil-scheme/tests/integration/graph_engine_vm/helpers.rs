// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::sync::Arc;
use std::time::Duration;

use gerbil_scheme::{
    CollectionKind, GerbilRuntime, IdentifierBuffer, IdentifierKind, ObjectKind,
    RootedSchemeObject, SchemeScalar,
};
use marlin_agent_app_server::{BoundedTokioSandboxRunner, CompositeAtomicEffectExecutor};
use marlin_agent_protocol::{
    ModelGateway, ModelGatewayCompletionChoice, ModelGatewayCompletionResponse, ModelGatewayFuture,
    ModelGatewayRequest, ModelGatewayResult, assistant_gateway_message,
};
use marlin_agent_runtime::{
    AtomicEffect, AtomicEffectReceipt, CasGetEffectPayload, CasPutEffectPayload,
    EffectErrorReceiptPayload, LlmCompleteEffectPayload, SandboxRunEffectPayload,
};
use marlin_gerbil_scheme::{
    SchemeAtomicEffect, SchemeAtomicReceipt, decode_scheme_atomic_effect_vector,
    encode_scheme_atomic_receipt_vector,
};

pub(super) fn vec_obj<'vm>(
    runtime: &'vm GerbilRuntime,
    items: &[RootedSchemeObject<'vm>],
) -> RootedSchemeObject<'vm> {
    let refs: Vec<&RootedSchemeObject<'vm>> = items.iter().collect();
    runtime
        .collection_from_objects(CollectionKind::Vector, &refs)
        .unwrap()
        .into_object()
}

pub(super) fn sym<'vm>(runtime: &'vm GerbilRuntime, name: &str) -> RootedSchemeObject<'vm> {
    runtime
        .intern_identifier(IdentifierKind::Symbol, name)
        .unwrap()
}

pub(super) fn txt<'vm>(runtime: &'vm GerbilRuntime, text: &str) -> RootedSchemeObject<'vm> {
    runtime.string_from_utf8(text).unwrap().into_object()
}

pub(super) fn fx<'vm>(runtime: &'vm GerbilRuntime, n: isize) -> RootedSchemeObject<'vm> {
    runtime.scalar_object(SchemeScalar::Fixnum(n)).unwrap()
}

pub(super) fn flag<'vm>(runtime: &'vm GerbilRuntime, b: bool) -> RootedSchemeObject<'vm> {
    runtime.scalar_object(SchemeScalar::Boolean(b)).unwrap()
}

pub(super) fn read_sym(obj: RootedSchemeObject<'_>) -> String {
    assert_eq!(obj.as_ref().kind().unwrap(), ObjectKind::Symbol);
    let mut buf = IdentifierBuffer::default();
    obj.as_ref().copy_identifier_names(&mut buf).unwrap();
    let (IdentifierKind::Symbol, name) = buf.get(0).unwrap() else {
        panic!("expected symbol");
    };
    name.to_owned()
}

pub(super) fn read_str(obj: RootedSchemeObject<'_>) -> String {
    obj.into_string()
        .unwrap()
        .to_string()
        .into_result()
        .unwrap()
}

pub(super) fn read_fx(obj: RootedSchemeObject<'_>) -> isize {
    match obj.as_ref().scalar().unwrap() {
        SchemeScalar::Fixnum(n) => n,
        other => panic!("expected fixnum, got {other:?}"),
    }
}

pub(super) fn decode_effect(obj: RootedSchemeObject<'_>) -> AtomicEffect {
    match decode_scheme_atomic_effect_vector(obj).expect("decode Scheme atomic effect vector") {
        SchemeAtomicEffect::CasGet(payload) => AtomicEffect::CasGet(CasGetEffectPayload {
            effect_id: payload.effect_id,
            key: payload.key,
        }),
        SchemeAtomicEffect::CasPut(payload) => AtomicEffect::CasPut(CasPutEffectPayload {
            effect_id: payload.effect_id,
            key: payload.key,
            bytes: payload.bytes,
        }),
        SchemeAtomicEffect::LlmComplete { effect_id, request } => {
            AtomicEffect::LlmComplete(LlmCompleteEffectPayload { effect_id, request })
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
    }
}

pub(super) fn encode_receipt<'vm>(
    rt: &'vm GerbilRuntime,
    receipt: &AtomicEffectReceipt,
) -> RootedSchemeObject<'vm> {
    let wire = match receipt {
        AtomicEffectReceipt::CasHit(p) => SchemeAtomicReceipt::CasHit {
            effect_id: p.effect_id.clone(),
            bytes: p.bytes.clone(),
        },
        AtomicEffectReceipt::CasMiss(id) => SchemeAtomicReceipt::CasMiss(id.clone()),
        AtomicEffectReceipt::CasStored(id) => SchemeAtomicReceipt::CasStored(id.clone()),
        AtomicEffectReceipt::LlmCompleted(p) => SchemeAtomicReceipt::LlmCompleted {
            effect_id: p.effect_id.clone(),
            content: p.content.clone(),
        },
        AtomicEffectReceipt::SandboxExited(p) => SchemeAtomicReceipt::SandboxExited {
            effect_id: p.effect_id.clone(),
            exit_code: p.exit_code,
            stdout: p.stdout.clone(),
            stderr: p.stderr.clone(),
        },
        AtomicEffectReceipt::EffectError(EffectErrorReceiptPayload { effect_id, message }) => {
            SchemeAtomicReceipt::EffectError {
                effect_id: effect_id.clone(),
                message: message.clone(),
            }
        }
    };
    encode_scheme_atomic_receipt_vector(rt, &wire).expect("encode Scheme receipt vector")
}

pub(super) struct VmEchoModelGateway;

impl ModelGateway for VmEchoModelGateway {
    fn complete(
        &self,
        request: ModelGatewayRequest,
    ) -> ModelGatewayFuture<ModelGatewayResult<ModelGatewayCompletionResponse>> {
        let tail = request
            .messages()
            .last()
            .map(|m| m.content.clone())
            .unwrap_or_default();
        Box::pin(async move {
            Ok(ModelGatewayCompletionResponse::new(
                "turso-vm-resp",
                "gpt-marlin-turso",
                vec![ModelGatewayCompletionChoice::new(
                    0,
                    assistant_gateway_message(format!("turso-llm:{tail}")),
                    None,
                )],
            ))
        })
    }
}

pub(super) type ProdTursoExecutor = CompositeAtomicEffectExecutor<
    marlin_agent_storage::TursoAgentStorage,
    VmEchoModelGateway,
    BoundedTokioSandboxRunner,
>;

pub(super) fn make_prod_turso_executor(
    storage: marlin_agent_storage::TursoAgentStorage,
) -> Arc<ProdTursoExecutor> {
    Arc::new(
        CompositeAtomicEffectExecutor::new(marlin_agent_app_server::CompositeAtomicEffectConfig {
            storage,
            gateway: VmEchoModelGateway,
            project_id: marlin_agent_storage::ProjectId::new("proj-vm-turso").unwrap(),
            session_id: marlin_agent_storage::SessionId::new("vm-turso-pump").unwrap(),
            agent_id: marlin_agent_storage::AgentId::new("gerbil-vm-agent").unwrap(),
        })
        .with_sandbox(BoundedTokioSandboxRunner::new(
            Duration::from_secs(5),
            16 * 1024,
        )),
    )
}
