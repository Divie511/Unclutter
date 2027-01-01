use crate::{
    DEFAULT_KEEP_DAYS, DEFAULT_REVIEW_DAYS, FileObservation, MAX_DAYS, ReviewFile, ReviewQueue,
    build_queue,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::num::NonZeroU16;
use std::path::Path;
use std::time::Duration;

mod trash_journal;
pub use trash_journal::{TrashBatch, TrashOutcome, TrashRecovery};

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

#[derive(Debug, PartialEq, Eq)]
pub struct KeptFile {
    pub file: ReviewFile,
    pub expiry: Option<Duration>,
    pub keep_days: Option<NonZeroU16>,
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
        const SCHEMA_VERSION: u32 = 4;
        if db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?
            != SCHEMA_VERSION
        {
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
                1..=SCHEMA_VERSION => {}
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
            }
            if version < 3 {
                migration.execute_batch(
                    "ALTER TABLE decisions ADD COLUMN folder BLOB;
                     ALTER TABLE decisions ADD COLUMN keep_days INTEGER
                         CHECK (keep_days BETWEEN 1 AND 3650);
                     ALTER TABLE folders ADD COLUMN removed INTEGER NOT NULL DEFAULT 0
                         CHECK (removed IN (0, 1));",
                )?;
            }
            if version < 4 {
                migration.execute_batch(trash_journal::SCHEMA)?;
            }
            migration.pragma_update(None, "user_version", SCHEMA_VERSION)?;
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
             ON CONFLICT (path) DO UPDATE SET enabled = excluded.enabled, removed = 0",
            params![path, enabled],
        )?;
        Ok(())
    }

    pub fn set_all_folders_enabled(&self, enabled: bool) -> StateResult<()> {
        self.db.execute(
            "UPDATE folders SET enabled = ?1 WHERE removed = 0",
            [enabled],
        )?;
        Ok(())
    }

    pub fn remove_folder(&mut self, path: &[u8]) -> StateResult<()> {
        let transaction = self.db.transaction()?;
        transaction.execute(
            "DELETE FROM folders WHERE path = ?1 AND label IS NULL",
            [path],
        )?;
        transaction.execute(
            "UPDATE folders SET enabled = 0, removed = 1 WHERE path = ?1",
            [path],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn folders(&self) -> StateResult<Vec<Folder>> {
        let mut query = self.db.prepare(
            "SELECT path, label, enabled FROM folders WHERE removed = 0
             ORDER BY label IS NULL, label, rowid",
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
                "SELECT folder IS NULL FROM decisions
                 WHERE file_key = ?1 AND (expiry IS NULL OR expiry > ?2)",
            )?;
            let mut locate_kept = transaction
                .prepare_cached("UPDATE decisions SET folder = ?2 WHERE file_key = ?1")?;
            let mut first_seen =
                transaction.prepare_cached("SELECT seen FROM first_seen WHERE file_key = ?1")?;
            let mut record_sighting = transaction
                .prepare_cached("INSERT INTO first_seen (file_key, seen) VALUES (?1, ?2)")?;

            for mut observation in files {
                if let Some(file) = observation.file.as_ref() {
                    if let Some(missing_folder) = kept
                        .query_row(params![file.key, now_us], |row| row.get::<_, bool>(0))
                        .optional()?
                    {
                        if missing_folder && let Some(folder) = &file.folder {
                            locate_kept.execute(params![file.key, folder])?;
                        }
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
        let (expiry, keep_days) = match keep {
            Keep::Temporary(days) => {
                let days = checked_days(days.get())?;
                let expiry = now
                    .checked_add(Duration::from_secs(u64::from(days.get()) * 86_400))
                    .ok_or("The keep duration exceeds the supported date range.")?;
                (Some(timestamp(expiry)?), Some(days.get()))
            }
            Keep::Permanent => (None, None),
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
                "INSERT INTO decisions (file_key, filename, expiry, folder, keep_days)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (file_key) DO UPDATE SET filename = excluded.filename,
                     expiry = excluded.expiry, folder = excluded.folder, keep_days = excluded.keep_days",
            )?;
            for file in files {
                insert.execute(params![
                    file.key,
                    file.filename,
                    expiry,
                    file.folder,
                    keep_days
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn kept_files(&self, now: Duration) -> StateResult<Vec<KeptFile>> {
        let mut query = self.db.prepare(
            "SELECT file_key, filename, expiry, folder, keep_days
             FROM decisions WHERE expiry IS NULL OR expiry > ?1
             ORDER BY expiry IS NULL, expiry, filename COLLATE NOCASE, folder, file_key",
        )?;
        let files = query
            .query_map([timestamp(now)?], |row| {
                Ok(KeptFile {
                    file: ReviewFile {
                        key: row.get(0)?,
                        filename: row.get(1)?,
                        folder: row.get(3)?,
                    },
                    expiry: row.get::<_, Option<u64>>(2)?.map(Duration::from_micros),
                    keep_days: row.get(4)?,
                })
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
            folder: None,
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
    fn removed_defaults_stay_out_of_the_list_until_added_again() {
        let mut state = State::open(Path::new(":memory:")).unwrap();
        let downloads = Folder {
            path: b"/downloads".to_vec(),
            label: Some("Downloads".into()),
            enabled: false,
        };
        state
            .seed_default_folders(std::slice::from_ref(&downloads))
            .unwrap();
        state.remove_folder(&downloads.path).unwrap();
        state
            .seed_default_folders(std::slice::from_ref(&downloads))
            .unwrap();
        state.set_all_folders_enabled(true).unwrap();
        assert!(state.folders().unwrap().is_empty());
        state.set_folder_enabled(&downloads.path, true).unwrap();
        assert_eq!(
            state.folders().unwrap(),
            [Folder {
                enabled: true,
                ..downloads
            }]
        );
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

        let mut state = State::initialize(db).unwrap();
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
            [KeptFile {
                file: file(1, "file.txt"),
                expiry: None,
                keep_days: None
            }]
        );
        let observed_file = ReviewFile {
            folder: Some(b"/tmp".to_vec()),
            ..file(1, "file.txt")
        };
        let review = state
            .review(vec![observed(&observed_file, None)], days(1), threshold(30))
            .unwrap();
        assert!(review.files.is_empty());
        assert_eq!(state.kept_files(days(1)).unwrap()[0].file, observed_file);
    }

    #[test]
    fn kept_files_sort_by_expiry_across_folders_with_permanent_last() {
        let mut state = State::open(Path::new(":memory:")).unwrap();
        for (key, name, folder, keep, recorded_day) in [
            (1, "permanent", "/a", Keep::Permanent, 5),
            (2, "long", "/a", Keep::Temporary(threshold(7)), 5),
            (3, "short", "/a", Keep::Temporary(threshold(2)), 11),
            (4, "second folder", "/b", Keep::Temporary(threshold(1)), 11),
        ] {
            let item = ReviewFile {
                folder: Some(folder.as_bytes().to_vec()),
                ..file(key, name)
            };
            state.keep(&[item], keep, days(recorded_day)).unwrap();
        }
        let kept = state.kept_files(days(11)).unwrap();
        let order: Vec<_> = kept
            .iter()
            .map(|item| item.file.filename.as_str())
            .collect();
        assert_eq!(order, ["long", "second folder", "short", "permanent"]);
        assert!(kept[0].expiry < kept[2].expiry);
        assert_eq!(kept[0].keep_days, Some(threshold(7)));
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
            [KeptFile {
                file: original.clone(),
                expiry: None,
                keep_days: None
            }]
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
