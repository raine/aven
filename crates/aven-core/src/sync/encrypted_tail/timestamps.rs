use crate::ids::normalize_utc_timestamp;
use anyhow::Result;
use sqlx::{AssertSqlSafe, SqliteConnection};

/// Changes `c` that may still be rewritten. Changes a server may have seen, and
/// changes bound to a capture of local state, keep their exact bytes.
const REWRITABLE: &str = "c.server_seq IS NULL
    AND NOT EXISTS(SELECT 1 FROM local_e2ee_outbox o WHERE o.operation_id = c.change_id)
    AND NOT EXISTS(SELECT 1 FROM local_e2ee_accepted a WHERE a.operation_id = c.change_id)
    AND NOT EXISTS(SELECT 1 FROM local_shared_capture_changes s WHERE s.change_id = c.change_id)";

/// Rewrites times in pending changes that have one clear meaning but a form sync
/// rejects.
///
/// One rejected change stops the whole pending queue, so this runs in the
/// transaction that validates and freezes the queue.
pub(super) async fn normalize_pending(conn: &mut SqliteConnection) -> Result<()> {
    normalize_pending_attachments(conn).await?;
    normalize_pending_templates(conn).await
}

/// Rewrites an empty available time in a recurrence template edit as midnight,
/// which gives occurrences the same availability. The series row changes with
/// the edit that supplied its value.
async fn normalize_pending_templates(conn: &mut SqliteConnection) -> Result<()> {
    let midnight = crate::operations::recurrence::template_local_time(None);
    let pending: Vec<(String, String, String, i64)> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT c.change_id, c.entity_id, json_extract(c.payload, '$.workspace_id'), pair.key
         FROM changes c, json_each(c.payload, '$.fields') pair
         WHERE c.op_type = 'update_recurrence_template'
           AND json_extract(pair.value, '$[0]') = 'available_local_time'
           AND json_extract(pair.value, '$[1]') = ''
           AND {REWRITABLE}"
    )))
    .fetch_all(&mut *conn)
    .await?;
    for (change_id, series_id, workspace_id, index) in pending {
        sqlx::query(
            "UPDATE changes SET payload = json_set(payload, '$.fields[' || ? || '][1]', ?)
             WHERE change_id = ? AND server_seq IS NULL",
        )
        .bind(index)
        .bind(&midnight)
        .bind(&change_id)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            "UPDATE recurrence_series SET available_local_time = ?
             WHERE workspace_id = ? AND id = ? AND available_local_time = ''
               AND EXISTS(SELECT 1 FROM field_versions v
                          WHERE v.workspace_id = recurrence_series.workspace_id
                            AND v.entity_type = 'recurrence_series'
                            AND v.entity_id = recurrence_series.id
                            AND v.field = 'available_local_time' AND v.version = ?)",
        )
        .bind(&midnight)
        .bind(&workspace_id)
        .bind(&series_id)
        .bind(&change_id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Rewrites creation times of pending attachments that name a valid instant in
/// a form sync rejects, such as a `+00:00` offset. The change payload and the
/// attachment row hold the only copies of the value.
async fn normalize_pending_attachments(conn: &mut SqliteConnection) -> Result<()> {
    let pending: Vec<(String, String, String)> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT change_id, json_extract(payload, '$.attachment_id'),
                json_extract(payload, '$.created_at')
         FROM changes c
         WHERE op_type = 'attachment_add'
           AND json_type(payload, '$.attachment_id') = 'text'
           AND json_type(payload, '$.created_at') = 'text'
           AND json_extract(payload, '$.created_at') NOT GLOB '*Z'
           AND {REWRITABLE}"
    )))
    .fetch_all(&mut *conn)
    .await?;
    for (change_id, attachment_id, stored) in pending {
        let Some(normalized) = normalize_utc_timestamp(&stored) else {
            continue;
        };
        sqlx::query(
            "UPDATE changes SET payload = json_set(payload, '$.created_at', ?)
             WHERE change_id = ? AND server_seq IS NULL",
        )
        .bind(&normalized)
        .bind(&change_id)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            "UPDATE task_attachments SET created_at = ?
             WHERE attachment_id = ? AND created_by_change_id = ? AND created_at = ?",
        )
        .bind(&normalized)
        .bind(&attachment_id)
        .bind(&change_id)
        .bind(&stored)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    async fn stored_time(database: &Database) -> String {
        sqlx::query_scalar(
            "SELECT json_extract(payload, '$.created_at') FROM changes
             WHERE op_type = 'attachment_add'",
        )
        .fetch_one(database.pool())
        .await
        .unwrap()
    }

    async fn normalize(database: &Database) {
        let mut conn = database.acquire_writer().await.unwrap();
        normalize_pending_attachments(&mut conn).await.unwrap();
    }

    #[tokio::test]
    async fn a_captured_change_keeps_its_bytes_until_the_capture_ends() {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(&dir.path().join("db.sqlite")).await.unwrap();
        let rejected = "2026-12-20T10:00:00.5+00:00";
        sqlx::query(
            "INSERT INTO changes(change_id, client_id, local_seq, entity_type, entity_id, field,
                                 op_type, payload, created_at)
             VALUES ('AAAAAAAAAAAAAAAA', 'local', 1, 'task', 'BBBBBBBBBBBBBBBB', 'attachments',
                     'attachment_add', json_object('attachment_id', 'CCCCCCCCCCCCCCCC',
                     'created_at', ?), '2026-12-20T10:00:00Z')",
        )
        .bind(rejected)
        .execute(database.pool())
        .await
        .unwrap();
        let capture = database
            .capture_local_shared_state_never_dispatched()
            .await
            .unwrap();
        normalize(&database).await;
        assert_eq!(stored_time(&database).await, rejected);

        database
            .cancel_local_shared_state_never_dispatched(capture.candidate_id())
            .await
            .unwrap();
        normalize(&database).await;
        let repaired = "2026-12-20T10:00:00.500000000Z";
        assert_eq!(stored_time(&database).await, repaired);
        normalize(&database).await;
        assert_eq!(stored_time(&database).await, repaired);
    }
}
