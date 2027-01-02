use super::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{glib, Box, Button, Image, Label, Orientation, Picture, TextView, ToggleButton, Widget};

use crate::message_markup::MessageRenderContext;
use crate::models::{
    SlackAttachment, SlackAttachmentField, SlackFile, SlackMessage, SlackReaction,
};
use crate::timeline::cache::decode;

#[test]
fn fit_within_keeps_aspect_ratio() {
    assert_eq!(fit_within(128, 128, 32), (32, 32));
    assert_eq!(fit_within(128, 64, 32), (32, 16));
    assert_eq!(fit_within(48, 96, 32), (16, 32));
    assert_eq!(fit_within(16, 16, 32), (32, 32));
    assert_eq!(fit_within(1000, 1, 32), (32, 1));
}

#[test]
fn dispatch_allows_handler_to_replace_itself() {
    let on_action: ActionSlot = Rc::new(RefCell::new(None));
    let replaced = Rc::new(Cell::new(false));
    let slot = on_action.clone();
    let flag = replaced.clone();
    *on_action.borrow_mut() = Some(Rc::new(move |_| {
        // Mirrors a re-render calling `set_on_action` from inside a handler.
        *slot.borrow_mut() = Some(Rc::new(|_| {}));
        flag.set(true);
    }));

    dispatch_timeline_action(&on_action, TimelineAction::OpenThread("1.0".to_string()));

    assert!(replaced.get());
}

#[test]
fn strip_anchor_tags_returns_link_ranges_of_visible_text() {
    let (clean, links) =
        strip_anchor_tags("a &amp; <b>b</b> <a href=\"https://x.io/?a=1&amp;b=2\">link</a> z");
    assert_eq!(clean, "a &amp; <b>b</b> link z");
    assert_eq!(
        links,
        vec![MarkupLink {
            start: 6,
            end: 10,
            href: "https://x.io/?a=1&b=2".into()
        }]
    );
}

pub(crate) fn test_context() -> MessageRenderContext {
    MessageRenderContext {
        user_names: Arc::new(HashMap::from([("U123".to_string(), "Alice".to_string())])),
        user_full_names: Arc::default(),
        user_avatar_urls: Arc::default(),
        bot_user_ids: Arc::default(),
        conversation_titles: Arc::default(),
        private_conversation_ids: Arc::default(),
        inaccessible_conversation_ids: Arc::default(),
        user_statuses: Arc::default(),
        user_group_names: Arc::default(),
        user_group_members: Arc::default(),
        current_user_id: None,
        thread_ts: None,
        timeline_scroll: crate::message_markup::TimelineScrollBehavior::default(),
        image_assets: HashMap::default(),
        failed_image_urls: std::collections::HashSet::default(),
        recent_reactions: Vec::new(),
        custom_emojis: Arc::default(),
        last_read: None,
        unread_separator_ts: None,
    }
}

type GtkTestJob = std::boxed::Box<dyn FnOnce() + Send>;
type GtkTestRunner = Result<std::sync::mpsc::Sender<GtkTestJob>, String>;
static GTK_TEST_RUNNER: std::sync::OnceLock<GtkTestRunner> = std::sync::OnceLock::new();

/// Whether graphical tests (anything that creates GTK widgets or needs a
/// display) should run. Plain `cargo test` leaves `CONDUIT_GRAPHICAL_TESTS`
/// unset and skips them without touching GTK; the pre-push hook and CI set it
/// to `1` under Xvfb.
pub(crate) fn graphical_tests_enabled() -> bool {
    std::env::var_os("CONDUIT_GRAPHICAL_TESTS").is_some_and(|v| !v.is_empty() && v != "0")
}

fn start_gtk_test_runner() -> GtkTestRunner {
    let (tx, rx) = std::sync::mpsc::channel::<GtkTestJob>();
    let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new()
        .name("gtk-test-worker".into())
        .spawn(move || {
            // gtk_init would otherwise apply the user's locale to the
            // whole test process, so date tests on other threads would
            // format month names in, say, Dutch depending on test order.
            gtk::disable_setlocale();
            let init = match std::panic::catch_unwind(gtk::init) {
                Ok(Ok(())) => Ok(()),
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err("gtk::init panicked".to_string()),
            };
            let ok = init.is_ok();
            if ok {
                // A host input method module (IBus) asks for the X11 window
                // of surfaces that are already gone and segfaults under
                // Xvfb, so tests always use GTK's built-in one.
                if let Some(settings) = gtk::Settings::default() {
                    settings.set_gtk_im_module(Some("gtk-im-context-simple"));
                }
            }
            let _ = init_tx.send(init);
            if !ok {
                return;
            }
            while let Ok(job) = rx.recv() {
                job();
            }
        })
        .map_err(|err| err.to_string())?;
    init_rx.recv().map_err(|err| err.to_string())??;
    Ok(tx)
}

/// Whether a test thread named `thread_name` may call `run_gtk_test`. libtest
/// names each test thread after its path; names that are not test paths (no
/// `::`) are not checked.
fn graphical_placement_ok(thread_name: &str) -> bool {
    !thread_name.contains("::") || thread_name.contains("::graphical::")
}

/// Runs `f` on a shared GTK thread. Returns at once, passing as skipped,
/// unless `CONDUIT_GRAPHICAL_TESTS` is set; then GTK must initialise or the
/// test panics, so a missing display never passes silently. The caller must
/// live in a `mod graphical`, which is how CI selects graphical tests.
pub(crate) fn run_gtk_test<F: FnOnce() + Send + 'static>(f: F) {
    let current = std::thread::current();
    if let Some(name) = current.name() {
        assert!(
            graphical_placement_ok(name),
            "{name} uses run_gtk_test outside a `mod graphical`; move it there, \
             or CI's `graphical::` filter will never run it"
        );
    }
    if !graphical_tests_enabled() {
        return;
    }
    let sender = GTK_TEST_RUNNER
        .get_or_init(start_gtk_test_runner)
        .as_ref()
        .unwrap_or_else(|err| {
            panic!("CONDUIT_GRAPHICAL_TESTS is set but GTK failed to initialise: {err}")
        });

    let (done_tx, done_rx) =
        std::sync::mpsc::channel::<Result<(), std::boxed::Box<dyn std::any::Any + Send>>>();
    let job = std::boxed::Box::new(move || {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        if res.is_err() {
            for widget in gtk::Window::list_toplevels() {
                if let Ok(window) = widget.downcast::<gtk::Window>() {
                    window.destroy();
                }
            }
            pump(10);
        }
        let _ = done_tx.send(res);
    });
    sender.send(job).expect("GTK test worker is gone");
    if let Err(panic_payload) = done_rx.recv().expect("GTK test worker died mid-test") {
        let msg = panic_payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| panic_payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic payload>");
        eprintln!("gtk-test-worker panic: {msg}");
        std::panic::resume_unwind(panic_payload);
    }
}

#[test]
fn rich_text_channel_element_renders_as_pill_instead_of_vanishing() {
    let token = crate::timeline_document_widget::inlines_to_mrkdwn(&[
        crate::rich_message::RichInline::Channel("C123".to_string()),
    ]);
    assert_eq!(token, "<#C123>");

    let mut context = test_context();
    Arc::make_mut(&mut context.conversation_titles)
        .insert("C123".to_string(), "#general".to_string());
    let pango = crate::message_markup::mrkdwn_to_pango(&token, &context);
    assert!(pango.contains("background=\"#D6ECFF\""));
    assert!(pango.contains("general"));
}

#[test]
fn rich_text_usergroup_element_renders_its_handle() {
    let token = crate::timeline_document_widget::inlines_to_mrkdwn(&[
        crate::rich_message::RichInline::UserGroup("S0614TZR7".to_string()),
    ]);
    let mut context = test_context();
    Arc::make_mut(&mut context.user_group_names)
        .insert("S0614TZR7".to_string(), "cloudops-support".to_string());
    let pango = crate::message_markup::mrkdwn_to_pango(&token, &context);
    assert!(pango.contains("@cloudops-support"), "{pango}");
    assert!(
        pango.contains("<a href=\"conduit-usergroup://S0614TZR7\">"),
        "group pill should link to its members: {pango}"
    );
}

#[test]
fn graphical_placement_accepts_only_graphical_modules_or_non_test_threads() {
    assert!(graphical_placement_ok("a::graphical::b"));
    assert!(!graphical_placement_ok("a::tests::b"));
    assert!(graphical_placement_ok("gtk-test-worker"));
}

#[test]
fn media_collapse_key_is_stable_and_namespaced_per_slot() {
    let a = media_collapse_key("1710000000.000100", "file:0");
    let b = media_collapse_key("1710000000.000100", "file:0");
    assert_eq!(
        a, b,
        "querying the same ts/slot twice must yield the same key"
    );

    let c = media_collapse_key("1710000000.000100", "attachment:0");
    assert_ne!(
        a, c,
        "a file and an attachment at the same index must not collide"
    );
}

pub(crate) fn descendants(root: &Widget) -> Vec<Widget> {
    let mut found = Vec::new();
    let mut child = root.first_child();
    while let Some(widget) = child {
        found.push(widget.clone());
        found.extend(descendants(&widget));
        child = widget.next_sibling();
    }
    found
}

fn label_texts(root: &Widget) -> Vec<String> {
    descendants(root)
        .into_iter()
        .filter_map(|widget| widget.downcast::<Label>().ok())
        .map(|label| label.text().to_string())
        .collect()
}

fn cached_roundtrip(message: SlackMessage) -> SlackMessage {
    let stored = serde_json::to_value(crate::slack_message_wire::normalize_cached_message(message))
        .expect("message serializes for the cache");
    crate::slack_message_wire::normalize_cached_message(
        serde_json::from_value(stored).expect("cached message deserializes"),
    )
}

fn giphy_command_message() -> SlackMessage {
    crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
        "type": "message",
        "user": "U04R5M67EBV",
        "bot_id": "B8D9J9E80",
        "app_id": "A0F827J2C",
        "text": "plumber",
        "ts": "1789462599.765779",
        "bot_profile": {
            "id": "B8D9J9E80",
            "app_id": "A0F827J2C",
            "name": "giphy",
            "icons": {"image_72": "https://a.slack-edge.com/dc483/img/plugins/giphy/service_72.png"}
        },
        "blocks": [
            {
                "type": "image",
                "block_id": "giphy",
                "title": {"type": "plain_text", "text": "plumber", "emoji": true},
                "image_url": "https://media4.giphy.com/media/9TbgGqK1KhpnNORo9a/giphy.gif?cid=1&rid=giphy.gif&ct=g",
                "alt_text": "plumber",
                "image_width": 480,
                "image_height": 270,
                "image_bytes": 1234567,
                "is_animated": true
            },
            {
                "type": "context",
                "elements": [
                    {
                        "type": "image",
                        "image_url": "https://a.slack-edge.com/dc483/img/plugins/giphy/service_32.png",
                        "alt_text": "giphy logo"
                    },
                    {
                        "type": "mrkdwn",
                        "text": "Posted using /giphy | GIF by <https://giphy.com/channel/fuzzyghost/|fuzzyghost>"
                    }
                ]
            }
        ]
    }))
    .into_message()
    .expect("giphy message parses")
}

#[test]
fn giphy_command_message_keeps_title_image_context_and_user_through_cache() {
    let message = cached_roundtrip(giphy_command_message());

    assert_eq!(message.app_invoking_user_id(), Some("U04R5M67EBV"));
    let crate::rich_message::MessageNode::Image(image) = &message.document.nodes()[0] else {
        panic!(
            "first node should be the GIF image: {:?}",
            message.document.nodes()
        );
    };
    assert_eq!(image.title.as_deref(), Some("plumber"));
    assert_eq!((image.width, image.height), (Some(480), Some(270)));
    let crate::rich_message::MessageNode::Context(elements) = &message.document.nodes()[1] else {
        panic!("second node should be the context line");
    };
    assert!(matches!(
        &elements[0],
        crate::rich_message::MessageContextElement::Image(icon)
            if icon.url.as_deref()
                == Some("https://a.slack-edge.com/dc483/img/plugins/giphy/service_32.png")
    ));
    assert_eq!(
        message.document.image_urls().collect::<Vec<_>>(),
        vec![
            "https://media4.giphy.com/media/9TbgGqK1KhpnNORo9a/giphy.gif?cid=1&rid=giphy.gif&ct=g",
            "https://a.slack-edge.com/dc483/img/plugins/giphy/service_32.png",
        ]
    );
}

#[test]
fn app_message_author_prefers_known_invoking_person_only() {
    let message = cached_roundtrip(giphy_command_message());
    let mut ctx = test_context();
    assert_eq!(
        ctx.display_user_id(&message),
        None,
        "unknown user keeps the app"
    );

    Arc::make_mut(&mut ctx.user_full_names)
        .insert("U04R5M67EBV".to_string(), "Robey Groeneweg".to_string());
    assert_eq!(ctx.display_user_id(&message), Some("U04R5M67EBV"));

    Arc::make_mut(&mut ctx.bot_user_ids).insert("U04R5M67EBV".to_string());
    assert_eq!(
        ctx.display_user_id(&message),
        None,
        "bot users keep the app"
    );
}

pub(crate) struct TempTestDir(PathBuf);

