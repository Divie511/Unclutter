use super::{ReviewView, Update, now, run_job, selected_rows, update_controls};
use crate::rows::QueueRow;
use adw::prelude::*;
use std::collections::HashSet;
use std::os::unix::ffi::OsStrExt;
use std::rc::Rc;
use std::time::Duration;
use unclutter_core::{FileObservation, ReviewFile, State, StateResult};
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
            run_job(
                &view,
                "Moving files to Trash…",
                move |state, cancellable| trash_selection(state, selected, now()?, cancellable),
            );
        } else {
            update_controls(&view);
        }
    });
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
    for item in selected {
        if cancellable.is_cancelled() {
            break;
        }
        let result = match item.target {
            None => Err("Trash could not be verified for this file.".into()),
            Some(target) if !enabled.contains(target.folder().as_os_str().as_bytes()) => {
                Err("The folder is no longer checked.".into())
            }
            Some(_) if !eligible.contains(&item.file.key) => {
                Err("The file is no longer in the review queue.".into())
            }
            Some(target) => target
                .move_to_trash(cancellable)
                .map_err(|error| error.to_string()),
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
    fn moves_only_eligible_unchanged_files_into_system_trash() {
        use std::fs;
        use std::path::PathBuf;
        use unclutter_core::Keep;
        use unclutter_platform_linux::scan_folder;

        let fixture = PathBuf::from(std::env::var_os("UNCLUTTER_TRASH_TEST_ROOT").unwrap());
        let data_home = gtk::glib::user_data_dir();
        assert_eq!(data_home, fixture.join("data"));
        assert_ne!(data_home, gtk::glib::home_dir().join(".local/share"));
        let source = fixture.join("source");
        fs::create_dir(&source).unwrap();
        for name in ["valid.txt", "changed.txt", "kept.txt"] {
            fs::write(source.join(name), "test file").unwrap();
        }

        let cancellable = gio::Cancellable::new();
        let mut scan = scan_folder(&source, &cancellable).unwrap();
        let mut state = State::open(&fixture.join("state.sqlite3")).unwrap();
        state
            .set_folder_enabled(source.as_os_str().as_bytes(), true)
            .unwrap();
        let scan_time = now().unwrap() + Duration::from_secs(31 * 86_400);
        let selected: Vec<_> = scan
            .files
            .into_iter()
            .map(|observation| {
                let file = observation.file.unwrap();
                let target = scan.trash_targets.remove(&file.key).unwrap();
                assert!(
                    target.created_at().is_some(),
                    "fixture filesystem must support creation time"
                );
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
        fs::write(source.join("changed.txt"), "edited after scanning").unwrap();

        let Update::Removed(moved, status) =
            trash_selection(&mut state, selected, scan_time, &cancellable).unwrap()
        else {
            panic!("expected a Trash batch result");
        };
        assert_eq!(moved.len(), 1, "{status}");
        assert_eq!(moved[0].filename, "valid.txt");
        assert!(status.contains("Couldn’t move: 2"));
        assert!(source.join("changed.txt").is_file());
        assert!(source.join("kept.txt").is_file());

        let trashed = data_home.join("Trash/files/valid.txt");
        assert!(!source.join("valid.txt").exists());
        assert_eq!(fs::read_to_string(&trashed).unwrap(), "test file");
        let info = fs::read_to_string(data_home.join("Trash/info/valid.txt.trashinfo")).unwrap();
        let encoded_path = info
            .lines()
            .find_map(|line| line.strip_prefix("Path="))
            .unwrap();
        let restored_path =
            gtk::glib::uri_unescape_string(encoded_path, gtk::glib::GStr::NONE).unwrap();
        assert_eq!(
            restored_path.as_str(),
            source.join("valid.txt").to_str().unwrap()
        );
        fs::rename(trashed, source.join("valid.txt")).unwrap();
        assert_eq!(
            fs::read_to_string(source.join("valid.txt")).unwrap(),
            "test file"
        );
    }
}
