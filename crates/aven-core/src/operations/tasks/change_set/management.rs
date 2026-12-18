use super::*;
use crate::change_log::{ChangeEntity, ChangePayload, append_change, op_type};
use crate::operations::projects::{ProjectMetadata, set_project_metadata};
use crate::projects::{create_project_with_id_in_workspace, normalize_key};
use sqlx::Row;

pub(super) struct Management {
    projects: HashMap<ProjectId, Project>,
    deleted: HashSet<ProjectId>,
    created: HashSet<ProjectId>,
    pub(super) parents: HashMap<TaskId, TaskId>,
    dependencies: HashSet<(TaskId, TaskId)>,
}

impl Management {
    pub(super) async fn load(conn: &mut SqliteConnection, workspace: &Workspace) -> Result<Self> {
        let mut projects = HashMap::new();
        let mut deleted = HashSet::new();
        for row in sqlx::query(
            "SELECT id, key, name, prefix, deleted FROM projects WHERE workspace_id = ?",
        )
        .bind(&workspace.id)
        .fetch_all(&mut *conn)
        .await?
        {
            let id: ProjectId = row.get("id");
            if row.get::<bool, _>("deleted") {
                deleted.insert(id.clone());
            }
            projects.insert(
                id.clone(),
                Project {
                    id,
                    workspace_id: workspace.id.clone(),
                    key: row.get("key"),
                    name: row.get("name"),
                    prefix: row.get("prefix"),
                },
            );
        }
        let parents = sqlx::query_as::<_, (TaskId, TaskId)>(
            "SELECT child_task_id, epic_task_id FROM task_epic_links WHERE workspace_id = ?",
        )
        .bind(&workspace.id)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .collect();
        let dependencies = sqlx::query_as::<_, (TaskId, TaskId)>(
            "SELECT task_id, depends_on_task_id FROM task_dependencies WHERE workspace_id = ?",
        )
        .bind(&workspace.id)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .collect();
        Ok(Self {
            projects,
            deleted,
            created: HashSet::new(),
            parents,
            dependencies,
        })
    }

    pub(super) fn project(&self, id: &ProjectId) -> Result<&Project> {
        ensure!(
            !self.deleted.contains(id),
            CoreError::not_found("selected project is unavailable")
        );
        self.projects
            .get(id)
            .ok_or_else(|| CoreError::not_found("selected project is unavailable").into())
    }

    pub(super) fn project_key(&self, key: &str) -> Result<Project> {
        self.projects
            .values()
            .find(|p| {
                !self.deleted.contains(&p.id)
                    && (p.key == normalize_key(key) || p.name.eq_ignore_ascii_case(key))
            })
            .cloned()
            .ok_or_else(|| CoreError::not_found("selected project is unavailable").into())
    }

    fn name(&self, id: &ProjectId, name: &str) -> Result<(String, String)> {
        let name = name.trim().to_owned();
        let key = normalize_key(&name);
        ensure!(
            !key.is_empty(),
            CoreError::validation("error invalid-project")
        );
        ensure!(
            !self.projects.values().any(|p| p.key == key && &p.id != id),
            CoreError::validation(format!("error project-exists project={key}"))
        );
        Ok((key, name))
    }

    pub(super) fn validate_project_move(&self, task: &Task) -> Result<()> {
        ensure!(
            !self.parents.contains_key(&task.id) && !self.parents.values().any(|id| id == &task.id),
            CoreError::validation(
                "error epic-project-move; unlink epic membership before moving projects"
            )
        );
        Ok(())
    }

