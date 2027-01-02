//! Animated image (GIF, animated WebP) support shared by the timeline,
//! reactions and the emoji picker.
//!
//! Every file is decoded once per display size into an [`AnimatedImage`]
//! paintable that all pictures showing it share. A single timer per paintable
//! advances frames at the image's own delay while at least one viewer widget
//! is mapped, pausing when every viewer unmaps (for example into a detached
//! row pool) and stopping once no widget holds the paintable, so N copies of a
//! GIF cost one decoder, one texture per frame and no per-widget frame-clock
//! ticks. A player scales each frame once: it keeps the textures of its first
//! loop and replays them, so a looping animation costs no pixel work on the
//! GTK thread after one pass.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

/// GIFs often declare 0-10 ms delays; browsers play those at 100 ms.
const MIN_FRAME_DELAY: Duration = Duration::from_millis(20);
const DEFAULT_FRAME_DELAY: Duration = Duration::from_millis(100);
/// How often a paused animation checks whether a window regained focus.
const PAUSED_POLL: Duration = Duration::from_millis(500);
/// Frames are scaled for this display scale so they stay sharp on HiDPI.
const OVERSAMPLE: i32 = 2;
const MAX_STATIC_FILES: usize = 4096;
/// Most pixels (width x height x frames) one file may decode to: an 8192x8192
/// still, 256 MiB as RGBA. Files are capped at 8 MiB on download, but a tiny
/// GIF or PNG header can still declare a canvas that decodes to gigabytes.
const MAX_DECODED_PIXELS: u64 = 8192 * 8192;
/// Most bytes the frames kept for replay may take, over all players. A player
/// that would pass it scales every frame as it comes instead.
const MAX_LOOP_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// The same budget in low-memory mode.
const COMPACT_LOOP_CACHE_BYTES: usize = 16 * 1024 * 1024;

