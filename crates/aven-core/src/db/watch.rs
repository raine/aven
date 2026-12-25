//! Notices commits to a database file, from this process or another, and tells
//! a host's bookkeeping from everything else.
//!
//! SQLite only says that something was committed. What was committed is in the
//! write-ahead log: every changed page is a frame there, numbered from 1, and
//! `PRAGMA wal_checkpoint(NOOP)` returns the last committed one without taking
//! a lock or doing any work. A page moves to another table only through page 1,
//! which holds the free list and the page count. So as long as the frames
//! since a known one hold nothing but pages of the tables hosts keep their
//! books in, no other table changed, and those two are small enough to compare.
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};

use anyhow::Result;
use sqlx::{ConnectOptions as _, SqliteConnection};
use tokio::sync::{OwnedMappedMutexGuard, OwnedMutexGuard};

use super::{Database, WriterConnection, wal_path};
use crate::local_state::besides_bookkeeping;

/// The commits a load has seen, for [`Database::lacks_commits`].
#[derive(Debug)]
pub struct CoveredCommits {
    version: i64,
    /// `None` where bookkeeping cannot be told apart, so any commit counts.
    books: Option<Books>,
}

impl CoveredCommits {
    /// Covers the commits up to `version`, a [`Database::commit_version`].
    /// Any later one counts, bookkeeping too.
    pub fn at(version: i64) -> Self {
        Self {
            version,
            books: None,
        }
    }

    /// Makes any later commit count, bookkeeping too.
    pub fn count_bookkeeping(&mut self) {
        self.books = None;
    }

    #[cfg(test)]
    pub(super) fn tells_bookkeeping_apart(&self) -> bool {
        self.books.is_some()
    }
}

/// The tables hosts keep their books in, as of one frame of the log.
#[derive(Debug)]
struct Books {
    wal: PathBuf,
    frame: u32,
    /// Set anew each time the log starts over from its first frame.
    salts: [u8; 8],
    pages: HashSet<u32>,
    /// What the tables hold besides bookkeeping.
    rest: Vec<(String, String)>,
}

impl Books {
    /// `None` when the log is empty or moved on meanwhile.
    async fn open(connection: &mut SqliteConnection, wal: PathBuf) -> Result<Option<Self>> {
        let frame = last_frame(connection).await?;
        if frame == 0 {
            return Ok(None);
        }
        let (_, salts) = Wal::open(&wal)?.frame(frame)?;
        // A log that starts over says so before it gets new frames, so this
        // frame was committed when it was read and is not a later one in its
        // place.
        if last_frame(connection).await? != frame {
            return Ok(None);
        }
        let pages: Vec<u32> = sqlx::query_scalar(
            "SELECT pageno FROM dbstat WHERE name = 'meta'
             UNION ALL
             SELECT pageno FROM dbstat WHERE name = 'local_host_status'",
        )
        .fetch_all(&mut *connection)
        .await?;
        let rest = besides_bookkeeping(connection).await?;
        // Nothing followed while the tables were read.
        Ok((last_frame(connection).await? == frame).then_some(Self {
            wal,
            frame,
            salts,
            pages: pages.into_iter().collect(),
            rest,
        }))
    }

    /// Moves on to the last commit if there was only bookkeeping since, else
    /// returns `None`.
    async fn follow(mut self, connection: &mut SqliteConnection) -> Result<Option<Self>> {
        let last = last_frame(connection).await?;
        if last < self.frame {
            return Ok(None);
        }
        let mut wal = Wal::open(&self.wal)?;
        for frame in self.frame..=last {
            let (page, salts) = wal.frame(frame)?;
            let known = frame == self.frame || self.pages.contains(&page);
            if salts != self.salts || !known {
                return Ok(None);
            }
        }
        self.frame = last;
        Ok((besides_bookkeeping(connection).await? == self.rest).then_some(self))
    }
}

