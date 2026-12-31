//! Moves the media viewer into a maximized window of its own and back. There
//! is one viewer: popping out reparents its widgets, so the gallery, zoom,
//! loaded image and a playing video carry over, and the main window returns
//! to the conversation. Closing the popout closes the viewer.

use super::*;

impl ConduitWindow {
    pub(super) fn media_popped_out(&self) -> bool {
        self.imp()
            .media_viewer
            .borrow()
            .as_ref()
            .is_some_and(|viewer| viewer.popout.is_some())
    }

    /// The window that shows the media viewer, for dialogs to attach to.
    pub(super) fn media_viewer_window(&self) -> gtk::Window {
        self.imp()
            .media_viewer
            .borrow()
            .as_ref()
            .and_then(|viewer| viewer.popout.clone())
            .unwrap_or_else(|| self.clone().upcast())
    }

    /// Whether the shown image is larger than its viewport, so dragging pans.
    pub(super) fn media_image_overflows(&self) -> bool {
        self.imp()
            .media_viewer
            .borrow()
            .as_ref()
            .is_some_and(|viewer| {
                let scroller = &viewer.image_scroller;
                viewer.content_stack.visible_child_name().as_deref() == Some("image")
                    && [scroller.hadjustment(), scroller.vadjustment()]
                        .iter()
                        .any(|adjustment| adjustment.upper() > adjustment.page_size())
            })
    }

    pub(super) fn media_key_pressed(
        &self,
        key: gtk::gdk::Key,
        state: gtk::gdk::ModifierType,
    ) -> glib::Propagation {
        use gtk::gdk::Key as K;
        if state.contains(gtk::gdk::ModifierType::CONTROL_MASK) && self.telegram_keys_enabled() {
            match key {
                K::s => self.save_current_media(),
                K::plus | K::equal | K::KP_Add => self.adjust_media_zoom(1.25),
                K::minus | K::KP_Subtract => self.adjust_media_zoom(0.8),
                K::_0 | K::KP_0 => self.reset_media_zoom(),
                K::w | K::F4 => self.close_media_viewer(),
                _ => return glib::Propagation::Proceed,
            }
            return glib::Propagation::Stop;
        }
        match key {
            gtk::gdk::Key::Escape => self.close_media_viewer(),
            gtk::gdk::Key::Left => self.navigate_media(-1),
            gtk::gdk::Key::Right => self.navigate_media(1),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    pub(super) fn pop_out_media_viewer(&self) {
        let popout = gtk::Window::builder()
            .default_width(1024)
            .default_height(768)
            .maximized(true)
            .build();
        let (surface_stack, root) = {
            let mut viewer_ref = self.imp().media_viewer.borrow_mut();
            let Some(viewer) = viewer_ref.as_mut().filter(|viewer| viewer.popout.is_none()) else {
                return;
            };
            popout.set_title(Some(&viewer.title.label()));
            // The window has its own close button.
            viewer.close_button.set_visible(false);
            viewer.popout_button.set_visible(false);
            viewer.popout = Some(popout.clone());
            (viewer.surface_stack.clone(), viewer.root.clone())
        };

        surface_stack.set_visible_child_name(self.active_surface_name());
        surface_stack.remove(&root);
        self.imp().message_status_label.set_visible(true);
        self.sync_workspace_chrome();
        popout.set_child(Some(&root));

        let weak_window = self.downgrade();
        popout.connect_close_request(move |_| {
            if let Some(window) = weak_window.upgrade() {
                window.close_media_viewer();
            }
            glib::Propagation::Proceed
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_window = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            weak_window
                .upgrade()
                .map_or(glib::Propagation::Proceed, |window| {
                    window.media_key_pressed(key, state)
                })
        });
        popout.add_controller(keys);
        popout.present();
    }

    /// Takes the viewer back into the main window, still hidden, and closes
    /// its popout. Does nothing while it is docked.
    pub(super) fn dock_media_viewer(&self) {
        let (popout, surface_stack, root) = {
            let mut viewer_ref = self.imp().media_viewer.borrow_mut();
            let Some(viewer) = viewer_ref.as_mut() else {
                return;
            };
            let Some(popout) = viewer.popout.take() else {
                return;
            };
            viewer.close_button.set_visible(true);
            viewer.popout_button.set_visible(true);
            (popout, viewer.surface_stack.clone(), viewer.root.clone())
        };
        popout.set_child(None::<&gtk::Widget>);
        surface_stack.add_named(&root, Some("media"));
        popout.destroy();
    }
}

#[cfg(test)]
#[path = "media_popout_tests.rs"]
pub(super) mod tests;
