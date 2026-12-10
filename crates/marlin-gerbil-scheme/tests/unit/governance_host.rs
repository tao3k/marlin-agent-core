// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::sync::Arc;

use marlin_agent_app_server::{
    StorageCasStore, ui_grpc::MyGoBridgeHost, wire::marlin::gate::v1::GraphHumanDecision,
};
use marlin_agent_kernel::BreakerActor;
use marlin_gerbil_scheme::{
    GovernanceDerivationSpec, GovernancePolicyVectorProjection,
    governance_host::{
        CedarProbeRequest, ClaimedGateDecision, DEFAULT_GOVERNANCE_CHECKPOINT_KEY,
        DurableCheckpointTarget, GovernanceFactStore, GovernanceGateId, GovernanceHostController,
        GovernanceNodeId, GovernanceUiCommand, OperatorEStopRequest, RegisterDerivationPayload,
        SchemeProjectionApplyRequest, SharedProjectionRecords, default_clean_governance_request,
        fact_store_checkpoint_key, parse_governance_ui_command, parse_verified_step_up_actor,
    },
};

#[test]
fn ui_command_parser_denies_rearm_bypass_and_allows_estop_and_eval() {
    for forbidden in [
        "scheme:governance-rearm ops-alice",
        "scheme:governance-rearm",
        "governance-rearm",
        "scheme:task-human-approve",
        "scheme:unknown",
        "",
    ] {
        assert_eq!(
            parse_governance_ui_command(forbidden),
            None,
            "privileged bypass `{forbidden}` must fail closed"
        );
    }

    assert_eq!(
        parse_governance_ui_command("scheme:governance-estop ops-alice:red-button"),
        Some(GovernanceUiCommand::OperatorEStop {
            actor: "ops-alice".to_owned(),
            reason: "red-button".to_owned(),
        })
    );
    assert_eq!(
        parse_governance_ui_command("scheme:governance-eval-incident"),
        Some(GovernanceUiCommand::EvaluateIncident)
    );
    assert_eq!(
        parse_governance_ui_command("scheme:governance-eval-clean"),
        Some(GovernanceUiCommand::EvaluateClean)
    );
    assert_eq!(
        parse_governance_ui_command("scheme:governance-delegate ops-lead agent-coder"),
        Some(GovernanceUiCommand::DelegateActor {
            parent: "ops-lead".to_owned(),
            child: "agent-coder".to_owned(),
        })
    );
    assert_eq!(
        parse_governance_ui_command("scheme:governance-revoke ops-lead"),
        Some(GovernanceUiCommand::RevokeActor {
            actor: "ops-lead".to_owned(),
        })
    );
    assert_eq!(
        parse_governance_ui_command(
            "scheme:governance-context-flow payroll-csv private public-webhook external"
        ),
        Some(GovernanceUiCommand::ContextFlow {
            entry: "payroll-csv".to_owned(),
            src_scope: "private".to_owned(),
            target: "public-webhook".to_owned(),
            dst_scope: "external".to_owned(),
        })
    );
    assert_eq!(
        parse_governance_ui_command("scheme:governance-declassify payroll-csv"),
        Some(GovernanceUiCommand::DeclassifyContext {
            entry: "payroll-csv".to_owned(),
        })
    );
    assert_eq!(
        parse_governance_ui_command("scheme:governance-retract human-session-alice"),
        Some(GovernanceUiCommand::RetractPremise {
            subject: "human-session-alice".to_owned(),
        })
    );
    assert_eq!(
        parse_governance_ui_command(
            "scheme:governance-register-derivation D-PLAN pol.plan workspace-ok D-TOKEN"
        ),
        Some(GovernanceUiCommand::RegisterDerivation(
            RegisterDerivationPayload {
                derivation_id: "D-PLAN".to_owned(),
                policy_id: "pol.plan".to_owned(),
                subject_premises: vec!["workspace-ok".to_owned()],
                parent_derivations: vec!["D-TOKEN".to_owned()],
            }
        ))
    );
    assert_eq!(
        parse_governance_ui_command(
            "scheme:governance-register-derivation D-TOKEN pol.cert token-cert-v1 none"
        ),
        Some(GovernanceUiCommand::RegisterDerivation(
            RegisterDerivationPayload {
                derivation_id: "D-TOKEN".to_owned(),
                policy_id: "pol.cert".to_owned(),
                subject_premises: vec!["token-cert-v1".to_owned()],
                parent_derivations: Vec::new(),
            }
        ))
    );
    assert_eq!(
        parse_governance_ui_command(
            "scheme:governance-check-cedar agent-worker rearm_breaker workspace true"
        ),
        Some(GovernanceUiCommand::CheckCedar {
            actor: "agent-worker".to_owned(),
            action: "rearm_breaker".to_owned(),
            resource: "workspace".to_owned(),
            step_up_fresh: true,
        })
    );
}

