//! Notices commits to a database file, from this process or another.
use anyhow::Result;
use sqlx::ConnectOptions as _;

use super::Database;

impl Database {
    /// Opens the connection [`Database::commit_version`] reads. An in-memory
    /// database has no other connections to notice and stays unwatched.
    pub async fn watch_commits(&self) -> Result<()> {
        if self.file_identity.is_none() {
            return Ok(());
        }
        let mut watch = self.watch.lock().await;
        if watch.is_none() {
            *watch = Some(self.pool.connect_options().connect().await?);
        }
        Ok(())
    }

    /// `PRAGMA data_version` on the watching connection, which differs from
    /// an earlier value once any other connection has committed since. `None`
    /// while the database is unwatched or the connection is in use, so this
    /// never waits.
    pub async fn commit_version(&self) -> Result<Option<i64>> {
        let Ok(mut watch) = self.watch.try_lock() else {
            return Ok(None);
        };
        let Some(connection) = watch.as_mut() else {
            return Ok(None);
        };
        let version = sqlx::query_scalar("PRAGMA data_version")
            .fetch_one(connection)
            .await?;
        Ok(Some(version))
    }
}
