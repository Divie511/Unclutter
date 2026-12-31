use crate::{
    DEFAULT_KEEP_DAYS, DEFAULT_REVIEW_DAYS, FileObservation, MAX_DAYS, ReviewFile, ReviewQueue,
    build_queue,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::num::NonZeroU16;
use std::path::Path;
use std::time::Duration;

pub type StateResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub struct Settings {
    pub review_days: NonZeroU16,
    pub keep_days: NonZeroU16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            review_days: NonZeroU16::new(DEFAULT_REVIEW_DAYS).unwrap(),
            keep_days: NonZeroU16::new(DEFAULT_KEEP_DAYS).unwrap(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Folder {
    pub path: Vec<u8>,
    pub label: Option<String>,
    pub enabled: bool,
}

#[derive(Clone, Copy)]
pub enum Keep {
    Temporary(NonZeroU16),
    Permanent,
}

pub struct State {
    db: Connection,
}

impl State {
    pub fn open(path: &Path) -> StateResult<Self> {
        Self::initialize(Connection::open(path)?)
    }

    fn initialize(mut db: Connection) -> StateResult<Self> {
        db.busy_timeout(Duration::from_millis(750))?;
        if db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))? != 2 {
            let migration = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version =
                migration.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
            match version {
                0 => migration.execute_batch(
                    "CREATE TABLE settings (
                        id INTEGER PRIMARY KEY CHECK (id = 1),
                        review_days INTEGER NOT NULL CHECK (review_days BETWEEN 1 AND 3650),
                        keep_days INTEGER NOT NULL CHECK (keep_days BETWEEN 1 AND 3650)
                    );
                    CREATE TABLE first_seen (
                        file_key BLOB PRIMARY KEY NOT NULL,
                        seen INTEGER NOT NULL CHECK (seen >= 0)
                    );
                    CREATE TABLE decisions (
                        file_key BLOB PRIMARY KEY NOT NULL,
                        filename TEXT NOT NULL,
                        expiry INTEGER CHECK (expiry >= 0)
                    );",
                )?,
                1 | 2 => {}
                version => {
                    return Err(format!("Unsupported settings database version {version}.").into());
                }
            }
            if version < 2 {
                migration.execute_batch(
                    "CREATE TABLE folders (
                        path BLOB PRIMARY KEY NOT NULL,
                        label TEXT,
                        enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
                    );",
                )?;
                if version == 1 {
                    // Keep the user's previously selected folder enabled.
                    migration.execute_batch(
                        "INSERT INTO folders (path, enabled)
                         SELECT folder, 1 FROM settings WHERE folder IS NOT NULL;
                         ALTER TABLE settings DROP COLUMN folder;",
                    )?;
                }
                migration.pragma_update(None, "user_version", 2)?;
            }
            migration.commit()?;
        }
        Ok(Self { db })
    }

    pub fn settings(&self) -> StateResult<Settings> {
        let row = self
            .db
            .query_row(
                "SELECT review_days, keep_days FROM settings WHERE id = 1",
                [],
                |row| Ok((row.get::<_, u16>(0)?, row.get::<_, u16>(1)?)),
            )
            .optional()?;
        let Some((review_days, keep_days)) = row else {
            return Ok(Settings::default());
        };
        Ok(Settings {
            review_days: checked_days(review_days)?,
            keep_days: checked_days(keep_days)?,
        })
    }

    pub fn save_settings(&self, settings: &Settings) -> StateResult<()> {
        self.db.execute(
            "INSERT INTO settings (id, review_days, keep_days) VALUES (1, ?1, ?2)
             ON CONFLICT (id) DO UPDATE SET review_days = excluded.review_days,
                keep_days = excluded.keep_days",
            params![settings.review_days.get(), settings.keep_days.get()],
        )?;
        Ok(())
    }

    pub fn seed_default_folders(&mut self, defaults: &[Folder]) -> StateResult<()> {
        let transaction = self.db.transaction()?;
        {
            let mut insert = transaction.prepare_cached(
                "INSERT INTO folders (path, label, enabled) VALUES (?1, ?2, 0)
                 ON CONFLICT (path) DO UPDATE SET label = excluded.label
                 WHERE folders.label IS NULL",
            )?;
            for folder in defaults {
                insert.execute(params![folder.path, folder.label])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn set_folder_enabled(&self, path: &[u8], enabled: bool) -> StateResult<()> {
        self.db.execute(
            "INSERT INTO folders (path, enabled) VALUES (?1, ?2)
             ON CONFLICT (path) DO UPDATE SET enabled = excluded.enabled",
            params![path, enabled],
        )?;
        Ok(())
    }

    pub fn set_all_folders_enabled(&self, enabled: bool) -> StateResult<()> {
        self.db
            .execute("UPDATE folders SET enabled = ?1", [enabled])?;
        Ok(())
    }

    pub fn remove_added_folder(&self, path: &[u8]) -> StateResult<()> {
        self.db.execute(
            "DELETE FROM folders WHERE path = ?1 AND label IS NULL",
            [path],
        )?;
        Ok(())
    }

    pub fn folders(&self) -> StateResult<Vec<Folder>> {
        let mut query = self.db.prepare(
            "SELECT path, label, enabled FROM folders ORDER BY label IS NULL, label, rowid",
        )?;
        let folders = query
            .query_map([], |row| {
                Ok(Folder {
                    path: row.get(0)?,
                    label: row.get(1)?,
                    enabled: row.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(folders)
    }

    pub fn review(
        &mut self,
        files: Vec<FileObservation>,
        now: Duration,
        review_days: NonZeroU16,
    ) -> StateResult<ReviewQueue> {
        let now_us = timestamp(now)?;
        let transaction = self.db.transaction()?;
        let mut observations = Vec::with_capacity(files.len());
        {
            let mut kept = transaction.prepare_cached(
                "SELECT 1 FROM decisions WHERE file_key = ?1 AND (expiry IS NULL OR expiry > ?2)",
            )?;
            let mut first_seen =
                transaction.prepare_cached("SELECT seen FROM first_seen WHERE file_key = ?1")?;
            let mut record_sighting = transaction
                .prepare_cached("INSERT INTO first_seen (file_key, seen) VALUES (?1, ?2)")?;

            for mut observation in files {
                if let Some(file) = observation.file.as_ref() {
                    if kept.exists(params![file.key, now_us])? {
                        continue;
                    }
                    if observation.created_at.is_none_or(|date| date > now) {
                        let seen = first_seen
                            .query_row([&file.key], |row| row.get::<_, u64>(0))
                            .optional()?;
                        observation.created_at = Some(match seen {
                            Some(seen) => Duration::from_micros(seen),
                            None => {
                                record_sighting.execute(params![file.key, now_us])?;
                                now
                            }
                        });
                    }
                }
                observations.push(observation);
            }
        }
        transaction.commit()?;
        Ok(build_queue(observations, now, review_days))
    }

    pub fn keep(&mut self, files: &[ReviewFile], keep: Keep, now: Duration) -> StateResult<()> {
        let expiry = match keep {
            Keep::Temporary(days) => {
                let days = checked_days(days.get())?;
                let expiry = now
                    .checked_add(Duration::from_secs(u64::from(days.get()) * 86_400))
                    .ok_or("The keep duration exceeds the supported date range.")?;
                Some(timestamp(expiry)?)
            }
            Keep::Permanent => None,
        };
        let transaction = self.db.transaction()?;
        if let Keep::Temporary(days) = keep {
            transaction.execute(
                "UPDATE settings SET keep_days = ?1 WHERE id = 1",
                [days.get()],
            )?;
        }
        {
            let mut insert = transaction.prepare_cached(
                "INSERT INTO decisions (file_key, filename, expiry) VALUES (?1, ?2, ?3)
                 ON CONFLICT (file_key) DO UPDATE
                 SET filename = excluded.filename, expiry = excluded.expiry",
            )?;
            for file in files {
                insert.execute(params![file.key, file.filename, expiry])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn kept_files(&self, now: Duration) -> StateResult<Vec<(ReviewFile, Option<Duration>)>> {
        let mut query = self.db.prepare(
            "SELECT file_key, filename, expiry FROM decisions WHERE expiry IS NULL OR expiry > ?1
             ORDER BY filename, file_key",
        )?;
        let files = query
            .query_map([timestamp(now)?], |row| {
                Ok((
                    ReviewFile {
                        key: row.get(0)?,
                        filename: row.get(1)?,
                    },
                    row.get::<_, Option<u64>>(2)?.map(Duration::from_micros),
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(files)
    }

    pub fn forget_keeps(&mut self, files: &[ReviewFile]) -> StateResult<()> {
        let transaction = self.db.transaction()?;
        {
            let mut delete =
                transaction.prepare_cached("DELETE FROM decisions WHERE file_key = ?1")?;
            for file in files {
                delete.execute([&file.key])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }
}

fn checked_days(days: u16) -> StateResult<NonZeroU16> {
    NonZeroU16::new(days)
        .filter(|days| days.get() <= MAX_DAYS)
        .ok_or_else(|| "The saved number of days is out of range.".into())
}

fn timestamp(time: Duration) -> StateResult<i64> {
    Ok(i64::try_from(time.as_micros())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(days: u64) -> Duration {
        Duration::from_secs(days * 86_400)
    }

    fn threshold(days: u16) -> NonZeroU16 {
        NonZeroU16::new(days).unwrap()
    }

    fn file(key: u8, filename: &str) -> ReviewFile {
        ReviewFile {
            key: vec![key],
            filename: filename.into(),
        }
    }

    fn observed(file: &ReviewFile, created_at: Option<Duration>) -> FileObservation {
        FileObservation {
            file: Some(file.clone()),
            created_at,
        }
    }

    #[test]
    fn default_folders_start_unchecked_and_reseeding_keeps_user_choices() {
        let mut state = State::open(Path::new(":memory:")).unwrap();
        let mut defaults = vec![
            Folder {
                path: b"/downloads".to_vec(),
                label: Some("Downloads".into()),
                enabled: false,
            },
            Folder {
                path: b"/screenshots".to_vec(),
                label: Some("Screenshots".into()),
                enabled: false,
            },
        ];
        state.seed_default_folders(&defaults).unwrap();
        assert_eq!(state.folders().unwrap(), defaults);

        state.set_folder_enabled(b"/downloads", true).unwrap();
        state.seed_default_folders(&defaults).unwrap();
        defaults[0].enabled = true;
        assert_eq!(state.folders().unwrap(), defaults);
    }

    #[test]
    fn migrates_the_previous_folder_without_changing_keep_decisions() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE settings (id INTEGER PRIMARY KEY, folder BLOB, review_days INTEGER, keep_days INTEGER);
             INSERT INTO settings VALUES (1, X'2F746D70', 15, 6);
             CREATE TABLE decisions (file_key BLOB PRIMARY KEY, filename TEXT, expiry INTEGER);
             INSERT INTO decisions VALUES (X'01', 'file.txt', NULL);
             CREATE TABLE first_seen (file_key BLOB PRIMARY KEY, seen INTEGER);
             PRAGMA user_version = 1;",
        ).unwrap();

        let state = State::initialize(db).unwrap();
        assert_eq!(state.settings().unwrap().review_days, threshold(15));
        assert_eq!(state.settings().unwrap().keep_days, threshold(6));
        assert_eq!(
            state.folders().unwrap(),
            [Folder {
                path: b"/tmp".to_vec(),
                label: None,
                enabled: true
            }]
        );
        assert_eq!(
            state.kept_files(Duration::ZERO).unwrap(),
            [(file(1, "file.txt"), None)]
        );
    }

    #[test]
    fn temporary_keep_expires_on_its_original_schedule() {
        let mut state = State::open(Path::new(":memory:")).unwrap();
        let file = file(1, "file.txt");
        state.save_settings(&Settings::default()).unwrap();
        state
            .keep(
                std::slice::from_ref(&file),
                Keep::Temporary(threshold(4)),
                days(40),
            )
            .unwrap();
        assert_eq!(state.settings().unwrap().keep_days, threshold(4));
        state
            .save_settings(&Settings {
                keep_days: threshold(30),
                ..Settings::default()
            })
            .unwrap();

        let before = state
            .review(
                vec![observed(&file, Some(days(1)))],
                days(43),
                threshold(30),
            )
            .unwrap();
        assert!(before.files.is_empty());
        let at_expiry = state
            .review(
                vec![observed(&file, Some(days(1)))],
                days(44),
                threshold(30),
            )
            .unwrap();
        assert_eq!(at_expiry.files, [file]);
    }

    #[test]
    fn permanent_keep_follows_identity_and_can_be_removed() {
        let mut state = State::open(Path::new(":memory:")).unwrap();
        let original = file(1, "original.txt");
        let renamed = file(1, "renamed.txt");
        let replacement = file(2, "original.txt");
        state
            .keep(std::slice::from_ref(&original), Keep::Permanent, days(40))
            .unwrap();

        let queue = state
            .review(
                vec![
                    observed(&renamed, Some(days(1))),
                    observed(&replacement, Some(days(1))),
                ],
                days(100),
                threshold(30),
            )
            .unwrap();
        assert_eq!(queue.files, [replacement]);
        assert_eq!(
            state.kept_files(days(100)).unwrap(),
            [(original.clone(), None)]
        );

        state.forget_keeps(&[original]).unwrap();
        let queue = state
            .review(
                vec![observed(&renamed, Some(days(1)))],
                days(100),
                threshold(30),
            )
            .unwrap();
        assert_eq!(queue.files, [renamed]);
    }

    #[test]
    fn first_observation_starts_the_clock_when_creation_time_is_unknown() {
        let mut state = State::open(Path::new(":memory:")).unwrap();
        let file = file(1, "unknown.txt");

        for day in [100, 90, 129, 130] {
            let queue = state
                .review(vec![observed(&file, None)], days(day), threshold(30))
                .unwrap();
            assert!(queue.files.is_empty());
        }
        let queue = state
            .review(vec![observed(&file, None)], days(131), threshold(30))
            .unwrap();
        assert_eq!(queue.files, [file]);
    }
}