impl TempTestDir {
    pub(crate) fn new(prefix: &str) -> Self {
        static NEXT_NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nonce = NEXT_NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "conduit-media-test-{prefix}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn test_parse_text_segments() {
    let text = "Hello\n```rust\nfn main() {}\n```\n> quoted\nMore text";
    let segments = parse_text_segments(text);
    assert_eq!(segments.len(), 4);
    assert_eq!(segments[0], TextSegment::Normal("Hello".to_string()));
    assert_eq!(
        segments[1],
        TextSegment::CodeBlock {
            lang: Some("rust".to_string()),
            code: "fn main() {}".to_string(),
        }
    );
    assert_eq!(segments[2], TextSegment::Quote("quoted".to_string()));
    assert_eq!(segments[3], TextSegment::Normal("More text".to_string()));
}

#[test]
fn test_file_size_formatting() {
    assert_eq!(format_file_size(500), "500 B");
    assert_eq!(format_file_size(2048), "2.0 KB");
    assert_eq!(format_file_size(1572864), "1.5 MB");
    assert_eq!(format_file_size(10737418240), "10.0 GB");
}

fn find_descendant(widget: &Widget, pred: &dyn Fn(&Widget) -> bool) -> Option<Widget> {
    if pred(widget) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_descendant(&current, pred) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn find_menu_button(widget: &Widget) -> Option<gtk::MenuButton> {
    if let Some(button) = widget.downcast_ref::<gtk::MenuButton>() {
        return Some(button.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_menu_button(&current) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn read_test_messages() -> Vec<SlackMessage> {
    (0..3)
        .rev()
        .map(|i| SlackMessage {
            ts: format!("1700000{i:03}.000100"),
            user: Some("U123".to_string()),
            text: Some(format!("message {i}")),
            ..Default::default()
        })
        .collect()
}

/// Spins the default main context for `ms` milliseconds.
pub(crate) fn pump(ms: u64) {
    let context = glib::MainContext::default();
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        context.iteration(false);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Pumps until `condition` holds or `timeout_ms` elapses, returning whether
/// `condition` became true before the deadline.
pub(crate) fn try_pump_until(timeout_ms: u64, mut condition: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    loop {
        if condition() {
            return true;
        }
        if std::time::Instant::now() >= end {
            return condition();
        }
        pump(10);
    }
}

/// Pumps until `done` holds or `ms` elapse, so a loaded test run still
/// gets the first layout and dwell in.
pub(crate) fn pump_until(ms: u64, done: impl Fn() -> bool) {
    let _ = try_pump_until(ms, done);
}

/// [`pump_until`] that fails at once when `done` never holds, naming what
/// was waited for and the state `observed` at the end, so a loaded run
/// cannot fall through to assertions about a state it never reached.
pub(crate) fn wait_for(
    ms: u64,
    what: &str,
    observed: impl Fn() -> String,
    done: impl Fn() -> bool,
) {
    pump_until(ms, &done);
    assert!(
        done(),
        "timed out after {ms} ms waiting for {what}: {}",
        observed()
    );
}

/// Presents `window` and pumps until its first layout. On Wayland the
/// toplevel is only sized once the compositor configures it, and a
/// GtkListView `scroll_to` issued before that is lost, so a timeline filled
/// in the same turn as `present()` would open at its oldest row there.
fn present_and_wait_for_layout(window: &gtk::Window) {
    window.present();
    pump_until(5000, || window.height() > 0);
    assert!(window.height() > 0, "window was never laid out");
}

/// Pumps until the timeline sits at its newest message, failing loudly if
/// it never gets there.
fn wait_until_at_bottom(view: &NativeTimelineView) {
    let vadj = view.scrolled_window.vadjustment();
    let at_bottom = || vadj.value() > 0.0 && vadj.upper() - vadj.page_size() - vadj.value() < 1.0;
    pump_until(5000, at_bottom);
    assert!(
        at_bottom(),
        "opens at the newest message: value {} of upper {} page {}",
        vadj.value(),
        vadj.upper(),
        vadj.page_size()
    );
}

fn record_auto_marks(view: &NativeTimelineView) -> Rc<RefCell<Vec<String>>> {
    let marks: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let recorded = marks.clone();
    view.set_on_action(move |action| {
        if let TimelineAction::AutoMarkRead { ts, .. } = action {
            recorded.borrow_mut().push(ts);
        }
    });
    marks
}

/// Bound message rows and their widgets; a rebind replaces the widget.
fn bound_row_widgets(view: &NativeTimelineView) -> Vec<(String, Widget)> {
    view.bound_items
        .borrow()
        .iter()
        .filter_map(glib::WeakRef::upgrade)
        .filter_map(|item| {
            let obj = item.item().and_downcast::<TimelineMessageObject>()?;
            let child = item.child()?;
            (!obj.is_day_separator()).then(|| (obj.message().ts.clone(), child))
        })
        .collect()
}

/// Timestamps whose bound widget differs from `before`.
fn rebound_rows(view: &NativeTimelineView, before: &[(String, Widget)]) -> Vec<String> {
    let after = bound_row_widgets(view);
    before
        .iter()
        .filter(|(ts, widget)| {
            after
                .iter()
                .find(|(after_ts, _)| after_ts == ts)
                .is_some_and(|(_, after_widget)| after_widget != widget)
        })
        .map(|(ts, _)| ts.clone())
        .collect()
}

pub(crate) type TextureExecutor = decode::ManualExecutor<decode::TextureKey, decode::Decoded>;

/// Runs static texture decodes on a manual executor until dropped.
pub(crate) struct ManualDecodes(pub(crate) Rc<TextureExecutor>);

impl ManualDecodes {
    pub(crate) fn install() -> Self {
        clear_timeline_view_caches();
        let executor = TextureExecutor::new();
        decode::install_texture_executor_for_tests(executor.clone());
        Self(executor)
    }

    /// Decodes everything running, and whatever that lets start, as the
    /// workers would. Returns the keys in completion order.
    pub(crate) fn finish_all(&self) -> Vec<decode::TextureKey> {
        let mut finished = Vec::new();
        while let Some(key) = self.0.running().first().cloned() {
            assert!(finished.len() < 1000, "decodes keep coming");
            self.0.complete(0, decode::decode_now_for_tests(&key));
            finished.push(key);
        }
        finished
    }
}

impl Drop for ManualDecodes {
    fn drop(&mut self) {
        decode::reset_texture_decoder_for_tests();
    }
}

/// A directory inside the image asset cache, where row binds accept files.
pub(crate) struct AssetCacheTestDir(pub(crate) PathBuf);

impl AssetCacheTestDir {
    pub(crate) fn new(prefix: &str) -> Self {
        let dir = crate::config::image_asset_cache_dir()
            .join(format!("conduit-test-{prefix}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("asset cache test dir");
        Self(dir)
    }
}

impl Drop for AssetCacheTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Pictures under `root` that wait on, or show, an off-thread decode.
fn deferred_pictures(root: &Widget) -> Vec<(Picture, decode::DeferredPaintable)> {
    descendants(root)
        .into_iter()
        .filter_map(|widget| widget.downcast::<Picture>().ok())
        .filter_map(|picture| {
            let deferred = picture
                .paintable()
                .and_downcast::<decode::DeferredPaintable>()?;
            Some((picture, deferred))
        })
        .collect()
}

fn collect_link_labels(widget: &Widget, labels: &mut Vec<Label>) {
    if let Some(label) = widget.downcast_ref::<Label>() {
        if label.label().contains("<a href=") {
            labels.push(label.clone());
        }
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        collect_link_labels(&current, labels);
        child = current.next_sibling();
    }
}

#[test]
fn row_qualifies_when_fully_visible() {
    assert!(row_qualifies_for_read(0.0, 100.0, 500.0));
}

#[test]
fn row_qualifies_via_own_height_even_if_small_viewport_fraction() {
    // A short row (40px) fully on-screen inside a tall viewport (2000px)
    // satisfies the row-height condition even though it's a tiny sliver
    // of the viewport.
    assert!(row_qualifies_for_read(10.0, 50.0, 2000.0));
}

#[test]
fn row_qualifies_via_viewport_height_for_a_row_taller_than_the_viewport() {
    // A row taller than the viewport can never show 80% of itself, but
    // qualifies once it covers 80% of the viewport instead.
    assert!(row_qualifies_for_read(-500.0, 1000.0, 400.0));
}

#[test]
fn row_does_not_qualify_when_mostly_scrolled_past() {
    // Only the top 20px of a 100px row is visible in a tall viewport.
    assert!(!row_qualifies_for_read(-80.0, 20.0, 2000.0));
}

#[test]
fn row_does_not_qualify_when_fully_offscreen() {
    assert!(!row_qualifies_for_read(600.0, 700.0, 500.0));
    assert!(!row_qualifies_for_read(-200.0, -100.0, 500.0));
}

#[test]
fn row_does_not_qualify_for_degenerate_sizes() {
    assert!(!row_qualifies_for_read(0.0, 0.0, 500.0));
    assert!(!row_qualifies_for_read(0.0, 100.0, 0.0));
}

#[test]
fn test_extract_custom_emojis_and_prepare_markup() {
    let pango = "Hello <b><conduit-custom-emoji name=\"heart-sparkle\" url=\"https://example.com/heart.gif\"/></b> world";
    let (clean, emojis) = extract_custom_emojis_and_prepare_markup(pango);
    assert_eq!(clean, "Hello <b>\u{FFFC}</b> world");
    assert_eq!(emojis.len(), 1);
    assert_eq!(emojis[0].name, "heart-sparkle");
    assert_eq!(emojis[0].url, "https://example.com/heart.gif");
}

#[test]
fn test_can_group_messages() {
    let prev = SlackMessage {
        ts: "1700000000.000100".to_string(),
        user: Some("U123".to_string()),
        text: Some("first".to_string()),
        ..Default::default()
    };
    let curr_same = SlackMessage {
        ts: "1700000050.000100".to_string(),
        user: Some("U123".to_string()),
        text: Some("second".to_string()),
        ..Default::default()
    };
    assert!(can_group_messages(&prev, &curr_same));

    // Different user
    let curr_diff_user = SlackMessage {
        ts: "1700000050.000100".to_string(),
        user: Some("U456".to_string()),
        text: Some("second".to_string()),
        ..Default::default()
    };
    assert!(!can_group_messages(&prev, &curr_diff_user));

    // >= 180 seconds apart
    let curr_late = SlackMessage {
        ts: "1700000181.000100".to_string(),
        user: Some("U123".to_string()),
        text: Some("too late".to_string()),
        ..Default::default()
    };
    assert!(!can_group_messages(&prev, &curr_late));

    // Negative delta (out of order)
    let curr_before = SlackMessage {
        ts: "1699999990.000100".to_string(),
        user: Some("U123".to_string()),
        text: Some("earlier".to_string()),
        ..Default::default()
    };
    assert!(!can_group_messages(&prev, &curr_before));

    // System message subtype
    let curr_system = SlackMessage {
        ts: "1700000050.000100".to_string(),
        user: Some("U123".to_string()),
        subtype: Some("channel_join".to_string()),
        ..Default::default()
    };
    assert!(!can_group_messages(&prev, &curr_system));

    // Thread broadcast
    let curr_broadcast = SlackMessage {
        ts: "1700000050.000100".to_string(),
        user: Some("U123".to_string()),
        is_thread_broadcast: Some(true),
        ..Default::default()
    };
    assert!(!can_group_messages(&prev, &curr_broadcast));
}

pub(crate) fn save_test_image(path: &Path, format: &str, width: i32, height: i32) {
    gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, width, height)
        .expect("pixbuf")
        .savev(path, format, &[])
        .expect("save");
}

/// Shows `widget` in a window until its pictures have asked for their
/// decodes, then lets `decodes` finish them. Returns the window.
fn show_and_decode(decodes: &ManualDecodes, widget: &impl IsA<Widget>) -> gtk::Window {
    let window = gtk::Window::new();
    window.set_child(Some(widget));
    window.present();
    pump_until(500, || !decodes.0.running().is_empty());
    decodes.finish_all();
    window
}

fn decode_reaction_on_a_worker(path: &Path) -> Result<gtk::gdk::Texture, decode::DecodeError> {
    let key = decode::TextureKey {
        path: path.to_path_buf(),
        spec: decode::TextureSpec::Reaction,
    };
    std::thread::spawn(move || decode::decode_key(&key))
        .join()
        .expect("worker panicked")
}

#[test]
fn reaction_emoji_are_scaled_in_the_worker() {
    let temp_dir = TempTestDir::new("reaction-worker");
    // Over 128 px: decoded by gdk-pixbuf and scaled before leaving the worker.
    let large = temp_dir.path().join("large.png");
    save_test_image(&large, "png", 256, 128);
    let texture = decode_reaction_on_a_worker(&large).expect("scaled");
    assert_eq!((texture.width(), texture.height()), (32, 16));
    // Small PNG and JPEG keep their size; GTK scales them when it paints.
    for (name, format) in [("small.png", "png"), ("small.jpg", "jpeg")] {
        let path = temp_dir.path().join(name);
        save_test_image(&path, format, 96, 48);
        let texture = decode_reaction_on_a_worker(&path).expect("in process");
        assert_eq!((texture.width(), texture.height()), (96, 48), "{name}");
    }
    let missing = temp_dir.path().join("missing.png");
    assert!(matches!(
        decode_reaction_on_a_worker(&missing),
        Err(decode::DecodeError::Transient(_))
    ));
    let junk = temp_dir.path().join("junk.png");
    std::fs::write(&junk, b"\x89PNG\r\n\x1a\n not really").expect("write junk");
    assert!(matches!(
        decode_reaction_on_a_worker(&junk),
        Err(decode::DecodeError::Permanent(_))
    ));
}

#[test]
fn memory_texture_keeps_the_pixbuf_pixels() {
    for alpha in [false, true] {
        let pixbuf =
            gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, alpha, 8, 3, 2).expect("pixbuf");
        pixbuf.fill(0x1020_30ff);
        let texture = crate::timeline::reactions::memory_texture(&pixbuf);
        assert_eq!((texture.width(), texture.height()), (3, 2));
        let mut pixels = vec![0u8; 3 * 2 * 4];
        texture.download(&mut pixels, 3 * 4);
        // Cairo ARGB32 in native byte order: B, G, R, A on little endian.
        assert_eq!(&pixels[..4], &[0x30, 0x20, 0x10, 0xff], "alpha {alpha}");
    }
}

fn cached_reaction_size(path: &Path) -> (i32, i32) {
    let texture = REACTION_TEXTURE_CACHE
        .with(|cache| cache.borrow_mut().get(path))
        .expect("emoji cached");
    (texture.width(), texture.height())
}

#[test]
fn scroll_behavior_pins_only_fresh_bottom_or_following_renders() {
    use crate::message_markup::TimelineScrollBehavior as B;
    for behavior in [B::Preserve, B::PreservePrepend, B::Bottom, B::StickToBottom] {
        assert!(pins_to_bottom(behavior, true, false), "{behavior:?} fresh");
    }
    assert!(pins_to_bottom(B::Bottom, false, false));
    assert!(pins_to_bottom(B::StickToBottom, false, true));
    assert!(!pins_to_bottom(B::StickToBottom, false, false));
    assert!(!pins_to_bottom(B::Preserve, false, true));
    assert!(!pins_to_bottom(B::PreservePrepend, false, true));
}

#[test]
fn oldest_edge_is_within_half_a_page_of_the_top() {
    assert!(near_oldest_edge(0.0, 500.0));
    assert!(near_oldest_edge(249.0, 500.0));
    assert!(!near_oldest_edge(250.0, 500.0));
    assert!(!near_oldest_edge(0.0, 0.0), "unallocated view never pages");
}

#[test]
fn older_page_backoff_grows_caps_and_resets() {
    use std::time::{Duration, Instant};
    let backoff = OlderPageBackoff::default();
    let now = Instant::now();
    assert!(!backoff.cooling_down(now));
    let delays: Vec<u64> = (0..7).map(|_| backoff.fail(now).as_secs()).collect();
    assert_eq!(delays, vec![2, 4, 8, 16, 30, 30, 30]);
    assert!(backoff.cooling_down(now + Duration::from_secs(29)));
    assert!(!backoff.cooling_down(now + Duration::from_secs(30)));
    backoff.reset();
    assert!(!backoff.cooling_down(now));
    assert_eq!(backoff.fail(now), Duration::from_secs(2));
}

#[test]
fn store_splices_replace_only_changed_rows() {
    let message = |ts: &str, text: &str| SlackMessage {
        ts: ts.to_string(),
        user: Some("U123".to_string()),
        text: Some(text.to_string()),
        ..Default::default()
    };
    let items = |messages: &[SlackMessage]| {
        messages
            .iter()
            .cloned()
            .map(|m| TimelineMessageObject::new(std::sync::Arc::new(m)))
            .collect::<Vec<_>>()
    };
    let old = items(&[
        message("1700000000.000100", "a"),
        message("1700000000.000200", "b"),
        message("1700000000.000300", "c"),
    ]);
    // First row edited, middle untouched, last removed, one appended.
    let new = items(&[
        message("1700000000.000100", "a edited"),
        message("1700000000.000200", "b"),
        message("1700000000.000400", "d"),
    ]);

    let splices = super::model::store_splices(&old, &new);
    let summary = splices
        .iter()
        .map(|splice| (splice.position, splice.removed, splice.inserted.len()))
        .collect::<Vec<_>>();
    assert_eq!(summary, [(0, 1, 1), (2, 1, 1)]);

    // Out-of-order input falls back to one span between prefix and suffix.
    let shuffled = items(&[
        message("1700000000.000200", "b"),
        message("1700000000.000100", "a"),
        message("1700000000.000300", "c"),
    ]);
    let splices = super::model::store_splices(&old, &shuffled);
    assert_eq!(splices.len(), 1);
    assert_eq!((splices[0].position, splices[0].removed), (0, 2));
}

#[test]
fn thread_root_preview_is_a_plain_first_line_capped_in_length() {
    let ctx = test_context();
    assert_eq!(
        thread_root_preview("\n  Hi <@U123>, &lt;ping&gt;\nsecond line", &ctx).as_deref(),
        Some("Hi @Alice, <ping>")
    );
    assert_eq!(thread_root_preview(" \n ", &ctx), None);
    let long = "x".repeat(200);
    let preview = thread_root_preview(&long, &ctx).expect("preview");
    assert_eq!(preview.chars().count(), 81);
    assert!(preview.ends_with('\u{2026}'));
}

/// Tests that create GTK widgets. They run only when
/// `CONDUIT_GRAPHICAL_TESTS` is set (see `run_gtk_test`).
mod graphical {
    use super::*;

    #[test]
    fn thread_input_text_caret_selects_without_editing() {
        run_gtk_test(|| {
            let widget = create_message_text_widget("Synthetic message", &test_context(), None);
            let label = widget.downcast::<gtk::Label>().unwrap();
            assert!(label.is_selectable() && label.gets_focus_on_click());
            label.select_region(4, 7);
            assert_eq!(label.selection_bounds(), Some((4, 7)));
        });
    }

    #[test]
    fn giphy_command_message_renders_user_title_image_and_context() {
        run_gtk_test(|| {
            let message = cached_roundtrip(giphy_command_message());
            let mut ctx = test_context();
            Arc::make_mut(&mut ctx.user_full_names)
                .insert("U04R5M67EBV".to_string(), "Robey Groeneweg".to_string());

            let widget =
                build_timeline_message_widget(&message, &ctx, None, None, None, None, None, true)
                    .upcast::<Widget>();
            let texts = label_texts(&widget);

            assert!(
                texts.iter().any(|text| text == "Robey Groeneweg"),
                "{texts:?}"
            );
            assert!(!texts.iter().any(|text| text == "giphy"), "{texts:?}");
            assert!(texts.iter().any(|text| text == "plumber"), "{texts:?}");
            assert!(
                texts
                    .iter()
                    .any(|text| text.starts_with("Posted using /giphy | GIF by")),
                "{texts:?}"
            );
            assert!(descendants(&widget)
                .iter()
                .any(|widget| widget.has_css_class("timeline-media-title")));
            assert!(descendants(&widget)
                .iter()
                .any(|widget| widget.has_css_class("timeline-media-placeholder")));
        });
    }

    #[test]
    fn cached_gif_picker_message_renders_titled_placeholder() {
        run_gtk_test(|| {
            let cached: SlackMessage = serde_json::from_value(serde_json::json!({
            "type": "message",
            "user": "U015HMNHYES",
            "text": "",
            "ts": "1789462245.306079",
            "files": null,
            "blocks": null,
            "attachments": null,
            "author": {"User": {"user_id": "U015HMNHYES"}},
            "document": {
                "nodes": [{"Image": {
                    "url": "https://media1.giphy.com/media/VF4jocEMAWVAVYRIQu/200w.gif?cid=b7&rid=200w.gif&ct=g",
                    "alt": "Oh Yeah Yes GIF by FILMRISE",
                    "title": "GIF"
                }}],
                "accessible_fallback": null
            },
            "content_version": 1
        }))
        .expect("cached GIF picker message deserializes");
            let message = crate::slack_message_wire::normalize_cached_message(cached);

            let widget = build_timeline_message_widget(
                &message,
                &test_context(),
                None,
                None,
                None,
                None,
                None,
                true,
            )
            .upcast::<Widget>();

            assert!(label_texts(&widget).iter().any(|text| text == "GIF"));
            let placeholder = descendants(&widget)
                .into_iter()
                .find(|widget| widget.has_css_class("timeline-media-placeholder"))
                .expect("pending GIF reserves a placeholder");
            assert_eq!(
                placeholder.tooltip_text().as_deref(),
                Some("Oh Yeah Yes GIF by FILMRISE")
            );
        });
    }

    #[test]
    fn downloaded_document_image_renders_picture_fitted_to_media_box() {
        run_gtk_test(|| {
            let temp_dir = TempTestDir::new("wide");
            let path = temp_dir.path().join("wide.png");
            gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 960, 540)
                .expect("pixbuf")
                .savev(&path, "png", &[])
                .expect("png written");

            let image = crate::rich_message::MessageImage::new(
                Some("https://media1.giphy.com/media/x/giphy.gif".to_string()),
                "wide",
                Some("GIF".to_string()),
            );
            let resolved = path.clone();
            let resolve = move |_: &str| Some(resolved.clone());
            let is_failed = |_: &str| false;
            let target = Box::new(Orientation::Vertical, 0);
            crate::timeline_document_widget::DocumentRenderer::new(
                &test_context(),
                crate::timeline_media::MediaSources {
                    resolve: &resolve,
                    is_failed: &is_failed,
                },
                "1789462245.306079",
                None,
            )
            .render(&[crate::rich_message::MessageNode::Image(image)], &target);

            let picture = descendants(target.upcast_ref())
                .into_iter()
                .find_map(|widget| widget.downcast::<Picture>().ok())
                .expect("downloaded image renders a picture");
            assert_eq!(picture.size_request(), (480, 270));
            assert!(picture.has_css_class("timeline-media-image"));
        });
    }

    #[test]
    fn file_shown_as_document_image_is_not_rendered_twice() {
        run_gtk_test(|| {
            let url = "https://files.slack.com/files-pri/T1-F1/photo.png";
            let mut message = SlackMessage {
                ts: "1700000000.000500".to_string(),
                user: Some("U123".to_string()),
                files: Some(vec![SlackFile {
                    id: Some("F1".to_string()),
                    mimetype: Some("image/png".to_string()),
                    url_private: Some(url.to_string()),
                    thumb_360: Some(url.to_string()),
                    ..Default::default()
                }]),
                blocks: Some(serde_json::json!([{
                    "type": "image",
                    "alt_text": "photo",
                    "slack_file": {"url": url}
                }])),
                ..Default::default()
            };
            message.refresh_canonical_content();

            let widget = build_timeline_message_widget(
                &message,
                &test_context(),
                None,
                None,
                None,
                None,
                None,
                true,
            )
            .upcast::<Widget>();
            let all = descendants(&widget);

            assert!(!all
                .iter()
                .any(|widget| widget.has_css_class("timeline-image-container")));
            assert_eq!(
                all.iter()
                    .filter(|widget| widget.downcast_ref::<ToggleButton>().is_some())
                    .count(),
                1
            );
        });
    }

    #[test]
    fn author_header_is_a_menu_target_for_people_only() {
        run_gtk_test(|| {
            let message = SlackMessage {
                ts: "1700000000.000100".to_string(),
                user: Some("U123".to_string()),
                text: Some("hi".to_string()),
                ..Default::default()
            };

            let seen: Rc<RefCell<Vec<String>>> = Rc::default();
            let recorder = seen.clone();
            let on_action: Rc<dyn Fn(TimelineAction)> = Rc::new(move |action| {
                recorder.borrow_mut().push(format!("{action:?}"));
            });

            let widget = build_timeline_message_widget(
                &message,
                &test_context(),
                None,
                None,
                None,
                None,
                Some(&on_action),
                true,
            );
            let button = find_menu_button(widget.upcast_ref()).expect("author menu button");
            // The menu is built on first open (see
            // perf_guard_author_menus_build_their_popover_on_first_open).
            assert!(button.is_sensitive(), "the button can open its menu");
            let window = gtk::Window::new();
            window.set_child(Some(&widget));
            window.present();
            button.popup();
            pump_until(2000, || button.popover().is_some_and(|p| p.is_visible()));
            let model = button.menu_model().expect("opening builds the menu");
            let items: Vec<(String, String)> = (0..model.n_items())
                .map(|i| {
                    let attr = |name: &str| {
                        model
                            .item_attribute_value(i, name, None)
                            .and_then(|value| value.get::<String>())
                            .unwrap_or_default()
                    };
                    (attr("label"), attr("action"))
                })
                .collect();
            assert_eq!(
                items,
                [
                    ("Message…".to_string(), "author.message".to_string()),
                    ("Profile".to_string(), "author.profile".to_string()),
                ]
            );
            assert!(button
                .popover()
                .and_downcast::<gtk::PopoverMenu>()
                .is_some_and(|popover| popover.menu_model().as_ref() == Some(&model)));
            button.popdown();
            window.set_child(None::<&Widget>);
            window.destroy();
            let mut focusable = 0;
            let mut stack = vec![widget.clone().upcast::<Widget>()];
            while let Some(current) = stack.pop() {
                if current.is::<gtk::ToggleButton>() && current.is_focusable() {
                    focusable += 1;
                }
                let mut child = current.first_child();
                while let Some(next) = child {
                    child = next.next_sibling();
                    stack.push(next);
                }
            }
            assert_eq!(focusable, 1, "only the name button is focusable");
            button.activate_action("author.profile", None).unwrap();
            button.activate_action("author.message", None).unwrap();
            assert_eq!(
                *seen.borrow(),
                ["ShowProfile(\"U123\")", "MessageUser(\"U123\")"]
            );

            // Yourself: Message is disabled, Profile stays available.
            let mut own = test_context();
            own.current_user_id = Some("U123".to_string());
            let widget = build_timeline_message_widget(
                &message,
                &own,
                None,
                None,
                None,
                None,
                Some(&on_action),
                true,
            );
            let button = find_menu_button(widget.upcast_ref()).expect("author menu button");
            seen.borrow_mut().clear();
            button.activate_action("author.message", None).unwrap();
            assert!(seen.borrow().is_empty());
            button.activate_action("author.profile", None).unwrap();
            assert_eq!(seen.borrow().len(), 1);

            // Bot users get the same menu as people.
            let mut bot = test_context();
            bot.bot_user_ids = Arc::new(HashSet::from(["U123".to_string()]));
            let widget = build_timeline_message_widget(
                &message,
                &bot,
                None,
                None,
                None,
                None,
                Some(&on_action),
                true,
            );
            let button = find_menu_button(widget.upcast_ref()).expect("author menu button");
            seen.borrow_mut().clear();
            button.activate_action("author.message", None).unwrap();
            button.activate_action("author.profile", None).unwrap();
            assert_eq!(
                *seen.borrow(),
                ["MessageUser(\"U123\")", "ShowProfile(\"U123\")"]
            );
        });
    }

    #[test]
    fn perf_guard_author_menus_build_their_popover_on_first_open() {
        run_gtk_test(|| {
            let on_action: Rc<dyn Fn(TimelineAction)> = Rc::new(|_| {});
            let rows = Box::new(Orientation::Vertical, 0);
            for i in 0..20 {
                let message = SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("message {i}")),
                    ..Default::default()
                };
                rows.append(&build_timeline_message_widget(
                    &message,
                    &test_context(),
                    None,
                    None,
                    None,
                    None,
                    Some(&on_action),
                    true,
                ));
            }
            let window = gtk::Window::new();
            window.set_child(Some(&rows));
            window.present();
            pump(50);

            let all = descendants(rows.upcast_ref());
            let buttons: Vec<gtk::MenuButton> = all
                .iter()
                .filter_map(|widget| widget.clone().downcast::<gtk::MenuButton>().ok())
                .collect();
            assert_eq!(buttons.len(), 40, "avatar and name per header");
            let popovers =
                |widgets: &[Widget]| widgets.iter().filter(|w| w.is::<gtk::Popover>()).count();
            assert_eq!(popovers(&all), 0, "binding rows builds no popover menus");

            let name_button = buttons
                .iter()
                .find(|b| b.first_child().is_some_and(|toggle| toggle.is_focusable()))
                .expect("name button");
            name_button.popup();
            pump_until(2000, || {
                name_button.popover().is_some_and(|p| p.is_visible())
            });
            let popover = name_button.popover().and_downcast::<gtk::PopoverMenu>();
            assert!(
                popover.is_some_and(|p| p.is_visible()),
                "first open shows the menu"
            );
            let model = name_button.menu_model().expect("menu built on open");
            assert_eq!(model.n_items(), 2, "Message… and Profile");
            name_button.popdown();
            assert_eq!(
                popovers(&descendants(rows.upcast_ref())),
                1,
                "only the opened one"
            );
            window.destroy();
        });
    }

    #[test]
    fn test_timeline_message_widget_all_gtk() {
        run_gtk_test(|| {
            let ctx = test_context();

            // 1. Basic message
            let msg1 = SlackMessage {
                ts: "1700000000.000100".to_string(),
                user: Some("U123".to_string()),
                text: Some("Hello *world*!".to_string()),
                reactions: Some(vec![
                    SlackReaction {
                        name: Some("thumbsup".to_string()),
                        count: Some(3),
                        users: None,
                    },
                    SlackReaction {
                        name: Some("smile".to_string()),
                        count: Some(1),
                        users: None,
                    },
                ]),
                reply_count: Some(5),
                ..Default::default()
            };

            let widget1 =
                build_timeline_message_widget(&msg1, &ctx, None, None, None, None, None, true);
            assert_eq!(widget1.orientation(), Orientation::Vertical);

            // 2. Section blocks and fields
            let msg2 = SlackMessage {
                ts: "1700000000.000200".to_string(),
                user: Some("U123".to_string()),
                blocks: Some(serde_json::json!([
                    {
                        "type": "header",
                        "text": { "type": "plain_text", "text": "Header Title" }
                    },
                    {
                        "type": "section",
                        "text": { "type": "mrkdwn", "text": "Main section content" },
                        "fields": [
                            { "type": "mrkdwn", "text": "*Field 1*" },
                            { "type": "mrkdwn", "text": "*Field 2*" }
                        ]
                    }
                ])),
                ..Default::default()
            };

            let widget2 =
                build_timeline_message_widget(&msg2, &ctx, None, None, None, None, None, true);
            assert_eq!(widget2.orientation(), Orientation::Vertical);

            // 3. Divider, actions and context
            let msg3 = SlackMessage {
                ts: "1700000000.000300".to_string(),
                user: Some("U123".to_string()),
                blocks: Some(serde_json::json!([
                    { "type": "divider" },
                    {
                        "type": "actions",
                        "elements": [
                            { "type": "button", "text": { "type": "plain_text", "text": "Approve" } },
                            { "type": "button", "text": { "type": "plain_text", "text": "Reject" } }
                        ]
                    },
                    {
                        "type": "context",
                        "elements": [
                            { "type": "mrkdwn", "text": "Footer context info" }
                        ]
                    }
                ])),
                ..Default::default()
            };

            let widget3 =
                build_timeline_message_widget(&msg3, &ctx, None, None, None, None, None, true);
            assert_eq!(widget3.orientation(), Orientation::Vertical);

            // 4. Attachments with color border
            let msg4 = SlackMessage {
                ts: "1700000000.000400".to_string(),
                user: Some("U123".to_string()),
                attachments: Some(vec![SlackAttachment {
                    color: Some("good".to_string()),
                    pretext: Some("Pretext label".to_string()),
                    title: Some("Attachment Title".to_string()),
                    title_link: Some("https://example.com".to_string()),
                    text: Some("Attachment body text".to_string()),
                    fields: Some(vec![SlackAttachmentField {
                        title: Some("Priority".to_string()),
                        value: Some("High".to_string()),
                        short: Some(true),
                    }]),
                    ..Default::default()
                }]),
                ..Default::default()
            };

            let widget4 =
                build_timeline_message_widget(&msg4, &ctx, None, None, None, None, None, true);
            assert_eq!(widget4.orientation(), Orientation::Vertical);

            // 5. Image file
            let msg_img = SlackMessage {
                ts: "1700000000.000500".to_string(),
                user: Some("U123".to_string()),
                files: Some(vec![SlackFile {
                    id: Some("F1".to_string()),
                    name: Some("photo.png".to_string()),
                    title: Some("Sample Photo".to_string()),
                    mimetype: Some("image/png".to_string()),
                    thumb_360: Some("https://example.com/thumb.png".to_string()),
                    ..Default::default()
                }]),
                ..Default::default()
            };

            let widget_img =
                build_timeline_message_widget(&msg_img, &ctx, None, None, None, None, None, true);
            assert_eq!(widget_img.orientation(), Orientation::Vertical);

            // 6. Video file
            let msg_vid = SlackMessage {
                ts: "1700000000.000600".to_string(),
                user: Some("U123".to_string()),
                files: Some(vec![SlackFile {
                    id: Some("F2".to_string()),
                    name: Some("demo.mp4".to_string()),
                    title: Some("Demo Recording".to_string()),
                    mimetype: Some("video/mp4".to_string()),
                    thumb_video: Some("https://example.com/video_thumb.png".to_string()),
                    ..Default::default()
                }]),
                ..Default::default()
            };

            let widget_vid =
                build_timeline_message_widget(&msg_vid, &ctx, None, None, None, None, None, true);
            assert_eq!(widget_vid.orientation(), Orientation::Vertical);

            // 7. Document file with size
            let msg_doc = SlackMessage {
                ts: "1700000000.000700".to_string(),
                user: Some("U123".to_string()),
                files: Some(vec![SlackFile {
                    id: Some("F3".to_string()),
                    name: Some("report.pdf".to_string()),
                    title: Some("Annual Report".to_string()),
                    mimetype: Some("application/pdf".to_string()),
                    size: Some(2097152),
                    ..Default::default()
                }]),
                ..Default::default()
            };

            let widget_doc =
                build_timeline_message_widget(&msg_doc, &ctx, None, None, None, None, None, true);
            assert_eq!(widget_doc.orientation(), Orientation::Vertical);

            // 8. Rich text blocks
            let msg_rich = SlackMessage {
                ts: "1700000000.000800".to_string(),
                user: Some("U123".to_string()),
                blocks: Some(serde_json::json!([
                    {
                        "type": "rich_text",
                        "elements": [
                            {
                                "type": "rich_text_section",
                                "elements": [
                                    { "type": "text", "text": "Rich text section ", "style": { "bold": true } },
                                    { "type": "link", "url": "https://example.com", "text": "click here" }
                                ]
                            },
                            {
                                "type": "rich_text_list",
                                "style": "bullet",
                                "indent": 1,
                                "elements": [
                                    {
                                        "type": "rich_text_section",
                                        "elements": [ { "type": "text", "text": "Bullet item 1" } ]
                                    },
                                    {
                                        "type": "rich_text_section",
                                        "elements": [ { "type": "text", "text": "Bullet item 2" } ]
                                    }
                                ]
                            },
                            {
                                "type": "rich_text_preformatted",
                                "elements": [
                                    { "type": "text", "text": "let x = 42;" }
                                ]
                            },
                            {
                                "type": "rich_text_quote",
                                "elements": [
                                    { "type": "text", "text": "A quoted phrase" }
                                ]
                            }
                        ]
                    }
                ])),
                ..Default::default()
            };

            let widget_rich =
                build_timeline_message_widget(&msg_rich, &ctx, None, None, None, None, None, true);
            assert_eq!(widget_rich.orientation(), Orientation::Vertical);

            // 9. Subtype system message
            let msg_sys = SlackMessage {
                ts: "1700000000.000900".to_string(),
                user: Some("U123".to_string()),
                subtype: Some("channel_join".to_string()),
                text: Some("joined the channel".to_string()),
                ..Default::default()
            };

            let widget_sys =
                build_timeline_message_widget(&msg_sys, &ctx, None, None, None, None, None, true);
            assert_eq!(widget_sys.orientation(), Orientation::Horizontal);

            // 10. Thread broadcast banner
            let msg_bc = SlackMessage {
                ts: "1700000000.0001000".to_string(),
                user: Some("U123".to_string()),
                text: Some("Broadcast reply".to_string()),
                is_thread_broadcast: Some(true),
                ..Default::default()
            };

            let widget_bc =
                build_timeline_message_widget(&msg_bc, &ctx, None, None, None, None, None, true);
            assert_eq!(widget_bc.orientation(), Orientation::Vertical);

            // A broadcast reply links to its thread with the root's excerpt.
            let opened = Rc::new(RefCell::new(None));
            let open_thread: Rc<dyn Fn(String)> = {
                let opened = opened.clone();
                Rc::new(move |ts| *opened.borrow_mut() = Some(ts))
            };
            let msg_bc_reply = SlackMessage {
                thread_ts: Some("1700000000.0000100".to_string()),
                ..msg_bc.clone()
            };
            let widget_link = build_timeline_message_widget_with_root(
                &msg_bc_reply,
                &ctx,
                None,
                Some(&open_thread),
                None,
                None,
                None,
                true,
                Some("Root post"),
            );
            let link = find_descendant(widget_link.upcast_ref::<Widget>(), &|w| {
                w.downcast_ref::<Button>()
                    .is_some_and(|button| button.label().as_deref() == Some("Root post"))
            })
            .and_downcast::<Button>()
            .expect("thread root link");
            link.emit_clicked();
            assert_eq!(opened.borrow().as_deref(), Some("1700000000.0000100"));

            // 11. Native timeline view & update_image_asset
            let timeline_view = NativeTimelineView::new();
            timeline_view.set_messages(
                &[std::sync::Arc::new(msg1), std::sync::Arc::new(msg2)],
                &ctx,
                None,
            );
            // Two same-day messages: one leading day separator plus both rows.
            assert_eq!(timeline_view.store.n_items(), 3);
            timeline_view.update_image_asset(&ctx, HashSet::new());
            assert_eq!(timeline_view.store.n_items(), 3);

            // Moving the unread separator rebuilds rows in place.
            let separator_ts = |view: &NativeTimelineView| {
                view.context
                    .borrow()
                    .as_ref()
                    .and_then(|context| context.unread_separator_ts.clone())
            };
            let second_ts = timeline_view
                .store
                .item(2)
                .and_downcast::<TimelineMessageObject>()
                .expect("message row")
                .message()
                .ts
                .clone();
            timeline_view.set_unread_separator(Some(second_ts.clone()));
            assert_eq!(separator_ts(&timeline_view), Some(second_ts));
            assert_eq!(timeline_view.store.n_items(), 3);
            timeline_view.set_unread_separator(None);
            assert_eq!(separator_ts(&timeline_view), None);
            assert_eq!(timeline_view.store.n_items(), 3);

            // 12. Custom emoji reactions & resolve_cached_asset_path
            let mut ctx_emoji = ctx.clone();
            std::sync::Arc::make_mut(&mut ctx_emoji.custom_emojis).insert(
                "party_blob".to_string(),
                "https://example.com/blob.gif".to_string(),
            );
            let msg_reaction = SlackMessage {
                ts: "1700000000.001100".to_string(),
                user: Some("U123".to_string()),
                text: Some("Reaction test".to_string()),
                reactions: Some(vec![
                    SlackReaction {
                        name: Some(":robot_face:".to_string()),
                        count: Some(5),
                        ..Default::default()
                    },
                    SlackReaction {
                        name: Some(":party_blob:".to_string()),
                        count: Some(2),
                        ..Default::default()
                    },
                ]),
                ..Default::default()
            };
            let widget_rx = build_timeline_message_widget(
                &msg_reaction,
                &ctx_emoji,
                None,
                None,
                None,
                None,
                None,
                true,
            );
            assert_eq!(widget_rx.orientation(), Orientation::Vertical);

            let path = resolve_cached_asset_path("nonexistent_key", &ctx_emoji);
            assert!(path.is_none());

            // 13. Direct disk cache hash lookup test
            let cache_dir = crate::config::image_asset_cache_dir();
            let ws_dir = cache_dir.join("test_ws_direct");
            let _ = std::fs::create_dir_all(&ws_dir);

            let test_url = "https://example.com/direct_test_img.png";
            let hash = {
                use sha2::{Digest, Sha256};
                let mut hasher = Sha256::new();
                hasher.update("test_ws_direct".as_bytes());
                hasher.update([0]);
                hasher.update(test_url.as_bytes());
                format!("{:x}", hasher.finalize())
            };
            let dummy_file = ws_dir.join(format!("{hash}.png"));
            std::fs::write(&dummy_file, b"test").unwrap();

            let found = resolve_cached_asset_path(test_url, &ctx);
            assert_eq!(found, Some(dummy_file.canonicalize().unwrap()));

            let _ = std::fs::remove_file(dummy_file);
            let _ = std::fs::remove_dir(ws_dir);
        });
    }

    #[test]
    fn focused_message_is_highlighted_and_scrolled_into_view() {
        run_gtk_test(|| {
            let ctx = test_context();
            let messages = (0..120)
                .rev()
                .map(|i| SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("message {i}")),
                    ..Default::default()
                })
                .collect::<Vec<_>>();
            let target = messages[100].ts.clone();
            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            window.present();
            let messages_arc = messages
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, Some(&target));
            pump(400);

            let highlighted = view
                .bound_items
                .borrow()
                .iter()
                .filter_map(glib::WeakRef::upgrade)
                .filter(|item| {
                    item.child()
                        .is_some_and(|child| child.has_css_class(FOCUS_TARGET_CLASS))
                })
                .filter_map(|item| item.item().and_downcast::<TimelineMessageObject>())
                .map(|obj| obj.message().ts.clone())
                .collect::<Vec<_>>();
            assert_eq!(highlighted, vec![target.clone()]);

            let row = view
                .bound_items
                .borrow()
                .iter()
                .filter_map(glib::WeakRef::upgrade)
                .find(|item| {
                    item.item()
                        .and_downcast::<TimelineMessageObject>()
                        .is_some_and(|obj| !obj.is_day_separator() && obj.message().ts == target)
                })
                .and_then(|item| item.child())
                .expect("focused row should be bound");
            let bounds = row
                .compute_bounds(&view.list_view)
                .expect("focused row should be laid out");
            let page = view.scrolled_window.vadjustment().page_size();
            let row_center = f64::from(bounds.y() + bounds.height() / 2.0);
            assert!(
                (row_center - page / 2.0).abs() <= f64::from(bounds.height()),
                "row center {row_center} should sit mid-viewport (page {page})"
            );
            window.destroy();
        });
    }

