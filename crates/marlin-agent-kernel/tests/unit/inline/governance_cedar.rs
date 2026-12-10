// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `governance_cedar`.

use super::{BTreeMap, CedarContextValue, CedarEffect, CedarEntityRef, CedarEvaluationDecision, CedarEvaluationRequest, CedarPolicyId, CompiledCedarPolicy, GovernanceAdmissionError, SynthesizedCedarPolicy, compile_cedar_policy, evaluate_compiled_cedar_policies, infer_actor_roles};

fn mk_policy(id: &str, src: &str) -> CompiledCedarPolicy {
    compile_cedar_policy(&SynthesizedCedarPolicy {
        policy_id: CedarPolicyId::new(id).unwrap(),
        source: src.to_owned(),
    })
    .expect("valid Cedar policy")
}

#[test]
fn compiles_and_evaluates_scheme_synthesized_cedar_policies_with_forbid_override() {
    let policies = vec![
        mk_policy(
            "marlin.forbid.agent-privileged-governance",
            "forbid (\n  principal in Marlin::Role::\"Agent\",\n  action in [\n    Marlin::Action::\"rearm_breaker\",\n    Marlin::Action::\"promote_context_scope\",\n    Marlin::Action::\"resolve_human_gate\",\n    Marlin::Action::\"unblock_matter\"\n  ],\n  resource\n);",
        ),
        mk_policy(
            "marlin.permit.verified-human-governance",
            "permit (\n  principal in Marlin::Role::\"VerifiedHuman\",\n  action in [\n    Marlin::Action::\"rearm_breaker\",\n    Marlin::Action::\"promote_context_scope\",\n    Marlin::Action::\"resolve_human_gate\"\n  ],\n  resource\n) when { context.step_up_fresh == true };",
        ),
        mk_policy(
            "marlin.ascent.forbid.fenced.ops-compromised",
            "forbid (principal == Marlin::Actor::\"ops-compromised\", action, resource);",
        ),
        mk_policy(
            "marlin.ascent.forbid.exfil.secret-doc.ext-webhook",
            "forbid (principal, action, resource == Marlin::Resource::\"ext-webhook\");",
        ),
    ];

    // 1. Agent attempting privileged rearm_breaker -> DENY by role forbid.
    let agent_req = CedarEvaluationRequest {
        principal: CedarEntityRef::actor("agent-worker"),
        principal_roles: vec![CedarEntityRef::role("Agent")],
        action: CedarEntityRef::action("rearm_breaker"),
        resource: CedarEntityRef::resource("workspace"),
        resource_groups: Vec::new(),
        context: BTreeMap::from([("step_up_fresh".to_owned(), CedarContextValue::Bool(true))]),
    };
    assert_eq!(
        evaluate_compiled_cedar_policies(&policies, &agent_req),
        CedarEvaluationDecision::Deny {
            matching_forbids: vec![
                CedarPolicyId::new("marlin.forbid.agent-privileged-governance").unwrap()
            ],
        }
    );

    // 2. VerifiedHuman WITHOUT fresh step-up -> IMPLICIT DENY.
    let human_stale = CedarEvaluationRequest {
        principal: CedarEntityRef::actor("ops-alice"),
        principal_roles: vec![CedarEntityRef::role("VerifiedHuman")],
        action: CedarEntityRef::action("rearm_breaker"),
        resource: CedarEntityRef::resource("workspace"),
        resource_groups: Vec::new(),
        context: BTreeMap::from([("step_up_fresh".to_owned(), CedarContextValue::Bool(false))]),
    };
    assert_eq!(
        evaluate_compiled_cedar_policies(&policies, &human_stale),
        CedarEvaluationDecision::ImplicitDeny
    );

    // 3. VerifiedHuman WITH fresh step-up -> ALLOW.
    let mut human_fresh = human_stale.clone();
    human_fresh
        .context
        .insert("step_up_fresh".to_owned(), CedarContextValue::Bool(true));
    assert_eq!(
        evaluate_compiled_cedar_policies(&policies, &human_fresh),
        CedarEvaluationDecision::Allow {
            matching_permits: vec![
                CedarPolicyId::new("marlin.permit.verified-human-governance").unwrap()
            ],
        }
    );

    // 4. VerifiedHuman who was ASCENT-fenced (`ops-compromised`) -> FORBID OVERRIDES PERMIT!
    let mut fenced_human = human_fresh.clone();
    fenced_human.principal = CedarEntityRef::actor("ops-compromised");
    assert_eq!(
        evaluate_compiled_cedar_policies(&policies, &fenced_human),
        CedarEvaluationDecision::Deny {
            matching_forbids: vec![
                CedarPolicyId::new("marlin.ascent.forbid.fenced.ops-compromised").unwrap()
            ],
        }
    );

    // 5. Resource-scoped exfiltration forbid blocks ANY actor targeting `ext-webhook`.
    let mut exfil_req = human_fresh;
    exfil_req.resource = CedarEntityRef::resource("ext-webhook");
    assert_eq!(
        evaluate_compiled_cedar_policies(&policies, &exfil_req),
        CedarEvaluationDecision::Deny {
            matching_forbids: vec![
                CedarPolicyId::new("marlin.ascent.forbid.exfil.secret-doc.ext-webhook")
                    .unwrap()
            ],
        }
    );
}

