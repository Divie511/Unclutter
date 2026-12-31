use super::{ReviewView, Update, refresh, run_job};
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

pub fn current_folder(view: &ReviewView) -> Option<Folder> {
    let index = view.folder_list.selected_row()?.index().checked_sub(1)?;
    usize::try_from(index)
        .ok()
        .and_then(|index| view.folders.borrow().get(index).cloned())
}

pub fn render(view: &Rc<ReviewView>, folders: Vec<Folder>) {
    let previous = current_folder(view).map(|folder| folder.path);
    view.rebuilding_folders.set(true);
    while let Some(row) = view.folder_list.first_child() {
        view.folder_list.remove(&row);
    }
    let all = gtk::Label::builder()
        .label("All Folders")
        .xalign(0.0)
        .margin_start(8)
        .margin_end(8)
        .margin_top(8)
        .margin_bottom(8)
        .build();
    view.folder_list.append(&all);

    let mut selected_index = 0;
    for (index, folder) in folders.iter().enumerate() {
        if previous.as_ref() == Some(&folder.path) {
            selected_index = index as i32 + 1;
        }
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
        view.folder_list.append(&row);

        let weak_view = Rc::downgrade(view);
        let path = folder.path.clone();
        check.connect_toggled(move |check| {
            if let Some(view) = weak_view.upgrade() {
                set_enabled(&view, path.clone(), check.is_active());
            }
        });
    }
    view.folders.replace(folders);
    view.folder_list
        .select_row(view.folder_list.row_at_index(selected_index).as_ref());
    view.rebuilding_folders.set(false);
}

pub fn connect_navigation(view: &Rc<ReviewView>) {
    let weak_view = Rc::downgrade(view);
    view.folder_list.connect_row_selected(move |_, row| {
        if let Some(view) = weak_view.upgrade()
            && row.is_some()
            && !view.rebuilding_folders.get()
        {
            refresh(&view);
        }
    });
}

pub fn choose(window: &adw::ApplicationWindow, view: &Rc<ReviewView>) {
    let dialog = gtk::FileDialog::builder()
        .title("Add a Folder to Review")
        .modal(true)
        .build();
    if let Some(folder) = current_folder(view) {
        dialog.set_initial_folder(Some(&gio::File::for_path(folder_path(&folder))));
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
