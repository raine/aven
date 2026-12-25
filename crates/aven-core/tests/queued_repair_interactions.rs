//! Repairs of queued changes that sync rejects, combined with other queued
//! work, failures, concurrent processes, undo, conflicts and imports.
use std::io::Cursor;
use std::path::PathBuf;

use aven_core::attachments::{ImageOptimizationPolicy, LifecyclePolicy};
use aven_core::choices::TaskSource;
use aven_core::db::Database;
use aven_core::ids::TaskId;
use aven_core::operations::{
    AttachmentAddInput, CreateRecurrenceSeriesParams, RecurrenceSeriesDraft,
    RecurrenceTemplateUpdate, TaskAttachmentAddInput, TaskDraft, TaskUpdate,
    UpdateRecurrenceTemplateParams,
};
use aven_core::recurrence::{
    RecurrenceDuePolicy, RecurrenceOutcome, RecurrenceRule, RecurrenceSchedule, RecurrenceSeriesId,
    derive_occurrence_identity, slot_cutoff, slot_values,
};
use aven_core::test_support::{
    encrypted_sync::EncryptedSyncServer, mark_joined, pool, set_task_deleted,
};
use aven_core::undo::UndoContext;
use aven_core::workspaces::Workspace;
use chrono::{NaiveTime, Utc};
use image::{DynamicImage, ImageFormat, RgbaImage};

struct Device {
    database: Database,
    workspace: Workspace,
    blobs: PathBuf,
}

impl Device {
    async fn open(dir: &tempfile::TempDir, name: &str) -> Self {
        let database = Database::open(&dir.path().join(format!("{name}.sqlite")))
            .await
            .unwrap();
        let workspace = database.list_workspaces().await.unwrap().remove(0);
        let blobs = dir.path().join(format!("{name}-blobs"));
        Self {
            database,
            workspace,
            blobs,
        }
    }

    /// A device that generates occurrences the way synced devices do.
    async fn joined(dir: &tempfile::TempDir, name: &str) -> Self {
        let device = Self::open(dir, name).await;
        mark_joined(&device.database, false).await.unwrap();
        device
    }

    async fn execute(&self, sql: &'static str) -> u64 {
        sqlx::query(sql)
            .execute(&pool(&self.database))
            .await
            .unwrap()
            .rows_affected()
    }

    async fn sync(&self, server: &EncryptedSyncServer) -> anyhow::Result<()> {
        server.sync_images(&self.database, &self.blobs).await
    }

