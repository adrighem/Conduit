use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use tiny_http::{Header, Response, Server};

use super::*;
use crate::canvas::{CanvasClock, CanvasPlan};
use crate::models::StoredToken;
use crate::runtime::RuntimeTaskLane;
use crate::runtime_mailbox::{OperationContext, RuntimeCommand, RuntimeOperation, RuntimeTarget};

const BODY: &str = r#"<div class="quip-canvas-content"><h1>Plan</h1></div>"#;

struct MockState {
    edit_timestamp: u64,
    info_error: Option<&'static str>,
    content_status: u16,
    body: Vec<u8>,
}

/// A mock Slack that serves `files.info` and the canvas download and counts
/// both.
struct MockSlack {
    address: std::net::SocketAddr,
    state: Arc<Mutex<MockState>>,
    info_calls: Arc<AtomicUsize>,
    download_calls: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl MockSlack {
    fn start() -> Self {
        let server = Server::http("127.0.0.1:0").expect("mock Slack server should bind");
        let address = server.server_addr().to_ip().expect("IP address");
        let state = Arc::new(Mutex::new(MockState {
            edit_timestamp: 100,
            info_error: None,
            content_status: 200,
            body: BODY.as_bytes().to_vec(),
        }));
        let info_calls = Arc::new(AtomicUsize::new(0));
        let download_calls = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let (state, info_calls, download_calls, stop) = (
                state.clone(),
                info_calls.clone(),
                download_calls.clone(),
                stop.clone(),
            );
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let Ok(Some(mut request)) = server.recv_timeout(Duration::from_millis(20))
                    else {
                        continue;
                    };
                    let mut ignored = String::new();
                    let _ = request.as_reader().read_to_string(&mut ignored);
                    let state = state.lock().unwrap();
                    let response = if request.url() == "/api/files.info" {
                        info_calls.fetch_add(1, Ordering::SeqCst);
                        let body = match state.info_error {
                            Some(code) => format!(r#"{{"ok":false,"error":"{code}"}}"#),
                            None => format!(
                                r#"{{"ok":true,"file":{{"id":"F1","title":"Plan","permalink":"https://example.slack.com/docs/F1","edit_timestamp":{},"url_private":"http://{address}/files/F1"}}}}"#,
                                state.edit_timestamp
                            ),
                        };
                        Response::from_data(body.into_bytes()).with_header(
                            Header::from_bytes("Content-Type", "application/json").unwrap(),
                        )
                    } else {
                        download_calls.fetch_add(1, Ordering::SeqCst);
                        Response::from_data(state.body.clone())
                            .with_status_code(state.content_status)
                            .with_header(Header::from_bytes("Content-Type", "text/html").unwrap())
                    };
                    drop(state);
                    let _ = request.respond(response);
                }
            })
        };
        Self {
            address,
            state,
            info_calls,
            download_calls,
            stop,
            worker: Some(worker),
        }
    }

    fn api(&self) -> SlackApi {
        let mut api = SlackApi::new(StoredToken {
            access_token: "xoxp-test-token".to_string(),
            token_type: None,
            scope: None,
            refresh_token: None,
            expires_in: None,
            expires_at: None,
            team_id: None,
            team_name: None,
            user_id: None,
            client_id: None,
            browser_cookie_d: None,
            user_agent: None,
        });
        api.api_base_url = format!("http://{}/api", self.address);
        api
    }

    fn calls(&self) -> (usize, usize) {
        (
            self.info_calls.load(Ordering::SeqCst),
            self.download_calls.load(Ordering::SeqCst),
        )
    }

    fn edit(&self, edit_timestamp: u64, body: &str) {
        let mut state = self.state.lock().unwrap();
        state.edit_timestamp = edit_timestamp;
        state.body = body.as_bytes().to_vec();
    }

    fn fail_info(&self, code: Option<&'static str>) {
        self.state.lock().unwrap().info_error = code;
    }

    fn serve(&self, status: u16, body: Vec<u8>) {
        let mut state = self.state.lock().unwrap();
        state.content_status = status;
        state.body = body;
    }
}

