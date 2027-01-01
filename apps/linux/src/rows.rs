use adw::prelude::*;
use gtk::glib;
use std::cell::Cell;
use std::rc::Rc;
use unclutter_core::ReviewFile;
use unclutter_platform_linux::TrashTarget;

const CHECKBOX_INSET: i32 = 6;
const LIST_ROW_PADDING: i32 = 2;

pub struct QueueRow {
    pub file: ReviewFile,
    pub details: Option<String>,
    pub tooltip: String,
    pub trash_target: Option<TrashTarget>,
}

pub fn select_all_checkbox(selection: &gtk::MultiSelection) -> gtk::CheckButton {
    let check = gtk::CheckButton::builder()
        .label("Select All")
        .halign(gtk::Align::Start)
        .margin_start(CHECKBOX_INSET + LIST_ROW_PADDING)
        .build();
    let syncing = Rc::new(Cell::new(false));
    let weak_check = check.downgrade();
    let syncing_selection = syncing.clone();
    let sync = move |selection: &gtk::MultiSelection| {
        if let Some(check) = weak_check.upgrade() {
            let selected = selection.selection().size();
            let total = u64::from(selection.n_items());
            syncing_selection.set(true);
            check.set_active(selected > 0 && selected == total);
            check.set_inconsistent(selected > 0 && selected < total);
            syncing_selection.set(false);
        }
    };
    sync(selection);
    let sync_selection = sync.clone();
    selection.connect_selection_changed(move |selection, _, _| sync_selection(selection));
    selection.connect_items_changed(move |selection, _, _, _| sync(selection));

    let weak_selection = selection.downgrade();
    check.connect_toggled(move |check| {
        if !syncing.get()
            && let Some(selection) = weak_selection.upgrade()
        {
            if check.is_active() {
                selection.select_all();
            } else {
                selection.unselect_all();
            }
        }
    });
    check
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
        let details = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.append(&label);
        text.append(&details);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_margin_start(CHECKBOX_INSET);
        row.set_margin_end(8);
        row.set_margin_top(4);
        row.set_margin_bottom(4);
        row.append(&check);
        row.append(&text);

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
        let text = content.last_child().and_downcast::<gtk::Box>().unwrap();
        let label = text.first_child().and_downcast::<gtk::Label>().unwrap();
        label.set_label(&row.file.filename);
        let details = text.last_child().and_downcast::<gtk::Label>().unwrap();
        details.set_label(row.details.as_deref().unwrap_or(""));
        details.set_visible(row.details.is_some());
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

    #[gtk::test]
    #[ignore = "requires a GTK display"]
    fn row_checkboxes_share_selection_with_select_all() {
        adw::init().unwrap();
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        for (key, filename) in [(1, "first.txt"), (2, "second.txt")] {
            model.append(&glib::BoxedAnyObject::new(QueueRow {
                file: ReviewFile {
                    key: vec![key],
                    filename: filename.into(),
                    folder: None,
                },
                details: (key == 1).then(|| "~/Downloads".into()),
                tooltip: filename.into(),
                trash_target: None,
            }));
        }
        let selection = gtk::MultiSelection::new(Some(model));
        let select_all = select_all_checkbox(&selection);
        let list = filename_list(&selection);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.append(&select_all);
        content.append(&list);
        let window = gtk::Window::builder()
            .default_width(300)
            .default_height(200)
            .child(&content)
            .build();
        window.present();
        let context = glib::MainContext::default();
        let start = std::time::Instant::now();
        let check = loop {
            if let Some(check) = first_checkbox(list.upcast_ref())
                && check.width() > 0
                && select_all.width() > 0
            {
                break check;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(3),
                "list row was not realized"
            );
            context.iteration(false);
        };

        let header_bounds = select_all.compute_bounds(&content).unwrap();
        let checkbox_bounds = check.compute_bounds(&content).unwrap();
        assert!(
            (header_bounds.x() - checkbox_bounds.x()).abs() < 2.0,
            "header x = {}, row checkbox x = {}",
            header_bounds.x(),
            checkbox_bounds.x()
        );
        assert!(header_bounds.y() < checkbox_bounds.y());
        let text = check.next_sibling().and_downcast::<gtk::Box>().unwrap();
        let caption = text.last_child().and_downcast::<gtk::Label>().unwrap();
        assert_eq!(caption.label(), "~/Downloads");
        assert!(caption.is_visible());
        assert!(caption.has_css_class("caption"));

        check.set_active(true);
        assert!(selection.is_selected(0));
        assert!(!selection.is_selected(1));
        assert!(select_all.is_inconsistent());
        select_all.set_active(true);
        assert_eq!(selection.selection().size(), 2);
        assert!(!select_all.is_inconsistent());
        select_all.set_active(false);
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
