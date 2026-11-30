// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `governance_admission`.

use std::{collections::BTreeMap, sync::Arc};

use marlin_agent_kernel::{
    CedarContextValue, CedarEntityRef, CedarEvaluationDecision, CedarEvaluationRequest,
    CedarPolicyId, DerivationId, DerivedEffectCommitRequest, ExecutionCircuitBreaker,
    GOVERNANCE_ADMISSION_SCHEMA_VERSION, GovernanceAdmissionError, GovernanceAdmissionGate,
    GovernanceDurableCheckpoint, GovernanceProofDigest, GovernanceProofEnvelope,
    GovernanceProofEpoch, GovernedSubjectName, ResourceSideEffectRequest, SynthesizedCedarPolicy,
    ToolBudgetUnits, ToolExecutionLeaseId, ToolIfcContext, governance_sha256_bytes as sha256_bytes,
};

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

#[test]
fn sha256_matches_nist_fips_180_4_vectors() {
    assert_eq!(
        hex(&sha256_bytes(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hex(&sha256_bytes(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn durable_checkpoint_roundtrips_and_tampered_bytes_fail_closed() {
    let b1 = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(8)));
    let g1 = GovernanceAdmissionGate::new(b1);
    let d = |ch: char| {
        GovernanceProofDigest::new(format!(
            "sha256:{}",
            std::iter::repeat_n(ch, 64).collect::<String>()
        ))
        .unwrap()
    };
    let env = GovernanceProofEnvelope {
        schema_version: GOVERNANCE_ADMISSION_SCHEMA_VERSION,
        admitted: false,
        revocation_epoch: GovernanceProofEpoch::new(4).unwrap(),
        policy_revision: 7,
        assessment_digest: d('a'),
        taint_proof_digest: d('b'),
        fixpoint_proof_digest: d('c'),
        temporal_proof_digest: d('d'),
        invalidation_digest: d('e'),
        rejection_reasons: vec!["ascent-camel-taint-alert".to_owned()],
        fenced_actors: vec![GovernedSubjectName::new("agent-sub").unwrap()],
        blocked_tools: vec![GovernedSubjectName::new("os-shell").unwrap()],
        retracted_conclusions: vec![DerivationId::new("D-TOOL-EXEC").unwrap()],
        cedar_policies: vec![SynthesizedCedarPolicy {
            policy_id: CedarPolicyId::new("marlin.ascent.forbid.fenced.agent-sub").unwrap(),
            source: "forbid(principal == Marlin::Actor::\"agent-sub\", action, resource);"
                .to_owned(),
        }],
    };
    g1.synchronize_proof_envelope(&env).unwrap();
    let bytes = g1.export_durable_checkpoint_bytes().unwrap();

    // Fresh post-restart gate restores tripped latch, epochs, fences, retractions, Cedar rules!
    let b2 = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(8)));
    let g2 = GovernanceAdmissionGate::new(b2);
    let restored = g2.restore_durable_checkpoint_bytes(&bytes).unwrap();
    assert!(restored.breaker.tripped);
    assert_eq!(restored.revocation_epoch.get(), 4);
    assert_eq!(restored.policy_revision, 7);
    assert!(g2.is_actor_fenced(&GovernedSubjectName::new("agent-sub").unwrap()));
    assert!(g2.is_derivation_retracted(&DerivationId::new("D-TOOL-EXEC").unwrap()));
    assert_eq!(restored.cedar_policies.len(), 1);

    // Single-bit tamper in persisted checkpoint MUST fail closed & auto-trip breaker!
    let mut tampered = bytes.clone();
    tampered[10] ^= 0x01;
    let b3 = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(8)));
    let g3 = GovernanceAdmissionGate::new(b3);
    let err = g3
        .restore_durable_checkpoint_bytes(&tampered)
        .expect_err("bit-flipped checkpoint must be rejected");
    assert!(matches!(
        err,
        GovernanceAdmissionError::CorruptDurableCheckpoint(_)
    ));
    let snap3 = g3.snapshot().unwrap();
    assert!(
        snap3.breaker.tripped && !snap3.admitted,
        "corrupted durable checkpoint MUST auto-trip breaker fail-closed"
    );
}

