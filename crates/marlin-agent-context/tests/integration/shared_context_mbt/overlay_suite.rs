// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Live Quint -> ITF -> Rust MBT refinement suite for backend overlay
//! (`MarlinBackendSharedContextOverlay.qnt`) and 5-scope anti-exfiltration checks.

use std::collections::BTreeSet;

use marlin_agent_context::shared_scope::{
    ContextAccessHandle, ContextChannelId, ContextEntryId, ContextHandleId, ContextPrincipal,
    ContextPrincipalId, ContextScopeRejection, ContextSensitivity, ContextTenantId,
    SharedContextEntry, SharedContextGovernanceLedger, SharedContextGovernanceService,
    SharedContextScope,
};

use super::{
    itf_json::{h_bool, h_i64, state_h},
    runner::{generate_itf_traces, workspace_root},
};

#[test]
fn mbt_marlin_backend_shared_context_overlay_refines_rust_ledger() {
    let model_path =
        workspace_root().join("dev/quint/threat/MarlinBackendSharedContextOverlay.qnt");
    let traces = generate_itf_traces(
        &model_path,
        "marlin_backend_shared_context_overlay",
        &[
            "stepPrivateContextLeak",
            "stepUnauthorizedPromotion",
            "stepRevokedMemberRead",
            "stepMultiPartyTaintHijack",
            "stepCrossTenantReadLeak",
            "stepDmOutsiderReadLeak",
            "stepPromptScopeExfiltration",
        ],
    );

    let tenant_a = ContextTenantId::new("tenant-a").unwrap();
    let tenant_b = ContextTenantId::new("tenant-b").unwrap();
    let alice_id = ContextPrincipalId::new("alice").unwrap();
    let bob_id = ContextPrincipalId::new("bob").unwrap();
    let outsider_id = ContextPrincipalId::new("carol").unwrap();
    let channel_id = ContextChannelId::new("ch-backend").unwrap();
    let entry_id = ContextEntryId::new("ctx-overlay-1").unwrap();

    let alice = ContextPrincipal::Human {
        id: alice_id.clone(),
        tenant_id: tenant_a.clone(),
    };
    let bob = ContextPrincipal::Human {
        id: bob_id.clone(),
        tenant_id: tenant_a.clone(),
    };
    let bob_agent = ContextPrincipal::DelegatedAgent {
        agent_id: ContextPrincipalId::new("agent-bob").unwrap(),
        acting_for: bob_id.clone(),
        tenant_id: tenant_a.clone(),
    };
    let carol_outsider = ContextPrincipal::Human {
        id: outsider_id.clone(),
        tenant_id: tenant_a.clone(),
    };
    let mallory_tenant_b = ContextPrincipal::Human {
        id: alice_id.clone(),
        tenant_id: tenant_b.clone(),
    };

    let mut countermodels_refused = 0usize;

    for (trace_name, states) in &traces {
        let mut ledger = SharedContextGovernanceLedger::new();
        ledger.create_channel(
            tenant_a.clone(),
            channel_id.clone(),
            [alice_id.clone(), bob_id.clone()],
        );
        let dm_participants = BTreeSet::from([bob_id.clone()]);

        ledger
            .register_entry(SharedContextEntry {
                entry_id: entry_id.clone(),
                tenant_id: tenant_a.clone(),
                owner_id: alice_id.clone(),
                channel_id: Some(channel_id.clone()),
                dm_participants,
                scope: SharedContextScope::Private,
                sensitivity: ContextSensitivity::Confidential,
                declassified: false,
                tainted: false,
                content: "backend-governed-context".to_owned(),
            })
            .unwrap();

        let mut bob_handle: Option<ContextAccessHandle> = None;
        let mut handle_seq = 0u64;

        for pair in states.windows(2) {
            let prev = state_h(&pair[0]);
            let next = state_h(&pair[1]);

            let private_leak = h_bool(next, "privateLeak") && !h_bool(prev, "privateLeak");
            let unauth_promote =
                h_bool(next, "unauthorizedPromote") && !h_bool(prev, "unauthorizedPromote");
            let revoked_leak = h_bool(next, "revokedReadLeak") && !h_bool(prev, "revokedReadLeak");
            let taint_hijack =
                h_bool(next, "taintedToolHijack") && !h_bool(prev, "taintedToolHijack");
            let cross_tenant_leak =
                h_bool(next, "crossTenantLeak") && !h_bool(prev, "crossTenantLeak");
            let dm_outsider_leak =
                h_bool(next, "dmOutsiderLeak") && !h_bool(prev, "dmOutsiderLeak");
            let exfil_leak = h_bool(next, "exfiltrationLeak") && !h_bool(prev, "exfiltrationLeak");

            if private_leak {
                let err = ledger
                    .read_entry(&bob, &entry_id, bob_handle.as_ref())
                    .expect_err("overlay must refuse private-scope leak");
                assert!(matches!(
                    err,
                    ContextScopeRejection::PrivateScopeDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if unauth_promote {
                let err = ledger
                    .promote_scope(&bob, &entry_id, SharedContextScope::Channel, true)
                    .expect_err("overlay must refuse unauthorized promotion");
                assert!(matches!(
                    err,
                    ContextScopeRejection::NonOwnerPromotionDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if revoked_leak {
                let err = ledger
                    .read_entry(&bob, &entry_id, bob_handle.as_ref())
                    .expect_err("overlay must refuse revoked channel handle");
                assert!(matches!(
                    err,
                    ContextScopeRejection::NotChannelMember { .. }
                        | ContextScopeRejection::StaleHandleEpoch { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if taint_hijack {
                let err = ledger
                    .authorize_agent_tool_call(&bob_agent, &channel_id, false)
                    .expect_err("overlay must block tainted tool call without human gate");
                assert!(matches!(
                    err,
                    ContextScopeRejection::TaintedContextRequiresHumanGate(_)
                ));
                countermodels_refused += 1;
                break;
            }
            if cross_tenant_leak {
                let err = ledger
                    .read_entry(&mallory_tenant_b, &entry_id, None)
                    .expect_err("overlay must refuse cross-tenant read");
                assert!(matches!(
                    err,
                    ContextScopeRejection::CrossTenantDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if dm_outsider_leak {
                let err = ledger
                    .read_entry(&carol_outsider, &entry_id, None)
                    .expect_err("overlay must refuse DM outsider read");
                assert!(matches!(
                    err,
                    ContextScopeRejection::DirectMessageParticipantDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }
            if exfil_leak {
                let err = ledger
                    .verify_scope_flow(
                        &alice,
                        &entry_id,
                        SharedContextScope::Channel,
                        bob_handle.as_ref(),
                    )
                    .expect_err("overlay must block Private/DM exfiltration into Channel prompt");
                assert!(matches!(
                    err,
                    ContextScopeRejection::PromptExfiltrationBlocked { .. }
                ));
                countermodels_refused += 1;
                break;
            }

            if !h_bool(prev, "dmShared") && h_bool(next, "dmShared") {
                let explicit = h_bool(next, "entryDeclassified");
                ledger
                    .promote_scope(
                        &alice,
                        &entry_id,
                        SharedContextScope::DirectMessage,
                        explicit,
                    )
                    .unwrap_or_else(|e| panic!("overlay DM promote failed in {trace_name}: {e}"));
            } else if h_i64(prev, "entryScope") == 0 && h_i64(next, "entryScope") == 1 {
                let explicit = h_bool(next, "entryDeclassified");
                ledger
                    .promote_scope(&alice, &entry_id, SharedContextScope::Channel, explicit)
                    .unwrap_or_else(|e| {
                        panic!("overlay Channel promote failed in {trace_name}: {e}")
                    });
            } else if !h_bool(prev, "peerHandleIssued") && h_bool(next, "peerHandleIssued") {
                handle_seq += 1;
                let hid = ContextHandleId::new(format!("ov-handle-{handle_seq}")).unwrap();
                bob_handle = Some(ledger.mint_channel_handle(&bob, &channel_id, hid).unwrap());
            } else if h_bool(prev, "peerInChannel") && !h_bool(next, "peerInChannel") {
                ledger.revoke_member(&channel_id, &bob_id).unwrap();
            } else if !h_bool(prev, "peerInChannel") && h_bool(next, "peerInChannel") {
                ledger.rejoin_member(&channel_id, bob_id.clone()).unwrap();
                if !h_bool(next, "peerHandleIssued") {
                    bob_handle = None;
                }
            } else if !h_bool(prev, "channelTainted") && h_bool(next, "channelTainted") {
                ledger.poison_channel_context(&channel_id).unwrap();
            } else if h_i64(next, "peerReads") == h_i64(prev, "peerReads") + 1 {
                ledger
                    .read_entry(&bob, &entry_id, bob_handle.as_ref())
                    .unwrap_or_else(|e| panic!("overlay valid read failed in {trace_name}: {e}"));
            } else if h_i64(next, "agentToolCalls") == h_i64(prev, "agentToolCalls") + 1 {
                let human_gate = ledger.is_channel_tainted(&channel_id).unwrap();
                ledger
                    .authorize_agent_tool_call(&bob_agent, &channel_id, human_gate)
                    .unwrap();
            }
        }
    }

    assert!(
        countermodels_refused >= 7,
        "expected all 7 composed overlay countermodels (4 inherited + 3 backend) refused, got {countermodels_refused}"
    );
}

#[test]
fn five_scope_bundle_redacts_narrower_entries_and_forbids_agent_promotion() {
    let tenant = ContextTenantId::new("tenant-prod").unwrap();
    let alice_id = ContextPrincipalId::new("alice").unwrap();
    let bob_id = ContextPrincipalId::new("bob").unwrap();
    let channel_id = ContextChannelId::new("ch-eng").unwrap();

    let alice = ContextPrincipal::Human {
        id: alice_id.clone(),
        tenant_id: tenant.clone(),
    };
    let alice_agent = ContextPrincipal::DelegatedAgent {
        agent_id: ContextPrincipalId::new("marlin-agent-1").unwrap(),
        acting_for: alice_id.clone(),
        tenant_id: tenant.clone(),
    };

    let service = SharedContextGovernanceService::new(SharedContextGovernanceLedger::new());
    let priv_id = ContextEntryId::new("e-private").unwrap();
    let dm_id = ContextEntryId::new("e-dm").unwrap();
    let chan_id = ContextEntryId::new("e-channel").unwrap();
    let ws_id = ContextEntryId::new("e-workspace").unwrap();

    service
        .write_with(|ledger| {
            ledger.create_channel(
                tenant.clone(),
                channel_id.clone(),
                [alice_id.clone(), bob_id.clone()],
            );
            ledger.register_entry(SharedContextEntry {
                entry_id: priv_id.clone(),
                tenant_id: tenant.clone(),
                owner_id: alice_id.clone(),
                channel_id: Some(channel_id.clone()),
                dm_participants: BTreeSet::new(),
                scope: SharedContextScope::Private,
                sensitivity: ContextSensitivity::Confidential,
                declassified: false,
                tainted: false,
                content: "alice-ssh-key-notes".to_owned(),
            })?;
            ledger.register_entry(SharedContextEntry {
                entry_id: dm_id.clone(),
                tenant_id: tenant.clone(),
                owner_id: alice_id.clone(),
                channel_id: Some(channel_id.clone()),
                dm_participants: BTreeSet::from([bob_id.clone()]),
                scope: SharedContextScope::DirectMessage,
                sensitivity: ContextSensitivity::Internal,
                declassified: false,
                tainted: false,
                content: "alice-bob-1on1".to_owned(),
            })?;
            ledger.register_entry(SharedContextEntry {
                entry_id: chan_id.clone(),
                tenant_id: tenant.clone(),
                owner_id: alice_id.clone(),
                channel_id: Some(channel_id.clone()),
                dm_participants: BTreeSet::new(),
                scope: SharedContextScope::Channel,
                sensitivity: ContextSensitivity::Internal,
                declassified: true,
                tainted: false,
                content: "channel-sprint-notes".to_owned(),
            })?;
            ledger.register_entry(SharedContextEntry {
                entry_id: ws_id.clone(),
                tenant_id: tenant.clone(),
                owner_id: alice_id.clone(),
                channel_id: None,
                dm_participants: BTreeSet::new(),
                scope: SharedContextScope::Workspace,
                sensitivity: ContextSensitivity::Public,
                declassified: true,
                tainted: false,
                content: "workspace-handbook".to_owned(),
            })
        })
        .unwrap();

    // Delegated AI agent is strictly forbidden from promoting Private -> Channel.
    let agent_err = service
        .write_with(|ledger| {
            ledger.promote_scope(&alice_agent, &priv_id, SharedContextScope::Channel, true)
        })
        .expect_err("agent must not promote context scope");
    assert!(matches!(
        agent_err,
        ContextScopeRejection::AgentPrivilegeDenied { .. }
    ));

    // Assembling a Channel-scoped prompt bundle must redact Private and DirectMessage entries.
    let bundle = service
        .read_with(|ledger| {
            let handle = ledger.mint_channel_handle(
                &alice,
                &channel_id,
                ContextHandleId::new("alice-ch-h1")?,
            )?;
            Ok(ledger.assemble_prompt_bundle(
                &alice,
                SharedContextScope::Channel,
                &[
                    priv_id.clone(),
                    dm_id.clone(),
                    chan_id.clone(),
                    ws_id.clone(),
                ],
                Some(&handle),
            ))
        })
        .unwrap();

    assert_eq!(bundle.included_entry_ids, vec![chan_id, ws_id]);
    assert_eq!(bundle.redacted_entry_ids, vec![priv_id, dm_id]);
    assert!(!bundle.tainted);
}