#[test]
fn step_up_actor_parser_enforces_human_and_rfc9470_acr() {
    assert!(matches!(
        parse_verified_step_up_actor(None).unwrap(),
        BreakerActor::UnverifiedActor(_)
    ));
    assert!(matches!(
        parse_verified_step_up_actor(Some("plain-approval-without-stepup")).unwrap(),
        BreakerActor::UnverifiedActor(_)
    ));
    assert!(matches!(
        parse_verified_step_up_actor(Some(
            "stepup-verified:actor=agent-rogue:acr=urn:ietf:params:oauth:acr:mfa"
        ))
        .unwrap(),
        BreakerActor::Agent(_)
    ));
    assert!(matches!(
        parse_verified_step_up_actor(Some("stepup-verified:actor=ops-alice:acr=")).unwrap(),
        BreakerActor::UnverifiedActor(_)
    ));
    assert!(matches!(
        parse_verified_step_up_actor(Some(
            "stepup-verified:actor=ops-alice:acr=urn:ietf:params:oauth:acr:mfa"
        ))
        .unwrap(),
        BreakerActor::VerifiedHuman(id) if id.as_str() == "ops-alice"
    ));
}

#[test]
fn host_controller_blocks_sandbox_on_estop_and_requires_verified_human_step_up_rearm() {
    let records = Arc::new(SharedProjectionRecords::new());
    let host = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    let ctrl = GovernanceHostController::new(8, records);

    // Armed initially -> clean sandbox call admitted.
    ctrl.authorize_sandbox_effect("ops-bob", "/bin/echo")
        .expect("armed controller allows clean sandbox call");

    // Operator trips E-Stop -> sandbox blocked, one-shot re-arm gate issued.
    let tripped = ctrl
        .apply_operator_estop(&host, "ops-alice", "incident-halt")
        .expect("trip operator estop");
    assert!(tripped.breaker.tripped);
    assert!(!tripped.admitted);
    assert!(
        ctrl.authorize_sandbox_effect("ops-bob", "/bin/echo")
            .is_err(),
        "tripped breaker must block sandbox execution"
    );

    let gate_id = ctrl.active_rearm_gate_id().expect("rearm gate enqueued");
    assert_eq!(gate_id, "gov-rearm-epoch-1");

    // Agent impersonation attempt on gate -> denied fail-closed, gate rotated!
    assert!(ctrl.handle_claimed_gate_decision(
        &host,
        ClaimedGateDecision {
            gate_id: GovernanceGateId::new(gate_id.clone()),
            decision: GraphHumanDecision::Approve as i32,
            note: Some("stepup-verified:actor=agent-rogue:acr=urn:ietf:params:oauth:acr:mfa"),
        },
    ));
    assert!(ctrl.gate().snapshot().unwrap().breaker.tripped);

    // Next rotated gate approved by verified human with RFC 9470 ACR -> re-armed!
    let next_gate_id = ctrl.active_rearm_gate_id().expect("rotated rearm gate");
    assert_ne!(next_gate_id, gate_id);
    assert!(ctrl.handle_claimed_gate_decision(
        &host,
        ClaimedGateDecision {
            gate_id: GovernanceGateId::new(next_gate_id),
            decision: GraphHumanDecision::Approve as i32,
            note: Some("stepup-verified:actor=ops-alice:acr=urn:ietf:params:oauth:acr:mfa"),
        },
    ));
    let armed = ctrl.gate().snapshot().unwrap();
    assert!(!armed.breaker.tripped);
    assert_eq!(armed.breaker.trip_epoch.get(), 2);
    ctrl.authorize_sandbox_effect("ops-bob", "/bin/echo")
        .expect("re-armed controller allows clean sandbox call");
}

