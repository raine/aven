use super::*;

const PRIVATE_IN_MEMORY_INPUTS: &[&str] = &[
    ":memory:",
    "sqlite::memory:",
    "sqlite://:memory:",
    "file::memory:",
    "sqlite:file::memory:",
    "sqlite://file::memory:",
    "%3Amemory%3A",
    "sqlite:%3Amemory%3A",
    "sqlite://%3Amemory%3A",
    "file:%3Amemory%3A",
    "sqlite:file:%3Amemory%3A",
    "sqlite://file:%3Amemory%3A",
    "file::memory:?cache=private",
    "sqlite://?mode=memory&cache=private",
    "named?mode=memory&cache=private",
    "sqlite://named?mode=memory&cache=private",
    "sqlite://named?cache=private&mode=memory",
    "sqlite://named?mode=mem%6Fry&cache=private",
];

#[tokio::test]
async fn wal_readers_progress_while_writes_remain_serialized() {
    let temp = tempfile::tempdir().unwrap();
    let database = Database::open(&temp.path().join("concurrency.sqlite"))
        .await
        .unwrap();
    let mut writer = database.acquire_writer().await.unwrap();
    let mut tx = begin_immediate(&mut writer).await.unwrap();
    set_meta(&mut tx, "local_seq", "1").await.unwrap();

    let reader_database = database.clone();
    let reader = tokio::spawn(async move {
        let mut conn = reader_database.acquire_reader().await.unwrap();
        get_meta(&mut conn, "local_seq").await.unwrap()
    });
    let observed = tokio::time::timeout(Duration::from_secs(1), reader)
        .await
        .expect("reader should not wait for the writer")
        .unwrap();
    assert_eq!(observed.as_deref(), Some("0"));

    let second_writer_database = database.clone();
    let second_writer = tokio::spawn(async move {
        let mut conn = second_writer_database.acquire_writer().await.unwrap();
        let mut tx = begin_immediate(&mut conn).await.unwrap();
        set_meta(&mut tx, "local_seq", "2").await.unwrap();
        tx.commit().await.unwrap();
    });
    tokio::task::yield_now().await;
    assert!(!second_writer.is_finished());

    tx.commit().await.unwrap();
    drop(writer);
    tokio::time::timeout(Duration::from_secs(1), second_writer)
        .await
        .expect("second writer should proceed after the first commits")
        .unwrap();
    assert_eq!(
        database.meta("local_seq").await.unwrap().as_deref(),
        Some("2")
    );
}

#[test]
fn database_storage_follows_sqlx_connection_input_semantics() {
    for &input in PRIVATE_IN_MEMORY_INPUTS {
        let options = SqliteConnectOptions::from_str(input).unwrap();
        assert_eq!(
            database_storage(input, &options),
            DatabaseStorage::InMemory,
            "{input}"
        );
    }

    for input in [
        "mode=memory.sqlite",
        "ordinary-file::memory:.sqlite",
        "sqlite::memory:.sqlite",
        "/tmp/directory-mode=memory/database.sqlite",
    ] {
        let options = SqliteConnectOptions::from_str(input).unwrap();
        assert_eq!(
            database_storage(input, &options),
            DatabaseStorage::File,
            "{input}"
        );
    }
}

#[tokio::test]
async fn database_retains_canonical_file_identity() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("identity.sqlite");
    let database = Database::open(&path).await.unwrap();

    assert_eq!(
        database.file_identity(),
        Some(fs::canonicalize(&path).unwrap().as_path())
    );
}

#[tokio::test]
async fn in_memory_databases_have_no_file_identity() {
    for &input in PRIVATE_IN_MEMORY_INPUTS {
        let database = Database::open(Path::new(input)).await.unwrap();
        assert_eq!(database.file_identity(), None, "{input}");
    }
}

