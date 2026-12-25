use aven_core::db::Database;
use aven_core::operations::{
    CreateRecurrenceSeriesParams, RecurrenceSeriesDraft, RecurrenceTemplateUpdate,
    UpdateRecurrenceTemplateParams,
};
use aven_core::recurrence::{
    RecurrenceDuePolicy, RecurrenceOutcome, RecurrenceRule, RecurrenceSchedule, RecurrenceSeriesId,
};
use aven_core::test_support::{encrypted_sync::EncryptedSyncServer, pool};
use aven_core::workspaces::Workspace;
use chrono::{NaiveTime, Utc};
use serde_json::Value;

fn time(value: &str) -> Option<NaiveTime> {
    Some(value.parse().unwrap())
}

async fn open(dir: &tempfile::TempDir, name: &str) -> (Database, Workspace) {
    let database = Database::open(&dir.path().join(name)).await.unwrap();
    let workspace = database.list_workspaces().await.unwrap().remove(0);
    (database, workspace)
}

async fn create(
    database: &Database,
    workspace: &Workspace,
    available_local_time: Option<NaiveTime>,
) -> RecurrenceSeriesId {
    database
        .create_recurrence_series(
            workspace,
            CreateRecurrenceSeriesParams::new(RecurrenceSeriesDraft {
                title: "Review".into(),
                description: String::new(),
                project: "app".into(),
                priority: "none".into(),
                initial_status: "todo".into(),
                labels: vec![],
                metadata: vec![],
                schedule: RecurrenceSchedule::new(
                    RecurrenceRule::daily(),
                    "UTC".parse().unwrap(),
                    Utc::now().date_naive(),
                    available_local_time,
                    RecurrenceDuePolicy::SameDay,
                ),
            }),
        )
        .await
        .unwrap()
        .series
        .id
}

async fn set_time(
    database: &Database,
    workspace: &Workspace,
    series: &RecurrenceSeriesId,
    time: Option<NaiveTime>,
) -> bool {
    let update = RecurrenceTemplateUpdate {
        available_local_time: Some(time),
        ..Default::default()
    };
    database
        .update_recurrence_template(
            workspace,
            series,
            UpdateRecurrenceTemplateParams::new(update),
        )
        .await
        .unwrap()
        .changed
}

/// Skips the current occurrence and returns when the next one is available.
async fn next_available(
    database: &Database,
    workspace: &Workspace,
    series: &RecurrenceSeriesId,
) -> String {
    let current = database
        .recurrence_series_detail(&workspace.id, series)
        .await
        .unwrap()
        .current_occurrence
        .unwrap()
        .task_id
        .unwrap();
    database
        .resolve_recurrence_occurrence(workspace, &current, RecurrenceOutcome::Skipped)
        .await
        .unwrap()
        .successor
        .unwrap()
        .available_at
        .unwrap()
}

async fn stored_time(database: &Database) -> String {
    sqlx::query_scalar("SELECT available_local_time FROM recurrence_series")
        .fetch_one(&pool(database))
        .await
        .unwrap()
}

/// Every change apart from its server sequence, in local order.
async fn changes(database: &Database) -> Vec<(String, String, i64, String, String)> {
    sqlx::query_as(
        "SELECT change_id, op_type, local_seq, payload, created_at FROM changes ORDER BY local_seq",
    )
    .fetch_all(&pool(database))
    .await
    .unwrap()
}

async fn unsent(database: &Database) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM changes WHERE server_seq IS NULL")
        .fetch_one(&pool(database))
        .await
        .unwrap()
}

/// Stores every cleared time as an empty value, in the changes and in the
/// series.
async fn store_empty_times(database: &Database) -> u64 {
    let changed = sqlx::query(
        "UPDATE changes SET payload = json_set(payload, '$.fields[0][1]', '')
         WHERE op_type = 'update_recurrence_template' AND server_seq IS NULL
           AND json_extract(payload, '$.fields[0][0]') = 'available_local_time'
           AND json_extract(payload, '$.fields[0][1]') = '00:00:00'",
    )
    .execute(&pool(database))
    .await
    .unwrap()
    .rows_affected();
    sqlx::query(
        "UPDATE recurrence_series SET available_local_time = ''
         WHERE available_local_time = '00:00:00'",
    )
    .execute(&pool(database))
    .await
    .unwrap();
    changed
}

