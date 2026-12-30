//! Consistent copies of a database that may be in use, and checks of any copy.

use std::{
    fs::{self, File},
    io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::Duration,
};

use sqlx::{ConnectOptions, Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};

use super::{MIGRATIONS, database_path, private_file};

const PREFIX: &str = "pinhole-";
const LAST_BACKUP: &str = "last-backup";

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("cannot read or write {path}")]
    File { path: PathBuf, source: io::Error },
    #[error("database error")]
    Database(#[from] sqlx::Error),
    #[error("the new copy is damaged: {}", .0.join("; "))]
    Damaged(Vec<String>),
}

fn at(path: &Path) -> impl FnOnce(io::Error) -> BackupError + use<> {
    let path = path.to_owned();
    move |source| BackupError::File { path, source }
}

/// Current UTC time for file names. It sorts by age.
pub fn stamp() -> String {
    chrono::Utc::now().format("%Y%m%dT%H%M%S%3fZ").to_string()
}

async fn open(path: &Path) -> sqlx::Result<SqliteConnection> {
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .busy_timeout(Duration::from_secs(30))
        .connect()
        .await
}

/// Backs up the database in `dir` while the service may be running.
///
/// With `keep`, it then deletes the oldest backups made by this command, down to that number.
pub async fn run(dir: &Path, target: &Path, keep: Option<usize>) -> Result<PathBuf, BackupError> {
    let copy = create(
        &database_path(dir),
        target,
        &format!("{PREFIX}{}.db", stamp()),
    )
    .await?;
    let marker = dir.join(LAST_BACKUP);
    fs::write(&marker, chrono::Utc::now().timestamp_millis().to_string()).map_err(at(&marker))?;
    if let Some(keep) = keep {
        remove_old(target, keep.max(1))?;
    }
    Ok(copy)
}

/// When [`run`] last succeeded, in Unix milliseconds.
pub fn last_backup(dir: &Path) -> Option<i64> {
    fs::read_to_string(dir.join(LAST_BACKUP))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Writes a verified copy. The final name appears only once the copy is complete.
pub(super) async fn create(
    source: &Path,
    target: &Path,
    name: &str,
) -> Result<PathBuf, BackupError> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(target)
        .map_err(at(target))?;
    let partial = target.join(format!("{name}.partial"));
    let path = target.join(name);
    let result = write_copy(source, &partial).await;
    if result.is_err() {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the original error matters more"
        )]
        let _ = fs::remove_file(&partial);
    }
    result?;
    fs::rename(&partial, &path).map_err(at(&path))?;
    File::open(target)
        .and_then(|directory| directory.sync_all())
        .map_err(at(target))?;
    Ok(path)
}

async fn write_copy(source: &Path, partial: &Path) -> Result<(), BackupError> {
    // SQLite accepts an existing empty file, which lets us set its permissions first.
    let file = private_file(partial).map_err(at(partial))?;
    let mut connection = open(source).await?;
    sqlx::query("VACUUM INTO ?1")
        .bind(partial.to_string_lossy().into_owned())
        .execute(&mut connection)
        .await?;
    connection.close().await?;
    file.sync_all().map_err(at(partial))?;
    let problems = check(partial).await?;
    if problems.is_empty() {
        Ok(())
    } else {
        Err(BackupError::Damaged(problems))
    }
}

/// Deletes copies from before an update of the schema that are older than this, and says how many.
pub fn remove_older(target: &Path, age: Duration) -> std::io::Result<usize> {
    let files = match fs::read_dir(target) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        files => files?,
    };
    let mut count = 0;
    for file in files {
        let file = file?;
        let name = file.file_name();
        let is_ours = name
            .to_string_lossy()
            .starts_with("before-update-of-schema-");
        let is_old = file
            .metadata()?
            .modified()?
            .elapsed()
            .is_ok_and(|past| past > age);
        if is_ours && is_old {
            fs::remove_file(file.path())?;
            count += 1;
        }
    }
    Ok(count)
}

/// Deletes only files named like our own backups.
fn remove_old(target: &Path, keep: usize) -> Result<(), BackupError> {
    let mut backups = Vec::new();
    for entry in fs::read_dir(target).map_err(at(target))? {
        let path = entry.map_err(at(target))?.path();
        let ours = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(PREFIX)?.strip_suffix(".db"))
            .is_some_and(|stamp| {
                stamp.len() == 19
                    && stamp
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b == b'T' || b == b'Z')
            });
        if ours {
            backups.push(path);
        }
    }
    backups.sort();
    for old in backups.iter().rev().skip(keep) {
        fs::remove_file(old).map_err(at(old))?;
    }
    Ok(())
}

/// Looks for damage, broken references and an unexpected schema. An empty list means healthy.
pub async fn check(path: &Path) -> sqlx::Result<Vec<String>> {
    let mut connection = open(path).await?;
    let mut problems: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&mut connection)
        .await?;
    problems.retain(|line| line != "ok");
    for row in sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&mut connection)
        .await?
    {
        let table: String = row.try_get(0)?;
        let parent: String = row.try_get(2)?;
        problems.push(format!("a row in {table} refers to a missing {parent}"));
    }
    let tracked = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM sqlite_schema
                          WHERE name = '_sqlx_migrations') AS "tracked: bool""#
    )
    .fetch_one(&mut connection)
    .await?;
    let applied = if tracked {
        sqlx::query_scalar!(
            r#"SELECT version AS "version!" FROM _sqlx_migrations WHERE success ORDER BY version"#
        )
        .fetch_all(&mut connection)
        .await?
    } else {
        Vec::new()
    };
    if applied.is_empty() {
        problems.push("it has no schema".to_owned());
    }
    // Missing migrations are fine: the service runs them when it starts.
    for version in applied {
        if !MIGRATIONS.version_exists(version) {
            problems.push(format!("this program does not know migration {version}"));
        }
    }
    connection.close().await?;
    Ok(problems)
}
