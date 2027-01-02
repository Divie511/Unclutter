use crate::{MAX_REQUEST_BYTES, VERSION};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::num::NonZeroU16;
use std::path::Path;
use unclutter_core::{MAX_DAYS, Settings, State};

#[cfg(windows)]
mod review;

const WINDOWS_LOCATOR: &[u8] = b"windows-utf16-v1\0";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<'a> {
    version: u32,
    #[serde(borrow)]
    command: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    ProtocolInfo,
    KnownFolders,
    ScanReview {
        database_path: String,
    },
    GetSettings {
        database_path: String,
    },
    SaveSettings {
        database_path: String,
        review_days: u16,
        keep_days: u16,
    },
    ListFolders {
        database_path: String,
    },
    SetFolderEnabled {
        database_path: String,
        path_utf16: Vec<u16>,
        enabled: bool,
    },
    RemoveFolder {
        database_path: String,
        path_utf16: Vec<u16>,
    },
}

#[derive(Debug)]
pub(super) struct Error {
    code: &'static str,
    message: String,
}

impl Error {
    pub(super) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(super) fn reply(self) -> Vec<u8> {
        json!({
            "version": VERSION,
            "ok": false,
            "error": { "code": self.code, "message": self.message },
        })
        .to_string()
        .into_bytes()
    }

    fn storage(error: impl std::fmt::Display) -> Self {
        Self::new("storage_error", error.to_string())
    }
}

pub(super) fn execute(input: &[u8]) -> Vec<u8> {
    match dispatch(input) {
        Ok(value) => json!({"version": VERSION, "ok": true, "result": value})
            .to_string()
            .into_bytes(),
        Err(error) => error.reply(),
    }
}

fn dispatch(input: &[u8]) -> Result<Value, Error> {
    let envelope: Envelope<'_> = serde_json::from_slice(input)
        .map_err(|error| Error::new("invalid_request", error.to_string()))?;
    if envelope.version != VERSION {
        return Err(Error::new(
            "unsupported_version",
            "Expected command version 1.",
        ));
    }
    let command = serde_json::from_str(envelope.command.get())
        .map_err(|error| Error::new("invalid_request", error.to_string()))?;
    match command {
        Command::ProtocolInfo => Ok(json!({
            "abi_version": VERSION,
            "max_request_bytes": MAX_REQUEST_BYTES,
        })),
        Command::KnownFolders => known_folders(),
        Command::ScanReview { database_path } => scan_review(&database_path),
        Command::GetSettings { database_path } => {
            let settings = open(&database_path)?.settings().map_err(Error::storage)?;
            Ok(json!({
                "review_days": settings.review_days.get(),
                "keep_days": settings.keep_days.get(),
            }))
        }
        Command::SaveSettings {
            database_path,
            review_days,
            keep_days,
        } => {
            let settings = Settings {
                review_days: days(review_days)?,
                keep_days: days(keep_days)?,
            };
            open(&database_path)?
                .save_settings(&settings)
                .map_err(Error::storage)?;
            Ok(json!(null))
        }
        Command::ListFolders { database_path } => {
            let folders = open(&database_path)?.folders().map_err(Error::storage)?;
            Ok(Value::Array(folders.into_iter().filter_map(|folder| {
                let path_utf16 = decode_locator(&folder.path)?;
                Some(json!({ "path_utf16": path_utf16, "label": folder.label, "enabled": folder.enabled }))
            }).collect()))
        }
        Command::SetFolderEnabled {
            database_path,
            path_utf16,
            enabled,
        } => {
            let locator = encode_locator(&path_utf16)?;
            open(&database_path)?
                .set_folder_enabled(&locator, enabled)
                .map_err(Error::storage)?;
            Ok(json!(null))
        }
        Command::RemoveFolder {
            database_path,
            path_utf16,
        } => {
            let locator = encode_locator(&path_utf16)?;
            open(&database_path)?
                .remove_folder(&locator)
                .map_err(Error::storage)?;
            Ok(json!(null))
        }
    }
}

fn open(database_path: &str) -> Result<State, Error> {
    let path = Path::new(database_path);
    if !path.is_absolute() || database_path.contains('\0') {
        return Err(Error::new(
            "invalid_database_path",
            "Provide an absolute local database path.",
        ));
    }
    State::open(path).map_err(Error::storage)
}

