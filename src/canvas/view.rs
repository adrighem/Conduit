//! The canvas page of a conversation: header chrome, the rendered document
//! and its loading, empty and failure states.
//!
//! [`CanvasView`] owns the page widgets from the window template and the
//! widget tree of the one canvas it shows. Showing the same
//! `Arc<CanvasDocument>` again keeps that tree, so re-selecting a loaded tab
//! builds nothing. It fetches nothing itself: the window sends the runtime
//! commands and hands image textures to [`CanvasView::set_texture`].

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::gdk;

use super::document::CanvasDocument;
use super::error::CanvasError;
use super::render::{render_document, CanvasRender, LinkHandler};

/// Template children of the canvas page.
pub(crate) struct CanvasWidgets {
    pub(crate) title: gtk::Label,
    pub(crate) edited: gtk::Label,
    pub(crate) reload: gtk::Button,
    pub(crate) open_in_slack: gtk::Button,
    /// Scrolls the document; reset when another canvas replaces the shown one.
    pub(crate) scroller: gtk::ScrolledWindow,
    pub(crate) document_box: gtk::Box,
    pub(crate) state_stack: gtk::Stack,
    pub(crate) status_page: adw::StatusPage,
}

/// What the window wires to the page's buttons.
pub(crate) struct CanvasCallbacks {
    pub(crate) on_link: LinkHandler,
    /// Reload and retry: refetch the shown canvas.
    pub(crate) on_reload: Rc<dyn Fn()>,
    /// Open the shown canvas's permalink in Slack.
    pub(crate) on_open_in_slack: Rc<dyn Fn()>,
}

/// Header facts of a loaded canvas.
#[derive(Clone, Debug, Default)]
pub(crate) struct CanvasHeader {
    pub(crate) title: String,
    pub(crate) permalink: Option<String>,
    /// Slack's edit timestamp, unix seconds.
    pub(crate) edited: Option<u64>,
}

/// The widget tree of the canvas on screen.
struct ShownDocument {
    file_id: String,
    header: CanvasHeader,
    document: Arc<CanvasDocument>,
    render: CanvasRender,
    image_keys: HashSet<String>,
}

pub(crate) struct CanvasView {
    widgets: CanvasWidgets,
    on_link: LinkHandler,
    retry_button: gtk::Button,
    status_open_button: gtk::Button,
    shown: RefCell<Option<ShownDocument>>,
    permalink: RefCell<Option<String>>,
    /// Bumped on every build, so a late texture for a replaced tree is
    /// dropped.
    generation: Cell<u64>,
}

impl std::fmt::Debug for CanvasView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CanvasView")
            .field("shown_file_id", &self.shown_file_id())
            .finish_non_exhaustive()
    }
}

impl CanvasView {
    pub(crate) fn new(widgets: CanvasWidgets, callbacks: CanvasCallbacks) -> Rc<Self> {
        let retry_button = gtk::Button::with_label(&gettext("Try Again"));
        retry_button.add_css_class("pill");
        retry_button.add_css_class("suggested-action");
        let status_open_button = gtk::Button::with_label(&gettext("Open in Slack"));
        status_open_button.add_css_class("pill");
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        actions.set_halign(gtk::Align::Center);
        actions.append(&retry_button);
        actions.append(&status_open_button);
        widgets.status_page.set_child(Some(&actions));
        for button in [&widgets.reload, &retry_button] {
            let on_reload = callbacks.on_reload.clone();
            button.connect_clicked(move |_| on_reload());
        }
        for button in [&widgets.open_in_slack, &status_open_button] {
            let on_open = callbacks.on_open_in_slack.clone();
            button.connect_clicked(move |_| on_open());
        }
        Rc::new(Self {
            widgets,
            on_link: callbacks.on_link,
            retry_button,
            status_open_button,
            shown: RefCell::default(),
            permalink: RefCell::default(),
            generation: Cell::new(0),
        })
    }

    /// The file id whose widget tree is kept, if any.
    pub(crate) fn shown_file_id(&self) -> Option<String> {
        self.shown
            .borrow()
            .as_ref()
            .map(|shown| shown.file_id.clone())
    }

    pub(crate) fn permalink(&self) -> Option<String> {
        self.permalink.borrow().clone()
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation.get()
    }

    /// Whether the shown tree waits for image `key`: a set lookup, so the
    /// window can ask for every arrived asset.
    pub(crate) fn uses_image(&self, key: &str) -> bool {
        self.shown
            .borrow()
            .as_ref()
            .is_some_and(|shown| shown.image_keys.contains(key))
    }

    /// Shows `texture` in the slots for `key` of the tree built in
    /// `generation`; a texture for a replaced tree is ignored.
    pub(crate) fn set_texture(&self, generation: u64, key: &str, texture: &gdk::Texture) {
        if generation != self.generation.get() {
            return;
        }
        if let Some(shown) = self.shown.borrow().as_ref() {
            shown.render.set_texture(key, texture);
        }
    }

    pub(crate) fn mark_image_failed(&self, key: &str) {
        if let Some(shown) = self.shown.borrow().as_ref() {
            shown.render.mark_failed(key);
        }
    }

    /// Whether the tree of `file_id` is what the page shows right now, as
    /// opposed to a loading or failure state.
    pub(crate) fn shows_document(&self, file_id: &str) -> bool {
        self.shown_file_id().as_deref() == Some(file_id)
            && self.widgets.state_stack.visible_child_name().as_deref() == Some("document")
    }

