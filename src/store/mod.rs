//! SQLite storage: opening, migrations and transactions. It does not decide workflow.

pub mod answers;
pub mod backup;
pub mod budgets;
pub mod commands;
pub mod edits;
pub mod jobs;
pub mod photos;
pub mod places;
pub mod questions;
pub mod readings;
pub mod sending;
pub mod tickets;
pub mod users;
pub mod walks;

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

use sqlx::{
    ConnectOptions, Sqlite, SqliteConnection, SqlitePool, Transaction,
    migrate::Migrator,
    sqlite::{
        SqliteAutoVacuum, SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions,
        SqliteSynchronous,
    },
};

pub static MIGRATIONS: Migrator = sqlx::migrate!();

const DATABASE: &str = "pinhole.db";
/// What it was called before the app was renamed.
const OLD_DATABASE: &str = "osm-companion.db";
const READERS: u32 = 4;

pub type Tx = Transaction<'static, Sqlite>;

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("another pinhole is already using {0}")]
    InUse(PathBuf),
    #[error("cannot use the data directory {path}")]
    Directory { path: PathBuf, source: io::Error },
    #[error("cannot open the database")]
    Database(#[from] sqlx::Error),
    #[error("cannot update the database schema")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("the backup before a schema update failed, so nothing was changed")]
    Backup(#[from] backup::BackupError),
}

/// The open database. Only one can exist per data directory.
#[derive(Debug)]
pub struct Store {
    /// A single connection, so writes never compete with each other.
    writer: SqlitePool,
    reader: SqlitePool,
    dir: PathBuf,
    /// Held until the store is dropped.
    _lock: File,
}

/// An old database keeps its name. If it were renamed, going back to an older version of the service
/// would start with an empty one.
pub fn database_path(dir: &Path) -> PathBuf {
    let old = dir.join(OLD_DATABASE);
    if old.exists() {
        old
    } else {
        dir.join(DATABASE)
    }
}

/// Opens a file that only the current user can read.
fn private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path)
}

fn lock(dir: &Path) -> Result<File, OpenError> {
    let directory = |source| OpenError::Directory {
        path: dir.to_owned(),
        source,
    };
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(directory)?;
    let file = private_file(&dir.join("service.lock")).map_err(directory)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(OpenError::InUse(dir.to_owned())),
        Err(TryLockError::Error(source)) => Err(directory(source)),
    }
}

fn options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .page_size(8192)
        .auto_vacuum(SqliteAutoVacuum::Incremental)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5))
        .pragma("secure_delete", "ON")
}

