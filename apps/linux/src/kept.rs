use crate::{
    Update,
    file_types::{self, FileType},
    rows::QueueRow,
};
use adw::prelude::*;
use gtk::glib;
use std::collections::HashSet;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;
use unclutter_core::{KeptFile, State, StateResult};

#[derive(Clone, Copy, Default)]
enum KeepKind {
    #[default]
    All,
    Temporary,
    Permanent,
}

const KEEP_KINDS: &[(KeepKind, &str)] = &[
    (KeepKind::All, "All keeps"),
    (KeepKind::Temporary, "Temporary"),
    (KeepKind::Permanent, "Permanent"),
];

#[derive(Clone, Copy, Default)]
pub struct Filters {
    file_type: FileType,
    kind: KeepKind,
}

impl Filters {
    fn matches(self, kept: &KeptFile) -> bool {
        let matches_kind = match self.kind {
            KeepKind::All => true,
            KeepKind::Temporary => kept.expiry.is_some(),
            KeepKind::Permanent => kept.expiry.is_none(),
        };
        matches_kind && self.file_type.matches(&kept.file.filename)
    }

    #[cfg(test)]
    fn is_active(self) -> bool {
        self.file_type != FileType::All || !matches!(self.kind, KeepKind::All)
    }
}

pub struct FilterControls {
    pub bar: gtk::Box,
    file_type: gtk::DropDown,
    kind: gtk::DropDown,
}

impl FilterControls {
    pub fn new() -> Self {
        let file_type = file_types::dropdown();
        let kind = gtk::DropDown::from_strings(
            &KEEP_KINDS
                .iter()
                .map(|(_, label)| *label)
                .collect::<Vec<_>>(),
        );
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        for (label, dropdown) in [("_File type", &file_type), ("_Keep duration", &kind)] {
            let label = gtk::Label::builder()
                .label(label)
                .use_underline(true)
                .mnemonic_widget(dropdown)
                .build();
            bar.append(&label);
            bar.append(dropdown);
        }
        Self {
            bar,
            file_type,
            kind,
        }
    }

    pub fn selected(&self) -> Filters {
        Filters {
            file_type: file_types::selected(&self.file_type),
            kind: KEEP_KINDS
                .get(self.kind.selected() as usize)
                .map(|&(value, _)| value)
                .unwrap_or_default(),
        }
    }

    pub fn connect_changed(&self, changed: impl Fn() + Clone + 'static) {
        for dropdown in [&self.file_type, &self.kind] {
            let changed = changed.clone();
            dropdown.connect_selected_notify(move |_| changed());
        }
    }
}

fn keep_status(expiry: Option<Duration>, now: Duration) -> String {
    let Some(expiry) = expiry else {
        return "Kept permanently".into();
    };

    const DAY: u64 = 86_400;
    let remaining = expiry.saturating_sub(now);
    let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
    let time_left = match remaining.as_secs() {
        ..DAY => "Less than a day left".into(),
        DAY if seconds == DAY => "1 day left".into(),
        _ => format!("{} days left", seconds.div_ceil(DAY)),
    };

    let date = glib::DateTime::from_unix_local(expiry.as_secs() as i64)
        .and_then(|date| date.format("%x %H:%M"));
    match date {
        Ok(date) => format!("{time_left}  ·  Expires {date}"),
        Err(_) => time_left,
    }
}

pub fn rows(
    state: &State,
    now: Duration,
    filters: Filters,
    excluded_folders: &HashSet<Option<Vec<u8>>>,
) -> StateResult<Update> {
    let kept = state.kept_files(now)?;
    let paths = kept.iter().map(|kept| kept.file.folder.clone()).collect();
    let rows: Vec<_> = kept
        .into_iter()
        .filter(|kept| !excluded_folders.contains(&kept.file.folder) && filters.matches(kept))
        .map(|kept| {
            let folder = match &kept.file.folder {
                Some(path) => {
                    let path = Path::new(std::ffi::OsStr::from_bytes(path));
                    match path.strip_prefix(glib::home_dir()) {
                        Ok(relative) => format!("~/{}", relative.display()),
                        Err(_) => path.display().to_string(),
                    }
                }
                None => "Folder unavailable".into(),
            };
            let timing = keep_status(kept.expiry, now);
            QueueRow {
                tooltip: format!("{}\n{timing}\n{folder}", kept.file.filename),
                details: Some(format!("{timing}  ·  {folder}")),
                trash_target: None,
                file: kept.file,
            }
        })
        .collect();
    Ok(Update::KeptRows { rows, paths })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU16;
    use unclutter_core::{Keep, ReviewFile};

    fn days(days: u64) -> Duration {
        Duration::from_secs(days * 86_400)
    }

    #[gtk::test]
    #[ignore = "requires a GTK display"]
    fn dropdowns_emit_changes_and_preserve_both_selected_filters() {
        use std::{cell::Cell, rc::Rc};

        let controls = FilterControls::new();
        assert!(!controls.selected().is_active());
        let changes = Rc::new(Cell::new(0));
        let observed = changes.clone();
        controls.connect_changed(move || observed.set(observed.get() + 1));
        controls.file_type.set_selected(1);
        controls.kind.set_selected(2);

        let filters = controls.selected();
        assert_eq!(filters.file_type, FileType::Image);
        assert!(matches!(filters.kind, KeepKind::Permanent));
        assert_eq!(changes.get(), 2);
    }

    #[test]
    fn displays_remaining_time_instead_of_original_duration() {
        assert!(keep_status(Some(days(30)), days(20)).starts_with("10 days left"));
        assert!(keep_status(Some(days(30)), days(29)).starts_with("1 day left"));
        assert!(
            keep_status(Some(days(30)), days(30) - Duration::from_secs(1))
                .starts_with("Less than a day left")
        );
        assert_eq!(keep_status(None, days(20)), "Kept permanently");
    }

    #[test]
    fn combines_filters_without_changing_expiry_order() {
        let mut state = State::open(Path::new(":memory:")).unwrap();
        for (key, filename, keep) in [
            (1, "permanent.png", Keep::Permanent),
            (
                2,
                "later.jpg",
                Keep::Temporary(NonZeroU16::new(30).unwrap()),
            ),
            (
                3,
                "document.pdf",
                Keep::Temporary(NonZeroU16::new(22).unwrap()),
            ),
            (
                4,
                "earlier.png",
                Keep::Temporary(NonZeroU16::new(25).unwrap()),
            ),
        ] {
            state
                .keep(
                    &[ReviewFile {
                        key: vec![key],
                        filename: filename.into(),
                        folder: None,
                    }],
                    keep,
                    Duration::ZERO,
                )
                .unwrap();
        }

        let images = Filters {
            file_type: FileType::Image,
            kind: KeepKind::Temporary,
        };
        let Update::KeptRows { rows: filtered, .. } =
            rows(&state, days(20), images, &HashSet::new()).unwrap()
        else {
            panic!("expected matching rows");
        };
        let names: Vec<_> = filtered
            .iter()
            .map(|row| row.file.filename.as_str())
            .collect();
        assert_eq!(names, ["earlier.png", "later.jpg"]);
        assert!(
            filtered[0]
                .details
                .as_deref()
                .unwrap()
                .starts_with("5 days left")
        );

        let permanent = Filters {
            kind: KeepKind::Permanent,
            ..Filters::default()
        };
        let Update::KeptRows { rows: filtered, .. } =
            rows(&state, days(20), permanent, &HashSet::new()).unwrap()
        else {
            panic!("expected matching rows");
        };
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].file.filename, "permanent.png");
    }
}