    #[test]
    fn recheck_read_redispatches_visible_rows_and_pauses_while_inactive() {
        run_gtk_test(|| {
            let ctx = test_context();
            let messages = (0..3)
                .rev()
                .map(|i| SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("message {i}")),
                    ..Default::default()
                })
                .collect::<Vec<_>>();
            let marks: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
            let view = NativeTimelineView::new();
            {
                let marks = marks.clone();
                view.set_on_action(move |action| {
                    if let TimelineAction::AutoMarkRead { ts, .. } = action {
                        marks.borrow_mut().push(ts);
                    }
                });
            }
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            window.present();
            view.set_read_mark_target("C1", None);
            let messages_arc = messages
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, None);
            pump(500);
            let newest = messages[0].ts.clone();
            assert_eq!(*marks.borrow(), vec![newest.clone()]);

            // Same rows, no scroll: only an explicit recheck marks again.
            view.recheck_read();
            pump(400);
            assert_eq!(marks.borrow().len(), 2);

            // An unfocused window never marks, even when rechecked.
            view.set_window_active(false);
            view.recheck_read();
            pump(400);
            assert_eq!(marks.borrow().len(), 2);

            // Regaining focus restarts the dwell for the visible rows.
            view.set_window_active(true);
            pump(400);
            assert_eq!(
                *marks.borrow(),
                vec![newest.clone(), newest.clone(), newest]
            );
            window.destroy();
        });
    }

    #[test]
    fn repeated_rechecks_within_the_dwell_do_not_starve_the_mark() {
        run_gtk_test(|| {
            let ctx = test_context();
            let messages = read_test_messages();
            let view = NativeTimelineView::new();
            let marks = record_auto_marks(&view);
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            window.present();
            view.set_read_mark_target("C1", None);
            let messages_arc = messages
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, None);
            pump_until(5000, || !marks.borrow().is_empty());
            assert_eq!(marks.borrow().len(), 1);

            // Rechecks arriving faster than the dwell (e.g. a busy thread
            // catalog) must not keep restarting the pending dwell.
            for _ in 0..10 {
                view.recheck_read();
                pump(30);
            }
            assert!(
                marks.borrow().len() >= 2,
                "a dwell should complete while rechecks keep arriving"
            );
            window.destroy();
        });
    }

    #[test]
    fn hidden_stack_page_does_not_auto_mark_read() {
        run_gtk_test(|| {
            let ctx = test_context();
            let messages = read_test_messages();
            let view = NativeTimelineView::new();
            let marks = record_auto_marks(&view);
            let stack = gtk::Stack::new();
            stack.set_transition_type(gtk::StackTransitionType::None);
            stack.add_named(view.widget(), Some("timeline"));
            stack.add_named(&gtk::Label::new(Some("media")), Some("media"));
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(&stack));
            window.present();
            view.set_read_mark_target("C1", None);
            let messages_arc = messages
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, None);
            pump_until(5000, || !marks.borrow().is_empty());
            assert_eq!(marks.borrow().len(), 1);

            // A dwell started while visible must not fire once hidden.
            view.recheck_read();
            stack.set_visible_child_name("media");
            pump(400);
            assert_eq!(marks.borrow().len(), 1);

            // Refocus while another page shows: still nothing to mark.
            view.set_window_active(false);
            view.set_window_active(true);
            view.recheck_read();
            pump(400);
            assert_eq!(marks.borrow().len(), 1);
            window.destroy();
        });
    }

    #[test]
    fn in_place_updates_keep_scroll_and_focus_on_clicked_row() {
        run_gtk_test(|| {
            let ctx = test_context();
            // Newest first, as conversations are stored; all on one day.
            let messages = (0..150)
                .rev()
                .map(|i| SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("message {i}")),
                    ..Default::default()
                })
                .collect::<Vec<_>>();
            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            let messages_arc = messages
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, None);
            wait_until_at_bottom(&view);
            pump(300);

            let vadj = view.scrolled_window.vadjustment();
            let bottom = vadj.value();

            // Click-like focus on a visible row near the bottom.
            let focused = view
                .bound_items
                .borrow()
                .iter()
                .filter_map(glib::WeakRef::upgrade)
                .filter(|item| item.position() + 3 >= view.store.n_items())
                .find_map(|item| item.child()?.parent())
                .expect("visible row");
            assert!(focused.grab_focus());
            pump(100);
            let first_item = view.store.item(0);

            view.update_image_asset(&ctx, messages.iter().map(|m| m.ts.clone()).collect());
            pump(300);
            let focused_ts = messages[1].ts.clone();
            view.set_unread_separator(Some(focused_ts));
            pump(300);

            assert!(
                (vadj.value() - bottom).abs() < 1.0,
                "no jump: {} vs {bottom}",
                vadj.value()
            );
            assert!(view
                .list_view
                .state_flags()
                .contains(gtk::StateFlags::FOCUS_WITHIN));
            assert_eq!(view.store.item(0), first_item, "store items are kept");
            window.destroy();
        });
    }

    #[test]
    fn perf_guard_image_arrival_rebinds_only_rows_that_use_it() {
        run_gtk_test(|| {
            let ctx = test_context();
            let messages = (0..40)
                .rev()
                .map(|i| SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("message {i}")),
                    ..Default::default()
                })
                .collect::<Vec<_>>();
            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            window.present();
            let messages_arc = messages
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, None);
            pump(300);
            let before = bound_row_widgets(&view);
            let (first, second) = (before[0].0.clone(), before[1].0.clone());

            // Two arrivals in one idle coalesce into one rebind of both rows.
            view.update_image_asset(&ctx, HashSet::from([first.clone()]));
            view.update_image_asset(&ctx, HashSet::from([second.clone()]));
            pump(50);
            let mut rebound = rebound_rows(&view, &before);
            rebound.sort();
            let mut expected = vec![first, second];
            expected.sort();
            assert_eq!(rebound, expected);

            // An arrival nothing shows rebinds nothing.
            let before = bound_row_widgets(&view);
            view.update_image_asset(&ctx, HashSet::new());
            pump(50);
            assert_eq!(rebound_rows(&view, &before), Vec::<String>::new());
            window.destroy();
        });
    }

    #[test]
    fn perf_guard_re_render_rebinds_only_rows_whose_inputs_changed() {
        run_gtk_test(|| {
            let ctx = test_context();
            let messages = (0..40)
                .rev()
                .map(|i| SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("message {i}")),
                    ..Default::default()
                })
                .collect::<Vec<_>>();
            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            window.present();
            let messages_arc = messages
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, None);
            pump(300);
            let before = bound_row_widgets(&view);
            assert!(!before.is_empty(), "rows are bound");

            view.set_messages(
                &messages
                    .iter()
                    .cloned()
                    .map(std::sync::Arc::new)
                    .collect::<Vec<_>>(),
                &ctx.clone(),
                None,
            );
            pump(50);
            assert_eq!(rebound_rows(&view, &before), Vec::<String>::new());

            // Image, read mark and scroll intent changes have their own paths.
            let mut images = ctx.clone();
            images
                .image_assets
                .insert("https://example.com/a.png".into(), PathBuf::from("/a"));
            images
                .failed_image_urls
                .insert("https://example.com/b.png".into());
            images.last_read = Some(messages[5].ts.clone());
            images.timeline_scroll = crate::message_markup::TimelineScrollBehavior::Bottom;
            view.set_messages(
                &messages
                    .iter()
                    .cloned()
                    .map(std::sync::Arc::new)
                    .collect::<Vec<_>>(),
                &images,
                None,
            );
            pump(50);
            assert_eq!(rebound_rows(&view, &before), Vec::<String>::new());

            // Moving the unread separator rebuilds only the row that gains it.
            let anchor = before[before.len() / 2].0.clone();
            let mut unread = images.clone();
            unread.unread_separator_ts = Some(anchor.clone());
            view.set_messages(
                &messages
                    .iter()
                    .cloned()
                    .map(std::sync::Arc::new)
                    .collect::<Vec<_>>(),
                &unread,
                None,
            );
            pump(50);
            assert_eq!(rebound_rows(&view, &before), vec![anchor]);

            // A directory change reaches every row.
            let before = bound_row_widgets(&view);
            let mut renamed = unread.clone();
            renamed.user_names = Arc::new(HashMap::from([("U123".to_string(), "Bob".to_string())]));
            view.set_messages(
                &messages
                    .iter()
                    .cloned()
                    .map(std::sync::Arc::new)
                    .collect::<Vec<_>>(),
                &renamed,
                None,
            );
            pump(50);
            assert_eq!(rebound_rows(&view, &before).len(), before.len());
            window.destroy();
        });
    }

    #[test]
    fn fresh_copy_of_cached_message_keeps_its_row() {
        run_gtk_test(|| {
            let ctx = test_context();
            let fresh =
                crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
                    "ts": "1700000000.000100",
                    "user": "U123",
                    "text": "quoted",
                    "blocks": [{"type": "rich_text", "elements": [{
                        "type": "rich_text_quote",
                        "elements": [{"type": "text", "text": "quoted"}]
                    }]}]
                }))
                .into_message()
                .expect("message should normalize");
            let cached = cached_roundtrip(fresh.clone());
            assert!(cached.blocks.is_none() && fresh.blocks.is_some());

            let cached_arc = std::sync::Arc::new(cached);
            let fresh_arc = std::sync::Arc::new(fresh);

            let view = NativeTimelineView::new();
            view.set_messages(std::slice::from_ref(&cached_arc), &ctx, None);
            let row = view.store.item(1);
            view.set_messages(std::slice::from_ref(&fresh_arc), &ctx, None);

            assert_eq!(view.store.item(1), row, "row is kept");
            let row = row
                .and_downcast::<TimelineMessageObject>()
                .expect("message row");
            assert!(row.message().blocks.is_some(), "row holds the fresh copy");
        });
    }

    #[test]
    fn user_changes_rebuild_only_rows_that_show_them() {
        run_gtk_test(|| {
            let ctx = test_context();
            let messages = [("U123", "1700000000.000200"), ("U456", "1700000000.000100")]
                .map(|(user, ts)| SlackMessage {
                    ts: ts.to_string(),
                    user: Some(user.to_string()),
                    text: Some(format!("message {ts}")),
                    ..Default::default()
                })
                .to_vec();
            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            window.present();
            let messages_arc = messages
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, None);
            pump(300);
            let before = bound_row_widgets(&view);
            assert_eq!(before.len(), 2);

            // A user no row shows: nothing to rebuild.
            let mut unrelated = ctx.clone();
            Arc::make_mut(&mut unrelated.user_names).insert("U999".to_string(), "Zed".to_string());
            view.set_messages(
                &messages
                    .iter()
                    .cloned()
                    .map(std::sync::Arc::new)
                    .collect::<Vec<_>>(),
                &unrelated,
                None,
            );
            pump(50);
            assert_eq!(rebound_rows(&view, &before), Vec::<String>::new());

            let mut renamed = unrelated.clone();
            Arc::make_mut(&mut renamed.user_names).insert("U456".to_string(), "Bea".to_string());
            view.set_messages(
                &messages
                    .iter()
                    .cloned()
                    .map(std::sync::Arc::new)
                    .collect::<Vec<_>>(),
                &renamed,
                None,
            );
            pump(50);
            assert_eq!(
                rebound_rows(&view, &before),
                vec!["1700000000.000100".to_string()]
            );
            window.destroy();
        });
    }

    #[test]
    fn perf_guard_binding_timeline_rows_decodes_no_static_images_on_the_gtk_thread() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let assets = AssetCacheTestDir::new("decode-guard");
            let emoji_dir = TempTestDir::new("decode-guard-emoji");
            let emoji_path = emoji_dir.path().join("guard.png");
            save_test_image(&emoji_path, "png", 64, 64);
            let emoji_url = "https://example.com/decode-guard-emoji.png".to_string();
            crate::emoji_picker_window::invalidate_or_set_custom_emoji_cached_file(
                &emoji_url,
                emoji_path.clone(),
            );
            let mut ctx = test_context();
            ctx.custom_emojis = Arc::new(HashMap::from([("guard".to_string(), emoji_url)]));
            let messages = (0..60)
                .rev()
                .map(|i| {
                    let mut message = SlackMessage {
                        ts: format!("1700000{i:03}.000100"),
                        user: Some("U123".to_string()),
                        text: Some(format!("message {i} :guard: here")),
                        ..Default::default()
                    };
                    if i % 2 == 0 {
                        let url = format!("https://files.slack.com/files-pri/T1-F{i}/photo.png");
                        let path = assets.0.join(format!("photo-{i}.png"));
                        save_test_image(&path, "png", 40 + i, 30);
                        ctx.image_assets.insert(url.clone(), path);
                        message.files = Some(vec![SlackFile {
                            id: Some(format!("F{i}")),
                            mimetype: Some("image/png".to_string()),
                            url_private: Some(url),
                            ..Default::default()
                        }]);
                    }
                    message
                })
                .collect::<Vec<_>>();
            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            window.present();

            let before = crate::debug::IMAGE_DECODES.get();
            let messages_arc = messages
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, None);
            pump(300);
            assert_eq!(
                crate::debug::IMAGE_DECODES.get() - before,
                0,
                "binding rows must leave static decodes to the workers"
            );
            let running = decodes.0.running();
            assert!(
                (1..=decode::MAX_IN_FLIGHT).contains(&running.len()),
                "mapped pictures request decodes, a few at a time: {running:?}"
            );

            // Completion paints in place: no row is rebound.
            let rows = bound_row_widgets(&view);
            let finished = decodes.finish_all();
            pump(50);
            assert_eq!(rebound_rows(&view, &rows), Vec::<String>::new());
            let emoji_decodes = finished.iter().filter(|key| key.path == emoji_path).count();
            assert_eq!(emoji_decodes, 1, "one decode serves every inline emoji");
            let pictures: Vec<_> = rows
                .iter()
                .flat_map(|(_, row)| deferred_pictures(row))
                .filter(|(picture, _)| picture.is_mapped())
                .collect();
            assert!(!pictures.is_empty(), "rows show deferred pictures");
            for (_, deferred) in &pictures {
                assert!(
                    deferred.content().is_some(),
                    "no visible image stays pending"
                );
            }
            window.destroy();
        });
    }

    #[test]
    fn perf_guard_inline_static_preview_limits_decoded_pixels_and_keeps_zoom_original() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let temp_dir = TempTestDir::new("inline-preview-size");
            let path = temp_dir.path().join("photo.png");
            {
                let pixbuf =
                    gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 2400, 1200)
                        .expect("test pixbuf");
                pixbuf.fill(0x825c48ff);
                pixbuf.savev(&path, "png", &[]).expect("save test PNG");
            }
            decode::with_texture(&path, |texture| {
                assert_eq!((texture.width(), texture.height()), (2400, 1200));
            });
            assert_eq!(decodes.finish_all().len(), 1);
            assert!(decode::TextureSpec::Preview.cached(&path).is_none());

            let picture =
                load_animated_or_static_picture(&path, 480, 360, gtk::ContentFit::Contain)
                    .downcast::<Picture>()
                    .expect("inline picture");
            let deferred = picture
                .paintable()
                .and_downcast::<decode::DeferredPaintable>()
                .expect("oversized original must not be used by the preview");
            assert_eq!(
                (deferred.intrinsic_width(), deferred.intrinsic_height()),
                (1200, 600)
            );
            let window = gtk::Window::new();
            window.set_child(Some(&picture));
            let before = crate::debug::IMAGE_DECODES.get();
            window.present();
            pump_until(500, || !decodes.0.running().is_empty());
            assert_eq!(crate::debug::IMAGE_DECODES.get(), before);
            assert_eq!(
                decodes.finish_all(),
                vec![decode::TextureKey {
                    path: path.clone(),
                    spec: decode::TextureSpec::Preview,
                }]
            );
            let preview = deferred
                .content()
                .and_downcast::<gtk::gdk::Texture>()
                .expect("preview rendered");
            assert_eq!((preview.width(), preview.height()), (1200, 600));
            let original = decode::TextureSpec::Full.cached(&path).expect("zoom cache");
            assert_eq!((original.width(), original.height()), (2400, 1200));

            window.destroy();
            clear_timeline_view_caches();
            assert!(decode::TextureSpec::Preview.cached(&path).is_none());
            assert!(decode::TextureSpec::Full.cached(&path).is_none());
        });
    }

    #[test]
    fn deferred_picture_decodes_only_while_mapped() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let temp_dir = TempTestDir::new("deferred-mapped");
            let path = temp_dir.path().join("photo.png");
            save_test_image(&path, "png", 120, 80);

            let picture = decode::deferred_texture_picture(&path);
            let deferred = picture
                .paintable()
                .and_downcast::<decode::DeferredPaintable>()
                .expect("deferred paintable");
            // Sized from the header before any decode, so nothing relayouts.
            assert_eq!(
                (deferred.intrinsic_width(), deferred.intrinsic_height()),
                (120, 80)
            );
            assert!(
                decodes.0.running().is_empty(),
                "unmapped: nothing requested"
            );

            let window = gtk::Window::new();
            window.set_child(Some(&picture));
            window.present();
            pump_until(500, || !decodes.0.running().is_empty());
            assert_eq!(decodes.0.running().len(), 1);

            // Unmapped before the decode lands: cached, not applied.
            window.set_visible(false);
            decodes.finish_all();
            assert!(deferred.content().is_none());

            // Mapped again: served from the cache at once, no second decode.
            window.present();
            pump_until(500, || deferred.content().is_some());
            assert!(deferred.content().is_some());
            assert!(decodes.0.running().is_empty());
            assert_eq!(
                (deferred.intrinsic_width(), deferred.intrinsic_height()),
                (120, 80)
            );
            window.destroy();

            clear_timeline_view_caches();
            decode::with_texture(&path, |_| {});
            assert_eq!(decodes.finish_all().len(), 1);
            let picture = decode::deferred_texture_picture(&path);
            let texture = picture
                .paintable()
                .and_downcast::<gtk::gdk::Texture>()
                .expect("native-size texture reused from the full cache");
            assert_eq!((texture.width(), texture.height()), (120, 80));
            assert!(decodes.0.running().is_empty());
        });
    }

    #[test]
    fn thread_footer_needs_an_open_thread_handler() {
        run_gtk_test(|| {
            let ctx = test_context();
            let msg = SlackMessage {
                ts: "1700000000.000950".to_string(),
                user: Some("U123".to_string()),
                text: Some("root".to_string()),
                reply_count: Some(1),
                ..Default::default()
            };
            let has_footer = |widget: Box| {
                find_descendant(&widget.upcast(), &|w| w.has_css_class("thread-reply-pill"))
                    .is_some()
            };
            let open_thread: Rc<dyn Fn(String)> = Rc::new(|_| {});
            assert!(has_footer(build_timeline_message_widget(
                &msg,
                &ctx,
                None,
                Some(&open_thread),
                None,
                None,
                None,
                true,
            )));
            assert!(!has_footer(build_timeline_message_widget(
                &msg, &ctx, None, None, None, None, None, true,
            )));
        });
    }

    #[test]
    fn thread_reply_pill_renders_deduped_mini_avatars_for_reply_users() {
        run_gtk_test(|| {
            let mut ctx = test_context();
            let names = Arc::make_mut(&mut ctx.user_names);
            names.insert("U_A".to_string(), "Alice".to_string());
            names.insert("U_B".to_string(), "Bob".to_string());
            let msg = SlackMessage {
                ts: "1700000000.000951".to_string(),
                user: Some("U123".to_string()),
                text: Some("root".to_string()),
                reply_count: Some(3),
                reply_users: Some(vec![
                    "U_A".to_string(),
                    "U_B".to_string(),
                    "U_A".to_string(),
                ]),
                ..Default::default()
            };
            let open_thread: Rc<dyn Fn(String)> = Rc::new(|_| {});
            let widget = build_timeline_message_widget(
                &msg,
                &ctx,
                None,
                Some(&open_thread),
                None,
                None,
                None,
                true,
            );
            let pill = find_descendant(&widget.upcast(), &|w| w.has_css_class("thread-reply-pill"))
                .expect("thread pill");
            let mut avatars = Vec::new();
            let mut stack = vec![pill];
            while let Some(node) = stack.pop() {
                if node.has_css_class("thread-reply-avatar") {
                    avatars.push(node.clone());
                }
                let mut child = node.first_child();
                while let Some(c) = child {
                    stack.push(c.clone());
                    child = c.next_sibling();
                }
            }
            assert_eq!(avatars.len(), 2);
            for avatar_widget in avatars {
                let avatar = avatar_widget
                    .downcast::<adw::Avatar>()
                    .expect("thread-reply-avatar is adw::Avatar");
                assert_eq!(avatar.size(), THREAD_REPLY_AVATAR_SIZE);
            }
        });
    }

    #[test]
    fn message_text_links_dispatch_open_link() {
        run_gtk_test(|| {
            let ctx = test_context();
            let permalink = "https://acme.slack.com/archives/C1/p1700000002000200?thread_ts=1700000001.000100&cid=C1";
            let msg = SlackMessage {
                ts: "1700000000.000970".to_string(),
                user: Some("U123".to_string()),
                text: Some(format!(
                    "look\n<{}|{}>",
                    permalink.replace('&', "&amp;"),
                    "here"
                )),
                ..Default::default()
            };
            let received: Rc<RefCell<Vec<TimelineAction>>> = Rc::new(RefCell::new(Vec::new()));
            let sink = received.clone();
            let on_action: ActionHandler = Rc::new(move |action| sink.borrow_mut().push(action));
            let widget = build_timeline_message_widget(
                &msg,
                &ctx,
                None,
                None,
                None,
                None,
                Some(&on_action),
                true,
            );
            let label = find_descendant(&widget.upcast(), &|w| {
                w.downcast_ref::<Label>()
                    .is_some_and(|label| label.label().contains("<a href="))
            })
            .and_downcast::<Label>()
            .expect("message text label with a link");
            let handled: bool = label.emit_by_name("activate-link", &[&permalink]);
            assert!(handled);
            let actions = received.borrow();
            assert!(
                matches!(actions.as_slice(), [TimelineAction::OpenLink(uri)] if uri == permalink),
                "{actions:?}"
            );
        });
    }

    #[test]
    fn rich_message_links_and_quote_footer_dispatch_open_link() {
        run_gtk_test(|| {
            let ctx = test_context();
            let permalink = "https://acme.slack.com/archives/C1/p1700000002000200?thread_ts=1700000001.000100&cid=C1";
            let mut msg: SlackMessage = serde_json::from_value(serde_json::json!({
                "type": "message",
                "ts": "1700000000.000980",
                "user": "U123",
                "text": "see",
                "blocks": [{
                    "type": "rich_text",
                    "elements": [{
                        "type": "rich_text_section",
                        "elements": [
                            {"type": "text", "text": "see "},
                            {
                                "type": "message_mention",
                                "channel_id": "C1",
                                "message_ts": "1700000002.000200",
                                "thread_ts": "1700000001.000100",
                                "url": permalink
                            }
                        ]
                    }]
                }],
                "attachments": [{
                    "is_msg_unfurl": true,
                    "is_reply_unfurl": true,
                    "ts": "1700000002.000200",
                    "author_name": "Alice",
                    "channel_id": "C1",
                    "from_url": permalink,
                    "text": "quoted reply",
                    "footer": "Thread in Slack conversation"
                }]
            }))
            .expect("message deserializes");
            msg.refresh_canonical_content();

            let received: Rc<RefCell<Vec<TimelineAction>>> = Rc::new(RefCell::new(Vec::new()));
            let sink = received.clone();
            let on_action: ActionHandler = Rc::new(move |action| sink.borrow_mut().push(action));
            let widget = build_timeline_message_widget(
                &msg,
                &ctx,
                None,
                None,
                None,
                None,
                Some(&on_action),
                true,
            );

            let mut labels = Vec::new();
            collect_link_labels(&widget.upcast(), &mut labels);
            let hrefs = labels
                .iter()
                .map(|label| {
                    let markup = label.label();
                    let start = markup.find("href=\"").expect("link label has an href") + 6;
                    let end = start + markup[start..].find('"').expect("href is closed");
                    let href = markup[start..end].replace("&amp;", "&");
                    let handled: bool = label.emit_by_name("activate-link", &[&href]);
                    assert!(handled, "{href} should be handled in Conduit");
                    href
                })
                .collect::<Vec<_>>();
            assert!(hrefs
                .iter()
                .any(|href| href.starts_with("conduit://message?")));
            assert!(hrefs.iter().any(|href| href == permalink));
            let opened = received
                .borrow()
                .iter()
                .filter_map(|action| match action {
                    TimelineAction::OpenLink(uri) => Some(uri.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(opened, hrefs);
        });
    }

    #[test]
    fn file_card_download_dispatches_download_action() {
        run_gtk_test(|| {
            let ctx = test_context();
            let msg = SlackMessage {
                ts: "1700000000.000960".to_string(),
                user: Some("U123".to_string()),
                files: Some(vec![SlackFile {
                    name: Some("report.pdf".to_string()),
                    mimetype: Some("application/pdf".to_string()),
                    url_private_download: Some(
                        "https://files.slack.com/files-pri/T1-F1/download/report.pdf".to_string(),
                    ),
                    ..Default::default()
                }]),
                ..Default::default()
            };
            let received: Rc<RefCell<Option<TimelineAction>>> = Rc::new(RefCell::new(None));
            let sink = received.clone();
            let on_action: ActionHandler = Rc::new(move |action| {
                *sink.borrow_mut() = Some(action);
            });
            let widget = build_timeline_message_widget(
                &msg,
                &ctx,
                None,
                None,
                None,
                None,
                Some(&on_action),
                true,
            );
            let button = find_descendant(&widget.upcast(), &|w| {
                w.tooltip_text().as_deref() == Some("Download file")
            })
            .and_downcast::<Button>()
            .expect("download button");
            assert!(button.is_sensitive());
            button.emit_clicked();
            let action = received.borrow_mut().take();
            match action {
                Some(TimelineAction::DownloadFile { url, name }) => {
                    assert_eq!(
                        url,
                        "https://files.slack.com/files-pri/T1-F1/download/report.pdf"
                    );
                    assert_eq!(name, "report.pdf");
                }
                other => panic!("expected DownloadFile, got {other:?}"),
            }
        });
    }

    #[test]
    fn test_reaction_row_is_adw_wrap_box() {
        run_gtk_test(|| {
            let ctx = test_context();
            let msg = SlackMessage {
                ts: "1700000000.000900".to_string(),
                user: Some("U123".to_string()),
                text: Some("hi".to_string()),
                reactions: Some(vec![
                    SlackReaction {
                        name: Some("thumbsup".to_string()),
                        count: Some(2),
                        users: None,
                    },
                    SlackReaction {
                        name: Some("smile".to_string()),
                        count: Some(1),
                        users: None,
                    },
                ]),
                ..Default::default()
            };
            let widget =
                build_timeline_message_widget(&msg, &ctx, None, None, None, None, None, true);
            let row = find_descendant(&widget.clone().upcast(), &|w| {
                w.has_css_class("reaction-row")
            })
            .expect("reaction row");
            let wrap = row.downcast::<adw::WrapBox>().expect("adw::WrapBox");
            assert_eq!(wrap.child_spacing(), 4);
            let mut pills = 0;
            let mut child = wrap.first_child();
            while let Some(c) = child {
                assert!(c.is::<Button>());
                assert!(c.has_css_class("reaction-pill"));
                pills += 1;
                child = c.next_sibling();
            }
            assert_eq!(pills, 3);
        });
    }

    #[test]
    fn test_create_message_text_widget_with_custom_emoji() {
        run_gtk_test(|| {
            let context = test_context();
            let pango = "Hi <b><conduit-custom-emoji name=\"heart-sparkle\" url=\"https://example.com/heart.gif\"/></b> there";
            let widget = create_message_text_widget(pango, &context, None);
            let view = widget.downcast::<TextView>().ok();
            assert!(view.is_some(), "expected TextView for custom emoji markup");
        });
    }

    #[test]
    fn test_create_message_text_widget_with_user_mention() {
        run_gtk_test(|| {
            let context = test_context();
            let pango = "<a href=\"conduit-user://U123\"><span background=\"#D6ECFF\" foreground=\"#1264A3\"> @Alice </span></a>";
            let widget = create_message_text_widget(pango, &context, None);
            let label = widget.downcast::<Label>().ok();
            assert!(
                label.is_some(),
                "expected Label for standard mention markup"
            );
        });
    }

    #[test]
    fn clear_timeline_view_caches_resets_thread_local_caches() {
        run_gtk_test(|| {
            set_media_collapsed("1700000000.000100", "file:0", true);
            assert!(is_media_collapsed("1700000000.000100", "file:0"));

            let pixbuf =
                gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 8, 8).unwrap();
            let texture = gtk::gdk::Texture::for_pixbuf(&pixbuf);
            let path = PathBuf::from("/tmp/conduit-cache-test.png");
            TEXTURE_CACHE.with(|cache| cache.borrow_mut().insert(path.clone(), texture.clone()));
            REACTION_TEXTURE_CACHE.with(|cache| cache.borrow_mut().insert(path.clone(), texture));

            clear_timeline_view_caches();

            assert!(!is_media_collapsed("1700000000.000100", "file:0"));
            assert!(TEXTURE_CACHE.with(|cache| cache.borrow_mut().get(&path).is_none()));
            assert!(REACTION_TEXTURE_CACHE.with(|cache| cache.borrow_mut().get(&path).is_none()));
        });
    }

    #[test]
    fn test_build_store_items_grouped_headers() {
        run_gtk_test(|| {
            let msg1 = SlackMessage {
                ts: "1700000000.000100".to_string(),
                user: Some("U123".to_string()),
                text: Some("msg 1".to_string()),
                ..Default::default()
            };
            let msg2 = SlackMessage {
                ts: "1700000010.000100".to_string(),
                user: Some("U123".to_string()),
                text: Some("msg 2".to_string()),
                ..Default::default()
            };
            let msg3 = SlackMessage {
                ts: "1700000020.000100".to_string(),
                user: Some("U123".to_string()),
                text: Some("msg 3".to_string()),
                ..Default::default()
            };

            // Messages passed to timeline are newest-first (Slack API order).
            let msgs = vec![Arc::new(msg3), Arc::new(msg2), Arc::new(msg1)];
            // Without unread separator: msg1 has header, msg2 and msg3 hide header
            let (items, _) = build_store_items(&msgs, None, None);
            let msg_objs: Vec<TimelineMessageObject> = items
                .into_iter()
                .filter_map(|item| item.downcast::<TimelineMessageObject>().ok())
                .filter(|obj| !obj.is_day_separator())
                .collect();
            assert_eq!(msg_objs.len(), 3);
            assert_eq!(msg_objs[0].message().ts, "1700000000.000100");
            assert!(!msg_objs[0].hide_header());
            assert_eq!(msg_objs[1].message().ts, "1700000010.000100");
            assert!(msg_objs[1].hide_header());
            assert_eq!(msg_objs[2].message().ts, "1700000020.000100");
            assert!(msg_objs[2].hide_header());

            // With unread separator on msg2: msg2 must NOT hide header
            let (items, _) = build_store_items(&msgs, None, Some("1700000010.000100"));
            let msg_objs: Vec<TimelineMessageObject> = items
                .into_iter()
                .filter_map(|item| item.downcast::<TimelineMessageObject>().ok())
                .filter(|obj| !obj.is_day_separator())
                .collect();
            assert_eq!(msg_objs.len(), 3);
            assert!(!msg_objs[0].hide_header());
            assert!(!msg_objs[1].hide_header());
            assert!(msg_objs[2].hide_header());
        });
    }

    #[test]
    fn test_build_timeline_message_widget_grouped_hides_header() {
        run_gtk_test(|| {
            let ctx = test_context();
            let msg = SlackMessage {
                ts: "1700000000.000100".to_string(),
                user: Some("U123".to_string()),
                text: Some("grouped message body".to_string()),
                ..Default::default()
            };

            // show_header = true
            let normal_widget =
                build_timeline_message_widget(&msg, &ctx, None, None, None, None, None, true);
            assert!(!normal_widget.has_css_class("timeline-grouped-message"));
            assert!(descendants(&normal_widget.clone().upcast())
                .iter()
                .any(|w| w.has_css_class("timeline-avatar")));

            // show_header = false
            let grouped_widget =
                build_timeline_message_widget(&msg, &ctx, None, None, None, None, None, false);
            assert!(grouped_widget.has_css_class("timeline-grouped-message"));
            assert!(!descendants(&grouped_widget.clone().upcast())
                .iter()
                .any(|w| w.has_css_class("timeline-avatar")));
        });
    }

    #[test]
    fn header_shows_active_author_status_emoji_between_name_and_time() {
        run_gtk_test(|| {
            let status = |expiration| crate::models::SlackUserStatus {
                text: "Out to lunch".to_string(),
                emoji: ":house:".to_string(),
                expiration,
            };
            let msg = SlackMessage {
                ts: "1700000000.000100".to_string(),
                user: Some("U123".to_string()),
                text: Some("body".to_string()),
                ..Default::default()
            };
            let status_widgets = |ctx: &MessageRenderContext, show_header: bool| {
                let row = build_timeline_message_widget(
                    &msg,
                    ctx,
                    None,
                    None,
                    None,
                    None,
                    None,
                    show_header,
                );
                let shown = descendants(row.upcast_ref())
                    .into_iter()
                    .filter(|w| w.has_css_class("timeline-author-status"))
                    .collect::<Vec<_>>();
                (row, shown)
            };

            let mut ctx = test_context();
            ctx.user_statuses = Arc::new(HashMap::from([("U123".to_string(), status(0))]));
            let (_row, shown) = status_widgets(&ctx, true);
            assert_eq!(shown.len(), 1);
            let status_widget = &shown[0];
            assert_eq!(
                status_widget.tooltip_text().as_deref(),
                Some("Out to lunch")
            );
            // Name, then status, then posting time.
            let header = status_widget.parent().unwrap();
            let previous = status_widget.prev_sibling().unwrap();
            assert!(previous
                .downcast_ref::<Label>()
                .is_some_and(|label| label.text() == "Alice"));
            assert!(status_widget
                .next_sibling()
                .is_some_and(|w| w.has_css_class("caption")));
            assert_eq!(
                header.last_child().as_ref(),
                status_widget.next_sibling().as_ref()
            );

            assert!(
                status_widgets(&ctx, false).1.is_empty(),
                "grouped rows have no header"
            );

            ctx.user_statuses = Arc::new(HashMap::from([("U123".to_string(), status(1))]));
            assert!(status_widgets(&ctx, true).1.is_empty(), "expired status");

            let mut text_only = status(0);
            text_only.emoji.clear();
            ctx.user_statuses = Arc::new(HashMap::from([("U123".to_string(), text_only)]));
            assert!(
                status_widgets(&ctx, true).1.is_empty(),
                "status without emoji"
            );
        });
    }

    #[test]
    fn test_resolve_reaction_emoji_widget_unicode() {
        run_gtk_test(|| {
            let context = test_context();
            let catalog = crate::emoji::EmojiCatalog::new(&context.custom_emojis);
            let widget = resolve_reaction_emoji_widget(
                "thumbsup",
                "+1",
                &context,
                &catalog,
                REACTION_EMOJI_SIZE,
            );
            let label = widget.downcast::<Label>().ok();
            assert!(label.is_some(), "expected Label for unicode reaction");
        });
    }

    #[test]
    fn test_resolve_reaction_emoji_widget_uncached_custom() {
        run_gtk_test(|| {
            let mut context = test_context();
            let mut emojis = HashMap::new();
            emojis.insert(
                "custom_cat".to_string(),
                "https://example.com/cat.png".to_string(),
            );
            context.custom_emojis = Arc::new(emojis);
            let catalog = crate::emoji::EmojiCatalog::new(&context.custom_emojis);
            let widget = resolve_reaction_emoji_widget(
                "custom_cat",
                ":custom_cat:",
                &context,
                &catalog,
                REACTION_EMOJI_SIZE,
            );
            let bin = widget.downcast::<adw::Bin>().ok();
            assert!(
                bin.is_some(),
                "expected adw::Bin placeholder container for uncached custom emoji"
            );
        });
    }

    #[test]
    fn test_reaction_images_sized_to_32px_and_quick_bar_to_20px() {
        run_gtk_test(|| {
            assert_eq!(REACTION_EMOJI_SIZE, 32);

            // 1. Pixbuf scaling scales to 32px max
            let large_pixbuf =
                gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 128, 64).unwrap();
            let scaled = scale_reaction_pixbuf(&large_pixbuf, REACTION_EMOJI_SIZE);
            assert_eq!(scaled.width(), 32);
            assert_eq!(scaled.height(), 16);

            // 2. Custom emoji picture sizing and paintable bounds
            let temp_dir = TempTestDir::new("reaction-test");
            let img_path = temp_dir.path().join("custom.png");
            gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 96, 96)
                .expect("pixbuf")
                .savev(&img_path, "png", &[])
                .expect("save");

            let widget = load_custom_emoji_picture(&img_path, REACTION_EMOJI_SIZE);
            let pic = widget.downcast::<Picture>().expect("expected Picture");
            assert_eq!(pic.width_request(), 32);
            assert_eq!(pic.height_request(), 32);
            assert!(pic.can_shrink());
            let paintable = pic.paintable().expect("expected paintable");
            assert_eq!(paintable.intrinsic_width(), 32);
            assert_eq!(paintable.intrinsic_height(), 32);

            // 3. Add-reaction pill icon: themed symbolic icon, emoji-height box
            let add_widget = load_add_reaction_widget(ADD_REACTION_ICON_SIZE, REACTION_EMOJI_SIZE);
            let add_icon = add_widget.downcast::<Image>().expect("expected Image");
            assert_eq!(add_icon.icon_name().as_deref(), Some(ADD_REACTION_ICON));
            assert_eq!(add_icon.pixel_size(), ADD_REACTION_ICON_SIZE);
            assert_eq!(add_icon.height_request(), 32);

            // 4. Quick bar button sizing
            let quick_bar = Box::new(Orientation::Horizontal, 2);
            let on_action: ActionSlot = Rc::new(RefCell::new(None));
            let hover_gen = Rc::new(Cell::new(0));
            let hovered = Rc::new(RefCell::new(None));
            let popover = Rc::new(RefCell::new(None));
            let motion = gtk::EventControllerMotion::new();
            let state = crate::timeline::quick_actions::QuickBarState {
                on_action: &on_action,
                hover_generation: &hover_gen,
                hovered: &hovered,
                current_popover: &popover,
                bar_motion: &motion,
                can_mark_unread: true,
                own: Default::default(),
            };

            let mut context = test_context();
            let img_url = "https://example.com/custom.png".to_string();
            crate::emoji_picker_window::invalidate_or_set_custom_emoji_cached_file(
                &img_url,
                img_path.clone(),
            );
            let mut emojis = HashMap::new();
            emojis.insert("test_custom".to_string(), img_url.clone());
            context.custom_emojis = Arc::new(emojis);

            let reactions = vec![crate::emoji::EmojiEntry {
                name: "test_custom".to_string(),
                label: "test_custom".to_string(),
                category: "Workspace",
                value: crate::emoji::EmojiValue::CustomImage(img_url),
            }];

            crate::timeline::quick_actions::rebuild_quick_bar(
                &quick_bar,
                "1700000000.000100",
                &reactions,
                &context,
                &state,
            );

            let btn = quick_bar
                .first_child()
                .and_then(|w| w.downcast::<Button>().ok())
                .expect("expected reaction button");
            let btn_child = btn.child().expect("button child");
            let btn_pic = btn_child.downcast::<Picture>().expect("picture child");
            assert_eq!(btn_pic.width_request(), QUICK_BAR_EMOJI_SIZE);
            assert_eq!(btn_pic.height_request(), QUICK_BAR_EMOJI_SIZE);
            assert!(btn_pic.can_shrink());

            // Quick bar add-reaction is sized like the bar's other action icons.
            let add_btn = quick_bar
                .observe_children()
                .into_iter()
                .filter_map(|w| w.ok()?.downcast::<Button>().ok())
                .find(|b| b.tooltip_text().as_deref() == Some("Add reaction..."))
                .expect("add reaction button");
            let add_child = add_btn.child().expect("button child");
            let add_child = add_child.downcast::<Image>().expect("expected Image");
            assert_eq!(add_child.icon_name().as_deref(), Some(ADD_REACTION_ICON));
            assert_eq!(add_child.pixel_size(), QUICK_BAR_ADD_REACTION_ICON_SIZE);
        });
    }

    #[test]
    fn perf_guard_rebinding_a_row_parses_its_text_once() {
        run_gtk_test(|| {
            let mut message = SlackMessage {
                ts: "1700000000.000200".to_string(),
                text: Some("rebind *me* <https://example.com|please>".to_string()),
                ..Default::default()
            };
            message.refresh_canonical_content();
            let context = test_context();
            let builds = || crate::timeline::text::TEXT_BLOCK_BUILDS.with(Cell::get);
            let before = builds();
            for _ in 0..3 {
                build_timeline_message_widget(
                    &message, &context, None, None, None, None, None, true,
                );
            }
            assert_eq!(builds() - before, 1, "only the first bind parses the text");
        });
    }

    #[test]
    fn perf_guard_hovering_rows_retargets_the_quick_bar_without_rebuilding_it() {
        run_gtk_test(|| {
            use crate::timeline::quick_actions::{
                show_quick_bar_for, QuickBarCache, QuickBarState, QUICK_BAR_BUILDS,
            };
            let quick_bar = Box::new(Orientation::Horizontal, 2);
            let opened: Rc<RefCell<Vec<String>>> = Rc::default();
            let on_action: ActionSlot = Rc::new(RefCell::new(None));
            {
                let opened = opened.clone();
                *on_action.borrow_mut() = Some(Rc::new(move |action| {
                    if let TimelineAction::OpenThread(ts) = action {
                        opened.borrow_mut().push(ts);
                    }
                }));
            }
            let popover = Rc::new(RefCell::new(None));
            let state = QuickBarState {
                on_action: &on_action,
                hover_generation: &Rc::new(Cell::new(0)),
                hovered: &Rc::new(RefCell::new(None)),
                current_popover: &popover,
                bar_motion: &gtk::EventControllerMotion::new(),
                can_mark_unread: true,
                own: Default::default(),
            };
            let mut context = test_context();
            context.recent_reactions = vec!["tada".to_string()];
            let cache = QuickBarCache::default();
            let builds = || QUICK_BAR_BUILDS.with(Cell::get);
            let before = builds();
            for ts in ["1.000001", "1.000002", "1.000003"] {
                show_quick_bar_for(&quick_bar, &cache, ts, &context, &state);
            }
            assert_eq!(builds() - before, 1, "hovering rows only retargets the bar");

            let reply = quick_bar
                .observe_children()
                .into_iter()
                .filter_map(|w| w.ok()?.downcast::<Button>().ok())
                .find(|b| b.tooltip_text().as_deref() == Some("Reply in thread"))
                .expect("reply button");
            reply.emit_clicked();
            assert_eq!(
                *opened.borrow(),
                ["1.000003"],
                "buttons act on the hovered row"
            );

            context.recent_reactions = vec!["eyes".to_string()];
            show_quick_bar_for(&quick_bar, &cache, "1.000001", &context, &state);
            assert_eq!(builds() - before, 2, "new recent reactions rebuild the bar");
            let with_unread = QuickBarState {
                can_mark_unread: false,
                ..state
            };
            show_quick_bar_for(&quick_bar, &cache, "1.000001", &context, &with_unread);
            assert_eq!(
                builds() - before,
                3,
                "the overflow menu's offer rebuilds it"
            );
        });
    }

    #[test]
    fn quick_bar_offers_mark_unread_in_overflow_menu_on_conversation_surfaces_only() {
        run_gtk_test(|| {
            let overflow_labels = |can_mark_unread: bool| {
                let quick_bar = Box::new(Orientation::Horizontal, 2);
                let on_action: ActionSlot = Rc::new(RefCell::new(None));
                let popover = Rc::new(RefCell::new(None));
                let state = crate::timeline::quick_actions::QuickBarState {
                    on_action: &on_action,
                    hover_generation: &Rc::new(Cell::new(0)),
                    hovered: &Rc::new(RefCell::new(None)),
                    current_popover: &popover,
                    bar_motion: &gtk::EventControllerMotion::new(),
                    can_mark_unread,
                    own: Default::default(),
                };
                crate::timeline::quick_actions::rebuild_quick_bar(
                    &quick_bar,
                    "1700000000.000100",
                    &[],
                    &test_context(),
                    &state,
                );
                assert!(
                    !quick_bar
                        .observe_children()
                        .into_iter()
                        .filter_map(|w| w.ok()?.downcast::<Button>().ok())
                        .any(|b| b.tooltip_text().as_deref() == Some("Mark unread")),
                    "mark unread lives in the overflow menu, not the bar"
                );
                let popover_box = popover
                    .borrow()
                    .as_ref()
                    .and_then(|p: &gtk::Popover| p.child())
                    .expect("overflow popover content");
                popover_box
                    .observe_children()
                    .into_iter()
                    .filter_map(|w| w.ok()?.downcast::<Button>().ok()?.label())
                    .map(|label| label.to_string())
                    .collect::<Vec<_>>()
            };

            assert!(overflow_labels(true).contains(&"Mark unread".to_string()));
            assert!(!overflow_labels(false).contains(&"Mark unread".to_string()));
        });
    }

    #[test]
    fn quick_bar_offers_edit_and_delete_on_own_messages_without_rebuilding() {
        run_gtk_test(|| {
            use crate::timeline::quick_actions::{
                show_quick_bar_for, QuickBarCache, QuickBarState, QUICK_BAR_BUILDS,
            };
            let window = gtk::Window::new();
            let quick_bar = Box::new(Orientation::Horizontal, 2);
            window.set_child(Some(&quick_bar));
            window.present();
            let requested: Rc<RefCell<Vec<String>>> = Rc::default();
            let on_action: ActionSlot = Rc::new(RefCell::new(None));
            {
                let requested = requested.clone();
                *on_action.borrow_mut() = Some(Rc::new(move |action| {
                    let request = match action {
                        TimelineAction::EditMessage(ts) => format!("edit {ts}"),
                        TimelineAction::DeleteMessage(ts) => format!("delete {ts}"),
                        _ => return,
                    };
                    requested.borrow_mut().push(request);
                }));
            }
            let popover = Rc::new(RefCell::new(None));
            let context = test_context();
            let cache = QuickBarCache::default();
            let before = QUICK_BAR_BUILDS.with(Cell::get);
            let own = |can_edit, can_delete| crate::timeline::actions::OwnMessageActions {
                can_edit,
                can_delete,
            };
            for (ts, own) in [
                ("1.000001", own(false, false)),
                ("1.000002", own(true, true)),
                ("1.000003", own(false, true)),
                ("1.000004", own(false, false)),
            ] {
                show_quick_bar_for(
                    &quick_bar,
                    &cache,
                    ts,
                    &context,
                    &QuickBarState {
                        on_action: &on_action,
                        hover_generation: &Rc::new(Cell::new(0)),
                        hovered: &Rc::new(RefCell::new(None)),
                        current_popover: &popover,
                        bar_motion: &gtk::EventControllerMotion::new(),
                        can_mark_unread: true,
                        own,
                    },
                );
                let menu: gtk::Popover = popover.borrow().clone().expect("overflow menu");
                menu.popup();
                pump_until(500, || menu.is_visible());
                let buttons = menu
                    .child()
                    .expect("menu content")
                    .observe_children()
                    .into_iter()
                    .filter_map(|w| w.ok()?.downcast::<Button>().ok())
                    .collect::<Vec<_>>();
                for (label, offered) in [
                    ("Edit message", own.can_edit),
                    ("Delete message…", own.can_delete),
                ] {
                    let button = buttons
                        .iter()
                        .find(|button| button.label().as_deref() == Some(label))
                        .expect(label);
                    assert_eq!(button.get_visible(), offered, "{label} {ts}");
                    if offered {
                        button.emit_clicked();
                    }
                }
                menu.popdown();
                pump_until(500, || !menu.is_visible());
            }
            assert_eq!(
                *requested.borrow(),
                ["edit 1.000002", "delete 1.000002", "delete 1.000003"]
            );
            assert_eq!(QUICK_BAR_BUILDS.with(Cell::get) - before, 1);
            window.destroy();
        });
    }

    #[test]
    fn clicked_actions_stay_on_original_message_across_hover() {
        run_gtk_test(|| {
            for in_thread in [false, true] {
                let view = NativeTimelineView::new();
                view.set_opens_threads(!in_thread);
                view.set_read_mark_target("C1", in_thread.then_some("1.0"));
                let copied = Rc::new(RefCell::new(Vec::new()));
                let log = copied.clone();
                view.set_on_action(move |a| {
                    if let TimelineAction::CopyMessageLink(ts) = a {
                        log.borrow_mut().push(ts)
                    }
                });
                let window = gtk::Window::new();
                window.set_default_size(700, 600);
                window.set_child(Some(view.widget()));
                present_and_wait_for_layout(&window);
                let messages = ["1700000000.000100", "1700000001.000200"].map(|ts| {
                    std::sync::Arc::new(SlackMessage {
                        ts: ts.into(),
                        user: Some("U1".into()),
                        text: Some("test message".into()),
                        ..Default::default()
                    })
                });
                view.set_messages(&messages, &test_context(), None);
                pump_until(1500, || bound_row_widgets(&view).len() == 2);
                let rows = bound_row_widgets(&view);
                let motion = |row: &Widget| {
                    row.observe_controllers()
                        .into_iter()
                        .find_map(|c| c.ok()?.downcast::<gtk::EventControllerMotion>().ok())
                        .unwrap()
                };
                let first = motion(&rows[0].1);
                let second = motion(&rows[1].1);
                let enter = |m: &gtk::EventControllerMotion| {
                    m.emit_by_name::<()>("enter", &[&10f64, &10f64])
                };
                enter(&first);
                pump(100);
                let root = view.widget().upcast_ref::<Widget>();
                let button = find_descendant(root, &|w| {
                    w.is::<gtk::MenuButton>() && w.parent().is_some_and(|p| p.has_css_class("card"))
                })
                .unwrap()
                .downcast::<gtk::MenuButton>()
                .unwrap();
                let popup = button.popover().unwrap();
                for (i, target) in rows.iter().enumerate() {
                    if i == 1 {
                        enter(&second);
                        pump(80);
                    }
                    button.popup();
                    pump_until(500, || popup.is_visible());
                    let (from, to) = if i == 0 {
                        (&first, &second)
                    } else {
                        (&second, &first)
                    };
                    from.emit_by_name::<()>("leave", &[]);
                    enter(to);
                    pump(250);
                    assert!(popup.is_visible(), "crossing a row must not close the menu");
                    let copy = find_descendant(popup.upcast_ref(), &|w| {
                        w.downcast_ref::<Button>()
                            .is_some_and(|b| b.label().as_deref() == Some("Copy link"))
                    })
                    .unwrap()
                    .downcast::<Button>()
                    .unwrap();
                    copy.emit_clicked();
                    pump_until(500, || !popup.is_visible());
                    assert!(!popup.is_visible());
                    assert_eq!(copied.borrow().last(), Some(&target.0));
                }
                window.close();
            }
        });
    }

    #[test]
    fn quick_bar_popover_lifecycle_bumps_generation_and_pops_down_on_rebuild() {
        run_gtk_test(|| {
            use crate::timeline::quick_actions::{
                show_quick_bar_for, QuickBarCache, QuickBarState,
            };

            let window = gtk::Window::new();
            let quick_bar = Box::new(Orientation::Horizontal, 2);
            window.set_child(Some(&quick_bar));
            window.present();
            pump_until(500, || window.is_visible());

            let on_action: ActionSlot = Rc::new(RefCell::new(None));
            let hover_generation = Rc::new(Cell::new(0u64));
            let hovered = Rc::new(RefCell::new(None));
            let current_popover = Rc::new(RefCell::new(None));
            let bar_motion = gtk::EventControllerMotion::new();
            quick_bar.add_controller(bar_motion.clone());

            let state = QuickBarState {
                on_action: &on_action,
                hover_generation: &hover_generation,
                hovered: &hovered,
                current_popover: &current_popover,
                bar_motion: &bar_motion,
                can_mark_unread: true,
                own: Default::default(),
            };
            let mut context = test_context();
            context.recent_reactions = vec!["tada".to_string()];
            let cache = QuickBarCache::default();

            show_quick_bar_for(&quick_bar, &cache, "1.000001", &context, &state);
            quick_bar.set_visible(true);

            let first_popover = current_popover
                .borrow()
                .clone()
                .expect("popover created on build");
            let gen_before_show = hover_generation.get();
            first_popover.popup();
            pump_until(500, || first_popover.is_visible());
            assert!(
                hover_generation.get() > gen_before_show,
                "popover show must invalidate pending leave timers"
            );

            // Rebuilding while the popover is open must pop down the old one.
            context.recent_reactions = vec!["eyes".to_string()];
            show_quick_bar_for(&quick_bar, &cache, "1.000002", &context, &state);
            pump_until(500, || !first_popover.is_visible());

            let second_popover = current_popover
                .borrow()
                .clone()
                .expect("rebuilt popover tracked");
            assert_ne!(first_popover, second_popover);

            // Force-closing via popdown_current_popover must preserve tracking.
            quick_bar.set_visible(true);
            second_popover.popup();
            pump_until(500, || second_popover.is_visible());
            let gen_before_close = hover_generation.get();
            crate::timeline::view::popdown_current_popover(&current_popover);
            pump_until(500, || !second_popover.is_visible());
            assert!(
                current_popover.borrow().is_some(),
                "force close must not clear current_popover tracking"
            );
            assert!(
                hover_generation.get() > gen_before_close,
                "popover closed must bump hover_generation"
            );
            assert!(
                !quick_bar.get_visible(),
                "quick bar hides when popover closes with pointer away"
            );

            window.destroy();
        });
    }

    #[test]
    fn unread_separator_row_attaches_hover_controller_to_outer_widget() {
        run_gtk_test(|| {
            let msg = SlackMessage {
                ts: "1700000000.000100".to_string(),
                text: Some("hello unread".to_string()),
                user: Some("U1".to_string()),
                ..Default::default()
            };
            let mut context = test_context();
            context.unread_separator_ts = Some(msg.ts.clone());
            let on_hover: Rc<dyn Fn(crate::timeline::actions::HoverEvent)> = Rc::new(|_| {});

            let row_widget = build_timeline_message_widget(
                &msg,
                &context,
                None,
                None,
                None,
                Some(&on_hover),
                None,
                true,
            );
            let expected_widget: Widget = row_widget.clone().upcast();
            let has_outer_motion = row_widget
                .observe_controllers()
                .into_iter()
                .filter_map(|item| item.ok()?.downcast::<gtk::EventControllerMotion>().ok())
                .any(|motion| motion.widget().as_ref() == Some(&expected_widget));
            assert!(
                has_outer_motion,
                "hover motion controller must live on the outer row widget so current.row matches item.child()"
            );
        });
    }

    #[test]
    fn label_mention_click_rect_anchors_at_clicked_line_and_x() {
        run_gtk_test(|| {
            let window = gtk::Window::new();
            window.set_default_size(600, 120);
            let label = Label::new(None);
            label.set_use_markup(true);
            label.set_wrap(true);
            label.set_xalign(0.0);
            label.set_valign(gtk::Align::Start);
            label.set_markup(
                "So <a href=\"conduit-user://U1\">@Mohulk</a>, we create new buckets and later copy data?\nSecond line of text",
            );
            window.set_child(Some(&label));
            window.present();
            pump_until(500, || window.is_visible() && label.width() > 200);

            assert_eq!(crate::timeline::text::label_click_rect(&label, None), None);
            let (_, ly) = label.layout_offsets();
            let rect =
                crate::timeline::text::label_click_rect(&label, Some((42.0, (ly + 6) as f64)))
                    .expect("click produces pointing_to rectangle");
            assert_eq!(rect.x(), 42);
            assert_eq!(rect.width(), 1);
            assert!(
                rect.height() >= 8 && rect.height() < label.height(),
                "expected single-line height, got rect={rect:?} label_h={}",
                label.height()
            );

            window.destroy();
        });
    }

    #[test]
    fn test_small_png_and_jpeg_reaction_emoji_decode_in_process_at_32px_layout() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let temp_dir = TempTestDir::new("reaction-in-process");
            for (name, format) in [("wide.png", "png"), ("wide.jpg", "jpeg")] {
                let path = temp_dir.path().join(name);
                save_test_image(&path, format, 96, 48);
                let widget = load_custom_emoji_picture(&path, REACTION_EMOJI_SIZE);
                let pic = widget.downcast::<Picture>().expect("expected Picture");
                let paintable = pic.paintable().expect("expected paintable");
                // The 32 px fit holds before the decode lands...
                assert_eq!(paintable.intrinsic_width(), 32, "{name}");
                assert_eq!(paintable.intrinsic_height(), 16, "{name}");
                let window = show_and_decode(&decodes, &pic);
                // ...and after: GTK scales at render.
                assert_eq!(cached_reaction_size(&path), (96, 48), "{name}");
                assert_eq!(paintable.intrinsic_width(), 32, "{name}");
                assert_eq!(paintable.intrinsic_height(), 16, "{name}");
                assert_eq!(pic.width_request(), 32);
                assert_eq!(pic.height_request(), 32);
                window.destroy();
            }
        });
    }

    #[test]
    fn test_large_png_reaction_emoji_keeps_the_pixbuf_scaled_path() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let temp_dir = TempTestDir::new("reaction-pixbuf");
            let path = temp_dir.path().join("big.png");
            save_test_image(&path, "png", 256, 128);
            let widget = load_custom_emoji_picture(&path, REACTION_EMOJI_SIZE);
            let pic = widget.downcast::<Picture>().expect("expected Picture");
            let paintable = pic.paintable().expect("expected paintable");
            assert_eq!(paintable.intrinsic_width(), 32);
            assert_eq!(paintable.intrinsic_height(), 16);
            let window = show_and_decode(&decodes, &pic);
            assert_eq!(cached_reaction_size(&path), (32, 16));
            assert_eq!(paintable.intrinsic_width(), 32);
            assert_eq!(paintable.intrinsic_height(), 16);
            window.destroy();
        });
    }

    #[test]
    fn perf_guard_reaction_emoji_decodes_once_per_file() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let temp_dir = TempTestDir::new("reaction-once");
            let path = temp_dir.path().join("once.png");
            save_test_image(&path, "png", 64, 64);
            let pills = Box::new(Orientation::Horizontal, 0);
            for _ in 0..40 {
                pills.append(&load_custom_emoji_picture(&path, REACTION_EMOJI_SIZE));
            }
            // The quick bar shows the same emoji smaller, from the same decode.
            let quick = load_custom_emoji_picture(&path, QUICK_BAR_EMOJI_SIZE)
                .downcast::<Picture>()
                .expect("picture");
            pills.append(&quick);
            let window = gtk::Window::new();
            window.set_child(Some(&pills));
            window.present();
            pump_until(500, || !decodes.0.running().is_empty());
            assert_eq!(decodes.finish_all().len(), 1, "one decode serves all 41");
            let quick = quick.paintable().expect("paintable");
            assert_eq!(
                (quick.intrinsic_width(), quick.intrinsic_height()),
                (QUICK_BAR_EMOJI_SIZE, QUICK_BAR_EMOJI_SIZE),
                "each picture keeps its own size"
            );
            // Built again once cached: no decode at all.
            load_custom_emoji_picture(&path, QUICK_BAR_EMOJI_SIZE);
            assert!(decodes.0.running().is_empty());
            window.destroy();
        });
    }

    #[test]
    fn perf_guard_animations_load_off_the_gtk_thread() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let temp_dir = TempTestDir::new("animation-guard");
            let gif = crate::animated_image::tests::ANIMATED_GIF;
            let animated: Vec<PathBuf> = (0..4)
                .map(|i| {
                    let path = temp_dir.path().join(format!("anim-{i}.gif"));
                    std::fs::write(&path, gif).expect("write gif");
                    path
                })
                .collect();
            let column = Box::new(Orientation::Vertical, 0);
            let window = gtk::Window::new();
            window.set_child(Some(&column));
            window.present();

            let decodes_before = crate::debug::IMAGE_DECODES.get();
            let probes = crate::animated_image::tests::glycin_probes_during(|| {
                // The same GIF twice at one size, and as a reaction.
                for _ in 0..2 {
                    column.append(&load_animated_or_static_picture(
                        &animated[0],
                        40,
                        40,
                        gtk::ContentFit::Contain,
                    ));
                }
                column.append(&load_custom_emoji_picture(
                    &animated[0],
                    REACTION_EMOJI_SIZE,
                ));
                column.append(&load_custom_emoji_picture(
                    &animated[0],
                    QUICK_BAR_EMOJI_SIZE,
                ));
                for path in &animated[1..] {
                    column.append(&load_animated_or_static_picture(
                        path,
                        40,
                        40,
                        gtk::ContentFit::Contain,
                    ));
                }
                pump_until(500, || decodes.0.running().len() == decode::MAX_IN_FLIGHT);
                pump(20);
            });
            assert_eq!(
                crate::debug::IMAGE_DECODES.get() - decodes_before,
                0,
                "animations must load off the GTK thread"
            );
            assert_eq!(probes, 0, "no glycin header probe on the GTK thread");
            let running = decodes.0.running();
            assert_eq!(running.len(), decode::MAX_IN_FLIGHT, "{running:?}");
            assert!(running
                .iter()
                .all(|key| key.spec == decode::TextureSpec::Animation));

            // Placeholders hold the header's size until the players arrive.
            let pictures = deferred_pictures(column.upcast_ref());
            assert_eq!(pictures.len(), 7);
            for (_, deferred) in &pictures {
                assert!(deferred.content().is_none());
                assert!(deferred.intrinsic_width() > 0);
            }

            let finished = decodes.finish_all();
            pump(20);
            let first = finished
                .iter()
                .filter(|key| key.path == animated[0])
                .count();
            assert_eq!(first, 1, "one load serves every size of a file");
            let players: Vec<gtk::gdk::Paintable> = pictures
                .iter()
                .map(|(_, deferred)| deferred.content().expect("animation arrived"))
                .collect();
            for player in &players {
                assert!(!player.is::<gtk::gdk::Texture>(), "plays as an animation");
            }
            assert_eq!(players[0], players[1], "one player per display size");
            assert_ne!(players[0], players[2], "the reaction plays at its size");
            assert_ne!(players[2], players[3], "the quick bar plays at its size");
            for (index, size) in [(2, REACTION_EMOJI_SIZE), (3, QUICK_BAR_EMOJI_SIZE)] {
                let deferred = &pictures[index].1;
                assert_eq!(
                    (deferred.intrinsic_width(), deferred.intrinsic_height()),
                    (size, size),
                    "each emoji keeps its {size} px slot"
                );
            }
            window.destroy();
        });
    }

    #[test]
    fn animations_load_through_gdk_pixbufs_task_thread() {
        run_gtk_test(|| {
            clear_timeline_view_caches();
            decode::reset_texture_decoder_for_tests();
            let temp_dir = TempTestDir::new("animation-real");
            let path = temp_dir.path().join("anim.gif");
            std::fs::write(&path, crate::animated_image::tests::ANIMATED_GIF).expect("gif");
            let picture = load_animated_or_static_picture(&path, 40, 40, gtk::ContentFit::Contain);
            let picture = picture.downcast::<Picture>().expect("picture");
            let deferred = picture
                .paintable()
                .and_downcast::<decode::DeferredPaintable>()
                .expect("deferred until loaded");
            let window = gtk::Window::new();
            window.set_child(Some(&picture));
            window.present();
            pump_until(5000, || deferred.content().is_some());
            let player = deferred.content().expect("animation loaded");
            assert!(!player.is::<gtk::gdk::Texture>());
            window.destroy();
        });
    }

    #[test]
    fn perf_guard_reactions_and_avatars_decode_off_the_gtk_thread() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let assets = AssetCacheTestDir::new("avatar-guard");
            let emoji_dir = TempTestDir::new("reaction-guard");
            // In-process, pixbuf-scaled and static-GIF reaction emoji.
            let mut emojis = HashMap::new();
            let mut reactions = Vec::new();
            for (name, format, side) in [
                ("small", "png", 64),
                ("large", "png", 256),
                ("photo", "jpeg", 300),
            ] {
                let path = emoji_dir.path().join(format!("{name}.{format}"));
                save_test_image(&path, format, side, side / 2);
                let url = format!("https://example.com/guard-{name}.{format}");
                crate::emoji_picker_window::invalidate_or_set_custom_emoji_cached_file(
                    &url,
                    path.clone(),
                );
                emojis.insert(name.to_string(), url);
                reactions.push(crate::models::SlackReaction {
                    name: Some(name.to_string()),
                    count: Some(1),
                    ..Default::default()
                });
            }
            let mut ctx = test_context();
            ctx.custom_emojis = Arc::new(emojis);
            // Avatars: a PNG, and a format the header parser does not know,
            // whose budget check needs gdk-pixbuf's glycin probe.
            let mut messages = Vec::new();
            for (i, (name, bytes)) in [
                ("avatar.png", None),
                (
                    "avatar.webp",
                    Some(b"neither PNG, GIF, JPEG nor WebP".to_vec()),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let path = assets.0.join(name);
                match bytes {
                    Some(bytes) => std::fs::write(&path, bytes).expect("write avatar"),
                    None => save_test_image(&path, "png", 72, 72),
                }
                let url = format!("https://avatars.slack-edge.com/guard-{i}.png");
                ctx.image_assets.insert(url.clone(), path);
                messages.push(SlackMessage {
                    ts: format!("1700000000.00010{i}"),
                    icons: Some(crate::models::SlackIcons {
                        image_72: Some(url),
                        ..Default::default()
                    }),
                    reactions: Some(reactions.clone()),
                    ..Default::default()
                });
            }

            let column = Box::new(Orientation::Vertical, 0);
            let window = gtk::Window::new();
            window.set_child(Some(&column));
            window.present();
            let decodes_before = crate::debug::IMAGE_DECODES.get();
            let probes = crate::animated_image::tests::glycin_probes_during(|| {
                for message in &messages {
                    column.append(&build_avatar_widget(message, &ctx));
                    column.append(&build_reactions_widget(message, &ctx, None).expect("pills"));
                }
                pump_until(500, || decodes.0.running().len() == decode::MAX_IN_FLIGHT);
            });
            assert_eq!(
                crate::debug::IMAGE_DECODES.get() - decodes_before,
                0,
                "reactions and avatars must leave decodes to the workers"
            );
            assert_eq!(probes, 0, "no glycin header probe on the GTK thread");

            // Completion paints in place, in the slots reserved for them.
            decodes.finish_all();
            pump(20);
            let avatars: Vec<adw::Avatar> = descendants(column.upcast_ref())
                .into_iter()
                .filter_map(|widget| widget.downcast::<adw::Avatar>().ok())
                .collect();
            assert_eq!(avatars.len(), 2);
            assert!(avatars[0].custom_image().is_some(), "the PNG avatar shows");
            assert!(avatars[1].custom_image().is_none(), "the junk avatar fails");
            let pictures = deferred_pictures(column.upcast_ref());
            assert_eq!(pictures.len(), 6, "every reaction waited in place");
            for (picture, deferred) in &pictures {
                assert!(deferred.content().is_some(), "no reaction stays pending");
                assert_eq!(
                    (deferred.intrinsic_width(), deferred.intrinsic_height()),
                    (32, 16)
                );
                assert_eq!(picture.width_request(), 32);
            }
            window.destroy();
        });
    }

    #[test]
    fn test_build_code_block_widget_single_line_no_lang() {
        run_gtk_test(|| {
            let widget = build_code_block_widget("let x = 42;", None);
            let container = widget
                .clone()
                .downcast::<Box>()
                .expect("expected Box container");
            assert!(container.has_css_class("code-block"));
            assert!(container.has_css_class("monospace"));
            // Single-line code without lang should have no header row.
            let header = find_descendant(&widget, &|w| w.has_css_class("code-block-header"));
            assert!(
                header.is_none(),
                "single-line code with no lang should not have a header"
            );
        });
    }

    #[test]
    fn test_build_code_block_widget_multiline_with_lang() {
        run_gtk_test(|| {
            let code = "fn main() {\n    println!(\"hello\");\n}";
            let widget = build_code_block_widget(code, Some("rs"));
            let container = widget
                .clone()
                .downcast::<Box>()
                .expect("expected Box container");
            assert!(container.has_css_class("code-block"));
            assert!(container.has_css_class("monospace"));
            // Multi-line code with lang should have a header row with badge and copy button.
            let header = find_descendant(&widget, &|w| w.has_css_class("code-block-header"));
            assert!(
                header.is_some(),
                "multiline code with lang should have a header"
            );
            let copy_btn = find_descendant(&widget, &|w| w.has_css_class("code-block-copy"));
            assert!(copy_btn.is_some(), "header should include a copy button");
        });
    }

    #[test]
    fn test_render_text_content_with_code_block() {
        run_gtk_test(|| {
            let target = Box::new(Orientation::Vertical, 0);
            let context = test_context();
            let text = "Check this code:\n```rs\nlet a = 1;\nlet b = 2;\n```\nDone.";
            render_text_content(text, &target, &context, None);
            let code_block = find_descendant(&target.upcast::<Widget>(), &|w| {
                w.has_css_class("code-block")
            });
            assert!(code_block.is_some(), "expected rendered code block widget");
        });
    }

    #[test]
    fn code_block_keeps_its_height_when_the_highlighted_view_swaps_in() {
        run_gtk_test(|| {
            let long = "let total = items.iter().map(|item| item.price * item.quantity)";
            for lines in [1, 2, 9, 12, 30, 120] {
                let code = (0..lines)
                    .map(|i| format!("{long}.sum::<u64>() + {i};"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let block = build_code_block_widget(&code, Some("rust"));
                let width = 420;
                let window = gtk::Window::new();
                window.set_default_size(width, 1400);
                window.set_child(Some(&block));
                // The placeholder, as the first layout sees it.
                let before = block.measure(Orientation::Vertical, width).1;
                window.present();
                pump_until(2000, || {
                    descendants(&block)
                        .iter()
                        .any(|widget| widget.is::<sourceview5::View>())
                });
                assert!(
                    descendants(&block)
                        .iter()
                        .any(|widget| widget.is::<sourceview5::View>()),
                    "the view swaps in"
                );
                // A TextView reports its height once it is allocated and its
                // lines are validated.
                let view = descendants(&block)
                    .into_iter()
                    .find_map(|widget| widget.downcast::<sourceview5::View>().ok())
                    .expect("highlighted view");
                pump_until(2000, || view.height() > 0);
                pump(100);
                let after = block.measure(Orientation::Vertical, width).1;
                assert!(
                    (before - after).abs() <= 1,
                    "{lines} lines: placeholder {before}px, view {after}px"
                );
                window.destroy();
            }
        });
    }

    #[test]
    fn perf_guard_code_blocks_build_source_views_only_once_shown() {
        run_gtk_test(|| {
            let code = "fn main() {\n    println!(\"hi\");\n}";
            let rows = Box::new(Orientation::Vertical, 0);
            for i in 0..10 {
                let message = SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("Try:\n```rust\n{code}\n```")),
                    ..Default::default()
                };
                rows.append(&build_timeline_message_widget(
                    &message,
                    &test_context(),
                    None,
                    None,
                    None,
                    None,
                    None,
                    true,
                ));
            }
            let views = || {
                descendants(rows.upcast_ref())
                    .into_iter()
                    .filter_map(|widget| widget.downcast::<sourceview5::View>().ok())
                    .collect::<Vec<_>>()
            };
            let code_text = |widget: &Widget| {
                widget
                    .clone()
                    .downcast::<Label>()
                    .ok()
                    .filter(|label| label.text() == code)
            };
            let placeholders = || {
                descendants(rows.upcast_ref())
                    .iter()
                    .filter_map(code_text)
                    .count()
            };
            assert_eq!(views().len(), 0, "binding rows builds no source views");
            assert_eq!(placeholders(), 10, "code shows as plain text first");
            pump(50);
            assert_eq!(views().len(), 0, "rows that never show stay plain");

            let window = gtk::Window::new();
            window.set_child(Some(&rows));
            window.present();
            pump_until(2000, || views().len() == 10);
            let views = views();
            assert_eq!(views.len(), 10, "shown code blocks get highlighted views");
            assert_eq!(placeholders(), 0, "each view replaces its placeholder");
            for view in &views {
                let buffer = view.buffer();
                let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                assert_eq!(text, code);
                assert!(sourceview5::prelude::ViewExt::shows_line_numbers(view));
                assert!(view.parent().is_some_and(|p| p.has_css_class("code-block")));
            }
            window.destroy();
        });
    }

    #[test]
    fn avatar_never_loads_untrusted_url_as_local_path() {
        run_gtk_test(|| {
            // A real, loadable PNG on disk: the old fallback would have opened it
            // straight from the Slack-provided `icon_url`.
            let temp_dir = TempTestDir::new("avatar-local-path");
            let png = temp_dir.path().join("avatar.png");
            gtk::gdk_pixbuf::Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, 4, 4)
                .unwrap()
                .savev(&png, "png", &[])
                .unwrap();

            for url in [png.to_str().unwrap(), "/dev/zero"] {
                let message = SlackMessage {
                    ts: "1700000000.000100".to_string(),
                    icons: Some(crate::models::SlackIcons {
                        image_72: Some(url.to_string()),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                assert_eq!(message.avatar_url(), Some(url));
                let avatar = build_avatar_widget(&message, &test_context())
                    .downcast::<adw::Avatar>()
                    .unwrap();
                assert!(avatar.custom_image().is_none(), "{url}");
            }
        });
    }

    #[test]
    fn scrolling_near_top_requests_older_page_and_prepend_keeps_position() {
        run_gtk_test(|| {
            // Newest first, as conversations are stored; all on one day.
            fn page(range: std::ops::Range<u32>) -> Vec<SlackMessage> {
                range
                    .rev()
                    .map(|i| SlackMessage {
                        ts: format!("1700000{i:03}.000100"),
                        user: Some("U123".to_string()),
                        text: Some(format!("message {i}")),
                        ..Default::default()
                    })
                    .collect()
            }
            let ctx = test_context();
            let requests: Rc<RefCell<Vec<String>>> = Rc::default();
            let view = NativeTimelineView::new();
            {
                let requests = requests.clone();
                view.set_on_action(move |action| {
                    if let TimelineAction::LoadOlder {
                        channel_id,
                        thread_ts,
                    } = action
                    {
                        requests
                            .borrow_mut()
                            .push(format!("{channel_id}:{thread_ts:?}"));
                    }
                });
            }
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_read_mark_target("C1", None);
            view.set_messages(
                &page(100..200)
                    .iter()
                    .cloned()
                    .map(std::sync::Arc::new)
                    .collect::<Vec<_>>(),
                &ctx,
                None,
            );
            wait_until_at_bottom(&view);
            // Past the 150ms settle, whose paging check must find the bottom.
            pump(300);
            assert!(requests.borrow().is_empty(), "opens at the newest message");

            let vadj = view.scrolled_window.vadjustment();
            vadj.set_value(vadj.lower() + vadj.page_size() / 4.0);
            pump_until(2000, || !requests.borrow().is_empty());
            assert_eq!(*requests.borrow(), vec!["C1:None".to_string()]);

            // While the page is in flight, further scrolling does not re-request.
            view.set_loading_older(true);
            vadj.set_value(vadj.value() + 1.0);
            pump(100);
            assert_eq!(requests.borrow().len(), 1);

            // GtkListView keeps its anchor row when rows land above it, so the
            // offset grows by exactly the prepended height.
            let (value_before, upper_before) = (vadj.value(), vadj.upper());
            let mut prepend = ctx.clone();
            prepend.timeline_scroll =
                crate::message_markup::TimelineScrollBehavior::PreservePrepend;
            view.set_messages(
                &page(0..200)
                    .iter()
                    .cloned()
                    .map(std::sync::Arc::new)
                    .collect::<Vec<_>>(),
                &prepend,
                None,
            );
            view.finish_loading_older("C1", None);
            pump_until(2000, || vadj.upper() > upper_before);
            // Past the settle, whose paging check must see the anchored offset.
            pump(300);

            let grown = vadj.upper() - upper_before;
            assert!(grown > 0.0, "older rows were prepended");
            assert!(
                (vadj.value() - value_before - grown).abs() < 2.0,
                "position moved: {value_before} -> {} after growing {grown}",
                vadj.value()
            );
            assert_eq!(
                requests.borrow().len(),
                1,
                "a full page above the anchor is not near the top"
            );
            window.destroy();
        });
    }

    #[test]
    fn failed_older_page_backs_off_instead_of_rerequesting() {
        run_gtk_test(|| {
            let messages: Vec<SlackMessage> = (0..200u32)
                .rev()
                .map(|i| SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("message {i}")),
                    ..Default::default()
                })
                .collect();
            let ctx = test_context();
            let requests = Rc::new(Cell::new(0u32));
            let view = NativeTimelineView::new();
            {
                let requests = requests.clone();
                let handle = view.clone();
                view.set_on_action(move |action| {
                    if let TimelineAction::LoadOlder { .. } = action {
                        requests.set(requests.get() + 1);
                        // As the window does: spinner up while the page loads.
                        handle.set_loading_older(true);
                    }
                });
            }
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_read_mark_target("C1", None);
            let messages_arc = messages
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, None);
            wait_until_at_bottom(&view);
            // Past the 150ms settle, whose paging check must find the bottom.
            pump(300);
            assert_eq!(requests.get(), 0, "opens at the newest message");

            let vadj = view.scrolled_window.vadjustment();
            vadj.set_value(vadj.lower() + vadj.page_size() / 4.0);
            pump_until(2000, || requests.get() > 0);
            assert_eq!(requests.get(), 1);

            // The page fails while the user still sits near the top: no retry
            // on the idle re-check, nor on further scrolling during cooldown.
            view.fail_loading_older("C1", None);
            pump(200);
            vadj.set_value(vadj.value() + 1.0);
            pump(200);
            assert_eq!(requests.get(), 1, "a failed page is not retried at once");

            // A failure for another surface leaves paging alone.
            view.fail_loading_older("C2", None);

            // Switching away and back clears the cooldown.
            view.set_read_mark_target("C2", None);
            view.set_read_mark_target("C1", None);
            vadj.set_value(vadj.value() - 1.0);
            pump_until(2000, || requests.get() > 1);
            assert_eq!(requests.get(), 2, "a fresh surface pages again");
            window.destroy();
        });
    }

    /// Representative rows for the bind benchmark: each kind exercises
    /// one costly builder.
    fn bench_messages(count: usize, image_url: &str) -> Vec<SlackMessage> {
        (0..count)
            .map(|i| {
                let mut message = SlackMessage {
                    ts: format!("1700{i:06}.000100"),
                    user: Some("U123".to_string()),
                    ..Default::default()
                };
                let text = match i % 8 {
                    0 => "Morning all, the deploy went out fine and the dashboards look calm.",
                    1 => "<@U123> can you check <https://example.com/runbook|the runbook> today?",
                    2 => "Try this:\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\nthen rerun.",
                    3 => "Shipped it :bench: and :bench: again",
                    4 => "Nice work on the release notes, very readable.",
                    5 => "Screenshot of the graph",
                    6 => "Thread about the outage follow-ups",
                    _ => "> quoted from earlier\nand my reply to it",
                };
                message.text = Some(text.to_string());
                match i % 8 {
                    4 => {
                        message.reactions = Some(
                            ["thumbsup", "tada", "bench"]
                                .iter()
                                .map(|name| SlackReaction {
                                    name: Some(name.to_string()),
                                    count: Some(2),
                                    users: Some(vec!["U123".to_string()]),
                                })
                                .collect(),
                        );
                    }
                    5 => {
                        message.files = Some(vec![
                            SlackFile {
                                id: Some(format!("F{i}")),
                                mimetype: Some("image/png".to_string()),
                                url_private: Some(image_url.to_string()),
                                ..Default::default()
                            },
                            SlackFile {
                                id: Some(format!("G{i}")),
                                name: Some("notes.txt".to_string()),
                                mimetype: Some("text/plain".to_string()),
                                size: Some(2048),
                                ..Default::default()
                            },
                        ]);
                    }
                    6 => {
                        message.reply_count = Some(3);
                        message.latest_reply = Some("1700000999.000100".to_string());
                    }
                    _ => {}
                }
                message
            })
            .collect()
    }

    type BenchStats = std::collections::BTreeMap<&'static str, (usize, f64)>;

    /// Times building, then measuring, a widget inside a mapped window.
    fn bench_component(
        host: &Box,
        stats: &mut BenchStats,
        name: &'static str,
        build: impl FnOnce() -> Option<Widget>,
    ) {
        let started = std::time::Instant::now();
        let widget = build();
        if let Some(widget) = &widget {
            host.append(widget);
            let _ = widget.measure(Orientation::Vertical, 600);
        } else if name != "mrkdwn_to_pango" {
            return;
        }
        let entry = stats.entry(name).or_default();
        entry.0 += 1;
        entry.1 += started.elapsed().as_secs_f64() * 1000.0;
    }

    /// Bind cost per row component. Run in release under Xvfb with
    /// `cargo test --release graphical::bench_row_components -- --ignored --nocapture`.
    #[test]
    #[ignore = "benchmark; prints timings"]
    fn bench_row_components() {
        run_gtk_test(|| {
            let _decodes = ManualDecodes::install();
            let assets = AssetCacheTestDir::new("row-bench");
            let emoji_dir = TempTestDir::new("row-bench-emoji");
            let emoji_path = emoji_dir.path().join("bench.png");
            save_test_image(&emoji_path, "png", 32, 32);
            let emoji_url = "https://example.com/row-bench-emoji.png".to_string();
            crate::emoji_picker_window::invalidate_or_set_custom_emoji_cached_file(
                &emoji_url, emoji_path,
            );
            let image_url = "https://files.slack.com/files-pri/T1-FB/bench.png".to_string();
            let image_path = assets.0.join("bench.png");
            save_test_image(&image_path, "png", 64, 48);
            let mut ctx = test_context();
            ctx.custom_emojis = Arc::new(HashMap::from([("bench".to_string(), emoji_url)]));
            ctx.image_assets.insert(image_url.clone(), image_path);
            let messages = bench_messages(152, &image_url);
            let on_action: Rc<dyn Fn(TimelineAction)> = Rc::new(|_| {});
            let on_thread: Rc<dyn Fn(String)> = Rc::new(|_| {});

            let window = gtk::Window::new();
            window.set_default_size(700, 500);
            let scroller = gtk::ScrolledWindow::new();
            window.set_child(Some(&scroller));
            window.present();
            pump(100);

            let mut stats = BenchStats::new();
            // The first round warms caches (CSS, fonts, language specs).
            for _round in 0..2 {
                stats.clear();
                let host = Box::new(Orientation::Vertical, 0);
                scroller.set_child(Some(&host));
                for message in &messages {
                    bench_component(&host, &mut stats, "full_row", || {
                        Some(
                            build_timeline_message_widget(
                                message,
                                &ctx,
                                None,
                                Some(&on_thread),
                                None,
                                None,
                                Some(&on_action),
                                true,
                            )
                            .upcast(),
                        )
                    });
                    bench_component(&host, &mut stats, "avatar", || {
                        Some(build_avatar_widget(message, &ctx))
                    });
                    bench_component(&host, &mut stats, "author_menu_button", || {
                        let label = Label::new(Some("Alice"));
                        let access = crate::author_menu::author_menu_access(Some("U123"), None);
                        let button = crate::author_menu::author_menu_button(
                            &label,
                            "U123",
                            "Alice",
                            access,
                            on_action.clone(),
                        );
                        Some(button.upcast())
                    });
                    let text = message.text.as_deref().unwrap_or_default();
                    bench_component(&host, &mut stats, "mrkdwn_to_pango", || {
                        let _ = crate::message_markup::mrkdwn_to_pango(text, &ctx);
                        None
                    });
                    bench_component(&host, &mut stats, "render_text_content", || {
                        let target = Box::new(Orientation::Vertical, 0);
                        render_text_content(text, &target, &ctx, Some(&on_action));
                        Some(target.upcast())
                    });
                    for segment in parse_text_segments(text) {
                        match segment {
                            TextSegment::CodeBlock { lang, code } => {
                                bench_component(&host, &mut stats, "code_block", || {
                                    Some(build_code_block_widget(&code, lang.as_deref()))
                                });
                            }
                            TextSegment::Normal(normal) | TextSegment::Quote(normal) => {
                                let pango = crate::message_markup::mrkdwn_to_pango(&normal, &ctx);
                                let name = if pango.contains("<conduit-custom-emoji ") {
                                    "text_custom_emoji"
                                } else {
                                    "text_label"
                                };
                                bench_component(&host, &mut stats, name, || {
                                    Some(create_message_text_widget(&pango, &ctx, Some(&on_action)))
                                });
                            }
                        }
                    }
                    bench_component(&host, &mut stats, "reactions", || {
                        build_reactions_widget(message, &ctx, None).map(Cast::upcast)
                    });
                    bench_component(&host, &mut stats, "thread_footer", || {
                        build_thread_replies_widget(message, &ctx, Some(&on_thread))
                            .map(Cast::upcast)
                    });
                }
            }
            println!("component | count | total ms | ms each");
            for (name, (count, total)) in &stats {
                println!(
                    "{name} | {count} | {total:.1} | {:.3}",
                    total / (*count).max(1) as f64
                );
            }
            window.destroy();
        });
    }

    fn timeline_row_builds() -> usize {
        TIMELINE_MESSAGE_ROW_BUILDS.with(Cell::get) + TIMELINE_DAY_SEPARATOR_BUILDS.with(Cell::get)
    }

    fn total_markup_parses() -> usize {
        TEXT_BLOCK_BUILDS.with(Cell::get) + TEXT_MARKUP_BUILDS.with(Cell::get)
    }

    #[test]
    fn perf_guard_rebind_of_unchanged_timeline_row_builds_zero_widgets() {
        run_gtk_test(|| {
            let ctx = test_context();
            let messages = (0..30)
                .rev()
                .map(|i| {
                    let day_base = 1_700_000_000 + (i / 10) * 86_400;
                    SlackMessage {
                        ts: format!("{}.{i:06}", day_base + (i % 10)),
                        user: Some(if i % 3 == 0 { "U123" } else { "U456" }.to_string()),
                        text: Some(format!("message {i}")),
                        ..Default::default()
                    }
                })
                .collect::<Vec<_>>();
            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 500);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);

            let initial_before = timeline_row_builds();
            let messages_arc = messages.iter().cloned().map(Arc::new).collect::<Vec<_>>();
            view.set_messages(&messages_arc, &ctx, None);
            wait_until_at_bottom(&view);
            pump(200);
            assert!(timeline_row_builds() > initial_before);
            view.assert_pool_invariants();

            // Re-rendering fresh Arc clones that render the same builds zero rows.
            let before = timeline_row_builds();
            let fresh_clones = messages.iter().cloned().map(Arc::new).collect::<Vec<_>>();
            view.set_messages(&fresh_clones, &ctx, None);
            pump(100);
            assert_eq!(
                timeline_row_builds() - before,
                0,
                "unchanged set_messages must build zero row or separator widgets"
            );

            // GListStore::splice around unchanged rows (removing an interior row
            // into TimelineRowPool and splicing it back) builds zero widgets.
            let before = timeline_row_builds();
            let mid_idx = view.store.n_items() / 2;
            let removed = view
                .store
                .item(mid_idx)
                .and_downcast::<TimelineMessageObject>()
                .expect("interior timeline item");
            view.store
                .splice(mid_idx, 1, &[] as &[TimelineMessageObject]);
            pump(100);
            assert_eq!(
                timeline_row_builds() - before,
                0,
                "splicing removal around unchanged rows must build zero widgets"
            );
            view.store.splice(mid_idx, 0, &[removed]);
            pump(100);
            assert_eq!(
                timeline_row_builds() - before,
                0,
                "splicing pooled row back around unchanged rows must build zero widgets"
            );

            // Forced in-place rebind across all currently bound rows reuses
            // non-dirty BoundRowEntry widgets with zero builds.
            let before = timeline_row_builds();
            view.rebind_rows("perf_guard_in_place", |_| true);
            pump(100);
            assert_eq!(
                timeline_row_builds() - before,
                0,
                "in-place rebind of unchanged bound rows must build zero widgets"
            );

            // Moving focus_ts between visible rows updates FOCUS_TARGET_CLASS
            // dynamically without rebuilding any row widget.
            let visible = bound_row_widgets(&view);
            assert!(visible.len() >= 2);
            let first_ts = visible[visible.len() - 1].0.clone();
            let second_ts = visible[visible.len() - 2].0.clone();

            let mut preserve = ctx.clone();
            preserve.timeline_scroll = crate::message_markup::TimelineScrollBehavior::Preserve;
            let before = timeline_row_builds();
            view.set_messages(&messages_arc, &preserve, Some(&first_ts));
            pump(100);
            let first_widget = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == first_ts).then_some(w))
                .expect("first target bound");
            assert!(first_widget.has_css_class(FOCUS_TARGET_CLASS));

            view.set_messages(&messages_arc, &preserve, Some(&second_ts));
            pump(100);
            let after_widgets = bound_row_widgets(&view);
            let first_after = after_widgets
                .iter()
                .find_map(|(ts, w)| (ts == &first_ts).then(|| w.clone()))
                .expect("first still bound");
            let second_after = after_widgets
                .iter()
                .find_map(|(ts, w)| (ts == &second_ts).then(|| w.clone()))
                .expect("second bound");
            assert!(!first_after.has_css_class(FOCUS_TARGET_CLASS));
            assert!(second_after.has_css_class(FOCUS_TARGET_CLASS));
            assert_eq!(
                timeline_row_builds() - before,
                0,
                "moving focus highlight across bound rows must build zero widgets"
            );
            view.assert_pool_invariants();
            window.destroy();
        });
    }

    #[test]
    fn perf_guard_scrolling_back_over_seen_timeline_rows_builds_zero_widgets() {
        run_gtk_test(|| {
            let mut ctx = test_context();
            ctx.custom_emojis = Arc::new(HashMap::from([(
                "party".to_string(),
                "https://example.com/party.png".to_string(),
            )]));

            let doc_msg = {
                use crate::rich_message::*;
                let mut msg = SlackMessage {
                    ts: "1700086405.000100".to_string(),
                    user: Some("U123".to_string()),
                    text: Some("doc fallback".to_string()),
                    content_version: MESSAGE_CONTENT_VERSION,
                    ..Default::default()
                };
                msg.document = MessageDocument::new(
                    vec![
                        MessageNode::Section {
                            text: Some("Section *bold* text".to_string()),
                            fields: vec!["*Field A*".to_string(), "_Field B_".to_string()],
                            accessory: None,
                        },
                        MessageNode::Context(vec![MessageContextElement::Text(
                            "context note".to_string(),
                        )]),
                    ],
                    None,
                );
                msg
            };

            // Use 255 messages across multiple days (> GtkListView's ~200-item
            // tile cache so scrolling unbinds rows into TimelineRowPool, while
            // keeping the detached delta well within the 128-row pool cap).
            let mut messages = Vec::new();
            for i in (0..255).rev() {
                let day_base = 1_700_000_000 + (i / 30) * 86_400;
                let ts = format!("{}.{i:06}", day_base + (i % 30) * 10);
                let msg = if i == 245 || i == 15 {
                    let mut m = doc_msg.clone();
                    m.ts = ts;
                    m
                } else if i == 240 || i == 8 {
                    SlackMessage {
                        ts,
                        user: Some("U123".to_string()),
                        subtype: Some("channel_topic".to_string()),
                        text: Some("updated the topic".to_string()),
                        ..Default::default()
                    }
                } else {
                    SlackMessage {
                        ts,
                        user: Some(if i % 2 == 0 { "U123" } else { "U456" }.to_string()),
                        text: Some(if i % 5 == 0 {
                            format!("inline custom emoji :party: row {i}")
                        } else {
                            format!("timeline row {i} with enough text to take vertical space")
                        }),
                        reactions: (i % 4 == 0).then(|| {
                            vec![SlackReaction {
                                name: Some("thumbsup".to_string()),
                                count: Some(2),
                                users: Some(vec!["U123".to_string(), "U456".to_string()]),
                            }]
                        }),
                        ..Default::default()
                    }
                };
                messages.push(Arc::new(msg));
            }

            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 360);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_messages(&messages, &ctx, None);
            wait_until_at_bottom(&view);
            pump(200);

            // First sweep: scroll from bottom to the very top so every row and
            // day separator in the timeline is bound at least once and bottom
            // rows recycle into TimelineRowPool.
            let vadj = view.scrolled_window.vadjustment();
            let step = (vadj.page_size() * 0.75).max(80.0);
            while vadj.value() > vadj.lower() + 0.5 {
                let next = (vadj.value() - step).max(vadj.lower());
                vadj.set_value(next);
                pump(25);
                view.assert_pool_invariants();
                if (vadj.value() - vadj.lower()).abs() < 0.5 {
                    break;
                }
            }
            vadj.set_value(vadj.lower());
            pump(120);
            view.assert_pool_invariants();
            let (pooled_msgs, _) = view.pooled_row_counts();
            assert!(
                pooled_msgs > 0 && pooled_msgs <= 128,
                "detached rows should be pooled within cap after scrolling, got {pooled_msgs}"
            );

            // Second sweep: scroll all the way back to the bottom and back up
            // again; every row has been seen and fits within the pool cap.
            let before_return = timeline_row_builds();
            loop {
                let max_scroll = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                if vadj.value() >= max_scroll - 0.5 {
                    break;
                }
                let next = (vadj.value() + step).min(max_scroll);
                vadj.set_value(next);
                pump(25);
                view.assert_pool_invariants();
            }
            let max_scroll = (vadj.upper() - vadj.page_size()).max(vadj.lower());
            vadj.set_value(max_scroll);
            pump(120);
            while vadj.value() > vadj.lower() + 0.5 {
                let next = (vadj.value() - step).max(vadj.lower());
                vadj.set_value(next);
                pump(25);
                view.assert_pool_invariants();
                if (vadj.value() - vadj.lower()).abs() < 0.5 {
                    break;
                }
            }
            assert_eq!(
                timeline_row_builds() - before_return,
                0,
                "scrolling back over already-seen timeline rows must build zero widgets"
            );
            window.destroy();
        });
    }

    #[test]
    fn perf_guard_document_and_system_message_rebind_parses_markup_once() {
        run_gtk_test(|| {
            use crate::rich_message::*;
            clear_timeline_view_caches();
            let mut ctx = test_context();
            ctx.custom_emojis = Arc::new(HashMap::from([(
                "shipit".to_string(),
                "https://example.com/shipit.png".to_string(),
            )]));

            let mut rich_doc_msg = SlackMessage {
                ts: "1700000010.000100".to_string(),
                user: Some("U123".to_string()),
                text: Some("fallback".to_string()),
                content_version: MESSAGE_CONTENT_VERSION,
                ..Default::default()
            };
            rich_doc_msg.document = MessageDocument::new(
                vec![
                    MessageNode::Section {
                        text: Some("Section *body* <@U123>".to_string()),
                        fields: vec![
                            "*Owner*\n<@U123>".to_string(),
                            "*Status*\n:shipit: Ready".to_string(),
                        ],
                        accessory: None,
                    },
                    MessageNode::Context(vec![MessageContextElement::Text(
                        "Context *meta* <#C1>".to_string(),
                    )]),
                    MessageNode::RichText(vec![
                        RichTextNode::Paragraph(vec![RichInline::Text {
                            text: "Paragraph text".to_string(),
                            style: RichInlineStyle::default(),
                        }]),
                        RichTextNode::Quote(vec![RichInline::Text {
                            text: "Quoted rich line".to_string(),
                            style: RichInlineStyle::default(),
                        }]),
                        RichTextNode::List {
                            ordered: true,
                            items: vec![vec![RichInline::Text {
                                text: "First item".to_string(),
                                style: RichInlineStyle::default(),
                            }]],
                        },
                    ]),
                    MessageNode::Attachment(std::boxed::Box::new(MessageAttachment {
                        color: Some("#2eb67d".to_string()),
                        pretext: Some("Attachment *pretext*".to_string()),
                        author: None,
                        title: None,
                        text: Some("Attachment _body_".to_string()),
                        fallback: None,
                        fields: vec![MessageField {
                            title: Some("Env".to_string()),
                            value: Some("*Prod* :shipit:".to_string()),
                            short: true,
                        }],
                        image: None,
                        actions: Vec::new(),
                        footer: Some("Footer <https://example.com|docs> :shipit:".to_string()),
                        footer_icon: None,
                    })),
                ],
                None,
            );

            let sys_msg = SlackMessage {
                ts: "1700000005.000100".to_string(),
                user: Some("U123".to_string()),
                subtype: Some("channel_topic".to_string()),
                text: Some("<@U123> set topic to *Ship* :shipit:".to_string()),
                ..Default::default()
            };

            let messages = vec![Arc::new(rich_doc_msg), Arc::new(sys_msg)];
            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(500, 600);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);

            let parses_before = total_markup_parses();
            view.set_messages(&messages, &ctx, None);
            pump(250);
            let first_parses = total_markup_parses() - parses_before;
            assert!(
                first_parses >= 8,
                "initial render parses all fragments, got {first_parses}"
            );

            // Force full widget rebuilds of both rows via refresh_message:
            // widgets rebuild, while TextModelCache serves every fragment with 0 parses.
            let before_widgets = bound_row_widgets(&view);
            assert_eq!(before_widgets.len(), 2);
            let parses_mid = total_markup_parses();
            for msg in &messages {
                view.refresh_message(&msg.ts);
            }
            pump(100);
            assert_eq!(
                rebound_rows(&view, &before_widgets).len(),
                2,
                "refresh_message must rebuild both row widgets"
            );
            assert_eq!(
                total_markup_parses() - parses_mid,
                0,
                "rebuilding document and system rows under unchanged markup stamp must parse zero times"
            );
            window.destroy();
        });
    }

    #[test]
    fn pooled_offscreen_animated_image_pauses_timer_until_mapped_again() {
        run_gtk_test(|| {
            clear_timeline_view_caches();
            decode::reset_texture_decoder_for_tests();
            let assets = AssetCacheTestDir::new("pooled-anim-pause");
            let gif_url = "https://files.slack.com/files-pri/T1-F1/anim.gif".to_string();
            let gif_path = assets.0.join("anim_gif_key.gif");
            std::fs::write(&gif_path, crate::animated_image::tests::ANIMATED_GIF)
                .expect("write animated gif");

            let mut ctx = test_context();
            ctx.image_assets.insert(gif_url.clone(), gif_path.clone());

            let mut messages = Vec::new();
            for suffix in [1001, 1000] {
                messages.push(Arc::new(SlackMessage {
                    ts: format!("170000{suffix}.000100"),
                    user: Some("U456".to_string()),
                    text: Some(format!("tail anchor {suffix}")),
                    ..Default::default()
                }));
            }
            let gif_msg = SlackMessage {
                ts: "1700000999.000100".to_string(),
                user: Some("U123".to_string()),
                text: Some("animated row".to_string()),
                files: Some(vec![SlackFile {
                    id: Some("F1".to_string()),
                    title: Some("anim.gif".to_string()),
                    mimetype: Some("image/gif".to_string()),
                    url_private: Some(gif_url),
                    ..Default::default()
                }]),
                ..Default::default()
            };
            messages.push(Arc::new(gif_msg));
            for i in (0..255).rev() {
                messages.push(Arc::new(SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some(if i % 2 == 0 { "U123" } else { "U456" }.to_string()),
                    text: Some(format!("filler row {i}\nsecond line")),
                    ..Default::default()
                }));
            }

            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 320);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_messages(&messages, &ctx, None);

            let vadj = view.scrolled_window.vadjustment();
            let find_player = || -> Option<crate::animated_image::AnimatedImage> {
                deferred_pictures(view.list_view.upcast_ref())
                    .into_iter()
                    .find_map(|(_, deferred)| {
                        deferred
                            .content()?
                            .downcast::<crate::animated_image::AnimatedImage>()
                            .ok()
                    })
            };
            pump_until(5000, || {
                let max_scroll = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                if max_scroll > vadj.value() + 1.0 {
                    vadj.set_value(max_scroll);
                }
                find_player().is_some_and(|p| p.mapped_viewers() >= 1)
            });
            let player = find_player().expect("animated player loaded");
            assert!(player.mapped_viewers() >= 1);
            assert!(player.has_active_timer());

            let newest_widget = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == "1700000999.000100").then_some(w))
                .expect("newest animated row bound");

            // Scroll to the oldest message so GtkListView recycles the bottom
            // tile and checks the GIF row into TimelineRowPool.
            let step = (vadj.page_size() * 0.85).max(100.0);
            while vadj.value() > vadj.lower() + 0.5 {
                let next = (vadj.value() - step).max(vadj.lower());
                vadj.set_value(next);
                pump(20);
                if newest_widget.parent().is_none() {
                    break;
                }
            }
            vadj.set_value(vadj.lower());
            pump_until(3000, || {
                newest_widget.parent().is_none() && player.mapped_viewers() == 0
            });
            pump(50);
            view.assert_pool_invariants();
            assert!(
                newest_widget.parent().is_none(),
                "GIF row should be detached in TimelineRowPool"
            );
            assert_eq!(player.mapped_viewers(), 0);
            assert!(
                !player.has_active_timer(),
                "unmapped pooled AnimatedImage must stop its frame timer"
            );

            let fires_while_pooled = crate::animated_image::TIMER_FIRES.with(Cell::get);
            let renders_while_pooled = crate::animated_image::FRAME_RENDERS.with(Cell::get);
            pump(350);
            assert_eq!(
                crate::animated_image::TIMER_FIRES.with(Cell::get),
                fires_while_pooled,
                "pooled offscreen animation must fire zero timer callbacks"
            );
            assert_eq!(
                crate::animated_image::FRAME_RENDERS.with(Cell::get),
                renders_while_pooled,
                "pooled offscreen animation must render zero frames"
            );

            // Scroll back to the bottom: the pooled row is reused (0 builds) and
            // the player's timer resumes immediately upon mapping.
            let builds_before = TIMELINE_MESSAGE_ROW_BUILDS.with(Cell::get);
            loop {
                let max_scroll = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                if vadj.value() >= max_scroll - 0.5 {
                    break;
                }
                let next = (vadj.value() + step).min(max_scroll);
                vadj.set_value(next);
                pump(20);
            }
            pump_until(3000, || {
                let max_scroll = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                vadj.set_value(max_scroll);
                player.mapped_viewers() >= 1
            });
            assert_eq!(
                TIMELINE_MESSAGE_ROW_BUILDS.with(Cell::get) - builds_before,
                0,
                "scrolling back to the GIF row must reuse the pooled widget"
            );
            assert!(player.has_active_timer());
            let fires_before_resume = crate::animated_image::TIMER_FIRES.with(Cell::get);
            pump_until(1500, || {
                crate::animated_image::TIMER_FIRES.with(Cell::get) > fires_before_resume
            });
            assert!(
                crate::animated_image::TIMER_FIRES.with(Cell::get) > fires_before_resume,
                "timer callbacks resume once mapped again"
            );
            window.destroy();
        });
    }

    #[test]
    fn refresh_message_rebuilds_disabled_controls_and_unbind_sanitizes_selection_and_popovers() {
        run_gtk_test(|| {
            let ctx = test_context();
            let action_msg =
                crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
                    "ts": "1700000900.000100",
                    "user": "U456",
                    "text": "Selectable message text <@U456>",
                    "blocks": [
                        {
                            "type": "section",
                            "text": {
                                "type": "mrkdwn",
                                "text": "Selectable message text <@U456>"
                            }
                        },
                        {
                            "type": "actions",
                            "block_id": "b1",
                            "elements": [
                                {
                                    "type": "button",
                                    "action_id": "approve",
                                    "text": { "type": "plain_text", "text": "Approve" },
                                    "value": "yes"
                                }
                            ]
                        }
                    ]
                }))
                .into_message()
                .expect("normalize action message");

            let mut messages = Vec::new();
            for suffix in [902, 901] {
                messages.push(Arc::new(SlackMessage {
                    ts: format!("1700000{suffix}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("tail anchor {suffix}")),
                    ..Default::default()
                }));
            }
            messages.push(Arc::new(action_msg));
            for i in (0..8).rev() {
                messages.push(Arc::new(SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("spacer {i}")),
                    ..Default::default()
                }));
            }

            let view = NativeTimelineView::new();
            view.set_on_action(|_| {});
            let window = gtk::Window::new();
            window.set_default_size(400, 360);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_messages(&messages, &ctx, None);
            pump(200);

            let find_approve_button = |root: &Widget| -> Option<Button> {
                let mut stack = vec![root.clone()];
                while let Some(w) = stack.pop() {
                    if let Some(btn) = w.downcast_ref::<Button>() {
                        if btn.label().as_deref() == Some("Approve") {
                            return Some(btn.clone());
                        }
                    }
                    let mut c = w.first_child();
                    while let Some(cur) = c {
                        c = cur.next_sibling();
                        stack.push(cur);
                    }
                }
                None
            };

            let row_widget = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == "1700000900.000100").then_some(w))
                .expect("action row bound");
            let approve = find_approve_button(&row_widget).expect("Approve button");
            assert!(approve.is_sensitive());
            approve.emit_clicked();
            pump(50);
            assert!(!approve.is_sensitive(), "clicking action disables button");

            // refresh_message evicts/marks dirty and rebuilds the row with an enabled button.
            view.refresh_message("1700000900.000100");
            pump(50);
            let rebuilt_row = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == "1700000900.000100").then_some(w))
                .expect("rebuilt action row");
            assert_ne!(rebuilt_row, row_widget);
            let rebuilt_approve = find_approve_button(&rebuilt_row).expect("rebuilt Approve");
            assert!(rebuilt_approve.is_sensitive());

            // Focus and select text on a selectable label and open a mention
            // popover, then unbind the row into TimelineRowPool via store removal.
            let selectable_label = {
                let mut found = None;
                let mut stack = vec![rebuilt_row.clone()];
                while let Some(w) = stack.pop() {
                    if let Some(lbl) = w.downcast_ref::<Label>() {
                        if lbl.is_selectable() && lbl.text().contains("Selectable") {
                            found = Some(lbl.clone());
                            break;
                        }
                    }
                    let mut c = w.first_child();
                    while let Some(cur) = c {
                        c = cur.next_sibling();
                        stack.push(cur);
                    }
                }
                found.expect("selectable label")
            };
            selectable_label.grab_focus();
            selectable_label.select_region(0, 5);
            assert!(selectable_label.selection_bounds().is_some());
            let popover = crate::author_menu::user_mention_popover(
                &selectable_label,
                "U456",
                &ctx,
                Rc::new(|_| {}),
                None,
            )
            .expect("mention popover");
            popover.set_autohide(false);
            popover.popup();
            pump(30);
            assert!(popover.parent().is_some());
            assert!(selectable_label.selection_bounds().is_some());

            let action_idx = (0..view.store.n_items())
                .find(|&idx| {
                    view.store
                        .item(idx)
                        .and_downcast::<TimelineMessageObject>()
                        .is_some_and(|o| {
                            !o.is_day_separator() && o.message().ts == "1700000900.000100"
                        })
                })
                .expect("action item index");
            let removed_obj = view
                .store
                .item(action_idx)
                .and_downcast::<TimelineMessageObject>()
                .expect("action item object");
            view.store.remove(action_idx);
            pump_until(1000, || rebuilt_row.parent().is_none());
            pump(50);
            view.assert_pool_invariants();
            assert!(
                rebuilt_row.parent().is_none(),
                "action row should be unbound into TimelineRowPool"
            );
            assert!(view.pooled_row_counts().0 >= 1);
            assert!(
                selectable_label.selection_bounds().is_none(),
                "unbinding into pool must clear active Label text selection"
            );
            assert!(
                popover.parent().is_none(),
                "unbinding into pool must popdown and unparent transient mention popovers"
            );

            // Re-inserting the item checks the sanitized row back out of the pool with 0 builds.
            let builds_before = TIMELINE_MESSAGE_ROW_BUILDS.with(Cell::get);
            view.store.insert(action_idx, &removed_obj);
            pump(80);
            view.assert_pool_invariants();
            assert_eq!(
                TIMELINE_MESSAGE_ROW_BUILDS.with(Cell::get) - builds_before,
                0,
                "re-binding the sanitized row from TimelineRowPool must build zero widgets"
            );
            window.destroy();
        });
    }

    #[test]
    fn unmapped_code_block_skips_sourceview_build_until_mapped_again() {
        run_gtk_test(|| {
            let block =
                build_code_block_widget("fn hello() {\n    println!(\"hi\");\n}", Some("rs"));
            let window = gtk::Window::new();
            window.set_child(Some(&block));
            window.present();
            window.set_child(None::<&Widget>);
            let builds_before = CODE_VIEW_BUILDS.with(Cell::get);
            pump(100);
            assert_eq!(
                CODE_VIEW_BUILDS.with(Cell::get) - builds_before,
                0,
                "unmapping before idle must skip building sourceview5::View"
            );

            window.set_child(Some(&block));
            pump_until(1000, || CODE_VIEW_BUILDS.with(Cell::get) > builds_before);
            assert_eq!(CODE_VIEW_BUILDS.with(Cell::get) - builds_before, 1);
            window.destroy();
        });
    }

    #[test]
    fn unbind_into_row_pool_preserves_gtk_context_menus_and_unparents_transient_popovers() {
        run_gtk_test(|| {
            let ctx = test_context();
            let target_ts = "1700000900.000100";
            let messages = vec![
                Arc::new(SlackMessage {
                    ts: "1700000902.000100".to_string(),
                    user: Some("U123".to_string()),
                    text: Some("tail anchor 2".to_string()),
                    ..Default::default()
                }),
                Arc::new(SlackMessage {
                    ts: "1700000901.000100".to_string(),
                    user: Some("U123".to_string()),
                    text: Some("tail anchor 1".to_string()),
                    ..Default::default()
                }),
                Arc::new(SlackMessage {
                    ts: target_ts.to_string(),
                    user: Some("U456".to_string()),
                    text: Some(
                        "Context menu probe <@U456>\n```rs\nlet answer = 42;\n```".to_string(),
                    ),
                    ..Default::default()
                }),
                Arc::new(SlackMessage {
                    ts: "1700000000.000100".to_string(),
                    user: Some("U123".to_string()),
                    text: Some("head anchor".to_string()),
                    ..Default::default()
                }),
            ];

            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(420, 380);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_messages(&messages, &ctx, None);
            pump_until(1500, || {
                bound_row_widgets(&view).iter().any(|(ts, w)| {
                    ts == target_ts
                        && find_descendant(w, &|d| d.downcast_ref::<gtk::TextView>().is_some())
                            .is_some()
                })
            });
            pump(40);

            let row_widget = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == target_ts).then_some(w))
                .expect("target row bound");

            let selectable_label = {
                let mut found = None;
                let mut stack = vec![row_widget.clone()];
                while let Some(w) = stack.pop() {
                    if let Some(lbl) = w.downcast_ref::<Label>() {
                        if lbl.is_selectable() && lbl.text().contains("Context menu probe") {
                            found = Some(lbl.clone());
                            break;
                        }
                    }
                    let mut c = w.first_child();
                    while let Some(cur) = c {
                        c = cur.next_sibling();
                        stack.push(cur);
                    }
                }
                found.expect("selectable body label")
            };
            let code_text_view = find_descendant(&row_widget, &|d| {
                d.downcast_ref::<gtk::TextView>().is_some()
            })
            .and_downcast::<gtk::TextView>()
            .expect("upgraded code TextView");

            let direct_popovers = |host: &Widget| -> Vec<gtk::Popover> {
                let mut out = Vec::new();
                let mut child = host.first_child();
                while let Some(cur) = child {
                    child = cur.next_sibling();
                    if let Ok(pop) = cur.downcast::<gtk::Popover>() {
                        out.push(pop);
                    }
                }
                out
            };

            // Trigger GTK's lazy internal `priv.popup_menu` on both Label and TextView,
            // then switch autohide off so both built-in menus and Conduit's transient
            // popover can remain open simultaneously without an X11 grab blocking layout.
            pump_until(1000, || {
                selectable_label.is_mapped() && code_text_view.is_mapped()
            });

            selectable_label
                .activate_action("menu.popup", None)
                .expect("activate Label menu.popup");
            pump(30);
            let label_builtin_menu = direct_popovers(selectable_label.upcast_ref())
                .into_iter()
                .find(|p| !p.has_css_class(crate::author_menu::TRANSIENT_POPOVER_CLASS))
                .expect("Label built-in GtkPopoverMenu created");
            label_builtin_menu.popdown();
            pump(20);
            label_builtin_menu.set_autohide(false);
            label_builtin_menu.popup();

            // Attach and open Conduit's transient mention popover on the same label.
            let transient_popover = crate::author_menu::user_mention_popover(
                &selectable_label,
                "U456",
                &ctx,
                Rc::new(|_| {}),
                None,
            )
            .expect("transient mention popover");
            assert!(transient_popover.has_css_class(crate::author_menu::TRANSIENT_POPOVER_CLASS));
            transient_popover.set_autohide(false);
            transient_popover.popup();

            // Open TextView's built-in context menu so `priv.popup_menu` is populated
            // on both Label and TextView before the row unbinds into TimelineRowPool.
            code_text_view
                .activate_action("menu.popup", None)
                .expect("activate TextView menu.popup");
            pump(30);
            let textview_builtin_menu = direct_popovers(code_text_view.upcast_ref())
                .into_iter()
                .find(|p| !p.has_css_class(crate::author_menu::TRANSIENT_POPOVER_CLASS))
                .expect("TextView built-in GtkPopoverMenu created");
            assert!(label_builtin_menu.is_visible());
            assert!(textview_builtin_menu.is_visible());
            assert!(textview_builtin_menu.parent().is_some());
            assert!(transient_popover.is_visible());
            assert!(transient_popover.parent().is_some());

            // Release the modal context-menu grab and park focus so GtkListView does not
            // pin the focused tile across store removal.
            textview_builtin_menu.popdown();
            gtk::prelude::GtkWindowExt::set_focus(&window, None::<&Widget>);
            let target_idx = (0..view.store.n_items())
                .find(|&idx| {
                    view.store
                        .item(idx)
                        .and_downcast::<TimelineMessageObject>()
                        .is_some_and(|o| !o.is_day_separator() && o.message().ts == target_ts)
                })
                .expect("target index");
            let removed_obj = view
                .store
                .item(target_idx)
                .and_downcast::<TimelineMessageObject>()
                .expect("removed object");
            view.store.remove(target_idx);
            pump_until(1000, || row_widget.parent().is_none());
            pump(40);
            assert!(
                row_widget.parent().is_none(),
                "target row must be unbound into TimelineRowPool"
            );
            view.assert_pool_invariants();

            // Transient popover is unparented; Label keeps `priv.popup_menu`
            // parented until dispose while TextView clears its own `priv.popup_menu`
            // cleanly during unmap once `sanitize_row_widget` leaves it alone.
            assert!(
                transient_popover.parent().is_none(),
                "Conduit transient popover must be unparented on unbind"
            );
            assert!(
                !label_builtin_menu.is_visible() && label_builtin_menu.parent().is_some(),
                "Label built-in context menu must be popped down without unparenting"
            );
            assert!(
                !textview_builtin_menu.is_visible(),
                "TextView built-in context menu must be popped down cleanly"
            );

            // Re-insert from pool (zero widget builds) and open built-in menus a second time.
            let builds_before = TIMELINE_MESSAGE_ROW_BUILDS.with(Cell::get);
            view.store.insert(target_idx, &removed_obj);
            pump_until(1000, || {
                selectable_label.is_mapped() && code_text_view.is_mapped()
            });
            pump(30);
            assert_eq!(
                TIMELINE_MESSAGE_ROW_BUILDS.with(Cell::get) - builds_before,
                0
            );
            selectable_label
                .activate_action("menu.popup", None)
                .expect("second Label menu.popup after pool reuse");
            pump(30);
            assert!(label_builtin_menu.parent().is_some());
            label_builtin_menu.popdown();
            code_text_view
                .activate_action("menu.popup", None)
                .expect("second TextView menu.popup after pool reuse");
            pump(30);
            let second_textview_menu = direct_popovers(code_text_view.upcast_ref())
                .into_iter()
                .find(|p| !p.has_css_class(crate::author_menu::TRANSIENT_POPOVER_CLASS))
                .expect("second TextView built-in GtkPopoverMenu");
            assert!(second_textview_menu.is_visible());
            // Replace the bound row while TextView's built-in context menu is actively open.
            view.refresh_message(target_ts);
            pump(30);
            assert!(!second_textview_menu.is_visible());

            window.destroy();
            pump(40);
        });
    }

    #[test]
    fn shared_existing_animated_image_player_pauses_when_all_viewers_unmap_and_resumes_on_remap() {
        run_gtk_test(|| {
            clear_timeline_view_caches();
            decode::reset_texture_decoder_for_tests();
            let assets = AssetCacheTestDir::new("shared-existing-anim");
            let gif_url = "https://files.slack.com/files-pri/T1-FSHARED/shared.gif".to_string();
            let gif_path = assets.0.join("shared_anim.gif");
            std::fs::write(&gif_path, crate::animated_image::tests::ANIMATED_GIF)
                .expect("write animated gif");

            let mut ctx = test_context();
            ctx.image_assets.insert(gif_url.clone(), gif_path);

            let make_gif_msg = |ts: &str, file_id: &str| {
                Arc::new(SlackMessage {
                    ts: ts.to_string(),
                    user: Some("U123".to_string()),
                    text: Some(format!("gif row {ts}")),
                    files: Some(vec![SlackFile {
                        id: Some(file_id.to_string()),
                        title: Some("shared.gif".to_string()),
                        mimetype: Some("image/gif".to_string()),
                        url_private: Some(gif_url.clone()),
                        ..Default::default()
                    }]),
                    ..Default::default()
                })
            };

            let ts_a = "1700000998.000100";
            let ts_b = "1700000999.000100";
            let tail_2 = Arc::new(SlackMessage {
                ts: "1700001002.000100".to_string(),
                user: Some("U456".to_string()),
                text: Some("tail 2".to_string()),
                ..Default::default()
            });
            let tail_1 = Arc::new(SlackMessage {
                ts: "1700001001.000100".to_string(),
                user: Some("U456".to_string()),
                text: Some("tail 1".to_string()),
                ..Default::default()
            });
            let head_anchor = Arc::new(SlackMessage {
                ts: "1700000000.000100".to_string(),
                user: Some("U456".to_string()),
                text: Some("head anchor".to_string()),
                ..Default::default()
            });

            let msg_a = make_gif_msg(ts_a, "FA");
            let initial = vec![
                tail_2.clone(),
                tail_1.clone(),
                msg_a.clone(),
                head_anchor.clone(),
            ];

            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(420, 420);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_messages(&initial, &ctx, None);

            let find_players = || -> Vec<crate::animated_image::AnimatedImage> {
                deferred_pictures(view.list_view.upcast_ref())
                    .into_iter()
                    .filter_map(|(_, deferred)| {
                        deferred
                            .content()?
                            .downcast::<crate::animated_image::AnimatedImage>()
                            .ok()
                    })
                    .collect()
            };
            pump_until(5000, || {
                find_players()
                    .first()
                    .is_some_and(|p| p.mapped_viewers() == 1)
            });
            let player = find_players().into_iter().next().expect("first player");
            assert_eq!(player.mapped_viewers(), 1);
            assert!(player.has_active_timer());

            // Now splice a second row referencing the SAME already-decoded GIF so
            // `load_animated_or_static_picture` takes the synchronous `existing_player` branch.
            let msg_b = make_gif_msg(ts_b, "FB");
            let with_second = vec![tail_2, tail_1, msg_b, msg_a, head_anchor];
            view.set_messages(&with_second, &ctx, None);
            pump_until(2000, || player.mapped_viewers() == 2);
            let players = find_players();
            assert_eq!(players.len(), 2);
            assert_eq!(players[0], players[1], "both rows share one AnimatedImage");
            assert_eq!(player.mapped_viewers(), 2);
            assert!(player.has_active_timer());

            let find_idx = |target: &str| {
                (0..view.store.n_items())
                    .find(|&idx| {
                        view.store
                            .item(idx)
                            .and_downcast::<TimelineMessageObject>()
                            .is_some_and(|o| !o.is_day_separator() && o.message().ts == target)
                    })
                    .expect("message index")
            };

            // Unbind first GIF row into TimelineRowPool: second row keeps timer alive.
            let idx_a = find_idx(ts_a);
            view.store.remove(idx_a);
            pump_until(1500, || player.mapped_viewers() == 1);
            assert_eq!(player.mapped_viewers(), 1);
            assert!(
                player.has_active_timer(),
                "timer stays active while second viewer remains mapped"
            );

            // Unbind second (existing_player) GIF row into TimelineRowPool: 0 viewers -> timer stops.
            let idx_b = find_idx(ts_b);
            let obj_b = view
                .store
                .item(idx_b)
                .and_downcast::<TimelineMessageObject>()
                .expect("row B object");
            view.store.remove(idx_b);
            pump_until(1500, || player.mapped_viewers() == 0);
            pump(40);
            view.assert_pool_invariants();
            assert_eq!(player.mapped_viewers(), 0);
            assert!(!player.has_active_timer());

            let fires_paused = crate::animated_image::TIMER_FIRES.with(Cell::get);
            pump(350);
            assert_eq!(
                crate::animated_image::TIMER_FIRES.with(Cell::get),
                fires_paused,
                "shared player must fire zero timer callbacks when all viewers unmap"
            );

            // Re-insert second row from pool (0 builds): timer resumes immediately.
            let builds_before = TIMELINE_MESSAGE_ROW_BUILDS.with(Cell::get);
            view.store.insert(idx_b, &obj_b);
            pump_until(1500, || player.mapped_viewers() == 1);
            assert_eq!(
                TIMELINE_MESSAGE_ROW_BUILDS.with(Cell::get) - builds_before,
                0
            );
            assert!(player.has_active_timer());
            let fires_before_resume = crate::animated_image::TIMER_FIRES.with(Cell::get);
            pump_until(1500, || {
                crate::animated_image::TIMER_FIRES.with(Cell::get) > fires_before_resume
            });
            window.destroy();
        });
    }

    #[test]
    fn clicking_cached_control_with_no_action_never_pools_disabled_button() {
        run_gtk_test(|| {
            let ctx = test_context();
            let target_ts = "1700000900.000100";
            let fresh_msg =
                crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
                    "ts": target_ts,
                    "user": "U456",
                    "text": "Cached action message",
                    "blocks": [{
                        "type": "actions",
                        "block_id": "b1",
                        "elements": [{
                            "type": "button",
                            "action_id": "approve",
                            "text": { "type": "plain_text", "text": "Approve" },
                            "value": "v1"
                        }]
                    }]
                }))
                .into_message()
                .expect("normalize wire message");
            // Round-trip through JSON to reproduce SQLite-cached messages where
            // `MessageControl.key` is preserved while `#[serde(skip)] action` is `None`.
            let cached_msg: SlackMessage = serde_json::from_str(
                &serde_json::to_string(&fresh_msg).expect("serialize message"),
            )
            .expect("deserialize cached message");

            let messages = vec![
                Arc::new(SlackMessage {
                    ts: "1700000902.000100".to_string(),
                    user: Some("U123".to_string()),
                    text: Some("tail 2".to_string()),
                    ..Default::default()
                }),
                Arc::new(SlackMessage {
                    ts: "1700000901.000100".to_string(),
                    user: Some("U123".to_string()),
                    text: Some("tail 1".to_string()),
                    ..Default::default()
                }),
                Arc::new(cached_msg.clone()),
                Arc::new(SlackMessage {
                    ts: "1700000000.000100".to_string(),
                    user: Some("U123".to_string()),
                    text: Some("head".to_string()),
                    ..Default::default()
                }),
            ];

            let find_approve = |view: &NativeTimelineView| -> Button {
                let row = bound_row_widgets(view)
                    .into_iter()
                    .find_map(|(ts, w)| (ts == target_ts).then_some(w))
                    .expect("bound target row");
                let mut stack = vec![row];
                while let Some(w) = stack.pop() {
                    if let Some(btn) = w.downcast_ref::<Button>() {
                        if btn.label().as_deref() == Some("Approve") {
                            return btn.clone();
                        }
                    }
                    let mut c = w.first_child();
                    while let Some(cur) = c {
                        c = cur.next_sibling();
                        stack.push(cur);
                    }
                }
                panic!("Approve button not found");
            };

            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 340);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_messages(&messages, &ctx, None);
            pump(120);

            // Case 1: even if on_action is a no-op and the row unbinds immediately after
            // click, cb_author marked the bound row dirty so it is NOT pooled disabled.
            let dispatched = Rc::new(Cell::new(0usize));
            {
                let dispatched = dispatched.clone();
                view.set_on_action(move |action| {
                    if matches!(action, TimelineAction::ExecuteControlAction { .. }) {
                        dispatched.set(dispatched.get() + 1);
                    }
                });
            }
            let approve = find_approve(&view);
            assert!(approve.is_sensitive());
            approve.emit_clicked();
            assert!(!approve.is_sensitive());

            let idx = (0..view.store.n_items())
                .find(|&i| {
                    view.store
                        .item(i)
                        .and_downcast::<TimelineMessageObject>()
                        .is_some_and(|o| !o.is_day_separator() && o.message().ts == target_ts)
                })
                .expect("row index");
            let obj = view
                .store
                .item(idx)
                .and_downcast::<TimelineMessageObject>()
                .expect("row object");
            view.store.remove(idx);
            pump(60);
            assert_eq!(dispatched.get(), 1);
            assert_eq!(
                view.pooled_row_counts().0,
                0,
                "clicked control row must be marked dirty and never checked into TimelineRowPool"
            );

            view.store.insert(idx, &obj);
            pump(60);
            let rebound_approve = find_approve(&view);
            assert!(
                rebound_approve.is_sensitive(),
                "rebinding after unbind must rebuild the button enabled"
            );

            // Case 2: while remaining bound, `action == None` handler calling refresh_message
            // rebuilds the row in place with `button.is_sensitive() == true`.
            {
                let view_for_cb = view.clone();
                let cached_for_cb = cached_msg.clone();
                view.set_on_action(move |action| {
                    if let TimelineAction::ExecuteControlAction { ts, key } = action {
                        let has_action = cached_for_cb
                            .document
                            .control(key)
                            .and_then(|c| c.action())
                            .is_some();
                        assert!(!has_action, "SQLite-cached control has action == None");
                        view_for_cb.refresh_message(&ts);
                    }
                });
            }
            rebound_approve.emit_clicked();
            pump(60);
            assert!(
                find_approve(&view).is_sensitive(),
                "in-place refresh on action == None restores button sensitivity"
            );

            window.destroy();
        });
    }

    #[test]
    fn document_and_attachment_footer_custom_emoji_and_mentions_invalidate_row_pool() {
        run_gtk_test(|| {
            clear_timeline_view_caches();
            let assets = AssetCacheTestDir::new("doc-footer-invalidation");
            let emoji_url = "https://emoji.slack-edge.com/T1/shipit/footer_shipit.png".to_string();
            let emoji_path = assets.0.join("footer_shipit.png");
            save_test_image(&emoji_path, "png", 32, 32);
            crate::timeline::cache::forget_asset_miss(&emoji_url);

            let mut ctx = test_context();
            ctx.custom_emojis =
                Arc::new(HashMap::from([("shipit".to_string(), emoji_url.clone())]));

            let target_ts = "1700000900.000100";
            // Generic fallback carries neither `:shipit:` nor `<@U999>`.
            let doc_msg = Arc::new(
                crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
                    "ts": target_ts,
                    "user": "U123",
                    "text": "generic notification fallback",
                    "blocks": [{
                        "type": "section",
                        "text": { "type": "mrkdwn", "text": "Release summary" }
                    }],
                    "attachments": [{
                        "text": "Build #48 green",
                        "footer": "Approved by <@U999> :shipit:"
                    }]
                }))
                .into_message()
                .expect("normalize document + attachment message"),
            );

            let catalog = crate::emoji::EmojiCatalog::new(&ctx.custom_emojis);
            assert!(
                crate::rendering::message_uses_image_asset_matching(&doc_msg, &catalog, |url| {
                    url == emoji_url
                }),
                "message_uses_image_asset_matching must detect :shipit: inside MessageDocument/Attachment::footer"
            );

            let make_list = |doc: Arc<SlackMessage>| {
                vec![
                    Arc::new(SlackMessage {
                        ts: "1700000902.000100".to_string(),
                        user: Some("U123".to_string()),
                        text: Some("tail 2".to_string()),
                        ..Default::default()
                    }),
                    Arc::new(SlackMessage {
                        ts: "1700000901.000100".to_string(),
                        user: Some("U123".to_string()),
                        text: Some("tail 1".to_string()),
                        ..Default::default()
                    }),
                    doc,
                    Arc::new(SlackMessage {
                        ts: "1700000000.000100".to_string(),
                        user: Some("U123".to_string()),
                        text: Some("head".to_string()),
                        ..Default::default()
                    }),
                ]
            };
            let messages = make_list(doc_msg.clone());

            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(420, 380);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_messages(&messages, &ctx, None);
            pump(100);

            let collect_labels = |root: &Widget| -> String {
                let mut texts = Vec::new();
                let mut stack = vec![root.clone()];
                while let Some(w) = stack.pop() {
                    if let Some(lbl) = w.downcast_ref::<Label>() {
                        texts.push(lbl.text().to_string());
                    } else if let Some(tv) = w.downcast_ref::<gtk::TextView>() {
                        let buf = tv.buffer();
                        texts.push(
                            buf.text(&buf.start_iter(), &buf.end_iter(), false)
                                .to_string(),
                        );
                    }
                    let mut c = w.first_child();
                    while let Some(cur) = c {
                        c = cur.next_sibling();
                        stack.push(cur);
                    }
                }
                texts.join(" | ")
            };
            let count_pictures = |root: &Widget| -> usize {
                let mut count = 0;
                let mut stack = vec![root.clone()];
                while let Some(w) = stack.pop() {
                    if w.downcast_ref::<gtk::Picture>().is_some() {
                        count += 1;
                    }
                    let mut c = w.first_child();
                    while let Some(cur) = c {
                        c = cur.next_sibling();
                        stack.push(cur);
                    }
                }
                count
            };

            let initial_row = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == target_ts).then_some(w))
                .expect("initial bound doc row");
            assert!(collect_labels(&initial_row).contains("@U999"));
            assert_eq!(count_pictures(&initial_row), 0);

            // Unbind into TimelineRowPool, then deliver the custom emoji asset.
            let find_idx = || {
                (0..view.store.n_items())
                    .find(|&i| {
                        view.store
                            .item(i)
                            .and_downcast::<TimelineMessageObject>()
                            .is_some_and(|o| !o.is_day_separator() && o.message().ts == target_ts)
                    })
                    .expect("doc row index")
            };
            let idx = find_idx();
            let obj = view
                .store
                .item(idx)
                .and_downcast::<TimelineMessageObject>()
                .expect("doc row obj");
            view.store.remove(idx);
            pump(50);
            assert_eq!(view.pooled_row_counts().0, 1);

            crate::timeline::cache::forget_asset_miss(&emoji_url);
            ctx.image_assets.insert(emoji_url.clone(), emoji_path);
            let arrived_keys = HashSet::from([emoji_url]);
            view.update_image_assets(
                &ctx,
                Some(&arrived_keys),
                HashSet::from([target_ts.to_string()]),
            );
            assert_eq!(
                view.pooled_row_counts().0,
                0,
                "arriving custom emoji asset in attachment footer must evict pooled row"
            );

            view.store.insert(idx, &obj);
            pump(80);
            let row_with_emoji = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == target_ts).then_some(w))
                .expect("row after emoji arrival");
            assert!(
                count_pictures(&row_with_emoji) >= 1,
                "rebound attachment footer should render custom emoji Picture"
            );

            // Unbind into TimelineRowPool again, then rename U999 -> Grace Hopper.
            view.store.remove(idx);
            pump(50);
            assert_eq!(view.pooled_row_counts().0, 1);

            let mut names = (*ctx.user_names).clone();
            names.insert("U999".to_string(), "Grace Hopper".to_string());
            ctx.user_names = Arc::new(names);
            view.set_messages(&messages, &ctx, None);
            pump(80);
            let row_after_pooled_rename = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == target_ts).then_some(w))
                .expect("row after pooled rename");
            assert!(
                collect_labels(&row_after_pooled_rename).contains("@Grace Hopper"),
                "mention inside attachment.footer must invalidate pooled row on user rename"
            );

            // Rename U999 -> Ada Lovelace while bound and verify in-place rebind updates footer.
            let mut names2 = (*ctx.user_names).clone();
            names2.insert("U999".to_string(), "Ada Lovelace".to_string());
            ctx.user_names = Arc::new(names2);
            view.set_messages(&messages, &ctx, None);
            pump(80);
            let row_after_bound_rename = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == target_ts).then_some(w))
                .expect("row after bound rename");
            assert!(
                collect_labels(&row_after_bound_rename).contains("@Ada Lovelace"),
                "mention inside attachment.footer must rebind bound row on user rename"
            );

            window.destroy();
        });
    }

    #[test]
    fn broadcast_reply_root_preview_updates_bound_and_pooled_rows_on_root_mention_rename() {
        run_gtk_test(|| {
            let mut ctx = test_context();
            let root_ts = "1700000100.000100";
            let pooled_reply_ts = "1700000105.000100";
            let bound_reply_ts = "1700000950.000100";

            let mut messages = Vec::new();
            for suffix in [952, 951] {
                messages.push(Arc::new(SlackMessage {
                    ts: format!("1700000{suffix}.000100"),
                    user: Some("U123".to_string()),
                    text: Some(format!("tail {suffix}")),
                    ..Default::default()
                }));
            }
            // Neither broadcast reply mentions U999 in its own text, so only
            // `changed_root_ts` + `invalidate_root_previews` can refresh them.
            messages.push(Arc::new(SlackMessage {
                ts: bound_reply_ts.to_string(),
                user: Some("U456".to_string()),
                subtype: Some("thread_broadcast".to_string()),
                thread_ts: Some(root_ts.to_string()),
                text: Some("Newest broadcast status".to_string()),
                ..Default::default()
            }));
            for i in (110..365).rev() {
                messages.push(Arc::new(SlackMessage {
                    ts: format!("1700000{i:03}.000100"),
                    user: Some(if i % 2 == 0 { "U123" } else { "U456" }.to_string()),
                    text: Some(format!("filler {i}\nline two")),
                    ..Default::default()
                }));
            }
            messages.push(Arc::new(SlackMessage {
                ts: pooled_reply_ts.to_string(),
                user: Some("U456".to_string()),
                subtype: Some("thread_broadcast".to_string()),
                thread_ts: Some(root_ts.to_string()),
                text: Some("Older broadcast status".to_string()),
                ..Default::default()
            }));
            messages.push(Arc::new(SlackMessage {
                ts: root_ts.to_string(),
                user: Some("U123".to_string()),
                text: Some("Deploy checklist with <@U999>".to_string()),
                reply_count: Some(2),
                ..Default::default()
            }));
            messages.push(Arc::new(SlackMessage {
                ts: "1700000001.000100".to_string(),
                user: Some("U123".to_string()),
                text: Some("oldest sentinel".to_string()),
                ..Default::default()
            }));

            let button_labels = |root: &Widget| -> Vec<String> {
                let mut out = Vec::new();
                let mut stack = vec![root.clone()];
                while let Some(w) = stack.pop() {
                    if let Some(btn) = w.downcast_ref::<Button>() {
                        if let Some(lbl) = btn.label() {
                            out.push(lbl.to_string());
                        }
                    }
                    let mut c = w.first_child();
                    while let Some(cur) = c {
                        c = cur.next_sibling();
                        stack.push(cur);
                    }
                }
                out
            };

            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(420, 320);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_messages(&messages, &ctx, None);

            let vadj = view.scrolled_window.vadjustment();
            pump_until(3000, || {
                let max_scroll = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                vadj.set_value(max_scroll);
                bound_row_widgets(&view)
                    .iter()
                    .any(|(ts, _)| ts == bound_reply_ts)
            });
            pump(60);

            let initial_bound = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == bound_reply_ts).then_some(w))
                .expect("bound broadcast reply");
            assert!(
                button_labels(&initial_bound)
                    .iter()
                    .any(|l| l.contains("Deploy checklist with @U999")),
                "initial root preview should show unresolved @U999"
            );

            // Scroll up to bind `pooled_reply_ts`, then back down to bottom so
            // `pooled_reply_ts` is checked into `TimelineRowPool` while `bound_reply_ts` is bound.
            vadj.set_value(vadj.lower());
            pump_until(3000, || {
                vadj.set_value(vadj.lower());
                bound_row_widgets(&view)
                    .iter()
                    .any(|(ts, _)| ts == pooled_reply_ts)
            });
            let pooled_widget_before = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == pooled_reply_ts).then_some(w))
                .expect("older broadcast reply bound at top");
            assert!(button_labels(&pooled_widget_before)
                .iter()
                .any(|l| l.contains("Deploy checklist with @U999")));

            let step = (vadj.page_size() * 0.85).max(100.0);
            loop {
                let max_scroll = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                if vadj.value() >= max_scroll - 0.5 && pooled_widget_before.parent().is_none() {
                    break;
                }
                let next = (vadj.value() + step).min(max_scroll);
                vadj.set_value(next);
                pump(20);
                let max_scroll = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                if vadj.value() >= max_scroll - 0.5 {
                    break;
                }
            }
            pump_until(3000, || pooled_widget_before.parent().is_none());
            pump(40);
            assert!(
                pooled_widget_before.parent().is_none(),
                "older broadcast reply should now sit in TimelineRowPool"
            );

            // Resolve U999 -> Grace in context and re-render.
            let mut names = (*ctx.user_names).clone();
            names.insert("U999".to_string(), "Grace".to_string());
            ctx.user_names = Arc::new(names);
            ctx.timeline_scroll = crate::message_markup::TimelineScrollBehavior::Preserve;
            view.set_messages(&messages, &ctx, None);
            pump(80);
            view.assert_pool_invariants();

            let updated_bound = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == bound_reply_ts).then_some(w))
                .expect("updated bound broadcast reply");
            assert!(
                button_labels(&updated_bound)
                    .iter()
                    .any(|l| l.contains("Deploy checklist with @Grace")),
                "bound broadcast reply must update root_preview when root mention is renamed"
            );

            // Scroll back to the top and verify the previously pooled broadcast reply
            // was invalidated and renders "@Grace" instead of stale "@U999".
            vadj.set_value(vadj.lower());
            pump_until(3000, || {
                vadj.set_value(vadj.lower());
                bound_row_widgets(&view)
                    .iter()
                    .any(|(ts, _)| ts == pooled_reply_ts)
            });
            pump(40);
            let updated_pooled = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == pooled_reply_ts).then_some(w))
                .expect("rebound older broadcast reply");
            assert!(
                button_labels(&updated_pooled)
                    .iter()
                    .any(|l| l.contains("Deploy checklist with @Grace")),
                "pooled broadcast reply must be invalidated and show updated @Grace preview"
            );

            window.destroy();
        });
    }

    #[test]
    fn duplicate_timestamps_and_separators_preserve_pool_invariants() {
        run_gtk_test(|| {
            let mut ctx = test_context();
            ctx.timeline_scroll = crate::message_markup::TimelineScrollBehavior::Preserve;
            let dup_day_a = "1700000000.000100";
            let dup_day_b = "1700100000.000100";

            // Adversarial list: duplicate message timestamps across two days, so
            // `build_store_items` also emits day separators sharing those timestamps.
            let mut messages = vec![
                Arc::new(SlackMessage {
                    ts: dup_day_b.to_string(),
                    user: Some("U123".to_string()),
                    text: Some("day B copy 1".to_string()),
                    ..Default::default()
                }),
                Arc::new(SlackMessage {
                    ts: dup_day_b.to_string(),
                    user: Some("U456".to_string()),
                    text: Some("day B copy 2".to_string()),
                    ..Default::default()
                }),
            ];
            for i in (1..120).rev() {
                messages.push(Arc::new(SlackMessage {
                    ts: format!("1700050{i:03}.000100"),
                    user: Some(if i % 2 == 0 { "U123" } else { "U456" }.to_string()),
                    text: Some(format!("mid filler {i}\nextra")),
                    ..Default::default()
                }));
            }
            messages.push(Arc::new(SlackMessage {
                ts: dup_day_a.to_string(),
                user: Some("U123".to_string()),
                text: Some("day A copy 1".to_string()),
                ..Default::default()
            }));
            messages.push(Arc::new(SlackMessage {
                ts: dup_day_a.to_string(),
                user: Some("U123".to_string()),
                text: Some("day A copy 1".to_string()),
                ..Default::default()
            }));

            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(400, 300);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_messages(&messages, &ctx, None);
            pump(120);
            view.assert_pool_invariants();

            let vadj = view.scrolled_window.vadjustment();
            let step = (vadj.page_size() * 0.8).max(80.0);
            while vadj.value() < (vadj.upper() - vadj.page_size()).max(vadj.lower()) - 0.5 {
                let max_scroll = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                vadj.set_value((vadj.value() + step).min(max_scroll));
                pump(20);
                view.assert_pool_invariants();
            }
            while vadj.value() > vadj.lower() + 0.5 {
                vadj.set_value((vadj.value() - step).max(vadj.lower()));
                pump(20);
                view.assert_pool_invariants();
            }

            // Splice out and re-insert duplicate items and separators directly.
            let mut narrowed = messages.clone();
            narrowed.remove(0);
            narrowed.pop();
            view.set_messages(&narrowed, &ctx, None);
            pump(80);
            view.assert_pool_invariants();

            view.set_messages(&messages, &ctx, None);
            pump(80);
            view.assert_pool_invariants();

            window.destroy();
        });
    }

    #[test]
    fn quote_card_renders_forwarded_files_distinct_collapse_keys_and_scoped_dedup() {
        run_gtk_test(|| {
            let assets = AssetCacheTestDir::new("forwarded-quote-files");
            let outer_preview = "https://files.slack.com/files-tmb/T1-FOUTER/outer_480.png";
            let quote_preview = "https://files.slack.com/files-tmb/T1-FQUOTE/quote_480.png";
            let quote_download =
                "https://files.slack.com/files-pri/T1-FPDF/download/architecture.pdf";

            let message = crate::slack_message_wire::normalize_cached_message(
                crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
                    "ts": "1710000030.000100",
                    "user": "U123",
                    "text": "FYI",
                    "files": [{
                        "id": "F_OUTER",
                        "name": "outer.png",
                        "title": "Outer Diagram",
                        "mimetype": "image/png",
                        "url_private_download": "https://files.slack.com/files-pri/T1-FOUTER/download/outer.png",
                        "thumb_480": outer_preview
                    }],
                    "attachments": [{
                        "is_share": true,
                        "author_name": "Bob",
                        "fallback": "[no preview available]",
                        "footer": "Shared from private channel",
                        "files": [
                            {
                                "id": "F_QUOTE_IMG",
                                "name": "quoted.png",
                                "title": "Quoted Screenshot",
                                "mimetype": "image/png",
                                "url_private_download": "https://files.slack.com/files-pri/T1-FQUOTE/download/quote.png",
                                "thumb_480": quote_preview
                            },
                            {
                                "id": "F_QUOTE_PDF",
                                "name": "architecture.pdf",
                                "title": "Architecture PDF",
                                "mimetype": "application/pdf",
                                "size": 3072,
                                "url_private_download": quote_download
                            }
                        ]
                    }]
                }))
                .into_message()
                .expect("forwarded message normalizes"),
            );

            let actions: Rc<RefCell<Vec<TimelineAction>>> = Rc::new(RefCell::new(Vec::new()));
            let actions_sink = actions.clone();
            let on_action: ActionHandler = Rc::new(move |action| {
                actions_sink.borrow_mut().push(action);
            });

            // 1. Before assets arrive: placeholder image icon + file card + download action.
            let mut ctx = test_context();
            let row_pending = build_timeline_message_widget(
                &message,
                &ctx,
                None,
                None,
                None,
                None,
                Some(&on_action),
                true,
            );
            let labels = label_texts(row_pending.upcast_ref());
            assert!(
                labels.iter().any(|text| text == "Architecture PDF"),
                "expected PDF title in quote card: {labels:?}"
            );
            assert!(
                labels.iter().any(|text| text == "3.0 KB"),
                "expected PDF size in quote card: {labels:?}"
            );
            assert!(
                !labels
                    .iter()
                    .any(|text| text.contains("[no preview available]")),
                "file-only forward must suppress Slack placeholder fallback: {labels:?}"
            );

            let quote_card = descendants(row_pending.upcast_ref())
                .into_iter()
                .find(|w| w.has_css_class("timeline-attachment"))
                .expect("quote card widget");
            let quote_descendants = descendants(&quote_card);
            assert!(
                quote_descendants
                    .iter()
                    .any(|w| w.has_css_class("file-card")),
                "quote card should contain the PDF file-card"
            );
            assert!(
                quote_descendants
                    .iter()
                    .any(|w| w.has_css_class("timeline-image-container")),
                "quote card should contain the quoted image container"
            );
            assert_eq!(
                quote_descendants
                    .iter()
                    .filter(|w| w.downcast_ref::<Picture>().is_some())
                    .count(),
                0,
                "pending quote image should render placeholder icon before asset lands"
            );

            let download_btn = quote_descendants
                .iter()
                .filter_map(|w| w.clone().downcast::<Button>().ok())
                .find(|btn| btn.tooltip_text().as_deref() == Some("Download file"))
                .expect("download button on quoted file-card");
            download_btn.emit_clicked();
            assert!(matches!(
                actions.borrow().as_slice(),
                [TimelineAction::DownloadFile { url, name }]
                    if url == quote_download && name == "architecture.pdf"
            ));

            // 2. Distinct collapsible media keys between outer "file:0" and quoted "quote:0:file:0".
            let toggles: Vec<ToggleButton> = descendants(row_pending.upcast_ref())
                .into_iter()
                .filter_map(|w| w.downcast::<ToggleButton>().ok())
                .filter(|btn| btn.tooltip_text().as_deref() == Some("Show or hide image"))
                .collect();
            assert_eq!(
                toggles.len(),
                2,
                "expected one toggle for quoted image and one for outer image"
            );
            toggles[0].set_active(false);
            assert!(is_media_collapsed(&message.ts, "quote:0:file:0"));
            assert!(!is_media_collapsed(&message.ts, "file:0"));
            set_media_collapsed(&message.ts, "quote:0:file:0", false);

            // 3. Once the quoted preview asset lands, Picture replaces the placeholder icon.
            let quote_path = assets.0.join("quote_480.png");
            save_test_image(&quote_path, "png", 80, 60);
            crate::timeline::cache::forget_asset_miss(quote_preview);
            ctx.image_assets
                .insert(quote_preview.to_string(), quote_path);

            let row_ready = build_timeline_message_widget(
                &message,
                &ctx,
                None,
                None,
                None,
                None,
                Some(&on_action),
                true,
            );
            let ready_quote_card = descendants(row_ready.upcast_ref())
                .into_iter()
                .find(|w| w.has_css_class("timeline-attachment"))
                .expect("quote card widget");
            assert_eq!(
                descendants(&ready_quote_card)
                    .iter()
                    .filter(|w| w.downcast_ref::<Picture>().is_some())
                    .count(),
                1,
                "resolved quote image should render a Picture inside the quote card"
            );

            // 4. Scoped deduplication: an Image block in quote.body suppresses the duplicate
            // quote file card without suppressing an outer file.
            let dedup_msg = crate::slack_message_wire::normalize_cached_message(
                crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
                    "ts": "1710000031.000100",
                    "user": "U123",
                    "files": [{
                        "id": "F_OUTER2",
                        "title": "Outer Photo",
                        "mimetype": "image/png",
                        "thumb_480": outer_preview
                    }],
                    "attachments": [{
                        "is_share": true,
                        "author_name": "Bob",
                        "blocks": [{
                            "type": "image",
                            "slack_file": { "id": "F_INLINE" },
                            "alt_text": "Inline Quoted Image"
                        }],
                        "files": [{
                            "id": "F_INLINE",
                            "title": "Inline Quoted Image",
                            "mimetype": "image/png",
                            "thumb_480": quote_preview
                        }]
                    }]
                }))
                .into_message()
                .expect("dedup message normalizes"),
            );
            let dedup_row =
                build_timeline_message_widget(&dedup_msg, &ctx, None, None, None, None, None, true);
            let dedup_quote_card = descendants(dedup_row.upcast_ref())
                .into_iter()
                .find(|w| w.has_css_class("timeline-attachment"))
                .expect("dedup quote card");
            assert!(
                !descendants(&dedup_quote_card)
                    .iter()
                    .any(|w| w.has_css_class("timeline-image-container")),
                "quote.body Image node must suppress duplicate render_files image container in quote"
            );
            assert_eq!(
                descendants(dedup_row.upcast_ref())
                    .iter()
                    .filter(|w| w.has_css_class("timeline-image-container"))
                    .count(),
                1,
                "outer file must still render its timeline-image-container"
            );
        });
    }

    #[test]
    fn quoted_video_and_gif_previews_cursor_guard_and_multi_quote_collapse_slots() {
        run_gtk_test(|| {
            clear_timeline_view_caches();
            let assets = AssetCacheTestDir::new("quoted-video-gif-slots");
            let poster_url = "https://files.slack.com/files-tmb/T1-FVID/poster.png";
            let motion_url = "https://files.slack.com/files-tmb/T1-FVID/motion.mp4";
            let mp4_only_url = "https://files.slack.com/files-tmb/T1-FVID2/only_motion.mp4";
            let gif_url = "https://files.slack.com/files-tmb/T1-FGIF/anim_480.gif";
            let gif_mp4_url = "https://files.slack.com/files-tmb/T1-FGIF/gif.mp4";

            let poster_path = assets.0.join("poster.png");
            save_test_image(&poster_path, "png", 120, 80);
            let motion_path = assets.0.join("motion.mp4");
            std::fs::write(&motion_path, b"not-a-raster-image").expect("write motion mp4");
            let mp4_only_path = assets.0.join("only_motion.mp4");
            std::fs::write(&mp4_only_path, b"not-a-raster-image").expect("write mp4 only");

            let mut ctx = test_context();
            ctx.image_assets.insert(poster_url.to_string(), poster_path);
            ctx.image_assets.insert(motion_url.to_string(), motion_path);
            ctx.image_assets
                .insert(mp4_only_url.to_string(), mp4_only_path);

            let media_msg = crate::slack_message_wire::normalize_cached_message(
                crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
                    "ts": "1710000040.000100",
                    "user": "U123",
                    "attachments": [
                        {
                            "is_share": true,
                            "author_name": "Alice",
                            "files": [{
                                "id": "F_VID_POSTER",
                                "title": "Clip With Poster",
                                "mimetype": "video/mp4",
                                "url_private_download": "https://files.slack.com/files-pri/T1-FVID/clip.mp4",
                                "url_static_preview": poster_url,
                                "thumb_video": motion_url
                            }]
                        },
                        {
                            "is_share": true,
                            "author_name": "Bob",
                            "files": [{
                                "id": "F_VID_MP4_ONLY",
                                "title": "Clip Motion Only",
                                "mimetype": "video/mp4",
                                "url_private_download": "https://files.slack.com/files-pri/T1-FVID2/clip2.mp4",
                                "thumb_video": mp4_only_url
                            }]
                        },
                        {
                            "is_share": true,
                            "author_name": "Carol",
                            "files": [{
                                "id": "F_GIF",
                                "title": "Reaction GIF",
                                "mimetype": "image/gif",
                                "url_private_download": "https://files.slack.com/files-pri/T1-FGIF/anim.gif",
                                "thumb_480_gif": gif_url,
                                "thumb_video": gif_mp4_url
                            }]
                        }
                    ]
                }))
                .into_message()
                .expect("media forward normalizes"),
            );

            // Without on_open_media: no pointer cursor on video or image containers.
            let row_inert =
                build_timeline_message_widget(&media_msg, &ctx, None, None, None, None, None, true);
            let quote_cards: Vec<Widget> = descendants(row_inert.upcast_ref())
                .into_iter()
                .filter(|w| w.has_css_class("timeline-attachment"))
                .collect();
            assert_eq!(quote_cards.len(), 3);

            // Quote 0: video with static PNG poster renders Picture inside .timeline-video-container.
            let q0_desc = descendants(&quote_cards[0]);
            let q0_video = q0_desc
                .iter()
                .find(|w| w.has_css_class("timeline-video-container"))
                .expect("video container for poster video");
            assert!(q0_video.cursor().is_none());
            assert_eq!(
                descendants(q0_video)
                    .iter()
                    .filter(|w| w.downcast_ref::<Picture>().is_some())
                    .count(),
                1,
                "video with url_static_preview PNG should decode poster into Picture"
            );

            // Quote 1: video with only .mp4 cached falls back to .card poster without Picture.
            let q1_desc = descendants(&quote_cards[1]);
            let q1_video = q1_desc
                .iter()
                .find(|w| w.has_css_class("timeline-video-container"))
                .expect("video container for mp4-only video");
            assert!(q1_video.cursor().is_none());
            assert_eq!(
                descendants(q1_video)
                    .iter()
                    .filter(|w| w.downcast_ref::<Picture>().is_some())
                    .count(),
                0,
                "cached .mp4 thumb_video must not be fed to deferred_texture_picture"
            );
            assert!(
                descendants(q1_video)
                    .iter()
                    .any(|w| w.has_css_class("card")),
                "mp4-only video should render fallback .card poster"
            );

            // Quote 2: GIF with thumb_video renders .timeline-image-container, never .timeline-video-container.
            let q2_desc = descendants(&quote_cards[2]);
            assert!(
                !q2_desc
                    .iter()
                    .any(|w| w.has_css_class("timeline-video-container")),
                "image/gif with thumb_video must not be classified as video"
            );
            let q2_image = q2_desc
                .iter()
                .find(|w| w.has_css_class("timeline-image-container"))
                .expect("image container for quoted gif");
            assert!(q2_image.cursor().is_none());

            // With on_open_media present: pointer cursor IS set on clickable containers.
            let on_open: OpenMediaCallback = Rc::new(|_| {});
            let row_interactive = build_timeline_message_widget(
                &media_msg,
                &ctx,
                Some(&on_open),
                None,
                None,
                None,
                None,
                true,
            );
            for w in descendants(row_interactive.upcast_ref()) {
                if w.has_css_class("timeline-video-container")
                    || w.has_css_class("timeline-image-container")
                {
                    assert!(
                        w.cursor().is_some(),
                        "interactive media container should set pointer cursor"
                    );
                }
            }

            // Multi-quote + document-image slot stability:
            // [Image("doc"), Quote(files: [img1, img2]), Quote(files: [img3])] + outer img4
            let img_file = |id: &str| crate::models::SlackFile {
                id: Some(id.to_string()),
                title: Some(format!("Img {id}")),
                mimetype: Some("image/png".to_string()),
                thumb_480: Some(format!("https://files.slack.com/{id}.png")),
                ..Default::default()
            };
            let multi_slot_msg = SlackMessage {
                ts: "1710000041.000100".to_string(),
                user: Some("U123".to_string()),
                files: Some(vec![img_file("OUTER")]),
                content_version: crate::rich_message::MESSAGE_CONTENT_VERSION,
                document: crate::rich_message::MessageDocument::new(
                    vec![
                        crate::rich_message::MessageNode::Image(
                            crate::rich_message::MessageImage::new(
                                Some("https://files.slack.com/doc_block.png".to_string()),
                                "Doc Block",
                                Some("Doc Block".to_string()),
                            ),
                        ),
                        crate::rich_message::MessageNode::Quote(std::boxed::Box::new(
                            crate::rich_message::MessageQuote {
                                author_name: Some("Q1".to_string()),
                                author_icon: None,
                                author_id: None,
                                channel_id: None,
                                message_ts: None,
                                thread_ts: None,
                                permalink_url: None,
                                footer: None,
                                is_reply: false,
                                body: Vec::new(),
                                files: vec![img_file("Q1_A"), img_file("Q1_B")],
                            },
                        )),
                        crate::rich_message::MessageNode::Quote(std::boxed::Box::new(
                            crate::rich_message::MessageQuote {
                                author_name: Some("Q2".to_string()),
                                author_icon: None,
                                author_id: None,
                                channel_id: None,
                                message_ts: None,
                                thread_ts: None,
                                permalink_url: None,
                                footer: None,
                                is_reply: false,
                                body: Vec::new(),
                                files: vec![img_file("Q2_A")],
                            },
                        )),
                    ],
                    None,
                ),
                ..Default::default()
            };
            let slot_row = build_timeline_message_widget(
                &multi_slot_msg,
                &ctx,
                None,
                None,
                None,
                None,
                None,
                true,
            );
            let slot_toggles: Vec<ToggleButton> = descendants(slot_row.upcast_ref())
                .into_iter()
                .filter_map(|w| w.downcast::<ToggleButton>().ok())
                .filter(|btn| btn.tooltip_text().as_deref() == Some("Show or hide image"))
                .collect();
            let expected_slots = [
                "document:0",
                "quote:1:file:0",
                "quote:1:file:1",
                "quote:2:file:0",
                "file:0",
            ];
            assert_eq!(slot_toggles.len(), expected_slots.len());
            for (toggle, expected_slot) in slot_toggles.iter().zip(expected_slots) {
                toggle.set_active(false);
                assert!(
                    is_media_collapsed(&multi_slot_msg.ts, expected_slot),
                    "expected slot {expected_slot} to be collapsed"
                );
                for other in expected_slots {
                    if other != expected_slot {
                        assert!(
                            !is_media_collapsed(&multi_slot_msg.ts, other),
                            "collapsing {expected_slot} must not affect {other}"
                        );
                    }
                }
                toggle.set_active(true);
            }
            clear_timeline_view_caches();
        });
    }

    #[test]
    fn native_timeline_view_updates_quoted_image_assets_and_invalidates_pooled_collapsed_media() {
        run_gtk_test(|| {
            clear_timeline_view_caches();
            let assets = AssetCacheTestDir::new("view-pool-quoted-media");
            let quote_preview = "https://files.slack.com/files-tmb/T1-FPOOL/quote_480.png";
            let target_ts = "1710000050.000100";

            let message = Arc::new(crate::slack_message_wire::normalize_cached_message(
                crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
                    "ts": target_ts,
                    "user": "U123",
                    "text": "Forwarded image",
                    "attachments": [{
                        "is_share": true,
                        "author_name": "Alice",
                        "files": [{
                            "id": "F_POOL_IMG",
                            "title": "Pooled Screenshot",
                            "mimetype": "image/png",
                            "url_private_download": "https://files.slack.com/files-pri/T1-FPOOL/quote.png",
                            "thumb_480": quote_preview
                        }]
                    }]
                }))
                .into_message()
                .expect("forwarded message normalizes"),
            ));

            let mut ctx = test_context();
            let messages = vec![message.clone()];

            let view = NativeTimelineView::new();
            let window = gtk::Window::new();
            window.set_default_size(420, 360);
            window.set_child(Some(view.widget()));
            present_and_wait_for_layout(&window);
            view.set_messages(&messages, &ctx, None);
            pump_until(2000, || {
                bound_row_widgets(&view)
                    .iter()
                    .any(|(ts, _)| ts == target_ts)
            });
            view.assert_pool_invariants();

            let find_quote_pictures = |view: &NativeTimelineView| -> usize {
                let row = bound_row_widgets(view)
                    .into_iter()
                    .find_map(|(ts, w)| (ts == target_ts).then_some(w))
                    .expect("bound row for target_ts");
                let quote_card = descendants(&row)
                    .into_iter()
                    .find(|w| w.has_css_class("timeline-attachment"))
                    .expect("quote card");
                descendants(&quote_card)
                    .iter()
                    .filter(|w| w.downcast_ref::<Picture>().is_some())
                    .count()
            };
            assert_eq!(
                find_quote_pictures(&view),
                0,
                "initial bound quote card should show placeholder before asset lands"
            );

            // Land the quoted preview image and notify NativeTimelineView via update_image_assets.
            let quote_path = assets.0.join("quote_480.png");
            save_test_image(&quote_path, "png", 96, 64);
            crate::timeline::cache::forget_asset_miss(quote_preview);
            ctx.image_assets
                .insert(quote_preview.to_string(), quote_path);
            let custom = HashMap::new();
            let catalog = crate::emoji::EmojiCatalog::new(&custom);
            assert!(crate::rendering::message_uses_image_asset(
                &message,
                &catalog,
                quote_preview
            ));
            let arrived = HashSet::from([quote_preview.to_string()]);
            view.update_image_assets(&ctx, Some(&arrived), HashSet::from([target_ts.to_string()]));
            pump_until(2000, || find_quote_pictures(&view) == 1);
            view.assert_pool_invariants();

            // Unbind row into TimelineRowPool, then toggle COLLAPSED_MEDIA (as if in ThreadPane).
            let idx = (0..view.store.n_items())
                .find(|&i| {
                    view.store
                        .item(i)
                        .and_downcast::<TimelineMessageObject>()
                        .is_some_and(|o| !o.is_day_separator() && o.message().ts == target_ts)
                })
                .expect("message store index");
            let obj = view
                .store
                .item(idx)
                .and_downcast::<TimelineMessageObject>()
                .expect("message object");
            view.store.remove(idx);
            pump(50);
            assert_eq!(view.pooled_row_counts().0, 1);
            view.assert_pool_invariants();

            set_media_collapsed(target_ts, "quote:0:file:0", true);
            let builds_before = timeline_row_builds();
            view.store.insert(idx, &obj);
            pump(80);
            view.assert_pool_invariants();
            assert_eq!(
                timeline_row_builds() - builds_before,
                1,
                "toggling COLLAPSED_MEDIA must invalidate stale pooled row on rebind"
            );

            let rebound_row = bound_row_widgets(&view)
                .into_iter()
                .find_map(|(ts, w)| (ts == target_ts).then_some(w))
                .expect("rebound row");
            let img_container = descendants(&rebound_row)
                .into_iter()
                .find(|w| w.has_css_class("timeline-image-container"))
                .expect("rebound quote image container");
            assert!(
                !img_container.is_visible(),
                "rebound row must reflect collapsed quote image state"
            );

            clear_timeline_view_caches();
            window.destroy();
        });
    }
}