    async fn task(&self, title: &str) -> TaskId {
        self.database
            .create_task(
                &self.workspace,
                TaskDraft {
                    title: title.into(),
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
            .task
            .id
    }

    async fn image(&self, task: &TaskId, id: &str, width: u32) {
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(RgbaImage::new(width, 1))
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        self.database
            .add_ordered_task_attachment(
                &self.workspace,
                &self.blobs,
                LifecyclePolicy::default(),
                task,
                format!("2026-12-20T10:00:0{width}Z"),
                TaskAttachmentAddInput {
                    attachment_id: id.into(),
                    input: AttachmentAddInput {
                        filename: None,
                        alt_text: None,
                        declared_media_type: None,
                        bytes: bytes.into_inner(),
                        optimization_policy: ImageOptimizationPolicy::Preserve,
                        dedupe_existing: false,
                    },
                },
            )
            .await
            .unwrap();
    }

    async fn series(&self, title: &str, time: Option<&str>) -> RecurrenceSeriesId {
        self.database
            .create_recurrence_series(
                &self.workspace,
                CreateRecurrenceSeriesParams::new(RecurrenceSeriesDraft {
                    title: title.into(),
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
                        time.map(|time| time.parse().unwrap()),
                        RecurrenceDuePolicy::SameDay,
                    ),
                }),
            )
            .await
            .unwrap()
            .series
            .id
    }

    async fn edit(&self, series: &RecurrenceSeriesId, title: Option<&str>, time: Option<&str>) {
        self.database
            .update_recurrence_template(
                &self.workspace,
                series,
                UpdateRecurrenceTemplateParams::new(RecurrenceTemplateUpdate {
                    title: title.map(Into::into),
                    available_local_time: Some(time.map(|time| time.parse().unwrap())),
                    ..Default::default()
                }),
            )
            .await
            .unwrap();
    }

    async fn skip(&self, series: &RecurrenceSeriesId, undo: UndoContext) -> TaskId {
        let current = self
            .database
            .recurrence_series_detail(&self.workspace.id, series)
            .await
            .unwrap()
            .current_occurrence
            .unwrap()
            .task_id
            .unwrap();
        self.database
            .resolve_recurrence_occurrence_with_undo(
                &self.workspace,
                &current,
                RecurrenceOutcome::Skipped,
                undo,
            )
            .await
            .unwrap();
        current
    }

    /// Stores pending image times and cleared local times in the forms sync
    /// rejects, wherever the pair stands in a template edit.
    async fn store_rejected_forms(&self) {
        self.execute(
            "UPDATE task_attachments SET created_at = replace(created_at, 'Z', '+00:00')
             WHERE created_by_change_id IN (SELECT change_id FROM changes WHERE server_seq IS NULL)",
        )
        .await;
        self.execute(
            "UPDATE changes SET payload = json_set(payload, '$.created_at',
                 replace(json_extract(payload, '$.created_at'), 'Z', '+00:00'))
             WHERE op_type = 'attachment_add' AND server_seq IS NULL",
        )
        .await;
        self.execute(
            "UPDATE recurrence_series SET available_local_time = ''
             WHERE available_local_time = '00:00:00'",
        )
        .await;
        self.execute(
            "UPDATE changes SET payload = replace(payload,
                 '[\"available_local_time\",\"00:00:00\"]', '[\"available_local_time\",\"\"]')
             WHERE op_type = 'update_recurrence_template' AND server_seq IS NULL",
        )
        .await;
    }

    async fn rejected(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM changes WHERE server_seq IS NULL AND (
                 (op_type = 'attachment_add' AND payload LIKE '%+00:00%')
                 OR (op_type = 'update_recurrence_template'
                     AND payload LIKE '%[\"available_local_time\",\"\"]%'))",
        )
        .fetch_one(&pool(&self.database))
        .await
        .unwrap()
    }

    async fn unsent(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM changes WHERE server_seq IS NULL")
            .fetch_one(&pool(&self.database))
            .await
            .unwrap()
    }

    async fn rows(&self, sql: &'static str) -> Vec<String> {
        sqlx::query_scalar(sql)
            .fetch_all(&pool(&self.database))
            .await
            .unwrap()
    }

    /// The shared state both devices must agree on.
    async fn state(&self) -> Vec<Vec<String>> {
        vec![
            self.rows(
                "SELECT json_array(id, title, status, available_at, due_on, deleted)
                 FROM tasks ORDER BY id",
            )
            .await,
            self.rows(
                "SELECT json_array(id, title, available_local_time, due_policy, state)
                 FROM recurrence_series ORDER BY id",
            )
            .await,
            self.rows(
                "SELECT json_array(series_id, slot_on, task_id, outcome, projection_state)
                 FROM recurrence_occurrences ORDER BY series_id, slot_on",
            )
            .await,
            self.rows(
                "SELECT json_array(attachment_id, task_id, created_at, deleted)
                 FROM task_attachments ORDER BY attachment_id",
            )
            .await,
            self.rows("SELECT json_array(change_id, payload) FROM changes ORDER BY change_id")
                .await,
        ]
    }

    async fn conflicts(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM conflicts WHERE resolved = 0")
            .fetch_one(&pool(&self.database))
            .await
            .unwrap()
    }

    async fn assert_integrity(&self) {
        let report = self.database.database_integrity_report().await.unwrap();
        let failed: Vec<_> = report.checks.iter().filter(|check| !check.ok).collect();
        assert!(report.quick_check_ok && failed.is_empty(), "{failed:?}");
    }
}

async fn assert_converged(server: &EncryptedSyncServer, devices: &[&Device]) {
    for _ in 0..2 {
        for device in devices {
            device.sync(server).await.unwrap();
        }
    }
    for device in devices {
        assert_eq!(device.unsent().await, 0);
        device.assert_integrity().await;
        assert_eq!(device.state().await, devices[0].state().await);
    }
}

