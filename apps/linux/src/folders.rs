use super::{ReviewView, Update, run_job};
use adw::prelude::*;
use gtk::glib;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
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

pub fn render(view: &Rc<ReviewView>, folders: Vec<Folder>) {
    close_menu(view);
    view.syncing_folder_checks.set(true);
    while let Some(row) = view.folder_list.first_child() {
        view.folder_list.remove(&row);
    }

    for folder in &folders {
        let path = folder_path(folder);
        let label = folder.label.clone().unwrap_or_else(|| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        });
        let check = gtk::CheckButton::builder()
            .active(folder.enabled)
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
        row.set_tooltip_text(Some(&path.to_string_lossy()));
        row.append(&check);
        row.append(&name);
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
        view.folder_list.append(&row);

        let weak_view = Rc::downgrade(view);
        let path = folder.path.clone();
        check.connect_toggled(move |check| {
            if let Some(view) = weak_view.upgrade() {
                set_enabled(&view, path.clone(), check.is_active());
            }
        });
    }
    let checked = folders.iter().filter(|folder| folder.enabled).count();
    view.select_folders
        .set_active(checked > 0 && checked == folders.len());
    view.select_folders
        .set_inconsistent(checked > 0 && checked < folders.len());
    view.folders.replace(folders);
    view.syncing_folder_checks.set(false);
}

pub fn connect_select_all(view: &Rc<ReviewView>) {
    let weak_view = Rc::downgrade(view);
    view.select_folders.connect_toggled(move |check| {
        if let Some(view) = weak_view.upgrade()
            && !view.syncing_folder_checks.get()
        {
            let enabled = check.is_active();
            run_job(&view, "Saving folders…", move |state, _| {
                state.set_all_folders_enabled(enabled)?;
                Ok(Update::Folders(state.folders()?))
            });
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
    let weak_popover = popover.downgrade();
    remove.connect_activate(move |_, _| {
        if let Some(popover) = weak_popover.upgrade() {
            popover.popdown();
        }
        if let Some(view) = weak_view.upgrade() {
            remove_folder(&view, path.clone());
        }
    });
    actions.add_action(&remove);
    popover.insert_action_group("folder", Some(&actions));

    popover.connect_closed(|popover| {
        if popover.parent().is_some() {
            popover.unparent();
        }
    });
    popover.set_parent(anchor);
    popover.popup();
    view.folder_menu.replace(Some(popover));
}

pub fn close_menu(view: &ReviewView) {
    if let Some(popover) = view.folder_menu.take() {
        popover.popdown();
        if popover.parent().is_some() {
            popover.unparent();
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

        let database = root.0.join("state.sqlite3");
        open_state(&database)
            .unwrap()
            .set_folder_enabled(added.as_os_str().as_bytes(), false)
            .unwrap();
        let app = adw::Application::builder()
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let window = build_window(&app, database.clone(), defaults);

        let paned = window.content().and_downcast::<gtk::Paned>().unwrap();
        let sidebar = paned
            .start_child()
            .and_downcast::<adw::ToolbarView>()
            .unwrap();
        assert!(
            paned
                .end_child()
                .and_downcast::<adw::ToolbarView>()
                .is_some()
        );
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

        select_all.set_active(true);
        wait_until(|| select_all.is_sensitive());
        let list_in_db = || open_state(&database).unwrap().folders().unwrap();
        assert!(list_in_db().iter().all(|folder| folder.enabled));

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
        menu.activate_action("folder.remove", None).unwrap();
        wait_until(|| select_all.is_sensitive());
        assert_eq!(list_in_db().len(), 2);
        assert_eq!(fs::read_to_string(file).unwrap(), "example");

        select_all.set_active(false);
        wait_until(|| select_all.is_sensitive());
        assert!(list_in_db().iter().all(|folder| !folder.enabled));
        window.close();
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