#[tokio::test]
async fn a_cleared_time_reaches_another_device() {
    let temp = tempfile::tempdir().unwrap();
    let (database, workspace) = open(&temp, "a.sqlite").await;
    let (peer, _) = open(&temp, "b.sqlite").await;
    let server = EncryptedSyncServer::new().await;
    let series = create(&database, &workspace, time("09:00:00")).await;
    server.sync(&database).await.unwrap();
    server.sync(&peer).await.unwrap();

    assert!(set_time(&database, &workspace, &series, None).await);
    assert!(!set_time(&database, &workspace, &series, None).await);
    server.sync(&database).await.unwrap();
    server.sync(&peer).await.unwrap();

    assert_eq!(unsent(&database).await, 0);
    assert_eq!(stored_time(&database).await, stored_time(&peer).await);
    let available = next_available(&peer, &workspace, &series).await;
    assert!(available.ends_with("T00:00:00Z"), "{available}");
}

#[tokio::test]
async fn queued_empty_times_recover_and_sync() {
    let temp = tempfile::tempdir().unwrap();
    let (database, workspace) = open(&temp, "a.sqlite").await;
    let (peer, _) = open(&temp, "b.sqlite").await;
    let server = EncryptedSyncServer::new().await;
    let series = create(&database, &workspace, time("09:00:00")).await;
    server.sync(&database).await.unwrap();
    server.sync(&peer).await.unwrap();

    // A change the server already accepted keeps its exact bytes.
    set_time(&database, &workspace, &series, None).await;
    server.sync(&database).await.unwrap();
    sqlx::query("DROP TRIGGER e2ee_history_update")
        .execute(&pool(&database))
        .await
        .unwrap();
    let accepted = sqlx::query(
        "UPDATE changes SET payload = json_set(payload, '$.fields[0][1]', '')
         WHERE op_type = 'update_recurrence_template'",
    )
    .execute(&pool(&database))
    .await
    .unwrap();
    assert_eq!(accepted.rows_affected(), 1);

    for value in [time("10:00:00"), None, time("11:00:00"), None] {
        assert!(set_time(&database, &workspace, &series, value).await);
    }
    // Generated records may hold an empty time and are not rewritten.
    assert_eq!(store_empty_times(&database).await, 2);
    next_available(&database, &workspace, &series).await;
    let before = changes(&database).await;
    assert_eq!(stored_time(&database).await, "");

    server.sync(&database).await.unwrap();

    assert_eq!(unsent(&database).await, 0);
    let after = changes(&database).await;
    assert_eq!(before.len(), after.len());
    let mut repaired = 0;
    for (before, after) in before.iter().zip(&after) {
        let mut expected: Value = serde_json::from_str(&before.3).unwrap();
        let actual: Value = serde_json::from_str(&after.3).unwrap();
        if expected != actual {
            assert_eq!(expected["fields"][0][1], "");
            expected["fields"][0][1] = "00:00:00".into();
            repaired += 1;
        }
        assert_eq!(expected, actual);
        assert_eq!(
            (&before.0, &before.1, before.2, &before.4),
            (&after.0, &after.1, after.2, &after.4)
        );
    }
    assert_eq!(repaired, 2);
    assert_eq!(stored_time(&database).await, "00:00:00");

    server.sync(&peer).await.unwrap();
    server.sync(&database).await.unwrap();
    assert_eq!(changes(&database).await, after);
    assert_eq!(stored_time(&peer).await, "00:00:00");
    let available = next_available(&peer, &workspace, &series).await;
    assert!(available.ends_with("T00:00:00Z"), "{available}");
}

#[tokio::test]
async fn a_conflict_resolved_to_an_empty_time_syncs() {
    let temp = tempfile::tempdir().unwrap();
    let (database, workspace) = open(&temp, "a.sqlite").await;
    let (peer, _) = open(&temp, "b.sqlite").await;
    let server = EncryptedSyncServer::new().await;
    let series = create(&database, &workspace, time("09:00:00")).await;
    server.sync(&database).await.unwrap();
    server.sync(&peer).await.unwrap();
    set_time(&peer, &workspace, &series, time("10:00:00")).await;
    server.sync(&peer).await.unwrap();
    set_time(&database, &workspace, &series, None).await;
    server.sync(&database).await.unwrap();
    let conflicts = sqlx::query("UPDATE conflicts SET local_value = '' WHERE resolved = 0")
        .execute(&pool(&database))
        .await
        .unwrap();
    assert_eq!(conflicts.rows_affected(), 1);

    database
        .resolve_recurrence_conflict(&workspace, &series, "available_local_time", "")
        .await
        .unwrap();
    server.sync(&database).await.unwrap();
    server.sync(&peer).await.unwrap();

    for database in [&database, &peer] {
        assert_eq!(stored_time(database).await, "00:00:00");
    }
}