#[tokio::test]
async fn private_in_memory_inputs_keep_one_connection_and_one_schema() {
    for &input in PRIVATE_IN_MEMORY_INPUTS {
        let pool = open_db(Path::new(input)).await.unwrap();
        let pool_options = pool.options();
        assert_eq!(pool_options.get_min_connections(), 1, "{input}");
        assert_eq!(pool_options.get_max_connections(), 1, "{input}");
        assert_eq!(pool_options.get_idle_timeout(), None, "{input}");
        assert_eq!(pool_options.get_max_lifetime(), None, "{input}");
        assert_eq!(pool.size(), 1, "{input}");
        let mut first = pool.acquire().await.unwrap();
        let second_pool = pool.clone();
        let mut second = tokio::spawn(async move {
            let mut connection = second_pool.acquire().await.unwrap();
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM sqlite_schema WHERE name = 'acquisition_visibility'",
            )
            .fetch_one(&mut *connection)
            .await
            .unwrap()
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut second)
                .await
                .is_err(),
            "{input} opened another connection"
        );

        sqlx::query("CREATE TABLE acquisition_visibility(id INTEGER PRIMARY KEY)")
            .execute(&mut *first)
            .await
            .unwrap();
        drop(first);

        let visible = tokio::time::timeout(Duration::from_secs(1), second)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(visible, 1, "{input}");
    }
}

#[tokio::test]
async fn filesystem_lookalike_keeps_wal_and_concurrent_connections() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp
        .path()
        .join("ordinary-file::memory:-mode=memory.sqlite");
    let pool = open_db(&path).await.unwrap();
    let first = pool.acquire().await.unwrap();
    let mut second = tokio::time::timeout(Duration::from_secs(1), pool.acquire())
        .await
        .expect("file pool should allow a concurrent acquisition")
        .unwrap();
    let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&mut *second)
        .await
        .unwrap();

    assert_eq!(
        pool.options().get_max_connections(),
        FILE_DATABASE_CONNECTIONS
    );
    assert_eq!(journal_mode, "wal");
    drop(first);
    drop(second);
    pool.close().await;
}

#[tokio::test]
async fn file_connections_limit_retained_wal_after_large_transaction() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("wal-limit.sqlite");
    let database = Database::open(&path).await.unwrap();
    let mut connections = Vec::new();
    for _ in 0..FILE_DATABASE_CONNECTIONS {
        let mut conn = database.pool().acquire().await.unwrap();
        let limit: i64 = sqlx::query_scalar("PRAGMA journal_size_limit")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(limit, WAL_JOURNAL_SIZE_LIMIT as i64);
        connections.push(conn);
    }
    let conn = &mut *connections[0];
    // Keep the oversized WAL observable before explicitly checkpointing it.
    sqlx::query("PRAGMA wal_autocheckpoint=0")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE wal_payload(id INTEGER PRIMARY KEY, data BLOB NOT NULL)")
        .execute(&mut *conn)
        .await
        .unwrap();
    let payload_size = (WAL_JOURNAL_SIZE_LIMIT * 4) as i64;
    let mut tx = begin_immediate(conn).await.unwrap();
    sqlx::query("INSERT INTO wal_payload(data) VALUES (zeroblob(?))")
        .bind(payload_size)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let wal = wal_path(&path);
    assert!(fs::metadata(&wal).unwrap().len() > WAL_JOURNAL_SIZE_LIMIT * 4);

    let (busy, frames, checkpointed): (i64, i64, i64) =
        sqlx::query_as("PRAGMA wal_checkpoint(PASSIVE)")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
    assert_eq!(busy, 0);
    assert!(frames > 0);
    assert_eq!(checkpointed, frames);
    // SQLite applies journal_size_limit on the first commit reusing the WAL.
    sqlx::query("INSERT INTO wal_payload(data) VALUES (x'01')")
        .execute(&mut *conn)
        .await
        .unwrap();
    assert!(fs::metadata(&wal).unwrap().len() <= WAL_JOURNAL_SIZE_LIMIT);
    let stored_size: i64 = sqlx::query_scalar("SELECT length(data) FROM wal_payload WHERE id = 1")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(stored_size, payload_size);
    drop(connections);
    database.close().await;
}

#[test]
fn concurrent_first_opens_of_one_file_all_succeed() {
    for _ in 0..20 {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("aven.sqlite");
        let opens: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap()
                        .block_on(async { open_db(&path).await.map(|_| ()) })
                })
            })
            .collect();
        for open in opens {
            open.join().unwrap().unwrap();
        }
    }
}

