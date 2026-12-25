use super::*;
use aven_core::sync::client::coordination;

/// A load during another process's sync round can't read the server, and the
/// round may commit nothing else once it is over.
#[tokio::test]
async fn bookkeeping_counts_after_a_load_that_a_sync_operation_kept_short() {
    let (dir, pool, mut store) = test_store_with_pool().await;
    sqlx::query(
        "INSERT INTO local_peer_enrollment(singleton, identity, client_id, role)
         VALUES (1, zeroblob(32), 'client', 'peer')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let host = Database::open(&dir.path().join("test.db")).await.unwrap();
    host.record_host_start(7, "daemon", "0.1.0", &[], 1, None)
        .await
        .unwrap();
    store.watch_outside_writes().await.unwrap();

    let round = coordination::try_acquire(&host).unwrap().unwrap();
    store.refresh(None).await.unwrap();
    assert!(store.sync_status.association_unread);
    drop(round);
    host.record_host_heartbeat(7, 2, None).await.unwrap();
    assert!(store.outside_writes().await.unwrap());

    store.refresh(None).await.unwrap();
    assert!(!store.sync_status.association_unread);
    host.record_host_heartbeat(7, 3, None).await.unwrap();
    assert!(!store.outside_writes().await.unwrap());
}