thread_local! {
    static PLAYERS: RefCell<HashMap<(PathBuf, i32), glib::WeakRef<AnimatedImage>>> =
        RefCell::new(HashMap::new());
    /// GIF/WebP files known to hold a single frame, so they are not decoded
    /// again on every row build.
    static STATIC_FILES: RefCell<HashSet<PathBuf>> = RefCell::new(HashSet::new());
    /// Bytes held by every player's replayed frames.
    static LOOP_CACHE_BYTES: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// Frames scaled and turned into a texture on this thread.
    pub(crate) static FRAME_RENDERS: Cell<usize> = const { Cell::new(0) };
    /// Animation timer callbacks fired on this thread.
    pub(crate) static TIMER_FIRES: Cell<usize> = const { Cell::new(0) };
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct AnimatedImage {
        pub(super) iter: RefCell<Option<gdk_pixbuf::PixbufAnimationIter>>,
        pub(super) frame: RefCell<Option<gdk::Texture>>,
        pub(super) max_side: Cell<i32>,
        pub(super) timer: RefCell<Option<glib::SourceId>>,
        /// Mapped widgets currently presenting this paintable. While 0, no
        /// frame timer runs so pooled offscreen rows stay idle.
        pub(super) mapped_viewers: Cell<usize>,
        /// The time `iter` started at, and how far it has been advanced.
        /// Each step moves it by exactly the current frame's delay, so the
        /// step count names the frame shown however late a timer fires.
        pub(super) start: Cell<Option<SystemTime>>,
        pub(super) elapsed: Cell<Duration>,
        pub(super) step: Cell<usize>,
        /// Frames in one loop, 0 when unknown or not replayed.
        pub(super) loop_frames: Cell<usize>,
        /// The textures of the first loop, in order, and their bytes.
        pub(super) loop_cache: RefCell<Vec<gdk::Texture>>,
        pub(super) loop_bytes: Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AnimatedImage {
        const NAME: &'static str = "ConduitAnimatedImage";
        type Type = super::AnimatedImage;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for AnimatedImage {
        fn dispose(&self) {
            if let Some(timer) = self.timer.take() {
                timer.remove();
            }
            self.obj().forget_loop();
        }
    }

    impl PaintableImpl for AnimatedImage {
        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            if let Some(frame) = self.frame.borrow().as_ref() {
                frame.snapshot(snapshot, width, height);
            }
        }

        fn intrinsic_width(&self) -> i32 {
            self.frame
                .borrow()
                .as_ref()
                .map_or(0, |frame| frame.width())
        }

        fn intrinsic_height(&self) -> i32 {
            self.frame
                .borrow()
                .as_ref()
                .map_or(0, |frame| frame.height())
        }
    }
}

glib::wrapper! {
    pub struct AnimatedImage(ObjectSubclass<imp::AnimatedImage>)
        @implements gdk::Paintable;
}

impl AnimatedImage {
    fn new(
        animation: &gdk_pixbuf::PixbufAnimation,
        max_side: i32,
        loop_frames: Option<u32>,
    ) -> Self {
        let player: Self = glib::Object::new();
        let imp = player.imp();
        let start = SystemTime::now();
        imp.start.set(Some(start));
        imp.max_side.set(max_side);
        imp.loop_frames.set(
            loop_frames
                .filter(|&frames| frames > 1)
                .and_then(|frames| usize::try_from(frames).ok())
                .unwrap_or(0),
        );
        imp.iter.replace(Some(animation.iter(Some(start))));
        player.show_current_frame();
        player
    }

    pub(crate) fn viewer_mapped(&self) {
        let imp = self.imp();
        let previous = imp.mapped_viewers.get();
        imp.mapped_viewers.set(previous.saturating_add(1));
        if previous == 0 && imp.timer.borrow().is_none() {
            self.schedule_next_frame();
        }
    }

    pub(crate) fn viewer_unmapped(&self) {
        let imp = self.imp();
        let remaining = imp.mapped_viewers.get().saturating_sub(1);
        imp.mapped_viewers.set(remaining);
        if remaining == 0 {
            if let Some(timer) = imp.timer.take() {
                timer.remove();
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn mapped_viewers(&self) -> usize {
        self.imp().mapped_viewers.get()
    }

    #[cfg(test)]
    pub(crate) fn has_active_timer(&self) -> bool {
        self.imp().timer.borrow().is_some()
    }

    fn show_current_frame(&self) {
        let imp = self.imp();
        let index = match imp.loop_frames.get() {
            0 => None,
            frames => Some(imp.step.get() % frames),
        };
        let replayed = index.and_then(|index| imp.loop_cache.borrow().get(index).cloned());
        let texture = match replayed {
            Some(texture) => texture,
            None => {
                let Some(texture) = self.render_current_frame() else {
                    // A gap in the kept loop could never be filled.
                    self.forget_loop();
                    return;
                };
                // Only the next frame in order is kept: after
                // `release_loop` the loop is kept again from its first frame.
                let next_kept = imp.loop_cache.borrow().len();
                if index == Some(next_kept) {
                    self.keep_for_loop(&texture);
                }
                texture
            }
        };
        imp.frame.replace(Some(texture));
        self.invalidate_contents();
    }

    /// The iterator's current frame, scaled to fit, as a texture of its own:
    /// the decoder may composite the next frame into the same pixels.
    fn render_current_frame(&self) -> Option<gdk::Texture> {
        let imp = self.imp();
        let pixbuf = imp.iter.borrow().as_ref().map(|iter| iter.pixbuf())?;
        let mut frame = scale_to_fit(&pixbuf, imp.max_side.get());
        if frame == pixbuf {
            frame = pixbuf.copy().unwrap_or(pixbuf);
        }
        #[cfg(test)]
        FRAME_RENDERS.with(|renders| renders.set(renders.get() + 1));
        Some(gdk::Texture::for_pixbuf(&frame))
    }

    /// Keeps `texture` as the next frame of the replayed loop, or gives up
    /// replaying when all players' frames would pass the budget.
    fn keep_for_loop(&self, texture: &gdk::Texture) {
        let imp = self.imp();
        let bytes = texture_bytes(texture);
        let total = LOOP_CACHE_BYTES.with(Cell::get);
        let limit = if crate::heap::compact() {
            COMPACT_LOOP_CACHE_BYTES
        } else {
            MAX_LOOP_CACHE_BYTES
        };
        if total.saturating_add(bytes) > limit {
            self.forget_loop();
            return;
        }
        LOOP_CACHE_BYTES.with(|cached| cached.set(total + bytes));
        imp.loop_bytes.set(imp.loop_bytes.get() + bytes);
        imp.loop_cache.borrow_mut().push(texture.clone());
    }

    /// Stops replaying and frees the kept frames: from then on every frame
    /// is scaled as it comes.
    fn forget_loop(&self) {
        self.imp().loop_frames.set(0);
        self.release_loop();
    }

    /// Frees the kept frames without giving up on replaying: the loop is
    /// kept again, one scale per frame, from the next time it starts over.
    fn release_loop(&self) {
        let imp = self.imp();
        imp.loop_cache.borrow_mut().clear();
        let bytes = imp.loop_bytes.replace(0);
        LOOP_CACHE_BYTES.with(|cached| cached.set(cached.get().saturating_sub(bytes)));
    }

    fn schedule_next_frame(&self) {
        // No delay: the last frame of a non-looping animation stays up.
        let Some(delay) = self
            .imp()
            .iter
            .borrow()
            .as_ref()
            .and_then(|iter| iter.delay_time())
        else {
            return;
        };
        let delay = if delay < MIN_FRAME_DELAY {
            DEFAULT_FRAME_DELAY
        } else {
            delay
        };
        self.schedule(delay);
    }

    fn schedule(&self, delay: Duration) {
        if self.imp().mapped_viewers.get() == 0 {
            return;
        }
        let weak = self.downgrade();
        let timer = glib::timeout_add_local_once(delay, move || {
            let Some(player) = weak.upgrade() else {
                return;
            };
            // This source has fired; dispose must not remove it again.
            player.imp().timer.take();
            #[cfg(test)]
            TIMER_FIRES.with(|fires| fires.set(fires.get() + 1));
            player.advance();
        });
        self.imp().timer.replace(Some(timer));
    }

    fn advance(&self) {
        if self.imp().mapped_viewers.get() == 0 {
            return;
        }
        if !any_window_active() {
            self.schedule(PAUSED_POLL);
            return;
        }
        self.step_frame();
        if self.imp().mapped_viewers.get() > 0 {
            self.schedule_next_frame();
        }
    }

    /// Moves to the next frame: the iterator is advanced by the current
    /// frame's own delay, not to the wall clock, so no frame is skipped and
    /// step `n` always shows frame `n` modulo the loop.
    fn step_frame(&self) {
        let imp = self.imp();
        let Some(start) = imp.start.get() else {
            return;
        };
        let changed = {
            let iter = imp.iter.borrow();
            let Some(iter) = iter.as_ref() else {
                return;
            };
            let Some(delay) = iter.delay_time() else {
                return;
            };
            let elapsed = imp.elapsed.get() + delay.max(Duration::from_millis(1));
            imp.elapsed.set(elapsed);
            let before = iter.pixbuf();
            // gdk-pixbuf 2.44.5 reports no change when a GIF wraps to its
            // first frame, though it hands out that frame's own pixbuf; a
            // new pixbuf means a new frame whatever `advance` says.
            iter.advance(start + elapsed) || iter.pixbuf() != before
        };
        imp.step.set(imp.step.get().wrapping_add(1));
        if changed {
            self.show_current_frame();
        } else {
            // A zero-length frame: the step count no longer names the frame.
            self.forget_loop();
        }
    }
}

/// Bytes of a texture's pixels, as RGBA.
fn texture_bytes(texture: &gdk::Texture) -> usize {
    let side = |side: i32| usize::try_from(side).unwrap_or(0);
    side(texture.width())
        .saturating_mul(side(texture.height()))
        .saturating_mul(4)
}

/// The live shared player of `path` for `display_size`, if any widget still
/// shows one.
pub(crate) fn existing_player(path: &Path, display_size: i32) -> Option<gdk::Paintable> {
    let key = (path.to_path_buf(), display_size);
    PLAYERS
        .with(|players| players.borrow().get(&key).and_then(glib::WeakRef::upgrade))
        .map(Cast::upcast)
}

/// The shared paintable playing `animation`, loaded from `path`, sized for a
/// widget of at most `display_size` logical pixels per side. Reuses the live
/// player for that size, so N copies cost one decoder and one timer. With
/// `loop_frames`, the frames in one loop, it replays its first loop's
/// textures instead of scaling every frame again.
pub(crate) fn player(
    path: &Path,
    display_size: i32,
    animation: &gdk_pixbuf::PixbufAnimation,
    loop_frames: Option<u32>,
) -> gdk::Paintable {
    if let Some(player) = existing_player(path, display_size) {
        return player;
    }
    let player = AnimatedImage::new(
        animation,
        display_size.saturating_mul(OVERSAMPLE),
        loop_frames,
    );
    PLAYERS.with(|players| {
        let mut players = players.borrow_mut();
        players.retain(|_, weak| weak.upgrade().is_some());
        players.insert((path.to_path_buf(), display_size), player.downgrade());
    });
    player.upcast()
}

/// Whether `path` should load as an animation, judged from its headers on
/// the GTK thread without decoding: a GIF or WebP not known to be static.
/// Headers that declare one frame are remembered as static, so the still
/// path decodes the file once instead of twice. The headers come from
/// [`crate::image_metadata`], so a file is read once, not per row build.
pub(crate) fn may_animate(path: &Path) -> bool {
    if is_known_static(path) || !may_be_animated(path) {
        return false;
    }
    let frames = crate::image_metadata::metadata(path).and_then(|declared| declared.frames);
    if frames == Some(1) {
        remember_static(path);
        return false;
    }
    true
}

/// Size of the frames a player for `display_size` shows of a `width` x
/// `height` animation, so a placeholder can reserve it before the load.
pub(crate) fn frame_size(width: i32, height: i32, display_size: i32) -> (i32, i32) {
    fit_down(width, height, display_size.saturating_mul(OVERSAMPLE))
}

pub(crate) fn is_known_static(path: &Path) -> bool {
    STATIC_FILES.with(|files| files.borrow().contains(path))
}

pub(crate) fn remember_static(path: &Path) {
    STATIC_FILES.with(|files| {
        let mut files = files.borrow_mut();
        if files.len() >= MAX_STATIC_FILES {
            files.clear();
        }
        files.insert(path.to_path_buf());
    });
}

pub(crate) fn release_unmapped_frames() {
    let players = PLAYERS.with(|players| {
        players
            .borrow()
            .values()
            .filter_map(glib::WeakRef::upgrade)
            .collect::<Vec<_>>()
    });
    for player in players {
        if player.imp().mapped_viewers.get() == 0 {
            player.release_loop();
        }
    }
}

/// Forgets which files were found to be static, e.g. on workspace sign-out.
pub(crate) fn clear_caches() {
    STATIC_FILES.with(|files| files.borrow_mut().clear());
}

/// Animations only advance while one of the app's windows has focus.
fn any_window_active() -> bool {
    gtk::Window::list_toplevels()
        .iter()
        .filter_map(|widget| widget.downcast_ref::<gtk::Window>())
        .any(|window| window.is_active())
}

/// Scales `pixbuf` down so its longest side is at most `max_side`.
fn scale_to_fit(pixbuf: &gdk_pixbuf::Pixbuf, max_side: i32) -> gdk_pixbuf::Pixbuf {
    let size = (pixbuf.width(), pixbuf.height());
    let (width, height) = fit_down(size.0, size.1, max_side);
    if (width, height) == size {
        return pixbuf.clone();
    }
    pixbuf
        .scale_simple(width, height, gdk_pixbuf::InterpType::Bilinear)
        .unwrap_or_else(|| pixbuf.clone())
}

/// `width` x `height` shrunk so its longest side is at most `max_side`.
fn fit_down(width: i32, height: i32, max_side: i32) -> (i32, i32) {
    let longest = width.max(height);
    if max_side <= 0 || longest <= max_side {
        return (width, height);
    }
    let scale = |side: i32| ((side as i64 * max_side as i64) / longest as i64).max(1) as i32;
    (scale(width), scale(height))
}

/// Whether `path` is in a format that can hold several frames. Reads only the
/// header, so static images skip a full animation decode. Our own parser
/// knows GIF and WebP, the only animated formats gdk-pixbuf plays, so any
/// other file is static: it never reaches gdk-pixbuf's glycin probe here, on
/// the GTK thread, but in the worker that judges its decode budget. Read
/// through [`crate::image_metadata`], so once per file.
pub(crate) fn may_be_animated(path: &Path) -> bool {
    crate::image_metadata::metadata(path).is_some_and(|declared| declared.format.may_be_animated())
}

/// Whether `path` decodes to at most [`MAX_DECODED_PIXELS`], judged from its
/// headers only. Unreadable or unrecognised files fail closed, so callers
/// must not fall back to decoding them another way.
pub(crate) fn within_decode_budget(path: &Path) -> bool {
    let declared = crate::image_header::declared_header(path);
    fits_decode_budget(declared, path, || {
        std::fs::File::open(path)
            .ok()
            .and_then(|file| crate::image_header::webp_frame_count(std::io::BufReader::new(file)))
    })
}

/// [`within_decode_budget`] for `bytes` already read from `path`, judged from
/// those same bytes, so the file cannot change between the check and the
/// decode. Only formats our header parser does not know fall back to
/// gdk-pixbuf's probe of `path`, as [`within_decode_budget`] does.
pub(crate) fn bytes_within_decode_budget(bytes: &[u8], path: &Path) -> bool {
    let declared = crate::image_header::header(&mut std::io::Cursor::new(bytes));
    fits_decode_budget(declared, path, || {
        crate::image_header::webp_frame_count(std::io::Cursor::new(bytes))
    })
}

fn fits_decode_budget(
    declared: Option<(crate::image_header::ImageFormat, u32, u32)>,
    path: &Path,
    webp_frames: impl FnOnce() -> Option<u64>,
) -> bool {
    let header = declared
        .map(|(format, width, height)| {
            (
                format == crate::image_header::ImageFormat::Webp,
                u64::from(width),
                u64::from(height),
            )
        })
        .or_else(|| {
            let (format, width, height) = file_info(path)?;
            Some((
                format.name().is_some_and(|name| name == "webp"),
                u64::try_from(width).ok()?,
                u64::try_from(height).ok()?,
            ))
        });
    let Some((is_webp, width, height)) = header else {
        return false;
    };
    // The WebP loader decodes every frame up front; gdk-pixbuf keeps GIF
    // frames compressed and composites them on demand, so they cost one.
    let frames = if is_webp {
        let Some(frames) = webp_frames() else {
            return false;
        };
        frames
    } else {
        1
    };
    let pixels = width.saturating_mul(height).saturating_mul(frames);
    width > 0 && height > 0 && pixels <= MAX_DECODED_PIXELS
}

#[cfg(test)]
thread_local! {
    /// gdk-pixbuf header probes made on this thread. With glycin each is an
    /// out-of-process call of tens of milliseconds, so perf guards assert
    /// that hot paths for the formats Slack serves never make one.
    pub(crate) static GLYCIN_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`gdk_pixbuf::Pixbuf::file_info`], except that files whose own headers
/// declare more than [`MAX_DECODED_PIXELS`] are refused first: gdk-pixbuf's
/// glycin loaders abort the process on a large enough canvas, before any
/// budget check could run. See [`crate::image_header`].
pub(crate) fn file_info(path: &Path) -> Option<(gdk_pixbuf::PixbufFormat, i32, i32)> {
    #[cfg(test)]
    GLYCIN_PROBES.with(|probes| probes.set(probes.get() + 1));
    let oversized = crate::image_header::declared_dimensions(path)
        .is_some_and(|(width, height)| u64::from(width) * u64::from(height) > MAX_DECODED_PIXELS);
    if oversized {
        return None;
    }
    crate::debug::trace_image_decode("file_info", path, crate::debug::ImageLoader::Pixbuf, || {
        gdk_pixbuf::Pixbuf::file_info(path)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 1x1 GIF89a.
    const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";

    pub(crate) fn write_temp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("conduit-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).expect("write temp image");
        path
    }

    /// Runs `probe` and returns how many gdk-pixbuf header probes it made.
    pub(crate) fn glycin_probes_during(probe: impl FnOnce()) -> usize {
        let before = GLYCIN_PROBES.with(std::cell::Cell::get);
        probe();
        GLYCIN_PROBES.with(std::cell::Cell::get) - before
    }

    #[test]
    fn perf_guard_known_image_formats_skip_the_glycin_probe() {
        let encoded = |format: &str| {
            gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 4, 3)
                .expect("allocate pixbuf")
                .save_to_bufferv(format, &[])
                .expect("encode image")
        };
        // 64x32 lossless WebP header: (64 - 1) | (32 - 1) << 14.
        let bits = (63u32 | 31 << 14).to_le_bytes();
        let mut webp = b"RIFF\x1a\0\0\0WEBPVP8L\x0a\0\0\0\x2f".to_vec();
        webp.extend_from_slice(&bits);
        webp.extend_from_slice(&[0; 5]);
        let files = [
            write_temp("guard.png", &encoded("png")),
            write_temp("guard.jpg", &encoded("jpeg")),
            write_temp("guard.gif", GIF),
            write_temp("guard.webp", &webp),
        ];

        let probes = glycin_probes_during(|| {
            for path in &files {
                may_be_animated(path);
                within_decode_budget(path);
            }
        });

        for path in &files {
            let _ = std::fs::remove_file(path);
        }
        assert_eq!(probes, 0, "known formats must not reach gdk-pixbuf's probe");
    }

    #[test]
    fn perf_guard_counts_the_glycin_fallback_for_unknown_formats() {
        let path = write_temp("guard.unknown", b"neither PNG, GIF, JPEG nor WebP");
        let probes = glycin_probes_during(|| {
            within_decode_budget(&path);
        });
        let _ = std::fs::remove_file(&path);
        assert_eq!(probes, 1, "the guard counter must see the fallback probe");
    }

    #[test]
    fn perf_guard_unknown_formats_are_static_without_a_glycin_probe() {
        let path = write_temp("guard-static.unknown", b"neither PNG, GIF, JPEG nor WebP");
        let probes = glycin_probes_during(|| {
            assert!(!may_be_animated(&path));
        });
        let _ = std::fs::remove_file(&path);
        assert_eq!(probes, 0, "the GTK thread must not probe unknown formats");
    }

    #[test]
    fn gif_may_be_animated() {
        let path = write_temp("anim.gif", GIF);
        assert!(may_be_animated(&path));
        std::fs::remove_file(path).ok();
    }

    /// 1x1 GIF89a with two 100 ms frames.
    pub(crate) const ANIMATED_GIF: &[u8] =
        b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\
        !\xf9\x04\x00\x0a\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00\
        !\xf9\x04\x00\x0a\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02L\x01\x00;";

    #[test]
    fn perf_guard_static_gif_is_decoded_at_most_once() {
        let path = write_temp("guard-once.gif", GIF);
        let before = crate::debug::IMAGE_DECODES.get();
        // The row-build sequence: header check, then the static texture.
        assert!(!may_animate(&path));
        let texture = crate::timeline::cache::decode::decode_texture_file(&path);
        let decodes = crate::debug::IMAGE_DECODES.get() - before;
        std::fs::remove_file(path).ok();
        assert!(texture.is_ok(), "the static path must still load it");
        assert_eq!(decodes, 1, "a one-frame GIF must not be decoded twice");
    }

    #[test]
    fn single_frame_gif_has_no_player() {
        let path = write_temp("still.gif", GIF);
        assert!(!may_animate(&path));
        assert!(STATIC_FILES.with(|files| files.borrow().contains(&path)));
        std::fs::remove_file(path).ok();
    }

    /// [`ANIMATED_GIF`] whose header declares a 30000x30000 canvas: 50 bytes
    /// that would decode to about 3.6 GB of RGBA.
    fn oversized_gif() -> Vec<u8> {
        let mut bytes = ANIMATED_GIF.to_vec();
        bytes[6..10].copy_from_slice(&[0x30, 0x75, 0x30, 0x75]);
        bytes
    }

    #[test]
    fn oversized_image_is_rejected_before_decoding() {
        let path = write_temp("bomb.gif", &oversized_gif());
        // Never hand this to gdk-pixbuf: its glycin loaders abort on it.
        assert_eq!(
            crate::image_header::declared_dimensions(&path),
            Some((30000, 30000))
        );
        assert!(file_info(&path).is_none());
        assert!(!within_decode_budget(&path));
        // Its animation load stops in the worker, on the bytes it read.
        assert!(matches!(
            crate::timeline::cache::decode::read_animation(&path),
            Err(crate::timeline::cache::decode::DecodeError::Permanent(_))
        ));
        assert!(!STATIC_FILES.with(|files| files.borrow().contains(&path)));
        assert!(crate::timeline::cache::decode::decode_texture_file(&path).is_err());
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn small_images_fit_decode_budget() {
        let path = write_temp("budget.gif", ANIMATED_GIF);
        assert!(within_decode_budget(&path));
        std::fs::remove_file(path).ok();
        let junk = write_temp("budget.bin", b"not an image");
        assert!(!within_decode_budget(&junk));
        std::fs::remove_file(junk).ok();
    }

    #[test]
    fn bytes_budget_judges_the_bytes_not_the_file() {
        // The file at `path` is small, but the bytes about to be decoded
        // declare a 30000x30000 canvas: the bytes decide.
        let path = write_temp("budget-bytes.gif", ANIMATED_GIF);
        assert!(!bytes_within_decode_budget(&oversized_gif(), &path));
        assert!(bytes_within_decode_budget(ANIMATED_GIF, &path));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn scale_to_fit_only_shrinks() {
        let pixbuf = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 400, 200)
            .expect("allocate pixbuf");
        let scaled = scale_to_fit(&pixbuf, 100);
        assert_eq!((scaled.width(), scaled.height()), (100, 50));
        let kept = scale_to_fit(&pixbuf, 800);
        assert_eq!((kept.width(), kept.height()), (400, 200));
    }

    #[test]
    fn png_and_unreadable_files_are_static() {
        let pixbuf = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 1, 1)
            .expect("allocate pixbuf");
        let png = pixbuf.save_to_bufferv("png", &[]).expect("encode png");
        let png_path = write_temp("still.png", &png);
        let junk_path = write_temp("junk.bin", b"not an image");
        assert!(!may_be_animated(&png_path));
        assert!(!may_be_animated(&junk_path));
        std::fs::remove_file(png_path).ok();
        std::fs::remove_file(junk_path).ok();
    }

    /// Tests that create GTK widgets. They run only when
    /// `CONDUIT_GRAPHICAL_TESTS` is set (see `run_gtk_test`).
    mod graphical {
        use super::*;

        #[test]
        fn animated_gif_shares_one_player_per_display_size() {
            // A player schedules its frames on the default main context, which
            // the GTK test thread holds while other tests pump it.
            crate::timeline_message_widget::tests::run_gtk_test(|| {
                let path = write_temp("shared.gif", ANIMATED_GIF);
                assert!(may_animate(&path));
                let animation =
                    gdk_pixbuf::PixbufAnimation::from_file(&path).expect("animation loads");
                let first = player(&path, 18, &animation, Some(2));
                let second = player(&path, 18, &animation, Some(2));
                let other_size = player(&path, 32, &animation, Some(2));
                assert_eq!(first, second);
                assert_eq!(existing_player(&path, 18), Some(first.clone()));
                assert_ne!(first, other_size);
                assert_eq!(first.intrinsic_width(), 1);
                std::fs::remove_file(path).ok();
            });
        }

        fn frame_renders_during(probe: impl FnOnce()) -> usize {
            let before = FRAME_RENDERS.with(Cell::get);
            probe();
            FRAME_RENDERS.with(Cell::get) - before
        }

        fn shown(player: &AnimatedImage) -> gdk::Texture {
            player
                .imp()
                .frame
                .borrow()
                .clone()
                .expect("a frame is shown")
        }

        #[test]
        fn perf_guard_looping_animation_renders_each_frame_once() {
            crate::timeline_message_widget::tests::run_gtk_test(|| {
                let path = write_temp("loop.gif", ANIMATED_GIF);
                let animation =
                    gdk_pixbuf::PixbufAnimation::from_file(&path).expect("animation loads");
                let mut first_frame = None;
                let renders = frame_renders_during(|| {
                    let player = AnimatedImage::new(&animation, 64, Some(2));
                    first_frame = Some(shown(&player));
                    for _ in 0..10 {
                        player.step_frame();
                    }
                    // Ten steps of a two-frame loop: back on frame 0.
                    assert_eq!(Some(shown(&player)), first_frame);
                });
                std::fs::remove_file(path).ok();
                assert_eq!(renders, 2, "each frame of the loop is scaled once");
            });
        }

        #[test]
        fn perf_guard_released_loop_is_kept_again_and_renders_each_frame_once() {
            crate::timeline_message_widget::tests::run_gtk_test(|| {
                let path = write_temp("released-loop.gif", ANIMATED_GIF);
                let animation =
                    gdk_pixbuf::PixbufAnimation::from_file(&path).expect("animation loads");
                let budget = LOOP_CACHE_BYTES.with(Cell::get);
                let player = player(&path, 64, &animation, Some(2))
                    .downcast::<AnimatedImage>()
                    .expect("an animated player");
                assert_eq!(LOOP_CACHE_BYTES.with(Cell::get), budget + 4);

                // No viewer is mapped, so an idle reclaim frees the kept frame.
                release_unmapped_frames();
                assert_eq!(LOOP_CACHE_BYTES.with(Cell::get), budget);

                let renders = frame_renders_during(|| {
                    for _ in 0..9 {
                        player.step_frame();
                    }
                });
                // Frame 1 comes first and is only shown; the loop is then
                // kept again from frame 0 and replayed.
                assert_eq!(renders, 3, "a released loop is scaled once more");
                assert_eq!(LOOP_CACHE_BYTES.with(Cell::get), budget + 2 * 4);
                drop(player);
                std::fs::remove_file(path).ok();
            });
        }

        #[test]
        fn animation_without_a_frame_count_renders_every_step() {
            crate::timeline_message_widget::tests::run_gtk_test(|| {
                let path = write_temp("noloop.gif", ANIMATED_GIF);
                let animation =
                    gdk_pixbuf::PixbufAnimation::from_file(&path).expect("animation loads");
                let renders = frame_renders_during(|| {
                    let player = AnimatedImage::new(&animation, 64, None);
                    for _ in 0..4 {
                        player.step_frame();
                    }
                });
                std::fs::remove_file(path).ok();
                assert_eq!(renders, 5, "the fallback scales every frame shown");
            });
        }

        #[test]
        fn dropped_players_release_their_loop_budget() {
            crate::timeline_message_widget::tests::run_gtk_test(|| {
                let path = write_temp("budget-loop.gif", ANIMATED_GIF);
                let animation =
                    gdk_pixbuf::PixbufAnimation::from_file(&path).expect("animation loads");
                let before = LOOP_CACHE_BYTES.with(Cell::get);
                let player = AnimatedImage::new(&animation, 64, Some(2));
                player.step_frame();
                assert_eq!(LOOP_CACHE_BYTES.with(Cell::get), before + 2 * 4);
                drop(player);
                assert_eq!(LOOP_CACHE_BYTES.with(Cell::get), before);
                std::fs::remove_file(path).ok();
            });
        }
    }
}