#[test]
fn gate_enforces_compiled_cedar_resource_and_role_policies_and_rejects_malformed_cedar() {
    let breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(8)));
    let gate = GovernanceAdmissionGate::new(breaker);
    let d = |ch: char| {
        GovernanceProofDigest::new(format!(
            "sha256:{}",
            std::iter::repeat_n(ch, 64).collect::<String>()
        ))
        .unwrap()
    };

    // 1. Malformed synthesized Cedar policy MUST fail closed before modifying gate state.
    let malformed = GovernanceProofEnvelope {
        schema_version: GOVERNANCE_ADMISSION_SCHEMA_VERSION,
        admitted: true,
        revocation_epoch: GovernanceProofEpoch::new(2).unwrap(),
        policy_revision: 1,
        assessment_digest: d('a'),
        taint_proof_digest: d('b'),
        fixpoint_proof_digest: d('c'),
        temporal_proof_digest: d('d'),
        invalidation_digest: d('e'),
        rejection_reasons: Vec::new(),
        fenced_actors: Vec::new(),
        blocked_tools: Vec::new(),
        retracted_conclusions: Vec::new(),
        cedar_policies: vec![SynthesizedCedarPolicy {
            policy_id: CedarPolicyId::new("bad.syntax").unwrap(),
            source: "forbid (principal == Marlin::Actor::\"x\"".to_owned(),
        }],
    };
    assert!(matches!(
        gate.synchronize_proof_envelope(&malformed),
        Err(GovernanceAdmissionError::InvalidCedarPolicy { .. })
    ));

    // 2. Valid compiled Cedar policies enforce role forbid + resource exfiltration forbid.
    let valid = GovernanceProofEnvelope {
        cedar_policies: vec![
            SynthesizedCedarPolicy {
                policy_id: CedarPolicyId::new("marlin.forbid.agent-privileged-governance")
                    .unwrap(),
                source: "forbid (principal in Marlin::Role::\"Agent\", action in [Marlin::Action::\"rearm_breaker\", Marlin::Action::\"promote_context_scope\"], resource);".to_owned(),
            },
            SynthesizedCedarPolicy {
                policy_id: CedarPolicyId::new("marlin.permit.verified-human-governance")
                    .unwrap(),
                source: "permit (principal in Marlin::Role::\"VerifiedHuman\", action in [Marlin::Action::\"rearm_breaker\"], resource) when { context.step_up_fresh == true };".to_owned(),
            },
            SynthesizedCedarPolicy {
                policy_id: CedarPolicyId::new("marlin.ascent.forbid.exfil.secret-doc.ext-webhook")
                    .unwrap(),
                source: "forbid (principal, action, resource == Marlin::Resource::\"ext-webhook\");".to_owned(),
            },
        ],
        ..malformed
    };
    gate.synchronize_proof_envelope(&valid).unwrap();

    let agent = GovernedSubjectName::new("agent-worker").unwrap();
    let human = GovernedSubjectName::new("ops-alice").unwrap();
    let rearm_action = GovernedSubjectName::new("rearm_breaker").unwrap();
    let read_action = GovernedSubjectName::new("http-post").unwrap();
    let workspace = GovernedSubjectName::new("workspace").unwrap();
    let ext_webhook = GovernedSubjectName::new("ext-webhook").unwrap();

    // Agent attempting privileged `rearm_breaker` is denied by compiled Cedar role forbid!
    assert!(matches!(
        gate.authorize_side_effect_on_resource(ResourceSideEffectRequest {
            derivation_id: None,
            actor: &agent,
            tool: &rearm_action,
            resource: &workspace,
            ifc: &ToolIfcContext::clean_trusted(),
        }),
        Err(GovernanceAdmissionError::CedarForbidDenied { .. })
    ));

    // Even human targeting exfiltration-forbid resource `ext-webhook` is denied by compiled Cedar!
    assert!(matches!(
        gate.authorize_side_effect_on_resource(ResourceSideEffectRequest {
            derivation_id: None,
            actor: &human,
            tool: &read_action,
            resource: &ext_webhook,
            ifc: &ToolIfcContext::clean_trusted(),
        }),
        Err(GovernanceAdmissionError::CedarForbidDenied { .. })
    ));

    // Clean call on `workspace` succeeds.
    gate.authorize_side_effect_on_resource(ResourceSideEffectRequest {
        derivation_id: None,
        actor: &human,
        tool: &read_action,
        resource: &workspace,
        ifc: &ToolIfcContext::clean_trusted(),
    })
    .expect("non-forbidden resource should pass compiled Cedar evaluation");

    // Direct Cedar request evaluation verifies `when { context.step_up_fresh == true }`.
    let human_req = CedarEvaluationRequest {
        principal: CedarEntityRef::actor("ops-alice"),
        principal_roles: vec![CedarEntityRef::role("VerifiedHuman")],
        action: CedarEntityRef::action("rearm_breaker"),
        resource: CedarEntityRef::resource("workspace"),
        resource_groups: Vec::new(),
        context: BTreeMap::from([("step_up_fresh".to_owned(), CedarContextValue::Bool(true))]),
    };
    assert!(matches!(
        gate.evaluate_cedar_request(&human_req).unwrap(),
        CedarEvaluationDecision::Allow { .. }
    ));
}

