//! Canvas tabs of the visible conversation: the tab strip, the active tab and
//! the canvas page.
//!
//! The tab list derives from the conversation (`canvas_tabs()`) on every
//! `UiInvalidations::CANVAS` flush; the active tab is window view state, like
//! the search bar toggle, and never reaches `WorkspaceState`. Canvas work
//! queues only `CANVAS`, never `MAIN`, so the timeline does not rebind.

use super::*;
use crate::canvas::{
    CanvasCallbacks, CanvasDocument, CanvasError, CanvasHeader, CanvasView, CanvasWidgets,
    LinkHandler,
};
use crate::models::CanvasTab;
use crate::shortcuts::CONVERSATION_TAB_SHORTCUTS;

const MESSAGES_TOGGLE: &str = "messages";
const CANVAS_TOGGLE_PREFIX: &str = "canvas-";
const NEXT_TAB_ACTION: &str = "next-conversation-tab";
const PREVIOUS_TAB_ACTION: &str = "previous-conversation-tab";

/// The tab the conversation shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum CanvasTabSelection {
    #[default]
    Messages,
    Canvas {
        tab_id: String,
        file_id: String,
    },
}

impl CanvasTabSelection {
    fn of(tab: &CanvasTab) -> Self {
        Self::Canvas {
            tab_id: tab.tab_id.clone(),
            file_id: tab.file_id.clone(),
        }
    }

    pub(super) fn shows_file(&self, file_id: &str) -> bool {
        matches!(self, Self::Canvas { file_id: shown, .. } if shown == file_id)
    }

    /// Strip position: 0 for Messages, then one per tab. `None` when the
    /// canvas tab is no longer in `tabs`.
    fn position(&self, tabs: &[CanvasTab]) -> Option<usize> {
        match self {
            Self::Messages => Some(0),
            Self::Canvas { tab_id, file_id } => tabs
                .iter()
                .position(|tab| &tab.tab_id == tab_id && &tab.file_id == file_id)
                .map(|index| index + 1),
        }
    }

    fn at(position: usize, tabs: &[CanvasTab]) -> Self {
        position
            .checked_sub(1)
            .and_then(|index| tabs.get(index))
            .map_or(Self::Messages, Self::of)
    }

    /// The next (or previous) tab, wrapping around the strip.
    fn cycled(&self, tabs: &[CanvasTab], forward: bool) -> Self {
        let count = tabs.len() + 1;
        let current = self.position(tabs).unwrap_or(0);
        let next = if forward {
            (current + 1) % count
        } else {
            (current + count - 1) % count
        };
        Self::at(next, tabs)
    }
}

fn toggle_name(position: usize) -> String {
    match position {
        0 => MESSAGES_TOGGLE.to_string(),
        position => format!("{CANVAS_TOGGLE_PREFIX}{}", position - 1),
    }
}

fn toggle_position(name: &str) -> Option<usize> {
    if name == MESSAGES_TOGGLE {
        return Some(0);
    }
    name.strip_prefix(CANVAS_TOGGLE_PREFIX)?
        .parse::<usize>()
        .ok()
        .map(|index| index + 1)
}

/// The label a tab shows: Slack's, or a localized "Canvas" when empty.
fn tab_label(tab: &CanvasTab) -> String {
    let label = tab.label.trim();
    if label.is_empty() {
        gettext("Canvas")
    } else {
        label.to_string()
    }
}

/// What a conversation change queues for the canvas surfaces: `CANVAS`
/// when the visible conversation changed, never `MAIN`.
pub(super) fn canvas_patch_invalidations(
    changed_channel_ids: &[String],
    visible_channel_id: Option<&str>,
) -> UiInvalidations {
    match visible_channel_id {
        Some(visible) if changed_channel_ids.iter().any(|id| id == visible) => {
            UiInvalidations::CANVAS
        }
        _ => UiInvalidations::default(),
    }
}

/// Slack's web address of canvas `file_id`, for a canvas whose metadata
/// never loaded (no access) and so came without a permalink.
fn fallback_canvas_url(workspace_url: &str, team_id: &str, file_id: &str) -> String {
    format!(
        "{}/docs/{team_id}/{file_id}",
        workspace_url.trim_end_matches('/')
    )
}

