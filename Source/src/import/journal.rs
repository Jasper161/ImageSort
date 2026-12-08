use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use super::Settings;
use super::model::{Folder, Job};
use super::review::{Decision, PhotoReview, Review, ReviewLayout};
use crate::catalog::Pairing;
use crate::language::Language;
use crate::shortcuts::Shortcuts;
use crate::theme::Theme;

pub struct Journal {
    db: Connection,
    _lock: File,
}

impl Journal {
    pub fn open(directory: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        let directory = prepare_private_directory(directory)?;
        #[cfg(windows)]
        fs::create_dir_all(directory)?;
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
        }
        let lock = options
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("import.lock"))?;
        lock.try_lock().map_err(|error| {
            io::Error::other(format!(
                "Could not lock the import journal. Close other ImageSort instances. {error}"
            ))
        })?;
        let db_path = directory.join("import.sqlite3");
        #[cfg(unix)]
        let db = {
            use rusqlite::OpenFlags;
            options.open(&db_path)?;
            Connection::open_with_flags(
                &db_path,
                OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
        };
        #[cfg(windows)]
        let db = Connection::open(&db_path);
        let db = db.map_err(sql)?;
        let mode: String = db
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .map_err(sql)?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(io::Error::other("SQLite could not enable WAL mode"));
        }
        db.execute_batch(
            "PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS import_jobs (
                 id TEXT PRIMARY KEY,
                 record BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS last_source (
                 id INTEGER PRIMARY KEY CHECK(id = 1),
                 folder BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS last_destination (
                 id INTEGER PRIMARY KEY CHECK(id = 1),
                 folder BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS app_settings (
                 id INTEGER PRIMARY KEY CHECK(id = 1),
                 language TEXT NOT NULL,
                 ram_saving INTEGER CHECK(ram_saving IN (0, 1)),
                 theme TEXT NOT NULL DEFAULT 'classic',
                 shortcuts TEXT NOT NULL DEFAULT '{}',
                 preferences TEXT NOT NULL DEFAULT '{}'
             );
             CREATE TABLE IF NOT EXISTS window_state (
                 id INTEGER PRIMARY KEY CHECK(id = 1),
                 width INTEGER NOT NULL,
                 height INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS review_sessions (
                 id TEXT PRIMARY KEY,
                 cursor TEXT,
                 complete INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS review_catalog (
                 session TEXT NOT NULL,
                 photo TEXT NOT NULL,
                 record BLOB NOT NULL,
                 PRIMARY KEY (session, photo)
             );
             CREATE TABLE IF NOT EXISTS review_layout (
                 session TEXT PRIMARY KEY,
                 record BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS review_skip_history (
                 ordinal INTEGER PRIMARY KEY,
                 session TEXT NOT NULL,
                 photo TEXT NOT NULL,
                 UNIQUE (session, photo)
             );
             CREATE TABLE IF NOT EXISTS review_views (
                 session TEXT NOT NULL,
                 photo TEXT NOT NULL,
                 PRIMARY KEY (session, photo)
             );
             CREATE TABLE IF NOT EXISTS photo_review (
                 session TEXT NOT NULL,
                 photo TEXT NOT NULL,
                 record BLOB NOT NULL,
                 PRIMARY KEY (session, photo)
             );",
        )
        .map_err(sql)?;
        for (name, migration) in [
            (
                "ram_saving",
                "ALTER TABLE app_settings ADD COLUMN ram_saving INTEGER CHECK(ram_saving IN (0, 1))",
            ),
            (
                "theme",
                "ALTER TABLE app_settings ADD COLUMN theme TEXT NOT NULL DEFAULT 'classic'",
            ),
            (
                "shortcuts",
                "ALTER TABLE app_settings ADD COLUMN shortcuts TEXT NOT NULL DEFAULT '{}'",
            ),
            (
                "preferences",
                "ALTER TABLE app_settings ADD COLUMN preferences TEXT NOT NULL DEFAULT '{}'",
            ),
        ] {
            let exists = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('app_settings') WHERE name=?1)",
                    [name],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(sql)?;
            if !exists {
                db.execute(migration, []).map_err(sql)?;
            }
        }
        Ok(Self { db, _lock: lock })
    }

    pub fn settings(&self) -> io::Result<Settings> {
        self.db
            .query_row(
                "SELECT language, ram_saving, theme, shortcuts, preferences FROM app_settings WHERE id=1",
                [],
                |row| {
                    let language: String = row.get(0)?;
                    let theme: String = row.get(2)?;
                    Ok(Settings {
                        language: Language::from_code(&language).unwrap_or_default(),
                        ram_saving: row.get(1)?,
                        theme: Theme::from_code(&theme).unwrap_or_default(),
                        shortcuts: Shortcuts::decode(&row.get::<_, String>(3)?),
                        preferences: serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or_default(),
                    })
                },
            )
            .optional()
            .map(|settings| settings.unwrap_or_default())
            .map_err(sql)
    }

    pub fn save_settings(&self, settings: Settings) -> io::Result<()> {
        self.db
            .execute(
                "INSERT INTO app_settings (id, language, ram_saving, theme, shortcuts, preferences)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET
                    language=excluded.language,
                    ram_saving=excluded.ram_saving,
                    theme=excluded.theme,
                    shortcuts=excluded.shortcuts,
                    preferences=excluded.preferences",
                params![
                    settings.language.code(),
                    settings.ram_saving,
                    settings.theme.code(),
                    settings.shortcuts.encode()?,
                    serde_json::to_string(&settings.preferences)?,
                ],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn window_size(&self) -> io::Result<Option<[u32; 2]>> {
        self.db
            .query_row(
                "SELECT width, height FROM window_state WHERE id=1",
                [],
                |row| Ok([row.get(0)?, row.get(1)?]),
            )
            .optional()
            .map_err(sql)
    }

    pub fn save_window_size(&self, [width, height]: [u32; 2]) -> io::Result<()> {
        self.db
            .execute(
                "INSERT INTO window_state (id, width, height) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET width=excluded.width, height=excluded.height",
                params![width, height],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn list(&self) -> io::Result<Vec<Job>> {
        let mut statement = self
            .db
            .prepare("SELECT record FROM import_jobs ORDER BY rowid")
            .map_err(sql)?;
        let rows = statement
            .query_map([], |row| row.get::<_, Vec<u8>>(0))
            .map_err(sql)?;
        rows.map(|row| Ok(serde_json::from_slice(&row.map_err(sql)?)?))
            .collect()
    }

    pub fn last_source(&self) -> io::Result<Option<Folder>> {
        self.db
            .query_row("SELECT folder FROM last_source WHERE id=1", [], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()
            .map_err(sql)?
            .map(|blob| serde_json::from_slice(&blob).map_err(io::Error::from))
            .transpose()
    }

    pub fn open_review(&mut self, folder: &Folder) -> io::Result<Review> {
        let session = folder.session_key();
        let tx = self.db.transaction().map_err(sql)?;
        tx.execute(
            "INSERT INTO review_sessions (id) VALUES (?1) ON CONFLICT(id) DO NOTHING",
            [&session],
        )
        .map_err(sql)?;
        save_source(&tx, folder)?;
        let (cursor, complete) = tx
            .query_row(
                "SELECT cursor, complete FROM review_sessions WHERE id=?1",
                [&session],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(sql)?;
        let mut review = Review {
            folder: folder.clone(),
            records: Vec::new(),
            cursor,
            viewed: Default::default(),
            skipped: Default::default(),
            skip_history: Vec::new(),
            choices: Default::default(),
            accepted: Default::default(),
            complete,
            layout: tx
                .query_row(
                    "SELECT record FROM review_layout WHERE session=?1",
                    [&session],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(sql)?
                .map(|data| serde_json::from_slice(&data))
                .transpose()?
                .unwrap_or_default(),
        };
        {
            let mut views = tx
                .prepare("SELECT photo FROM review_views WHERE session=?1")
                .map_err(sql)?;
            for photo in views.query_map([&session], |row| row.get(0)).map_err(sql)? {
                review.viewed.insert(photo.map_err(sql)?);
            }
            let mut catalog = tx
                .prepare("SELECT record FROM review_catalog WHERE session=?1 ORDER BY rowid")
                .map_err(sql)?;
            for row in catalog
                .query_map([&session], |row| row.get::<_, Vec<u8>>(0))
                .map_err(sql)?
            {
                review
                    .records
                    .push(serde_json::from_slice(&row.map_err(sql)?)?);
            }
            let mut decisions = tx
                .prepare("SELECT photo, record FROM photo_review WHERE session=?1")
                .map_err(sql)?;
            for row in decisions
                .query_map([&session], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
                })
                .map_err(sql)?
            {
                let (photo, record) = row.map_err(sql)?;
                let decision: PhotoReview = serde_json::from_slice(&record)?;
                if decision.skipped {
                    review.skipped.insert(photo.clone());
                    review.viewed.insert(photo.clone());
                }
                if let Some(choice) = decision.choice {
                    review.choices.insert(photo.clone(), choice);
                }
                if let Some(job) = decision.accepted {
                    review.viewed.insert(photo.clone());
                    review.accepted.insert(photo, job);
                }
            }
        }
        {
            let mut history = tx
                .prepare("SELECT photo FROM review_skip_history WHERE session=?1 ORDER BY ordinal")
                .map_err(sql)?;
            review.skip_history = history
                .query_map([&session], |row| row.get(0))
                .map_err(sql)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(sql)?;
        }
        tx.commit().map_err(sql)?;
        Ok(review)
    }

    pub fn remember_location(&self, folder: &Folder) -> io::Result<()> {
        save_source(&self.db, folder)
    }

    pub fn catalog(
        &mut self,
        session: &str,
        records: &[Pairing],
        complete: bool,
        seen: Option<&HashSet<String>>,
    ) -> io::Result<()> {
        let tx = self.db.transaction().map_err(sql)?;
        {
            let mut insert = tx
                .prepare_cached(
                    "INSERT INTO review_catalog (session, photo, record) VALUES (?1, ?2, ?3)
                 ON CONFLICT(session, photo) DO UPDATE SET record=excluded.record",
                )
                .map_err(sql)?;
            let mut existing = tx
                .prepare_cached("SELECT record FROM review_catalog WHERE session=?1 AND photo=?2")
                .map_err(sql)?;
            for record in records {
                let photo = record.review_key();
                let previous: Option<Vec<u8>> = existing
                    .query_row(params![session, photo], |row| row.get(0))
                    .optional()
                    .map_err(sql)?;
                if let Some(previous) = previous
                    && serde_json::from_slice::<Pairing>(&previous)? != *record
                {
                    clear_review(&tx, session, &photo)?;
                }
                insert
                    .execute(params![session, photo, serde_json::to_vec(record)?])
                    .map_err(sql)?;
            }
        }
        if let Some(seen) = seen {
            let stale = {
                let mut catalog = tx
                    .prepare("SELECT photo FROM review_catalog WHERE session=?1")
                    .map_err(sql)?;
                catalog
                    .query_map([session], |row| row.get::<_, String>(0))
                    .map_err(sql)?
                    .filter_map(|result| match result {
                        Ok(key) if seen.contains(&key) => None,
                        result => Some(result),
                    })
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(sql)?
            };
            let mut remove = tx
                .prepare("DELETE FROM review_catalog WHERE session=?1 AND photo=?2")
                .map_err(sql)?;
            for photo in stale {
                clear_review(&tx, session, &photo)?;
                remove.execute(params![session, photo]).map_err(sql)?;
            }
        }
        tx.execute(
            "UPDATE review_sessions SET complete=?2 WHERE id=?1",
            params![session, complete],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)
    }

    pub fn identity_sample(&self, session: &str) -> io::Result<Vec<Pairing>> {
        let mut statement = self
            .db
            .prepare("SELECT record FROM review_catalog WHERE session=?1 ORDER BY rowid LIMIT 12")
            .map_err(sql)?;
        let rows = statement
            .query_map([session], |row| row.get::<_, Vec<u8>>(0))
            .map_err(sql)?;
        rows.map(|row| Ok(serde_json::from_slice(&row.map_err(sql)?)?))
            .collect()
    }

    pub fn progress(
        &mut self,
        session: &str,
        cursor: Option<&str>,
        viewed: &[String],
        layout: Option<ReviewLayout>,
    ) -> io::Result<()> {
        let tx = self.db.transaction().map_err(sql)?;
        if let Some(photo) = cursor {
            tx.execute(
                "UPDATE review_sessions SET cursor=?2 WHERE id=?1",
                params![session, photo],
            )
            .map_err(sql)?;
        }
        if !viewed.is_empty() {
            let mut insert = tx
                .prepare_cached(
                    "INSERT INTO review_views (session, photo) VALUES (?1, ?2)
                 ON CONFLICT(session, photo) DO NOTHING",
                )
                .map_err(sql)?;
            for photo in viewed {
                insert.execute(params![session, photo]).map_err(sql)?;
            }
        }
        if let Some(layout) = layout {
            tx.execute(
                "INSERT INTO review_layout (session, record) VALUES (?1, ?2)
                 ON CONFLICT(session) DO UPDATE SET record=excluded.record",
                params![session, serde_json::to_vec(&layout)?],
            )
            .map_err(sql)?;
        }
        tx.commit().map_err(sql)
    }

    pub fn decision(&mut self, session: &str, photo: &str, decision: Decision) -> io::Result<()> {
        let tx = self.db.transaction().map_err(sql)?;
        let mut review = photo_review(&tx, session, photo)?;
        match decision {
            Decision::Skip if review.accepted.is_none() && !review.skipped => {
                review.skipped = true;
                tx.execute(
                    "INSERT INTO review_skip_history (session, photo) VALUES (?1, ?2)
                     ON CONFLICT(session, photo) DO NOTHING",
                    params![session, photo],
                )
                .map_err(sql)?;
                tx.execute(
                    "INSERT INTO review_views (session, photo) VALUES (?1, ?2)
                     ON CONFLICT(session, photo) DO NOTHING",
                    params![session, photo],
                )
                .map_err(sql)?;
            }
            Decision::Skip => {}
            Decision::Unskip => {
                review.skipped = false;
                clear_skip_history(&tx, session, photo)?;
            }
            Decision::Choose(files) => review.choice = Some(files),
        }
        save_photo_review(&tx, session, photo, &review)?;
        tx.commit().map_err(sql)
    }

    pub fn last_destination(&self) -> io::Result<Option<Folder>> {
        self.db
            .query_row(
                "SELECT folder FROM last_destination WHERE id=1",
                [],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()
            .map_err(sql)?
            .map(|blob| serde_json::from_slice(&blob).map_err(io::Error::from))
            .transpose()
    }

    pub fn save_destination(&self, folder: &Folder) -> io::Result<()> {
        self.db
            .execute(
                "INSERT INTO last_destination (id, folder) VALUES (1, ?1)
                 ON CONFLICT(id) DO UPDATE SET folder=excluded.folder",
                [serde_json::to_vec(folder)?],
            )
            .map_err(sql)?;
        Ok(())
    }

    #[cfg(test)]
    pub fn accept(&mut self, job: &Job) -> io::Result<Job> {
        self.accept_before_commit(job, || {})
    }

    #[cfg(test)]
    pub(super) fn accept_before_commit(
        &mut self,
        job: &Job,
        before_commit: impl FnOnce(),
    ) -> io::Result<Job> {
        self.accept_inner(job, None, before_commit)
    }

    pub fn accept_review(&mut self, job: &Job, session: &str) -> io::Result<Job> {
        self.accept_inner(job, Some(session), || {})
    }

    fn accept_inner(
        &mut self,
        job: &Job,
        session: Option<&str>,
        before_commit: impl FnOnce(),
    ) -> io::Result<Job> {
        let tx = self.db.transaction().map_err(sql)?;
        tx.execute(
            "INSERT INTO import_jobs (id, record) VALUES (?1, ?2) ON CONFLICT(id) DO NOTHING",
            params![job.id, serde_json::to_vec(job)?],
        )
        .map_err(sql)?;
        let durable =
            read(&tx, &job.id)?.ok_or_else(|| io::Error::other("Missing accepted row"))?;
        if let Some(session) = session {
            let photo = job.members[0].source.review_key();
            let mut review = photo_review(&tx, session, &photo)?;
            review.skipped = false;
            review.accepted = Some(job.id.clone());
            save_photo_review(&tx, session, &photo, &review)?;
            clear_skip_history(&tx, session, &photo)?;
        }
        before_commit();
        tx.commit().map_err(sql)?;
        Ok(durable)
    }

    pub fn save(&mut self, job: &Job) -> io::Result<()> {
        let written = self
            .db
            .execute(
                "UPDATE import_jobs SET record=?2 WHERE id=?1",
                params![job.id, serde_json::to_vec(job)?],
            )
            .map_err(sql)?;
        if written != 1 {
            return Err(io::Error::other(
                "The accepted job disappeared from the journal",
            ));
        }
        Ok(())
    }

    pub fn finish_undo(&mut self, job: &Job) -> io::Result<()> {
        let session = job.source.session_key();
        let photo = job.members[0].source.review_key();
        let tx = self.db.transaction().map_err(sql)?;
        let mut review = photo_review(&tx, &session, &photo)?;
        if review.accepted.as_deref() == Some(&job.id) {
            review.accepted = None;
            save_photo_review(&tx, &session, &photo, &review)?;
            tx.execute(
                "INSERT INTO review_views (session, photo) VALUES (?1, ?2)
                 ON CONFLICT(session, photo) DO NOTHING",
                params![session, photo],
            )
            .map_err(sql)?;
        }
        tx.execute("DELETE FROM import_jobs WHERE id=?1", [&job.id])
            .map_err(sql)?;
        tx.commit().map_err(sql)
    }
}

#[cfg(unix)]
fn prepare_private_directory(directory: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    use rustix::fs::{Mode, OFlags, open, openat};
    use rustix::process::geteuid;

    let parent = directory
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = directory.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Missing ImageSort state directory name",
        )
    })?;
    fs::create_dir_all(parent)?;
    // SQLite's no-follow mode rejects symlinks in parent directories as well.
    let parent = fs::canonicalize(parent)?;
    let owner = geteuid().as_raw();
    let ancestors: Vec<_> = parent.ancestors().collect();
    for ancestor in ancestors.into_iter().rev() {
        let metadata = fs::symlink_metadata(ancestor)?;
        let mode = metadata.mode();
        if !metadata.is_dir()
            || (metadata.uid() != owner && metadata.uid() != 0)
            || (mode & 0o022 != 0 && mode & 0o1000 == 0)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "ImageSort state path can be changed by other users: {}",
                    ancestor.display()
                ),
            ));
        }
    }
    let path = parent.join(name);
    match fs::DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }

    let directory = File::from(open(
        &path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let metadata = directory.metadata()?;
    if metadata.uid() != owner {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "ImageSort state directory must be owned by the current user",
        ));
    }
    if metadata.mode() & 0o7777 != 0o700 {
        directory.set_permissions(fs::Permissions::from_mode(0o700))?;
    }

    // Tighten existing files as well, including sidecars left after an interrupted run.
    for name in [
        "import.lock",
        "import.sqlite3",
        "import.sqlite3-wal",
        "import.sqlite3-shm",
        "import.sqlite3-journal",
    ] {
        let file = match openat(
            &directory,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(file) => File::from(file),
            Err(rustix::io::Errno::NOENT) => continue,
            Err(error) => return Err(error.into()),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.uid() != owner || metadata.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("ImageSort state file is not a private regular file: {name}"),
            ));
        }
        if metadata.mode() & 0o7777 != 0o600 {
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(path)
}

fn clear_review(db: &Connection, session: &str, photo: &str) -> io::Result<()> {
    clear_skip_history(db, session, photo)?;
    db.prepare_cached("DELETE FROM photo_review WHERE session=?1 AND photo=?2")
        .map_err(sql)?
        .execute(params![session, photo])
        .map_err(sql)?;
    db.prepare_cached("DELETE FROM review_views WHERE session=?1 AND photo=?2")
        .map_err(sql)?
        .execute(params![session, photo])
        .map_err(sql)?;
    Ok(())
}

fn clear_skip_history(db: &Connection, session: &str, photo: &str) -> io::Result<()> {
    db.prepare_cached("DELETE FROM review_skip_history WHERE session=?1 AND photo=?2")
        .map_err(sql)?
        .execute(params![session, photo])
        .map_err(sql)?;
    Ok(())
}

fn photo_review(db: &Connection, session: &str, photo: &str) -> io::Result<PhotoReview> {
    let record = db
        .query_row(
            "SELECT record FROM photo_review WHERE session=?1 AND photo=?2",
            params![session, photo],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .optional()
        .map_err(sql)?;
    Ok(match record {
        Some(record) => serde_json::from_slice(&record)?,
        None => PhotoReview::default(),
    })
}

fn save_source(db: &Connection, folder: &Folder) -> io::Result<()> {
    db.execute(
        "INSERT INTO last_source (id, folder) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET folder=excluded.folder",
        [serde_json::to_vec(folder)?],
    )
    .map_err(sql)?;
    Ok(())
}

fn save_photo_review(
    db: &Connection,
    session: &str,
    photo: &str,
    review: &PhotoReview,
) -> io::Result<()> {
    db.execute(
        "INSERT INTO photo_review (session, photo, record) VALUES (?1, ?2, ?3)
         ON CONFLICT(session, photo) DO UPDATE SET record=excluded.record",
        params![session, photo, serde_json::to_vec(review)?],
    )
    .map_err(sql)?;
    Ok(())
}

fn read(db: &Connection, id: &str) -> io::Result<Option<Job>> {
    let row = db
        .query_row("SELECT record FROM import_jobs WHERE id=?1", [id], |row| {
            row.get::<_, Vec<u8>>(0)
        })
        .optional()
        .map_err(sql)?;
    row.map(|blob| Ok(serde_json::from_slice(&blob)?))
        .transpose()
}

pub fn location() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "linux")]
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")));
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support"));
    let base = base
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::other("Could not find the local application state directory"))?;
    Ok(base.join("ImageSort"))
}

fn sql(error: rusqlite::Error) -> io::Error {
    let kind = if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
        io::ErrorKind::StorageFull
    } else {
        io::ErrorKind::Other
    };
    io::Error::new(kind, error)
}