/// The number of the last committed frame in the write-ahead log, 0 when the
/// log is empty.
async fn last_frame(connection: &mut SqliteConnection) -> Result<u32> {
    let (_, frames, _): (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(NOOP)")
        .fetch_one(connection)
        .await?;
    Ok(u32::try_from(frames)?)
}

/// Reads frame headers from a write-ahead log. SQLite takes its locks on the
/// database and the shared memory file, never on this one, so closing it here
/// releases none of them.
struct Wal {
    file: File,
    page_size: u64,
}

impl Wal {
    const HEADER: u64 = 32;
    const FRAME_HEADER: u64 = 24;

    fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let mut header = [0; 12];
        file.read_exact(&mut header)?;
        let [.., a, b, c, d] = header;
        let page_size = u64::from(u32::from_be_bytes([a, b, c, d]));
        Ok(Self { file, page_size })
    }

    /// The page that frame `number` holds, and the frame's salts.
    fn frame(&mut self, number: u32) -> Result<(u32, [u8; 8])> {
        let before = u64::from(number - 1) * (Self::FRAME_HEADER + self.page_size);
        self.file.seek(SeekFrom::Start(Self::HEADER + before))?;
        let mut page = [0; 4];
        let mut size_after_commit = [0; 4];
        let mut salts = [0; 8];
        self.file.read_exact(&mut page)?;
        self.file.read_exact(&mut size_after_commit)?;
        self.file.read_exact(&mut salts)?;
        Ok((u32::from_be_bytes(page), salts))
    }
}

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
        Ok(Some(data_version(connection).await?))
    }

    /// The commits a load that starts now will see. Pass them to
    /// [`Database::confirm_covered`] once it is done. `None` under the same
    /// conditions as [`Database::commit_version`].
    pub async fn covered_commits(&self) -> Result<Option<CoveredCommits>> {
        let Ok(mut watch) = self.watch.try_lock() else {
            return Ok(None);
        };
        let (Some(connection), Some(path)) = (watch.as_mut(), &self.file_identity) else {
            return Ok(None);
        };
        // The version comes first, so a commit after it is looked at again.
        let version = data_version(connection).await?;
        let books = Books::open(connection, wal_path(path)).await;
        let books = books.unwrap_or_else(|error| {
            tracing::debug!(%error, "could not read the write-ahead log");
            None
        });
        Ok(Some(CoveredCommits { version, books }))
    }

    /// Checks that nothing was committed since `covered` was taken. A load
    /// may have seen some of what was, and then its result can't be compared
    /// with what is stored later: the next commit counts whatever it holds.
    pub async fn confirm_covered(&self, covered: &mut CoveredCommits) {
        let Some(books) = &covered.books else {
            return;
        };
        let last = match self.watch.try_lock().as_deref_mut() {
            Ok(Some(connection)) => last_frame(connection).await.ok(),
            _ => None,
        };
        if last != Some(books.frame) {
            covered.books = None;
        }
    }

    /// Whether another connection committed something `covered` lacks, other
    /// than a host's bookkeeping. Counts any commit it can't tell apart from
    /// one that matters. `covered` then includes the commit, so each is
    /// reported once.
    pub async fn lacks_commits(&self, covered: &mut Option<CoveredCommits>) -> Result<bool> {
        let Ok(mut watch) = self.watch.try_lock() else {
            return Ok(false);
        };
        let Some(connection) = watch.as_mut() else {
            return Ok(false);
        };
        let version = data_version(connection).await?;
        if covered.as_ref().is_some_and(|seen| seen.version == version) {
            return Ok(false);
        }
        let books = match covered.take().and_then(|seen| seen.books) {
            Some(books) => books.follow(connection).await.unwrap_or_else(|error| {
                tracing::debug!(%error, "could not follow the write-ahead log");
                None
            }),
            None => None,
        };
        let lacks = books.is_none();
        *covered = Some(CoveredCommits { version, books });
        Ok(lacks)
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

async fn data_version(connection: &mut SqliteConnection) -> Result<i64> {
    Ok(sqlx::query_scalar("PRAGMA data_version")
        .fetch_one(connection)
        .await?)
}
