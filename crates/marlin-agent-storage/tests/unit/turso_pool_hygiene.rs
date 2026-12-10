// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! SM19 connection pool hygiene regression verifying dropped in-transaction leases
//! discard poisoned connections and replenish a clean lane without deadlock.

use std::time::Duration;

use super::{
    TursoAgentStorage, TursoAgentStorageConfig, TursoBatchTransactionMode, TursoConnectionPool,
    TursoOptimizationProfile, drain_rows,
};

#[tokio::test]
async fn sm19_dirty_tx_lease_drop_discards_poisoned_conn_and_replenishes_clean_lane() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("sm19-pool-hygiene.db");
    let storage = TursoAgentStorage::open_local(TursoAgentStorageConfig {
        path: db_path,
        optimization_profile: TursoOptimizationProfile::AsyncIoOnlyCompatibility,
        batch_transaction_mode: TursoBatchTransactionMode::Immediate,
    })
    .await
    .expect("open local turso storage");

    // Single-lane pool ensures the next acquire() would deterministically hit
    // the poisoned connection if Drop returned an in-transaction connection.
    let pool = TursoConnectionPool::new(&storage._database, 1)
        .await
        .expect("create 1-lane pool");

    {
        let mut dirty_lease = pool.acquire().await.expect("acquire first lease");
        dirty_lease
            .execute("BEGIN IMMEDIATE", ())
            .await
            .expect("start transaction");
        dirty_lease.mark_transaction_active();
        // Simulate caller cancellation mid-transaction: Drop without COMMIT/ROLLBACK.
    }

    // Next acquire must receive a replenished clean connection (not deadlock and
    // not fail with "cannot start a transaction within a transaction").
    let mut clean_lease = tokio::time::timeout(Duration::from_secs(5), pool.acquire())
        .await
        .expect("replenished lane must arrive without deadlock")
        .expect("acquire replenished lease");
    clean_lease
        .execute("BEGIN IMMEDIATE", ())
        .await
        .expect("fresh connection must start clean transaction without poisoning");
    clean_lease.mark_transaction_active();
    clean_lease
        .execute("COMMIT", ())
        .await
        .expect("commit clean transaction");
    clean_lease.mark_transaction_clean();
    drop(clean_lease);

    // Verify clean return still reuses the lane immediately without blocking.
    let reused = tokio::time::timeout(Duration::from_secs(2), pool.acquire())
        .await
        .expect("clean return must immediately make lane available")
        .expect("acquire reused lease");
    drain_rows(&reused, "SELECT 1")
        .await
        .expect("reused clean connection serves queries");
}
