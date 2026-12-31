use gio::prelude::*;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;
use unclutter_core::{FileObservation, ReviewFile};

pub struct FolderScan {
    pub files: Vec<FileObservation>,
    pub interrupted: Option<gio::glib::Error>,
}

pub fn scan_folder(
    folder: &Path,
    cancellable: &gio::Cancellable,
) -> Result<FolderScan, gio::glib::Error> {
    let root = gio::File::for_path(folder);
    let children = root.enumerate_children(
        concat!(
            "standard::type,standard::name,standard::display-name,standard::is-hidden,",
            "standard::is-symlink,standard::size,time::created,time::created-usec,",
            "time::changed,time::changed-nsec,time::changed-usec,",
            "unix::device,unix::inode,unix::nlink"
        ),
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        Some(cancellable),
    )?;

    let mut files = Vec::new();
    loop {
        let info = match children.next_file(Some(cancellable)) {
            Ok(Some(info)) => info,
            Ok(None) => break,
            Err(error) => {
                return Ok(FolderScan {
                    files,
                    interrupted: Some(error),
                });
            }
        };

        let name = info.name();
        let in_progress = name.extension().is_some_and(|extension| {
            ["crdownload", "part", "download"]
                .iter()
                .any(|suffix| extension.eq_ignore_ascii_case(suffix))
        });
        if info.file_type() != gio::FileType::Regular
            || info.is_symlink()
            || info.is_hidden()
            || in_progress
            || (info.has_attribute("unix::nlink") && info.attribute_uint32("unix::nlink") > 1)
        {
            continue;
        }

        let created_at = info.creation_date_time().and_then(|date| {
            let seconds = u64::try_from(date.to_unix()).ok()?;
            Some(Duration::new(seconds, date.microsecond() as u32 * 1_000))
        });

        let file = file_key(&info, folder, &name, created_at).map(|key| ReviewFile {
            key,
            filename: info.display_name().into(),
        });
        files.push(FileObservation { file, created_at });
    }

    Ok(FolderScan {
        files,
        interrupted: None,
    })
}

fn file_key(
    info: &gio::FileInfo,
    folder: &Path,
    name: &Path,
    created_at: Option<Duration>,
) -> Option<Vec<u8>> {
    if !info.has_attribute("unix::device") || !info.has_attribute("unix::inode") {
        return None;
    }

    let mut key = b"linux-v1".to_vec();
    key.extend(info.attribute_uint32("unix::device").to_be_bytes());
    key.extend(info.attribute_uint64("unix::inode").to_be_bytes());
    if let Some(created_at) = created_at {
        key.push(1);
        key.extend(created_at.as_secs().to_be_bytes());
        key.extend(created_at.subsec_nanos().to_be_bytes());
    } else {
        // A path-bound key without birth time must change when its metadata changes.
        if !info.has_attribute("time::changed") || !info.has_attribute("standard::size") {
            return None;
        }
        let changed_nanos = if info.has_attribute("time::changed-nsec") {
            info.attribute_uint32("time::changed-nsec")
        } else if info.has_attribute("time::changed-usec") {
            info.attribute_uint32("time::changed-usec")
                .checked_mul(1_000)?
        } else {
            return None;
        };
        key.push(2);
        key.extend(info.attribute_uint64("time::changed").to_be_bytes());
        key.extend(changed_nanos.to_be_bytes());
        key.extend(info.size().to_be_bytes());
        key.extend(folder.join(name).as_os_str().as_bytes());
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn scans_only_eligible_file_types_in_the_selected_directory() {
        let path = gio::glib::mkdtemp(std::env::temp_dir().join("unclutter-test-XXXXXX")).unwrap();
        let folder = TestFolder(path);
        let regular = folder.0.join("résumé.pdf");
        fs::write(&regular, []).unwrap();
        fs::write(folder.0.join(".hidden"), []).unwrap();
        fs::write(folder.0.join("download.CRDOWNLOAD"), []).unwrap();
        symlink(&regular, folder.0.join("symlink")).unwrap();
        let linked = folder.0.join("linked");
        fs::write(&linked, []).unwrap();
        fs::hard_link(&linked, folder.0.join("other-link")).unwrap();
        let child = folder.0.join("child");
        fs::create_dir(&child).unwrap();
        fs::write(child.join("nested"), []).unwrap();

        let scan = scan_folder(&folder.0, &gio::Cancellable::new()).unwrap();
        assert!(scan.interrupted.is_none());
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].file.as_ref().unwrap().filename, "résumé.pdf");
    }

    #[test]
    fn reopens_saved_settings_and_keep_decisions_for_scanned_files() {
        use unclutter_core::{Keep, State};

        let path = gio::glib::mkdtemp(std::env::temp_dir().join("unclutter-test-XXXXXX")).unwrap();
        let folder = TestFolder(path);
        let downloads = folder.0.join("downloads");
        fs::create_dir(&downloads).unwrap();
        fs::write(downloads.join("file.txt"), []).unwrap();
        let mut scan = scan_folder(&downloads, &gio::Cancellable::new()).unwrap();
        let observation = scan.files.pop().unwrap();
        let file = observation.file.unwrap();
        let database = folder.0.join("state.sqlite3");
        {
            let mut state = State::open(&database).unwrap();
            state
                .set_folder_enabled(downloads.as_os_str().as_bytes(), true)
                .unwrap();
            state
                .keep(std::slice::from_ref(&file), Keep::Permanent, Duration::ZERO)
                .unwrap();
        }

        let mut state = State::open(&database).unwrap();
        let folders = state.folders().unwrap();
        assert_eq!(folders[0].path, downloads.as_os_str().as_bytes());
        assert!(folders[0].enabled);
        assert_eq!(state.kept_files(Duration::ZERO).unwrap(), [(file, None)]);

        // Birth-time keys survive a same-filesystem rename. The fallback key
        // deliberately requires the original path and unchanged metadata.
        fs::rename(downloads.join("file.txt"), downloads.join("renamed.txt")).unwrap();
        let scan = scan_folder(&downloads, &gio::Cancellable::new()).unwrap();
        let cutoff = Duration::from_secs(100 * 86_400);
        let scan_time = observation.created_at.unwrap_or_default() + cutoff;
        let queue = state
            .review(scan.files, scan_time, state.settings().unwrap().review_days)
            .unwrap();
        assert!(queue.files.is_empty());
    }

    struct TestFolder(std::path::PathBuf);

    impl Drop for TestFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
