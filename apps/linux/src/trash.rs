use super::{ReviewView, Update, now, run_job, selected_rows, update_controls};
use crate::rows::QueueRow;
use adw::prelude::*;
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;
use unclutter_core::{FileObservation, ReviewFile, State, StateResult, TrashOutcome};
use unclutter_platform_linux::TrashTarget;

struct Selection {
    file: ReviewFile,
    target: Option<TrashTarget>,
}

pub fn confirm(window: &adw::ApplicationWindow, view: &Rc<ReviewView>) {
    if view.confirming_trash.get() || view.task.borrow().is_some() || view.kept.is_active() {
        return;
    }

    let selected: Vec<_> = selected_rows(&view.selection)
        .map(|row| {
            let row = row.borrow::<QueueRow>();
            Selection {
                file: row.file.clone(),
                target: row.trash_target.clone(),
            }
        })
        .collect();
    if selected.is_empty() {
        return;
    }

    view.confirming_trash.set(true);
    update_controls(view);

    let dialog = confirmation_dialog(selected.len());
    let weak_view = Rc::downgrade(view);
    dialog.choose(Some(window), gio::Cancellable::NONE, move |response| {
        let Some(view) = weak_view.upgrade() else {
            return;
        };
        view.confirming_trash.set(false);
        if matches!(response, Ok(1)) {
            let database = view.database.clone();
            run_job(
                &view,
                "Moving files to Trash…",
                move |state, cancellable| {
                    let _lock = lock_trash(&database)?;
                    trash_selection(state, selected, now()?, cancellable)
                },
            );
        } else {
            update_controls(&view);
        }
    });
}

fn lock_trash(database: &Path) -> StateResult<File> {
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(database.with_extension("trash.lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err("Another Trash operation is in progress.".into())
        }
        Err(error) => Err(error.into()),
    }
}

pub fn recover(database: &Path, state: &mut State) -> StateResult<Option<String>> {
    let _lock = lock_trash(database)?;
    let recovery = state.recover_trash_journal()?;
    if recovery.unknown == 0 && recovery.not_attempted == 0 {
        return Ok(None);
    }
    Ok(Some(format!(
        "A Trash operation was interrupted. Files with unknown outcomes: {}. Files not attempted: {}.",
        recovery.unknown, recovery.not_attempted
    )))
}

fn confirmation_dialog(count: usize) -> gtk::AlertDialog {
    let title = if count == 1 {
        "Move 1 file to Trash?".into()
    } else {
        format!("Move {count} files to Trash?")
    };
    let dialog = gtk::AlertDialog::builder()
        .message(title)
        .detail("You can restore files from the system Trash until it’s emptied.")
        .modal(true)
        .build();
    dialog.set_buttons(&["Cancel", "Move to Trash"]);
    dialog.set_cancel_button(0);
    dialog.set_default_button(0);
    dialog
}