/// Queues several rejected changes of both kinds between ordinary ones, some
/// on deleted rows.
async fn mixed_queue(device: &Device) {
    let kept = device.task("kept").await;
    let removed = device.task("removed").await;
    for (index, id) in ["AAAAAAAAAAAAAAA1", "AAAAAAAAAAAAAAA2", "AAAAAAAAAAAAAAA3"]
        .iter()
        .enumerate()
    {
        let task = if index == 1 { &removed } else { &kept };
        device.image(task, id, index as u32 + 1).await;
    }
    let first = device.series("first", Some("09:00:00")).await;
    let second = device.series("second", Some("10:00:00")).await;
    device.edit(&first, Some("first renamed"), None).await;
    device.edit(&second, None, None).await;
    device.edit(&second, None, Some("11:00:00")).await;
    device.edit(&first, None, Some("08:00:00")).await;
    device.edit(&first, None, None).await;
    device.skip(&first, UndoContext::None).await;
    device
        .database
        .delete_task_attachment(&device.workspace, "AAAAAAAAAAAAAAA3")
        .await
        .unwrap();
    let mut conn = pool(&device.database).acquire().await.unwrap();
    set_task_deleted(&mut conn, &device.workspace, &removed, true)
        .await
        .unwrap();
    drop(conn);
    device.store_rejected_forms().await;
    assert_eq!(device.rejected().await, 6);
}

#[tokio::test]
async fn several_rejected_changes_among_others_recover_together() {
    let temp = tempfile::tempdir().unwrap();
    let device = Device::joined(&temp, "a").await;
    let peer = Device::joined(&temp, "b").await;
    let server = EncryptedSyncServer::new().await;
    mixed_queue(&device).await;
    device.sync(&server).await.unwrap();
    assert_converged(&server, &[&device, &peer]).await;
}

#[tokio::test]
async fn an_interrupted_repair_leaves_nothing_changed() {
    let temp = tempfile::tempdir().unwrap();
    let device = Device::joined(&temp, "a").await;
    let peer = Device::joined(&temp, "b").await;
    let server = EncryptedSyncServer::new().await;
    mixed_queue(&device).await;
    server.bind(&device.database).await.unwrap();
    let before = device.state().await;
    for (drop, trigger) in [
        (
            "DROP TRIGGER interrupt_images",
            "CREATE TRIGGER interrupt_images BEFORE UPDATE ON task_attachments
         WHEN OLD.attachment_id = 'AAAAAAAAAAAAAAA2'
         BEGIN SELECT RAISE(ABORT, 'interrupted'); END",
        ),
        (
            "DROP TRIGGER interrupt_series",
            "CREATE TRIGGER interrupt_series BEFORE UPDATE ON recurrence_series
         BEGIN SELECT RAISE(ABORT, 'interrupted'); END",
        ),
        (
            "DROP TRIGGER interrupt_outbox",
            "CREATE TRIGGER interrupt_outbox BEFORE INSERT ON local_e2ee_outbox
         BEGIN SELECT RAISE(ABORT, 'interrupted'); END",
        ),
    ] {
        device.execute(trigger).await;
        device.sync(&server).await.unwrap_err();
        assert_eq!(device.state().await, before);
        assert_eq!(device.rejected().await, 6);
        device.execute(drop).await;
    }
    assert_converged(&server, &[&device, &peer]).await;
}

#[tokio::test]
async fn two_processes_repair_and_send_the_same_queue() {
    let temp = tempfile::tempdir().unwrap();
    let device = Device::joined(&temp, "a").await;
    let same_file = Device::open(&temp, "a").await;
    let peer = Device::joined(&temp, "b").await;
    let server = EncryptedSyncServer::new().await;
    mixed_queue(&device).await;
    server.bind(&device.database).await.unwrap();
    for _ in 0..20 {
        // Losing a race for the shared outbox is an error for one round only.
        let _ = tokio::join!(device.sync(&server), same_file.sync(&server));
        if device.unsent().await == 0 {
            break;
        }
    }
    assert_converged(&server, &[&device, &peer]).await;
}