impl Drop for MockSlack {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// A clock that only moves when the test says so.
pub(super) struct FakeClock {
    base: Instant,
    offset_secs: Arc<AtomicU64>,
}

impl FakeClock {
    pub(super) fn new() -> Self {
        Self {
            base: Instant::now(),
            offset_secs: Arc::new(AtomicU64::new(0)),
        }
    }

    pub(super) fn loader(&self) -> CanvasLoader {
        let base = self.base;
        let offset = self.offset_secs.clone();
        let clock: CanvasClock =
            Arc::new(move || base + Duration::from_secs(offset.load(Ordering::SeqCst)));
        CanvasLoader::with_clock(16, clock)
    }

    pub(super) fn advance(&self, secs: u64) {
        self.offset_secs.fetch_add(secs, Ordering::SeqCst);
    }
}

pub(super) fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("test runtime should start")
        .block_on(future)
}

fn file_changed(file_id: &str) -> SocketModeEvent {
    SocketModeEvent::FileChanged {
        file_id: file_id.to_string(),
    }
}

#[test]
fn perf_guard_canvas_cache_hit_sends_no_slack_call() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let (loader, api) = (clock.loader(), slack.api());
    run(async {
        let first = loader.load(&api, "F1", false).await.unwrap();
        assert_eq!(slack.calls(), (1, 1));
        clock.advance(29);
        for _ in 0..3 {
            let hit = loader.load(&api, "F1", false).await.unwrap();
            assert!(Arc::ptr_eq(&first.document, &hit.document));
        }
    });
    assert_eq!(slack.calls(), (1, 1));
}

#[test]
fn first_load_fills_metadata_and_converts_the_html() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let snapshot = run(clock.loader().load(&slack.api(), "F1", false)).unwrap();
    assert_eq!(snapshot.title, "Plan");
    assert_eq!(
        snapshot.permalink.as_deref(),
        Some("https://example.slack.com/docs/F1")
    );
    assert_eq!(snapshot.edited, Some(100));
    assert_eq!(snapshot.document, Arc::new(convert(BODY)));
    assert!(!snapshot.document.is_empty());
}

#[test]
fn concurrent_loads_of_one_canvas_run_once() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let (loader, api) = (clock.loader(), slack.api());
    let (a, b, c) = run(async {
        futures_util::future::join3(
            loader.load(&api, "F1", false),
            loader.load(&api, "F1", false),
            loader.load(&api, "F1", true),
        )
        .await
    });
    let (a, b, c) = (a.unwrap(), b.unwrap(), c.unwrap());
    assert_eq!(slack.calls(), (1, 1));
    assert!(Arc::ptr_eq(&a.document, &b.document));
    assert!(Arc::ptr_eq(&a.document, &c.document));
    assert!(loader.gates.lock().unwrap().is_empty());
}

#[test]
fn stale_window_with_unchanged_edit_timestamp_skips_the_download() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let (loader, api) = (clock.loader(), slack.api());
    run(async {
        let first = loader.load(&api, "F1", false).await.unwrap();
        clock.advance(31);
        let second = loader.load(&api, "F1", false).await.unwrap();
        assert!(Arc::ptr_eq(&first.document, &second.document));
        assert_eq!(slack.calls(), (2, 1));
        // The check restarted the window.
        loader.load(&api, "F1", false).await.unwrap();
        assert_eq!(slack.calls(), (2, 1));
    });
}

#[test]
fn stale_window_with_a_new_edit_timestamp_downloads_again() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let (loader, api) = (clock.loader(), slack.api());
    run(async {
        let first = loader.load(&api, "F1", false).await.unwrap();
        slack.edit(
            101,
            r#"<div class="quip-canvas-content"><h2>New</h2></div>"#,
        );
        clock.advance(31);
        let second = loader.load(&api, "F1", false).await.unwrap();
        assert!(!Arc::ptr_eq(&first.document, &second.document));
        assert_eq!(second.edited, Some(101));
        assert_eq!(slack.calls(), (2, 2));
    });
}

#[test]
fn forced_load_refetches_inside_the_window() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let (loader, api) = (clock.loader(), slack.api());
    run(async {
        loader.load(&api, "F1", false).await.unwrap();
        clock.advance(1);
        loader.load(&api, "F1", true).await.unwrap();
    });
    assert_eq!(slack.calls(), (2, 2));
}