    pub(super) async fn validate_update(
        &self,
        conn: &mut SqliteConnection,
        workspace: &Workspace,
        task: &Task,
        update: &TaskUpdate,
    ) -> Result<()> {
        self.project(&task.project_id)?;
        if let Some(flag) = update.is_epic {
            if flag && !task.is_epic {
                ensure!(
                    !self.parents.contains_key(&task.id),
                    CoreError::validation("error epic-child-already-linked")
                );
            }
            if !flag {
                ensure!(
                    !self.parents.values().any(|id| id == &task.id),
                    CoreError::validation("error epic-has-children")
                );
            }
        }
        if update.deleted == Some(true) && !task.status.is_terminal() {
            let projected: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM recurrence_occurrences WHERE workspace_id = ? AND task_id = ? AND projection_state = 'projected')")
                .bind(&workspace.id).bind(&task.id).fetch_one(&mut *conn).await?;
            ensure!(
                !projected,
                CoreError::validation(
                    "error recurrence-current-delete; skip, pause, or stop the series"
                )
            );
        }
        Ok(())
    }

    pub(super) async fn validate(
        &mut self,
        conn: &mut SqliteConnection,
        workspace: &Workspace,
        op: &ChangeSetOperation,
        tasks: &mut HashMap<ChangeTarget, Task>,
    ) -> Result<()> {
        match op {
            ChangeSetOperation::CreateProject { project_id, name } => {
                let (key, name) = self.name(project_id, name)?;
                if let Some(current) = self.projects.get(project_id) {
                    ensure!(
                        current.key == key,
                        CoreError::validation("error project-id-in-use")
                    );
                    if !self.deleted.remove(project_id) {
                        return Ok(());
                    }
                } else {
                    self.projects.insert(
                        project_id.clone(),
                        Project {
                            id: project_id.clone(),
                            workspace_id: workspace.id.clone(),
                            key,
                            name,
                            prefix: project_id.to_string(),
                        },
                    );
                }
                self.created.insert(project_id.clone());
            }
            ChangeSetOperation::RenameProject { project_id, name } => {
                self.project(project_id)?;
                let (key, name) = self.name(project_id, name)?;
                let project = self.projects.get_mut(project_id).expect("project loaded");
                project.key = key.clone();
                project.name = name;
                for task in tasks.values_mut().filter(|t| &t.project_id == project_id) {
                    task.project_key = key.clone();
                }
            }
            ChangeSetOperation::DeleteProject { project_id } => {
                self.project(project_id)?;
                ensure!(
                    !self.created.contains(project_id),
                    CoreError::validation("error project-created-in-batch")
                );
                require_project_unassociated(conn, workspace, project_id).await?;
                let mut live: HashSet<TaskId> = sqlx::query_scalar(
                    "SELECT id FROM tasks WHERE workspace_id = ? AND project_id = ? AND deleted = 0")
                    .bind(&workspace.id).bind(project_id).fetch_all(&mut *conn).await?.into_iter().collect();
                for task in tasks.values() {
                    live.remove(&task.id);
                    if &task.project_id == project_id && !task.deleted {
                        live.insert(task.id.clone());
                    }
                }
                ensure!(
                    live.is_empty(),
                    CoreError::validation(format!("error project-has-tasks count={}", live.len()))
                );
                self.deleted.insert(project_id.clone());
            }
            ChangeSetOperation::SetEpicParent { target, epic } => {
                let child = effective_task(conn, workspace, target, tasks)
                    .await?
                    .clone();
                self.project(&child.project_id)?;
                if let Some(parent) = epic {
                    let parent = effective_task(conn, workspace, parent, tasks).await?;
                    self.project(&parent.project_id)?;
                    ensure!(parent.is_epic, CoreError::validation("epic is unavailable"));
                    crate::operations::epics::validate_epic_link(&child, parent)?;
                    validate_recurrence(conn, workspace, parent).await?;
                    self.parents.insert(child.id.clone(), parent.id.clone());
                } else {
                    self.parents.remove(&child.id);
                }
                validate_recurrence(conn, workspace, &child).await?;
            }
            ChangeSetOperation::SetDependency {
                target,
                blocker,
                linked,
            } => {
                let task = effective_task(conn, workspace, target, tasks)
                    .await?
                    .clone();
                let other = effective_task(conn, workspace, blocker, tasks)
                    .await?
                    .clone();
                self.project(&task.project_id)?;
                self.project(&other.project_id)?;
                ensure!(
                    task.id != other.id,
                    CoreError::validation("error dependency-self")
                );
                validate_recurrence(conn, workspace, &task).await?;
                validate_recurrence(conn, workspace, &other).await?;
                let pair = (task.id.clone(), other.id.clone());
                if *linked {
                    let mut stack = vec![other.id.clone()];
                    let mut visited = HashSet::new();
                    while let Some(id) = stack.pop() {
                        ensure!(
                            id != task.id,
                            CoreError::validation("error dependency-cycle")
                        );
                        if visited.insert(id.clone()) {
                            stack.extend(
                                self.dependencies
                                    .iter()
                                    .filter(|(from, _)| from == &id)
                                    .map(|(_, to)| to.clone()),
                            );
                        }
                    }
                    self.dependencies.insert(pair);
                } else {
                    self.dependencies.remove(&pair);
                }
            }
            ChangeSetOperation::SetRelated { target, other, .. } => {
                let task = effective_task(conn, workspace, target, tasks)
                    .await?
                    .clone();
                let other = effective_task(conn, workspace, other, tasks).await?;
                self.project(&task.project_id)?;
                self.project(&other.project_id)?;
                crate::operations::canonical_related_pair(&task.id, &other.id)?;
            }
            _ => unreachable!("management preflight operation"),
        }
        Ok(())
    }
}