#[tokio::test]
async fn a_rejected_change_queued_after_a_partial_push_is_repaired() {
    let temp = tempfile::tempdir().unwrap();
    let device = Device::joined(&temp, "a").await;
    let peer = Device::joined(&temp, "b").await;
    let server = EncryptedSyncServer::new().await;
    let series = device.series("series", Some("09:00:00")).await;
    device.edit(&series, None, None).await;
    device.store_rejected_forms().await;
    assert!(server.push_one(&device.database).await.unwrap());
    assert_eq!(device.rejected().await, 0);

    device.edit(&series, None, Some("07:00:00")).await;
    device.edit(&series, None, None).await;
    device.store_rejected_forms().await;
    assert!(device.rejected().await > 0);
    assert_converged(&server, &[&device, &peer]).await;
}

#[tokio::test]
async fn undo_works_across_a_repair() {
    let temp = tempfile::tempdir().unwrap();
    let device = Device::joined(&temp, "a").await;
    let peer = Device::joined(&temp, "b").await;
    let server = EncryptedSyncServer::new().await;
    let series = device.series("series", Some("09:00:00")).await;
    assert_converged(&server, &[&device, &peer]).await;

    device.edit(&series, None, None).await;
    device.store_rejected_forms().await;
    let skipped = device.skip(&series, UndoContext::tui()).await;
    // Sends the template edit alone. The skip stays pending and undoable.
    assert!(server.push_one(&device.database).await.unwrap());
    assert_eq!(device.rejected().await, 0);
    device
        .database
        .apply_latest_tui_undo(&device.workspace.id)
        .await
        .unwrap()
        .unwrap();
    let resolved = device
        .rows("SELECT task_id FROM recurrence_occurrences WHERE outcome != ''")
        .await;
    assert!(!resolved.contains(&skipped.to_string()));
    device.skip(&series, UndoContext::tui()).await;
    assert_converged(&server, &[&device, &peer]).await;
}

#[tokio::test]
async fn undoing_an_edit_made_beside_a_rejected_image_works_after_the_repair() {
    let temp = tempfile::tempdir().unwrap();
    let device = Device::joined(&temp, "a").await;
    let peer = Device::joined(&temp, "b").await;
    let server = EncryptedSyncServer::new().await;
    let task = device.task("before").await;
    device.image(&task, "AAAAAAAAAAAAAAA1", 1).await;
    device
        .database
        .mutate_tasks(
            &device.workspace,
            vec![(
                task,
                TaskUpdate {
                    title: Some("after".into()),
                    ..TaskUpdate::default()
                },
            )],
            UndoContext::tui(),
        )
        .await
        .unwrap();
    device.store_rejected_forms().await;
    assert_converged(&server, &[&device, &peer]).await;
    device
        .database
        .apply_latest_tui_undo(&device.workspace.id)
        .await
        .unwrap()
        .unwrap();
    assert_converged(&server, &[&device, &peer]).await;
    let titles = peer.rows("SELECT title FROM tasks").await;
    assert_eq!(titles, ["before"]);
}

#[tokio::test]
async fn a_repaired_clear_conflicts_and_resolves_both_ways() {
    for keep_cleared in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let device = Device::joined(&temp, "a").await;
        let peer = Device::joined(&temp, "b").await;
        let server = EncryptedSyncServer::new().await;
        let series = device.series("series", Some("09:00:00")).await;
        assert_converged(&server, &[&device, &peer]).await;

        device.edit(&series, None, None).await;
        device.store_rejected_forms().await;
        device.skip(&series, UndoContext::None).await;
        peer.edit(&series, None, Some("10:00:00")).await;
        peer.skip(&series, UndoContext::None).await;
        peer.sync(&server).await.unwrap();
        device.sync(&server).await.unwrap();
        peer.sync(&server).await.unwrap();
        assert_eq!((device.conflicts().await, peer.conflicts().await), (1, 1));

        let value = if keep_cleared { "00:00:00" } else { "10:00:00" };
        peer.database
            .resolve_recurrence_conflict(&peer.workspace, &series, "available_local_time", value)
            .await
            .unwrap();
        assert_converged(&server, &[&peer, &device]).await;
        assert_eq!((device.conflicts().await, peer.conflicts().await), (0, 0));
        let stored = device
            .rows("SELECT available_local_time FROM recurrence_series")
            .await;
        assert_eq!(stored, [value]);
    }
}

