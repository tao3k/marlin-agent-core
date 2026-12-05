// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
#![cfg(feature = "turso")]

use marlin_agent_storage::SessionEventStore;
use marlin_agent_storage::{
    AgentId, AgentStorage, ArtifactHash, ArtifactRecord, EventId, ProjectId, SessionEventRecord,
    SessionId, StorageResult, TurnId, TursoAgentStorage, TursoAgentStorageConfig,
    VisibilityReceipt,
};
use tempfile::tempdir;

fn project_id() -> ProjectId {
    ProjectId::new("project:ifc-policy-pack-storage").expect("valid project id")
}

fn session_id() -> SessionId {
    SessionId::new("session:ifc-policy-pack-projection").expect("valid session id")
}

fn agent_id() -> AgentId {
    AgentId::new("agent:ifc-policy-pack-projector").expect("valid agent id")
}

fn turn_id() -> TurnId {
    TurnId::new("turn:ifc-policy-pack-projection").expect("valid turn id")
}

fn event_id() -> EventId {
    EventId::new("event:ifc-policy-pack-projection").expect("valid event id")
}

fn artifact_hash() -> ArtifactHash {
    ArtifactHash::new("sha256:ifc-policy-pack-projection-001").expect("valid artifact hash")
}

fn projection_body() -> Vec<u8> {
    [
        "schema_id=marlin.ifc.policy-pack.projection-receipt.v1",
        "policy_pack=real-policy-basic",
        "compiler_receipt=policy-pack-compiler-receipt",
        "slot_merge_receipt=policy-pack-slot-merge-receipt",
        "failure_combination_receipt=policy-pack-failure-combination-receipt",
        "c_abi=json-free-scheme-types-to-rust-types",
    ]
    .join("\n")
    .into_bytes()
}

#[tokio::test]
async fn turso_persists_ifc_policy_pack_projection_as_artifact_and_visibility() -> StorageResult<()>
{
    let tempdir = tempdir().expect("tempdir should be available");
    let db_path = tempdir.path().join("ifc-policy-pack-storage.turso");
    let storage = TursoAgentStorage::open_local(TursoAgentStorageConfig { path: db_path.clone(), optimization_profile: marlin_agent_storage::TursoOptimizationProfile::AsyncIoWithMvccAndPassiveCheckpointExperimental, batch_transaction_mode: marlin_agent_storage::TursoBatchTransactionMode::Concurrent })
    .await?;

    let project_id = project_id();
    let session_id = session_id();
    let agent_id = agent_id();
    let turn_id = turn_id();
    let event_id = event_id();
    let artifact_hash = artifact_hash();
    let body = projection_body();

    storage
        .append_session_event(SessionEventRecord {
            project_id: project_id.clone(),
            session_id: session_id.clone(),
            agent_id: agent_id.clone(),
            turn_id,
            event_id: event_id.clone(),
            event_kind: marlin_agent_storage::SessionEventKind::new(
                "ifc.policy_pack.projection.compiled",
            )
            .unwrap(),
            causality_parent_event_id: None,
            body: b"policy-pack projection compiled without live LLM".to_vec(),
            created_at_unix_ms: 1_800_001_000_000,
        })
        .await?;

    let artifact = ArtifactRecord {
        project_id: project_id.clone(),
        artifact_hash: artifact_hash.clone(),
        artifact_kind: marlin_agent_storage::ArtifactKind::new(
            "ifc.policy_pack.projection_receipt",
        )
        .unwrap(),
        producer_session_id: session_id.clone(),
        producer_agent_id: agent_id.clone(),
        producer_event_id: event_id.clone(),
        media_type: marlin_agent_storage::ArtifactMediaType::new(
            "application/vnd.marlin.ifc.policy-pack-receipt+text",
        )
        .unwrap(),
        size_bytes: body.len() as u64,
        body: body.clone(),
        created_at_unix_ms: 1_800_001_000_001,
    };
    let artifact_outcome = storage.put_artifact(artifact.clone()).await?;
    assert!(artifact_outcome.inserted);
    assert_eq!(artifact_outcome.artifact, artifact);

    storage
        .record_visibility(VisibilityReceipt {
            project_id: project_id.clone(),
            receipt_id: "ifc-policy-pack-projection-storage-001".to_owned(),
            receipt_kind: marlin_agent_storage::VisibilityReceiptKind::new(
                "ifc.policy_pack.projection.stored",
            )
            .unwrap(),
            body: b"artifact=sha256:ifc-policy-pack-projection-001;schema=v1".to_vec(),
            created_at_unix_ms: 1_800_001_000_002,
        })
        .await?;

    drop(storage);

    let reopened = TursoAgentStorage::open_local(TursoAgentStorageConfig { path: db_path, optimization_profile: marlin_agent_storage::TursoOptimizationProfile::AsyncIoWithMvccAndPassiveCheckpointExperimental, batch_transaction_mode: marlin_agent_storage::TursoBatchTransactionMode::Concurrent })
    .await?;

    let events = reopened
        .list_session_events_page(marlin_agent_storage::SessionEventPageRequest::new(
            project_id.clone(),
            session_id.clone(),
            marlin_agent_storage::StoragePageLimit::MAXIMUM,
        ))
        .await?
        .items;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event_kind, "ifc.policy_pack.projection.compiled");
    assert_eq!(events[0].agent_id, agent_id);
    assert_eq!(events[0].event_id, event_id);

    let stored_artifact = reopened
        .get_artifact(&project_id, &artifact_hash)
        .await?
        .expect("IFC projection artifact should persist");
    assert_eq!(
        stored_artifact.artifact_kind,
        "ifc.policy_pack.projection_receipt"
    );
    assert_eq!(stored_artifact.body, body);
    assert_eq!(stored_artifact.producer_session_id, session_id);

    let visibility = reopened
        .list_visibility_page(marlin_agent_storage::VisibilityPageRequest::new(
            project_id.clone(),
            marlin_agent_storage::StoragePageLimit::MAXIMUM,
        ))
        .await?
        .items;
    assert!(visibility.iter().any(|receipt| {
        receipt.receipt_kind == "ifc.policy_pack.projection.stored"
            && String::from_utf8_lossy(&receipt.body).contains("schema=v1")
    }));

    Ok(())
}
