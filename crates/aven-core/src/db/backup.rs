use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection as _, SqliteConnection, SqlitePool};

use super::MIGRATOR;
use crate::private_fs;

const MIGRATION_BACKUP_KEEP: usize = 20;

pub(super) async fn backup_before_pending_migrations(
    path: &Path,
    existed_before_open: bool,
    pool: &SqlitePool,
) -> Result<()> {
    if !migration_backups_enabled() || !existed_before_open {
        return Ok(());
    }
    backup_pending_migrations(path, pool).await
}

/// Copies the database aside when migrations are about to change it. The
/// copy is local-only like any backup, so a database that takes part in
/// encrypted sync can still be copied before it migrates.
async fn backup_pending_migrations(path: &Path, pool: &SqlitePool) -> Result<()> {
    if !has_pending_migrations(pool).await? {
        return Ok(());
    }
    let backup_path = migration_backup_path(path)?;
    let mut conn = pool.acquire().await?;
    backup_database_with_connection(&mut conn, &backup_path).await?;
    prune_migration_backups(path)?;
    Ok(())
}

fn migration_backups_enabled() -> bool {
    std::env::var_os("AVEN_DEV_MIGRATION_BACKUPS").is_some()
}

async fn has_pending_migrations(pool: &SqlitePool) -> Result<bool> {
    let applied_versions =
        match sqlx::query_scalar::<_, i64>("SELECT version FROM _sqlx_migrations")
            .fetch_all(pool)
            .await
        {
            Ok(versions) => versions,
            Err(error) => {
                let Some(db_error) = error.as_database_error() else {
                    return Err(error.into());
                };
                if db_error.code().as_deref() == Some("1") {
                    return Ok(MIGRATOR.iter().next().is_some());
                }
                return Err(error.into());
            }
        };
    Ok(MIGRATOR
        .iter()
        .any(|migration| !applied_versions.contains(&migration.version)))
}

fn migration_backup_path(path: &Path) -> Result<PathBuf> {
    default_sqlite_backup_path(path, "before-migrate")
}

pub fn default_backup_path(path: &Path, reason: &str) -> Result<PathBuf> {
    backup_path_with_extension(path, reason, "aven-backup.tar.zst")
}

pub fn default_sqlite_backup_path(path: &Path, reason: &str) -> Result<PathBuf> {
    backup_path_with_extension(path, reason, "sqlite")
}

fn backup_path_with_extension(path: &Path, reason: &str, extension: &str) -> Result<PathBuf> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let backup_dir = parent.join("backups");
    private_fs::create_dir_all(&backup_dir)
        .with_context(|| format!("could not create {}", backup_dir.display()))?;
    let stem = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("db.sqlite");
    Ok(backup_dir.join(format!(
        "{stem}.{reason}-{}.{}",
        backup_timestamp()?,
        extension
    )))
}

pub async fn backup_database(source: &Path, backup: &Path) -> Result<()> {
    if !source.is_file() {
        bail!("could not open source {}", source.display());
    }
    let _installation = super::installation::InstallationGuard::acquire_for_backup(source)?;
    backup_database_unlocked(source, backup).await
}

async fn backup_database_unlocked(source: &Path, backup: &Path) -> Result<()> {
    if !source.is_file() {
        bail!("could not open source {}", source.display());
    }
    if let Some(parent) = backup.parent().filter(|p| !p.as_os_str().is_empty()) {
        private_fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }
    let mut conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(source)
            .read_only(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5)),
    )
    .await
    .with_context(|| format!("could not open source {}", source.display()))?;
    backup_database_with_connection(&mut conn, backup).await
}

pub fn wal_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}-wal", path.display()))
}

pub fn shm_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}-shm", path.display()))
}

