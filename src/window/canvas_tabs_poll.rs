//! Keeps the visible canvas fresh without realtime events (browser sessions
//! get none): one repeating timer revalidates it while a canvas tab is up and
//! the window is active, and a window that comes back after a longer wait
//! revalidates at once. A revalidation is a plain `LoadCanvas`: the runtime
//! asks `files.info` and downloads only when the canvas was edited, and an
//! unchanged canvas comes back as the same `Arc`, so nothing is rebuilt.

use super::*;
use std::time::{Duration, Instant};

/// How often the visible canvas of an active window is revalidated.
#[cfg(not(test))]
const CANVAS_POLL_INTERVAL: Duration = Duration::from_secs(60);
#[cfg(test)]
const CANVAS_POLL_INTERVAL: Duration = Duration::from_millis(400);

impl ConduitWindow {
    pub(super) fn setup_canvas_poll(&self) {
        self.connect_is_active_notify(|window| window.canvas_window_active_changed());
    }

    #[cfg(not(test))]
    fn canvas_window_active(&self) -> bool {
        self.is_active()
    }

    #[cfg(test)]
    fn canvas_window_active(&self) -> bool {
        self.imp().canvas_window_active_override.get()
    }

    /// The file id of the shown canvas tab while the window is active.
    fn canvas_poll_target(&self) -> Option<String> {
        let selection = self.imp().canvas_tab_selection.borrow();
        match &*selection {
            CanvasTabSelection::Canvas { file_id, .. } if self.canvas_window_active() => {
                Some(file_id.clone())
            }
            _ => None,
        }
    }

    /// Asks the runtime to revalidate the shown canvas.
    pub(super) fn revalidate_shown_canvas(&self) {
        let selection = self.imp().canvas_tab_selection.borrow().clone();
        if let CanvasTabSelection::Canvas { file_id, .. } = selection {
            self.imp().canvas_poll_last.set(Some(Instant::now()));
            self.send_command(RuntimeCommand::LoadCanvas {
                file_id,
                force: false,
            });
        }
    }

    /// Restarts the timer for the current tab: a tab change counts as a
    /// check, so the next one is a full interval away.
    pub(super) fn restart_canvas_poll(&self) {
        self.stop_canvas_poll();
        self.start_canvas_poll();
    }

    pub(super) fn stop_canvas_poll(&self) {
        let running = self.imp().canvas_poll_timer.take();
        if let Some(source) = running {
            source.remove();
        }
    }

    fn start_canvas_poll(&self) {
        let Some(file_id) = self.canvas_poll_target() else {
            return;
        };
        let weak_window = self.downgrade();
        let source = glib::timeout_add_local(CANVAS_POLL_INTERVAL, move || {
            let Some(window) = weak_window.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if window.canvas_poll_target().as_deref() != Some(file_id.as_str()) {
                // The source ends with this return: forget its id so no
                // later stop removes a source that is already gone.
                window.imp().canvas_poll_timer.take();
                return glib::ControlFlow::Break;
            }
            window.revalidate_shown_canvas();
            glib::ControlFlow::Continue
        });
        self.imp().canvas_poll_timer.replace(Some(source));
    }

    /// The window gained or lost focus: polling follows, and a window that
    /// was away for a full interval catches up at once.
    fn canvas_window_active_changed(&self) {
        if self.canvas_poll_target().is_none() {
            self.stop_canvas_poll();
            return;
        }
        let due = self
            .imp()
            .canvas_poll_last
            .get()
            .is_none_or(|last| last.elapsed() >= CANVAS_POLL_INTERVAL);
        if due {
            self.revalidate_shown_canvas();
        }
        self.restart_canvas_poll();
    }
}
