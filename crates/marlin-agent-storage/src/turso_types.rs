// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Configuration, optimization profile, embedding, and receipt types for the Turso backend.

use std::path::PathBuf;

use crate::records::{MemoryKey, ProjectId, StorageError, StorageResult};

/// Configuration for opening a local Turso-backed agent storage database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TursoAgentStorageConfig {
    pub path: PathBuf,
    pub optimization_profile: TursoOptimizationProfile,
    pub batch_transaction_mode: TursoBatchTransactionMode,
}

/// Validated remote endpoint URL for Turso sync replication.
#[cfg(feature = "turso-sync")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TursoSyncRemoteUrl(String);

#[cfg(feature = "turso-sync")]
impl TursoSyncRemoteUrl {
    pub fn new(value: impl Into<String>) -> StorageResult<Self> {
        let value = value.into();
        if value.is_empty() || value.bytes().any(|byte| byte <= 0x20 || byte == 0x7f) {
            return Err(StorageError::InvalidSyncConfiguration {
                reason: "remote URL must not contain whitespace or control characters",
            });
        }
        let (scheme, rest) = split_sync_scheme(&value)?;
        let host = parse_sync_host(rest)?;
        if scheme == "http" && !is_loopback_sync_host(host) {
            return Err(StorageError::InvalidSyncConfiguration {
                reason: "cleartext http:// remote URL is permitted only for loopback hosts",
            });
        }
        Ok(Self(value))
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(feature = "turso-sync")]
fn split_sync_scheme(value: &str) -> StorageResult<(&'static str, &str)> {
    if let Some(rest) = value.strip_prefix("libsql://") {
        return Ok(("libsql", rest));
    }
    if let Some(rest) = value.strip_prefix("https://") {
        return Ok(("https", rest));
    }
    if let Some(rest) = value.strip_prefix("http://") {
        return Ok(("http", rest));
    }
    Err(StorageError::InvalidSyncConfiguration {
        reason: "remote URL must use libsql, https, or loopback http",
    })
}

#[cfg(feature = "turso-sync")]
fn parse_sync_host(rest: &str) -> StorageResult<&str> {
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(StorageError::InvalidSyncConfiguration {
            reason: "remote URL must have a non-empty host without embedded userinfo",
        });
    }
    let host = if authority.starts_with('[') {
        let close_idx = authority
            .find(']')
            .ok_or(StorageError::InvalidSyncConfiguration {
                reason: "remote URL has malformed IPv6 host",
            })?;
        &authority[..=close_idx]
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return Err(StorageError::InvalidSyncConfiguration {
            reason: "remote URL host must not be empty",
        });
    }
    Ok(host)
}

#[cfg(feature = "turso-sync")]
fn is_loopback_sync_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "localhost" || lower == "127.0.0.1" || lower == "[::1]"
}

/// Redacted bearer authentication token for Turso remote sync endpoints.
#[cfg(feature = "turso-sync")]
#[derive(Clone, PartialEq, Eq)]
pub struct TursoSyncAuthToken(String);

#[cfg(feature = "turso-sync")]
impl TursoSyncAuthToken {
    pub fn new(value: impl Into<String>) -> StorageResult<Self> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(StorageError::InvalidSyncConfiguration {
                reason: "auth token must not be empty",
            });
        }
        Ok(Self(value))
    }

    pub(super) fn expose(&self) -> &str {
        &self.0
    }
}

#[cfg(feature = "turso-sync")]
impl std::fmt::Debug for TursoSyncAuthToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TursoSyncAuthToken([REDACTED])")
    }
}

/// Configuration for opening a sync-backed Turso agent storage instance.
#[cfg(feature = "turso-sync")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TursoSyncAgentStorageConfig {
    pub path: PathBuf,
    pub remote_url: TursoSyncRemoteUrl,
    pub auth_token: TursoSyncAuthToken,
    pub bootstrap_if_empty: bool,
}

/// Telemetry receipt reported after inspecting or driving Turso remote sync.
#[cfg(feature = "turso-sync")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TursoSyncStatsReceipt {
    pub network_received_bytes: u64,
    pub network_sent_bytes: u64,
    pub main_wal_size: u64,
    pub revision: Option<String>,
    pub last_pull_unix_time: Option<i64>,
    pub last_push_unix_time: Option<i64>,
}

/// Asynchronous I/O operating mode enabled on Turso connections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TursoAsyncIoMode {
    Enabled,
}

/// Multi-version concurrency control mode configured for a Turso database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TursoMvccMode {
    Required,
    DisabledForCompatibility,
}

/// Checkpoint strategy applied when MVCC mode is active on Turso.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TursoMvccCheckpointMode {
    Blocking,
    PassiveExperimental,
}

/// Prepared statement caching strategy used by Turso connection lanes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TursoStatementCacheMode {
    PreparedCachedPerConnection,
}

/// Transaction isolation mode used for atomic multi-event session writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TursoBatchTransactionMode {
    Immediate,
    Concurrent,
}

/// Predefined Turso storage optimization profile combining I/O, MVCC, and lane tuning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TursoOptimizationProfile {
    AsyncIoOnlyCompatibility,
    AsyncIoWithMvcc,
    AsyncIoWithMvccAndPassiveCheckpointExperimental,
}