#[test]
fn perf_guard_build_store_items_clones_zero_messages() {
    use crate::models::{count_slack_message_clones, SlackMessage};
    use crate::timeline::model::{build_store_items, store_splices};
    use std::sync::Arc;

    let msg1 = Arc::new(SlackMessage {
        ts: "123.456".to_string(),
        text: Some("first".to_string()),
        user: Some("U1".to_string()),
        ..Default::default()
    });
    let msg2 = Arc::new(SlackMessage {
        ts: "123.457".to_string(),
        text: Some("second".to_string()),
        user: Some("U1".to_string()),
        ..Default::default()
    });
    let msg3 = Arc::new(SlackMessage {
        ts: "86400000.000".to_string(), // next day
        text: Some("next day".to_string()),
        user: Some("U1".to_string()),
        ..Default::default()
    });

    let messages = vec![msg3.clone(), msg2.clone(), msg1.clone()]; // newest first

    let (clones, (items, _focus_index)) =
        count_slack_message_clones(|| build_store_items(&messages, None, None));
    assert_eq!(
        clones, 0,
        "build_store_items should perform 0 SlackMessage clones"
    );

    // test store_splices and adopt_message
    let msg2_edited = Arc::new(SlackMessage {
        ts: "123.457".to_string(),
        text: Some("second edited".to_string()),
        user: Some("U1".to_string()),
        ..Default::default()
    });
    let new_messages = vec![msg3.clone(), msg2_edited.clone(), msg1.clone()];

    let (clones, (new_items, _)) =
        count_slack_message_clones(|| build_store_items(&new_messages, None, None));
    assert_eq!(
        clones, 0,
        "build_store_items should perform 0 SlackMessage clones on rebuild"
    );

    let (clones, _) = count_slack_message_clones(|| store_splices(&items, &new_items));
    assert_eq!(
        clones, 0,
        "store_splices should perform 0 SlackMessage clones"
    );
}