impl ConduitWindow {
    pub(super) fn setup_canvas_tabs(&self) {
        let imp = self.imp();
        let weak_window = self.downgrade();
        let on_link: LinkHandler = Rc::new(move |uri| {
            if let Some(window) = weak_window.upgrade() {
                window.open_link(uri);
            }
        });
        let weak_window = self.downgrade();
        let on_reload = Rc::new(move || {
            if let Some(window) = weak_window.upgrade() {
                window.reload_canvas_tab();
            }
        });
        let weak_window = self.downgrade();
        let on_open_in_slack = Rc::new(move || {
            if let Some(window) = weak_window.upgrade() {
                window.open_canvas_in_slack();
            }
        });
        let view = CanvasView::new(
            CanvasWidgets {
                title: imp.canvas_title.get(),
                edited: imp.canvas_edited_label.get(),
                reload: imp.canvas_reload_button.get(),
                open_in_slack: imp.canvas_open_in_slack_button.get(),
                document_box: imp.canvas_document_box.get(),
                state_stack: imp.canvas_state_stack.get(),
                status_page: imp.canvas_status_page.get(),
            },
            CanvasCallbacks {
                on_link,
                on_reload,
                on_open_in_slack,
            },
        );
        imp.canvas_view.replace(Some(view));

        let weak_window = self.downgrade();
        imp.conversation_tab_bar
            .connect_active_name_notify(move |group| {
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                if window.imp().canvas_tabs_syncing.get() {
                    return;
                }
                let Some(position) = group.active_name().as_deref().and_then(toggle_position)
                else {
                    return;
                };
                let selection =
                    CanvasTabSelection::at(position, &window.imp().canvas_tabs_shown.borrow());
                window.select_canvas_tab(selection, true);
            });

        self.add_window_action(NEXT_TAB_ACTION, |window| window.cycle_canvas_tab(true));
        self.add_window_action(PREVIOUS_TAB_ACTION, |window| window.cycle_canvas_tab(false));
        self.set_canvas_tab_actions_enabled(false);
        // Capture phase: the composer's text view binds Ctrl+Page Up/Down
        // itself. A disabled action lets the key through to it.
        let controller = gtk::ShortcutController::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        for shortcut in CONVERSATION_TAB_SHORTCUTS {
            for accelerator in shortcut.accelerators {
                let trigger = gtk::ShortcutTrigger::parse_string(accelerator)
                    .expect("conversation tab accelerator should be valid");
                let action = gtk::NamedAction::new(shortcut.action);
                controller.add_shortcut(gtk::Shortcut::new(Some(trigger), Some(action)));
            }
        }
        self.add_controller(controller);
    }

    pub(super) fn canvas_view(&self) -> Option<Rc<CanvasView>> {
        self.imp().canvas_view.borrow().clone()
    }