impl TursoOptimizationProfile {
    pub const fn receipt(self) -> TursoOptimizationReceipt {
        match self {
            Self::AsyncIoOnlyCompatibility => TursoOptimizationReceipt {
                async_io: TursoAsyncIoMode::Enabled,
                mvcc: TursoMvccMode::DisabledForCompatibility,
                mvcc_checkpoint: TursoMvccCheckpointMode::Blocking,
                connection_lanes: 1,
                statement_cache: TursoStatementCacheMode::PreparedCachedPerConnection,
            },
            Self::AsyncIoWithMvcc => TursoOptimizationReceipt {
                async_io: TursoAsyncIoMode::Enabled,
                mvcc: TursoMvccMode::Required,
                mvcc_checkpoint: TursoMvccCheckpointMode::Blocking,
                connection_lanes: 4,
                statement_cache: TursoStatementCacheMode::PreparedCachedPerConnection,
            },
            Self::AsyncIoWithMvccAndPassiveCheckpointExperimental => TursoOptimizationReceipt {
                async_io: TursoAsyncIoMode::Enabled,
                mvcc: TursoMvccMode::Required,
                mvcc_checkpoint: TursoMvccCheckpointMode::PassiveExperimental,
                connection_lanes: 4,
                statement_cache: TursoStatementCacheMode::PreparedCachedPerConnection,
            },
        }
    }
}

/// Resolved receipt describing the active Turso optimization settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TursoOptimizationReceipt {
    pub async_io: TursoAsyncIoMode,
    pub mvcc: TursoMvccMode,
    pub mvcc_checkpoint: TursoMvccCheckpointMode,
    pub connection_lanes: usize,
    pub statement_cache: TursoStatementCacheMode,
}

/// Receipt summarizing one atomic Turso session event batch write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TursoBatchWriteReceipt {
    pub transaction_mode: TursoBatchTransactionMode,
    pub item_count: usize,
    pub rows_affected: u64,
    pub retry_count: u32,
}

/// Validated non-empty finite dense vector stored for Turso memory search.
#[derive(Clone, Debug, PartialEq)]
pub struct TursoMemoryEmbedding(Vec<f32>);

impl TursoMemoryEmbedding {
    pub fn new(values: Vec<f32>) -> StorageResult<Self> {
        if values.is_empty() {
            return Err(StorageError::InvalidEmbedding {
                reason: "vector must not be empty",
            });
        }
        if values.iter().any(|value| !value.is_finite()) {
            return Err(StorageError::InvalidEmbedding {
                reason: "all components must be finite",
            });
        }
        Ok(Self(values))
    }

    pub fn dimension(&self) -> usize {
        self.0.len()
    }

    pub(super) fn json(&self) -> StorageResult<String> {
        serde_json::to_string(&self.0).map_err(|error| StorageError::Backend {
            message: format!("failed to serialize memory embedding: {error}"),
        })
    }
}

/// Persisted vector embedding associated with a project memory key.
#[derive(Clone, Debug, PartialEq)]
pub struct TursoMemoryEmbeddingRecord {
    pub project_id: ProjectId,
    pub memory_key: MemoryKey,
    pub embedding: TursoMemoryEmbedding,
    pub updated_at_unix_ms: i64,
}

/// Validated top-k limit (`1..=100`) for Turso memory vector similarity queries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TursoMemorySearchLimit(u32);

impl TursoMemorySearchLimit {
    pub fn new(limit: u32) -> StorageResult<Self> {
        if !(1..=100).contains(&limit) {
            return Err(StorageError::InvalidMemorySearchLimit { limit });
        }
        Ok(Self(limit))
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Query envelope requesting top-k cosine-nearest memory keys for a project.
#[derive(Clone, Debug, PartialEq)]
pub struct TursoMemorySearchRequest {
    pub project_id: ProjectId,
    pub embedding: TursoMemoryEmbedding,
    pub limit: TursoMemorySearchLimit,
}

/// Ranked memory match returned by a Turso vector similarity search.
#[derive(Clone, Debug, PartialEq)]
pub struct TursoMemorySearchMatch {
    pub memory_key: MemoryKey,
    pub cosine_distance: f64,
    pub updated_at_unix_ms: i64,
}

/// Compile-time availability status of the optional `turso-sync` feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TursoSyncFeatureStatus {
    NotCompiled,
    Compiled,
}

/// Availability status of low-level Turso SDK telemetry hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TursoSdkTelemetryStatus {
    NotExposedBySdk,
}

/// Operational capability snapshot reported by an opened Turso backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TursoOperationalReceipt {
    pub optimization: TursoOptimizationReceipt,
    pub sync_feature: TursoSyncFeatureStatus,
    pub checkpoint_mode: TursoMvccCheckpointMode,
    pub checkpoint_stats: TursoSdkTelemetryStatus,
    pub database_stats: TursoSdkTelemetryStatus,
}

/// Named transactional storage operation recorded in Turso audit receipts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TursoTransactionOperation {
    ArtifactPointerCompareAndSwap,
}

impl TursoTransactionOperation {
    const fn as_str(self) -> &'static str {
        match self {
            Self::ArtifactPointerCompareAndSwap => "artifact_pointer.cas",
        }
    }
}

/// Outcome of a transactional Turso operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TursoTransactionStatus {
    Committed,
    Conflict,
}

impl TursoTransactionStatus {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Committed => "committed",
            Self::Conflict => "conflict",
        }
    }
}

/// Structured audit receipt capturing the outcome and retries of a Turso transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TursoTransactionReceipt {
    pub operation: TursoTransactionOperation,
    pub status: TursoTransactionStatus,
    pub retry_count: u32,
    pub rows_affected: u64,
}

impl TursoTransactionReceipt {
    pub fn visibility_body(self) -> Vec<u8> {
        format!(
            "operation={}\nstatus={}\nretry_count={}\nrows_affected={}\n",
            self.operation.as_str(),
            self.status.as_str(),
            self.retry_count,
            self.rows_affected,
        )
        .into_bytes()
    }
}