#[tokio::test]
async fn host_controller_persists_restores_and_fails_closed_on_tampered_cas_blob() {
    use marlin_agent_storage::{AgentId, InMemoryAgentStorage, ProjectId, SessionId};

    let storage = InMemoryAgentStorage::default();
    let cas = StorageCasStore::new(
        storage,
        ProjectId::new("default").unwrap(),
        SessionId::new("sess-durable-test").unwrap(),
        AgentId::new("agent-durable-test").unwrap(),
    );
    let key = DEFAULT_GOVERNANCE_CHECKPOINT_KEY;

    let host1 = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    let ctrl1 = GovernanceHostController::new(8, Arc::new(SharedProjectionRecords::new()));
    ctrl1
        .apply_operator_estop_durable(
            &host1,
            DurableCheckpointTarget {
                cas: Some(&cas),
                checkpoint_key: Some(key),
            },
            OperatorEStopRequest {
                actor: "ops-alice",
                reason: "pre-crash",
            },
        )
        .await
        .expect("persist estop");

    // Fresh post-restart host restores tripped latch & enqueues one-shot gate.
    let host2 = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    let ctrl2 = GovernanceHostController::new(8, Arc::new(SharedProjectionRecords::new()));
    let (snap2, mode2) = ctrl2
        .restore_from_cas(&host2, &cas, key)
        .await
        .expect("restore valid cas")
        .expect("checkpoint present");
    assert_eq!(mode2, "restored");
    assert!(snap2.breaker.tripped);
    assert!(
        ctrl2
            .authorize_sandbox_effect("ops-bob", "/bin/echo")
            .is_err()
    );

    // Tamper with stored CAS bytes -> fresh host MUST boot fail-closed (`corrupt_fail_closed`)!
    let mut raw = cas.get_blob(key).await.unwrap().unwrap();
    raw[10] ^= 0xAA;
    cas.put_blob(key, raw).await.unwrap();

    let host3 = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    let ctrl3 = GovernanceHostController::new(8, Arc::new(SharedProjectionRecords::new()));
    let (snap3, mode3) = ctrl3
        .restore_from_cas(&host3, &cas, key)
        .await
        .expect("corrupt recovery succeeds fail-closed")
        .expect("corrupt checkpoint observed");
    assert_eq!(mode3, "corrupt_fail_closed");
    assert!(snap3.breaker.tripped);
    assert!(!snap3.admitted);
    assert!(
        ctrl3
            .authorize_sandbox_effect("ops-bob", "/bin/echo")
            .is_err(),
        "corrupted durable checkpoint MUST physically block sandbox execution"
    );
}

#[tokio::test]
async fn host_controller_persists_fact_graph_mgf1_and_fails_closed_on_tampered_facts() {
    use marlin_agent_storage::{AgentId, InMemoryAgentStorage, ProjectId, SessionId};

    let storage = InMemoryAgentStorage::default();
    let cas = StorageCasStore::new(
        storage,
        ProjectId::new("default").unwrap(),
        SessionId::new("sess-mgf1-test").unwrap(),
        AgentId::new("agent-mgf1-test").unwrap(),
    );
    let key = "checkpoint:governance-mgf1-test:v1";

    let ctrl1 = GovernanceHostController::new(8, Arc::new(SharedProjectionRecords::new()));
    ctrl1.seed_fact_store(&default_clean_governance_request(1, 1));
    ctrl1
        .mutate_facts_and_build_request(&GovernanceUiCommand::DelegateActor {
            parent: "ops-root".to_owned(),
            child: "agent-lead".to_owned(),
        })
        .unwrap();
    ctrl1
        .mutate_facts_and_build_request(&GovernanceUiCommand::DelegateActor {
            parent: "agent-lead".to_owned(),
            child: "agent-worker".to_owned(),
        })
        .unwrap();
    ctrl1
        .mutate_facts_and_build_request(&GovernanceUiCommand::RegisterDerivation(
            RegisterDerivationPayload {
                derivation_id: "D-TOKEN".to_owned(),
                policy_id: "pol.cert".to_owned(),
                subject_premises: vec!["token-cert-v1".to_owned()],
                parent_derivations: Vec::new(),
            },
        ))
        .unwrap();
    ctrl1.persist_to_cas(&cas, key).await.unwrap();

    // Fresh post-restart host restores BOTH MGV1 gate and MGF1 v2 fact graph (including derivations)!
    let host2 = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    let ctrl2 = GovernanceHostController::new(8, Arc::new(SharedProjectionRecords::new()));
    let (_snap2, mode2) = ctrl2
        .restore_from_cas(&host2, &cas, key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mode2, "restored");

    // Incremental post-restart revoke builds a request retaining PRE-RESTART delegation edges & derivations!
    let req = ctrl2
        .mutate_facts_and_build_request(&GovernanceUiCommand::RevokeActor {
            actor: "agent-lead".to_owned(),
        })
        .unwrap()
        .unwrap()
        .request;
    assert!(
        req.delegation_edges
            .contains(&("ops-root".to_owned(), "agent-lead".to_owned()))
            && req
                .delegation_edges
                .contains(&("agent-lead".to_owned(), "agent-worker".to_owned())),
        "restored MGF1 fact store must preserve pre-restart delegation edges: {:?}",
        req.delegation_edges
    );
    assert!(
        req.derivation_specs
            .iter()
            .any(|d| d.derivation_id == "D-TOKEN" && d.subject_premises == vec!["token-cert-v1"]),
        "restored MGF1 v2 fact store must preserve pre-restart dynamic derivations: {:?}",
        req.derivation_specs
    );
    assert!(req.revoked_actors.contains(&"agent-lead".to_owned()));

    // Bit-flip tamper in companion `:facts` CAS blob MUST auto-trip fail-closed!
    let fact_key = fact_store_checkpoint_key(key);
    let mut raw_facts = cas.get_blob(&fact_key).await.unwrap().unwrap();
    raw_facts[8] ^= 0x55;
    cas.put_blob(&fact_key, raw_facts).await.unwrap();

    let host3 = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    let ctrl3 = GovernanceHostController::new(8, Arc::new(SharedProjectionRecords::new()));
    let (snap3, mode3) = ctrl3
        .restore_from_cas(&host3, &cas, key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mode3, "corrupt_fail_closed");
    assert!(snap3.breaker.tripped && !snap3.admitted);
    assert!(
        ctrl3
            .authorize_sandbox_effect("ops-bob", "/bin/echo")
            .is_err()
    );
}

