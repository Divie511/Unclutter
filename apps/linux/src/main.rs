use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU16;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};
use unclutter_core::{Folder, Keep, MAX_DAYS, ReviewFile, Settings, State, StateResult};
use unclutter_platform_linux::scan_folder;

mod folders;
mod rows;

use rows::QueueRow;

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id("io.github.unclutter.Review")
        .build();
    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            window.present();
            return;
        }
        build_window(app);
    });
    app.run()
}

struct ReviewView {
    database: PathBuf,
    folders: RefCell<Vec<Folder>>,
    folder_list: gtk::ListBox,
    sidebar: gtk::ScrolledWindow,
    rebuilding_folders: Cell<bool>,
    task: RefCell<Option<gio::Cancellable>>,
    rows: gio::ListStore,
    choose: gtk::Button,
    refresh: gtk::Button,
    kept: gtk::ToggleButton,
    keep_now: gtk::Button,
    keep_always: gtk::Button,
    forget: gtk::Button,
    age: gtk::SpinButton,
    keep_days: gtk::SpinButton,
    status: gtk::Label,
    select_all: gtk::Button,
    selection: gtk::MultiSelection,
}

enum Update {
    Rows(Vec<QueueRow>, String),
    Folders(Vec<Folder>),
    Removed(Vec<ReviewFile>, String),
}