#[test]
fn file_change_marks_a_cached_canvas_stale_and_the_next_load_refetches() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let (loader, api) = (clock.loader(), slack.api());
    assert!(loader.observe_event(&file_changed("F1")).is_none());
    run(loader.load(&api, "F1", false)).unwrap();

    assert!(loader.observe_event(&file_changed("F-other")).is_none());
    assert!(loader
        .observe_event(&SocketModeEvent::RefreshConversations)
        .is_none());
    assert!(matches!(
        loader.observe_event(&file_changed("F1")),
        Some(RuntimeEventKind::CanvasStale { file_id }) if file_id == "F1"
    ));
    assert_eq!(slack.calls(), (1, 1));
    // Revalidated: the edit timestamp did not move, so no download.
    run(loader.load(&api, "F1", false)).unwrap();
    assert_eq!(slack.calls(), (2, 1));
    run(loader.load(&api, "F1", false)).unwrap();
    assert_eq!(slack.calls(), (2, 1));
    loader.observe_event(&file_changed("F1"));
    slack.edit(101, "<h2>New</h2>");
    let edited = run(loader.load(&api, "F1", false)).unwrap();
    assert_eq!(edited.edited, Some(101));
    assert_eq!(slack.calls(), (3, 2));
}

/// A source whose canvas is edited elsewhere while the load runs: the
/// realtime change arrives during `files.info` or during the download.
struct EditedMidLoad<'a> {
    loader: &'a CanvasLoader,
    during_download: bool,
    events: Mutex<Vec<Option<RuntimeEventKind>>>,
}

impl EditedMidLoad<'_> {
    fn change(&self) {
        let event = self.loader.observe_event(&file_changed("F1"));
        self.events.lock().unwrap().push(event);
    }
}

impl CanvasSource for EditedMidLoad<'_> {
    fn info(&self, _: &str) -> impl Future<Output = Result<CanvasInfo, CanvasError>> + Send {
        if !self.during_download {
            self.change();
        }
        std::future::ready(Ok(CanvasInfo {
            title: "Plan".to_string(),
            permalink: None,
            edited: Some(100),
            url_private: "https://files.slack.com/F1".to_string(),
        }))
    }

    fn download(&self, _: &str) -> impl Future<Output = Result<Vec<u8>, CanvasError>> + Send {
        if self.during_download {
            self.change();
        }
        std::future::ready(Ok(BODY.as_bytes().to_vec()))
    }
}

fn planned(loader: &CanvasLoader) -> CanvasPlan {
    let mut cache = loader.lock_cache();
    let now = cache.now();
    cache.plan("F1", false, now)
}

#[test]
fn change_during_a_first_load_is_reported_and_keeps_the_result_stale() {
    let loader = FakeClock::new().loader();
    let source = EditedMidLoad {
        loader: &loader,
        during_download: true,
        events: Mutex::default(),
    };
    run(loader.load(&source, "F1", false)).unwrap();
    assert!(matches!(
        source.events.lock().unwrap().as_slice(),
        [Some(RuntimeEventKind::CanvasStale { file_id })] if file_id == "F1"
    ));
    assert!(matches!(planned(&loader), CanvasPlan::Revalidate(_)));
}

#[test]
fn change_during_a_revalidation_is_not_lost() {
    let loader = FakeClock::new().loader();
    let source = EditedMidLoad {
        loader: &loader,
        during_download: true,
        events: Mutex::default(),
    };
    run(loader.load(&source, "F1", false)).unwrap();
    let source = EditedMidLoad {
        during_download: false,
        ..source
    };
    // The first load left the entry stale; this revalidation renews it,
    // but a change arrived while it ran.
    run(loader.load(&source, "F1", false)).unwrap();
    assert_eq!(source.events.lock().unwrap().len(), 2);
    assert!(matches!(planned(&loader), CanvasPlan::Revalidate(_)));
}