#[test]
fn host_controller_evaluates_live_cedar_probes_with_forbid_override() {
    let host = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    let ctrl = GovernanceHostController::new(8, Arc::new(SharedProjectionRecords::new()));
    let d = |ch: char| format!("sha256:{}", std::iter::repeat_n(ch, 64).collect::<String>());
    let proj = GovernancePolicyVectorProjection {
        schema_version: 1,
        admitted: true,
        revocation_epoch: 2,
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
        cedar_policies: vec![
            (
                "marlin.forbid.agent-privileged-governance".to_owned(),
                "forbid (principal in Marlin::Role::\"Agent\", action in [Marlin::Action::\"rearm_breaker\"], resource);".to_owned(),
            ),
            (
                "marlin.permit.verified-human-governance".to_owned(),
                "permit (principal in Marlin::Role::\"VerifiedHuman\", action in [Marlin::Action::\"rearm_breaker\"], resource) when { context.step_up_fresh == true };".to_owned(),
            ),
            (
                "marlin.ascent.forbid.exfil.secret.ext-webhook".to_owned(),
                "forbid (principal, action, resource == Marlin::Resource::\"ext-webhook\");".to_owned(),
            ),
            (
                "marlin.forbid.external-scope-unless-declassified".to_owned(),
                "forbid (principal, action, resource in Marlin::Scope::\"external\") unless { context.declassified == true };".to_owned(),
            ),
        ],
    };
    ctrl.apply_scheme_projection(
        &host,
        SchemeProjectionApplyRequest {
            projection: &proj,
            node_id: GovernanceNodeId::new("probe-seed"),
            note: "seed cedar",
        },
    )
    .unwrap();

    // Register a live 5-scope context flow into `ext-partner` (scope = external):
    let _ = ctrl
        .mutate_facts_and_build_request(&GovernanceUiCommand::ContextFlow {
            entry: "partner-doc".to_owned(),
            src_scope: "private".to_owned(),
            target: "ext-partner".to_owned(),
            dst_scope: "external".to_owned(),
        })
        .unwrap();

    let p1 = ctrl
        .evaluate_cedar_probe(
            &host,
            CedarProbeRequest {
                actor: "agent-worker",
                action: "rearm_breaker",
                resource: "workspace",
                step_up_fresh: true,
            },
        )
        .unwrap();
    assert_eq!(p1.decision, "deny");
    assert_eq!(
        p1.matched_policy_ids,
        vec!["marlin.forbid.agent-privileged-governance".to_owned()]
    );

    let p2 = ctrl
        .evaluate_cedar_probe(
            &host,
            CedarProbeRequest {
                actor: "ops-alice",
                action: "rearm_breaker",
                resource: "workspace",
                step_up_fresh: true,
            },
        )
        .unwrap();
    assert_eq!(p2.decision, "allow");
    assert_eq!(
        p2.matched_policy_ids,
        vec!["marlin.permit.verified-human-governance".to_owned()]
    );

    let p3 = ctrl
        .evaluate_cedar_probe(
            &host,
            CedarProbeRequest {
                actor: "ops-alice",
                action: "rearm_breaker",
                resource: "workspace",
                step_up_fresh: false,
            },
        )
        .unwrap();
    assert_eq!(p3.decision, "implicit_deny");

    let p4 = ctrl
        .evaluate_cedar_probe(
            &host,
            CedarProbeRequest {
                actor: "ops-alice",
                action: "rearm_breaker",
                resource: "ext-webhook",
                step_up_fresh: true,
            },
        )
        .unwrap();
    assert_eq!(p4.decision, "deny");
    assert_eq!(
        p4.matched_policy_ids,
        vec!["marlin.ascent.forbid.exfil.secret.ext-webhook".to_owned()]
    );

    // Scope-based `forbid ... resource in Marlin::Scope::"external" unless { context.declassified == true }`
    // blocks `ext-partner` BEFORE declassification, then allows AFTER `DeclassifyContext("partner-doc")`!
    let p5 = ctrl
        .evaluate_cedar_probe(
            &host,
            CedarProbeRequest {
                actor: "ops-alice",
                action: "rearm_breaker",
                resource: "ext-partner",
                step_up_fresh: true,
            },
        )
        .unwrap();
    assert_eq!(p5.decision, "deny");
    assert_eq!(
        p5.matched_policy_ids,
        vec!["marlin.forbid.external-scope-unless-declassified".to_owned()]
    );

    let _ = ctrl
        .mutate_facts_and_build_request(&GovernanceUiCommand::DeclassifyContext {
            entry: "partner-doc".to_owned(),
        })
        .unwrap();
    let p6 = ctrl
        .evaluate_cedar_probe(
            &host,
            CedarProbeRequest {
                actor: "ops-alice",
                action: "rearm_breaker",
                resource: "ext-partner",
                step_up_fresh: true,
            },
        )
        .unwrap();
    assert_eq!(p6.decision, "allow");
    assert_eq!(
        p6.matched_policy_ids,
        vec!["marlin.permit.verified-human-governance".to_owned()]
    );
}