#[tokio::test]
async fn recurrence_migration_enforces_schedule_immutability_and_task_conflict_compatibility() {
    let (_temp, mut conn) = crate::test_support::test_conn().await;
    sqlx::query(
        "INSERT INTO recurrence_series(
                workspace_id, id, title, description, project_id, priority, initial_status,
                frequency, interval, weekdays, timezone, start_on, available_local_time,
                due_policy, state, created_at, updated_at
             ) VALUES (
                '0000000000000000', '7KQ9A1X4MV2P8D6R', 'journal', '',
                '7KQ9A1X4MV2P8D6S', 'none', 'todo', 'daily', 1, '', 'UTC',
                '2026-07-20', '09:00:00', 'same_day', 'active', 't', 't'
             )",
    )
    .execute(&mut *conn)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO recurrence_series(
                workspace_id, id, title, description, project_id, priority, initial_status,
                frequency, interval, weekdays, timezone, start_on, available_local_time,
                due_policy, state, created_at, updated_at
             ) VALUES
                ('0000000000000000', '7KQ9A1X4MV2P8D7A', 'days', '',
                 '7KQ9A1X4MV2P8D6S', 'none', 'todo', 'daily', 3, '', 'UTC',
                 '2026-07-20', '', 'same_day', 'active', 't', 't'),
                ('0000000000000000', '7KQ9A1X4MV2P8D7B', 'months', '',
                 '7KQ9A1X4MV2P8D6S', 'none', 'todo', 'monthly', 3, '', 'UTC',
                 '2026-07-20', '', 'same_day', 'active', 't', 't'),
                ('0000000000000000', '7KQ9A1X4MV2P8D7C', 'years', '',
                 '7KQ9A1X4MV2P8D6S', 'none', 'todo', 'yearly', 2, '', 'UTC',
                 '2026-07-20', '', 'same_day', 'active', 't', 't')",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    for invalid in [
        "INSERT INTO recurrence_series(workspace_id,id,title,description,project_id,priority,initial_status,frequency,interval,weekdays,timezone,start_on,available_local_time,due_policy,state,created_at,updated_at) VALUES ('0000000000000000','7KQ9A1X4MV2P8D7D','bad','','7KQ9A1X4MV2P8D6S','none','todo','daily',0,'','UTC','2026-07-20','','same_day','active','t','t')",
        "INSERT INTO recurrence_series(workspace_id,id,title,description,project_id,priority,initial_status,frequency,interval,weekdays,timezone,start_on,available_local_time,due_policy,state,created_at,updated_at) VALUES ('0000000000000000','7KQ9A1X4MV2P8D7E','bad','','7KQ9A1X4MV2P8D6S','none','todo','monthly',2,'mon','UTC','2026-07-20','','same_day','active','t','t')",
        "INSERT INTO recurrence_series(workspace_id,id,title,description,project_id,priority,initial_status,frequency,interval,weekdays,timezone,start_on,available_local_time,due_policy,state,created_at,updated_at) VALUES ('0000000000000000','7KQ9A1X4MV2P8D7F','bad','','7KQ9A1X4MV2P8D6S','none','todo','weekly',2,'','UTC','2026-07-20','','same_day','active','t','t')",
    ] {
        assert!(sqlx::query(invalid).execute(&mut *conn).await.is_err());
    }

    sqlx::query(
        "UPDATE recurrence_series SET title = 'future journal' WHERE id = '7KQ9A1X4MV2P8D6R'",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    let error = sqlx::query(
            "UPDATE recurrence_series SET frequency = 'weekly', weekdays = 'mon' WHERE id = '7KQ9A1X4MV2P8D6R'",
        )
        .execute(&mut *conn)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("recurrence schedule is immutable")
    );

    sqlx::query(
            "INSERT INTO conflicts(task_id, field, local_value, remote_value, remote_change_id, variant_a, variant_b, created_at)
             VALUES ('7KQ9A1X4MV2P8D6T', 'title', 'a', 'b', 'remote', 'a', 'b', 't')",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
    let identity: (String, String) = sqlx::query_as(
        "SELECT entity_type, entity_id FROM conflicts WHERE task_id = '7KQ9A1X4MV2P8D6T'",
    )
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    assert_eq!(
        identity,
        ("task".to_string(), "7KQ9A1X4MV2P8D6T".to_string())
    );
}

const PRE_ENCRYPTED_SYNC: i64 = 20260913105309;