pub async fn restore_database_file(target: &Path, source: &Path) -> Result<PathBuf> {
    let _installation = super::installation::InstallationGuard::acquire(target)?;
    _installation.ensure_restore_target_unbound()?;
    validate_sqlite_source(source).await?;
    ensure_file_has_no_active_local_shared_capture(target, "target").await?;
    let safety = create_restore_safety_backup(target).await?;
    let mut staging = private_fs::sibling_tempfile(target)
        .with_context(|| format!("could not stage {}", target.display()))?;
    std::io::copy(&mut fs::File::open(source)?, staging.as_file_mut())
        .with_context(|| format!("could not copy {}", source.display()))?;
    crate::durable::sync(staging.as_file())?;
    detach_backup_snapshot(staging.path()).await?;
    for sidecar in [wal_path(target), shm_path(target)] {
        if sidecar.exists() {
            fs::remove_file(&sidecar)
                .with_context(|| format!("could not remove {}", sidecar.display()))?;
        }
    }
    staging
        .persist(target)
        .with_context(|| format!("could not replace {}", target.display()))?;
    Ok(safety)
}

pub(crate) async fn create_restore_safety_backup(target: &Path) -> Result<PathBuf> {
    let safety = default_sqlite_backup_path(target, "before-restore")?;
    if target.exists() {
        backup_database_unlocked(target, &safety).await?;
    } else {
        private_fs::create_new_file(&safety)
            .with_context(|| format!("could not create {}", safety.display()))?;
        SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&safety)
                .create_if_missing(true),
        )
        .await
        .with_context(|| format!("could not create {}", safety.display()))?
        .close()
        .await?;
    }
    Ok(safety)
}

async fn validate_sqlite_source(source: &Path) -> Result<()> {
    let mut conn = sqlx::SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(source)
            .read_only(true)
            .foreign_keys(true),
    )
    .await
    .with_context(|| format!("could not open source {}", source.display()))?;
    let quick_check: String = sqlx::query_scalar("PRAGMA quick_check")
        .fetch_one(&mut conn)
        .await?;
    if quick_check != "ok" {
        bail!("error backup-source-corrupt quick_check={quick_check}");
    }
    Ok(())
}

fn backup_timestamp() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before unix epoch")?
        .as_secs())
}

pub(crate) async fn backup_database_with_connection(
    conn: &mut SqliteConnection,
    backup: &Path,
) -> Result<()> {
    wait_at_backup_precheck_boundary(backup).await;
    let parent = backup
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    private_fs::create_dir_all(parent)
        .with_context(|| format!("could not create {}", parent.display()))?;
    let staging_dir = private_fs::tempdir_in(parent, ".aven-sqlite-backup-")
        .with_context(|| format!("could not create backup staging in {}", parent.display()))?;
    let staging = staging_dir.path().join("database.sqlite");
    // VACUUM INTO accepts an empty target, so the snapshot inherits this mode.
    private_fs::create_new_file(&staging)
        .with_context(|| format!("could not create {}", staging.display()))?;
    sqlx::query("VACUUM INTO ?")
        .bind(staging.display().to_string())
        .execute(&mut *conn)
        .await
        .with_context(|| format!("could not back up database to {}", backup.display()))?;
    detach_backup_snapshot(&staging).await?;
    fs::rename(&staging, backup)
        .with_context(|| format!("could not replace {}", backup.display()))?;
    Ok(())
}

pub(crate) async fn detach_backup_snapshot(path: &Path) -> Result<()> {
    let mut conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .foreign_keys(false)
            .busy_timeout(Duration::from_secs(5)),
    )
    .await
    .with_context(|| format!("could not prepare local-only backup {}", path.display()))?;
    sqlx::query("PRAGMA secure_delete=ON")
        .execute(&mut conn)
        .await?;
    let mut tx = conn.begin().await?;
    clear_sync_state(&mut tx).await?;
    tx.commit().await?;
    let foreign_key_errors: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
            .fetch_one(&mut conn)
            .await?;
    if foreign_key_errors != 0 {
        bail!("error backup-detach-foreign-key-check");
    }
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&mut conn)
        .await?;
    sqlx::query("PRAGMA journal_mode=DELETE")
        .execute(&mut conn)
        .await?;
    sqlx::query("VACUUM").execute(&mut conn).await?;
    conn.close().await?;
    Ok(())
}