#[test]
fn supports_unless_not_equal_boolean_predicates_and_scope_groups_fail_closed() {
    let policies = vec![
        mk_policy(
            "marlin.permit.ops-export",
            "permit (principal in Marlin::Role::\"VerifiedHuman\", action == Marlin::Action::\"export\", resource) when { context.step_up_fresh && !context.tainted && context.channel_scope != \"untrusted\" };",
        ),
        mk_policy(
            "marlin.forbid.external-scope-unless-declassified",
            "forbid (principal, action, resource in Marlin::Scope::\"external\") unless { context.declassified == true };",
        ),
    ];

    let mut req = CedarEvaluationRequest {
        principal: CedarEntityRef::actor("ops-alice"),
        principal_roles: vec![CedarEntityRef::role("VerifiedHuman")],
        action: CedarEntityRef::action("export"),
        resource: CedarEntityRef::resource("ext-webhook"),
        resource_groups: vec![CedarEntityRef::scope("external")],
        context: BTreeMap::from([
            ("step_up_fresh".to_owned(), CedarContextValue::Bool(true)),
            ("tainted".to_owned(), CedarContextValue::Bool(false)),
            ("declassified".to_owned(), CedarContextValue::Bool(false)),
            (
                "channel_scope".to_owned(),
                CedarContextValue::Str("workspace".to_owned()),
            ),
        ]),
    };

    // 1. Not declassified on external scope -> forbid overrides permit!
    assert_eq!(
        evaluate_compiled_cedar_policies(&policies, &req),
        CedarEvaluationDecision::Deny {
            matching_forbids: vec![
                CedarPolicyId::new("marlin.forbid.external-scope-unless-declassified").unwrap()
            ],
        }
    );

    // 2. Declassified == true -> unless suppresses forbid -> permit allows!
    req.context
        .insert("declassified".to_owned(), CedarContextValue::Bool(true));
    assert_eq!(
        evaluate_compiled_cedar_policies(&policies, &req),
        CedarEvaluationDecision::Allow {
            matching_permits: vec![CedarPolicyId::new("marlin.permit.ops-export").unwrap()],
        }
    );

    // 3. Tainted == true violates `!context.tainted` -> ImplicitDeny!
    req.context
        .insert("tainted".to_owned(), CedarContextValue::Bool(true));
    assert_eq!(
        evaluate_compiled_cedar_policies(&policies, &req),
        CedarEvaluationDecision::ImplicitDeny
    );

    // 4. Untrusted channel violates `!= "untrusted"` -> ImplicitDeny!
    req.context
        .insert("tainted".to_owned(), CedarContextValue::Bool(false));
    req.context.insert(
        "channel_scope".to_owned(),
        CedarContextValue::Str("untrusted".to_owned()),
    );
    assert_eq!(
        evaluate_compiled_cedar_policies(&policies, &req),
        CedarEvaluationDecision::ImplicitDeny
    );

    // 5. Missing context key fails closed (neither `!=` nor `unless` silently matches!).
    req.context.remove("channel_scope");
    assert_eq!(
        evaluate_compiled_cedar_policies(&policies, &req),
        CedarEvaluationDecision::ImplicitDeny
    );
}

#[test]
fn malformed_cedar_policy_fails_closed() {
    for bad in [
        "allow (principal, action, resource);",
        "forbid (principal == Marlin::Actor::\"a\", action);",
        "forbid (principal == Marlin::Actor::\"a\", action, resource)",
        "forbid (principal == Marlin::Actor::\"a\", action, resource); trailing",
        "forbid (principal == Marlin::Actor::\"\", action, resource);",
        "forbid (principal, action, resource) unless {};",
        "permit (principal, action, resource) when { context.a === true };",
    ] {
        let err = compile_cedar_policy(&SynthesizedCedarPolicy {
            policy_id: CedarPolicyId::new("bad.pol").unwrap(),
            source: bad.to_owned(),
        })
        .expect_err("malformed Cedar policy must fail closed");
        assert!(matches!(
            err,
            GovernanceAdmissionError::InvalidCedarPolicy { .. }
        ));
    }
}