#[tokio::test]
async fn pre_encrypted_sync_database_keeps_its_data_through_the_upgrade() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("pre-e2ee.sqlite");
    let options = SqliteConnectOptions::from_str(&path.to_string_lossy())
        .unwrap()
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePool::connect_with(options).await.unwrap();
    MIGRATOR.run_to(PRE_ENCRYPTED_SYNC, &pool).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO meta VALUES ('client_id', 'C1'), ('sync_cursor', '7'),
             ('local_seq', '2'), ('sync_generation', '3');
         INSERT INTO projects(id, key, name, prefix, created_at, updated_at)
             VALUES ('7KQ9A1X4MV2P8D6S', 'app', 'App', 'APP', 't', 't');
         INSERT INTO tasks(id, title, description, project_id, status, priority,
                 created_at, updated_at, source)
             VALUES ('7KQ9A1X4MV2P8D6T', 'first', 'body', '7KQ9A1X4MV2P8D6S',
                     'todo', 'high', 't', 't', 'ios'),
                    ('7KQ9A1X4MV2P8D6V', 'second', '', '7KQ9A1X4MV2P8D6S',
                     'done', 'none', 't', 't', 'cli');
         INSERT INTO task_dependencies
             VALUES ('0000000000000000', '7KQ9A1X4MV2P8D6T', '7KQ9A1X4MV2P8D6V', 't');
         INSERT INTO changes(change_id, client_id, local_seq, entity_type, entity_id,
                 field, op_type, payload, created_at, server_seq)
             VALUES ('X1', 'C1', 1, 'task', '7KQ9A1X4MV2P8D6T', 'title', 'set',
                     '\"first\"', 't', 5),
                    ('X2', 'C1', 2, 'task', '7KQ9A1X4MV2P8D6T', NULL, 'add_note',
                     '{}', 't', NULL);
         INSERT INTO notes(id, task_id, body, created_at, change_id)
             VALUES ('N1', '7KQ9A1X4MV2P8D6T', 'note', 't', 'X2');",
    )
    .execute(&pool)
    .await
    .unwrap();
    let dump = "SELECT group_concat(v, '|') FROM (
        SELECT key || '=' || value AS v FROM meta
            WHERE key IN ('client_id', 'sync_cursor', 'local_seq', 'sync_generation')
        UNION ALL SELECT id || title || description || status || priority || source FROM tasks
        UNION ALL SELECT task_id || depends_on_task_id FROM task_dependencies
        UNION ALL SELECT change_id || local_seq || payload || ifnull(server_seq, '-') FROM changes
        UNION ALL SELECT id || body || change_id FROM notes
        ORDER BY 1)";
    let before: String = sqlx::query_scalar(dump).fetch_one(&pool).await.unwrap();
    pool.close().await;

    let database = Database::open(&path).await.unwrap();
    let mut conn = database.acquire_reader().await.unwrap();
    let after: String = sqlx::query_scalar(dump)
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(after, before);
    assert_eq!(
        current_schema_version(&mut conn).await.unwrap(),
        MIGRATOR.iter().last().unwrap().version
    );
    sqlx::query("UPDATE changes SET server_seq = 6 WHERE change_id = 'X2'")
        .execute(&mut *conn)
        .await
        .unwrap();
}

#[tokio::test]
async fn membership_sequence_schema_bounds_match_protocol_limits() {
    let (_temp, mut conn) = crate::test_support::test_conn().await;
    let highest = crate::sync::seed_claim::membership::MAX_TRANSITIONS as i64 + 1;
    for (table, insert) in [
        (
            "server_membership_transitions",
            "INSERT INTO server_membership_transitions VALUES (?, NULL, x'01')",
        ),
        (
            "local_membership_checkpoint",
            "INSERT OR REPLACE INTO local_membership_checkpoint
             VALUES (1, zeroblob(32), ?, zeroblob(32), zeroblob(32))",
        ),
    ] {
        sqlx::query(insert)
            .bind(highest)
            .execute(&mut *conn)
            .await
            .unwrap();
        assert!(
            sqlx::query(insert)
                .bind(highest + 1)
                .execute(&mut *conn)
                .await
                .is_err(),
            "{table}"
        );
    }
}

