use crate::identity::Identity;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::Duration;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_BASIC_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileBasicInfo, FileIdInfo,
    FileStandardInfo, GetFileInformationByHandleEx,
};

const UNSUPPORTED_ATTRIBUTES: u32 = FILE_ATTRIBUTE_DEVICE
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    | FILE_ATTRIBUTE_REPARSE_POINT;

const ENTRY_EXCLUSIONS: u32 = UNSUPPORTED_ATTRIBUTES
    | FILE_ATTRIBUTE_DIRECTORY
    | FILE_ATTRIBUTE_HIDDEN
    | FILE_ATTRIBUTE_SYSTEM;

pub struct ScannedFile {
    pub key: Vec<u8>,
    pub filename: String,
    pub created_at: Option<Duration>,
}

#[derive(Default)]
pub struct FolderScan {
    pub files: Vec<ScannedFile>,
    pub skipped: usize,
    pub failed: usize,
    pub first_error: Option<io::Error>,
}

impl FolderScan {
    fn record_error(&mut self, error: io::Error) {
        self.failed += 1;
        if self.first_error.is_none() {
            self.first_error = Some(error);
        }
    }
}

/// Scans one selected directory without reading file contents or recursing.
pub fn scan_folder(path: &Path) -> io::Result<FolderScan> {
    // Keep the directory open without delete sharing while the path is in use.
    let (root, identity) = open_directory(path)?;
    let mut scan = FolderScan::default();
    for entry in fs::read_dir(path)? {
        match entry.and_then(|entry| {
            let name = entry.file_name();
            let attributes = entry.metadata()?.file_attributes();
            if attributes & FILE_ATTRIBUTE_RECALL_ON_OPEN != 0 || !reviewable(attributes, &name) {
                return Ok(None);
            }
            inspect_file(&entry.path(), &name)
        }) {
            Ok(Some(file)) => scan.files.push(file),
            Ok(None) => scan.skipped += 1,
            Err(error) => scan.record_error(error),
        }
    }
    if open_directory(path)?.1 != identity {
        return Err(io::Error::other(
            "The folder changed while it was being scanned.",
        ));
    }
    drop(root);
    Ok(scan)
}

fn open_directory(path: &Path) -> io::Result<(File, Identity)> {
    let file = open_attributes(path, true)?;
    let basic: FILE_BASIC_INFO = unsafe { query(&file, FileBasicInfo)? };
    if basic.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || basic.FileAttributes & UNSUPPORTED_ATTRIBUTES != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Select a directory with local, directly accessible entries.",
        ));
    }
    let identity = file_identity(&file, basic.CreationTime)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "The folder has no verifiable file identity.",
        )
    })?;
    Ok((file, identity))
}

fn inspect_file(path: &Path, name: &OsStr) -> io::Result<Option<ScannedFile>> {
    let file = open_attributes(path, false)?;
    let basic: FILE_BASIC_INFO = unsafe { query(&file, FileBasicInfo)? };
    let standard: FILE_STANDARD_INFO = unsafe { query(&file, FileStandardInfo)? };
    // Recheck using the same handle as the identity query. Enumeration
    // attributes can be stale by the time a child is opened.
    if !reviewable(basic.FileAttributes, name)
        || standard.Directory
        || standard.DeletePending
        || standard.NumberOfLinks != 1
    {
        return Ok(None);
    }
    Ok(
        file_identity(&file, basic.CreationTime)?.map(|identity| ScannedFile {
            key: identity.key(),
            filename: name.to_string_lossy().into_owned(),
            created_at: identity.created_at(),
        }),
    )
}

fn reviewable(attributes: u32, name: &OsStr) -> bool {
    attributes & ENTRY_EXCLUSIONS == 0
        && !Path::new(name).extension().is_some_and(|extension| {
            ["crdownload", "part", "download"]
                .iter()
                .any(|suffix| extension.eq_ignore_ascii_case(suffix))
        })
}

fn open_attributes(path: &Path, directory: bool) -> io::Result<File> {
    let mut flags = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL;
    let mut share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    if directory {
        flags |= FILE_FLAG_BACKUP_SEMANTICS;
    } else {
        share |= FILE_SHARE_DELETE;
    }
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(share)
        .custom_flags(flags)
        .open(path)
}

fn file_identity(file: &File, creation_ticks: i64) -> io::Result<Option<Identity>> {
    let id: FILE_ID_INFO = unsafe { query(file, FileIdInfo)? };
    Ok(Identity::new(
        id.VolumeSerialNumber,
        id.FileId.Identifier,
        creation_ticks,
    ))
}

/// The class must write the documented layout of T on a successful call.
unsafe fn query<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS) -> io::Result<T> {
    let mut info = MaybeUninit::<T>::zeroed();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            class,
            info.as_mut_ptr().cast(),
            size_of::<T>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { info.assume_init() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn scans_direct_files_and_tracks_renames_without_matching_replacements() {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("unclutter-scan-{}-{time}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let fixture = Fixture(path);
        let path = &fixture.0;
        fs::write(path.join("original.txt"), b"original").unwrap();
        fs::write(path.join("incomplete.CRDOWNLOAD"), b"").unwrap();
        fs::create_dir(path.join("child")).unwrap();
        fs::write(path.join("child").join("nested.txt"), b"").unwrap();
        fs::write(path.join("linked.txt"), b"links").unwrap();
        fs::hard_link(path.join("linked.txt"), path.join("other-link.txt")).unwrap();

        let initial = scan_folder(path).unwrap();
        assert_eq!(initial.failed, 0);
        assert_eq!(initial.files.len(), 1);
        assert_eq!(initial.files[0].filename, "original.txt");
        let original_key = &initial.files[0].key;
        fs::rename(path.join("original.txt"), path.join("renamed.txt")).unwrap();
        fs::write(path.join("original.txt"), b"replacement").unwrap();

        let next = scan_folder(path).unwrap();
        assert_eq!(next.failed, 0);
        assert_eq!(next.files.len(), 2);
        assert!(
            next.files
                .iter()
                .any(|file| file.filename == "renamed.txt" && file.key == *original_key)
        );
        assert!(
            next.files
                .iter()
                .any(|file| file.filename == "original.txt" && file.key != *original_key)
        );
    }

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