#[tokio::test]
async fn a_backup_holding_rejected_changes_imports_and_syncs() {
    let temp = tempfile::tempdir().unwrap();
    let device = Device::open(&temp, "a").await;
    let series = device.series("series", Some("09:00:00")).await;
    device.edit(&series, Some("renamed"), None).await;
    device.skip(&series, UndoContext::None).await;
    device.store_rejected_forms().await;
    assert_eq!(device.rejected().await, 1);
    let export = device
        .database
        .export_data("2026-12-25T00:00:00Z".into())
        .await
        .unwrap();
    let restored = Device::open(&temp, "restored").await;
    restored.database.import_data(&export).await.unwrap();
    assert_eq!(restored.rejected().await, 1);
    mark_joined(&restored.database, false).await.unwrap();
    let peer = Device::joined(&temp, "b").await;
    let server = EncryptedSyncServer::new().await;
    assert_converged(&server, &[&restored, &peer]).await;
}

#[test]
fn midnight_and_no_time_produce_the_same_occurrences() {
    let zones = [
        "UTC",
        "Europe/Helsinki",
        "America/Sao_Paulo",
        "America/Havana",
        "America/Santiago",
        "Asia/Beirut",
        "Africa/Cairo",
        "Asia/Amman",
        "America/Asuncion",
        "Pacific/Apia",
        "Australia/Lord_Howe",
        "Pacific/Kiritimati",
    ];
    let workspace = "0000000000000000".parse().unwrap();
    let series = "AAAAAAAAAAAAAAAA".parse().unwrap();
    let mut late = 0;
    for zone in zones {
        for due in [RecurrenceDuePolicy::SameDay, RecurrenceDuePolicy::None] {
            let schedule = |time| {
                RecurrenceSchedule::new(
                    RecurrenceRule::daily(),
                    zone.parse().unwrap(),
                    "2009-01-01".parse().unwrap(),
                    time,
                    due,
                )
            };
            let none = schedule(None);
            let midnight = schedule(Some(NaiveTime::MIN));
            for slot in none
                .slots_on_or_after("2009-01-01".parse().unwrap())
                .take(366 * 18)
            {
                let (left, right) = (slot_values(&none, slot), slot_values(&midnight, slot));
                assert_eq!(left, right, "{zone} {slot}");
                assert_eq!(slot_cutoff(&none, slot), slot_cutoff(&midnight, slot));
                assert_eq!(
                    derive_occurrence_identity(&workspace, &series, &none, slot).ok(),
                    derive_occurrence_identity(&workspace, &series, &midnight, slot).ok()
                );
                late += usize::from(left.is_ok_and(|left| left.available_at != left.boundary_at));
            }
        }
    }
    assert_eq!(late, 0);
}

#[tokio::test]
async fn undoing_deletions_of_imported_rows_works_and_syncs() {
    let temp = tempfile::tempdir().unwrap();
    let device = Device::joined(&temp, "a").await;
    let peer = Device::joined(&temp, "b").await;
    let server = EncryptedSyncServer::new().await;
    let (database, workspace) = (&device.database, &device.workspace);
    let task = device.task("task").await;
    let note = database
        .add_note(workspace, &task, "note".into())
        .await
        .unwrap()
        .note_id;
    database.create_label(workspace, "home").await.unwrap();
    for sql in [
        "UPDATE labels SET created_at = '2026-01-01T00:00:00+00:00'",
        "UPDATE notes SET created_at = '2026-01-01T00:00:00+00:00'",
    ] {
        assert_eq!(device.execute(sql).await, 1);
    }

    let undo = async || {
        let undone = database.apply_latest_tui_undo(&workspace.id).await;
        assert!(undone.unwrap().is_some());
    };
    database
        .delete_label_with_tui_undo(workspace, "home")
        .await
        .unwrap();
    undo().await;
    database
        .delete_note_with_tui_undo(workspace, &task, &note)
        .await
        .unwrap();
    undo().await;

    let label = device.rows("SELECT created_at FROM labels").await;
    assert_eq!(label, ["2026-01-01T00:00:00.000000000Z"]);
    assert_converged(&server, &[&device, &peer]).await;
}