fn build_window(app: &adw::Application) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Unclutter")
        .default_width(820)
        .default_height(450)
        .build();

    let database = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| glib::home_dir().join(".local/state"))
        .join("unclutter/state.sqlite3");
    let defaults = folders::defaults();
    let (settings, saved_folders, status) = match open_state(&database).and_then(|mut state| {
        state.seed_default_folders(&defaults)?;
        Ok((state.settings()?, state.folders()?))
    }) {
        Ok((settings, saved_folders)) => (
            settings,
            saved_folders,
            "Check a folder to review older files.".into(),
        ),
        Err(error) => (
            Settings::default(),
            defaults,
            format!("Couldn’t load saved settings. {error}"),
        ),
    };
    let rows = gio::ListStore::new::<glib::BoxedAnyObject>();
    let folder_list = gtk::ListBox::new();
    folder_list.add_css_class("navigation-sidebar");
    let sidebar = gtk::ScrolledWindow::builder()
        .min_content_width(180)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&folder_list)
        .build();
    let view = Rc::new(ReviewView {
        database,
        folders: RefCell::new(Vec::new()),
        folder_list,
        sidebar,
        rebuilding_folders: Cell::new(false),
        task: RefCell::new(None),
        selection: gtk::MultiSelection::new(Some(rows.clone())),
        rows,
        choose: gtk::Button::with_label("Add Folder…"),
        refresh: gtk::Button::with_label("Refresh"),
        kept: gtk::ToggleButton::with_label("Kept Files"),
        keep_now: gtk::Button::with_label("Keep for Now"),
        keep_always: gtk::Button::with_label("Keep Permanently"),
        forget: gtk::Button::with_label("Remove from Kept"),
        age: day_input(settings.review_days),
        keep_days: day_input(settings.keep_days),
        status: gtk::Label::new(Some(&status)),
        select_all: gtk::Button::with_label("Select All"),
    });
    folders::render(&view, saved_folders);
    folders::connect_navigation(&view);

    view.status.set_wrap(true);
    view.status.set_xalign(0.0);

    let navigation = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    navigation.append(&view.choose);
    navigation.append(&view.refresh);
    navigation.append(&view.kept);

    let timing = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    timing.append(&input_label("Older than (days)", &view.age));
    timing.append(&view.age);
    timing.append(&input_label("Keep for (days)", &view.keep_days));
    timing.append(&view.keep_days);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.append(&view.keep_now);
    actions.append(&view.keep_always);
    actions.append(&view.forget);

    let scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&rows::filename_list(&view.selection))
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_end(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.append(&navigation);
    content.append(&timing);
    let queue_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    view.status.set_hexpand(true);
    view.select_all.set_valign(gtk::Align::Start);
    queue_header.append(&view.status);
    queue_header.append(&view.select_all);
    content.append(&queue_header);
    content.append(&scroll);
    content.append(&actions);

    let layout = gtk::Box::new(gtk::Orientation::Vertical, 0);
    layout.append(&adw::HeaderBar::new());
    let main = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let sidebar_separator = gtk::Separator::new(gtk::Orientation::Vertical);
    view.sidebar
        .bind_property("visible", &sidebar_separator, "visible")
        .sync_create()
        .build();
    main.append(&view.sidebar);
    main.append(&sidebar_separator);
    content.set_hexpand(true);
    main.append(&content);
    layout.append(&main);
    window.set_content(Some(&layout));

    let weak_view = Rc::downgrade(&view);
    let weak_window = window.downgrade();
    view.choose.connect_clicked(move |_| {
        if let (Some(window), Some(view)) = (weak_window.upgrade(), weak_view.upgrade()) {
            folders::choose(&window, &view);
        }
    });

    let weak_view = Rc::downgrade(&view);
    view.refresh.connect_clicked(move |_| {
        if let Some(view) = weak_view.upgrade() {
            refresh(&view);
        }
    });

    let weak_view = Rc::downgrade(&view);
    view.kept.connect_toggled(move |_| {
        if let Some(view) = weak_view.upgrade() {
            replace_rows(&view, Vec::new());
            refresh(&view);
        }
    });

    let weak_view = Rc::downgrade(&view);
    view.selection.connect_selection_changed(move |_, _, _| {
        if let Some(view) = weak_view.upgrade() {
            update_controls(&view);
        }
    });

    let weak_view = Rc::downgrade(&view);
    view.select_all.connect_clicked(move |_| {
        if let Some(view) = weak_view.upgrade() {
            toggle_select_all(&view.selection);
        }
    });

    let weak_view = Rc::downgrade(&view);
    view.keep_now.connect_clicked(move |_| {
        if let Some(view) = weak_view.upgrade() {
            keep_selection(&view, Keep::Temporary(read_days(&view.keep_days)));
        }
    });

    let weak_view = Rc::downgrade(&view);
    view.keep_always.connect_clicked(move |_| {
        if let Some(view) = weak_view.upgrade() {
            keep_selection(&view, Keep::Permanent);
        }
    });

    let weak_view = Rc::downgrade(&view);
    view.forget.connect_clicked(move |_| {
        if let Some(view) = weak_view.upgrade() {
            let files = selected_files(&view);
            if !files.is_empty() {
                run_job(&view, "Removing keep decisions…", move |state, _| {
                    state.forget_keeps(&files)?;
                    kept_rows(state, now()?)
                });
            }
        }
    });

    update_controls(&view);
    if view.folders.borrow().iter().any(|folder| folder.enabled) {
        refresh(&view);
    }
    window.connect_close_request(move |_| {
        if let Some(task) = view.task.borrow().as_ref() {
            task.cancel();
        }
        glib::Propagation::Proceed
    });
    window.present();
}

fn day_input(value: NonZeroU16) -> gtk::SpinButton {
    let input = gtk::SpinButton::with_range(1.0, f64::from(MAX_DAYS), 1.0);
    input.set_numeric(true);
    input.set_value(f64::from(value.get()));
    input
}

fn input_label(text: &str, input: &gtk::SpinButton) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .mnemonic_widget(input)
        .build()
}

fn read_days(input: &gtk::SpinButton) -> NonZeroU16 {
    input.update();
    NonZeroU16::new(input.value_as_int() as u16).unwrap()
}

fn open_state(path: &Path) -> StateResult<State> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    State::open(path)
}

fn now() -> StateResult<Duration> {
    Ok(SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?)
}

fn current_settings(view: &ReviewView) -> Settings {
    Settings {
        review_days: read_days(&view.age),
        keep_days: read_days(&view.keep_days),
    }
}