#[tokio::test]
async fn capture_documents_migration_moves_documents_out_of_the_journal() {
    use sqlx::Connection;
    const DOCUMENTS: i64 = 20260928083339;
    let mut conn = sqlx::SqliteConnection::connect("sqlite::memory:")
        .await
        .unwrap();
    let run = async |conn: &mut sqlx::SqliteConnection, migration: &sqlx::migrate::Migration| {
        sqlx::raw_sql(migration.sql.clone())
            .execute(&mut *conn)
            .await
            .unwrap();
    };
    for migration in MIGRATOR.iter().filter(|m| m.version < DOCUMENTS) {
        run(&mut conn, migration).await;
    }
    sqlx::query(
        "INSERT INTO local_shared_capture_journal(
             singleton, candidate_id, stream_id, internal_version, snapshot_json,
             local_seq_floor, sync_generation, created_at, source_history, source_provenance
         ) VALUES (1, 'c', 's', 1, '{\"snapshot\":1}', 0, 1, 't', '[\"h\"]', '[\"p\"]')",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    run(
        &mut conn,
        MIGRATOR.iter().find(|m| m.version == DOCUMENTS).unwrap(),
    )
    .await;

    let moved: (String, String, String, String) = sqlx::query_as(
        "SELECT candidate_id, snapshot, source_history, source_provenance
         FROM local_shared_capture_documents",
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(
        moved,
        (
            "c".into(),
            "{\"snapshot\":1}".into(),
            "[\"h\"]".into(),
            "[\"p\"]".into()
        )
    );
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('local_shared_capture_journal')")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    assert!(
        !columns
            .iter()
            .any(|c| ["snapshot_json", "source_history", "source_provenance"].contains(&c.as_str())),
        "{columns:?}"
    );

    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("DELETE FROM local_shared_capture_journal")
        .execute(&mut conn)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM local_shared_capture_documents")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn open_errors_include_filesystem_and_connection_causes() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("file");
    std::fs::write(&file, "not sqlite").unwrap();
    let nested = file.join("database.sqlite");
    let error = super::open_db(&nested).await.unwrap_err();
    let message = error.to_string();
    assert!(message.starts_with(&format!("could not create {}: ", file.display())));
    assert!(message.contains("os error"), "{message}");
    assert_eq!(format!("{error:#}"), message);

    let error = super::open_db(&file).await.unwrap_err();
    let message = error.to_string();
    assert!(message.starts_with(&format!("could not open {}: ", file.display())));
    assert!(message.contains("file is not a database"), "{message}");
    assert_eq!(format!("{error:#}"), message);
}

#[tokio::test]
async fn task_schema_rejects_invalid_status_and_priority_values() {
    let (_dir, mut conn) = crate::test_support::test_conn().await;
    sqlx::raw_sql(
        "INSERT INTO projects(id,key,name,prefix,created_at,updated_at)
         VALUES ('7KQ9A1X4MV2P8D6S','app','App','APP','t','t');
         INSERT INTO tasks(id,title,description,project_id,status,priority,created_at,updated_at)
         VALUES ('7KQ9A1X4MV2P8D6T','checked task','','7KQ9A1X4MV2P8D6S','inbox','none','t','t');",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    for sql in [
        "UPDATE tasks SET status = 'blocked'",
        "UPDATE tasks SET priority = 'soon'",
    ] {
        let error = sqlx::query(sql).execute(&mut *conn).await.unwrap_err();
        assert!(
            error.to_string().contains("CHECK constraint failed"),
            "{error}"
        );
    }
}

#[tokio::test]
async fn the_commit_version_changes_with_commits_and_never_waits() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("watched.sqlite");
    let database = Database::open(&path).await.unwrap();
    assert_eq!(database.commit_version().await.unwrap(), None);
    database.watch_commits().await.unwrap();
    let first = database.commit_version().await.unwrap();
    assert!(first.is_some());
    assert_eq!(database.commit_version().await.unwrap(), first);

    let other = Database::open(&path).await.unwrap();
    let mut conn = other.acquire_writer().await.unwrap();
    set_meta(&mut conn, "watch-test", "one").await.unwrap();
    let second = database.commit_version().await.unwrap();
    assert_ne!(second, first);

    let held = database.watch.lock().await;
    assert_eq!(database.commit_version().await.unwrap(), None);
    drop(held);
    assert_eq!(database.commit_version().await.unwrap(), second);
    database.close().await;
    assert_eq!(database.commit_version().await.unwrap(), None);
}

