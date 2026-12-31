mod range;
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
        let selection = Rc::new(RefCell::new(None::<range::Range>));
        let scroll = Rc::new(RefCell::new(None::<glib::SourceId>));
        controller.connect_event(move |_, event| {
            let Some(window) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if matches!(
                event.event_type(),
                gdk::EventType::ButtonRelease
                    | gdk::EventType::ButtonPress
                    | gdk::EventType::KeyPress
                    | gdk::EventType::MotionNotify
            ) {
                if let Some(id) = scroll.take() {
                    id.remove();
                }
            }
            let primary = event
                .downcast_ref::<gdk::ButtonEvent>()
                .is_some_and(|b| b.button() == 1);
            let target = match event.event_type() {
                gdk::EventType::ButtonPress => {
                    selection.take();
                    pressed.set(None);
                    if !primary {
                        return glib::Propagation::Proceed;
                    }
                    if let Some(point) = event.position() {
                        let widget = window
                            .pick(point.0, point.1, gtk::PickFlags::DEFAULT)
                            .and_then(source);
                        if !event.modifier_state().intersects(
                            gdk::ModifierType::SHIFT_MASK
                                | gdk::ModifierType::CONTROL_MASK
                                | gdk::ModifierType::ALT_MASK,
                        ) {
                            selection.replace(
                                widget.as_ref().and_then(|w| range::Range::begin(w, point)),
                            );
                        }
                        if settings.boolean(config::COPY_ON_SELECTION) {
                            pressed.set(widget.as_ref());
                        }
                    }
                    None
                }
                gdk::EventType::MotionNotify
                    if event
                        .modifier_state()
                        .contains(gdk::ModifierType::BUTTON1_MASK) =>
                {
                    if let Some(sel) = selection.borrow_mut().as_mut().filter(|s| s.dragging) {
                        if let Some(point) = event.position() {
                            sel.update(&window, point);
                            if sel.active {
                                if let Some((adjustment, step)) = sel.edge_scroll(&window, point.1)
                                {
                                    let weak = window.downgrade();
                                    let range = Rc::downgrade(&selection);
                                    let timer = Rc::downgrade(&scroll);
                                    let id = glib::timeout_add_local(
                                        std::time::Duration::from_millis(32),
                                        move || {
                                            if let (Some(w), Some(state)) =
                                                (weak.upgrade(), range.upgrade())
                                            {
                                                if let Some(s) =
                                                    state.borrow_mut().as_mut().filter(|s| {
                                                        s.dragging && s.active && w.is_active()
                                                    })
                                                {
                                                    let old = adjustment.value();
                                                    adjustment.set_value(old + step);
                                                    s.update(&w, point);
                                                    if adjustment.value() != old {
                                                        return glib::ControlFlow::Continue;
                                                    }
                                                }
                                            }
                                            if let Some(timer) = timer.upgrade() {
                                                timer.take();
                                            }
                                            glib::ControlFlow::Break
                                        },
                                    );
                                    scroll.replace(Some(id));
                                }
                            }
                        }
                        if sel.active {
                            return glib::Propagation::Stop;
                        }
                    }
                    None
                }
                gdk::EventType::ButtonRelease if primary => {
                    let target = pressed.upgrade();
                    pressed.set(None);
                    let mut state = selection.borrow_mut();
                    if let Some(sel) = state.as_mut() {
                        if let Some(point) = event.position() {
                            sel.update(&window, point);
                        }
                        sel.dragging = false;
                        if sel.active {
                            let weak = window.downgrade();
                            let selection = selection.clone();
                            let auto =
                                target.is_some() && settings.boolean(config::COPY_ON_SELECTION);
                            glib::idle_add_local_once(move || {
                                if let (Some(w), Some(s)) = (
                                    weak.upgrade(),
                                    selection
                                        .borrow()
                                        .as_ref()
                                        .filter(|s| s.active && !s.dragging),
                                ) {
                                    s.clear_native();
                                    if auto
                                        && w.imp()
                                            .settings
                                            .borrow()
                                            .as_ref()
                                            .is_some_and(|s| s.boolean(config::COPY_ON_SELECTION))
                                    {
                                        s.copy(&w);
                                    }
                                }
                            });
                            return glib::Propagation::Proceed;
                        }
                    }
                    state.take();
                    target
                }
                gdk::EventType::KeyPress => {
                    if let Some(key) = event.downcast_ref::<gdk::KeyEvent>() {
                        if matches!(key.keyval(), gdk::Key::Control_L | gdk::Key::Control_R) {
                            return glib::Propagation::Proceed;
                        }
                        if key.keyval() == gdk::Key::c
                            && event
                                .modifier_state()
                                .contains(gdk::ModifierType::CONTROL_MASK)
                            && selection.borrow().as_ref().is_some_and(|s| s.copy(&window))
                        {
                            return glib::Propagation::Stop;
                        }
                        selection.take();
                    }
                    None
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
        // Require consent both when the selection ends and when GTK has
        // finished updating the widget. An idle task can run much later.
        if !self
            .imp()
            .settings
            .borrow()
            .as_ref()
            .is_some_and(|s| s.boolean(config::COPY_ON_SELECTION))
        {
            return;
        }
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
    fn copy_on_selection_spans_unicode_labels_and_code_in_both_directions() {
        run_gtk_test(|| {
            crate::http_client::ensure_tls_crypto_provider();
            ensure_test_window_resources();
            adw::init().unwrap();
            sourceview5::init();
            let window = glib::Object::new::<ConduitWindow>();
            let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
            list.add_css_class("conduit-timeline");
            let first = gtk::Label::new(Some("🍀 café"));
            let last = gtk::Label::new(Some("end"));
            first.set_selectable(true);
            last.set_selectable(true);
            let code = gtk::TextView::new();
            code.set_editable(false);
            code.buffer().set_text("let n = 2;");
            for (i, body) in [
                first.upcast_ref::<gtk::Widget>(),
                code.upcast_ref(),
                last.upcast_ref(),
            ]
            .into_iter()
            .enumerate()
            {
                let row = gtk::Box::new(gtk::Orientation::Vertical, 0);
                row.set_widget_name(&format!("170000000{i}.000000"));
                let columns = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                columns.add_css_class("timeline-message-columns");
                let bubble = gtk::Box::new(gtk::Orientation::Vertical, 0);
                bubble.add_css_class("chat-bubble");
                bubble.append(&gtk::Label::new(Some("author and timestamp")));
                bubble.append(body);
                bubble.append(&gtk::Button::with_label("reaction"));
                columns.append(&bubble);
                row.append(&columns);
                list.append(&row);
            }
            window.set_content(Some(&list));
            window.present();
            pump_until(2000, || last.is_mapped() && last.width() > 0);
            let a = first.compute_bounds(&window).unwrap();
            let b = last.compute_bounds(&window).unwrap();
            let start = (a.x() as f64, (a.y() + a.height() / 2.) as f64);
            let end = (
                (b.x() + b.width() + 1.) as f64,
                (b.y() + b.height() / 2.) as f64,
            );
            for (origin, from, to) in [(&first, start, end), (&last, end, start)] {
                let mut selected = range::Range::begin(origin.upcast_ref(), from).unwrap();
                selected.update(&window, to);
                assert!(selected.copy(&window));
                assert_eq!(clipboard_text(&first), "🍀 café\nlet n = 2;\nend");
                drop(selected);
                assert!(first.attributes().is_none());
                assert!(code.buffer().start_iter().tags().is_empty());
            }
            window.close();
        });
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