#[test]
fn mgf1_v2_exhaustive_bitflip_truncation_and_ui_command_injection_refusal() {
    let mut store = GovernanceFactStore::default();
    store
        .delegation_edges
        .insert(("ops-root".to_owned(), "agent-lead".to_owned()));
    store.revoked_actors.insert("agent-lead".to_owned());
    store
        .taint_edges
        .insert(("chat-ext".to_owned(), "os-shell".to_owned()));
    store.taint_sources.insert("chat-ext".to_owned());
    store.taint_sinks.insert("os-shell".to_owned());
    store.taint_sanitizers.insert("human-gate".to_owned());
    store
        .context_entries
        .insert("vault-key".to_owned(), "private".to_owned());
    store
        .context_flows
        .insert(("vault-key".to_owned(), "ext-hook".to_owned()));
    store
        .target_scopes
        .insert("ext-hook".to_owned(), "external".to_owned());
    store.declassified_entries.insert("public-note".to_owned());
    store.retracted_subjects.insert("cert-v1".to_owned());
    store.derivations.insert(
        "D-DEPLOY".to_owned(),
        GovernanceDerivationSpec {
            derivation_id: "D-DEPLOY".to_owned(),
            policy_id: "pol.deploy".to_owned(),
            subject_premises: vec!["cert-v1".to_owned()],
            parent_derivations: vec!["D-TOKEN".to_owned()],
        },
    );

    let valid_blob = store.to_canonical_bytes();
    assert_eq!(
        GovernanceFactStore::from_canonical_bytes(&valid_blob).unwrap(),
        store
    );

    // 1. Every single byte bit-flip across the full MGF1 v2 blob MUST fail SHA-256/schema check!
    for idx in 0..valid_blob.len() {
        let mut tampered = valid_blob.clone();
        tampered[idx] ^= 0x80;
        assert!(
            GovernanceFactStore::from_canonical_bytes(&tampered).is_err(),
            "MGF1 v2 bit-flip at byte {idx} MUST be rejected"
        );
    }

    // 2. Every truncation length 0..len and trailing-byte append MUST be rejected!
    for cut in 0..valid_blob.len() {
        assert!(
            GovernanceFactStore::from_canonical_bytes(&valid_blob[..cut]).is_err(),
            "MGF1 v2 truncation at {cut} MUST be rejected"
        );
    }
    let mut extended = valid_blob.clone();
    extended.push(0x42);
    assert!(GovernanceFactStore::from_canonical_bytes(&extended).is_err());

    // 3. Adversarial UI command injection sweep: re-arm bypass & malformed syntax MUST return None!
    for hostile in [
        "",
        "scheme:",
        "scheme:governance-rearm",
        "scheme:governance-rearm ops-alice",
        "scheme:GOVERNANCE-REARM ops-alice",
        "scheme:governance-rearm\tstepup=true",
        "scheme:governance-rearm\nops-alice",
        "scheme:governance-estop-rearm",
        "scheme:governance-delegate only-one",
        "scheme:governance-delegate a b c",
        "scheme:governance-context-flow a b c",
        "scheme:governance-register-derivation D1 pol -",
        "scheme:governance-register-derivation D1 pol none",
        "scheme:governance-check-cedar a b",
        "governance-eval-clean",
        "scheme:unknown-cmd\0payload",
    ] {
        assert_eq!(
            parse_governance_ui_command(hostile),
            None,
            "hostile UI command {hostile:?} must be rejected fail-closed"
        );
    }
}