fn days(value: u16) -> Result<NonZeroU16, Error> {
    NonZeroU16::new(value)
        .filter(|_| value <= MAX_DAYS)
        .ok_or_else(|| {
            Error::new(
                "invalid_days",
                format!("Days must be between 1 and {MAX_DAYS}."),
            )
        })
}

fn encode_locator(units: &[u16]) -> Result<Vec<u8>, Error> {
    if !valid_locator(units) {
        return Err(Error::new(
            "invalid_folder_path",
            "Provide an absolute Windows folder path as UTF-16 without NUL.",
        ));
    }
    let mut locator = WINDOWS_LOCATOR.to_vec();
    locator.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
    Ok(locator)
}

fn valid_locator(units: &[u16]) -> bool {
    if units.is_empty() || units.len() > 32_767 || units.contains(&0) {
        return false;
    }
    // Linux hosts exercise the byte encoding in tests. Windows also verifies
    // that the locator has a native absolute path prefix.
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        if !Path::new(&std::ffi::OsString::from_wide(units)).is_absolute() {
            return false;
        }
    }
    true
}

fn decode_locator(locator: &[u8]) -> Option<Vec<u16>> {
    let locator = locator.strip_prefix(WINDOWS_LOCATOR)?;
    let (units, remainder) = locator.as_chunks::<2>();
    remainder
        .is_empty()
        .then(|| units.iter().map(|unit| u16::from_le_bytes(*unit)).collect())
}

#[cfg(windows)]
fn scan_review(database_path: &str) -> Result<Value, Error> {
    review::scan(&mut open(database_path)?)
}

#[cfg(not(windows))]
fn scan_review(_database_path: &str) -> Result<Value, Error> {
    Err(Error::new(
        "unsupported_platform",
        "Windows file scanning requires Windows.",
    ))
}

#[cfg(windows)]
fn known_folders() -> Result<Value, Error> {
    use std::os::windows::ffi::OsStrExt;
    use unclutter_platform_windows::{KnownFolder, known_folder};

    let folders = [
        ("downloads", KnownFolder::Downloads),
        ("screenshots", KnownFolder::Screenshots),
    ];
    Ok(Value::Array(
        folders
            .into_iter()
            .map(|(id, folder)| match known_folder(folder) {
                Ok(path) => json!({
                    "id": id,
                    "path_utf16": path.as_os_str().encode_wide().collect::<Vec<_>>(),
                }),
                Err(code) => json!({ "id": id, "hresult": code }),
            })
            .collect(),
    ))
}

#[cfg(not(windows))]
fn known_folders() -> Result<Value, Error> {
    Err(Error::new(
        "unsupported_platform",
        "Known folders require Windows.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn settings_and_folder_commands_round_trip_through_sqlite() {
        let dir = TestDirectory::new();
        let database_path = dir.0.join("state.sqlite3");
        let request = |fields: Value| {
            let mut command = fields.as_object().unwrap().clone();
            command.insert("database_path".into(), json!(database_path));
            let input = json!({"version":1,"command":command}).to_string();
            serde_json::from_slice::<Value>(&execute(input.as_bytes())).unwrap()
        };

        assert_eq!(
            request(json!({"type":"get_settings"}))["result"]["review_days"],
            30
        );
        assert_eq!(
            request(json!({"type":"save_settings","review_days":0,"keep_days":4}))["error"]["code"],
            "invalid_days"
        );
        assert_eq!(
            request(json!({"type":"save_settings","review_days":14,"keep_days":4}))["ok"],
            true
        );
        assert_eq!(
            request(json!({"type":"get_settings"}))["result"],
            json!({"review_days":14,"keep_days":4})
        );

        let mut units: Vec<_> = r"C:\Users\Downloads\".encode_utf16().collect();
        units.push(0xd800);
        assert_eq!(
            request(json!({"type":"set_folder_enabled","path_utf16":units,"enabled":true}))["ok"],
            true
        );
        State::open(&database_path)
            .unwrap()
            .set_folder_enabled(b"/linux-folder", true)
            .unwrap();
        assert_eq!(
            request(json!({"type":"list_folders"}))["result"],
            json!([
                {"path_utf16":units,"label":null,"enabled":true}
            ])
        );
        assert_eq!(
            request(json!({"type":"remove_folder","path_utf16":units}))["ok"],
            true
        );
        assert_eq!(request(json!({"type":"list_folders"}))["result"], json!([]));
    }

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir =
                std::env::temp_dir().join(format!("unclutter-ffi-{}-{now}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
