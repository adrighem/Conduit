use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::cache::*;
use super::CanvasDocument;

/// A clock that only moves when the test says so.
struct FakeClock {
    base: Instant,
    offset_secs: Arc<AtomicU64>,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            base: Instant::now(),
            offset_secs: Arc::new(AtomicU64::new(0)),
        }
    }

    fn clock(&self) -> CanvasClock {
        let base = self.base;
        let offset = self.offset_secs.clone();
        Arc::new(move || base + Duration::from_secs(offset.load(Ordering::SeqCst)))
    }

    fn advance(&self, secs: u64) {
        self.offset_secs.fetch_add(secs, Ordering::SeqCst);
    }
}

fn snapshot(title: &str, edited: u64) -> CanvasSnapshot {
    CanvasSnapshot {
        title: title.to_string(),
        permalink: Some(format!("https://example.slack.com/docs/{title}")),
        edited: Some(edited),
        document: Arc::new(CanvasDocument::default()),
    }
}

fn cache(capacity: usize, clock: &FakeClock) -> CanvasCache {
    CanvasCache::new(capacity, clock.clock())
}

#[test]
fn unknown_canvas_is_fetched() {
    let clock = FakeClock::new();
    let mut cache = cache(4, &clock);
    assert!(matches!(
        cache.plan("F1", false, cache.now()),
        CanvasPlan::Fetch(None)
    ));
}

#[test]
fn entry_inside_the_window_is_answered_from_cache() {
    let clock = FakeClock::new();
    let mut cache = cache(4, &clock);
    cache.insert("F1", snapshot("one", 10));
    clock.advance(299);
    let CanvasPlan::Fresh(hit) = cache.plan("F1", false, cache.now()) else {
        panic!("expected a cache hit");
    };
    assert_eq!(hit.title, "one");
}

#[test]
fn entry_past_the_window_is_revalidated_and_renewing_restarts_it() {
    let clock = FakeClock::new();
    let mut cache = cache(4, &clock);
    cache.insert("F1", snapshot("one", 10));
    clock.advance(301);
    assert!(matches!(
        cache.plan("F1", false, cache.now()),
        CanvasPlan::Revalidate(_)
    ));
    cache.renew("F1", "renamed".to_string(), None);
    let CanvasPlan::Fresh(hit) = cache.plan("F1", false, cache.now()) else {
        panic!("a renewed entry is fresh again");
    };
    assert_eq!(hit.title, "renamed");
    assert_eq!(hit.permalink, None);
}

#[test]
fn stale_entry_is_revalidated_even_inside_the_window() {
    let clock = FakeClock::new();
    let mut cache = cache(4, &clock);
    cache.insert("F1", snapshot("one", 10));
    assert!(cache.mark_stale("F1"));
    assert!(matches!(
        cache.plan("F1", false, cache.now()),
        CanvasPlan::Revalidate(_)
    ));
    cache.renew("F1", "one".to_string(), None);
    assert!(matches!(
        cache.plan("F1", false, cache.now()),
        CanvasPlan::Fresh(_)
    ));
    assert!(cache.mark_stale("F1"));
    assert!(matches!(
        cache.plan("F1", true, cache.now()),
        CanvasPlan::Fetch(Some(_))
    ));
    assert!(!cache.mark_stale("F-unknown"));
    cache.insert("F1", snapshot("one", 11));
    assert!(matches!(
        cache.plan("F1", false, cache.now()),
        CanvasPlan::Fresh(_)
    ));
}

#[test]
fn forced_load_refetches_unless_another_load_just_fetched() {
    let clock = FakeClock::new();
    let mut cache = cache(4, &clock);
    cache.insert("F1", snapshot("one", 10));
    clock.advance(10);
    let requested_at = cache.now();
    assert!(matches!(
        cache.plan("F1", true, requested_at),
        CanvasPlan::Fetch(Some(_))
    ));
    clock.advance(5);
    cache.insert("F1", snapshot("one", 11));
    assert!(matches!(
        cache.plan("F1", true, requested_at),
        CanvasPlan::Fresh(_)
    ));
}

#[test]
fn least_recently_used_entry_makes_room() {
    let clock = FakeClock::new();
    let mut cache = cache(2, &clock);
    cache.insert("F1", snapshot("one", 1));
    cache.insert("F2", snapshot("two", 2));
    let _ = cache.plan("F1", false, cache.now());
    cache.insert("F3", snapshot("three", 3));
    assert_eq!(cache.len(), 2);
    assert!(matches!(
        cache.plan("F2", false, cache.now()),
        CanvasPlan::Fetch(None)
    ));
    assert!(matches!(
        cache.plan("F1", false, cache.now()),
        CanvasPlan::Fresh(_)
    ));
}

#[test]
fn removed_entry_is_fetched_again() {
    let clock = FakeClock::new();
    let mut cache = cache(2, &clock);
    cache.insert("F1", snapshot("one", 1));
    cache.remove("F1");
    assert!(matches!(
        cache.plan("F1", false, cache.now()),
        CanvasPlan::Fetch(None)
    ));
}