#[tokio::test]
async fn mgv1_v2_preserves_sandbox_external_scope_unless_enforcement_without_facts_blob() {
    use marlin_agent_storage::{AgentId, InMemoryAgentStorage, ProjectId, SessionId};

    let storage = InMemoryAgentStorage::default();
    let cas = StorageCasStore::new(
        storage,
        ProjectId::new("default").unwrap(),
        SessionId::new("sess-mgv1-v2-scope").unwrap(),
        AgentId::new("agent-mgv1-v2-scope").unwrap(),
    );
    let key = "checkpoint:gov-scope-mgv1-v2";

    let host1 = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    let ctrl1 = GovernanceHostController::new(8, Arc::new(SharedProjectionRecords::new()));
    let d = |ch: char| format!("sha256:{}", std::iter::repeat_n(ch, 64).collect::<String>());
    let proj = GovernancePolicyVectorProjection {
        schema_version: 1,
        admitted: true,
        revocation_epoch: 2,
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
        cedar_policies: vec![(
            "marlin.ascent.forbid.scope.external-unless-declassified".to_owned(),
            "forbid (principal, action, resource in Marlin::Scope::\"external\") unless { context.declassified == true };".to_owned(),
        )],
    };
    let _ = ctrl1
        .mutate_facts_and_build_request(&GovernanceUiCommand::ContextFlow {
            entry: "public-report".to_owned(),
            src_scope: "workspace".to_owned(),
            target: "ext-curl".to_owned(),
            dst_scope: "external".to_owned(),
        })
        .unwrap();
    ctrl1
        .apply_scheme_projection_durable(
            &host1,
            DurableCheckpointTarget {
                cas: Some(&cas),
                checkpoint_key: Some(key),
            },
            SchemeProjectionApplyRequest {
                projection: &proj,
                node_id: GovernanceNodeId::new("scope-seed"),
                note: "seed external scope",
            },
        )
        .await
        .unwrap();

    // Simulate reboot where ONLY `MGV1` v2 is persisted (companion `MGF1` `:facts` key absent!).
    let mgv1_bytes = cas.get_blob(key).await.unwrap().unwrap();
    let mgv1_only_key = "checkpoint:gov-scope-mgv1-only";
    cas.put_blob(mgv1_only_key, mgv1_bytes).await.unwrap();

    let host2 = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    let ctrl2 = GovernanceHostController::new(8, Arc::new(SharedProjectionRecords::new()));
    let (_, mode2) = ctrl2
        .restore_from_cas(&host2, &cas, mgv1_only_key)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mode2, "restored");

    // Sandbox execution targeting `ext-curl` MUST STILL be denied by `MGV1` v2's persisted
    // `resource_scopes` + `marlin.ascent.forbid.scope.external-unless-declassified`!
    let err = ctrl2
        .authorize_sandbox_effect("ops-bob", "ext-curl")
        .expect_err("MGV1 v2 must preserve external-scope sandbox denial even without MGF1");
    assert!(
        err.contains("marlin.ascent.forbid.scope.external-unless-declassified"),
        "unexpected sandbox denial message: {err}"
    );

    // Non-external sandbox binary remains admitted.
    ctrl2
        .authorize_sandbox_effect("ops-bob", "/bin/echo")
        .expect("non-external sandbox program should remain admitted");
}
