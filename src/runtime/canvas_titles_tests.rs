use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::tests::{run, FakeClock};
use super::*;

const BODY: &str = r#"<div class="quip-canvas-content"><h1>Plan</h1></div>"#;

/// A Slack that answers `files.info` from a table after a short delay, and
/// counts calls and the most that ran at once. Files not in the table are
/// untitled (Slack's `canvas_info` then answers with the file id).
#[derive(Default)]
struct FakeSource {
    answers: Mutex<HashMap<String, Result<CanvasInfo, CanvasError>>>,
    infos: AtomicUsize,
    downloads: AtomicUsize,
    in_flight: AtomicUsize,
    peak: AtomicUsize,
}

fn info(title: &str, edited: u64) -> CanvasInfo {
    CanvasInfo {
        title: title.to_string(),
        permalink: None,
        edited: Some(edited),
        url_private: "https://files.slack.com/F".to_string(),
    }
}

impl FakeSource {
    fn with(answers: &[(&str, Result<CanvasInfo, CanvasError>)]) -> Self {
        let source = Self::default();
        for (file_id, answer) in answers {
            source.set(file_id, answer.clone());
        }
        source
    }

    fn set(&self, file_id: &str, answer: Result<CanvasInfo, CanvasError>) {
        self.answers
            .lock()
            .unwrap()
            .insert(file_id.to_string(), answer);
    }

    fn calls(&self) -> (usize, usize) {
        (
            self.infos.load(Ordering::SeqCst),
            self.downloads.load(Ordering::SeqCst),
        )
    }
}

impl CanvasSource for FakeSource {
    fn info(&self, file_id: &str) -> impl Future<Output = Result<CanvasInfo, CanvasError>> + Send {
        let file_id = file_id.to_string();
        async move {
            self.infos.fetch_add(1, Ordering::SeqCst);
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(15)).await;
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            let answer = self.answers.lock().unwrap().get(&file_id).cloned();
            answer.unwrap_or_else(|| Ok(info(&file_id, 1)))
        }
    }

    fn download(&self, _: &str) -> impl Future<Output = Result<Vec<u8>, CanvasError>> + Send {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Ok(BODY.as_bytes().to_vec()))
    }
}

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

/// Every title a request emitted, in order.
async fn titles(
    loader: &CanvasLoader,
    source: &FakeSource,
    file_ids: &[String],
) -> Vec<(String, String)> {
    let seen = Mutex::new(Vec::new());
    loader
        .load_titles(source, file_ids, |batch| {
            seen.lock().unwrap().extend(batch);
        })
        .await;
    seen.into_inner().unwrap()
}

#[test]
fn title_request_makes_only_info_calls_and_skips_canvases_without_a_title() {
    let source = FakeSource::with(&[
        ("F1", Ok(info("Plan", 10))),
        ("F2", Err(CanvasError::NoAccess)),
        ("F3", Ok(info("F3", 10))),
    ]);
    let loader = FakeClock::new().loader();
    let emitted = run(titles(&loader, &source, &ids(&["F1", "F2", "F3"])));
    assert_eq!(emitted, vec![("F1".to_string(), "Plan".to_string())]);
    assert_eq!(source.calls(), (3, 0));
}

#[test]
fn title_requests_ask_slack_once_per_file_id() {
    let source = FakeSource::with(&[
        ("F1", Ok(info("Plan", 10))),
        ("F2", Err(CanvasError::NoAccess)),
    ]);
    let loader = FakeClock::new().loader();
    let (first, second) = run(async {
        futures_util::future::join(
            titles(&loader, &source, &ids(&["F1", "F2", "F1"])),
            titles(&loader, &source, &ids(&["F2", "F1"])),
        )
        .await
    });
    assert_eq!(source.calls(), (2, 0));
    let all = [first, second].concat();
    assert_eq!(all, vec![("F1".to_string(), "Plan".to_string())]);

    // A later request repeats what is known and asks nothing.
    let again = run(titles(&loader, &source, &ids(&["F1", "F2"])));
    assert_eq!(again, vec![("F1".to_string(), "Plan".to_string())]);
    assert_eq!(source.calls(), (2, 0));
}

#[test]
fn title_requests_never_run_more_than_three_calls_at_once() {
    let source = FakeSource::default();
    let loader = FakeClock::new().loader();
    run(async {
        let a: Vec<String> = (0..8).map(|index| format!("FA{index}")).collect();
        let b: Vec<String> = (0..8).map(|index| format!("FB{index}")).collect();
        futures_util::future::join(titles(&loader, &source, &a), titles(&loader, &source, &b))
            .await;
    });
    assert_eq!(source.calls().0, 16);
    assert_eq!(source.peak.load(Ordering::SeqCst), CANVAS_TITLE_CONCURRENCY);
}