    fn set_canvas_tab_actions_enabled(&self, enabled: bool) {
        for name in [NEXT_TAB_ACTION, PREVIOUS_TAB_ACTION] {
            if let Some(action) = self.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                action.set_enabled(enabled);
            }
        }
    }

    /// The `CANVAS` flush: rebuilds the strip only when the visible
    /// conversation's tab list differs from the shown one, and falls back to
    /// Messages when the active tab is gone.
    pub(super) fn sync_canvas_tabs(&self) {
        let tabs = self
            .visible_channel_id()
            .and_then(|channel_id| {
                self.imp()
                    .workspace
                    .conversations
                    .borrow()
                    .get(&channel_id)
                    .map(SlackConversation::canvas_tabs)
            })
            .unwrap_or_default();
        let imp = self.imp();
        let changed = *imp.canvas_tabs_shown.borrow() != tabs;
        if changed {
            self.rebuild_canvas_toggles(&tabs);
            imp.canvas_tabs_shown.replace(tabs);
        }
        let has_tabs = !imp.canvas_tabs_shown.borrow().is_empty();
        imp.conversation_tab_bar.set_visible(has_tabs);
        self.set_canvas_tab_actions_enabled(has_tabs);
        let active_gone = imp
            .canvas_tab_selection
            .borrow()
            .position(&imp.canvas_tabs_shown.borrow())
            .is_none();
        if active_gone {
            self.select_canvas_tab(CanvasTabSelection::Messages, false);
        } else if changed {
            self.sync_active_canvas_toggle();
        }
    }

    fn rebuild_canvas_toggles(&self, tabs: &[CanvasTab]) {
        let bar = self.imp().conversation_tab_bar.get();
        self.imp().canvas_tabs_syncing.set(true);
        bar.remove_all();
        let messages = gettext("Messages");
        bar.add(
            adw::Toggle::builder()
                .name(toggle_name(0))
                .label(messages.as_str())
                .tooltip(messages.as_str())
                .build(),
        );
        for (index, tab) in tabs.iter().enumerate() {
            let label = tab_label(tab);
            bar.add(
                adw::Toggle::builder()
                    .name(toggle_name(index + 1))
                    .label(label.as_str())
                    .tooltip(gettext("Canvas: {label}").replace("{label}", &label))
                    .build(),
            );
        }
        self.imp().canvas_tabs_syncing.set(false);
    }

    fn sync_active_canvas_toggle(&self) {
        let imp = self.imp();
        let position = imp
            .canvas_tab_selection
            .borrow()
            .position(&imp.canvas_tabs_shown.borrow())
            .unwrap_or(0);
        imp.canvas_tabs_syncing.set(true);
        imp.conversation_tab_bar
            .set_active_name(Some(&toggle_name(position)));
        imp.canvas_tabs_syncing.set(false);
    }

    /// Shows `selection`. A canvas tab shows its kept tree or a loading
    /// state, then asks the runtime, whose cache answers a loaded canvas
    /// without a Slack call. `focus` moves focus with the user: the strip for
    /// a canvas, the composer for Messages.
    pub(super) fn select_canvas_tab(&self, selection: CanvasTabSelection, focus: bool) {
        let imp = self.imp();
        if *imp.canvas_tab_selection.borrow() == selection {
            return;
        }
        imp.canvas_tab_selection.replace(selection.clone());
        self.sync_active_canvas_toggle();
        match selection {
            CanvasTabSelection::Messages => {
                imp.conversation_view_stack
                    .set_visible_child_name(MESSAGES_TOGGLE);
                if focus {
                    imp.message_entry.grab_focus();
                }
            }
            CanvasTabSelection::Canvas { tab_id, file_id } => {
                imp.conversation_view_stack.set_visible_child_name("canvas");
                if let Some(view) = self.canvas_view() {
                    if !view.show_kept(&file_id) {
                        view.show_loading(&self.canvas_tab_label(&tab_id));
                    }
                }
                self.send_command(RuntimeCommand::LoadCanvas {
                    file_id,
                    force: false,
                });
                let bar = imp.conversation_tab_bar.get();
                let in_bar =
                    GtkWindowExt::focus(self).is_some_and(|widget| widget.is_ancestor(&bar));
                if focus && !in_bar {
                    bar.child_focus(gtk::DirectionType::TabForward);
                }
            }
        }
    }

    /// Back to Messages without moving focus, for a conversation switch or a
    /// main view that has no tabs. The strip follows in the next flush.
    pub(super) fn reset_canvas_tab(&self) {
        self.select_canvas_tab(CanvasTabSelection::Messages, false);
        self.queue_ui_invalidations(UiInvalidations::CANVAS);
    }

    /// Forgets every canvas widget, for a workspace reset.
    pub(super) fn clear_canvas_tabs(&self) {
        self.select_canvas_tab(CanvasTabSelection::Messages, false);
        if let Some(view) = self.canvas_view() {
            view.clear();
        }
        self.sync_canvas_tabs();
    }

    fn canvas_tab_label(&self, tab_id: &str) -> String {
        self.imp()
            .canvas_tabs_shown
            .borrow()
            .iter()
            .find(|tab| tab.tab_id == tab_id)
            .map(tab_label)
            .unwrap_or_else(|| gettext("Canvas"))
    }

    fn cycle_canvas_tab(&self, forward: bool) {
        let next = {
            let imp = self.imp();
            let tabs = imp.canvas_tabs_shown.borrow();
            if tabs.is_empty() {
                return;
            }
            imp.canvas_tab_selection.borrow().cycled(&tabs, forward)
        };
        self.select_canvas_tab(next, true);
    }

    fn reload_canvas_tab(&self) {
        let selection = self.imp().canvas_tab_selection.borrow().clone();
        let CanvasTabSelection::Canvas { tab_id, file_id } = selection else {
            return;
        };
        if let Some(view) = self.canvas_view() {
            view.show_loading(&self.canvas_tab_label(&tab_id));
        }
        self.send_command(RuntimeCommand::LoadCanvas {
            file_id,
            force: true,
        });
    }

    fn open_canvas_in_slack(&self) {
        let selection = self.imp().canvas_tab_selection.borrow().clone();
        let CanvasTabSelection::Canvas { file_id, .. } = selection else {
            return;
        };
        let permalink = self.canvas_view().and_then(|view| view.permalink());
        let url = permalink.or_else(|| {
            let imp = self.imp();
            let workspace_url = imp.workspace_url.borrow();
            let team_id = imp.workspace_team_id.borrow();
            Some(fallback_canvas_url(
                workspace_url.as_deref()?,
                team_id.as_deref()?,
                &file_id,
            ))
        });
        let Some(url) = url else {
            self.set_status(&gettext("This canvas has no Slack link yet"));
            return;
        };
        self.open_external_link(&url);
    }

    pub(super) fn apply_canvas_loaded(
        &self,
        file_id: &str,
        header: CanvasHeader,
        document: &Arc<CanvasDocument>,
    ) {
        let tab_id = match &*self.imp().canvas_tab_selection.borrow() {
            CanvasTabSelection::Canvas {
                tab_id,
                file_id: active,
            } if active == file_id => tab_id.clone(),
            _ => return,
        };
        let Some(view) = self.canvas_view() else {
            return;
        };
        let header = if header.title.trim().is_empty() {
            CanvasHeader {
                title: self.canvas_tab_label(&tab_id),
                ..header
            }
        } else {
            header
        };
        if let Some(keys) = view.show_document(file_id, header, document) {
            self.load_canvas_images(&view, keys);
        }
    }

    pub(super) fn apply_canvas_failed(&self, file_id: &str, error: &CanvasError) {
        if !self.imp().canvas_tab_selection.borrow().shows_file(file_id) {
            return;
        }
        if let Some(view) = self.canvas_view() {
            view.show_error(error);
        }
    }

    /// A realtime edit: the visible canvas reloads (the runtime already
    /// marked its cache entry stale); a hidden one waits for activation.
    pub(super) fn apply_canvas_stale(&self, file_id: &str) {
        if self.imp().canvas_tab_selection.borrow().shows_file(file_id) {
            self.send_command(RuntimeCommand::LoadCanvas {
                file_id: file_id.to_string(),
                force: false,
            });
        }
    }

    /// Shows cached images at once and requests the others through the
    /// shared image asset path; their arrival comes back through
    /// [`Self::apply_arrived_canvas_images`].
    fn load_canvas_images(&self, view: &Rc<CanvasView>, keys: Vec<String>) {
        let mut requests = Vec::new();
        for key in keys {
            if !key.starts_with("https://") {
                view.mark_image_failed(&key);
            } else if !self.show_canvas_image(view, &key) {
                requests.push((key.clone(), key));
            }
        }
        self.send_image_asset_requests(requests);
    }

    /// Hands the asset of `key` to the canvas, decoded off the GTK thread.
    /// Returns false when the asset is neither cached nor failed.
    fn show_canvas_image(&self, view: &Rc<CanvasView>, key: &str) -> bool {
        let imp = self.imp();
        if imp.failed_image_assets.borrow().contains(key) {
            view.mark_image_failed(key);
            return true;
        }
        let Some(path) = imp.image_assets.borrow().path(key).map(Path::to_path_buf) else {
            return false;
        };
        let generation = view.generation();
        let weak_view = Rc::downgrade(view);
        let key = key.to_string();
        decode::with_texture(&path, move |texture| {
            if let Some(view) = weak_view.upgrade() {
                view.set_texture(generation, &key, texture);
            }
        });
        true
    }

    /// Part of the `IMAGES` flush: one set lookup per arrived key.
    pub(super) fn apply_arrived_canvas_images(&self, keys: &HashSet<String>) {
        let Some(view) = self.canvas_view() else {
            return;
        };
        for key in keys {
            if view.uses_image(key) {
                self.show_canvas_image(&view, key);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn canvas_tab_selection(&self) -> CanvasTabSelection {
        self.imp().canvas_tab_selection.borrow().clone()
    }
}

#[cfg(test)]
#[path = "canvas_tabs_tests.rs"]
mod tests;
