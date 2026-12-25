use std::io::Cursor;

use aven_core::attachments::{ImageOptimizationPolicy, LifecyclePolicy};
use aven_core::choices::TaskSource;
use aven_core::db::Database;
use aven_core::operations::{AttachmentAddInput, TaskAttachmentAddInput, TaskDraft, TaskUpdate};
use aven_core::test_support::{encrypted_sync::EncryptedSyncServer, pool};
use aven_core::undo::UndoContext;
use chrono::DateTime;
use image::{DynamicImage, ImageFormat, RgbaImage};
use serde_json::Value;

const ACCEPTED: &str = "ATTACHMENT000001";
const REPLACED: &str = "ATTACHMENT000002";
const PENDING: [(&str, &str); 4] = [
    (REPLACED, "2026-12-20T10:00:01.123+00:00"),
    ("ATTACHMENT000003", "2026-12-20T10:00:01.123456+00:00"),
    ("ATTACHMENT000004", "2026-12-20T10:00:01.123456789+00:00"),
    ("ATTACHMENT000005", "2026-12-20T10:00:02+00:00"),
];

fn attachment(id: &str, width: u32) -> TaskAttachmentAddInput {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(RgbaImage::new(width, 1))
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    TaskAttachmentAddInput {
        attachment_id: id.to_string(),
        input: AttachmentAddInput {
            filename: Some(format!("{id} \"å\".png")),
            alt_text: Some(format!("alt {id}")),
            declared_media_type: None,
            bytes: bytes.into_inner(),
            optimization_policy: ImageOptimizationPolicy::Preserve,
            dedupe_existing: false,
        },
    }
}