    /// Shows the canvas `title` as loading; nothing to reload meanwhile.
    pub(crate) fn show_loading(&self, title: &str) {
        self.set_header(&CanvasHeader {
            title: title.to_string(),
            ..CanvasHeader::default()
        });
        self.widgets.reload.set_sensitive(false);
        self.show_status(&gettext("Loading Canvas"), "", Buttons::None);
    }

    /// Shows the kept tree again when it belongs to `file_id`, without
    /// building anything; the "Edited 5m" label is recomputed against the
    /// clock. Returns whether it did.
    pub(crate) fn show_kept(&self, file_id: &str) -> bool {
        let header = self
            .shown
            .borrow()
            .as_ref()
            .filter(|shown| shown.file_id == file_id)
            .map(|shown| shown.header.clone());
        let Some(header) = header else {
            return false;
        };
        self.set_header(&header);
        self.widgets.reload.set_sensitive(true);
        self.widgets.state_stack.set_visible_child_name("document");
        true
    }

    /// Shows a loaded canvas. Builds its widgets unless the same document is
    /// already shown; returns the image keys of a fresh build (for the
    /// window to request), `None` when the tree was kept.
    pub(crate) fn show_document(
        &self,
        file_id: &str,
        header: CanvasHeader,
        document: &Arc<CanvasDocument>,
    ) -> Option<Vec<String>> {
        self.set_header(&header);
        self.widgets.reload.set_sensitive(true);
        if document.is_empty() {
            self.drop_shown();
            self.show_status(
                &gettext("Empty Canvas"),
                &gettext("This canvas has no content yet."),
                Buttons::Open,
            );
            return None;
        }
        self.widgets.state_stack.set_visible_child_name("document");
        let kept = self.shown.borrow().as_ref().is_some_and(|shown| {
            shown.file_id == file_id && Arc::ptr_eq(&shown.document, document)
        });
        if kept {
            if let Some(shown) = self.shown.borrow_mut().as_mut() {
                shown.header = header;
            }
            return None;
        }
        // Another canvas opens at its top; a rebuild of the same one (an
        // edit arrived) keeps the reader's place.
        let same_canvas = self.shown_file_id().as_deref() == Some(file_id);
        self.drop_shown();
        let render = render_document(document, self.on_link.clone());
        self.widgets.document_box.append(render.root());
        if !same_canvas {
            self.widgets.scroller.vadjustment().set_value(0.0);
        }
        self.generation.set(self.generation.get() + 1);
        let keys = render.image_keys();
        *self.shown.borrow_mut() = Some(ShownDocument {
            file_id: file_id.to_string(),
            header,
            document: document.clone(),
            render,
            image_keys: keys.iter().cloned().collect(),
        });
        Some(keys)
    }

    /// Shows why the canvas could not be loaded. A hidden canvas offers only
    /// Open in Slack; anything else may pass, so it offers a retry too.
    pub(crate) fn show_error(&self, error: &CanvasError) {
        self.widgets.reload.set_sensitive(true);
        match error {
            CanvasError::NoAccess => self.show_status(
                &gettext("No Access"),
                &gettext("You do not have access to this canvas. It may be private or deleted."),
                Buttons::Open,
            ),
            CanvasError::Network => self.show_status(
                &gettext("Canvas Unavailable"),
                &gettext("Slack could not be reached. Check your connection and try again."),
                Buttons::RetryAndOpen,
            ),
            CanvasError::TooLarge => self.show_status(
                &gettext("Canvas Too Large"),
                &gettext("This canvas is too large to show here. Open it in Slack instead."),
                Buttons::Open,
            ),
            CanvasError::Other(message) => self.show_status(
                &gettext("Canvas Unavailable"),
                message,
                Buttons::RetryAndOpen,
            ),
        }
    }

    /// Forgets the kept tree, for a workspace reset.
    pub(crate) fn clear(&self) {
        self.drop_shown();
        self.set_header(&CanvasHeader::default());
    }

    fn drop_shown(&self) {
        if let Some(shown) = self.shown.borrow_mut().take() {
            self.widgets.document_box.remove(shown.render.root());
        }
    }

    fn set_header(&self, header: &CanvasHeader) {
        self.widgets.title.set_label(&header.title);
        self.widgets.edited.set_label(&edited_label(header.edited));
        self.widgets.edited.set_visible(header.edited.is_some());
        self.permalink.replace(header.permalink.clone());
    }

    fn show_status(&self, title: &str, description: &str, buttons: Buttons) {
        let page = &self.widgets.status_page;
        page.set_title(title);
        page.set_description((!description.is_empty()).then_some(description));
        self.retry_button
            .set_visible(matches!(buttons, Buttons::RetryAndOpen));
        self.status_open_button
            .set_visible(!matches!(buttons, Buttons::None));
        self.widgets.state_stack.set_visible_child_name("status");
    }

    #[cfg(test)]
    pub(crate) fn shown_root(&self) -> Option<gtk::Box> {
        self.shown
            .borrow()
            .as_ref()
            .map(|shown| shown.render.root().clone())
    }

    #[cfg(test)]
    pub(crate) fn status_title(&self) -> String {
        self.widgets.status_page.title().to_string()
    }
}

#[derive(Clone, Copy)]
enum Buttons {
    None,
    Open,
    RetryAndOpen,
}

/// "Edited 5m" style text for Slack's edit timestamp.
fn edited_label(edited: Option<u64>) -> String {
    let Some(edited) = edited else {
        return String::new();
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    gettext("Edited {time}").replace(
        "{time}",
        &crate::secondary_views::relative_time(&edited.to_string(), now),
    )
}
