//! Saves the media viewer's current item and offers the saved copy: a toast
//! with **Open** right after the save, and **Show in Folder** in the context
//! menu for as long as the viewer stays open.

use super::*;

/// Longer than the default 5 s, so there is time to reach **Open**.
const SAVED_TOAST_SECONDS: u32 = 10;

impl ConduitWindow {
    pub(super) fn show_media_context_menu(&self, x: f64, y: f64) -> Option<gtk::Popover> {
        let viewer_ref = self.imp().media_viewer.borrow();
        let viewer = viewer_ref.as_ref()?;
        viewer.loaded_path.as_ref()?;
        let saved = viewer
            .gallery
            .get(viewer.index)
            .and_then(|item| viewer.saved_files.get(&item.url))
            .cloned();
        let popover = gtk::Popover::new();
        popover.set_parent(&viewer.content_stack);
        popover.set_has_arrow(true);
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        menu.set_margin_top(6);
        menu.set_margin_bottom(6);
        menu.set_margin_start(6);
        menu.set_margin_end(6);
        self.append_media_menu_item(&menu, &popover, &gettext("Save As…"), |window| {
            window.save_current_media();
        });
        if let Some(file) = saved {
            self.append_media_menu_item(
                &menu,
                &popover,
                &gettext("Show in Folder"),
                move |window| window.launch_saved_media(&file, FileLaunch::ShowInFolder),
            );
        }
        popover.set_child(Some(&menu));
        popover.popup();
        Some(popover)
    }

    fn append_media_menu_item(
        &self,
        menu: &gtk::Box,
        popover: &gtk::Popover,
        label: &str,
        activate: impl Fn(&Self) + 'static,
    ) {
        let button = gtk::Button::with_label(label);
        button.add_css_class("flat");
        let weak_window = self.downgrade();
        let weak_popover = popover.downgrade();
        button.connect_clicked(move |_| {
            if let Some(popover) = weak_popover.upgrade() {
                popover.popdown();
            }
            if let Some(window) = weak_window.upgrade() {
                activate(&window);
            }
        });
        menu.append(&button);
    }

    pub(super) fn save_current_media(&self) {
        let (source, item) = {
            let viewer_ref = self.imp().media_viewer.borrow();
            let Some(viewer) = viewer_ref.as_ref() else {
                return;
            };
            let Some(item) = viewer.gallery.get(viewer.index).cloned() else {
                return;
            };
            (viewer.loaded_path.clone(), item)
        };
        let Some(source) = source else {
            self.show_media_toast(adw::Toast::new(&gettext("Media is still loading")));
            return;
        };
        let name = Path::new(&item.name)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("media");
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Save Media As"))
            .initial_name(name)
            .accept_label(gettext("Save"))
            .modal(true)
            .build();
        let weak_window = self.downgrade();
        let parent = self.media_viewer_window();
        dialog.save(Some(&parent), gio::Cancellable::NONE, move |result| {
            if let (Ok(destination), Some(window)) = (result, weak_window.upgrade()) {
                window.copy_media(&source, destination, item.url);
            }
        });
    }

    /// Copies the media at `source`, loaded from `url`, to `destination`.
    pub(super) fn copy_media(&self, source: &Path, destination: gio::File, url: String) {
        let weak_window = self.downgrade();
        let saved = destination.clone();
        gio::File::for_path(source).copy_async(
            &destination,
            gio::FileCopyFlags::OVERWRITE,
            glib::Priority::DEFAULT,
            gio::Cancellable::NONE,
            None,
            move |result| {
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                match result {
                    Ok(()) => window.media_saved(url, saved),
                    Err(error) => window.report_media_failure(
                        &gettext("Could not save media: {error}")
                            .replace("{error}", error.message()),
                    ),
                }
            },
        );
    }

    fn media_saved(&self, url: String, file: gio::File) {
        self.set_status(&gettext("Media saved"));
        if !self.media_viewer_open() {
            return;
        }
        if let Some(viewer) = self.imp().media_viewer.borrow_mut().as_mut() {
            viewer.saved_files.insert(url, file.clone());
        }
        let name = file
            .basename()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let toast = adw::Toast::new(&gettext("“{name}” saved").replace("{name}", &name));
        toast.set_button_label(Some(&gettext("Open")));
        toast.set_timeout(SAVED_TOAST_SECONDS);
        let weak_window = self.downgrade();
        toast.connect_button_clicked(move |_| {
            if let Some(window) = weak_window.upgrade() {
                window.launch_saved_media(&file, FileLaunch::Open);
            }
        });
        self.show_media_toast(toast);
    }

    fn launch_saved_media(&self, file: &gio::File, launch: FileLaunch) {
        let parent = self.media_viewer_window();
        self.launch_file(file, launch, &parent, move |window, outcome| {
            if let ExternalLaunch::Failed(error) = outcome {
                let message = match launch {
                    FileLaunch::Open => gettext("Could not open the saved file: {error}"),
                    FileLaunch::ShowInFolder => gettext("Could not show the folder: {error}"),
                };
                window.report_media_failure(&message.replace("{error}", &error));
            }
        });
    }

    fn report_media_failure(&self, message: &str) {
        self.set_status(message);
        self.show_media_toast(adw::Toast::new(message));
    }

    /// Whether the viewer is up, docked or popped out.
    fn media_viewer_open(&self) -> bool {
        self.imp()
            .media_viewer
            .borrow()
            .as_ref()
            .is_some_and(|viewer| {
                viewer.popout.is_some()
                    || viewer.surface_stack.visible_child_name().as_deref() == Some("media")
            })
    }

    /// Shows `toast` in place of the previous one, unless the viewer was
    /// closed: it would then show up when the viewer next opens.
    fn show_media_toast(&self, toast: adw::Toast) {
        if !self.media_viewer_open() {
            return;
        }
        // File names and errors are not markup.
        toast.set_use_markup(false);
        let toasts = self
            .imp()
            .media_viewer
            .borrow()
            .as_ref()
            .map(|viewer| viewer.toasts.clone());
        if let Some(toasts) = toasts {
            toasts.dismiss_all();
            toasts.add_toast(toast);
        }
    }

    /// Closing the viewer ends its offers to open what was saved.
    pub(super) fn forget_saved_media(&self) {
        let toasts = self.imp().media_viewer.borrow_mut().as_mut().map(|viewer| {
            viewer.saved_files.clear();
            viewer.toasts.clone()
        });
        if let Some(toasts) = toasts {
            toasts.dismiss_all();
        }
    }
}

#[cfg(test)]
#[path = "media_save_tests.rs"]
mod tests;