#[tokio::test]
async fn bookkeeping_leaves_the_commit_version_and_hides_no_other_commit() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("bookkeeping.sqlite");
    let database = Database::open(&path).await.unwrap();
    database
        .record_host_start(7, "desktop", "0.1.0", &[], 1, None)
        .await
        .unwrap();
    database.record_daemon_sync_round(1, None).await.unwrap();
    database.watch_commits().await.unwrap();
    let other = Database::open(&path).await.unwrap();
    let mut at = 1;
    let mut keep_books = async || {
        at += 1;
        database.record_host_heartbeat(7, at, None).await.unwrap();
        database.record_host_round_started(7, at).await.unwrap();
        database.record_host_round_finished(7, at).await.unwrap();
        database.record_daemon_sync_round(at, None).await.unwrap();
    };

    let quiet = database.commit_version().await.unwrap();
    keep_books().await;
    assert_eq!(database.commit_version().await.unwrap(), quiet);
    let status = other.host_status().await.unwrap().unwrap();
    assert_eq!((status.heartbeat_at, status.round_finished), (2, 2));
    let health = other.daemon_sync_state().await.unwrap();
    assert_eq!(health.last_success_at, Some(2));

    // A commit from elsewhere shows through bookkeeping made after it, and
    // through bookkeeping made on both sides of it.
    for before in [false, true] {
        let seen = database.commit_version().await.unwrap();
        if before {
            keep_books().await;
        }
        let mut conn = other.acquire_writer().await.unwrap();
        set_meta(&mut conn, "watch-test", &before.to_string())
            .await
            .unwrap();
        drop(conn);
        keep_books().await;
        assert_ne!(database.commit_version().await.unwrap(), seen, "{before}");
    }

    // A failed round and the recovery after it are worth a refresh.
    let healthy = database.commit_version().await.unwrap();
    let error = Some(("network", "retry", 100));
    database.record_daemon_sync_round(90, error).await.unwrap();
    let failed = database.commit_version().await.unwrap();
    assert_ne!(failed, healthy);
    database.record_daemon_sync_round(91, None).await.unwrap();
    assert_ne!(database.commit_version().await.unwrap(), failed);
}