async fn validate_recurrence(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    task: &Task,
) -> Result<()> {
    crate::operations::recurrence::validate_consumer_recurrence_mutation(
        conn,
        workspace,
        &task.id,
        task.status,
        None,
        crate::ids::now_utc(),
    )
    .await
}

async fn require_project_unassociated(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    id: &ProjectId,
) -> Result<()> {
    let series: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM recurrence_series WHERE workspace_id = ? AND project_id = ? AND deleted = 0 AND state IN ('active', 'paused')")
        .bind(&workspace.id).bind(id).fetch_one(&mut *conn).await?;
    ensure!(
        series == 0,
        CoreError::validation(format!("error project-has-recurrence count={series}"))
    );
    let paths: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM project_paths WHERE workspace_id = ? AND project_id = ?",
    )
    .bind(&workspace.id)
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;
    ensure!(
        paths == 0,
        CoreError::validation(format!("error project-has-path-mapping count={paths}"))
    );
    Ok(())
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum GraphKind {
    Epic,
    Dependency,
    Related,
}
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct GraphKey {
    kind: GraphKind,
    task: TaskId,
    other: TaskId,
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct ManagementReceipt {
    graphs: Vec<(GraphKey, String)>,
    projects: HashMap<ProjectId, String>,
    created_tasks: BTreeSet<TaskId>,
}

impl ManagementReceipt {
    fn graph(&mut self, key: GraphKey) {
        if !self.graphs.iter().any(|(existing, _)| *existing == key) {
            self.graphs.push((key, String::new()));
        }
    }
    pub(super) async fn finish(
        &mut self,
        conn: &mut SqliteConnection,
        workspace: &Workspace,
        locals: &BTreeMap<String, TaskId>,
    ) -> Result<()> {
        self.created_tasks.extend(locals.values().cloned());
        for (key, expected) in &mut self.graphs {
            *expected = graph_stamp(conn, workspace, key).await?;
        }
        for (id, expected) in &mut self.projects {
            *expected = project_stamp(conn, workspace, id).await?;
        }
        Ok(())
    }
    pub(super) async fn validate(
        &self,
        conn: &mut SqliteConnection,
        workspace: &Workspace,
    ) -> Result<()> {
        for (key, expected) in &self.graphs {
            ensure!(
                graph_stamp(conn, workspace, key).await? == *expected,
                CoreError::generation_conflict("relationship changed after the change set")
            );
        }
        for (id, expected) in &self.projects {
            ensure!(
                project_stamp(conn, workspace, id).await? == *expected,
                CoreError::generation_conflict("project changed after the change set")
            );
        }
        Ok(())
    }
}

// Receipts guard domain state, not append-only history: reversing a later
// receipt may restore this state using new change IDs.
async fn graph_stamp(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    key: &GraphKey,
) -> Result<String> {
    let task = get_task_in_workspace(conn, workspace, &key.task).await?;
    let other = get_task_in_workspace(conn, workspace, &key.other).await?;
    let state = match key.kind {
        GraphKind::Epic => serde_json::to_string(&epic_parent(conn, workspace, &key.task).await?)?,
        GraphKind::Dependency => {
            let linked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM task_dependencies WHERE workspace_id = ? AND task_id = ? AND depends_on_task_id = ?)")
                .bind(&workspace.id).bind(&key.task).bind(&key.other).fetch_one(&mut *conn).await?;
            linked.to_string()
        }
        GraphKind::Related => {
            let (a, b) = crate::operations::canonical_related_pair(&key.task, &key.other)?;
            let linked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM task_related_links WHERE workspace_id = ? AND task_a_id = ? AND task_b_id = ? AND linked != 0)")
                .bind(&workspace.id).bind(a).bind(b).fetch_one(&mut *conn).await?;
            linked.to_string()
        }
    };
    Ok(serde_json::to_string(&(
        task.deleted,
        other.deleted,
        state,
    ))?)
}

