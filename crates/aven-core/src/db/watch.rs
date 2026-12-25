//! Notices commits to a database file, from this process or another.
use std::ops::{Deref, DerefMut};

use anyhow::Result;
use sqlx::{ConnectOptions as _, SqliteConnection};
use tokio::sync::{OwnedMappedMutexGuard, OwnedMutexGuard};

use super::{Database, WriterConnection};

/// A writer for bookkeeping that nothing on screen follows. While the
/// database is watched this is the watching connection, and SQLite leaves a
/// connection's own commits out of its `data_version`, so these writes don't
/// ask for a refresh. Commits by any other connection still show.
pub(crate) enum BookkeepingConnection {
    Watching {
        connection: OwnedMappedMutexGuard<Option<SqliteConnection>, SqliteConnection>,
        _writer: OwnedMutexGuard<()>,
    },
    Unwatched(WriterConnection),
}

impl Deref for BookkeepingConnection {
    type Target = SqliteConnection;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Watching { connection, .. } => connection,
            Self::Unwatched(connection) => connection,
        }
    }
}

impl DerefMut for BookkeepingConnection {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Watching { connection, .. } => connection,
            Self::Unwatched(connection) => connection,
        }
    }
}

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

    pub(crate) async fn acquire_bookkeeper(&self) -> Result<BookkeepingConnection> {
        // The writer gate always comes first and is kept, so nothing waits
        // for it while holding the watch.
        let writer = self.writer.clone().lock_owned().await;
        let watch = self.watch.clone().lock_owned().await;
        if let Ok(connection) = OwnedMutexGuard::try_map(watch, Option::as_mut) {
            return Ok(BookkeepingConnection::Watching {
                connection,
                _writer: writer,
            });
        }
        let connection = self.writer_connection(writer).await?;
        Ok(BookkeepingConnection::Unwatched(connection))
    }
}
