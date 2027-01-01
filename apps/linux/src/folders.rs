use super::{ReviewView, Update, refresh, run_job};
use adw::prelude::*;
use gtk::glib;
use std::collections::{BTreeSet, HashSet};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use unclutter_core::Folder;

pub fn defaults() -> Vec<Folder> {
    let home = glib::home_dir();
    let downloads = glib::user_special_dir(glib::UserDirectory::Downloads)
        .filter(|path| path != &home)
        .unwrap_or_else(|| home.join("Downloads"));
    let pictures = glib::user_special_dir(glib::UserDirectory::Pictures)
        .filter(|path| path != &home)
        .unwrap_or_else(|| home.join("Pictures"));
    [
        ("Downloads", downloads),
        ("Screenshots", pictures.join("Screenshots")),
        ("Temporary Files (/tmp)", PathBuf::from("/tmp")),
        ("Temporary Files (/var/tmp)", PathBuf::from("/var/tmp")),
    ]
    .into_iter()
    .map(|(label, path)| Folder {
        path: path.into_os_string().into_vec(),
        label: Some(label.into()),
        enabled: false,
    })
    .collect()
}

pub fn folder_path(folder: &Folder) -> PathBuf {
    PathBuf::from(std::ffi::OsString::from_vec(folder.path.clone()))
}

pub fn display_path(path: &Path) -> String {
    match path.strip_prefix(glib::home_dir()) {
        Ok(relative) if relative.as_os_str().is_empty() => "~".into(),
        Ok(relative) => format!("~/{}", relative.display()),
        Err(_) => path.display().to_string(),
    }
}

pub fn show_subfolders(view: &Rc<ReviewView>, paths: BTreeSet<PathBuf>) {
    while let Some(row) = view.subfolder_list.first_child() {
        view.subfolder_list.remove(&row);
    }
    view.subfolders.set_visible(!paths.is_empty());
    let saved = view.folders.borrow();
    for path in paths {
        let path_bytes = path.as_os_str().as_bytes().to_vec();
        let already_enabled = saved
            .iter()
            .any(|folder| folder.path == path_bytes && folder.enabled);
        let name = display_path(&path);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_margin_top(4);
        row.set_margin_bottom(4);
        row.set_tooltip_text(Some(&path.to_string_lossy()));
        let label = gtk::Label::builder()
            .label(&name)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Start)
            .hexpand(true)
            .build();
        let add = gtk::Button::with_label(if already_enabled {
            "In Review"
        } else {
            "Add to Review"
        });
        add.set_sensitive(!already_enabled);
        let action = add.label().unwrap_or_default();
        add.update_property(&[gtk::accessible::Property::Label(&format!(
            "{action} ({name})"
        ))]);
        let weak_view = Rc::downgrade(view);
        add.connect_clicked(move |_| {
            if let Some(view) = weak_view.upgrade() {
                set_enabled(&view, path_bytes.clone(), true);
            }
        });
        row.append(&gtk::Image::from_icon_name("folder-symbolic"));
        row.append(&label);
        row.append(&add);
        let item = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .child(&row)
            .build();
        view.subfolder_list.append(&item);
    }
}

#[derive(Default)]
pub struct KeptSelection {
    pub paths: BTreeSet<Option<Vec<u8>>>,
    pub excluded: HashSet<Option<Vec<u8>>>,
}

pub fn render(view: &Rc<ReviewView>, folders: Vec<Folder>) {
    view.folders.replace(folders);
    show(view);
}

pub fn show(view: &Rc<ReviewView>) {
    close_menu(view);
    view.syncing_folder_checks.set(true);
    while let Some(row) = view.folder_list.first_child() {
        view.folder_list.remove(&row);
    }

    let saved = view.folders.borrow();
    let kept = view.kept.is_active().then(|| view.kept_folders.borrow());
    let mut count = saved.len();
    let mut checked = 0;
    for folder in saved.iter() {
        let path = Some(folder.path.clone());
        let enabled = match kept.as_ref() {
            Some(kept) => !kept.excluded.contains(&path),
            None => folder.enabled,
        };
        append_row(view, path, Some(folder), enabled);
        checked += usize::from(enabled);
    }
    if let Some(kept) = kept.as_ref() {
        for path in &kept.paths {
            if path
                .as_ref()
                .is_some_and(|path| saved.iter().any(|folder| &folder.path == path))
            {
                continue;
            }
            let enabled = !kept.excluded.contains(path);
            append_row(view, path.clone(), None, enabled);
            count += 1;
            checked += usize::from(enabled);
        }
    }
    view.select_folders
        .set_active(checked > 0 && checked == count);
    view.select_folders
        .set_inconsistent(checked > 0 && checked < count);
    view.syncing_folder_checks.set(false);
}

