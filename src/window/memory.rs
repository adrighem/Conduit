use super::*;
use std::time::{Duration, Instant};

// React immediately to pressure, but a burst should queue just one trim.
fn accept_warning(last: &std::cell::Cell<Option<Instant>>, now: Instant) -> bool {
    if last
        .get()
        .is_some_and(|then| now.duration_since(then) < Duration::from_secs(10))
    {
        return false;
    }
    last.set(Some(now));
    true
}

#[test]
fn memory_warning_bursts_trigger_one_reclaim() {
    let last = std::cell::Cell::new(None);
    let now = Instant::now();
    assert!(accept_warning(&last, now));
    assert!(!accept_warning(&last, now + Duration::from_secs(1)));
    assert!(accept_warning(&last, now + Duration::from_secs(10)));
}

impl ConduitWindow {
    /// Let short focus changes keep their warm rows. Do not poll, hide the
    /// timeline or interrupt background Slack delivery.
    pub(super) fn setup_memory_reclaim(&self) {
        let pending = Rc::new(RefCell::new(None::<glib::SourceId>));
        let timer = pending.clone();
        let schedule = move |window: &Self| {
            if let Some(id) = timer.borrow_mut().take() {
                id.remove();
            }
            if window.is_active() {
                return;
            }
            let weak = window.downgrade();
            let slot = timer.clone();
            *timer.borrow_mut() = Some(glib::timeout_add_seconds_local_once(60, move || {
                slot.borrow_mut().take();
                if let Some(window) = weak.upgrade().filter(|w| !w.is_active()) {
                    window.release_spare_memory();
                }
            }));
        };
        schedule(self);
        self.connect_is_active_notify(schedule);

        let monitor = gio::MemoryMonitor::dup_default();
        let weak = self.downgrade();
        let last = std::cell::Cell::new(None);
        let handler = monitor.connect_low_memory_warning(move |_, _| {
            if let Some(window) = weak
                .upgrade()
                .filter(|_| accept_warning(&last, Instant::now()))
            {
                window.release_spare_memory();
            }
        });
        let handler = RefCell::new(Some(handler));
        self.connect_destroy(move |_| {
            if let Some(id) = pending.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = handler.borrow_mut().take() {
                monitor.disconnect(id);
            }
        });
    }

    fn release_spare_memory(&self) {
        let main = self.imp().native_timeline_view.borrow().clone();
        let thread = self.thread_pane().native_timeline_view.borrow().clone();
        for timeline in main.iter().chain(thread.iter()) {
            timeline.release_detached_rows();
        }
        crate::timeline::release_cached_media();
        // Keep allocator work away from GTK, as for the runtime heap watcher.
        drop(gio::spawn_blocking(|| {
            crate::heap::trim_now("idle-or-pressure")
        }));
    }
}

#[cfg(test)]
mod graphical {
    use super::*;
    use crate::timeline::cache::{is_media_collapsed, set_media_collapsed, TEXTURE_CACHE};
    use crate::timeline::tests::run_gtk_test;
    use crate::window::tests::graphical::ensure_test_window_resources;

    #[test]
    fn memory_reclaim_releases_textures_preserving_media_state() {
        run_gtk_test(|| {
            crate::http_client::ensure_tls_crypto_provider();
            ensure_test_window_resources();
            adw::init().unwrap();
            sourceview5::init();
            let window = glib::Object::new::<ConduitWindow>();
            set_media_collapsed("123.000", "image", true);
            let path = PathBuf::from("synthetic-image");
            let pixbuf =
                gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 256, 256).unwrap();
            let texture = gtk::gdk::Texture::for_pixbuf(&pixbuf);
            let weak = texture.downgrade();
            TEXTURE_CACHE.with(|cache| cache.borrow_mut().insert(path, texture));
            assert!(weak.upgrade().is_some());
            window.release_spare_memory();
            assert!(weak.upgrade().is_none());
            assert!(is_media_collapsed("123.000", "image"));
            set_media_collapsed("123.000", "image", false);
            window.close();
        });
    }
}
