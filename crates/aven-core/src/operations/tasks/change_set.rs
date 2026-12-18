mod management;
use management::{GraphInverse, Management, ProjectInverse};

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Result, ensure};
use sqlx::SqliteConnection;

use super::creation::{initial_status, insert_task, validate_task_draft};
use super::mutation::{
    append_task_undo_commands, apply_task_update, update_requests_inbox_promotion,
    validate_task_update,
};
use super::notes::add_note_in_transaction;
use super::{TaskDraft, TaskUpdate};
use crate::attachments::{validate_alt_text, validate_attachment_id, validate_filename};
use crate::choices::{TaskPriority, TaskStatus};
use crate::db::{Database, begin_immediate, conflict_exists};
use crate::error::CoreError;
use crate::ids::{ProjectId, TaskId, WorkspaceId};
use crate::labels::{ensure_label_exists_in_workspace, normalize_label};
use crate::operations::{
    RecurrenceStructuralMutation, RecurrenceTaskMutation, add_pinned_attachment_in_transaction,
    find_attachment, require_available_pin, soft_delete_attachment_in_transaction,
};
use crate::projects::find_project_by_id_in_workspace;
use crate::refs::{DisplayRefContext, get_task_in_workspace};
use crate::task_fields::TaskField;
use crate::types::{Project, Task};
use crate::undo::{TaskUndoSnapshot, UndoCommand, apply_consumer_undo_commands, task_snapshot};
use crate::workspaces::{Workspace, workspace_for_id};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChangeTarget {
    Existing(TaskId),
    /// A nonempty local ID introduced by an earlier Create in the same set.
    Local(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedTaskRef {
    pub task_id: TaskId,
    pub display_ref: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentChangeKind {
    Added,
    /// The task already had a live attachment with the same bytes; nothing was written.
    AlreadyPresent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentChange {
    /// Zero-based input operation that requested the attachment.
    pub operation_index: usize,
    pub task_id: TaskId,
    /// The inserted row, or the existing row that already holds the image.
    pub attachment_id: String,
    pub kind: AttachmentChangeKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSetOutcome {
    pub created: BTreeMap<String, CreatedTaskRef>,
    /// One entry per attachment operation, in input order.
    pub attachments: Vec<AttachmentChange>,
    pub undo_token: String,
}

pub(crate) enum ChangeSetOperation {
    Create {
        local_id: String,
        draft: TaskDraft,
        project_id: Option<ProjectId>,
    },
    Update {
        target: ChangeTarget,
        project_id: Option<ProjectId>,
        update: TaskUpdate,
    },
    AddNote {
        target: ChangeTarget,
        body: String,
    },
    LinkEpic {
        target: ChangeTarget,
        epic_id: TaskId,
    },
    SetEpicParent {
        target: ChangeTarget,
        epic: Option<ChangeTarget>,
    },
    SetDependency {
        target: ChangeTarget,
        blocker: ChangeTarget,
        linked: bool,
    },
    SetRelated {
        target: ChangeTarget,
        other: ChangeTarget,
        linked: bool,
    },
    CreateProject {
        project_id: ProjectId,
        name: String,
    },
    RenameProject {
        project_id: ProjectId,
        name: String,
    },
    DeleteProject {
        project_id: ProjectId,
    },
    AddAttachment {
        target: ChangeTarget,
        attachment_id: String,
        pin_id: String,
        filename: Option<String>,
        alt_text: Option<String>,
    },
}

pub(crate) struct IndexedChangeSetError {
    pub operation_index: Option<usize>,
    pub error: anyhow::Error,
}

impl From<anyhow::Error> for IndexedChangeSetError {
    fn from(error: anyhow::Error) -> Self {
        Self {
            operation_index: None,
            error,
        }
    }
}

impl IndexedChangeSetError {
    fn at(index: usize, error: anyhow::Error) -> Self {
        Self {
            operation_index: Some(index),
            error,
        }
    }
}

pub(crate) struct AppliedChangeSet {
    pub outcome: ChangeSetOutcome,
    pub note_ids: Vec<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename = "change_set")]
pub(crate) struct ChangeSetUndoToken {
    workspace_id: WorkspaceId,
    expected: BTreeMap<TaskId, TaskUndoSnapshot>,
    notes: Vec<NoteGuard>,
    /// Attachment rows inserted by the set; deduplicated adds are not recorded.
    #[serde(default)]
    attachments: Vec<AttachmentGuard>,
    groups: Vec<InverseGroup>,
    #[serde(default)]
    management: management::ManagementReceipt,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct AttachmentGuard {
    task_id: TaskId,
    attachment_id: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct NoteGuard {
    task_id: TaskId,
    note_id: String,
    body: String,
    change_id: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct InverseGroup {
    task_id: Option<TaskId>,
    queue_activity_before: Option<String>,
    commands: Vec<UndoCommand>,
    #[serde(default)]
    graph: Option<GraphInverse>,
    #[serde(default)]
    project: Option<ProjectInverse>,
}

impl Database {
    pub(crate) async fn apply_consumer_change_set(
        &self,
        workspace_id: &WorkspaceId,
        ops: Vec<ChangeSetOperation>,
    ) -> std::result::Result<AppliedChangeSet, IndexedChangeSetError> {
        let mut conn = self.acquire_writer().await?;
        let mut tx = begin_immediate(&mut conn)
            .await
            .map_err(anyhow::Error::from)?;
        let workspace = workspace_for_id(&mut tx, workspace_id).await?;
        validate_operations(&mut tx, &workspace, &ops).await?;
        let mut locals = BTreeMap::new();
        let mut token = ChangeSetUndoToken {
            workspace_id: workspace_id.clone(),
            expected: BTreeMap::new(),
            notes: Vec::new(),
            attachments: Vec::new(),
            groups: Vec::new(),
            management: Default::default(),
        };
        let mut attachments = Vec::new();
        for (index, op) in ops.into_iter().enumerate() {
            let attachment = execute_operation(&mut tx, &workspace, op, &mut locals, &mut token)
                .await
                .map_err(|error| IndexedChangeSetError::at(index, error))?;
            if let Some((task_id, attachment_id, kind)) = attachment {
                attachments.push(AttachmentChange {
                    operation_index: index,
                    task_id,
                    attachment_id,
                    kind,
                });
            }
        }
        // Final guards are checked once, not against intermediate states of repeated edits.
        for group in &token.groups {
            if let std::collections::btree_map::Entry::Vacant(entry) =
                token.expected.entry(match &group.task_id {
                    Some(id) => id.clone(),
                    None => continue,
                })
            {
                let snapshot = task_snapshot(&mut tx, workspace_id, entry.key()).await?;
                entry.insert(snapshot);
            }
        }
        token
            .management
            .finish(&mut tx, &workspace, &locals)
            .await?;
        let refs = DisplayRefContext::for_workspace(&mut tx, workspace_id).await?;
        let mut created = BTreeMap::new();
        for (local_id, task_id) in locals {
            let task = get_task_in_workspace(&mut tx, &workspace, &task_id).await?;
            created.insert(
                local_id,
                CreatedTaskRef {
                    task_id,
                    display_ref: refs.display_ref(&task),
                },
            );
        }
        let undo_token = serde_json::to_string(&token).map_err(anyhow::Error::from)?;
        let note_ids = token.notes.into_iter().map(|note| note.note_id).collect();
        tx.commit().await.map_err(anyhow::Error::from)?;
        Ok(AppliedChangeSet {
            outcome: ChangeSetOutcome {
                created,
                attachments,
                undo_token,
            },
            note_ids,
        })
    }

    pub(crate) async fn undo_consumer_change_set(&self, token: ChangeSetUndoToken) -> Result<()> {
        let mut conn = self.acquire_writer().await?;
        let mut tx = begin_immediate(&mut conn).await?;
        let workspace = workspace_for_id(&mut tx, &token.workspace_id).await?;
        token.management.validate(&mut tx, &workspace).await?;
        for (task_id, expected) in &token.expected {
            let current = task_snapshot(&mut tx, &token.workspace_id, task_id).await?;
            ensure!(
                current == *expected,
                CoreError::generation_conflict("task changed after the change set")
            );
        }
        for note in &token.notes {
            let current: Option<(String, String)> = sqlx::query_as(
                "SELECT body, change_id FROM notes WHERE workspace_id = ? AND task_id = ? AND id = ?",
            ).bind(&token.workspace_id).bind(&note.task_id).bind(&note.note_id)
                .fetch_optional(&mut *tx).await?;
            ensure!(
                current
                    .as_ref()
                    .is_some_and(|(body, change)| body == &note.body && change == &note.change_id),
                CoreError::generation_conflict("note changed after the change set")
            );
        }
        // Attachments go first so a created task is deleted without live attachments.
        let deleted_at = crate::ids::now();
        let mut hashes = Vec::new();
        for guard in token.attachments.iter().rev() {
            // A row that is already deleted or gone needs no inverse.
            let attachment = find_attachment(&mut tx, &workspace.id, &guard.attachment_id)
                .await?
                .filter(|attachment| !attachment.deleted && attachment.task_id == guard.task_id);
            if let Some(attachment) = attachment {
                soft_delete_attachment_in_transaction(
                    &mut tx,
                    &workspace,
                    &attachment,
                    &deleted_at,
                )
                .await?;
                hashes.push(attachment.sha256);
            }
        }
        crate::attachments::lifecycle::reconcile_liveness_for_hashes_in_transaction(
            &mut tx,
            &hashes,
            &crate::attachments::lifecycle::SystemClock,
        )
        .await?;
        for group in token.groups.into_iter().rev() {
            for command in &group.commands {
                if let UndoCommand::SetTaskField {
                    task_id,
                    field,
                    before,
                    ..
                } = command
                {
                    if field == "deleted" && before == "0" {
                        let task = get_task_in_workspace(&mut tx, &workspace, task_id).await?;
                        require_project(&mut tx, &workspace, &task.project_id).await?;
                    }
                    if field == "is_epic" && before == "0" {
                        ensure!(
                            !crate::operations::task_has_epic_children(
                                &mut tx,
                                &workspace.id,
                                task_id
                            )
                            .await?,
                            CoreError::generation_conflict(
                                "epic gained children after the change set"
                            )
                        );
                    }
                    if (field == "is_epic" && before == "1") || field == "project" {
                        let linked: bool = sqlx::query_scalar(
                            "SELECT EXISTS(SELECT 1 FROM task_epic_links WHERE workspace_id = ? AND (child_task_id = ? OR (? AND epic_task_id = ?)))")
                            .bind(&workspace.id).bind(task_id).bind(field == "project").bind(task_id)
                            .fetch_one(&mut *tx).await?;
                        ensure!(
                            !linked,
                            CoreError::generation_conflict(
                                "epic membership changed after the change set"
                            )
                        );
                    }
                }
            }
            apply_consumer_undo_commands(&mut tx, &token.workspace_id, &group.commands).await?;
            if let Some(graph) = group.graph {
                graph.undo(&mut tx, &workspace).await?;
            }
            if let Some(project) = group.project {
                project.undo(&mut tx, &workspace, &token.management).await?;
            }
            if let Some(activity) = group.queue_activity_before {
                sqlx::query(
                    "UPDATE tasks SET queue_activity_at = ? WHERE workspace_id = ? AND id = ?",
                )
                .bind(activity)
                .bind(&token.workspace_id)
                .bind(group.task_id.as_ref().expect("task activity inverse"))
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn validate_operations(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    ops: &[ChangeSetOperation],
) -> std::result::Result<(), IndexedChangeSetError> {
    let mut tasks = HashMap::<ChangeTarget, Task>::new();
    let mut management = Management::load(conn, workspace)
        .await
        .map_err(IndexedChangeSetError::from)?;
    let mut attachment_ids = HashSet::new();
    let mut introduced_labels = HashSet::new();
    let at = crate::ids::now_utc();
    for (index, op) in ops.iter().enumerate() {
        let result: Result<()> = async {
            match op {
                ChangeSetOperation::Create {
                    local_id,
                    draft,
                    project_id,
                } => {
                    ensure!(
                        !local_id.trim().is_empty(),
                        CoreError::validation("local ID must not be empty")
                    );
                    let target = ChangeTarget::Local(local_id.clone());
                    ensure!(
                        !tasks.contains_key(&target),
                        CoreError::validation("duplicate local ID")
                    );
                    validate_task_draft(draft)?;
                    let project = match project_id {
                        Some(id) => management.project(id)?.clone(),
                        None => management.project_key(
                            draft
                                .project
                                .as_deref()
                                .expect("capture requires a project"),
                        )?,
                    };
                    validate_labels(conn, workspace, &draft.labels, true, &mut introduced_labels)
                        .await?;
                    let (status, priority) = initial_status(draft)?;
                    tasks.insert(
                        target,
                        Task {
                            id: TaskId::new(),
                            workspace_id: workspace.id.clone(),
                            title: draft.title.clone(),
                            description: draft.description.clone(),
                            project_id: project.id,
                            project_key: project.key,
                            project_prefix: project.prefix,
                            status,
                            priority,
                            source: draft.source,
                            created_at: String::new(),
                            updated_at: String::new(),
                            queue_activity_at: String::new(),
                            available_at: draft.available_at.clone(),
                            due_on: draft.due_on.clone(),
                            deleted: false,
                            is_epic: draft.is_epic,
                        },
                    );
                }
                ChangeSetOperation::Update {
                    target,
                    project_id,
                    update,
                } => {
                    let task = effective_task(conn, workspace, target, &mut tasks).await?;
                    validate_task_update(update)?;
                    let project = match project_id {
                        Some(id) => Some(management.project(id)?.clone()),
                        None => None,
                    };
                    if project.as_ref().is_some_and(|p| p.id != task.project_id) {
                        management.validate_project_move(task)?;
                    }
                    management
                        .validate_update(conn, workspace, task, update)
                        .await?;
                    let fields = consumer_update_fields(task, project.as_ref(), update);
                    let target_status = fields
                        .iter()
                        .find(|(field, _)| *field == TaskField::Status)
                        .map(|(_, value)| TaskStatus::parse(value))
                        .transpose()?;
                    if matches!(target, ChangeTarget::Existing(_)) {
                        crate::operations::recurrence::validate_consumer_recurrence_mutation(
                            conn,
                            workspace,
                            &task.id,
                            task.status,
                            target_status,
                            at,
                        )
                        .await?;
                    }
                    if let Some(project) = &project {
                        task.project_key = project.key.clone();
                        task.project_prefix = project.prefix.clone();
                    }
                    for (field, value) in fields {
                        if field.current_value(task) != value
                            && matches!(target, ChangeTarget::Existing(_))
                        {
                            ensure!(
                                !conflict_exists(conn, &workspace.id, &task.id, field.as_str())
                                    .await?,
                                CoreError::open_conflict(format!(
                                    "error conflicted-field ref={} field={}",
                                    task.id,
                                    field.as_str()
                                ))
                            );
                        }
                        set_effective_field(task, field, value)?;
                    }
                    validate_labels(
                        conn,
                        workspace,
                        &update.add_labels,
                        update.create_missing_labels,
                        &mut introduced_labels,
                    )
                    .await?;
                    validate_labels(
                        conn,
                        workspace,
                        &update.remove_labels,
                        false,
                        &mut introduced_labels,
                    )
                    .await?;
                    if matches!(target, ChangeTarget::Existing(_)) {
                        crate::metadata::validate_task_metadata_result(
                            conn,
                            &workspace.id,
                            &task.id,
                            &[],
                            &[],
                        )
                        .await?;
                    }
                }
                ChangeSetOperation::AddNote { target, .. } => {
                    let task = effective_task(conn, workspace, target, &mut tasks).await?;
                    if matches!(target, ChangeTarget::Existing(_)) {
                        crate::operations::recurrence::validate_consumer_recurrence_mutation(
                            conn,
                            workspace,
                            &task.id,
                            task.status,
                            None,
                            at,
                        )
                        .await?;
                    }
                }
                ChangeSetOperation::LinkEpic { target, epic_id } => {
                    let child = effective_task(conn, workspace, target, &mut tasks)
                        .await?
                        .clone();
                    let epic = effective_task(
                        conn,
                        workspace,
                        &ChangeTarget::Existing(epic_id.clone()),
                        &mut tasks,
                    )
                    .await?;
                    ensure!(epic.is_epic, CoreError::validation("epic is unavailable"));
                    crate::operations::epics::validate_epic_link(&child, epic)?;
                    for task in [&child, &*epic] {
                        crate::operations::recurrence::validate_consumer_recurrence_mutation(
                            conn,
                            workspace,
                            &task.id,
                            task.status,
                            None,
                            at,
                        )
                        .await?;
                    }
                    let existing = management.parents.get(&child.id);
                    ensure!(
                        existing.is_none_or(|parent| parent == epic_id),
                        CoreError::validation("error epic-child-already-linked")
                    );
                    management.parents.insert(child.id, epic_id.clone());
                }
                op @ (ChangeSetOperation::SetEpicParent { .. }
                | ChangeSetOperation::SetDependency { .. }
                | ChangeSetOperation::SetRelated { .. }
                | ChangeSetOperation::CreateProject { .. }
                | ChangeSetOperation::RenameProject { .. }
                | ChangeSetOperation::DeleteProject { .. }) => {
                    management.validate(conn, workspace, op, &mut tasks).await?;
                }
                ChangeSetOperation::AddAttachment {
                    target,
                    attachment_id,
                    pin_id,
                    filename,
                    alt_text,
                } => {
                    validate_attachment_id(attachment_id)
                        .and_then(|()| validate_filename(filename.as_deref()))
                        .and_then(|()| validate_alt_text(alt_text.as_deref()))
                        .map_err(|error| CoreError::validation(error.to_string()))?;
                    ensure!(
                        attachment_ids.insert(attachment_id.clone()),
                        CoreError::validation("duplicate attachment ID")
                    );
                    let task = effective_task(conn, workspace, target, &mut tasks).await?;
                    if matches!(target, ChangeTarget::Existing(_)) {
                        crate::operations::recurrence::validate_consumer_recurrence_mutation(
                            conn,
                            workspace,
                            &task.id,
                            task.status,
                            None,
                            at,
                        )
                        .await?;
                    }
                    let pin = require_available_pin(conn, &workspace.id, pin_id).await?;
                    // A retried set may find its own earlier row; execution dedupes it.
                    let existing: Option<(TaskId, String, bool)> = sqlx::query_as(
                        "SELECT task_id, sha256, deleted != 0 FROM task_attachments
                         WHERE workspace_id = ? AND attachment_id = ?",
                    )
                    .bind(&workspace.id)
                    .bind(attachment_id)
                    .fetch_optional(&mut *conn)
                    .await?;
                    if let Some((task_id, sha256, deleted)) = existing {
                        ensure!(
                            matches!(target, ChangeTarget::Existing(id) if *id == task_id)
                                && sha256 == pin.sha256
                                && !deleted,
                            CoreError::validation(format!(
                                "error attachment-id-in-use id={attachment_id}"
                            ))
                        );
                    }
                }
            }
            Ok(())
        }
        .await;
        result.map_err(|error| IndexedChangeSetError::at(index, error))?;
    }
    Ok(())
}

// Track names, not database rows: preflight must not persist staged labels.
// Adds precede removals, matching apply_task_update, even within one operation.
async fn validate_labels(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    labels: &[String],
    create_missing: bool,
    introduced: &mut HashSet<String>,
) -> Result<()> {
    for label in labels {
        let name = normalize_label(label);
        if create_missing {
            ensure!(
                !name.is_empty(),
                CoreError::validation("error invalid-label")
            );
            introduced.insert(name);
        } else if !introduced.contains(&name) {
            ensure_label_exists_in_workspace(conn, &workspace.id, label).await?;
        }
    }
    Ok(())
}

async fn effective_task<'a>(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    target: &ChangeTarget,
    tasks: &'a mut HashMap<ChangeTarget, Task>,
) -> Result<&'a mut Task> {
    if !tasks.contains_key(target) {
        let ChangeTarget::Existing(task_id) = target else {
            return Err(
                CoreError::validation("local target must refer to an earlier create").into(),
            );
        };
        let task = get_task_in_workspace(conn, workspace, task_id).await?;
        tasks.insert(target.clone(), task);
    }
    let task = tasks.get_mut(target).expect("effective task loaded");
    ensure!(!task.deleted, CoreError::not_found("task is deleted"));
    Ok(task)
}

async fn require_project(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    id: &ProjectId,
) -> Result<Project> {
    find_project_by_id_in_workspace(conn, &workspace.id, id)
        .await?
        .ok_or_else(|| CoreError::not_found("selected project is unavailable").into())
}

fn consumer_update_fields(
    task: &Task,
    project: Option<&Project>,
    update: &TaskUpdate,
) -> Vec<(TaskField, String)> {
    let mut fields = Vec::new();
    if let Some(project) = project {
        fields.push((TaskField::Project, project.id.to_string()));
    }
    if let Some(value) = &update.title {
        fields.push((TaskField::Title, value.clone()));
    }
    if let Some(value) = &update.description {
        fields.push((TaskField::Description, value.clone()));
    }
    let promote = task.status == TaskStatus::Inbox && update_requests_inbox_promotion(update);
    if promote {
        fields.push((TaskField::Status, "todo".into()));
    } else if let Some(value) = &update.status {
        fields.push((TaskField::Status, value.clone()));
    }
    if let Some(value) = &update.priority {
        fields.push((TaskField::Priority, value.clone()));
    }
    if let Some(value) = &update.available_at {
        fields.push((TaskField::AvailableAt, value.clone().unwrap_or_default()));
    }
    if let Some(value) = &update.due_on {
        fields.push((TaskField::DueOn, value.clone().unwrap_or_default()));
    }
    if let Some(value) = update.is_epic {
        fields.push((TaskField::IsEpic, if value { "1" } else { "0" }.into()));
    }
    if let Some(value) = update.deleted {
        fields.push((TaskField::Deleted, if value { "1" } else { "0" }.into()));
    }
    fields
}

fn set_effective_field(task: &mut Task, field: TaskField, value: String) -> Result<()> {
    match field {
        TaskField::Title => task.title = value,
        TaskField::Description => task.description = value,
        TaskField::Project => task.project_id = value.parse()?,
        TaskField::Status => task.status = TaskStatus::parse(&value)?,
        TaskField::Priority => task.priority = TaskPriority::parse(&value)?,
        TaskField::AvailableAt => task.available_at = (!value.is_empty()).then_some(value),
        TaskField::DueOn => task.due_on = (!value.is_empty()).then_some(value),
        TaskField::Deleted => task.deleted = value == "1",
        TaskField::IsEpic => task.is_epic = value == "1",
    }
    Ok(())
}

fn resolve_target(target: ChangeTarget, locals: &BTreeMap<String, TaskId>) -> TaskId {
    match target {
        ChangeTarget::Existing(id) => id,
        ChangeTarget::Local(local) => locals.get(&local).expect("local target validated").clone(),
    }
}

async fn execute_operation(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    op: ChangeSetOperation,
    locals: &mut BTreeMap<String, TaskId>,
    token: &mut ChangeSetUndoToken,
) -> Result<Option<(TaskId, String, AttachmentChangeKind)>> {
    let group = match op {
        ChangeSetOperation::Create {
            local_id,
            mut draft,
            project_id,
        } => {
            if let Some(id) = project_id {
                draft.project = Some(require_project(conn, workspace, &id).await?.key);
            }
            // Consumer capture undo retains workspace labels, which other tasks may reuse.
            let inserted = insert_task(conn, workspace, draft, true, true).await?;
            let expected = task_snapshot(conn, &workspace.id, &inserted.id).await?;
            locals.insert(local_id, inserted.id.clone());
            InverseGroup {
                task_id: Some(inserted.id.clone()),
                graph: None,
                project: None,
                queue_activity_before: None,
                commands: vec![UndoCommand::DeleteCreatedTask {
                    task_id: inserted.id,
                    create_change_id: None,
                    expected,
                    attachment_ids: Vec::new(),
                    attachment_change_ids: Vec::new(),
                }],
            }
        }
        ChangeSetOperation::Update {
            target,
            project_id,
            update,
        } => {
            let task_id = resolve_target(target, locals);
            let before = task_snapshot(conn, &workspace.id, &task_id).await?;
            if let Some(id) = project_id {
                let project = require_project(conn, workspace, &id).await?;
                crate::mutation::set_task_project(conn, workspace, &task_id, &project).await?;
            }
            // Undo owns task label membership, not shared workspace label definitions.
            let mut hashes = BTreeSet::new();
            let (_changed, _created_labels) =
                apply_task_update(conn, workspace, &task_id, &update, &mut hashes).await?;
            crate::attachments::lifecycle::reconcile_liveness_for_hashes_in_transaction(
                conn,
                &hashes.into_iter().collect::<Vec<_>>(),
                &crate::attachments::lifecycle::SystemClock,
            )
            .await?;
            let after = task_snapshot(conn, &workspace.id, &task_id).await?;
            let mut commands = Vec::new();
            append_task_undo_commands(&task_id, &before, &after, &mut commands);
            InverseGroup {
                task_id: Some(task_id),
                graph: None,
                project: None,
                queue_activity_before: Some(before.queue_activity_at),
                commands,
            }
        }
        ChangeSetOperation::AddNote { target, body } => {
            let task_id = resolve_target(target, locals);
            let before = get_task_in_workspace(conn, workspace, &task_id).await?;
            let note = add_note_in_transaction(conn, workspace, &task_id, body.clone()).await?;
            token.notes.push(NoteGuard {
                task_id: task_id.clone(),
                note_id: note.note_id.clone(),
                body,
                change_id: note.change_id.clone(),
            });
            InverseGroup {
                task_id: Some(task_id.clone()),
                graph: None,
                project: None,
                queue_activity_before: Some(before.queue_activity_at),
                commands: vec![UndoCommand::DeleteCreatedNote {
                    task_id,
                    note_id: note.note_id,
                    note_add_change_id: note.change_id,
                    restoration_change_ids: Vec::new(),
                }],
            }
        }
        ChangeSetOperation::LinkEpic { target, epic_id } => {
            let task_id = resolve_target(target, locals);
            crate::operations::epics::require_consumer_epic(conn, workspace, &epic_id).await?;
            let outcome = crate::operations::add_task_to_epic_in_transaction(
                conn, workspace, &task_id, &epic_id,
            )
            .await?;
            InverseGroup {
                task_id: Some(task_id.clone()),
                graph: None,
                project: None,
                queue_activity_before: None,
                commands: if outcome.changed {
                    vec![UndoCommand::AddEpicChild {
                        epic_id,
                        child_id: task_id,
                    }]
                } else {
                    Vec::new()
                },
            }
        }
        op @ (ChangeSetOperation::SetEpicParent { .. }
        | ChangeSetOperation::SetDependency { .. }
        | ChangeSetOperation::SetRelated { .. }
        | ChangeSetOperation::CreateProject { .. }
        | ChangeSetOperation::RenameProject { .. }
        | ChangeSetOperation::DeleteProject { .. }) => {
            return management::execute(conn, workspace, op, locals, token)
                .await
                .map(|()| None);
        }
        ChangeSetOperation::AddAttachment {
            target,
            attachment_id,
            pin_id,
            filename,
            alt_text,
        } => {
            let task_id = resolve_target(target, locals);
            crate::operations::route_recurrence_task_mutation(
                conn,
                workspace,
                &task_id,
                RecurrenceTaskMutation::Structural(RecurrenceStructuralMutation::Attachments),
                &crate::ids::now(),
            )
            .await?;
            let pin = require_available_pin(conn, &workspace.id, &pin_id).await?;
            let added = add_pinned_attachment_in_transaction(
                conn,
                workspace,
                &task_id,
                &attachment_id,
                &pin,
                filename.as_deref(),
                alt_text.as_deref(),
            )
            .await?;
            crate::attachments::lifecycle::reconcile_liveness_for_hashes_in_transaction(
                conn,
                std::slice::from_ref(&pin.sha256),
                &crate::attachments::lifecycle::SystemClock,
            )
            .await?;
            let kind = if added.inserted {
                token.attachments.push(AttachmentGuard {
                    task_id: task_id.clone(),
                    attachment_id: added.attachment_id.clone(),
                });
                AttachmentChangeKind::Added
            } else {
                AttachmentChangeKind::AlreadyPresent
            };
            return Ok(Some((task_id, added.attachment_id, kind)));
        }
    };
    if !group.commands.is_empty() || group.graph.is_some() || group.project.is_some() {
        token.groups.push(group);
    }
    Ok(None)
}
