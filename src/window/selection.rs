use super::*;
use gtk::gdk;

fn source(mut widget: gtk::Widget) -> Option<gtk::Widget> {
    loop {
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            return label.is_selectable().then_some(widget);
        }
        if let Some(view) = widget.downcast_ref::<gtk::TextView>() {
            return (!view.is_editable()).then_some(widget);
        }
        if widget.is::<gtk::Editable>() || widget.is::<gtk::Button>() {
            return None;
        }
        widget = widget.parent()?;
    }
}

fn selected(widget: &gtk::Widget) -> Option<String> {
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        let (a, b) = label.selection_bounds()?;
        let text = label.text();
        return Some(
            text.chars()
                .skip(a.min(b) as usize)
                .take(a.abs_diff(b) as usize)
                .collect(),
        );
    }
    let view = widget.downcast_ref::<gtk::TextView>()?;
    if view.is_editable() {
        return None;
    }
    let buffer = view.buffer();
    let (a, b) = buffer.selection_bounds()?;
    Some(buffer.text(&a, &b, false).to_string())
}

fn selection_key(event: &gdk::KeyEvent) -> bool {
    use gdk::Key;
    event
        .modifier_state()
        .contains(gdk::ModifierType::SHIFT_MASK)
        && matches!(
            event.keyval(),
            Key::Left
                | Key::Right
                | Key::Up
                | Key::Down
                | Key::Home
                | Key::End
                | Key::Page_Up
                | Key::Page_Down
        )
}

impl ConduitWindow {
    /// One passive controller for the window. Creating a pooled message
    /// widget never adds handlers. Ignore programmatic selections and editors.
    pub(super) fn setup_copy_on_selection(&self) {
        let Some(settings) = self.imp().settings.borrow().clone() else {
            return;
        };
        let controller = gtk::EventControllerLegacy::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.downgrade();
        let pressed = glib::WeakRef::<gtk::Widget>::new();
        controller.connect_event(move |_, event| {
            let Some(window) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let primary = event
                .downcast_ref::<gdk::ButtonEvent>()
                .is_some_and(|b| b.button() == 1);
            let target = match event.event_type() {
                gdk::EventType::ButtonPress if primary => {
                    let widget = event
                        .position()
                        .filter(|_| settings.boolean(config::COPY_ON_SELECTION))
                        .and_then(|(x, y)| window.pick(x, y, gtk::PickFlags::DEFAULT))
                        .and_then(source);
                    pressed.set(widget.as_ref());
                    None
                }
                gdk::EventType::ButtonRelease if primary => {
                    let target = pressed.upgrade();
                    pressed.set(None);
                    target
                }
                gdk::EventType::KeyRelease
                    if event
                        .downcast_ref::<gdk::KeyEvent>()
                        .is_some_and(selection_key) =>
                {
                    window.focus().and_then(source)
                }
                _ => None,
            };
            if let Some(widget) = target {
                window.finish_selection(&widget);
            }
            glib::Propagation::Proceed
        });
        self.add_controller(controller);
    }

    fn finish_selection(&self, widget: &gtk::Widget) {
        let weak = self.downgrade();
        let target = widget.downgrade();
        glib::idle_add_local_once(move || {
            let (Some(window), Some(widget)) = (weak.upgrade(), target.upgrade()) else {
                return;
            };
            if !widget.is_mapped()
                || !widget.is_ancestor(&window)
                || !window
                    .imp()
                    .settings
                    .borrow()
                    .as_ref()
                    .is_some_and(|s| s.boolean(config::COPY_ON_SELECTION))
            {
                return;
            }
            if let Some(text) = selected(&widget).filter(|s| !s.is_empty()) {
                widget.clipboard().set_text(&text);
            }
        });
    }
}

#[cfg(test)]
mod graphical {
    use super::*;
    use crate::timeline::tests::{pump, pump_until, run_gtk_test};
    use crate::window::tests::graphical::ensure_test_window_resources;

    fn clipboard_text(label: &gtk::Label) -> String {
        let text = Rc::new(RefCell::new(None));
        let out = text.clone();
        label
            .clipboard()
            .read_text_async(None::<&gio::Cancellable>, move |result| {
                out.replace(Some(result.unwrap().unwrap().to_string()));
            });
        pump_until(2000, || text.borrow().is_some());
        text.take().unwrap()
    }

    #[test]
    fn copy_on_selection_respects_preference_and_ignores_editors() {
        run_gtk_test(|| {
            crate::http_client::ensure_tls_crypto_provider();
            ensure_test_window_resources();
            adw::init().unwrap();
            sourceview5::init();
            let window = glib::Object::new::<ConduitWindow>();
            let settings = window.imp().settings.borrow().clone().unwrap();
            let label = gtk::Label::new(Some("🍀 café hello"));
            label.set_selectable(true);
            let host = gtk::Box::new(gtk::Orientation::Vertical, 0);
            host.append(&label);
            window.set_content(Some(&host));
            window.present();
            pump_until(2000, || label.is_mapped());
            label.clipboard().set_text("original");
            settings
                .set_boolean(config::COPY_ON_SELECTION, false)
                .unwrap();
            label.select_region(2, 6);
            window.finish_selection(label.upcast_ref());
            pump(50);
            assert_eq!(clipboard_text(&label), "original");
            settings
                .set_boolean(config::COPY_ON_SELECTION, true)
                .unwrap();
            label.select_region(7, 12);
            pump(50);
            assert_eq!(clipboard_text(&label), "original");
            label.select_region(2, 6);
            window.finish_selection(label.upcast_ref());
            pump(50);
            assert_eq!(clipboard_text(&label), "café");
            label.select_region(0, 0);
            window.finish_selection(label.upcast_ref());
            pump(50);
            assert_eq!(clipboard_text(&label), "café");
            let editor = gtk::TextView::new();
            assert!(source(editor.clone().upcast()).is_none());
            assert!(source(gtk::PasswordEntry::new().upcast()).is_none());
            editor.set_editable(false);
            let buffer = editor.buffer();
            buffer.set_text("let x = 1;");
            buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
            assert_eq!(selected(editor.upcast_ref()).as_deref(), Some("let x = 1;"));
            window.close();
        });
    }
}
