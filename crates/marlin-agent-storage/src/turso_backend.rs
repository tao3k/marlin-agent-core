// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Turso storage backend facade owning connection pooling, database authority, and module wiring.

#[path = "turso_operations.rs"]
mod operations;
#[path = "turso_schema.rs"]
mod schema;
#[path = "turso_session_store.rs"]
mod session_store;
#[path = "turso_sql.rs"]
mod sql;
#[path = "turso_storage.rs"]
mod storage;
#[path = "turso_types.rs"]
mod types;

use std::path::PathBuf;
use std::time::Duration;

use mrr_data_backend::turso_driver as turso;
use schema::STORAGE_SCHEMA;
use sql::{
    BatchAttemptError, append_session_events_transaction, blob_at, drain_rows, execute_retrying,
    insert_visibility_receipt, insert_visibility_receipt_idempotent, integer_at,
    is_retryable_turso_error, list_schema_tables, map_turso_error, optional_event_id_at,
    optional_text_value, text_at, text_value, u32_at,
};

use crate::records::{
    AgentId, AgentStorage, ArtifactHash, ArtifactKind, ArtifactMediaType, ArtifactPointerKey,
    ArtifactPointerRecord, ArtifactPointerUpdate, ArtifactPutOutcome, ArtifactRecord, EventId,
    MemoryKey, MemoryKind, MemoryProposalId, MemoryProposalRecord, MemoryProposalStatus, ProjectId,
    SessionEventKind, SessionEventRecord, SessionEventStore, SessionId, StorageError, StorageFuture,
    StorageResult, StorageSchemaSnapshot, TopologyEdgeId, TopologyEdgeKind, TopologyEdgeRecord,
    TopologyNodeId, TurnId, VisibilityReceipt, VisibilityReceiptKind,
};

pub use types::{
    TursoAgentStorageConfig, TursoAsyncIoMode, TursoBatchTransactionMode, TursoBatchWriteReceipt,
    TursoMemoryEmbedding, TursoMemoryEmbeddingRecord, TursoMemorySearchLimit,
    TursoMemorySearchMatch, TursoMemorySearchRequest, TursoMvccCheckpointMode, TursoMvccMode,
    TursoOperationalReceipt, TursoOptimizationProfile, TursoOptimizationReceipt,
    TursoSdkTelemetryStatus, TursoStatementCacheMode, TursoSyncFeatureStatus,
    TursoTransactionOperation, TursoTransactionReceipt, TursoTransactionStatus,
};
#[cfg(feature = "turso-sync")]
pub use types::{
    TursoSyncAgentStorageConfig, TursoSyncAuthToken, TursoSyncRemoteUrl, TursoSyncStatsReceipt,
};

/// Durable Turso-backed implementation of `AgentStorage` and `SessionEventStore`.
#[derive(Clone)]
pub struct TursoAgentStorage {
    _database: TursoDatabaseAuthority,
    connections: TursoConnectionPool,
    config: TursoAgentStorageConfig,
}

#[derive(Clone)]
enum TursoDatabaseAuthority {
    Local(turso::Database),
    #[cfg(feature = "turso-sync")]
    Sync(turso::sync::Database),
}

impl TursoDatabaseAuthority {
    async fn connect(&self) -> StorageResult<turso::Connection> {
        match self {
            Self::Local(database) => database.connect().map_err(map_turso_error),
            #[cfg(feature = "turso-sync")]
            Self::Sync(database) => database.connect().await.map_err(map_turso_error),
        }
    }
}

#[derive(Clone)]
struct TursoConnectionPool {
    database: TursoDatabaseAuthority,
    sender: tokio::sync::mpsc::Sender<turso::Connection>,
    receiver: std::sync::Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<turso::Connection>>>,
}

struct TursoConnectionLease {
    connection: Option<turso::Connection>,
    database: TursoDatabaseAuthority,
    sender: tokio::sync::mpsc::Sender<turso::Connection>,
    tx_active: bool,
}

impl TursoConnectionLease {
    pub(crate) fn mark_transaction_active(&mut self) {
        self.tx_active = true;
    }

    pub(crate) fn mark_transaction_clean(&mut self) {
        self.tx_active = false;
    }
}

impl TursoConnectionPool {
    async fn new(database: &TursoDatabaseAuthority, lane_count: usize) -> StorageResult<Self> {
        let lanes = lane_count.max(1);
        let (sender, receiver) = tokio::sync::mpsc::channel(lanes);
        for _ in 0..lanes {
            let connection = database.connect().await?;
            connection
                .busy_timeout(Duration::from_millis(100))
                .map_err(map_turso_error)?;
            sender.try_send(connection).map_err(|_| StorageError::Backend {
                message: "failed to initialize Turso connection pool".to_string(),
            })?;
        }
        Ok(Self {
            database: database.clone(),
            sender,
            receiver: std::sync::Arc::new(tokio::sync::Mutex::new(receiver)),
        })
    }

    async fn acquire(&self) -> StorageResult<TursoConnectionLease> {
        let connection =
            self.receiver
                .lock()
                .await
                .recv()
                .await
                .ok_or_else(|| StorageError::Backend {
                    message: "Turso connection pool closed unexpectedly".to_string(),
                })?;
        Ok(TursoConnectionLease {
            connection: Some(connection),
            database: self.database.clone(),
            sender: self.sender.clone(),
            tx_active: false,
        })
    }
}

impl std::ops::Deref for TursoConnectionLease {
    type Target = turso::Connection;

    fn deref(&self) -> &Self::Target {
        self.connection
            .as_ref()
            .expect("Turso connection lease must own a connection until drop")
    }
}

impl Drop for TursoConnectionLease {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            if !self.tx_active {
                let _ = self.sender.try_send(connection);
                return;
            }
            // Cancelled mid-transaction: never return a poisoned in-transaction
            // connection to the pool (SM19). Drop it and replenish the lane cleanly.
            drop(connection);
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let database = self.database.clone();
                let sender = self.sender.clone();
                handle.spawn(async move {
                    if let Ok(fresh) = database.connect().await {
                        let _ = fresh.busy_timeout(Duration::from_millis(100));
                        let _ = sender.send(fresh).await;
                    }
                });
            }
        }
    }
}

fn local_open_lock(path: &std::path::Path) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    type OpenLock = tokio::sync::Mutex<()>;
    type OpenLockRegistry = std::collections::HashMap<PathBuf, std::sync::Weak<OpenLock>>;

    static OPEN_LOCKS: std::sync::OnceLock<std::sync::Mutex<OpenLockRegistry>> =
        std::sync::OnceLock::new();

    let registry = OPEN_LOCKS.get_or_init(|| std::sync::Mutex::new(OpenLockRegistry::new()));
    let mut locks = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(path).and_then(std::sync::Weak::upgrade) {
        return lock;
    }

    let lock = std::sync::Arc::new(OpenLock::new(()));
    locks.insert(path.to_path_buf(), std::sync::Arc::downgrade(&lock));
    lock
}

#[cfg(test)]
#[path = "../tests/unit/turso_pool_hygiene.rs"]
mod sm19_pool_tests;