fn append_row(
    view: &Rc<ReviewView>,
    source: Option<Vec<u8>>,
    saved: Option<&Folder>,
    enabled: bool,
) {
    let path = source
        .as_deref()
        .map(|bytes| std::path::Path::new(std::ffi::OsStr::from_bytes(bytes)));
    let label = saved
        .and_then(|folder| folder.label.clone())
        .unwrap_or_else(|| match path {
            Some(path) => path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            None => "Folder unavailable".into(),
        });
    let check = gtk::CheckButton::builder()
        .active(enabled)
        .valign(gtk::Align::Center)
        .build();
    check.update_property(&[gtk::accessible::Property::Label(&format!(
        "Include {label}"
    ))]);
    let name = gtk::Label::builder()
        .label(&label)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .hexpand(true)
        .build();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.set_margin_start(6);
    row.set_margin_end(8);
    row.set_margin_top(4);
    row.set_margin_bottom(4);
    if let Some(path) = path {
        row.set_tooltip_text(Some(&path.to_string_lossy()));
    }
    row.append(&check);
    row.append(&name);

    if let Some(folder) = saved {
        if folder.label.is_none() {
            let remove = gtk::Button::builder()
                .icon_name("list-remove-symbolic")
                .valign(gtk::Align::Center)
                .tooltip_text("Remove folder from Unclutter")
                .css_classes(["flat"])
                .build();
            remove.update_property(&[gtk::accessible::Property::Label(&format!("Remove {label}"))]);
            let weak_view = Rc::downgrade(view);
            let path = folder.path.clone();
            remove.connect_clicked(move |_| {
                if let Some(view) = weak_view.upgrade() {
                    remove_folder(&view, path.clone());
                }
            });
            row.append(&remove);
        }
        let context_click = gtk::GestureClick::builder().button(3).build();
        let path = folder.path.clone();
        let weak_view = Rc::downgrade(view);
        context_click.connect_pressed(move |gesture, _, x, y| {
            if let (Some(view), Some(anchor)) = (weak_view.upgrade(), gesture.widget()) {
                folder_menu(&view, &anchor, &path, x, y);
            }
        });
        row.add_controller(context_click);
    }
    view.folder_list.append(&row);

    let weak_view = Rc::downgrade(view);
    check.connect_toggled(move |check| {
        let Some(view) = weak_view.upgrade() else {
            return;
        };
        if view.kept.is_active() {
            if check.is_active() {
                view.kept_folders.borrow_mut().excluded.remove(&source);
            } else {
                view.kept_folders
                    .borrow_mut()
                    .excluded
                    .insert(source.clone());
            }
            refresh(&view);
        } else if let Some(path) = &source {
            set_enabled(&view, path.clone(), check.is_active());
        }
    });
}

pub fn connect_select_all(view: &Rc<ReviewView>) {
    let weak_view = Rc::downgrade(view);
    view.select_folders.connect_toggled(move |check| {
        if let Some(view) = weak_view.upgrade()
            && !view.syncing_folder_checks.get()
        {
            let enabled = check.is_active();
            if view.kept.is_active() {
                let mut kept = view.kept_folders.borrow_mut();
                if enabled {
                    kept.excluded.clear();
                } else {
                    kept.excluded = kept
                        .paths
                        .iter()
                        .cloned()
                        .chain(
                            view.folders
                                .borrow()
                                .iter()
                                .map(|folder| Some(folder.path.clone())),
                        )
                        .collect();
                }
                drop(kept);
                refresh(&view);
            } else {
                run_job(&view, "Saving folders…", move |state, _| {
                    state.set_all_folders_enabled(enabled)?;
                    Ok(Update::Folders(state.folders()?))
                });
            }
        }
    });
}