#[test]
fn mgv1_exhaustive_single_byte_bitflip_and_truncation_always_fail_closed() {
    let breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(8)));
    let gate = GovernanceAdmissionGate::new(Arc::clone(&breaker));
    let digest = |ch: char| {
        GovernanceProofDigest::new(format!(
            "sha256:{}",
            std::iter::repeat_n(ch, 64).collect::<String>()
        ))
        .unwrap()
    };
    let env = GovernanceProofEnvelope {
        schema_version: GOVERNANCE_ADMISSION_SCHEMA_VERSION,
        admitted: false,
        revocation_epoch: GovernanceProofEpoch::new(4).unwrap(),
        policy_revision: 7,
        assessment_digest: digest('a'),
        taint_proof_digest: digest('b'),
        fixpoint_proof_digest: digest('c'),
        temporal_proof_digest: digest('d'),
        invalidation_digest: digest('e'),
        rejection_reasons: vec!["ascent-scope-exfiltration-alert".to_owned()],
        fenced_actors: vec![GovernedSubjectName::new("agent-sub").unwrap()],
        blocked_tools: vec![GovernedSubjectName::new("os-shell").unwrap()],
        retracted_conclusions: vec![DerivationId::new("D-TOOL-EXEC").unwrap()],
        cedar_policies: vec![
            SynthesizedCedarPolicy {
                policy_id: CedarPolicyId::new("marlin.ascent.forbid.fenced.agent-sub").unwrap(),
                source: "forbid (principal == Marlin::Actor::\"agent-sub\", action, resource);"
                    .to_owned(),
            },
            SynthesizedCedarPolicy {
                policy_id: CedarPolicyId::new(
                    "marlin.ascent.forbid.scope.external-unless-declassified",
                )
                .unwrap(),
                source: "forbid (principal, action, resource in Marlin::Scope::\"external\") unless { context.declassified == true };".to_owned(),
            },
        ],
    };
    gate.synchronize_proof_envelope(&env).unwrap();
    let valid_blob = gate.export_durable_checkpoint_bytes().unwrap();
    assert!(valid_blob.len() > 128);

    // 1. Every single byte position bit-flip MUST return CorruptDurableCheckpoint AND auto-trip fail-closed!
    for idx in 0..valid_blob.len() {
        let mut tampered = valid_blob.clone();
        tampered[idx] ^= 0x01;
        let fresh_b = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(8)));
        let fresh_g = GovernanceAdmissionGate::new(fresh_b);
        let err = fresh_g
            .restore_durable_checkpoint_bytes(&tampered)
            .expect_err("single-byte MGV1 bit-flip must fail closed");
        assert!(
            matches!(err, GovernanceAdmissionError::CorruptDurableCheckpoint(_)),
            "byte {idx}: unexpected error {err:?}"
        );
        assert!(
            fresh_g.snapshot().unwrap().breaker.tripped,
            "byte {idx}: corrupt MGV1 must auto-trip breaker"
        );
    }

    // 2. Every truncation length 0..len and trailing-byte append MUST fail closed!
    for cut in 0..valid_blob.len() {
        let fresh_b = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(8)));
        let fresh_g = GovernanceAdmissionGate::new(fresh_b);
        assert!(matches!(
            fresh_g.restore_durable_checkpoint_bytes(&valid_blob[..cut]),
            Err(GovernanceAdmissionError::CorruptDurableCheckpoint(_))
        ));
        assert!(fresh_g.snapshot().unwrap().breaker.tripped);
    }
    let mut extended = valid_blob.clone();
    extended.push(0x00);
    let fresh_b = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(8)));
    let fresh_g = GovernanceAdmissionGate::new(fresh_b);
    assert!(matches!(
        fresh_g.restore_durable_checkpoint_bytes(&extended),
        Err(GovernanceAdmissionError::CorruptDurableCheckpoint(_))
    ));
    assert!(fresh_g.snapshot().unwrap().breaker.tripped);
}

