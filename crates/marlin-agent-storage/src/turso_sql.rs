// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! SQL execution, retry backoff, transaction helpers, and row decoders for the Turso backend.

use std::time::Duration;

use mrr_data_backend::turso_driver as turso;

use crate::records::{
    EventId, SessionEventRecord, StorageError, StorageResult, StorageSchemaTable,
    VisibilityReceipt,
};

use super::TursoBatchTransactionMode;

pub(super) fn map_turso_error(error: turso::Error) -> StorageError {
    StorageError::Backend {
        message: format!("turso backend error: {error}"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ExecuteRetryOutcome {
    pub(super) rows_affected: u64,
    pub(super) retry_count: u32,
}

pub(super) enum BatchAttemptError {
    Backend(turso::Error),
    Domain(StorageError),
}

pub(super) async fn append_session_events_transaction(
    connection: &turso::Connection,
    transaction_mode: TursoBatchTransactionMode,
    records: &[SessionEventRecord],
) -> Result<u64, BatchAttemptError> {
    let mut unique_keys = std::collections::BTreeSet::new();
    if let Some(key) = records
        .iter()
        .map(SessionEventRecord::key)
        .find(|key| !unique_keys.insert(key.clone()))
    {
        return Err(BatchAttemptError::Domain(
            StorageError::DuplicateSessionEvent { key },
        ));
    }

    if transaction_mode == TursoBatchTransactionMode::Immediate {
        return append_session_events_native_transaction(connection, records).await;
    }
    connection
        .execute("BEGIN CONCURRENT", ())
        .await
        .map_err(BatchAttemptError::Backend)?;

    let mut statement = connection
        .prepare_cached(SESSION_EVENT_INSERT_SQL)
        .await
        .map_err(BatchAttemptError::Backend)?;
    let mut rows_affected = 0;
    for record in records {
        let affected = statement
            .execute(session_event_insert_params(record))
            .await
            .map_err(BatchAttemptError::Backend)?;
        if affected != 1 {
            connection
                .execute("ROLLBACK", ())
                .await
                .map_err(BatchAttemptError::Backend)?;
            return Err(BatchAttemptError::Domain(
                StorageError::DuplicateSessionEvent { key: record.key() },
            ));
        }
        rows_affected += affected;
    }

    connection
        .execute("COMMIT", ())
        .await
        .map_err(BatchAttemptError::Backend)?;
    Ok(rows_affected)
}

async fn append_session_events_native_transaction(
    connection: &turso::Connection,
    records: &[SessionEventRecord],
) -> Result<u64, BatchAttemptError> {
    let transaction = turso::transaction::Transaction::new_unchecked(
        connection,
        turso::transaction::TransactionBehavior::Immediate,
    )
    .await
    .map_err(BatchAttemptError::Backend)?;
    let mut statement = transaction
        .prepare(SESSION_EVENT_INSERT_SQL)
        .await
        .map_err(BatchAttemptError::Backend)?;
    let mut rows_affected = 0;
    for record in records {
        let affected = statement
            .execute(session_event_insert_params(record))
            .await
            .map_err(BatchAttemptError::Backend)?;
        if affected != 1 {
            drop(statement);
            transaction
                .rollback()
                .await
                .map_err(BatchAttemptError::Backend)?;
            return Err(BatchAttemptError::Domain(
                StorageError::DuplicateSessionEvent { key: record.key() },
            ));
        }
        rows_affected += affected;
    }
    drop(statement);
    transaction
        .commit()
        .await
        .map_err(BatchAttemptError::Backend)?;
    Ok(rows_affected)
}

const SESSION_EVENT_INSERT_SQL: &str = "INSERT OR IGNORE INTO session_events (
            project_id,
            session_id,
            agent_id,
            turn_id,
            event_id,
            event_kind,
            causality_parent_event_id,
            body,
            created_at_unix_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";

fn session_event_insert_params(record: &SessionEventRecord) -> Vec<turso::Value> {
    vec![
        text_value(record.project_id.clone()),
        text_value(record.session_id.clone()),
        text_value(record.agent_id.clone()),
        text_value(record.turn_id.clone()),
        text_value(record.event_id.clone()),
        turso::Value::Text(record.event_kind.clone()),
        optional_text_value(record.causality_parent_event_id.clone()),
        turso::Value::Blob(record.body.clone()),
        turso::Value::Integer(record.created_at_unix_ms),
    ]
}

pub(super) async fn execute_retrying(
    connection: &turso::Connection,
    sql: &str,
    mut params: impl FnMut() -> Vec<turso::Value>,
) -> StorageResult<ExecuteRetryOutcome> {
    const MAX_ATTEMPTS: u32 = 8;
    let mut retry_count = 0;

    for attempt in 0..MAX_ATTEMPTS {
        let execute_result = async {
            let mut statement = connection.prepare_cached(sql).await?;
            statement.execute(params()).await
        }
        .await;
        match execute_result {
            Ok(rows_affected) => {
                return Ok(ExecuteRetryOutcome {
                    rows_affected,
                    retry_count,
                });
            }
            Err(error) if is_retryable_turso_error(&error) && attempt + 1 < MAX_ATTEMPTS => {
                retry_count += 1;
                let backoff_ms = 1_u64 << attempt.min(5);
                tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            }
            Err(error) => return Err(map_turso_error(error)),
        }
    }

    Err(StorageError::Backend {
        message: "turso retry loop exhausted unexpectedly".to_string(),
    })
}

pub(super) fn is_retryable_turso_error(error: &turso::Error) -> bool {
    let message = error.to_string();
    message.contains("database is locked")
        || message.contains("busy")
        || message.contains("Busy")
        || message.contains("snapshot")
        || message.contains("Snapshot")
}

pub(super) async fn list_schema_tables(
    connection: &turso::Connection,
) -> StorageResult<Vec<StorageSchemaTable>> {
    let mut rows = connection
        .query(
            "SELECT name
            FROM sqlite_schema
            WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
            ORDER BY name",
            (),
        )
        .await
        .map_err(map_turso_error)?;

    let mut tables = Vec::new();
    while let Some(row) = rows.next().await.map_err(map_turso_error)? {
        tables.push(StorageSchemaTable {
            name: text_at(&row, 0)?,
        });
    }
    Ok(tables)
}

pub(super) async fn insert_visibility_receipt(
    connection: &turso::Connection,
    receipt: VisibilityReceipt,
) -> StorageResult<()> {
    execute_retrying(
        connection,
        "INSERT INTO visibility_receipts (
            project_id,
            receipt_id,
            receipt_kind,
            body,
            created_at_unix_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5)",
        || {
            vec![
                text_value(receipt.project_id.clone()),
                turso::Value::Text(receipt.receipt_id.clone()),
                turso::Value::Text(receipt.receipt_kind.clone()),
                turso::Value::Blob(receipt.body.clone()),
                turso::Value::Integer(receipt.created_at_unix_ms),
            ]
        },
    )
    .await?;
    Ok(())
}

pub(super) async fn insert_visibility_receipt_idempotent(
    connection: &turso::Connection,
    receipt: VisibilityReceipt,
) -> StorageResult<()> {
    execute_retrying(
        connection,
        "INSERT OR IGNORE INTO visibility_receipts (
            project_id,
            receipt_id,
            receipt_kind,
            body,
            created_at_unix_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5)",
        || {
            vec![
                text_value(receipt.project_id.clone()),
                turso::Value::Text(receipt.receipt_id.clone()),
                turso::Value::Text(receipt.receipt_kind.clone()),
                turso::Value::Blob(receipt.body.clone()),
                turso::Value::Integer(receipt.created_at_unix_ms),
            ]
        },
    )
    .await?;
    Ok(())
}

pub(super) async fn drain_rows(connection: &turso::Connection, sql: &str) -> StorageResult<()> {
    let mut rows = connection.query(sql, ()).await.map_err(map_turso_error)?;
    while rows.next().await.map_err(map_turso_error)?.is_some() {}
    Ok(())
}

pub(super) fn text_value<T: ToString>(value: T) -> turso::Value {
    turso::Value::Text(value.to_string())
}

pub(super) fn optional_text_value<T: ToString>(value: Option<T>) -> turso::Value {
    value.map_or(turso::Value::Null, text_value)
}

pub(super) fn text_at(row: &turso::Row, index: usize) -> StorageResult<String> {
    row.get_value(index)
        .map_err(map_turso_error)?
        .as_text()
        .cloned()
        .ok_or_else(|| StorageError::Backend {
            message: format!("expected text column at index {index}"),
        })
}

pub(super) fn optional_event_id_at(
    row: &turso::Row,
    index: usize,
) -> StorageResult<Option<EventId>> {
    let value = row.get_value(index).map_err(map_turso_error)?;
    value
        .as_text()
        .map(|value| EventId::new(value.clone()))
        .transpose()
}

pub(super) fn integer_at(row: &turso::Row, index: usize) -> StorageResult<i64> {
    row.get_value(index)
        .map_err(map_turso_error)?
        .as_integer()
        .copied()
        .ok_or_else(|| StorageError::Backend {
            message: format!("expected integer column at index {index}"),
        })
}

pub(super) fn u32_at(row: &turso::Row, index: usize) -> StorageResult<u32> {
    let value = integer_at(row, index)?;
    u32::try_from(value).map_err(|_| StorageError::Backend {
        message: format!("expected u32-compatible integer column at index {index}: {value}"),
    })
}

pub(super) fn blob_at(row: &turso::Row, index: usize) -> StorageResult<Vec<u8>> {
    row.get_value(index)
        .map_err(map_turso_error)?
        .as_blob()
        .cloned()
        .ok_or_else(|| StorageError::Backend {
            message: format!("expected blob column at index {index}"),
        })
}