async fn project_stamp(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    id: &ProjectId,
) -> Result<String> {
    let row: (String, String, String, bool) = sqlx::query_as(
        "SELECT key, name, prefix, deleted FROM projects WHERE workspace_id = ? AND id = ?",
    )
    .bind(&workspace.id)
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;
    let tasks: Vec<(TaskId, bool)> = sqlx::query_as(
        "SELECT id, deleted FROM tasks WHERE workspace_id = ? AND project_id = ? ORDER BY id",
    )
    .bind(&workspace.id)
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let series: Vec<(String,String,bool)> = sqlx::query_as(
        "SELECT id, state, deleted FROM recurrence_series WHERE workspace_id = ? AND project_id = ? ORDER BY id")
        .bind(&workspace.id).bind(id).fetch_all(&mut *conn).await?;
    let paths: Vec<String> = sqlx::query_scalar(
        "SELECT path FROM project_paths WHERE workspace_id = ? AND project_id = ? ORDER BY path",
    )
    .bind(&workspace.id)
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(serde_json::to_string(&(row, tasks, series, paths))?)
}

async fn epic_parent(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    task: &TaskId,
) -> Result<Option<TaskId>> {
    Ok(sqlx::query_scalar(
        "SELECT epic_task_id FROM task_epic_links WHERE workspace_id = ? AND child_task_id = ?",
    )
    .bind(&workspace.id)
    .bind(task)
    .fetch_optional(&mut *conn)
    .await?)
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) enum GraphInverse {
    Epic {
        task: TaskId,
        parent: Option<TaskId>,
    },
    Dependency {
        task: TaskId,
        blocker: TaskId,
        linked: bool,
    },
    Related {
        task: TaskId,
        other: TaskId,
        linked: bool,
    },
}
impl GraphInverse {
    pub(super) async fn undo(
        self,
        conn: &mut SqliteConnection,
        workspace: &Workspace,
    ) -> Result<()> {
        match self {
            Self::Epic { task, parent } => {
                if let Some(current) = epic_parent(conn, workspace, &task).await? {
                    crate::operations::remove_task_from_epic_in_transaction(
                        conn, workspace, &task, &current,
                    )
                    .await?;
                }
                if let Some(parent) = parent {
                    crate::operations::epics::require_consumer_epic(conn, workspace, &parent)
                        .await?;
                    crate::operations::add_task_to_epic_in_transaction(
                        conn, workspace, &task, &parent,
                    )
                    .await?;
                }
            }
            Self::Dependency {
                task,
                blocker,
                linked,
            } => {
                set_dependency(conn, workspace, &task, &blocker, linked).await?;
            }
            Self::Related {
                task,
                other,
                linked,
            } => {
                crate::operations::set_task_related_link_in_transaction(
                    conn, workspace, &task, &other, linked,
                )
                .await?;
            }
        }
        Ok(())
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) enum ProjectInverse {
    Create {
        id: ProjectId,
        historical_tasks: Vec<TaskId>,
    },
    Delete {
        id: ProjectId,
        key: String,
        name: String,
        prefix: String,
    },
}
impl ProjectInverse {
    pub(super) async fn undo(
        self,
        conn: &mut SqliteConnection,
        workspace: &Workspace,
        receipt: &ManagementReceipt,
    ) -> Result<()> {
        match self {
            Self::Create {
                id,
                historical_tasks,
            } => {
                let refs: Vec<(TaskId, bool)> = sqlx::query_as(
                    "SELECT id, deleted FROM tasks WHERE workspace_id = ? AND project_id = ?",
                )
                .bind(&workspace.id)
                .bind(&id)
                .fetch_all(&mut *conn)
                .await?;
                ensure!(
                    refs.iter()
                        .all(|(id, deleted)| historical_tasks.contains(id)
                            || (*deleted && receipt.created_tasks.contains(id))),
                    CoreError::generation_conflict("project gained independent tasks")
                );
                tombstone_project(conn, workspace, &id).await?;
            }
            Self::Delete {
                id,
                key,
                name,
                prefix,
            } => {
                crate::projects::ensure_project_prefix_available(
                    conn,
                    &workspace.id,
                    &prefix,
                    Some(&id),
                )
                .await?;
                let occupied: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE workspace_id = ? AND key = ? AND id != ?)")
                    .bind(&workspace.id).bind(&key).bind(&id).fetch_one(&mut *conn).await?;
                ensure!(
                    !occupied,
                    CoreError::generation_conflict("project key was reused")
                );
                let changed = sqlx::query("UPDATE projects SET key = ?, name = ?, prefix = ?, deleted = 0, updated_at = ? WHERE workspace_id = ? AND id = ? AND deleted = 1")
                    .bind(&key).bind(&name).bind(&prefix).bind(crate::ids::now()).bind(&workspace.id).bind(&id).execute(&mut *conn).await?.rows_affected();
                ensure!(
                    changed == 1,
                    CoreError::generation_conflict("project changed after deletion")
                );
                append_project_create(conn, workspace, &id, &key, &name, &prefix).await?;
            }
        }
        Ok(())
    }
}

