// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Storage trait contracts (`SessionEventStore` and `AgentStorage`) and event header projections.

use super::pagination::{
    MemoryProposalCursor, MemoryProposalPageRequest, SessionEventCursor, SessionEventPageRequest,
    SessionPageRequest, StoragePage, TopologyEdgeCursor, TopologyEdgePageRequest, VisibilityCursor,
    VisibilityPageRequest,
};
use super::types::{
    AgentId, ArtifactHash, ArtifactPointerKey, ArtifactPointerRecord, ArtifactPointerUpdate,
    ArtifactPutOutcome, ArtifactRecord, EventId, MemoryProposalRecord, ProjectId,
    SessionEventBatchWriteReceipt, SessionEventCount, SessionEventKind, SessionEventRecord,
    SessionId, StorageFuture, TopologyEdgeRecord, TurnId, VisibilityReceipt,
};

/// Identity and kind of a committed event without its body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionEventHeader {
    pub agent_id: AgentId,
    pub cursor: SessionEventCursor,
    pub event_kind: SessionEventKind,
    pub causality_parent_event_id: Option<EventId>,
}

/// Ordered, atomic session event persistence. Implementations may own only
/// session records without providing artifact, memory or topology storage.
pub trait SessionEventStore: Send + Sync {
    /// Seek to the last event in the half-open turn range for one Session.
    fn latest_session_event_header<'a>(
        &'a self,
        project: &'a ProjectId,
        session: &'a SessionId,
        from_turn: &'a TurnId,
        before_turn: &'a TurnId,
    ) -> StorageFuture<'a, Option<SessionEventHeader>>;

    /// Counts committed session events. Under the append-only storage contract,
    /// a changed count reveals an append between two completed reads. This is
    /// not a transaction, a lease, or a cross-replica consistency guarantee.
    fn count_session_events<'a>(
        &'a self,
        project: &'a ProjectId,
        session: &'a SessionId,
    ) -> StorageFuture<'a, SessionEventCount>;

    fn list_sessions_page<'a>(
        &'a self,
        request: SessionPageRequest,
    ) -> StorageFuture<'a, StoragePage<SessionId, SessionId>>;

    fn append_session_event<'a>(&'a self, record: SessionEventRecord) -> StorageFuture<'a, ()>;

    fn append_session_events_atomically<'a>(
        &'a self,
        records: Vec<SessionEventRecord>,
    ) -> StorageFuture<'a, SessionEventBatchWriteReceipt>;

    /// For a byte-bounded request, report the last returned cursor when
    /// another record remains. An oversized first body returns an error.
    fn list_session_events_page<'a>(
        &'a self,
        request: SessionEventPageRequest,
    ) -> StorageFuture<'a, StoragePage<SessionEventRecord, SessionEventCursor>>;
}

/// Complete agent storage, composed from the session event store and the
/// separate artifact, visibility, memory and topology operations.
pub trait AgentStorage: SessionEventStore {
    fn put_artifact<'a>(&'a self, record: ArtifactRecord) -> StorageFuture<'a, ArtifactPutOutcome>;

    fn get_artifact<'a>(
        &'a self,
        project_id: &'a ProjectId,
        artifact_hash: &'a ArtifactHash,
    ) -> StorageFuture<'a, Option<ArtifactRecord>>;

    fn compare_and_swap_artifact_pointer<'a>(
        &'a self,
        update: ArtifactPointerUpdate,
    ) -> StorageFuture<'a, ArtifactPointerRecord>;

    fn get_artifact_pointer<'a>(
        &'a self,
        project_id: &'a ProjectId,
        pointer_key: &'a ArtifactPointerKey,
    ) -> StorageFuture<'a, Option<ArtifactPointerRecord>>;

    fn record_visibility<'a>(&'a self, receipt: VisibilityReceipt) -> StorageFuture<'a, ()>;

    fn list_visibility_page<'a>(
        &'a self,
        request: VisibilityPageRequest,
    ) -> StorageFuture<'a, StoragePage<VisibilityReceipt, VisibilityCursor>>;

    fn put_memory_proposal<'a>(&'a self, record: MemoryProposalRecord) -> StorageFuture<'a, ()>;

    fn list_memory_proposals_page<'a>(
        &'a self,
        request: MemoryProposalPageRequest,
    ) -> StorageFuture<'a, StoragePage<MemoryProposalRecord, MemoryProposalCursor>>;

    fn append_topology_edge<'a>(&'a self, record: TopologyEdgeRecord) -> StorageFuture<'a, ()>;

    fn list_topology_edges_page<'a>(
        &'a self,
        request: TopologyEdgePageRequest,
    ) -> StorageFuture<'a, StoragePage<TopologyEdgeRecord, TopologyEdgeCursor>>;
}
