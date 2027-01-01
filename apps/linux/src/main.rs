use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::num::NonZeroU16;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};
use unclutter_core::{Folder, Keep, MAX_DAYS, ReviewFile, Settings, State, StateResult};
use unclutter_platform_linux::scan_folder;

mod file_types;
mod folders;
mod kept;
mod rows;
mod trash;

use rows::QueueRow;

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id("io.github.unclutter.Review")
        .build();
    app.add_main_option(
        "version",
        glib::Char(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Print the application version",
        None,
    );
    app.connect_handle_local_options(|_, options| {
        if options.contains("version") {
            println!("Unclutter {}", env!("CARGO_PKG_VERSION"));
            return std::ops::ControlFlow::Break(glib::ExitCode::SUCCESS);
        }
        std::ops::ControlFlow::Continue(())
    });
    app.connect_startup(|_| {
        if let Some(display) = gtk::gdk::Display::default() {
            let css = gtk::CssProvider::new();
            css.load_from_data(include_str!("style.css"));
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });
    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            window.present();
            return;
        }
        build_window(app, database_path(), folders::defaults());
    });
    app.run()
}

struct ReviewView {
    database: PathBuf,
    folders: RefCell<Vec<Folder>>,
    kept_folders: RefCell<folders::KeptSelection>,
    folder_list: gtk::ListBox,
    folder_menu: RefCell<Option<gtk::PopoverMenu>>,
    sidebar: adw::ToolbarView,
    syncing_folder_checks: Cell<bool>,
    select_folders: gtk::CheckButton,
    task: RefCell<Option<gio::Cancellable>>,
    confirming_trash: Cell<bool>,
    rows: gio::ListStore,
    visible_rows: gtk::FilterListModel,
    review_file_type: gtk::DropDown,
    review_count: gtk::Label,
    choose: gtk::Button,
    refresh: gtk::Button,
    kept: gtk::ToggleButton,
    kept_filters: kept::FilterControls,
    keep_now: gtk::Button,
    keep_always: gtk::Button,
    trash: gtk::Button,
    forget: gtk::Button,
    age: gtk::SpinButton,
    keep_days: gtk::SpinButton,
    status: gtk::Label,
    queue_stack: gtk::Stack,
    empty_queue: adw::StatusPage,
    subfolders: gtk::Expander,
    subfolder_list: gtk::ListBox,
    select_all: gtk::CheckButton,
    selection: gtk::MultiSelection,
}

enum Update {
    ReviewRows {
        rows: Vec<QueueRow>,
        subfolders: BTreeSet<PathBuf>,
        status: String,
    },
    KeptRows {
        rows: Vec<QueueRow>,
        paths: BTreeSet<Option<Vec<u8>>>,
    },
    Folders(Vec<Folder>),
    Removed(Vec<ReviewFile>, String),
}

fn database_path() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| glib::home_dir().join(".local/state"))
        .join("unclutter/state.sqlite3")
}