/// Removes every local trace of sync: setup and enrollment state, membership,
/// the cursor, the outbox and sync metadata. Tasks, images and their history
/// stay, and the database reads as one that never synced.
pub(crate) async fn clear_sync_state(conn: &mut SqliteConnection) -> Result<()> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master
         WHERE type = 'table' AND (
             name GLOB 'local_shared_capture_*'
             OR name GLOB 'local_seed_*'
             OR name GLOB 'local_peer_*'
             OR name GLOB 'local_membership_*'
             OR name GLOB 'local_e2ee_*'
         )",
    )
    .fetch_all(&mut *conn)
    .await?;
    if tables
        .iter()
        .any(|table| table == "local_shared_capture_journal")
    {
        sqlx::query("UPDATE local_shared_capture_journal SET publication_owned = 0")
            .execute(&mut *conn)
            .await?;
    }
    if tables
        .iter()
        .any(|table| table == "local_seed_publication_intent")
    {
        sqlx::query("DELETE FROM local_seed_publication_intent")
            .execute(&mut *conn)
            .await?;
    }
    for table in tables {
        let quoted = table.replace('"', "\"\"");
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM \"{quoted}\"")))
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query("DELETE FROM meta WHERE key LIKE 'sync_%' OR key LIKE 'e2ee_%'")
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "INSERT INTO meta(key, value) VALUES ('sync_cursor', '0'), ('sync_generation', '0')",
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

impl super::Database {
    /// Clears sync state from this open database; see [`clear_sync_state`].
    pub(crate) async fn clear_sync_state(&self) -> Result<()> {
        let mut conn = self.acquire_writer().await?;
        sqlx::query("PRAGMA secure_delete=ON")
            .execute(&mut *conn)
            .await?;
        let mut tx = super::begin_immediate(&mut conn).await?;
        // Sync tables reference each other; check once all rows are gone.
        sqlx::query("PRAGMA defer_foreign_keys=ON")
            .execute(&mut *tx)
            .await?;
        clear_sync_state(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

async fn ensure_connection_has_no_active_local_shared_capture(
    conn: &mut SqliteConnection,
    role: &str,
) -> Result<()> {
    let table_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM sqlite_master
             WHERE type = 'table' AND name = 'local_shared_capture_journal'
         )",
    )
    .fetch_one(&mut *conn)
    .await?;
    if !table_exists {
        return Ok(());
    }
    let source_table: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'local_seed_source')",
    )
    .fetch_one(&mut *conn)
    .await?;
    if source_table {
        crate::sync::shared_state::adoption::ensure_unbound(conn).await?;
    }
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM local_shared_capture_journal WHERE singleton = 1)",
    )
    .fetch_one(&mut *conn)
    .await?;
    if active {
        bail!(
            "error local-shared-capture-active role={} hint=cancel-never-dispatched-capture-first",
            role.replace(' ', "-")
        );
    }
    Ok(())
}

pub(crate) async fn ensure_file_has_no_active_local_shared_capture(
    path: &Path,
    role: &str,
) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5)),
    )
    .await
    .with_context(|| format!("could not open {} {}", role, path.display()))?;
    ensure_connection_has_no_active_local_shared_capture(&mut conn, role).await
}