fn trash_selection(
    state: &mut State,
    selected: Vec<Selection>,
    now: Duration,
    cancellable: &gio::Cancellable,
) -> StateResult<Update> {
    let enabled: HashSet<_> = state
        .folders()?
        .into_iter()
        .filter(|folder| folder.enabled)
        .map(|folder| folder.path)
        .collect();
    let observations = selected
        .iter()
        .filter_map(|item| {
            let target = item.target.as_ref()?;
            Some(FileObservation {
                created_at: target.created_at(),
                file: Some(item.file.clone()),
            })
        })
        .collect();
    let settings = state.settings()?;
    let eligible: HashSet<_> = state
        .review(observations, now, settings.review_days)?
        .files
        .into_iter()
        .map(|file| file.key)
        .collect();

    let count = selected.len();
    let mut moved = Vec::new();
    let mut failures = Vec::new();
    let batch = state.begin_trash_batch(selected.iter().map(|item| item.file.key.as_slice()))?;
    for (position, item) in selected.into_iter().enumerate() {
        if cancellable.is_cancelled() {
            state.cancel_queued_trash_items(batch)?;
            break;
        }
        let target = match item.target {
            None => Err("Trash could not be verified for this file."),
            Some(target) if !enabled.contains(target.folder().as_os_str().as_bytes()) => {
                Err("The folder is no longer checked.")
            }
            Some(_) if !eligible.contains(&item.file.key) => {
                Err("The file is no longer in the review queue.")
            }
            Some(target) => Ok(target),
        };

        let result = match target {
            Ok(target) => {
                state.start_trash_item(batch, position)?;
                let result = target.move_to_trash(cancellable);
                let outcome = if result.is_ok() {
                    TrashOutcome::Moved
                } else {
                    TrashOutcome::Failed
                };
                state.finish_trash_item(batch, position, outcome)?;
                result.map_err(|error| {
                    if error.matches(gio::IOErrorEnum::NotSupported) {
                        "This location doesn’t support the system Trash.".into()
                    } else {
                        error.to_string()
                    }
                })
            }
            Err(reason) => {
                state.finish_trash_item(batch, position, TrashOutcome::Skipped)?;
                Err(reason.into())
            }
        };
        match result {
            Ok(()) => moved.push(item.file),
            Err(reason) if failures.len() < 3 => {
                failures.push(format!("{}: {reason}", item.file.filename))
            }
            Err(_) => {}
        }
    }

    let mut status = format!("Moved to Trash: {}", moved.len());
    let skipped = count - moved.len();
    if skipped > 0 {
        status.push_str(&format!("\nCouldn’t move: {skipped}"));
        for failure in &failures {
            status.push('\n');
            status.push_str(failure);
        }
        if skipped > failures.len() {
            status.push_str(&format!(
                "\nOther files skipped: {}",
                skipped - failures.len()
            ));
        }
    }
    Ok(Update::Removed(moved, status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk::test]
    #[ignore = "requires a GTK display"]
    fn confirmation_shows_the_file_count_and_defaults_to_cancel() {
        let single = confirmation_dialog(1);
        assert_eq!(single.message().as_str(), "Move 1 file to Trash?");
        let batch = confirmation_dialog(3);
        assert_eq!(batch.message().as_str(), "Move 3 files to Trash?");
        assert_eq!(batch.buttons(), ["Cancel", "Move to Trash"]);
        assert_eq!(batch.cancel_button(), 0);
        assert_eq!(batch.default_button(), 0);
    }

    #[test]
    #[ignore = "requires a disposable directory and an isolated XDG_DATA_HOME"]
    fn restores_from_system_trash_and_preserves_failed_batch_items() {
        use std::fs;
        use std::path::PathBuf;
        use std::process::Command;
        use unclutter_core::Keep;
        use unclutter_platform_linux::scan_folder;

        let fixture = PathBuf::from(std::env::var_os("UNCLUTTER_TRASH_TEST_ROOT").unwrap());
        let unsupported =
            PathBuf::from(std::env::var_os("UNCLUTTER_TRASH_TEST_UNSUPPORTED").unwrap());
        let data_home = gtk::glib::user_data_dir();
        assert_eq!(data_home, fixture.join("data"));
        assert_ne!(data_home, gtk::glib::home_dir().join(".local/share"));
        let source = fixture.join("source");
        fs::create_dir(&source).unwrap();
        let valid_name = format!("{}.txt", fixture.file_name().unwrap().to_str().unwrap());
        for name in [valid_name.as_str(), "changed.txt", "kept.txt"] {
            fs::write(source.join(name), "test file").unwrap();
        }

        let cancellable = gio::Cancellable::new();
        let unsupported_file = unsupported.join("unsupported.txt");
        fs::write(&unsupported_file, "outside Trash support").unwrap();
        let info = gio::File::for_path(&unsupported_file)
            .query_info(
                "access::can-trash",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                Some(&cancellable),
            )
            .unwrap();
        assert!(info.has_attribute("access::can-trash"));
        assert!(
            !info.boolean("access::can-trash"),
            "use a mount without Trash"
        );

        let mut scan = scan_folder(&source, &cancellable).unwrap();
        let mut unsupported_scan = scan_folder(&unsupported, &cancellable).unwrap();
        scan.files.append(&mut unsupported_scan.files);
        scan.trash_targets.extend(unsupported_scan.trash_targets);
        let database = fixture.join("state.sqlite3");
        let mut state = State::open(&database).unwrap();
        for path in [&source, &unsupported] {
            state
                .set_folder_enabled(path.as_os_str().as_bytes(), true)
                .unwrap();
        }
        let first_scan = now().unwrap();
        let review_days = state.settings().unwrap().review_days;
        state
            .review(
                scan.files
                    .iter()
                    .map(|file| FileObservation {
                        file: file.file.clone(),
                        created_at: file.created_at,
                    })
                    .collect(),
                first_scan,
                review_days,
            )
            .unwrap();
        let scan_time = first_scan + Duration::from_secs(31 * 86_400);
        let mut selected: Vec<_> = scan
            .files
            .into_iter()
            .map(|observation| {
                let file = observation.file.unwrap();
                let target = scan.trash_targets.remove(&file.key).unwrap();
                if file.filename == "kept.txt" {
                    state
                        .keep(std::slice::from_ref(&file), Keep::Permanent, scan_time)
                        .unwrap();
                }
                Selection {
                    file,
                    target: Some(target),
                }
            })
            .collect();
        // A backend rejection must leave the following eligible item actionable.
        selected.sort_by_key(|item| item.file.filename != "unsupported.txt");
        fs::write(source.join("changed.txt"), "edited after scanning").unwrap();

        let Update::Removed(moved, status) =
            trash_selection(&mut state, selected, scan_time, &cancellable).unwrap()
        else {
            panic!("expected a Trash batch result");
        };
        assert_eq!(moved.len(), 1, "{status}");
        assert_eq!(moved[0].filename, valid_name);
        assert!(status.contains("Couldn’t move: 3"), "{status}");
        assert!(
            status.contains("unsupported.txt: This location doesn’t support the system Trash."),
            "{status}"
        );
        assert_eq!(
            fs::read_to_string(&unsupported_file).unwrap(),
            "outside Trash support"
        );
        assert!(source.join("changed.txt").is_file());
        assert!(source.join("kept.txt").is_file());

        let original = source.join(&valid_name);
        let trashed = data_home.join("Trash/files").join(&valid_name);
        let info_path = data_home
            .join("Trash/info")
            .join(format!("{valid_name}.trashinfo"));
        assert!(!original.exists());
        assert_eq!(fs::read_to_string(&trashed).unwrap(), "test file");
        let info = fs::read_to_string(&info_path).unwrap();
        let encoded_path = info
            .lines()
            .find_map(|line| line.strip_prefix("Path="))
            .unwrap();
        let restored_path =
            gtk::glib::uri_unescape_string(encoded_path, gtk::glib::GStr::NONE).unwrap();
        assert_eq!(restored_path.as_str(), original.to_str().unwrap());
        let restore = Command::new("gio")
            .args(["trash", "--restore", &format!("trash:///{valid_name}")])
            .output()
            .unwrap();
        assert!(
            restore.status.success(),
            "{}",
            String::from_utf8_lossy(&restore.stderr)
        );
        assert_eq!(fs::read_to_string(&original).unwrap(), "test file");
        assert!(!trashed.exists());
        assert!(!info_path.exists());

        let restored_scan = scan_folder(&source, &cancellable).unwrap();
        let refreshed = state
            .review(restored_scan.files, scan_time, review_days)
            .unwrap();
        assert!(
            refreshed
                .files
                .iter()
                .any(|file| file.filename == valid_name)
        );
        assert!(
            !refreshed
                .files
                .iter()
                .any(|file| file.filename == "kept.txt")
        );

        let _lock = lock_trash(&database).unwrap();
        let batch = state
            .begin_trash_batch([b"handed-off".as_slice(), b"never-handed-off"])
            .unwrap();
        state.start_trash_item(batch, 0).unwrap();
        let mut reopened = State::open(&database).unwrap();
        assert!(recover(&database, &mut reopened).is_err());
        drop(_lock);
        drop(state);

        let notice = recover(&database, &mut reopened).unwrap().unwrap();
        assert!(notice.contains("Files with unknown outcomes: 1"));
        assert!(notice.contains("Files not attempted: 1"));
        assert!(recover(&database, &mut reopened).unwrap().is_none());
        assert!(original.is_file());
        assert!(source.join("changed.txt").is_file());
        assert!(source.join("kept.txt").is_file());
    }
}