pub fn choose(window: &adw::ApplicationWindow, view: &Rc<ReviewView>) {
    let dialog = gtk::FileDialog::builder()
        .title("Add a Folder to Review")
        .modal(true)
        .build();
    if let Some(path) =
        glib::user_special_dir(glib::UserDirectory::Downloads).filter(|path| path.is_dir())
    {
        dialog.set_initial_folder(Some(&gio::File::for_path(path)));
    }

    let weak_view = Rc::downgrade(view);
    dialog.select_folder(Some(window), gio::Cancellable::NONE, move |result| {
        let Some(view) = weak_view.upgrade() else {
            return;
        };
        match result {
            Ok(folder) => {
                if let Some(path) = folder.path() {
                    set_enabled(&view, path.as_os_str().as_bytes().to_vec(), true);
                } else {
                    view.status.set_label("Choose a local folder to review.");
                }
            }
            Err(error) if error.matches(gtk::DialogError::Dismissed) => {}
            Err(error) => view
                .status
                .set_label(&format!("Couldn’t open the folder picker. {error}")),
        }
    });
}

fn set_enabled(view: &Rc<ReviewView>, path: Vec<u8>, enabled: bool) {
    run_job(view, "Saving folders…", move |state, _| {
        state.set_folder_enabled(&path, enabled)?;
        Ok(Update::Folders(state.folders()?))
    });
}

fn folder_menu(view: &Rc<ReviewView>, anchor: &gtk::Widget, path: &[u8], x: f64, y: f64) {
    close_menu(view);
    let menu = gio::Menu::new();
    menu.append(Some("Remove from List"), Some("folder.remove"));
    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.set_has_arrow(false);
    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));

    let actions = gio::SimpleActionGroup::new();
    let remove = gio::SimpleAction::new("remove", None);
    let path = path.to_vec();
    let weak_view = Rc::downgrade(view);
    remove.connect_activate(move |_, _| {
        if let Some(view) = weak_view.upgrade() {
            remove_folder(&view, path.clone());
        }
    });
    actions.add_action(&remove);
    anchor.insert_action_group("folder", Some(&actions));

    // GTK dismisses the menu before dispatching the selected item's action.
    // Keep its widget hierarchy intact until the sidebar closes or replaces it.
    popover.set_parent(anchor);
    popover.popup();
    view.folder_menu.replace(Some(popover));
}

pub fn close_menu(view: &ReviewView) {
    if let Some(popover) = view.folder_menu.take() {
        popover.popdown();
        if let Some(anchor) = popover.parent() {
            popover.unparent();
            anchor.insert_action_group("folder", None::<&gio::SimpleActionGroup>);
        }
    }
}

