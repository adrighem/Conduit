//! Debounced reload of the visible canvas after realtime edits.
//!
//! Live co-editing sends a stale event every few seconds; reloading on each
//! would refetch and rebuild the whole document that often. One timer per
//! window waits for the edits to settle instead.

use super::*;
use std::time::Duration;

/// How long the visible canvas waits after its last edit before reloading.
#[cfg(not(test))]
const CANVAS_STALE_DEBOUNCE: Duration = Duration::from_secs(3);
#[cfg(test)]
const CANVAS_STALE_DEBOUNCE: Duration = Duration::from_millis(250);

impl ConduitWindow {
    /// A realtime edit: the visible canvas reloads once its edits settle (the
    /// runtime already marked its cache entry stale); a hidden one waits for
    /// activation. Each event restarts the wait.
    pub(in crate::window) fn apply_canvas_stale(&self, file_id: &str) {
        if !self.imp().canvas_tab_selection.borrow().shows_file(file_id) {
            return;
        }
        self.cancel_canvas_stale_reload();
        let weak_window = self.downgrade();
        let file_id = file_id.to_string();
        let source = glib::timeout_add_local_once(CANVAS_STALE_DEBOUNCE, move || {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            // The source is finished once this runs: forget its id so no
            // later cancel removes a source that is already gone.
            window.imp().canvas_stale_timer.take();
            if window
                .imp()
                .canvas_tab_selection
                .borrow()
                .shows_file(&file_id)
            {
                window.send_command(RuntimeCommand::LoadCanvas {
                    file_id,
                    force: false,
                });
            }
        });
        self.imp().canvas_stale_timer.replace(Some(source));
    }

    /// Drops the pending reload, for a tab or conversation change or a reload
    /// that is already under way.
    pub(super) fn cancel_canvas_stale_reload(&self) {
        let pending = self.imp().canvas_stale_timer.take();
        if let Some(source) = pending {
            source.remove();
        }
    }
}
