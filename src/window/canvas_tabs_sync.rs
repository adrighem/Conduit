//! Keeps the tab strip in step with the visible conversation.
//!
//! The strip reads the conversation's `properties` only when that value
//! differs from the one the strip last synced from ([`CanvasSource`]), so an
//! incoming message (a patch that leaves `properties` alone) queues nothing,
//! allocates nothing and toggles no action.

use super::*;
use serde_json::Value;

/// The conversation `properties` the strip last synced from.
#[derive(Debug, Default)]
pub(in crate::window) struct CanvasSource {
    channel_id: Option<String>,
    properties: Option<Value>,
}

impl CanvasSource {
    /// Whether the strip already reflects `conversation` of `channel_id`: a
    /// comparison only, no allocation.
    fn is_current(
        &self,
        channel_id: Option<&str>,
        conversation: Option<&SlackConversation>,
    ) -> bool {
        self.channel_id.as_deref() == channel_id
            && self.properties.as_ref() == conversation.and_then(|c| c.extra.get("properties"))
    }

    /// Remembers `conversation` of `channel_id`; clones only what changed.
    fn follow(&mut self, channel_id: Option<&str>, conversation: Option<&SlackConversation>) {
        self.channel_id = channel_id.map(str::to_string);
        self.properties = conversation.and_then(|c| c.extra.get("properties").cloned());
    }
}

impl ConduitWindow {
    /// What a conversation change queues for the canvas surfaces: `CANVAS`
    /// when the visible conversation's tab source changed, never `MAIN`.
    pub(in crate::window) fn canvas_patch_invalidations(
        &self,
        changed_channel_ids: &[String],
    ) -> UiInvalidations {
        let Some(visible) = self.visible_channel_id() else {
            return UiInvalidations::default();
        };
        if !changed_channel_ids.contains(&visible) {
            return UiInvalidations::default();
        }
        let imp = self.imp();
        let conversations = imp.workspace.conversations.borrow();
        let current = imp
            .canvas_source
            .borrow()
            .is_current(Some(&visible), conversations.get(&visible));
        if current {
            UiInvalidations::default()
        } else {
            UiInvalidations::CANVAS
        }
    }

    pub(super) fn set_canvas_tab_actions_enabled(&self, enabled: bool) {
        for name in [NEXT_TAB_ACTION, PREVIOUS_TAB_ACTION] {
            if let Some(action) = self.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                action.set_enabled(enabled);
            }
        }
    }

    /// The `CANVAS` flush: rebuilds the strip only when the visible
    /// conversation's tab list differs from the shown one, and falls back to
    /// Messages when the active tab is gone.
    pub(in crate::window) fn sync_canvas_tabs(&self) {
        let imp = self.imp();
        #[cfg(test)]
        imp.canvas_tab_syncs.set(imp.canvas_tab_syncs.get() + 1);
        let channel_id = self.visible_channel_id();
        let tabs = {
            let conversations = imp.workspace.conversations.borrow();
            let conversation = channel_id.as_deref().and_then(|id| conversations.get(id));
            let mut source = imp.canvas_source.borrow_mut();
            if source.is_current(channel_id.as_deref(), conversation) {
                None
            } else {
                source.follow(channel_id.as_deref(), conversation);
                Some(
                    conversation
                        .map(SlackConversation::canvas_tabs)
                        .unwrap_or_default(),
                )
            }
        };
        let changed = tabs
            .as_ref()
            .is_some_and(|tabs| *imp.canvas_tabs_shown.borrow() != *tabs);
        if let (true, Some(tabs)) = (changed, tabs) {
            self.rebuild_canvas_toggles(&tabs);
            imp.canvas_tabs_shown.replace(tabs);
            self.request_canvas_titles();
        }
        let has_tabs = !imp.canvas_tabs_shown.borrow().is_empty();
        if has_tabs != imp.canvas_tabs_active.get() {
            imp.canvas_tabs_active.set(has_tabs);
            imp.conversation_tab_bar.set_visible(has_tabs);
            self.set_canvas_tab_actions_enabled(has_tabs);
        }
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
        let titles = self.imp().canvas_titles.borrow();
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
            let label = tab_label(tab, &titles);
            bar.add(
                adw::Toggle::builder()
                    .name(toggle_name(index + 1))
                    .label(label.as_str())
                    .tooltip(tab_tooltip(&label))
                    .build(),
            );
        }
        self.imp().canvas_tabs_syncing.set(false);
    }

    pub(super) fn sync_active_canvas_toggle(&self) {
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
}