#[cfg(test)]
type BackupPrecheckBarrier = (
    PathBuf,
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[cfg(test)]
static BACKUP_PRECHECK_BARRIER: std::sync::Mutex<Option<BackupPrecheckBarrier>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
async fn wait_at_backup_precheck_boundary(backup: &Path) {
    let barrier = {
        let mut guard = BACKUP_PRECHECK_BARRIER
            .lock()
            .expect("backup test barrier poisoned");
        if guard
            .as_ref()
            .is_some_and(|(expected, _, _)| expected == backup)
        {
            guard.take()
        } else {
            None
        }
    };
    if let Some((_, reached, resume)) = barrier {
        let _ = reached.send(());
        let _ = resume.await;
    }
}

#[cfg(not(test))]
async fn wait_at_backup_precheck_boundary(_backup: &Path) {}

fn prune_migration_backups(path: &Path) -> Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let backup_dir = parent.join("backups");
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(());
    };
    let prefix = format!("{file_name}.before-migrate-");
    let mut backups = fs::read_dir(&backup_dir)
        .with_context(|| format!("could not read {}", backup_dir.display()))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".sqlite"))
        })
        .collect::<Vec<_>>();
    backups.sort_by_key(|entry| entry.file_name());
    let remove_count = backups.len().saturating_sub(MIGRATION_BACKUP_KEEP);
    for entry in backups.into_iter().take(remove_count) {
        let path = entry.path();
        fs::remove_file(&path).with_context(|| format!("could not remove {}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Database, begin_immediate, get_meta, set_meta};
    use super::*;

    #[tokio::test]
    async fn in_process_backup_captures_wal_and_replaces_destination() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.sqlite");
        let backup = temp.path().join("backup.sqlite");
        let database = Database::open(&source).await.unwrap();
        let mut writer = database.acquire_writer().await.unwrap();
        let mut tx = begin_immediate(&mut writer).await.unwrap();
        set_meta(&mut tx, "backup-test", "first").await.unwrap();
        tx.commit().await.unwrap();
        drop(writer);
        assert!(wal_path(&source).exists());

        fs::write(&backup, b"existing destination").unwrap();
        backup_database(&source, &backup).await.unwrap();
        let mut backup_conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&backup)
                .read_only(true),
        )
        .await
        .unwrap();
        assert_eq!(
            get_meta(&mut backup_conn, "backup-test")
                .await
                .unwrap()
                .as_deref(),
            Some("first")
        );
        drop(backup_conn);

        let mut writer = database.acquire_writer().await.unwrap();
        set_meta(&mut writer, "backup-test", "second")
            .await
            .unwrap();
        drop(writer);
        backup_database(&source, &backup).await.unwrap();
        let mut backup_conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&backup)
                .read_only(true),
        )
        .await
        .unwrap();
        assert_eq!(
            get_meta(&mut backup_conn, "backup-test")
                .await
                .unwrap()
                .as_deref(),
            Some("second")
        );
    }

    #[tokio::test]
    async fn synced_database_backs_up_before_pending_migrations() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("synced.sqlite");
        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
        let versions = MIGRATOR.iter().map(|m| m.version).collect::<Vec<_>>();
        MIGRATOR
            .run_to(versions[versions.len() - 2], &pool)
            .await
            .unwrap();
        sqlx::raw_sql(
            "INSERT INTO meta(key, value) VALUES ('backup-test', 'kept');
             INSERT INTO local_seed_source(singleton, authority, client_id)
                 VALUES (1, x'01', 'C1');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        assert!(
            crate::sync::shared_state::adoption::ensure_unbound(&mut conn)
                .await
                .is_err()
        );
        drop(conn);

        backup_pending_migrations(&path, &pool).await.unwrap();
        MIGRATOR.run(&pool).await.unwrap();
        pool.close().await;

        let backup_dir = temp.path().join("backups");
        let backups = fs::read_dir(&backup_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("synced.sqlite.before-migrate-"))
            .collect::<Vec<_>>();
        assert_eq!(backups.len(), 1, "{backups:?}");
        let mut backup = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(backup_dir.join(&backups[0]))
                .read_only(true),
        )
        .await
        .unwrap();
        assert_eq!(
            get_meta(&mut backup, "backup-test")
                .await
                .unwrap()
                .as_deref(),
            Some("kept")
        );
        let sources: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM local_seed_source")
            .fetch_one(&mut backup)
            .await
            .unwrap();
        assert_eq!(sources, 0);
        let pending: bool =
            sqlx::query_scalar("SELECT ? NOT IN (SELECT version FROM _sqlx_migrations)")
                .bind(versions[versions.len() - 1])
                .fetch_one(&mut backup)
                .await
                .unwrap();
        assert!(pending);

        let database = Database::open(&path).await.unwrap();
        let mut conn = database.acquire_reader().await.unwrap();
        let sources: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM local_seed_source")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(sources, 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn new_database_backup_and_restore_are_owner_only_under_permissive_umask() {
        use crate::private_fs::test_umask::{Umask, mode};

        let _umask = Umask::set(0o022);
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.sqlite");
        let database = Database::open(&source).await.unwrap();
        let mut writer = database.acquire_writer().await.unwrap();
        set_meta(&mut writer, "mode-test", "value").await.unwrap();
        drop(writer);
        let _guard =
            super::super::installation::InstallationGuard::acquire_for_backup(&source).unwrap();
        for path in [
            source.clone(),
            wal_path(&source),
            shm_path(&source),
            temp.path().join("source.sqlite.aven-installation.lock"),
        ] {
            assert_eq!(mode(&path), 0o600, "{}", path.display());
        }
        drop(_guard);
        let backup = temp.path().join("new-dir").join("backup.sqlite");
        backup_database(&source, &backup).await.unwrap();
        assert_eq!(mode(&backup), 0o600);
        assert_eq!(mode(backup.parent().unwrap()), 0o700);

        let target = temp.path().join("target.sqlite");
        let safety = restore_database_file(&target, &backup).await.unwrap();
        assert_eq!(mode(&target), 0o600);
        assert_eq!(mode(&safety), 0o600);
        assert_eq!(mode(safety.parent().unwrap()), 0o700);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn existing_database_keeps_its_mode_and_sidecars_follow_it() {
        use std::os::unix::fs::PermissionsExt;

        use crate::private_fs::test_umask::{Umask, mode};

        let _umask = Umask::set(0o022);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("shared.sqlite");
        Database::open(&path).await.unwrap().pool.close().await;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        let database = Database::open(&path).await.unwrap();
        let mut writer = database.acquire_writer().await.unwrap();
        set_meta(&mut writer, "mode-test", "value").await.unwrap();
        drop(writer);
        assert_eq!(mode(&path), 0o640);
        assert_eq!(mode(&wal_path(&path)), 0o640);
        assert_eq!(mode(&shm_path(&path)), 0o640);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn restore_ignores_planted_staging_symlink() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.sqlite");
        Database::open(&source).await.unwrap().pool.close().await;
        let victim = temp.path().join("victim");
        fs::write(&victim, b"sentinel").unwrap();
        let target = temp.path().join("target.sqlite");
        let dangling = temp.path().join("dangling");
        symlink(&dangling, target.with_extension("restore-staging")).unwrap();
        symlink(&victim, target.with_extension("tmp")).unwrap();

        restore_database_file(&target, &source).await.unwrap();

        assert_eq!(fs::read(&victim).unwrap(), b"sentinel");
        assert!(!dangling.exists());
        let metadata = fs::symlink_metadata(&target).unwrap();
        assert!(metadata.is_file() && !metadata.file_type().is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn lock_file_refuses_symlink_and_special_files() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let victim = temp.path().join("victim");
        fs::write(&victim, b"sentinel").unwrap();
        let link = temp.path().join("link.lock");
        symlink(&victim, &link).unwrap();
        assert!(crate::private_fs::open_lock_file(&link).is_err());
        assert!(crate::private_fs::open_lock_file(temp.path()).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"sentinel");
    }

    #[tokio::test]
    async fn in_process_backup_rejects_missing_source() {
        let temp = tempfile::tempdir().unwrap();
        let backup = temp.path().join("backup.sqlite");
        let error = backup_database(&temp.path().join("missing.sqlite"), &backup)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("could not open source"));
        assert!(!backup.exists());
    }

    #[tokio::test]
    async fn restore_replaces_sidecars_and_preserves_safety_copy() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target.sqlite");
        let source = temp.path().join("source.sqlite");
        let target_database = Database::open(&target).await.unwrap();
        let source_database = Database::open(&source).await.unwrap();
        let mut target_writer = target_database.acquire_writer().await.unwrap();
        set_meta(&mut target_writer, "restore-test", "target")
            .await
            .unwrap();
        drop(target_writer);
        let mut source_writer = source_database.acquire_writer().await.unwrap();
        set_meta(&mut source_writer, "restore-test", "source")
            .await
            .unwrap();
        drop(source_writer);
        target_database.pool.close().await;
        source_database.pool.close().await;
        fs::write(wal_path(&target), b"stale wal").unwrap();
        fs::write(shm_path(&target), b"stale shm").unwrap();

        let safety = restore_database_file(&target, &source).await.unwrap();
        assert!(!wal_path(&target).exists());
        assert!(!shm_path(&target).exists());

        let mut restored = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&target)
                .read_only(true),
        )
        .await
        .unwrap();
        assert_eq!(
            get_meta(&mut restored, "restore-test")
                .await
                .unwrap()
                .as_deref(),
            Some("source")
        );
        let mut preserved = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&safety)
                .read_only(true),
        )
        .await
        .unwrap();
        assert_eq!(
            get_meta(&mut preserved, "restore-test")
                .await
                .unwrap()
                .as_deref(),
            Some("target")
        );
    }

    #[tokio::test]
    async fn restore_detaches_a_bound_source_database() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.sqlite");
        let target = temp.path().join("target.sqlite");
        let database = Database::open(&source).await.unwrap();
        let mut conn = database.acquire_writer().await.unwrap();
        set_meta(&mut conn, "restore-test", "preserved")
            .await
            .unwrap();
        set_meta(&mut conn, "e2ee_association", "old-sync")
            .await
            .unwrap();
        sqlx::query("INSERT INTO local_peer_enrollment VALUES (1, zeroblob(32), 'client', 'peer')")
            .execute(&mut *conn)
            .await
            .unwrap();
        drop(conn);
        database.pool.close().await;

        restore_database_file(&target, &source).await.unwrap();

        let restored = Database::open(&target).await.unwrap();
        assert_eq!(
            restored.meta("restore-test").await.unwrap().as_deref(),
            Some("preserved")
        );
        assert!(restored.enrollment_pin().await.unwrap().is_none());
        assert!(restored.meta("e2ee_association").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn completed_snapshot_detaches_capture_committed_after_backup_precheck() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.sqlite");
        let backup = temp.path().join("backup.sqlite");
        let database = Database::open(&source).await.unwrap();
        fs::write(&backup, b"existing destination").unwrap();
        let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
        *BACKUP_PRECHECK_BARRIER
            .lock()
            .expect("backup test barrier poisoned") = Some((backup.clone(), reached_tx, resume_rx));

        let source_for_backup = source.clone();
        let backup_for_worker = backup.clone();
        let worker =
            tokio::spawn(
                async move { backup_database(&source_for_backup, &backup_for_worker).await },
            );
        reached_rx.await.unwrap();
        database
            .capture_local_shared_state_never_dispatched()
            .await
            .unwrap();
        resume_tx.send(()).unwrap();

        worker.await.unwrap().unwrap();
        let mut snapshot = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&backup)
                .read_only(true),
        )
        .await
        .unwrap();
        let capture: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM local_shared_capture_journal")
            .fetch_one(&mut snapshot)
            .await
            .unwrap();
        assert_eq!(capture, 0);
        assert!(
            fs::read_dir(temp.path())
                .unwrap()
                .filter_map(|entry| entry.ok())
                .all(|entry| !entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".aven-sqlite-backup-"))
        );
    }

    #[tokio::test]
    async fn backup_of_bound_installation_is_local_only() {
        const SECRET_MARKER: &[u8] = b"aven-test-secret-source-authority-7f9d3a21";

        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.sqlite");
        let backup = temp.path().join("backup.sqlite");
        let restored_path = temp.path().join("restored.sqlite");
        let database = Database::open(&source).await.unwrap();
        let mut conn = database.acquire_writer().await.unwrap();
        sqlx::query("INSERT INTO local_seed_source VALUES (1, ?, 'client')")
            .bind(SECRET_MARKER)
            .execute(&mut *conn)
            .await
            .unwrap();
        set_meta(&mut conn, "e2ee_association", "old-sync")
            .await
            .unwrap();
        drop(conn);
        let installation = super::super::installation::InstallationGuard::acquire(&source).unwrap();
        installation.fence().unwrap();
        drop(installation);

        backup_database(&source, &backup).await.unwrap();

        let mut snapshot = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&backup)
                .read_only(true),
        )
        .await
        .unwrap();
        let bound: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM local_seed_source")
            .fetch_one(&mut snapshot)
            .await
            .unwrap();
        assert_eq!(bound, 0);
        assert_eq!(
            get_meta(&mut snapshot, "e2ee_association").await.unwrap(),
            None
        );
        assert_eq!(
            get_meta(&mut snapshot, "sync_generation")
                .await
                .unwrap()
                .as_deref(),
            Some("0")
        );
        assert!(!PathBuf::from(format!("{}.aven-e2ee-bound", backup.display())).exists());
        drop(snapshot);
        assert!(
            !fs::read(&backup)
                .unwrap()
                .windows(SECRET_MARKER.len())
                .any(|window| window == SECRET_MARKER)
        );

        database.pool.close().await;
        restore_database_file(&restored_path, &source)
            .await
            .unwrap();
        assert!(
            !fs::read(&restored_path)
                .unwrap()
                .windows(SECRET_MARKER.len())
                .any(|window| window == SECRET_MARKER)
        );
    }
}
