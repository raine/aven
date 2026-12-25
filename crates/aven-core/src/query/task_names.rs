use std::collections::HashSet;

use anyhow::Result;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};

use crate::choices::TaskStatus;
use crate::ids::{TaskId, WorkspaceId};
use crate::recurrence::RecurrenceSeriesId;
use crate::refs::DisplayRefContext;

use super::sorting::push_sort;
use super::{SortDirection, TaskSort, fragments};

/// What a picker shows of a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskName {
    pub id: TaskId,
    pub display_ref: String,
    pub project_key: String,
    pub title: String,
    pub status: TaskStatus,
    pub is_epic: bool,
}

/// The tasks an unfiltered task list holds, in the same order and with the
/// finished tasks of a recurring series under the first of them.
pub(super) async fn list_task_names_in_workspace(
    conn: &mut SqliteConnection,
    workspace_id: &WorkspaceId,
    sort: TaskSort,
    direction: SortDirection,
) -> Result<Vec<TaskName>> {
    let display_refs = DisplayRefContext::for_workspace(conn, workspace_id).await?;
    let mut query = QueryBuilder::<Sqlite>::new(
        "SELECT t.id, p.prefix AS project_prefix, p.key AS project_key, t.title, t.status,
                t.is_epic,
                (SELECT o.series_id FROM recurrence_occurrences o
                 WHERE o.workspace_id = t.workspace_id AND o.task_id = t.id) AS series_id
         FROM tasks t JOIN projects p ON p.workspace_id = t.workspace_id AND p.id = t.project_id
         WHERE t.workspace_id = ",
    );
    query.push_bind(workspace_id);
    query.push(" AND t.deleted = 0 AND ");
    query.push(fragments::ordinary_task_clause("t"));
    push_sort(&mut query, sort, direction);
    let mut listed_series = HashSet::new();
    let mut names = Vec::new();
    for row in query.build().fetch_all(&mut *conn).await? {
        let status = TaskStatus::parse(row.try_get("status")?)?;
        let series_id: Option<RecurrenceSeriesId> = row.try_get("series_id")?;
        if status.is_terminal()
            && series_id.is_some_and(|series_id| !listed_series.insert(series_id))
        {
            continue;
        }
        let id: TaskId = row.try_get("id")?;
        let project_prefix: &str = row.try_get("project_prefix")?;
        names.push(TaskName {
            display_ref: display_refs.display_ref_for_id(workspace_id, project_prefix, &id),
            id,
            project_key: row.try_get("project_key")?,
            title: row.try_get("title")?,
            status,
            is_epic: row.try_get("is_epic")?,
        });
    }
    Ok(names)
}