fn refresh(view: &Rc<ReviewView>) {
    if view.kept.is_active() {
        run_job(view, "Loading kept files…", |state, _| {
            kept_rows(state, now()?)
        });
        return;
    }
    let settings = current_settings(view);
    let scope = folders::current_folder(view);
    let checked: Vec<_> = view
        .folders
        .borrow()
        .iter()
        .filter(|folder| {
            folder.enabled && scope.as_ref().is_none_or(|scope| scope.path == folder.path)
        })
        .map(folders::folder_path)
        .collect();
    let title = scope
        .as_ref()
        .map(|folder| folders::folder_path(folder).display().to_string())
        .unwrap_or_else(|| "All Folders".into());
    replace_rows(view, Vec::new());
    run_job(
        view,
        "Refreshing review queue…",
        move |state, cancellable| {
            state.save_settings(&settings)?;
            if checked.is_empty() {
                let status = if scope.is_some() {
                    "Check this folder to review its files."
                } else {
                    "Check a folder to review older files."
                };
                return Ok(Update::Rows(Vec::new(), status.into()));
            }

            let scan_time = now()?;
            let mut files = Vec::new();
            let mut locations = HashMap::new();
            let mut issues = Vec::new();
            for folder in checked {
                if cancellable.is_cancelled() {
                    return Err("The scan was cancelled.".into());
                }
                match scan_folder(&folder, cancellable) {
                    Ok(scan) => {
                        for file in scan
                            .files
                            .iter()
                            .filter_map(|observation| observation.file.as_ref())
                        {
                            locations
                                .entry(file.key.clone())
                                .or_insert_with(|| folder.display().to_string());
                        }
                        files.extend(scan.files);
                        if let Some(error) = scan.interrupted {
                            issues.push(format!(
                                "Some files couldn’t be checked in {}. {error}",
                                folder.display()
                            ));
                        }
                    }
                    Err(error) => {
                        issues.push(format!("Couldn’t scan {}. {error}", folder.display()))
                    }
                }
            }
            if cancellable.is_cancelled() {
                return Err("The scan was cancelled.".into());
            }

            let queue = state.review(files, scan_time, settings.review_days)?;
            let mut status = format!(
                "{title}\nFiles older than {} days: {}",
                settings.review_days,
                queue.files.len()
            );
            if queue.unknown_identity > 0 {
                status.push_str(&format!(
                    "\nFiles skipped because their identity couldn’t be verified: {}",
                    queue.unknown_identity
                ));
            }
            for issue in issues {
                status.push('\n');
                status.push_str(&issue);
            }
            let rows = queue
                .files
                .into_iter()
                .map(|file| {
                    let tooltip = match locations.remove(&file.key) {
                        Some(folder) => format!("{}\n{folder}", file.filename),
                        None => file.filename.clone(),
                    };
                    QueueRow {
                        label: file.filename.clone(),
                        tooltip,
                        file,
                    }
                })
                .collect();
            Ok(Update::Rows(rows, status))
        },
    );
}

fn kept_rows(state: &State, now: Duration) -> StateResult<Update> {
    let mut rows = Vec::new();
    for (file, expiry) in state.kept_files(now)? {
        let status = match expiry {
            Some(expiry) => {
                let date = glib::DateTime::from_unix_local(expiry.as_secs() as i64)
                    .and_then(|date| date.format("%x %H:%M"));
                match date {
                    Ok(date) => format!("Until {date}"),
                    Err(_) => "Kept temporarily".into(),
                }
            }
            None => "Kept permanently".into(),
        };
        let label = format!("{}  ·  {status}", file.filename);
        rows.push(QueueRow {
            tooltip: label.clone(),
            label,
            file,
        });
    }
    let status = format!("Kept files: {}", rows.len());
    Ok(Update::Rows(rows, status))
}

fn selected_files(view: &ReviewView) -> Vec<ReviewFile> {
    let selected = view.selection.selection();
    (0..selected.size())
        .filter_map(|index| {
            let position = selected.nth(index as u32);
            let object = view
                .rows
                .item(position)
                .and_downcast::<glib::BoxedAnyObject>()?;
            let file = object.borrow::<QueueRow>().file.clone();
            Some(file)
        })
        .collect()
}