fn build_window(
    app: &adw::Application,
    database: PathBuf,
    defaults: Vec<Folder>,
) -> adw::ApplicationWindow {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Unclutter")
        .default_width(900)
        .default_height(450)
        .build();

    let (settings, saved_folders, status, trash_notice) =
        match open_state(&database).and_then(|mut state| {
            state.seed_default_folders(&defaults)?;
            let settings = state.settings()?;
            let saved_folders = state.folders()?;
            let trash_notice = trash::recover(&database, &mut state)
                .unwrap_or_else(|error| Some(format!("Couldn’t check the Trash journal. {error}")));
            Ok((settings, saved_folders, trash_notice))
        }) {
            Ok((settings, saved_folders, trash_notice)) => {
                (settings, saved_folders, String::new(), trash_notice)
            }
            Err(error) => (
                Settings::default(),
                defaults,
                format!("Couldn’t load saved settings. {error}"),
                None,
            ),
        };
    let rows = gio::ListStore::new::<glib::BoxedAnyObject>();
    let folder_list = gtk::ListBox::new();
    folder_list.set_selection_mode(gtk::SelectionMode::None);
    folder_list.add_css_class("navigation-sidebar");
    let select_folders = gtk::CheckButton::builder()
        .label("Select All")
        .halign(gtk::Align::Start)
        .margin_start(19)
        .margin_top(8)
        .margin_bottom(4)
        .build();
    select_folders.update_property(&[gtk::accessible::Property::Label("Select all folders")]);
    let folder_scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&folder_list)
        .build();
    let sidebar_body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sidebar_body.append(&select_folders);
    sidebar_body.append(&folder_scroll);
    let sidebar = adw::ToolbarView::builder()
        .content(&sidebar_body)
        .top_bar_style(adw::ToolbarStyle::Flat)
        .css_classes(["unclutter-sidebar"])
        .width_request(190)
        .build();

    let visible_rows = gtk::FilterListModel::new(Some(rows.clone()), None::<gtk::Filter>);
    let selection = gtk::MultiSelection::new(Some(visible_rows.clone()));
    let select_all = rows::select_all_checkbox(&selection);
    let view = Rc::new(ReviewView {
        database,
        folders: RefCell::new(Vec::new()),
        kept_folders: RefCell::new(folders::KeptSelection::default()),
        folder_list,
        folder_menu: RefCell::new(None),
        sidebar,
        syncing_folder_checks: Cell::new(false),
        select_folders,
        task: RefCell::new(None),
        confirming_trash: Cell::new(false),
        selection,
        rows,
        visible_rows,
        review_file_type: file_types::dropdown(),
        review_count: gtk::Label::new(None),
        choose: gtk::Button::builder()
            .icon_name("folder-new-symbolic")
            .tooltip_text("Add Folder…")
            .build(),
        refresh: gtk::Button::with_label("Refresh"),
        kept: gtk::ToggleButton::with_label("Kept Files"),
        kept_filters: kept::FilterControls::new(),
        keep_now: gtk::Button::with_label("Keep for Now"),
        keep_always: gtk::Button::with_label("Keep Permanently"),
        trash: trash_button(),
        forget: gtk::Button::with_label("Remove from Kept"),
        age: day_input(settings.review_days),
        keep_days: day_input(settings.keep_days),
        status: gtk::Label::new(Some(&status)),
        queue_stack: gtk::Stack::builder().vexpand(true).build(),
        empty_queue: adw::StatusPage::new(),
        subfolders: gtk::Expander::builder()
            .label("Subfolders")
            .expanded(true)
            .visible(false)
            .build(),
        subfolder_list: gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .build(),
        select_all,
    });
    folders::render(&view, saved_folders);
    folders::connect_select_all(&view);

    view.status.set_wrap(true);
    view.status.set_xalign(0.0);
    view.status.set_visible(!view.status.label().is_empty());
    view.status
        .connect_label_notify(|label| label.set_visible(!label.label().is_empty()));

    view.choose
        .update_property(&[gtk::accessible::Property::Label("Add Folder")]);
    let sidebar_header = adw::HeaderBar::builder()
        .title_widget(&adw::WindowTitle::new("Unclutter", ""))
        .show_end_title_buttons(false)
        .build();
    sidebar_header.pack_end(&view.choose);
    view.sidebar.add_top_bar(&sidebar_header);

    let title = adw::WindowTitle::new("Review", "");
    view.kept
        .bind_property("active", &title, "title")
        .transform_to(|_, kept: bool| Some(if kept { "Kept Files" } else { "Review" }))
        .sync_create()
        .build();
    let content_header = adw::HeaderBar::builder()
        .title_widget(&title)
        .show_start_title_buttons(false)
        .build();
    content_header.pack_start(&view.refresh);
    content_header.pack_end(&view.kept);

    let timing = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    timing.append(&input_label("Older than (days)", &view.age));
    timing.append(&view.age);
    timing.append(&input_label("Keep for (days)", &view.keep_days));
    timing.append(&view.keep_days);

    let review_filters = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let file_type_label = gtk::Label::builder()
        .label("_File type")
        .use_underline(true)
        .mnemonic_widget(&view.review_file_type)
        .build();
    view.review_count.add_css_class("dim-label");
    review_filters.append(&file_type_label);
    review_filters.append(&view.review_file_type);
    review_filters.append(&view.review_count);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.append(&view.keep_now);
    actions.append(&view.keep_always);
    actions.append(&view.trash);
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
    view.kept
        .bind_property("active", &timing, "visible")
        .invert_boolean()
        .sync_create()
        .build();
    view.kept
        .bind_property("active", &review_filters, "visible")
        .invert_boolean()
        .sync_create()
        .build();
    view.kept
        .bind_property("active", &view.kept_filters.bar, "visible")
        .sync_create()
        .build();
    content.append(&timing);
    content.append(&review_filters);
    content.append(&view.kept_filters.bar);
    if let Some(notice) = trash_notice {
        let banner = adw::Banner::new(&notice);
        banner.set_button_label(Some("Dismiss"));
        banner.connect_button_clicked(|banner| banner.set_revealed(false));
        banner.set_revealed(true);
        content.append(&banner);
    }
    content.append(&view.status);
    view.subfolders.set_child(Some(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(120)
            .child(&view.subfolder_list)
            .build(),
    ));
    content.append(&view.subfolders);
    content.append(&view.select_all);
    view.queue_stack.add_named(&scroll, Some("files"));
    view.queue_stack.add_named(&view.empty_queue, Some("empty"));
    content.append(&view.queue_stack);
    content.append(&actions);

    let content_pane = adw::ToolbarView::builder()
        .content(&content)
        .top_bar_style(adw::ToolbarStyle::Flat)
        .css_classes(["unclutter-content"])
        .build();
    content_pane.add_top_bar(&content_header);

    let split = gtk::Paned::builder()
        .orientation(gtk::Orientation::Horizontal)
        .start_child(&view.sidebar)
        .end_child(&content_pane)
        .resize_start_child(false)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .position(270)
        .build();
    window.set_content(Some(&split));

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
    view.kept.connect_toggled(move |kept| {
        if let Some(view) = weak_view.upgrade() {
            if kept.is_active() {
                view.kept_folders.borrow_mut().excluded.clear();
            }
            folders::show(&view);
            replace_rows(&view, Vec::new());
            apply_review_filter(&view);
            refresh(&view);
        }
    });

    let weak_view = Rc::downgrade(&view);
    view.review_file_type.connect_selected_notify(move |_| {
        if let Some(view) = weak_view.upgrade() {
            apply_review_filter(&view);
        }
    });

    let weak_view = Rc::downgrade(&view);
    view.kept_filters.connect_changed(move || {
        if let Some(view) = weak_view.upgrade()
            && view.kept.is_active()
        {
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
    view.selection.connect_items_changed(move |_, _, _, _| {
        if let Some(view) = weak_view.upgrade() {
            update_controls(&view);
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
    let weak_window = window.downgrade();
    view.trash.connect_clicked(move |_| {
        if let (Some(window), Some(view)) = (weak_window.upgrade(), weak_view.upgrade()) {
            trash::confirm(&window, &view);
        }
    });

    let weak_view = Rc::downgrade(&view);
    view.forget.connect_clicked(move |_| {
        if let Some(view) = weak_view.upgrade() {
            let files = selected_files(&view);
            if !files.is_empty() {
                let filters = view.kept_filters.selected();
                let excluded = view.kept_folders.borrow().excluded.clone();
                run_job(&view, "Removing keep decisions…", move |state, _| {
                    state.forget_keeps(&files)?;
                    kept::rows(state, now()?, filters, &excluded)
                });
            }
        }
    });

    update_controls(&view);
    if view.folders.borrow().iter().any(|folder| folder.enabled) {
        refresh(&view);
    }
    window.connect_close_request(move |_| {
        folders::close_menu(&view);
        if let Some(task) = view.task.borrow().as_ref() {
            task.cancel();
        }
        glib::Propagation::Proceed
    });
    window.present();
    window
}

fn trash_button() -> gtk::Button {
    let icon = gtk::Image::from_icon_name("user-trash-symbolic");
    icon.add_css_class("error");
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.append(&icon);
    content.append(&gtk::Label::new(Some("Move to Trash")));
    let button = gtk::Button::builder().child(&content).build();
    button.update_property(&[gtk::accessible::Property::Label("Move to Trash")]);
    button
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
    view.subfolders.set_visible(false);
    if view.kept.is_active() {
        let filters = view.kept_filters.selected();
        let excluded = view.kept_folders.borrow().excluded.clone();
        replace_rows(view, Vec::new());
        run_job(view, "Loading kept files…", move |state, _| {
            kept::rows(state, now()?, filters, &excluded)
        });
        return;
    }
    let settings = current_settings(view);
    let checked: Vec<_> = view
        .folders
        .borrow()
        .iter()
        .filter(|folder| folder.enabled)
        .map(folders::folder_path)
        .collect();
    replace_rows(view, Vec::new());
    run_job(
        view,
        "Refreshing review queue…",
        move |state, cancellable| {
            state.save_settings(&settings)?;
            if checked.is_empty() {
                return Ok(Update::ReviewRows {
                    rows: Vec::new(),
                    subfolders: BTreeSet::new(),
                    status: String::new(),
                });
            }

            let scan_time = now()?;
            let mut files = Vec::new();
            let mut subfolders = BTreeSet::new();
            let mut locations = HashMap::new();
            let mut issues = Vec::new();
            for folder in &checked {
                if cancellable.is_cancelled() {
                    return Err("The scan was cancelled.".into());
                }
                match scan_folder(folder, cancellable) {
                    Ok(mut scan) => {
                        for file in scan
                            .files
                            .iter()
                            .filter_map(|observation| observation.file.as_ref())
                        {
                            locations.entry(file.key.clone()).or_insert_with(|| {
                                (folder.clone(), scan.trash_targets.remove(&file.key))
                            });
                        }
                        files.extend(scan.files);
                        subfolders.extend(scan.subfolders);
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
            let mut status = if queue.files.is_empty() {
                String::new()
            } else {
                format!(
                    "Files older than {} days: {}",
                    settings.review_days,
                    queue.files.len()
                )
            };
            if queue.unknown_identity > 0 {
                issues.insert(
                    0,
                    format!(
                        "Files skipped because their identity couldn’t be verified: {}",
                        queue.unknown_identity
                    ),
                );
            }
            for issue in issues {
                if !status.is_empty() {
                    status.push('\n');
                }
                status.push_str(&issue);
            }
            let rows = queue
                .files
                .into_iter()
                .map(|file| {
                    let (folder, trash_target) = locations.remove(&file.key).unzip();
                    let tooltip = folder.as_ref().map_or_else(
                        || file.filename.clone(),
                        |folder| format!("{}\n{}", file.filename, folder.display()),
                    );
                    QueueRow {
                        details: folder
                            .as_deref()
                            .filter(|_| checked.len() > 1)
                            .map(folders::display_path),
                        tooltip,
                        trash_target: trash_target.flatten(),
                        file,
                    }
                })
                .collect();
            Ok(Update::ReviewRows {
                rows,
                subfolders,
                status,
            })
        },
    );
}

fn apply_review_filter(view: &ReviewView) {
    let file_type = if view.kept.is_active() {
        file_types::FileType::All
    } else {
        file_types::selected(&view.review_file_type)
    };
    view.selection.unselect_all();
    view.visible_rows
        .set_filter(review_file_filter(file_type).as_ref());
    update_controls(view);
}

fn review_file_filter(file_type: file_types::FileType) -> Option<gtk::CustomFilter> {
    (file_type != file_types::FileType::All).then(|| {
        gtk::CustomFilter::new(move |object| {
            let row = object.downcast_ref::<glib::BoxedAnyObject>().unwrap();
            file_type.matches(&row.borrow::<QueueRow>().file.filename)
        })
    })
}

fn selected_rows(
    selection: &gtk::MultiSelection,
) -> impl Iterator<Item = glib::BoxedAnyObject> + '_ {
    let selected = selection.selection();
    (0..selected.size()).filter_map(move |index| {
        let position = selected.nth(index as u32);
        selection
            .item(position)
            .and_downcast::<glib::BoxedAnyObject>()
    })
}

fn selected_files(view: &ReviewView) -> Vec<ReviewFile> {
    selected_rows(&view.selection)
        .map(|row| row.borrow::<QueueRow>().file.clone())
        .collect()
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
            Ok(Ok(Update::ReviewRows {
                rows,
                subfolders,
                status,
            })) => {
                folders::show_subfolders(&view, subfolders);
                replace_rows(&view, rows);
                view.status.set_label(&status);
            }
            Ok(Ok(Update::KeptRows { rows, paths })) => {
                let status = if rows.is_empty() {
                    String::new()
                } else {
                    format!("Kept files: {}", rows.len())
                };
                view.kept_folders.borrow_mut().paths = paths;
                folders::show(&view);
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
    let idle = view.task.borrow().is_none() && !view.confirming_trash.get();
    let kept = view.kept.is_active();
    let selected = view.selection.selection().size() > 0;
    let visible = view.selection.n_items();
    let total = view.rows.n_items();
    if idle && visible == 0 {
        let message = if kept {
            "No kept files to display"
        } else if view.folders.borrow().iter().any(|folder| folder.enabled) {
            "No files currently for review"
        } else {
            "Select folders for review"
        };
        view.empty_queue.set_title(message);
        view.queue_stack.set_visible_child_name("empty");
    } else {
        view.queue_stack.set_visible_child_name("files");
    }
    view.select_all.set_sensitive(idle && visible > 0);
    view.review_file_type.set_sensitive(idle && !kept);
    view.review_count.set_visible(
        !kept
            && idle
            && total > 0
            && file_types::selected(&view.review_file_type) != file_types::FileType::All,
    );
    view.review_count
        .set_label(&format!("Showing {visible} of {total}"));
    view.sidebar.set_sensitive(idle);
    view.subfolders.set_sensitive(idle);
    view.select_folders.set_sensitive(
        !view.folders.borrow().is_empty() || (kept && !view.kept_folders.borrow().paths.is_empty()),
    );
    view.choose.set_sensitive(idle);
    view.refresh.set_sensitive(idle);
    view.kept.set_sensitive(idle);
    view.kept_filters.bar.set_sensitive(idle && kept);
    view.age.set_sensitive(idle && !kept);
    view.keep_days.set_sensitive(idle && !kept);
    view.keep_now.set_visible(!kept);
    view.keep_always.set_visible(!kept);
    view.trash.set_visible(!kept);
    view.forget.set_visible(kept);
    view.keep_now.set_sensitive(idle && !kept && selected);
    view.keep_always.set_sensitive(idle && !kept && selected);
    view.trash.set_sensitive(idle && !kept && selected);
    view.forget.set_sensitive(idle && kept && selected);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk::test]
    #[ignore = "requires a GTK display"]
    fn review_filter_limits_select_all_to_visible_files() {
        let rows = gio::ListStore::new::<glib::BoxedAnyObject>();
        for (key, filename) in [(1, "receipt.pdf"), (2, "photo.png"), (3, "song.mp3")] {
            rows.append(&glib::BoxedAnyObject::new(QueueRow {
                file: ReviewFile {
                    key: vec![key],
                    filename: filename.into(),
                    folder: None,
                },
                details: None,
                tooltip: filename.into(),
                trash_target: None,
            }));
        }
        let visible = gtk::FilterListModel::new(
            Some(rows.clone()),
            review_file_filter(file_types::FileType::Image),
        );
        let selection = gtk::MultiSelection::new(Some(visible.clone()));
        selection.select_all();

        let names: Vec<_> = selected_rows(&selection)
            .map(|row| row.borrow::<QueueRow>().file.filename.clone())
            .collect();
        assert_eq!(names, ["photo.png"]);
        assert_eq!(rows.n_items(), 3);

        visible.set_filter(gtk::Filter::NONE);
        assert_eq!(selection.n_items(), 3);
    }
}
