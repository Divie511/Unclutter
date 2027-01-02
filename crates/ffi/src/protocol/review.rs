use super::{Error, decode_locator, valid_locator};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use unclutter_core::{FileObservation, ReviewFile, State};
use unclutter_platform_windows::scan_folder;

pub(super) fn scan(state: &mut State) -> Result<Value, Error> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| {
        Error::new(
            "invalid_clock",
            "The system clock is before the Unix epoch.",
        )
    })?;
    scan_at(state, now)
}

fn scan_at(state: &mut State, now: Duration) -> Result<Value, Error> {
    let settings = state.settings().map_err(Error::storage)?;
    let mut observations = Vec::new();
    let mut issues = Vec::new();
    let mut enabled_folders = 0;
    let mut skipped_entries = 0;
    for folder in state.folders().map_err(Error::storage)? {
        let Some(units) = decode_locator(&folder.path).filter(|units| valid_locator(units)) else {
            continue;
        };
        if !folder.enabled {
            continue;
        }
        enabled_folders += 1;
        let path = PathBuf::from(OsString::from_wide(&units));
        match scan_folder(&path) {
            Ok(scan) => {
                skipped_entries += scan.skipped;
                if let Some(error) = scan.first_error {
                    issues.push(json!({
                        "folder": path.to_string_lossy(),
                        "message": error.to_string(),
                        "failed_entries": scan.failed,
                    }));
                }
                observations.extend(scan.files.into_iter().map(|file| FileObservation {
                    created_at: file.created_at,
                    file: Some(ReviewFile {
                        key: file.key,
                        filename: file.filename,
                        folder: Some(folder.path.clone()),
                    }),
                }));
            }
            Err(error) => issues.push(json!({
                "folder": path.to_string_lossy(),
                "message": error.to_string(),
                "failed_entries": null,
            })),
        }
    }

    let queue = state
        .review(observations, now, settings.review_days)
        .map_err(Error::storage)?;
    let files: Vec<_> = queue
        .files
        .into_iter()
        .map(|file| {
            let folder = file
                .folder
                .as_deref()
                .and_then(decode_locator)
                .map(|units| String::from_utf16_lossy(&units))
                .unwrap_or_default();
            json!({"filename": file.filename, "folder": folder})
        })
        .collect();
    Ok(json!({
        "files": files,
        "enabled_folders": enabled_folders,
        "review_days": settings.review_days.get(),
        "skipped_entries": skipped_entries,
        "issues": issues,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::encode_locator;
    use std::fs;
    use std::os::windows::ffi::OsStrExt;

    #[test]
    fn returns_queue_rows_and_reports_a_missing_saved_folder() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "unclutter-review-{}-{}",
            std::process::id(),
            now.as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        let fixture = Fixture(path);
        let source = fixture.0.join("source");
        let missing = fixture.0.join("missing");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("résumé.txt"), b"fixture").unwrap();
        let mut state = State::open(&fixture.0.join("state.sqlite3")).unwrap();
        for folder in [&source, &missing] {
            let units: Vec<_> = folder.as_os_str().encode_wide().collect();
            state
                .set_folder_enabled(&encode_locator(&units).unwrap(), true)
                .unwrap();
        }
        let first = scan_at(&mut state, now).unwrap();
        assert_eq!(first["files"], json!([]));
        let result = scan_at(&mut state, now + Duration::from_secs(31 * 86_400)).unwrap();
        assert_eq!(result["enabled_folders"], 2);
        assert_eq!(
            result["files"],
            json!([{
                "filename": "résumé.txt", "folder": source.to_string_lossy(),
            }])
        );
        assert_eq!(result["issues"].as_array().unwrap().len(), 1);
        assert_eq!(
            result["issues"][0]["folder"],
            missing.to_string_lossy().as_ref()
        );
        assert_eq!(result["issues"][0]["failed_entries"], Value::Null);
    }

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