#[test]
fn title_request_is_bounded_to_one_batch() {
    let source = FakeSource::default();
    let loader = FakeClock::new().loader();
    let many: Vec<String> = (0..CANVAS_TITLE_BATCH + 5)
        .map(|index| format!("F{index}"))
        .collect();
    run(titles(&loader, &source, &many));
    assert_eq!(source.calls(), (CANVAS_TITLE_BATCH, 0));
}

#[test]
fn failed_title_call_is_forgotten_so_a_later_request_retries() {
    let source = FakeSource::with(&[("F1", Err(CanvasError::Network))]);
    let loader = FakeClock::new().loader();
    assert!(run(titles(&loader, &source, &ids(&["F1"]))).is_empty());
    source.set("F1", Ok(info("Plan", 10)));
    let emitted = run(titles(&loader, &source, &ids(&["F1"])));
    assert_eq!(emitted, vec![("F1".to_string(), "Plan".to_string())]);
    assert_eq!(source.calls(), (2, 0));
}

#[test]
fn first_load_right_after_a_title_request_reuses_its_metadata() {
    let source = FakeSource::with(&[("F1", Ok(info("Plan", 10)))]);
    let clock = FakeClock::new();
    let loader = clock.loader();
    run(async {
        titles(&loader, &source, &ids(&["F1"])).await;
        let snapshot = loader.load(&source, "F1", false).await.unwrap();
        assert_eq!(
            (snapshot.title.as_str(), snapshot.edited),
            ("Plan", Some(10))
        );
        assert_eq!(source.calls(), (1, 1), "the download needed no second info");

        // A forced load asks Slack again and refreshes the remembered title.
        source.set("F1", Ok(info("Renamed", 11)));
        clock.advance(1);
        loader.load(&source, "F1", true).await.unwrap();
        let emitted = titles(&loader, &source, &ids(&["F1"])).await;
        assert_eq!(emitted, vec![("F1".to_string(), "Renamed".to_string())]);
        assert_eq!(source.calls(), (2, 2));
    });
}

#[test]
fn title_metadata_older_than_the_recheck_window_is_not_reused() {
    let source = FakeSource::with(&[("F1", Ok(info("Plan", 10)))]);
    let clock = FakeClock::new();
    let loader = clock.loader();
    run(async {
        titles(&loader, &source, &ids(&["F1"])).await;
        clock.advance(31);
        loader.load(&source, "F1", false).await.unwrap();
    });
    assert_eq!(source.calls(), (2, 1));
}

#[test]
fn canvas_without_access_has_no_title_and_nothing_to_reuse() {
    let source = FakeSource::with(&[("F1", Ok(info("Plan", 10)))]);
    let loader = FakeClock::new().loader();
    run(async {
        titles(&loader, &source, &ids(&["F1"])).await;
        source.set("F1", Err(CanvasError::NoAccess));
        assert_eq!(
            loader.load(&source, "F1", true).await.unwrap_err(),
            CanvasError::NoAccess
        );
        assert!(titles(&loader, &source, &ids(&["F1"])).await.is_empty());
    });
}

#[test]
fn recheck_window_is_thirty_seconds_and_an_unchanged_canvas_keeps_its_document() {
    let source = FakeSource::with(&[("F1", Ok(info("Plan", 10)))]);
    let clock = FakeClock::new();
    let loader = clock.loader();
    run(async {
        let first = loader.load(&source, "F1", false).await.unwrap();
        assert_eq!(source.calls(), (1, 1));
        clock.advance(29);
        loader.load(&source, "F1", false).await.unwrap();
        assert_eq!(source.calls(), (1, 1), "inside the window: no call");
        clock.advance(2);
        let second = loader.load(&source, "F1", false).await.unwrap();
        assert_eq!(source.calls(), (2, 1), "past it: files.info, no download");
        assert!(Arc::ptr_eq(&first.document, &second.document));
    });
}

#[test]
fn title_requests_run_on_the_background_lane_and_never_coalesce_with_loads() {
    use crate::runtime::RuntimeTaskLane;
    use crate::runtime_mailbox::RuntimeCommand;
    let titles = RuntimeCommand::LoadCanvasTitles {
        file_ids: ids(&["F1"]),
    }
    .descriptor();
    let load = RuntimeCommand::LoadCanvas {
        file_id: "F1".to_string(),
        force: false,
    }
    .descriptor();
    let other = RuntimeCommand::LoadCanvasTitles {
        file_ids: ids(&["F1", "F2"]),
    }
    .descriptor();
    assert_eq!(titles.lane, RuntimeTaskLane::Background);
    assert_ne!(titles.admission, load.admission);
    assert_ne!(titles.admission, other.admission);
}