/// Bookkeeping on a database nobody watches, as in the daemon, shares the
/// writer gate with every other write.
#[tokio::test]
async fn unwatched_bookkeeping_queued_behind_a_writer_finishes() {
    let temp = tempfile::tempdir().unwrap();
    let database = Database::open(&temp.path().join("queued.sqlite"))
        .await
        .unwrap();
    let writer = database.acquire_writer().await.unwrap();
    let mut queued = Vec::new();
    for at in 0..4 {
        let database = database.clone();
        queued.push(tokio::spawn(async move {
            database.record_host_heartbeat(7, at, None).await
        }));
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(writer);
    for write in queued {
        tokio::time::timeout(Duration::from_secs(5), write)
            .await
            .expect("bookkeeping waits for itself")
            .unwrap()
            .unwrap();
    }
}

/// Two connections to one database: the watching one and a host elsewhere
/// that has been up for a while.
async fn watched_with_host(path: &Path) -> (Database, Database) {
    let database = Database::open(path).await.unwrap();
    database.watch_commits().await.unwrap();
    let host = Database::open(path).await.unwrap();
    host.record_host_start(7, "daemon", "0.1.0", &["sync"], 1, None)
        .await
        .unwrap();
    host.record_daemon_sync_round(1, None).await.unwrap();
    host.record_background_sync(1).await.unwrap();
    (database, host)
}

async fn keep_books(host: &Database, at: i64) {
    host.record_host_heartbeat(7, at, Some(at)).await.unwrap();
    host.record_host_round_started(7, at).await.unwrap();
    host.record_host_round_finished(7, at).await.unwrap();
    host.record_daemon_sync_round(at, None).await.unwrap();
    host.record_background_sync(at).await.unwrap();
}

/// What a load that nothing interrupts covers.
async fn cover(database: &Database) -> Option<CoveredCommits> {
    let mut covered = database.covered_commits().await.unwrap().unwrap();
    database.confirm_covered(&mut covered).await;
    assert!(covered.tells_bookkeeping_apart());
    Some(covered)
}

#[tokio::test]
async fn another_hosts_bookkeeping_is_not_a_missed_commit() {
    let temp = tempfile::tempdir().unwrap();
    let (database, host) = watched_with_host(&temp.path().join("books.sqlite")).await;
    let mut covered = cover(&database).await;
    for at in 2..50 {
        keep_books(&host, at).await;
        assert!(!database.lacks_commits(&mut covered).await.unwrap(), "{at}");
    }

    for write in [
        "failure",
        "another failure",
        "recovery",
        "refusal",
        "unknown key",
        "removed key",
        "capabilities",
        "another host",
    ] {
        let mut covered = cover(&database).await;
        write_something_visible(&host, write).await.unwrap();
        host.record_host_heartbeat(7, 96, None).await.unwrap();
        let mut lacks = async || database.lacks_commits(&mut covered).await.unwrap();
        assert!(lacks().await, "{write}");
        assert!(!lacks().await, "{write} counted twice");
    }
}

async fn write_something_visible(host: &Database, write: &str) -> Result<()> {
    match write {
        "failure" => {
            let error = Some(("network", "retry", 100));
            host.record_daemon_sync_round(90, error).await?;
        }
        "another failure" => {
            let error = Some(("server", "retry", 200));
            host.record_daemon_sync_round(91, error).await?;
        }
        "recovery" => host.record_daemon_sync_round(92, None).await?,
        "refusal" => {
            host.record_sync_access_refusal().await?;
        }
        "unknown key" => {
            let mut conn = host.acquire_writer().await?;
            set_meta(&mut conn, "from a later version", "1").await?;
        }
        "removed key" => {
            let mut conn = host.acquire_writer().await?;
            sqlx::query("DELETE FROM meta WHERE key = 'sync_daemon_health'")
                .execute(&mut *conn)
                .await?;
        }
        "capabilities" => host.record_host_capabilities(7, &["reminders"]).await?,
        "another host" => {
            host.record_host_start(8, "mcp", "0.1.0", &[], 95, None)
                .await?;
        }
        _ => unreachable!("{write}"),
    }
    Ok(())
}

/// Tables added later are covered too: each one here gets a row, alone, in
/// one commit with a heartbeat, and between two of them.
#[tokio::test]
async fn a_row_in_any_other_table_is_a_missed_commit() {
    let temp = tempfile::tempdir().unwrap();
    let (database, host) = watched_with_host(&temp.path().join("tables.sqlite")).await;
    let mut conn = host.acquire_writer().await.unwrap();
    let triggers: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_schema WHERE type = 'trigger'")
            .fetch_all(&mut *conn)
            .await
            .unwrap();
    let mut setup = "PRAGMA foreign_keys = OFF; PRAGMA ignore_check_constraints = ON;".to_string();
    for trigger in triggers {
        setup.push_str(&format!("DROP TRIGGER \"{trigger}\";"));
    }
    sqlx::raw_sql(sqlx::AssertSqlSafe(setup))
        .execute(&mut *conn)
        .await
        .unwrap();
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM pragma_table_list
         WHERE schema = 'main' AND type = 'table' AND name NOT LIKE 'sqlite_%'
           AND name NOT IN ('meta', 'local_host_status')
         ORDER BY name",
    )
    .fetch_all(&mut *conn)
    .await
    .unwrap();
    assert!(tables.len() > 30, "{tables:?}");

    let heartbeat = "UPDATE local_host_status SET heartbeat_at = heartbeat_at + 1;";
    for table in tables {
        let columns: Vec<(String, String)> =
            sqlx::query_as("SELECT name, type FROM pragma_table_xinfo(?) WHERE hidden = 0")
                .bind(&table)
                .fetch_all(&mut *conn)
                .await
                .unwrap();
        let names: Vec<String> = columns.iter().map(|(n, _)| format!("\"{n}\"")).collect();
        let row = |value: i64| {
            let values: Vec<String> = (columns.iter())
                .map(|(_, kind)| match kind.as_str() {
                    "INTEGER" | "INT" | "BOOLEAN" => value.to_string(),
                    "BLOB" => format!("x'{value}'"),
                    _ => format!("'{value}'"),
                })
                .collect();
            format!(
                "INSERT INTO \"{table}\"({}) VALUES ({});",
                names.join(","),
                values.join(",")
            )
        };
        let commits = [
            row(9001),
            format!("BEGIN; {heartbeat} {} {heartbeat} COMMIT;", row(9002)),
            format!("{heartbeat} {} {heartbeat}", row(9003)),
            format!("{heartbeat} DELETE FROM \"{table}\"; {heartbeat}"),
        ];
        for sql in commits {
            let mut covered = cover(&database).await;
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()))
                .execute(&mut *conn)
                .await
                .unwrap_or_else(|error| panic!("{sql}: {error}"));
            assert!(database.lacks_commits(&mut covered).await.unwrap(), "{sql}");
        }
    }
}