fn remove_folder(view: &Rc<ReviewView>, path: Vec<u8>) {
    run_job(view, "Removing folder…", move |state, _| {
        state.remove_folder(&path)?;
        Ok(Update::Folders(state.folders()?))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{build_window, open_state};
    use std::fs;
    use std::time::{Duration, Instant};
    use unclutter_core::{Keep, ReviewFile};

    #[test]
    fn temporary_folders_are_available_and_unchecked_by_default() {
        let folders = defaults();
        for path in ["/tmp", "/var/tmp"] {
            let folder = folders
                .iter()
                .find(|folder| folder.path == path.as_bytes())
                .unwrap();
            assert!(!folder.enabled);
        }
    }

    #[gtk::test]
    #[ignore = "requires a GTK display"]
    fn sidebar_select_all_resize_and_remove_update_the_saved_folder_list() {
        adw::init().unwrap();
        let root = TempFolder(
            glib::mkdtemp(std::env::temp_dir().join("unclutter-sidebar-XXXXXX")).unwrap(),
        );
        let defaults: Vec<_> = ["Downloads", "Screenshots"]
            .into_iter()
            .map(|label| {
                let path = root.0.join(label);
                fs::create_dir(&path).unwrap();
                Folder {
                    path: path.into_os_string().into_vec(),
                    label: Some(label.into()),
                    enabled: false,
                }
            })
            .collect();
        let added = root.0.join("Added");
        fs::create_dir(&added).unwrap();
        let file = added.join("keep-on-disk.txt");
        fs::write(&file, "example").unwrap();
        let second = root.0.join("Second");
        fs::create_dir(&second).unwrap();

        let database = root.0.join("state.sqlite3");
        let mut state = open_state(&database).unwrap();
        for path in [&added, &second] {
            state
                .set_folder_enabled(path.as_os_str().as_bytes(), false)
                .unwrap();
        }
        for (key, folder) in defaults.iter().enumerate() {
            state
                .keep(
                    &[ReviewFile {
                        key: vec![key as u8],
                        filename: format!("{}.txt", folder.label.as_deref().unwrap()),
                        folder: Some(folder.path.clone()),
                    }],
                    Keep::Permanent,
                    Duration::ZERO,
                )
                .unwrap();
        }
        drop(state);
        let app = adw::Application::builder()
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let window = build_window(&app, database.clone(), defaults.clone());

        let paned = window.content().and_downcast::<gtk::Paned>().unwrap();
        let sidebar = paned
            .start_child()
            .and_downcast::<adw::ToolbarView>()
            .unwrap();
        let content = paned
            .end_child()
            .and_downcast::<adw::ToolbarView>()
            .unwrap();
        let title = find_widget(content.upcast_ref(), &|widget| {
            widget.is::<adw::WindowTitle>()
        })
        .and_downcast::<adw::WindowTitle>()
        .unwrap();
        let kept = find_widget(content.upcast_ref(), &|widget| {
            widget
                .downcast_ref::<gtk::ToggleButton>()
                .is_some_and(|button| button.label().as_deref() == Some("Kept Files"))
        })
        .and_downcast::<gtk::ToggleButton>()
        .unwrap();
        let empty = find_widget(content.upcast_ref(), &|widget| {
            widget.is::<adw::StatusPage>()
        })
        .and_downcast::<adw::StatusPage>()
        .unwrap();
        let queue = empty.parent().and_downcast::<gtk::Stack>().unwrap();
        let files = queue
            .child_by_name("files")
            .and_downcast::<gtk::ScrolledWindow>()
            .unwrap()
            .child()
            .and_downcast::<gtk::ListView>()
            .unwrap()
            .model()
            .unwrap();
        let trash_icon = find_widget(content.upcast_ref(), &|widget| {
            widget
                .downcast_ref::<gtk::Image>()
                .is_some_and(|image| image.icon_name().as_deref() == Some("user-trash-symbolic"))
        })
        .unwrap();
        assert!(trash_icon.has_css_class("error"));
        let sidebar_body = sidebar.content().unwrap();
        let select_all = sidebar_body
            .first_child()
            .and_downcast::<gtk::CheckButton>()
            .unwrap();
        let scroll = sidebar_body
            .last_child()
            .and_downcast::<gtk::ScrolledWindow>()
            .unwrap();
        let list = scroll
            .child()
            .and_downcast::<gtk::Viewport>()
            .unwrap()
            .child()
            .and_downcast::<gtk::ListBox>()
            .unwrap();

        wait_until(|| sidebar.width() >= 270);
        let before = sidebar.width();
        paned.set_position(320);
        wait_until(|| sidebar.width() > before);

        let list_in_db = || open_state(&database).unwrap().folders().unwrap();
        assert_eq!(title.title(), "Review");
        assert_eq!(queue.visible_child_name().as_deref(), Some("empty"));
        assert_eq!(empty.title(), "Select folders for review");
        kept.set_active(true);
        assert_eq!(title.title(), "Kept Files");
        wait_until(|| files.n_items() == 2 && select_all.is_sensitive());
        assert!(select_all.is_active());
        assert!(list_in_db().iter().all(|folder| !folder.enabled));
        let download_check = list
            .row_at_index(0)
            .unwrap()
            .child()
            .unwrap()
            .first_child()
            .and_downcast::<gtk::CheckButton>()
            .unwrap();
        download_check.set_active(false);
        wait_until(|| files.n_items() == 1 && select_all.is_sensitive());
        assert!(select_all.is_inconsistent());
        kept.set_active(false);
        assert_eq!(title.title(), "Review");
        wait_until(|| select_all.is_sensitive());
        assert!(!select_all.is_active());
        assert_eq!(empty.title(), "Select folders for review");

        kept.set_active(true);
        wait_until(|| files.n_items() == 2 && select_all.is_sensitive());
        assert!(select_all.is_active());
        select_all.set_active(false);
        wait_until(|| files.n_items() == 0 && select_all.is_sensitive());
        assert_eq!(empty.title(), "No kept files to display");
        kept.set_active(false);
        wait_until(|| select_all.is_sensitive());

        select_all.set_active(true);
        wait_until(|| select_all.is_sensitive());
        assert!(list_in_db().iter().all(|folder| folder.enabled));
        assert_eq!(empty.title(), "No files currently for review");
        assert_eq!(queue.visible_child_name().as_deref(), Some("empty"));

        let added_row = list.row_at_index(2).unwrap().child().unwrap();
        assert!(
            added_row
                .last_child()
                .and_downcast::<gtk::Button>()
                .is_some()
        );
        let context_click = added_row
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(|controller| controller.ok().and_downcast::<gtk::GestureClick>())
            .find(|gesture| gesture.button() == 3)
            .unwrap();
        context_click.emit_by_name::<()>("pressed", &[&1i32, &12f64, &12f64]);
        let menu = added_row
            .last_child()
            .and_downcast::<gtk::PopoverMenu>()
            .unwrap();
        let menu_item = find_widget(menu.upcast_ref(), &|widget| {
            widget.type_().name() == "GtkModelButton"
                && widget.property::<Option<String>>("text").as_deref() == Some("Remove from List")
        })
        .unwrap();
        assert!(menu_item.activate());
        wait_until(|| list_in_db().len() == 3 && select_all.is_sensitive());
        assert!(
            !list_in_db()
                .iter()
                .any(|folder| folder.path == added.as_os_str().as_bytes())
        );
        assert_eq!(fs::read_to_string(file).unwrap(), "example");

        let remaining_row = list.row_at_index(2).unwrap().child().unwrap();
        let minus = remaining_row
            .last_child()
            .and_downcast::<gtk::Button>()
            .unwrap();
        minus.emit_clicked();
        wait_until(|| list_in_db().len() == 2 && select_all.is_sensitive());
        assert!(second.is_dir());

        select_all.set_active(false);
        wait_until(|| select_all.is_sensitive());
        assert!(list_in_db().iter().all(|folder| !folder.enabled));
        window.close();

        {
            let mut state = open_state(&database).unwrap();
            let batch = state
                .begin_trash_batch([b"interrupted".as_slice()])
                .unwrap();
            state.start_trash_item(batch, 0).unwrap();
        }
        let reopened = build_window(&app, database.clone(), defaults);
        let notice = find_widget(reopened.upcast_ref(), &|widget| widget.is::<adw::Banner>())
            .and_downcast::<adw::Banner>()
            .unwrap();
        assert!(notice.is_revealed());
        assert!(notice.title().contains("Files with unknown outcomes: 1"));
        let reopened_list =
            find_widget(reopened.upcast_ref(), &|widget| widget.is::<gtk::ListBox>())
                .and_downcast::<gtk::ListBox>()
                .unwrap();
        assert!(reopened_list.row_at_index(1).is_some());
        assert!(reopened_list.row_at_index(2).is_none());
        let child = root.0.join("Downloads/Project");
        fs::create_dir(&child).unwrap();
        fs::create_dir(child.join("Nested")).unwrap();
        let subfolders = find_widget(reopened.upcast_ref(), &|widget| {
            widget.is::<gtk::Expander>()
        })
        .and_downcast::<gtk::Expander>()
        .unwrap();
        assert!(!subfolders.is_visible());
        let downloads = reopened_list
            .row_at_index(0)
            .unwrap()
            .child()
            .unwrap()
            .first_child()
            .and_downcast::<gtk::CheckButton>()
            .unwrap();
        downloads.set_active(true);
        wait_until(|| subfolders.is_visible() && subfolders.is_sensitive());
        let add = find_widget(subfolders.upcast_ref(), &|widget| {
            widget
                .downcast_ref::<gtk::Button>()
                .is_some_and(|button| button.label().as_deref() == Some("Add to Review"))
        })
        .and_downcast::<gtk::Button>()
        .unwrap();
        assert_eq!(list_in_db().len(), 2);
        assert!(reopened_list.row_at_index(2).is_none());
        add.emit_clicked();
        wait_until(|| subfolders.is_visible() && subfolders.is_sensitive());
        assert!(reopened_list.row_at_index(2).is_some());
        assert!(
            list_in_db()
                .iter()
                .any(|folder| folder.path == child.as_os_str().as_bytes() && folder.enabled)
        );
        assert!(
            find_widget(subfolders.upcast_ref(), &|widget| {
                widget.downcast_ref::<gtk::Label>().is_some_and(|label| {
                    label.label().as_str() == display_path(&child.join("Nested"))
                })
            })
            .is_some()
        );
        reopened.close();
    }

    fn find_widget(
        widget: &gtk::Widget,
        matches: &impl Fn(&gtk::Widget) -> bool,
    ) -> Option<gtk::Widget> {
        if matches(widget) {
            return Some(widget.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(item) = find_widget(&current, matches) {
                return Some(item);
            }
            child = current.next_sibling();
        }
        None
    }

    fn wait_until(ready: impl Fn() -> bool) {
        let context = glib::MainContext::default();
        let start = Instant::now();
        while !ready() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "GTK operation did not finish"
            );
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    struct TempFolder(PathBuf);

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
