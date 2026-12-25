//! Changes that sync rejects, queued by an earlier version, across setup,
//! joining and a peer.
use super::*;

async fn execute(node: &Installation, sql: &'static str) -> u64 {
    let database = aven_core::db::Database::open(&node.db()).await.unwrap();
    sqlx::query(sql)
        .execute(&aven_core::test_support::pool(&database))
        .await
        .unwrap()
        .rows_affected()
}

async fn rows(node: &Installation, sql: &'static str) -> Vec<String> {
    let database = aven_core::db::Database::open(&node.db()).await.unwrap();
    sqlx::query_scalar(sql)
        .fetch_all(&aven_core::test_support::pool(&database))
        .await
        .unwrap()
}

/// Gives pending cleared times and image times the forms sync rejects.
async fn store_rejected_forms(node: &Installation) {
    execute(
        node,
        "UPDATE recurrence_series SET available_local_time = ''
         WHERE available_local_time = '00:00:00'",
    )
    .await;
    let edits = execute(
        node,
        "UPDATE changes SET payload = json_set(payload, '$.fields[0][1]', '')
         WHERE op_type = 'update_recurrence_template' AND server_seq IS NULL
           AND json_extract(payload, '$.fields[0][1]') = '00:00:00'",
    )
    .await;
    execute(
        node,
        "UPDATE task_attachments SET created_at = replace(created_at, 'Z', '+00:00')
         WHERE created_by_change_id IN (SELECT change_id FROM changes WHERE server_seq IS NULL)",
    )
    .await;
    let images = execute(
        node,
        "UPDATE changes SET payload = json_set(payload, '$.created_at',
             replace(json_extract(payload, '$.created_at'), 'Z', '+00:00'))
         WHERE op_type = 'attachment_add' AND server_seq IS NULL",
    )
    .await;
    assert_eq!((edits, images), (1, 1));
}

async fn assert_same_state(a: &Installation, b: &Installation) {
    for sql in [
        "SELECT json_array(id, title, status, available_at, due_on, deleted) FROM tasks ORDER BY id",
        "SELECT json_array(id, title, available_local_time, due_policy, state)
         FROM recurrence_series ORDER BY id",
        "SELECT json_array(slot_on, task_id, outcome, projection_state)
         FROM recurrence_occurrences ORDER BY slot_on",
        "SELECT json_array(attachment_id, created_at, deleted) FROM task_attachments ORDER BY 1",
        "SELECT json_array(change_id, payload) FROM changes ORDER BY change_id",
    ] {
        assert_eq!(rows(a, sql).await, rows(b, sql).await, "{sql}");
    }
    for node in [a, b] {
        let unsent = "SELECT change_id FROM changes WHERE server_seq IS NULL";
        assert_eq!(rows(node, unsent).await, Vec::<String>::new());
    }
}

#[tokio::test]
async fn rejected_changes_do_not_block_setup_joining_or_later_sync() {
    let temp = tempfile::tempdir().unwrap();
    let a = Installation::new(temp.path(), "a");
    let image = temp.path().join("image.png");
    png(&image, 1);
    let image = image.display().to_string();
    let task = created_ref(&a.ok(&["add", "Plain", "--project", "app"]).await);
    a.ok(&[
        "add",
        "Daily",
        "--project",
        "app",
        "--repeat",
        "daily",
        "--repeat-at",
        "09:00",
    ])
    .await;
    let series = rows(&a, "SELECT id FROM recurrence_series").await.remove(0);
    let list = a.ok(&["recur", "list", "--json"]).await;
    let list: serde_json::Value = serde_json::from_str(&list).unwrap();
    let series_ref = list["series"][0]["ref"]
        .as_str()
        .unwrap_or_else(|| panic!("no ref for {series} in {list}"))
        .to_string();

    a.ok(&["recur", "edit", &series_ref, "--repeat-at", "none"])
        .await;
    a.ok(&["attachment", "add", &task, &image]).await;
    store_rejected_forms(&a).await;

    // Setup publishes these inside the starting state, with their exact bytes.
    let Pair { _server, a, b } = pair(temp.path()).await;
    converge(&[&a, &b]).await;
    assert_same_state(&a, &b).await;

    // The peer edits from the stored empty time, then the seed queues more.
    b.ok(&["recur", "edit", &series_ref, "--repeat-at", "10:00"])
        .await;
    b.ok(&["recur", "skip", &series_ref]).await;
    converge(&[&b, &a]).await;
    a.ok(&["recur", "edit", &series_ref, "--repeat-at", "none"])
        .await;
    let second = temp.path().join("second.png");
    png(&second, 9);
    a.ok(&["attachment", "add", &task, &second.display().to_string()])
        .await;
    store_rejected_forms(&a).await;
    a.ok(&["recur", "skip", &series_ref]).await;
    converge(&[&a, &b]).await;
    assert_same_state(&a, &b).await;
    let shown = b.ok(&["recur", "show", &series_ref]).await;
    assert!(shown.contains("available_at=slot-boundary"), "{shown}");
}
