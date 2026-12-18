use super::*;

/// Persisted project identity and metadata for a reviewed change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectChangeContext {
    pub id: ProjectId,
    pub key: String,
    pub name: String,
    pub prefix: String,
    pub deleted: bool,
}

impl Store {
    /// Includes tombstones so an explicit creation can disclose project revival.
    /// Accepts a stable ID, key or name, always scoped to the supplied workspace.
    pub async fn project_change_context(
        &self,
        workspace_id: &WorkspaceId,
        value: &str,
    ) -> Result<Option<ProjectChangeContext>, Error> {
        self.workspace(workspace_id).await?;
        let mut conn = self
            .database
            .acquire_reader()
            .await
            .map_err(Error::from_internal)?;
        let row: Option<(ProjectId, String, String, String, bool)> = sqlx::query_as(
            "SELECT id, key, name, prefix, deleted FROM projects
             WHERE workspace_id = ? AND (id = ? OR key = ? OR lower(name) = lower(?))
             ORDER BY id = ? DESC LIMIT 1",
        )
        .bind(workspace_id)
        .bind(value)
        .bind(crate::projects::normalize_key(value))
        .bind(value)
        .bind(value)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|e| Error::from_internal(e.into()))?;
        Ok(
            row.map(|(id, key, name, prefix, deleted)| ProjectChangeContext {
                id,
                key,
                name,
                prefix,
                deleted,
            }),
        )
    }
}