#[test]
fn hidden_canvas_is_no_access_and_leaves_the_cache() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let (loader, api) = (clock.loader(), slack.api());
    for code in ["not_visible", "file_not_found"] {
        slack.fail_info(Some(code));
        assert_eq!(
            run(loader.load(&api, "F1", false)).unwrap_err(),
            CanvasError::NoAccess,
            "{code}"
        );
    }
    slack.fail_info(None);
    run(loader.load(&api, "F1", false)).unwrap();
    slack.fail_info(Some("not_visible"));
    clock.advance(31);
    assert_eq!(
        run(loader.load(&api, "F1", false)).unwrap_err(),
        CanvasError::NoAccess
    );
    slack.fail_info(None);
    let before = slack.calls();
    run(loader.load(&api, "F1", false)).unwrap();
    assert_eq!(slack.calls(), (before.0 + 1, before.1 + 1));
}

#[test]
fn content_failures_map_to_typed_errors() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let (loader, api) = (clock.loader(), slack.api());
    slack.serve(403, Vec::new());
    assert_eq!(
        run(loader.load(&api, "F1", false)).unwrap_err(),
        CanvasError::NoAccess
    );
    slack.serve(502, Vec::new());
    assert_eq!(
        run(loader.load(&api, "F1", false)).unwrap_err(),
        CanvasError::Network
    );
    slack.serve(200, vec![b'a'; crate::slack::MAX_CANVAS_BYTES + 1]);
    assert_eq!(
        run(loader.load(&api, "F1", false)).unwrap_err(),
        CanvasError::TooLarge
    );
}

#[test]
fn invalid_utf8_bytes_degrade_instead_of_failing_the_canvas() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let mut body = b"<h1>Pl".to_vec();
    body.extend([0xff, 0xfe]);
    body.extend(b"an</h1>");
    slack.serve(200, body);
    let snapshot = run(clock.loader().load(&slack.api(), "F1", false)).unwrap();
    assert_eq!(
        snapshot.document,
        Arc::new(convert("<h1>Pl\u{fffd}\u{fffd}an</h1>"))
    );
}

#[test]
fn failed_reload_serves_the_cached_canvas_and_retries_next_time() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let (loader, api) = (clock.loader(), slack.api());
    run(async {
        let first = loader.load(&api, "F1", false).await.unwrap();
        clock.advance(31);
        slack.fail_info(Some("internal_error"));
        let served = loader.load(&api, "F1", false).await.unwrap();
        assert!(Arc::ptr_eq(&first.document, &served.document));
        slack.fail_info(None);
        slack.edit(101, "<h2>New</h2>");
        slack.serve(502, Vec::new());
        let forced = loader.load(&api, "F1", true).await.unwrap();
        assert!(Arc::ptr_eq(&first.document, &forced.document));
        assert_eq!(slack.calls(), (3, 2));
        // Still due: the next load asks Slack again and gets the edit.
        slack.serve(200, b"<h2>New</h2>".to_vec());
        let fresh = loader.load(&api, "F1", false).await.unwrap();
        assert_eq!(fresh.edited, Some(101));
        assert_eq!(slack.calls(), (4, 3));
    });
}

#[test]
fn empty_body_is_an_empty_canvas() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    slack.serve(200, Vec::new());
    let snapshot = run(clock.loader().load(&slack.api(), "F1", false)).unwrap();
    assert!(snapshot.document.is_empty());
    assert_eq!(snapshot.title, "Plan");
}

#[test]
fn unreachable_slack_is_a_network_error() {
    let (slack, clock) = (MockSlack::start(), FakeClock::new());
    let api = slack.api();
    drop(slack);
    assert_eq!(
        run(clock.loader().load(&api, "F1", false)).unwrap_err(),
        CanvasError::Network
    );
}

#[test]
fn load_canvas_is_coalesced_per_file_and_runs_on_the_interactive_lane() {
    let descriptor = RuntimeCommand::LoadCanvas {
        file_id: "F1".to_string(),
        force: false,
    }
    .descriptor();
    let forced = RuntimeCommand::LoadCanvas {
        file_id: "F1".to_string(),
        force: true,
    }
    .descriptor();
    let other = RuntimeCommand::LoadCanvas {
        file_id: "F2".to_string(),
        force: false,
    }
    .descriptor();
    assert_eq!(descriptor.admission, forced.admission);
    assert_ne!(descriptor.admission, other.admission);
    assert_eq!(descriptor.lane, RuntimeTaskLane::Interactive);
    assert_eq!(
        descriptor.context,
        OperationContext::new(
            RuntimeOperation::Canvas,
            RuntimeTarget::File("F1".to_string())
        )
    );
}