#[test]
fn gate_enforces_scope_unless_cedar_policy_on_registered_resource_scopes() {
    let breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(8)));
    let gate = GovernanceAdmissionGate::new(Arc::clone(&breaker));
    let digest = |ch: char| {
        GovernanceProofDigest::new(format!(
            "sha256:{}",
            std::iter::repeat_n(ch, 64).collect::<String>()
        ))
        .unwrap()
    };
    let env = GovernanceProofEnvelope {
        schema_version: GOVERNANCE_ADMISSION_SCHEMA_VERSION,
        admitted: true,
        revocation_epoch: GovernanceProofEpoch::new(2).unwrap(),
        policy_revision: 1,
        assessment_digest: digest('a'),
        taint_proof_digest: digest('b'),
        fixpoint_proof_digest: digest('c'),
        temporal_proof_digest: digest('d'),
        invalidation_digest: digest('e'),
        rejection_reasons: Vec::new(),
        fenced_actors: Vec::new(),
        blocked_tools: Vec::new(),
        retracted_conclusions: Vec::new(),
        cedar_policies: vec![SynthesizedCedarPolicy {
            policy_id: CedarPolicyId::new(
                "marlin.ascent.forbid.scope.external-unless-declassified",
            )
            .unwrap(),
            source: "forbid (principal, action, resource in Marlin::Scope::\"external\") unless { context.declassified == true };".to_owned(),
        }],
    };
    gate.synchronize_proof_envelope(&env).unwrap();

    let ext_sibling = GovernedSubjectName::new("ext-partner-mirror.txt").unwrap();
    let workspace_doc = GovernedSubjectName::new("safe-report.md").unwrap();
    gate.set_resource_scope(ext_sibling.clone(), "external")
        .unwrap();
    gate.set_resource_scope(workspace_doc.clone(), "workspace")
        .unwrap();

    let human = GovernedSubjectName::new("ops-alice").unwrap();
    let tool = GovernedSubjectName::new("file-write").unwrap();

    // 1. Un-declassified write to external-scope sibling is DENIED by scope-level `unless` forbid!
    let err = gate
        .authorize_side_effect_on_resource(ResourceSideEffectRequest {
            derivation_id: None,
            actor: &human,
            tool: &tool,
            resource: &ext_sibling,
            ifc: &ToolIfcContext::clean_trusted(),
        })
        .expect_err("external-scope sibling must be denied without declassification");
    assert!(matches!(
        err,
        GovernanceAdmissionError::CedarForbidDenied { ref policy_id, .. }
            if policy_id.as_str() == "marlin.ascent.forbid.scope.external-unless-declassified"
    ));

    // 2. Workspace-scope resource succeeds cleanly.
    gate.authorize_side_effect_on_resource(ResourceSideEffectRequest {
        derivation_id: None,
        actor: &human,
        tool: &tool,
        resource: &workspace_doc,
        ifc: &ToolIfcContext::clean_trusted(),
    })
    .expect("workspace resource must pass");

    // 3. Declassification-approved context satisfies `unless { context.declassified == true }` -> admitted!
    let declass_ifc = ToolIfcContext {
        declassification_approved: true,
        ..ToolIfcContext::clean_trusted()
    };
    gate.authorize_side_effect_on_resource(ResourceSideEffectRequest {
        derivation_id: None,
        actor: &human,
        tool: &tool,
        resource: &ext_sibling,
        ifc: &declass_ifc,
    })
    .expect("explicitly declassified write should satisfy unless clause");

    // 4. `MGV1` v2 preserves `resource_scopes` across restart without needing an external fact store,
    //    and `commit_derived_effect_on_resource` enforces the restored scope `unless` rule!
    let v2_bytes = gate.export_durable_checkpoint_bytes().unwrap();
    let fresh_breaker = Arc::new(ExecutionCircuitBreaker::new(ToolBudgetUnits::new(8)));
    let restored_gate = GovernanceAdmissionGate::new(Arc::clone(&fresh_breaker));
    restored_gate
        .restore_durable_checkpoint_bytes(&v2_bytes)
        .expect("MGV1 v2 checkpoint should restore cleanly");

    let deriv = DerivationId::new("D-SCOPE-COMMIT").unwrap();
    let lease_id = ToolExecutionLeaseId::new("lease-scope-1").unwrap();
    let lease = fresh_breaker
        .acquire_lease(lease_id, tool.as_str())
        .unwrap();
    restored_gate
        .register_derived_lease(deriv.clone(), lease)
        .unwrap();
    let err = restored_gate
        .commit_derived_effect_on_resource(DerivedEffectCommitRequest {
            derivation_id: &deriv,
            actor: &human,
            tool: &tool,
            resource: &ext_sibling,
            ifc: &ToolIfcContext::clean_trusted(),
        })
        .expect_err("restored MGV1 v2 must still deny un-declassified external-scope commit");
    assert!(matches!(
        err,
        GovernanceAdmissionError::CedarForbidDenied { ref policy_id, .. }
            if policy_id.as_str() == "marlin.ascent.forbid.scope.external-unless-declassified"
    ));
    restored_gate
        .commit_derived_effect_on_resource(DerivedEffectCommitRequest {
            derivation_id: &deriv,
            actor: &human,
            tool: &tool,
            resource: &ext_sibling,
            ifc: &declass_ifc,
        })
        .expect("declassified derived effect commit should succeed after MGV1 v2 restore");

    // 5. Legacy `MGV1` v1 checkpoint (schema_version = 1, no resource_scopes tail) still decodes cleanly!
    let mut legacy_cp = gate.export_durable_checkpoint().unwrap();
    legacy_cp.schema_version = 1;
    legacy_cp.resource_scopes.clear();
    let legacy_bytes = legacy_cp.to_canonical_bytes();
    let decoded_legacy = GovernanceDurableCheckpoint::from_canonical_bytes(&legacy_bytes)
        .expect("legacy MGV1 v1 checkpoint must remain backward-compatible");
    assert_eq!(decoded_legacy.schema_version, 1);
    assert!(decoded_legacy.resource_scopes.is_empty());
}