/// Gives a stored attachment a creation time in a form sync rejects, in the
/// change and in the row.
async fn store_rejected_time(database: &Database, id: &str, created_at: &str) {
    let pool = pool(database);
    let change = sqlx::query(
        "UPDATE changes SET payload = json_set(payload, '$.created_at', ?)
         WHERE op_type = 'attachment_add' AND json_extract(payload, '$.attachment_id') = ?",
    )
    .bind(created_at)
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let row = sqlx::query("UPDATE task_attachments SET created_at = ? WHERE attachment_id = ?")
        .bind(created_at)
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!((change.rows_affected(), row.rows_affected()), (1, 1));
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

async fn undo_entries(database: &Database) -> Vec<String> {
    sqlx::query_scalar("SELECT payload FROM tui_undo_entries ORDER BY rowid")
        .fetch_all(&pool(database))
        .await
        .unwrap()
}

/// Attachment ID, creation time, deletion and alt text in display order.
async fn rows(database: &Database) -> Vec<(String, String, bool, Option<String>)> {
    sqlx::query_as(
        "SELECT attachment_id, created_at, deleted, alt_text FROM task_attachments
         ORDER BY created_at, attachment_id",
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

#[tokio::test]
async fn pending_attachments_with_rejected_times_recover_and_sync() {
    let temp = tempfile::tempdir().unwrap();
    let blob_dir = temp.path().join("blobs");
    let path = temp.path().join("aven.sqlite");
    let database = Database::open(&path).await.unwrap();
    // Another process, such as the CLI, holds the same file open throughout.
    let other_process = Database::open(&path).await.unwrap();
    let workspace = database.list_workspaces().await.unwrap().remove(0);
    let server = EncryptedSyncServer::new().await;
    let task = database
        .create_task(
            &workspace,
            TaskDraft {
                title: "images".into(),
                description: String::new(),
                project: Some("app".into()),
                status: Some("todo".into()),
                priority: "none".into(),
                source: TaskSource::Unknown,
                labels: vec![],
                metadata: vec![],
                available_at: None,
                due_on: None,
                is_epic: false,
            },
        )
        .await
        .unwrap()
        .task;
    let add = async |id: &str, width: u32| {
        database
            .add_ordered_task_attachment(
                &workspace,
                &blob_dir,
                LifecyclePolicy::default(),
                &task.id,
                "2026-12-20T10:00:00Z".into(),
                attachment(id, width),
            )
            .await
            .unwrap();
    };

    // A change the server already accepted keeps its exact bytes, whatever
    // form its time has.
    add(ACCEPTED, 1).await;
    server.sync_images(&database, &blob_dir).await.unwrap();
    sqlx::query("DROP TRIGGER e2ee_history_update")
        .execute(&pool(&database))
        .await
        .unwrap();
    let accepted_at = "2026-12-20T10:00:00.5+00:00";
    store_rejected_time(&database, ACCEPTED, accepted_at).await;

    for (index, (id, _)) in PENDING.iter().enumerate() {
        add(id, index as u32 + 2).await;
    }
    database
        .delete_task_attachment(&workspace, REPLACED)
        .await
        .unwrap();
    database
        .mutate_tasks(
            &workspace,
            vec![(
                task.id.clone(),
                TaskUpdate {
                    title: Some("renamed".into()),
                    ..TaskUpdate::default()
                },
            )],
            UndoContext::tui(),
        )
        .await
        .unwrap();
    for (id, created_at) in PENDING {
        store_rejected_time(&database, id, created_at).await;
    }
    let changes_before = changes(&database).await;
    let rows_before = rows(&database).await;
    let undo_before = undo_entries(&database).await;
    assert_eq!(undo_before.len(), 1);
    assert_eq!(unsent(&database).await, 6);

    server.sync_images(&database, &blob_dir).await.unwrap();

    assert_eq!(unsent(&database).await, 0);
    let changes_after = changes(&other_process).await;
    let rows_after = rows(&other_process).await;
    assert_eq!(undo_entries(&other_process).await, undo_before);
    assert_eq!(changes_before.len(), changes_after.len());
    for (before, after) in changes_before.iter().zip(&changes_after) {
        let mut expected: Value = serde_json::from_str(&before.3).unwrap();
        let actual: Value = serde_json::from_str(&after.3).unwrap();
        let repaired = PENDING
            .iter()
            .any(|(id, _)| before.1 == "attachment_add" && expected["attachment_id"] == *id);
        if repaired {
            let stored = expected["created_at"].as_str().unwrap();
            let current = actual["created_at"].as_str().unwrap();
            assert!(current.ends_with('Z'));
            assert_eq!(
                DateTime::parse_from_rfc3339(stored).unwrap(),
                DateTime::parse_from_rfc3339(current).unwrap()
            );
            expected["created_at"] = actual["created_at"].clone();
            assert_eq!(expected, actual);
        } else {
            assert_eq!(before.3, after.3);
        }
        assert_eq!(
            (&before.0, &before.1, before.2, &before.4),
            (&after.0, &after.1, after.2, &after.4)
        );
    }
    let without_time = |rows: &[(String, String, bool, Option<String>)]| {
        rows.iter()
            .map(|row| (row.0.clone(), row.2, row.3.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(without_time(&rows_before), without_time(&rows_after));
    assert_eq!(rows_after[0].1, accepted_at);
    for row in &rows_after {
        let in_change = changes_after.iter().find_map(|change| {
            let payload: Value = serde_json::from_str(&change.3).unwrap();
            (change.1 == "attachment_add" && payload["attachment_id"] == row.0.as_str())
                .then(|| payload["created_at"].as_str().unwrap().to_string())
        });
        assert_eq!(in_change.as_deref(), Some(row.1.as_str()));
    }

    // Another round has nothing left to repair or send.
    server.sync_images(&database, &blob_dir).await.unwrap();
    assert_eq!(changes(&database).await, changes_after);
    assert_eq!(rows(&database).await, rows_after);

    let peer = Database::open(&temp.path().join("peer.sqlite"))
        .await
        .unwrap();
    server.sync(&peer).await.unwrap();
    assert_eq!(rows(&peer).await[1..], rows_after[1..]);
    let title: String = sqlx::query_scalar("SELECT title FROM tasks")
        .fetch_one(&pool(&peer))
        .await
        .unwrap();
    assert_eq!(title, "renamed");
}