fn toggle_select_all(selection: &gtk::MultiSelection) {
    if selection.selection().size() == u64::from(selection.n_items()) {
        selection.unselect_all();
    } else {
        selection.select_all();
    }
}

fn keep_selection(view: &Rc<ReviewView>, keep: Keep) {
    let files = selected_files(view);
    if files.is_empty() {
        return;
    }
    run_job(view, "Saving keep decisions…", move |state, _| {
        state.keep(&files, keep, now()?)?;
        let message = match keep {
            Keep::Temporary(days) => format!("Kept for {days} days: {}", files.len()),
            Keep::Permanent => format!("Kept permanently: {}", files.len()),
        };
        Ok(Update::Removed(files, message))
    });
}

fn run_job(
    view: &Rc<ReviewView>,
    status: &str,
    job: impl FnOnce(&mut State, &gio::Cancellable) -> StateResult<Update> + Send + 'static,
) {
    if view.task.borrow().is_some() {
        return;
    }
    let cancellable = gio::Cancellable::new();
    view.task.replace(Some(cancellable.clone()));
    view.status.set_label(status);
    update_controls(view);

    let database = view.database.clone();
    let weak_view = Rc::downgrade(view);
    glib::MainContext::default().spawn_local(async move {
        let result =
            gio::spawn_blocking(move || job(&mut open_state(&database)?, &cancellable)).await;
        let Some(view) = weak_view.upgrade() else {
            return;
        };
        view.task.take();
        match result {
            Ok(Ok(Update::Rows(rows, status))) => {
                replace_rows(&view, rows);
                view.status.set_label(&status);
            }
            Ok(Ok(Update::Folders(folders))) => {
                folders::render(&view, folders);
                refresh(&view);
            }
            Ok(Ok(Update::Removed(files, message))) => {
                let removed: HashSet<_> = files.into_iter().map(|file| file.key).collect();
                let remaining: Vec<_> = view
                    .rows
                    .iter::<glib::BoxedAnyObject>()
                    .filter_map(Result::ok)
                    .filter(|row| !removed.contains(&row.borrow::<QueueRow>().file.key))
                    .collect();
                view.selection.unselect_all();
                view.rows.splice(0, view.rows.n_items(), &remaining);
                view.status.set_label(&message);
            }
            Ok(Err(error)) => {
                let folders = view.folders.borrow().clone();
                folders::render(&view, folders);
                view.status.set_label(&error.to_string());
            }
            Err(_) => view.status.set_label("The operation stopped unexpectedly."),
        }
        update_controls(&view);
    });
}

fn replace_rows(view: &ReviewView, rows: Vec<QueueRow>) {
    view.selection.unselect_all();
    let rows: Vec<_> = rows.into_iter().map(glib::BoxedAnyObject::new).collect();
    view.rows.splice(0, view.rows.n_items(), &rows);
}

fn update_controls(view: &ReviewView) {
    let idle = view.task.borrow().is_none();
    let kept = view.kept.is_active();
    let selected = view.selection.selection().size();
    let all_selected = selected == u64::from(view.rows.n_items());
    view.select_all.set_label(if all_selected && selected > 0 {
        "Clear Selection"
    } else {
        "Select All"
    });
    view.select_all
        .set_sensitive(idle && view.rows.n_items() > 0);
    view.sidebar.set_visible(!kept);
    view.folder_list.set_sensitive(idle);
    let selected = selected > 0;
    view.choose.set_sensitive(idle && !kept);
    view.refresh.set_sensitive(idle);
    view.kept.set_sensitive(idle);
    view.age.set_sensitive(idle && !kept);
    view.keep_days.set_sensitive(idle && !kept);
    view.keep_now.set_visible(!kept);
    view.keep_always.set_visible(!kept);
    view.forget.set_visible(kept);
    view.keep_now.set_sensitive(idle && !kept && selected);
    view.keep_always.set_sensitive(idle && !kept && selected);
    view.forget.set_sensitive(idle && kept && selected);
}
