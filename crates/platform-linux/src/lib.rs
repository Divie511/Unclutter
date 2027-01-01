use gio::prelude::*;
use std::collections::HashMap;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use unclutter_core::{FileObservation, ReviewFile};

const FILE_ATTRIBUTES: &str = concat!(
    "standard::type,standard::name,standard::display-name,standard::is-hidden,",
    "standard::is-symlink,standard::size,time::created,time::created-usec,",
    "time::changed,time::changed-nsec,time::changed-usec,",
    "unix::device,unix::inode,unix::nlink",
);

pub struct FolderScan {
    pub files: Vec<FileObservation>,
    pub subfolders: Vec<PathBuf>,
    pub trash_targets: HashMap<Vec<u8>, TrashTarget>,
    pub interrupted: Option<gio::glib::Error>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FolderIdentity {
    device: u64,
    inode: u64,
    created_at: Option<SystemTime>,
}

impl FolderIdentity {
    fn read(path: &Path) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        metadata.is_dir().then(|| Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            created_at: metadata.created().ok(),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileStamp {
    changed_at: (u64, u32),
    size: i64,
}

impl FileStamp {
    fn read(info: &gio::FileInfo) -> Option<Self> {
        if !info.has_attribute("standard::size")
            || !info.has_attribute("unix::nlink")
            || info.attribute_uint32("unix::nlink") != 1
        {
            return None;
        }
        Some(Self {
            changed_at: change_time(info)?,
            size: info.size(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct TrashTarget {
    folder: PathBuf,
    name: PathBuf,
    parent: FolderIdentity,
    key: Vec<u8>,
    stamp: FileStamp,
    created_at: Option<Duration>,
}

impl TrashTarget {
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn created_at(&self) -> Option<Duration> {
        self.created_at
    }

    pub fn move_to_trash(&self, cancellable: &gio::Cancellable) -> Result<(), gio::glib::Error> {
        let changed = || {
            gio::glib::Error::new(
                gio::IOErrorEnum::Failed,
                "The file or its folder changed after the scan. Refresh to review it again.",
            )
        };

        let file = gio::File::for_path(self.folder.join(&self.name));
        let info = file.query_info(
            FILE_ATTRIBUTES,
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            Some(cancellable),
        )?;
        if !reviewable_file(&info, &self.name)
            || file_key(&info, &self.folder, &self.name, creation_time(&info)).as_ref()
                != Some(&self.key)
            || FileStamp::read(&info) != Some(self.stamp)
            || FolderIdentity::read(&self.folder) != Some(self.parent)
        {
            return Err(changed());
        }

        // GIO trashes by path. Keep the identity checks next to the call.
        file.trash(Some(cancellable))
    }
}

pub fn scan_folder(
    folder: &Path,
    cancellable: &gio::Cancellable,
) -> Result<FolderScan, gio::glib::Error> {
    let parent = FolderIdentity::read(folder);
    let root = gio::File::for_path(folder);
    let children = root.enumerate_children(
        FILE_ATTRIBUTES,
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        Some(cancellable),
    )?;

    let mut scan = FolderScan {
        files: Vec::new(),
        subfolders: Vec::new(),
        trash_targets: HashMap::new(),
        interrupted: None,
    };
    loop {
        let info = match children.next_file(Some(cancellable)) {
            Ok(Some(info)) => info,
            Ok(None) => break,
            Err(error) => {
                scan.interrupted = Some(error);
                break;
            }
        };

        let name = info.name();
        if name.file_name() == Some(name.as_os_str())
            && info.file_type() == gio::FileType::Directory
            && !info.is_symlink()
            && !info.is_hidden()
        {
            scan.subfolders.push(folder.join(&name));
        }
        if !reviewable_file(&info, &name) {
            continue;
        }

        let created_at = creation_time(&info);
        let file = file_key(&info, folder, &name, created_at).map(|key| {
            if let (Some(parent), Some(stamp)) = (parent, FileStamp::read(&info)) {
                scan.trash_targets.insert(
                    key.clone(),
                    TrashTarget {
                        folder: folder.to_owned(),
                        name,
                        parent,
                        key: key.clone(),
                        stamp,
                        created_at,
                    },
                );
            }
            ReviewFile {
                key,
                filename: info.display_name().into(),
                folder: Some(folder.as_os_str().as_bytes().to_vec()),
            }
        });
        scan.files.push(FileObservation { file, created_at });
    }

    Ok(scan)
}

fn reviewable_file(info: &gio::FileInfo, name: &Path) -> bool {
    let in_progress = name.extension().is_some_and(|extension| {
        ["crdownload", "part", "download"]
            .iter()
            .any(|suffix| extension.eq_ignore_ascii_case(suffix))
    });
    name.file_name() == Some(name.as_os_str())
        && info.file_type() == gio::FileType::Regular
        && !info.is_symlink()
        && !info.is_hidden()
        && !in_progress
        && (!info.has_attribute("unix::nlink") || info.attribute_uint32("unix::nlink") == 1)
}

fn creation_time(info: &gio::FileInfo) -> Option<Duration> {
    let date = info.creation_date_time()?;
    let seconds = u64::try_from(date.to_unix()).ok()?;
    Some(Duration::new(seconds, date.microsecond() as u32 * 1_000))
}

fn change_time(info: &gio::FileInfo) -> Option<(u64, u32)> {
    if !info.has_attribute("time::changed") {
        return None;
    }
    let nanos = if info.has_attribute("time::changed-nsec") {
        info.attribute_uint32("time::changed-nsec")
    } else if info.has_attribute("time::changed-usec") {
        info.attribute_uint32("time::changed-usec")
            .checked_mul(1_000)?
    } else {
        return None;
    };
    Some((info.attribute_uint64("time::changed"), nanos))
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
        if !info.has_attribute("standard::size") {
            return None;
        }
        let (changed_seconds, changed_nanos) = change_time(info)?;
        key.push(2);
        key.extend(changed_seconds.to_be_bytes());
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
        fs::create_dir(child.join("grandchild")).unwrap();
        fs::create_dir(folder.0.join(".hidden-child")).unwrap();
        symlink(&child, folder.0.join("child-link")).unwrap();

        let scan = scan_folder(&folder.0, &gio::Cancellable::new()).unwrap();
        assert!(scan.interrupted.is_none());
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].file.as_ref().unwrap().filename, "résumé.pdf");
        assert_eq!(scan.subfolders, [child]);
    }

    #[test]
    fn refuses_to_trash_replaced_or_modified_files() {
        let path = gio::glib::mkdtemp(std::env::temp_dir().join("unclutter-test-XXXXXX")).unwrap();
        let folder = TestFolder(path);
        let replaced = folder.0.join("replaced.txt");
        let modified = folder.0.join("modified.txt");
        fs::write(&replaced, "original").unwrap();
        fs::write(&modified, "original").unwrap();

        let cancellable = gio::Cancellable::new();
        let scan = scan_folder(&folder.0, &cancellable).unwrap();
        assert_eq!(scan.trash_targets.len(), 2);
        fs::rename(&replaced, folder.0.join("old.txt")).unwrap();
        fs::write(&replaced, "replacement").unwrap();
        fs::write(&modified, "modified content").unwrap();

        for target in scan.trash_targets.values() {
            assert!(target.move_to_trash(&cancellable).is_err());
        }
        assert_eq!(fs::read_to_string(replaced).unwrap(), "replacement");
        assert_eq!(fs::read_to_string(modified).unwrap(), "modified content");
    }

    #[test]
    fn reopens_saved_settings_and_keep_decisions_for_scanned_files() {
        use unclutter_core::{Keep, KeptFile, State};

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
        assert_eq!(
            state.kept_files(Duration::ZERO).unwrap(),
            [KeptFile {
                file,
                expiry: None,
                keep_days: None
            }]
        );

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
