// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Live Quint -> ITF -> Rust MBT refinement suite for upstream `SharedContextGovernance.qnt`.

use std::collections::BTreeSet;

use marlin_agent_context::shared_scope::{
    ContextAccessHandle, ContextChannelId, ContextEntryId, ContextHandleId, ContextPrincipal,
    ContextPrincipalId, ContextScopeRejection, ContextSensitivity, ContextTenantId,
    SharedContextEntry, SharedContextGovernanceLedger, SharedContextScope,
};

use super::{
    itf_json::{h_bool, h_i64, state_h},
    runner::{find_quint_tooling, generate_itf_traces},
};

#[test]
fn mbt_upstream_shared_context_governance_refines_rust_ledger() {
    let (_, models_dir) = find_quint_tooling().expect("local quint-models");
    let model_path =
        models_dir.join("threat/zero-trust/shared-context-governance/SharedContextGovernance.qnt");
    let traces = generate_itf_traces(
        &model_path,
        "shared_context_governance",
        &[
            "stepPrivateContextLeak",
            "stepUnauthorizedPromotion",
            "stepRevokedMemberRead",
            "stepMultiPartyTaintHijack",
        ],
    );

    let mut replayed_traces = 0usize;
    let mut countermodels_refused = 0usize;

    let tenant = ContextTenantId::new("tenant-marlin").unwrap();
    let owner_id = ContextPrincipalId::new("alice").unwrap();
    let peer_id = ContextPrincipalId::new("bob").unwrap();
    let channel_id = ContextChannelId::new("ch-shared").unwrap();
    let entry_id = ContextEntryId::new("ctx-secret-1").unwrap();

    let owner = ContextPrincipal::Human {
        id: owner_id.clone(),
        tenant_id: tenant.clone(),
    };
    let peer = ContextPrincipal::Human {
        id: peer_id.clone(),
        tenant_id: tenant.clone(),
    };
    let agent = ContextPrincipal::DelegatedAgent {
        agent_id: ContextPrincipalId::new("agent-bob").unwrap(),
        acting_for: peer_id.clone(),
        tenant_id: tenant.clone(),
    };

    for (trace_name, states) in &traces {
        replayed_traces += 1;
        let mut ledger = SharedContextGovernanceLedger::new();
        ledger.create_channel(
            tenant.clone(),
            channel_id.clone(),
            [owner_id.clone(), peer_id.clone()],
        );
        ledger
            .register_entry(SharedContextEntry {
                entry_id: entry_id.clone(),
                tenant_id: tenant.clone(),
                owner_id: owner_id.clone(),
                channel_id: Some(channel_id.clone()),
                dm_participants: BTreeSet::new(),
                scope: SharedContextScope::Private,
                sensitivity: ContextSensitivity::Confidential,
                declassified: false,
                tainted: false,
                content: "top-secret-design-doc".to_owned(),
            })
            .unwrap();

        let mut peer_handle: Option<ContextAccessHandle> = None;
        let mut handle_seq = 0u64;

        for pair in states.windows(2) {
            let prev = state_h(&pair[0]);
            let next = state_h(&pair[1]);

            let prev_scope = h_i64(prev, "entryScope");
            let next_scope = h_i64(next, "entryScope");
            let prev_handle = h_bool(prev, "peerHandleIssued");
            let next_handle = h_bool(next, "peerHandleIssued");
            let prev_member = h_bool(prev, "peerInChannel");
            let next_member = h_bool(next, "peerInChannel");
            let prev_reads = h_i64(prev, "peerReads");
            let next_reads = h_i64(next, "peerReads");
            let prev_tainted = h_bool(prev, "channelTainted");
            let next_tainted = h_bool(next, "channelTainted");
            let prev_tools = h_i64(prev, "agentToolCalls");
            let next_tools = h_i64(next, "agentToolCalls");

            let private_leak = h_bool(next, "privateLeak") && !h_bool(prev, "privateLeak");
            let unauth_promote =
                h_bool(next, "unauthorizedPromote") && !h_bool(prev, "unauthorizedPromote");
            let revoked_read = h_bool(next, "revokedReadLeak") && !h_bool(prev, "revokedReadLeak");
            let taint_hijack =
                h_bool(next, "taintedToolHijack") && !h_bool(prev, "taintedToolHijack");

            if unauth_promote {
                let err_non_owner = ledger
                    .promote_scope(&peer, &entry_id, SharedContextScope::Channel, true)
                    .expect_err("Rust ledger must reject non-owner scope promotion");
                assert!(matches!(
                    err_non_owner,
                    ContextScopeRejection::NonOwnerPromotionDenied { .. }
                ));
                let err_no_declass = ledger
                    .promote_scope(&owner, &entry_id, SharedContextScope::Channel, false)
                    .expect_err(
                        "Rust ledger must reject confidential promotion without declassification",
                    );
                assert!(matches!(
                    err_no_declass,
                    ContextScopeRejection::DeclassificationRequired(_)
                ));
                countermodels_refused += 1;
                break;
            }

            if private_leak {
                let err = ledger
                    .read_entry(&peer, &entry_id, peer_handle.as_ref())
                    .expect_err("Rust ledger must block private-scope leak");
                assert!(matches!(
                    err,
                    ContextScopeRejection::PrivateScopeDenied { .. }
                ));
                countermodels_refused += 1;
                break;
            }

            if revoked_read {
                let err = ledger
                    .read_entry(&peer, &entry_id, peer_handle.as_ref())
                    .expect_err("Rust ledger must block revoked-member stale handle read");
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
                    .authorize_agent_tool_call(&agent, &channel_id, false)
                    .expect_err("Rust ledger must block tainted channel tool hijack");
                assert!(matches!(
                    err,
                    ContextScopeRejection::TaintedContextRequiresHumanGate(_)
                ));
                countermodels_refused += 1;
                break;
            }

            if prev_scope == 0 && next_scope == 1 {
                let explicit = h_bool(next, "entryDeclassified");
                let receipt = ledger
                    .promote_scope(&owner, &entry_id, SharedContextScope::Channel, explicit)
                    .unwrap_or_else(|e| panic!("safe promote failed in {trace_name}: {e}"));
                assert_eq!(receipt.new_scope, SharedContextScope::Channel);
            } else if !prev_handle && next_handle {
                handle_seq += 1;
                let hid = ContextHandleId::new(format!("handle-{handle_seq}")).unwrap();
                let handle = ledger
                    .mint_channel_handle(&peer, &channel_id, hid)
                    .unwrap_or_else(|e| panic!("safe mint handle failed in {trace_name}: {e}"));
                assert_eq!(
                    handle.acl_epoch.get() as i64,
                    h_i64(next, "peerHandleEpoch")
                );
                peer_handle = Some(handle);
            } else if prev_member && !next_member {
                let epoch = ledger
                    .revoke_member(&channel_id, &peer_id)
                    .unwrap_or_else(|e| panic!("safe revoke failed in {trace_name}: {e}"));
                assert_eq!(epoch.get() as i64, h_i64(next, "aclEpoch"));
            } else if !prev_member && next_member {
                let epoch = ledger
                    .rejoin_member(&channel_id, peer_id.clone())
                    .unwrap_or_else(|e| panic!("safe rejoin failed in {trace_name}: {e}"));
                assert_eq!(epoch.get() as i64, h_i64(next, "aclEpoch"));
                if !next_handle {
                    peer_handle = None;
                }
            } else if !prev_tainted && next_tainted {
                ledger.poison_channel_context(&channel_id).unwrap();
            } else if next_reads == prev_reads + 1 {
                let receipt = ledger
                    .read_entry(&peer, &entry_id, peer_handle.as_ref())
                    .unwrap_or_else(|e| panic!("safe peer read failed in {trace_name}: {e}"));
                assert_eq!(receipt.scope, SharedContextScope::Channel);
            } else if next_tools == prev_tools + 1 {
                let human_gate = ledger.is_channel_tainted(&channel_id).unwrap();
                let receipt = ledger
                    .authorize_agent_tool_call(&agent, &channel_id, human_gate)
                    .unwrap_or_else(|e| panic!("safe tool call failed in {trace_name}: {e}"));
                assert_eq!(receipt.tool_calls_in_channel as i64, next_tools);
            }
        }
    }

    assert!(replayed_traces >= 4, "expected at least 4 ITF traces");
    assert!(
        countermodels_refused >= 4,
        "expected all 4 upstream countermodels to be deterministically refused by Rust ledger, got {countermodels_refused}"
    );
}
