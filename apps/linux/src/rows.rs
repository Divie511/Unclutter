use adw::prelude::*;
use gtk::glib;
use unclutter_core::ReviewFile;

pub struct QueueRow {
    pub file: ReviewFile,
    pub label: String,
    pub tooltip: String,
}

pub fn filename_list(selection: &gtk::MultiSelection) -> gtk::ListView {
    let factory = gtk::SignalListItemFactory::new();
    let weak_selection = selection.downgrade();
    factory.connect_setup(move |_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        let check = gtk::CheckButton::new();
        let label = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .hexpand(true)
            .build();
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_margin_start(6);
        row.set_margin_end(8);
        row.set_margin_top(4);
        row.set_margin_bottom(4);
        row.append(&check);
        row.append(&label);
        item.set_child(Some(&row));

        item.bind_property("selected", &check, "active")
            .sync_create()
            .build();
        let weak_item = item.downgrade();
        let weak_selection = weak_selection.clone();
        check.connect_toggled(move |check| {
            let (Some(item), Some(selection)) = (weak_item.upgrade(), weak_selection.upgrade())
            else {
                return;
            };
            let position = item.position();
            if position >= selection.n_items() || check.is_active() == item.is_selected() {
                return;
            }
            if check.is_active() {
                selection.select_item(position, false);
            } else {
                selection.unselect_item(position);
            }
        });
    });
    factory.connect_bind(|_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        let model = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
        let row = model.borrow::<QueueRow>();
        let content = item.child().and_downcast::<gtk::Box>().unwrap();
        let check = content
            .first_child()
            .and_downcast::<gtk::CheckButton>()
            .unwrap();
        let label = content.last_child().and_downcast::<gtk::Label>().unwrap();
        label.set_label(&row.label);
        content.set_tooltip_text(Some(&row.tooltip));
        check.update_property(&[gtk::accessible::Property::Label(&format!(
            "Select {}",
            row.file.filename
        ))]);
    });
    gtk::ListView::new(Some(selection.clone()), Some(factory))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toggle_select_all;

    #[gtk::test]
    #[ignore = "requires a GTK display"]
    fn row_checkboxes_share_selection_with_select_all() {
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        for (key, filename) in [(1, "first.txt"), (2, "second.txt")] {
            model.append(&glib::BoxedAnyObject::new(QueueRow {
                file: ReviewFile {
                    key: vec![key],
                    filename: filename.into(),
                },
                label: filename.into(),
                tooltip: filename.into(),
            }));
        }
        let selection = gtk::MultiSelection::new(Some(model));
        let list = filename_list(&selection);
        let window = gtk::Window::builder()
            .default_width(300)
            .default_height(200)
            .child(&list)
            .build();
        window.present();
        let context = glib::MainContext::default();
        let start = std::time::Instant::now();
        let check = loop {
            if let Some(check) = first_checkbox(list.upcast_ref()) {
                break check;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(3),
                "list row was not realized"
            );
            context.iteration(false);
        };

        check.set_active(true);
        assert!(selection.is_selected(0));
        assert!(!selection.is_selected(1));
        toggle_select_all(&selection);
        assert_eq!(selection.selection().size(), 2);
        toggle_select_all(&selection);
        assert_eq!(selection.selection().size(), 0);
        assert!(!check.is_active());
        window.close();
    }

    fn first_checkbox(widget: &gtk::Widget) -> Option<gtk::CheckButton> {
        if let Some(check) = widget.downcast_ref::<gtk::CheckButton>() {
            return Some(check.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(check) = first_checkbox(&current) {
                return Some(check);
            }
            child = current.next_sibling();
        }
        None
    }
}
