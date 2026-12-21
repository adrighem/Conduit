//! Tab names. Slack sends an empty `label` for every canvas tab and its own
//! client shows the canvas file's title, so the window asks the runtime for
//! the titles of unlabeled tabs and renames their toggles in place, without
//! rebuilding the strip.

use super::*;
use crate::canvas::CANVAS_TITLE_BATCH;

/// The label a tab shows: Slack's, else the title learned from its file,
/// else a localized "Canvas".
pub(super) fn tab_label(tab: &CanvasTab, titles: &HashMap<String, String>) -> String {
    let label = tab.label.trim();
    if !label.is_empty() {
        return label.to_string();
    }
    titles
        .get(&tab.file_id)
        .cloned()
        .unwrap_or_else(|| gettext("Canvas"))
}

/// The tooltip of a canvas toggle labelled `label`.
pub(super) fn tab_tooltip(label: &str) -> String {
    gettext("Canvas: {label}").replace("{label}", label)
}

impl ConduitWindow {
    /// Asks the runtime for the titles of the first `CANVAS_TITLE_BATCH`
    /// unlabeled tabs of the strip whose title is unknown, once per file id
    /// per session.
    pub(super) fn request_canvas_titles(&self) {
        let imp = self.imp();
        let file_ids = {
            let titles = imp.canvas_titles.borrow();
            let mut requested = imp.canvas_titles_requested.borrow_mut();
            let shown = imp.canvas_tabs_shown.borrow();
            let mut unlabeled: Vec<&str> = Vec::new();
            for tab in shown.iter() {
                if tab.label.trim().is_empty()
                    && !titles.contains_key(&tab.file_id)
                    && !unlabeled.contains(&tab.file_id.as_str())
                {
                    unlabeled.push(&tab.file_id);
                }
            }
            unlabeled.truncate(CANVAS_TITLE_BATCH);
            let fresh: Vec<String> = unlabeled
                .into_iter()
                .filter(|file_id| !requested.contains(*file_id))
                .map(str::to_string)
                .collect();
            requested.extend(fresh.iter().cloned());
            fresh
        };
        if !file_ids.is_empty() {
            self.send_command(RuntimeCommand::LoadCanvasTitles { file_ids });
        }
    }

    pub(in crate::window) fn apply_canvas_titles(&self, titles: &[(String, String)]) {
        for (file_id, title) in titles {
            self.set_canvas_title(file_id, title);
        }
    }

    /// Remembers `title` for `file_id` and renames the toggles of its
    /// unlabeled tabs in place.
    pub(super) fn set_canvas_title(&self, file_id: &str, title: &str) {
        let imp = self.imp();
        let title = title.trim();
        // The runtime falls back to the file id when Slack sends no title.
        if title.is_empty() || title == file_id {
            return;
        }
        {
            let mut titles = imp.canvas_titles.borrow_mut();
            if titles.get(file_id).is_some_and(|known| known == title) {
                return;
            }
            titles.insert(file_id.to_string(), title.to_string());
        }
        let bar = imp.conversation_tab_bar.get();
        let tooltip = tab_tooltip(title);
        for (index, tab) in imp.canvas_tabs_shown.borrow().iter().enumerate() {
            if tab.file_id != file_id || !tab.label.trim().is_empty() {
                continue;
            }
            if let Some(toggle) = u32::try_from(index + 1)
                .ok()
                .and_then(|position| bar.toggle(position))
            {
                toggle.set_label(Some(title));
                toggle.set_tooltip(&tooltip);
            }
        }
    }

    /// Forgets every title, for a workspace reset.
    pub(super) fn clear_canvas_titles(&self) {
        let imp = self.imp();
        imp.canvas_titles.borrow_mut().clear();
        imp.canvas_titles_requested.borrow_mut().clear();
    }
}