async fn append_project_create(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    id: &ProjectId,
    key: &str,
    name: &str,
    prefix: &str,
) -> Result<()> {
    append_change(
        conn,
        ChangeEntity::Project,
        id.as_str(),
        None,
        op_type::CREATE_PROJECT,
        ChangePayload::workspace(workspace)
            .set("key", key)
            .set("name", name)
            .set("prefix", prefix)
            .set("created_at", crate::ids::now()),
    )
    .await?;
    Ok(())
}

async fn tombstone_project(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    id: &ProjectId,
) -> Result<()> {
    let at = crate::ids::now();
    let changed = sqlx::query("UPDATE projects SET deleted = 1, updated_at = ? WHERE workspace_id = ? AND id = ? AND deleted = 0")
        .bind(&at).bind(&workspace.id).bind(id).execute(&mut *conn).await?.rows_affected();
    ensure!(
        changed == 1,
        CoreError::generation_conflict("project is unavailable")
    );
    append_change(
        conn,
        ChangeEntity::Project,
        id.as_str(),
        None,
        op_type::PROJECT_DELETE,
        ChangePayload::workspace(workspace).set("deleted_at", at),
    )
    .await?;
    Ok(())
}

async fn set_dependency(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    task: &TaskId,
    blocker: &TaskId,
    linked: bool,
) -> Result<bool> {
    let outcome = if linked {
        crate::operations::dependencies::add_task_dependency_in_transaction(
            conn, workspace, task, blocker,
        )
        .await?
    } else {
        crate::operations::dependencies::remove_task_dependency_in_transaction(
            conn, workspace, task, blocker,
        )
        .await?
    };
    Ok(outcome.changed)
}