impl Store {
    /// Locks the data directory, then opens the database and updates its schema.
    pub async fn open(dir: &Path) -> Result<Self, OpenError> {
        let lock = lock(dir)?;
        let path = database_path(dir);
        private_file(&path).map_err(|source| OpenError::Directory {
            path: path.clone(),
            source,
        })?;
        let writer = SqlitePoolOptions::new()
            .max_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options(&path))
            .await?;
        if let Some(version) = version_to_update(&writer).await? {
            let name = format!("before-update-of-schema-{version}-{}.db", backup::stamp());
            let copy = backup::create(&path, &dir.join("backups"), &name).await?;
            tracing::info!(path = %copy.display(), "backed up before a schema update");
        }
        MIGRATIONS.run(&writer).await?;
        let reader = SqlitePoolOptions::new()
            .max_connections(READERS)
            .connect_with(options(&path).pragma("query_only", "ON"))
            .await?;
        Ok(Self {
            writer,
            reader,
            dir: dir.to_owned(),
            _lock: lock,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Starts a write. It takes the write lock at once, so it cannot fail halfway for being late.
    pub async fn write(&self) -> sqlx::Result<Tx> {
        self.writer.begin_with("BEGIN IMMEDIATE").await
    }

    /// Starts a read that sees one consistent state.
    pub async fn read(&self) -> sqlx::Result<Tx> {
        self.reader.begin().await
    }

    /// Gives a few megabytes that nothing uses any more back to the disk. False if there are none.
    pub async fn shrink_a_bit(&self) -> sqlx::Result<bool> {
        let unused =
            || sqlx::query_scalar::<_, i64>("PRAGMA freelist_count").fetch_one(&self.writer);
        let before = unused().await?;
        if before == 0 {
            return Ok(false);
        }
        sqlx::query("PRAGMA incremental_vacuum(1000)")
            .fetch_all(&self.writer)
            .await?;
        // A database without this ability would stay as it is forever.
        Ok(unused().await? < before)
    }

    pub async fn close(self) {
        self.reader.close().await;
        self.writer.close().await;
    }
}

/// Opens the database next to a running service, for a command that changes little.
pub async fn connect(dir: &Path) -> sqlx::Result<SqliteConnection> {
    options(&database_path(dir)).connect().await
}

/// The current schema version, if the database has data and a migration has not run on it. That is not
/// always a later one: branches are merged in any order.
async fn version_to_update(pool: &SqlitePool) -> sqlx::Result<Option<i64>> {
    let tracked = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM sqlite_schema
                          WHERE name = '_sqlx_migrations') AS "tracked: bool""#
    )
    .fetch_one(pool)
    .await?;
    if !tracked {
        return Ok(None);
    }
    let applied = sqlx::query_scalar!(
        r#"SELECT version AS "version!" FROM _sqlx_migrations ORDER BY version"#
    )
    .fetch_all(pool)
    .await?;
    let complete = MIGRATIONS
        .iter()
        .all(|migration| applied.contains(&migration.version));
    Ok(applied.last().copied().filter(|_| !complete))
}

/// Stores a domain enum as its text form.
macro_rules! sql_text {
    ($($name:ty),+ $(,)?) => {$(
        impl sqlx::Type<Sqlite> for $name {
            fn type_info() -> sqlx::sqlite::SqliteTypeInfo {
                <str as sqlx::Type<Sqlite>>::type_info()
            }

            fn compatible(ty: &sqlx::sqlite::SqliteTypeInfo) -> bool {
                <str as sqlx::Type<Sqlite>>::compatible(ty)
            }
        }

        impl<'r> sqlx::Decode<'r, Sqlite> for $name {
            fn decode(value: sqlx::sqlite::SqliteValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
                Ok(Self::try_from(<String as sqlx::Decode<Sqlite>>::decode(value)?)?)
            }
        }

        impl sqlx::Encode<'_, Sqlite> for $name {
            fn encode_by_ref(
                &self,
                buffer: &mut sqlx::sqlite::SqliteArgumentsBuffer,
            ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
                <&str as sqlx::Encode<Sqlite>>::encode(self.as_str(), buffer)
            }
        }
    )+};
}

/// Reads an enum of the API crate, for which sqlx cannot be implemented here.
#[derive(Debug)]
pub struct Text<T>(pub T);

impl<T> sqlx::Type<Sqlite> for Text<T> {
    fn type_info() -> sqlx::sqlite::SqliteTypeInfo {
        <str as sqlx::Type<Sqlite>>::type_info()
    }

    fn compatible(ty: &sqlx::sqlite::SqliteTypeInfo) -> bool {
        <str as sqlx::Type<Sqlite>>::compatible(ty)
    }
}

impl<'r, T: TryFrom<String, Error = pinhole_api::UnknownValue>> sqlx::Decode<'r, Sqlite>
    for Text<T>
{
    fn decode(value: sqlx::sqlite::SqliteValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        Ok(Self(T::try_from(
            <String as sqlx::Decode<Sqlite>>::decode(value)?,
        )?))
    }
}

fn from_json<T: serde::de::DeserializeOwned>(text: &str) -> sqlx::Result<T> {
    serde_json::from_str(text).map_err(|error| sqlx::Error::Decode(error.into()))
}

fn to_json(value: &impl serde::Serialize) -> sqlx::Result<String> {
    serde_json::to_string(value).map_err(|error| sqlx::Error::Encode(error.into()))
}

sql_text!(tickets::LocationSource, jobs::JobKind, tickets::Actor,);