#[test]
fn adversarial_cedar_mutations_never_panic_and_forbid_always_overrides_permit() {
    let mut state: u64 = 0x5EED_CEDA_1234_5678;
    let mut next_u64 = || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };

    let seeds = [
        "forbid (principal in Marlin::Role::\"Agent\", action in [Marlin::Action::\"rearm_breaker\"], resource);",
        "permit (principal in Marlin::Role::\"VerifiedHuman\", action == Marlin::Action::\"export\", resource) when { context.step_up_fresh && !context.tainted && context.channel_scope != \"untrusted\" };",
        "forbid (principal, action, resource in Marlin::Scope::\"external\") unless { context.declassified == true };",
        "forbid (principal == Marlin::Actor::\"ops-bad\", action, resource);",
    ];
    let pid = CedarPolicyId::new("fuzz.cedar").unwrap();

    // 1. 2,000 deterministic adversarial mutations against the Cedar compiler -> zero panics!
    for i in 0..2000usize {
        let base = seeds[i % seeds.len()].as_bytes();
        let mut mutated = base.to_vec();
        match next_u64() % 5 {
            0 => {
                let cut = (next_u64() as usize) % (mutated.len() + 1);
                mutated.truncate(cut);
            }
            1 => {
                if !mutated.is_empty() {
                    let idx = (next_u64() as usize) % mutated.len();
                    mutated[idx] = (next_u64() & 0x7F) as u8;
                }
            }
            2 => {
                let idx = (next_u64() as usize) % (mutated.len() + 1);
                mutated.insert(idx, b"\"\\{}[]()=!;:\0\n"[(next_u64() as usize) % 14]);
            }
            3 => {
                mutated.extend_from_slice(b" unless { context.x == ");
            }
            _ => {
                let len = (next_u64() as usize) % 96;
                mutated = (0..len).map(|_| (0x20 + (next_u64() % 95)) as u8).collect();
            }
        }
        if let Ok(src) = String::from_utf8(mutated) {
            let _ = compile_cedar_policy(&SynthesizedCedarPolicy {
                policy_id: pid.clone(),
                source: src,
            });
        }
    }

    // 2. 512 randomized Cedar policy-set evaluations verifying strict forbid-overrides-permit!
    let compiled_pool = [
        mk_policy("p.permit.human", seeds[1]),
        mk_policy("p.forbid.agent", seeds[0]),
        mk_policy("p.forbid.ext", seeds[2]),
        mk_policy("p.forbid.actor", seeds[3]),
    ];
    let actors = ["ops-alice", "ops-bad", "agent-worker"];
    let actions = ["export", "rearm_breaker", "read"];
    let scopes = ["workspace", "external", "untrusted"];

    for _ in 0..512 {
        let mask = (next_u64() & 0xF) as usize;
        let active: Vec<CompiledCedarPolicy> = compiled_pool
            .iter()
            .enumerate()
            .filter(|(idx, _)| (mask & (1 << idx)) != 0)
            .map(|(_, p)| p.clone())
            .collect();

        let actor = actors[(next_u64() as usize) % actors.len()];
        let mut roles = infer_actor_roles(actor);
        if next_u64() % 2 == 0 {
            roles.push(CedarEntityRef::role("VerifiedHuman"));
        }
        let action = actions[(next_u64() as usize) % actions.len()];
        let scope = scopes[(next_u64() as usize) % scopes.len()];
        let mut context = BTreeMap::new();
        if next_u64() % 3 != 0 {
            context.insert(
                "step_up_fresh".to_owned(),
                CedarContextValue::Bool(next_u64() % 2 == 0),
            );
        }
        if next_u64() % 3 != 0 {
            context.insert(
                "tainted".to_owned(),
                CedarContextValue::Bool(next_u64() % 2 == 0),
            );
        }
        if next_u64() % 3 != 0 {
            context.insert(
                "declassified".to_owned(),
                CedarContextValue::Bool(next_u64() % 2 == 0),
            );
        }
        if next_u64() % 3 != 0 {
            context.insert(
                "channel_scope".to_owned(),
                CedarContextValue::Str(scopes[(next_u64() as usize) % scopes.len()].to_owned()),
            );
        }

        let req = CedarEvaluationRequest {
            principal: CedarEntityRef::actor(actor),
            principal_roles: roles,
            action: CedarEntityRef::action(action),
            resource: CedarEntityRef::resource("res-1"),
            resource_groups: vec![CedarEntityRef::scope(scope)],
            context,
        };

        let any_forbid = active
            .iter()
            .any(|p| p.effect == CedarEffect::Forbid && p.matches(&req));
        let any_permit = active
            .iter()
            .any(|p| p.effect == CedarEffect::Permit && p.matches(&req));

        let decision = evaluate_compiled_cedar_policies(&active, &req);
        if any_forbid {
            assert!(
                matches!(decision, CedarEvaluationDecision::Deny { .. }),
                "matching forbid MUST always yield Deny, got {decision:?}"
            );
        } else if any_permit {
            assert!(
                matches!(decision, CedarEvaluationDecision::Allow { .. }),
                "matching permit without forbid MUST yield Allow, got {decision:?}"
            );
        } else {
            assert_eq!(decision, CedarEvaluationDecision::ImplicitDeny);
        }
    }
}