/// A load may show what was committed while it ran, even if a later commit
/// takes it back.
#[tokio::test]
async fn a_commit_during_a_load_makes_the_next_one_count() {
    let temp = tempfile::tempdir().unwrap();
    let (database, host) = watched_with_host(&temp.path().join("during.sqlite")).await;
    let mut covered = database.covered_commits().await.unwrap().unwrap();
    let error = Some(("network", "retry", 100));
    host.record_daemon_sync_round(2, error).await.unwrap();
    database.confirm_covered(&mut covered).await;
    host.record_daemon_sync_round(3, None).await.unwrap();
    assert!(database.lacks_commits(&mut Some(covered)).await.unwrap());

    // Taken while the watching connection is busy, or never confirmed to
    // have been free, nothing is known.
    let mut covered = database.covered_commits().await.unwrap().unwrap();
    let held = database.watch.lock().await;
    database.confirm_covered(&mut covered).await;
    assert!(database.covered_commits().await.unwrap().is_none());
    drop(held);
    keep_books(&host, 4).await;
    assert!(database.lacks_commits(&mut Some(covered)).await.unwrap());
}

/// The log starts over once its content is in the database, and then says
/// nothing about what was committed before.
#[tokio::test]
async fn a_restarted_log_counts_as_a_missed_commit() {
    let temp = tempfile::tempdir().unwrap();
    let (database, host) = watched_with_host(&temp.path().join("restart.sqlite")).await;
    for mode in ["RESTART", "TRUNCATE"] {
        // The frame reached now is passed again after the restart.
        for later in [0, 60] {
            let mut covered = cover(&database).await;
            let mut conn = host.acquire_writer().await.unwrap();
            set_meta(&mut conn, "lost", &format!("{mode} {later}"))
                .await
                .unwrap();
            let (busy, _, _): (i64, i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "PRAGMA wal_checkpoint({mode})"
            )))
            .fetch_one(&mut *conn)
            .await
            .unwrap();
            assert_eq!(busy, 0);
            drop(conn);
            for at in 0..=later {
                host.record_host_heartbeat(7, 100 + at, None).await.unwrap();
            }
            assert!(
                database.lacks_commits(&mut covered).await.unwrap(),
                "{mode} {later}"
            );
            let mut covered = cover(&database).await;
            keep_books(&host, 200).await;
            assert!(!database.lacks_commits(&mut covered).await.unwrap());
        }
    }
}

/// A transaction too big for memory reaches the log before it commits, and
/// stays there after a rollback until something overwrites it.
#[tokio::test]
async fn uncommitted_frames_are_neither_counted_nor_covered() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("spill.sqlite");
    let (database, host) = watched_with_host(&path).await;
    let mut conn = host.acquire_writer().await.unwrap();
    sqlx::raw_sql("PRAGMA cache_size = 2; CREATE TABLE big(value BLOB);")
        .execute(&mut *conn)
        .await
        .unwrap();
    let log_size = || fs::metadata(wal_path(&path)).unwrap().len();
    let mut spill = async |end: &'static str| {
        let before = log_size();
        sqlx::raw_sql(
            "BEGIN IMMEDIATE;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 400)
             INSERT INTO big SELECT randomblob(3000) FROM n;",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        assert!(log_size() > before, "nothing was spilled");
        let covered = cover(&database).await;
        sqlx::raw_sql(end).execute(&mut *conn).await.unwrap();
        covered
    };

    let mut covered = spill("ROLLBACK").await;
    let writer = Database::open(&path).await.unwrap();
    keep_books(&writer, 5).await;
    assert!(!database.lacks_commits(&mut covered).await.unwrap());

    // Covered while it was in the log but not committed.
    let mut covered = spill("COMMIT").await;
    keep_books(&writer, 6).await;
    assert!(database.lacks_commits(&mut covered).await.unwrap());
}