pub(super) async fn execute(
    conn: &mut SqliteConnection,
    workspace: &Workspace,
    op: ChangeSetOperation,
    locals: &mut BTreeMap<String, TaskId>,
    token: &mut ChangeSetUndoToken,
) -> Result<()> {
    let mut group = InverseGroup {
        task_id: None,
        queue_activity_before: None,
        commands: Vec::new(),
        graph: None,
        project: None,
    };
    match op {
        ChangeSetOperation::SetEpicParent { target, epic } => {
            let task = resolve_target(target, locals);
            let parent = epic.map(|epic| resolve_target(epic, locals));
            let before = epic_parent(conn, workspace, &task).await?;
            if before == parent {
                return Ok(());
            }
            if let Some(parent) = &parent {
                crate::operations::epics::require_consumer_epic(conn, workspace, parent).await?;
            }
            if let Some(previous) = &before {
                crate::operations::remove_task_from_epic_in_transaction(
                    conn, workspace, &task, previous,
                )
                .await?;
            }
            if let Some(parent) = &parent {
                crate::operations::add_task_to_epic_in_transaction(conn, workspace, &task, parent)
                    .await?;
            }
            let other = parent
                .as_ref()
                .or(before.as_ref())
                .expect("changed membership")
                .clone();
            token.management.graph(GraphKey {
                kind: GraphKind::Epic,
                task: task.clone(),
                other,
            });
            group.task_id = Some(task.clone());
            group.graph = Some(GraphInverse::Epic {
                task,
                parent: before,
            });
        }
        ChangeSetOperation::SetDependency {
            target,
            blocker,
            linked,
        } => {
            let task = resolve_target(target, locals);
            let blocker = resolve_target(blocker, locals);
            if !set_dependency(conn, workspace, &task, &blocker, linked).await? {
                return Ok(());
            }
            token.management.graph(GraphKey {
                kind: GraphKind::Dependency,
                task: task.clone(),
                other: blocker.clone(),
            });
            group.task_id = Some(task.clone());
            group.graph = Some(GraphInverse::Dependency {
                task,
                blocker,
                linked: !linked,
            });
        }
        ChangeSetOperation::SetRelated {
            target,
            other,
            linked,
        } => {
            let task = resolve_target(target, locals);
            let other = resolve_target(other, locals);
            if !crate::operations::set_task_related_link_in_transaction(
                conn, workspace, &task, &other, linked,
            )
            .await?
            .changed
            {
                return Ok(());
            }
            let (a, b) = crate::operations::canonical_related_pair(&task, &other)?;
            token.management.graph(GraphKey {
                kind: GraphKind::Related,
                task: a.clone(),
                other: b.clone(),
            });
            group.task_id = Some(task.clone());
            group.graph = Some(GraphInverse::Related {
                task,
                other,
                linked: !linked,
            });
        }
        ChangeSetOperation::CreateProject { project_id, name } => {
            let mut state = Management::load(conn, workspace).await?;
            state
                .validate(
                    conn,
                    workspace,
                    &ChangeSetOperation::CreateProject {
                        project_id: project_id.clone(),
                        name: name.clone(),
                    },
                    &mut HashMap::new(),
                )
                .await?;
            let historical_tasks = sqlx::query_scalar(
                "SELECT id FROM tasks WHERE workspace_id = ? AND project_id = ?",
            )
            .bind(&workspace.id)
            .bind(&project_id)
            .fetch_all(&mut *conn)
            .await?;
            let result = create_project_with_id_in_workspace(
                conn,
                &workspace.id,
                name.trim(),
                None,
                Some(project_id.clone()),
            )
            .await?;
            ensure!(
                result.project.id == project_id,
                CoreError::validation("project identity changed")
            );
            if !result.created {
                return Ok(());
            }
            token
                .management
                .projects
                .insert(project_id.clone(), String::new());
            group.project = Some(ProjectInverse::Create {
                id: project_id,
                historical_tasks,
            });
        }
        ChangeSetOperation::RenameProject { project_id, name } => {
            let mut state = Management::load(conn, workspace).await?;
            let before = state.project(&project_id)?.clone();
            state
                .validate(
                    conn,
                    workspace,
                    &ChangeSetOperation::RenameProject {
                        project_id: project_id.clone(),
                        name: name.clone(),
                    },
                    &mut HashMap::new(),
                )
                .await?;
            let project = state.project(&project_id)?;
            if before.key == project.key && before.name == project.name {
                return Ok(());
            }
            set_project_metadata(
                conn,
                workspace,
                &project_id,
                ProjectMetadata {
                    key: &project.key,
                    name: &project.name,
                    prefix: &project.prefix,
                },
                true,
            )
            .await?;
            group.commands.push(UndoCommand::SetProjectMetadata {
                project_id,
                before_key: before.key,
                before_name: before.name,
                before_prefix: before.prefix,
                after_key: project.key.clone(),
                after_name: project.name.clone(),
                after_prefix: project.prefix.clone(),
            });
        }
        ChangeSetOperation::DeleteProject { project_id } => {
            let mut state = Management::load(conn, workspace).await?;
            state
                .validate(
                    conn,
                    workspace,
                    &ChangeSetOperation::DeleteProject {
                        project_id: project_id.clone(),
                    },
                    &mut HashMap::new(),
                )
                .await?;
            let before = state.projects[&project_id].clone();
            tombstone_project(conn, workspace, &project_id).await?;
            token
                .management
                .projects
                .insert(project_id.clone(), String::new());
            group.project = Some(ProjectInverse::Delete {
                id: project_id,
                key: before.key,
                name: before.name,
                prefix: before.prefix,
            });
        }
        _ => unreachable!("management execution operation"),
    }
    token.groups.push(group);
    Ok(())
}
