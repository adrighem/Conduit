//! In-memory canvas cache. Pure bookkeeping: the runtime decides what to
//! fetch from the plan this returns, and tests drive it with a fake clock.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::CanvasDocument;

/// Entries kept at once; the least recently used one makes room.
pub(crate) const CANVAS_CACHE_CAPACITY: usize = 16;
/// How long after its last check an entry answers loads without asking Slack
/// anything. Past it, opening the tab or a poll asks `files.info` and
/// downloads only when the edit timestamp moved.
pub(crate) const CANVAS_RECHECK_AFTER: Duration = Duration::from_secs(30);
/// Most canvas tabs of one strip whose titles are requested.
pub(crate) const CANVAS_TITLE_BATCH: usize = 12;

/// Source of "now", injected so tests do not sleep.
pub(crate) type CanvasClock = Arc<dyn Fn() -> Instant + Send + Sync>;

pub(crate) fn system_clock() -> CanvasClock {
    Arc::new(Instant::now)
}

/// A loaded canvas with the metadata the view shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CanvasSnapshot {
    pub(crate) title: String,
    pub(crate) permalink: Option<String>,
    /// Slack's `edit_timestamp` (unix seconds); the revalidation key.
    pub(crate) edited: Option<u64>,
    pub(crate) document: Arc<CanvasDocument>,
}

/// What a load has to do, given what the cache holds.
#[derive(Debug)]
pub(crate) enum CanvasPlan {
    /// Answer from the cache: no Slack call.
    Fresh(CanvasSnapshot),
    /// Not checked for [`CANVAS_RECHECK_AFTER`], or changed elsewhere: ask
    /// `files.info`, reuse the document if the edit timestamp is unchanged.
    Revalidate(CanvasSnapshot),
    /// A forced or first load: `files.info` and a download. Carries the
    /// cached canvas, if any, to serve when the fetch fails.
    Fetch(Option<CanvasSnapshot>),
}

struct Entry {
    snapshot: CanvasSnapshot,
    fetched_at: Instant,
    stale: bool,
    last_used: u64,
}

/// LRU of canvases keyed by file id.
pub(crate) struct CanvasCache {
    entries: HashMap<String, Entry>,
    capacity: usize,
    clock: CanvasClock,
    use_counter: u64,
}

impl CanvasCache {
    pub(crate) fn new(capacity: usize, clock: CanvasClock) -> Self {
        Self {
            entries: HashMap::new(),
            capacity: capacity.max(1),
            clock,
            use_counter: 0,
        }
    }

    pub(crate) fn now(&self) -> Instant {
        (self.clock)()
    }

    /// Decides how to answer a load. `requested_at` is when the caller asked,
    /// so a forced load that waited behind another load of the same canvas is
    /// answered by that load's fresh result instead of fetching again.
    pub(crate) fn plan(&mut self, file_id: &str, force: bool, requested_at: Instant) -> CanvasPlan {
        let now = self.now();
        self.use_counter += 1;
        let used = self.use_counter;
        let Some(entry) = self.entries.get_mut(file_id) else {
            return CanvasPlan::Fetch(None);
        };
        entry.last_used = used;
        if force {
            return if !entry.stale && entry.fetched_at >= requested_at {
                CanvasPlan::Fresh(entry.snapshot.clone())
            } else {
                CanvasPlan::Fetch(Some(entry.snapshot.clone()))
            };
        }
        if !entry.stale && now.saturating_duration_since(entry.fetched_at) < CANVAS_RECHECK_AFTER {
            CanvasPlan::Fresh(entry.snapshot.clone())
        } else {
            CanvasPlan::Revalidate(entry.snapshot.clone())
        }
    }

    /// Stores a freshly fetched canvas, evicting the least recently used
    /// entry when full.
    pub(crate) fn insert(&mut self, file_id: &str, snapshot: CanvasSnapshot) {
        let fetched_at = self.now();
        self.use_counter += 1;
        self.entries.insert(
            file_id.to_string(),
            Entry {
                snapshot,
                fetched_at,
                stale: false,
                last_used: self.use_counter,
            },
        );
        while self.entries.len() > self.capacity {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    /// A revalidation found the edit timestamp unchanged: keep the document,
    /// take the current metadata, clear the stale mark and restart the
    /// window.
    pub(crate) fn renew(&mut self, file_id: &str, title: String, permalink: Option<String>) {
        let fetched_at = self.now();
        if let Some(entry) = self.entries.get_mut(file_id) {
            entry.snapshot.title = title;
            entry.snapshot.permalink = permalink;
            entry.fetched_at = fetched_at;
            entry.stale = false;
        }
    }

    /// Marks a cached canvas as changed elsewhere; the next load revalidates
    /// it. Returns whether the cache held it.
    pub(crate) fn mark_stale(&mut self, file_id: &str) -> bool {
        match self.entries.get_mut(file_id) {
            Some(entry) => {
                entry.stale = true;
                true
            }
            None => false,
        }
    }

    pub(crate) fn remove(&mut self, file_id: &str) {
        self.entries.remove(file_id);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}
