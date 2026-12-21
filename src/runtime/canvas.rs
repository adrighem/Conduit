//! Runtime side of canvas tabs: one load pipeline per canvas file id
//! (`files.info`, content download, conversion) behind an in-memory cache,
//! plus the metadata-only title requests of `canvas_titles`. Everything here
//! runs on the runtime workers, never on the GTK thread.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, Semaphore};

use crate::canvas::{
    convert, system_clock, CanvasCache, CanvasClock, CanvasError, CanvasPlan, CanvasSnapshot,
    CANVAS_CACHE_CAPACITY,
};
use crate::slack::SlackApi;
use crate::socket_mode::SocketModeEvent;

use super::RuntimeEventKind;

use self::titles::{TitleBook, CANVAS_TITLE_CONCURRENCY};

pub(crate) use crate::slack::CanvasInfo;

/// The two Slack calls a canvas load makes, so tests can count them.
pub(crate) trait CanvasSource {
    fn info(&self, file_id: &str) -> impl Future<Output = Result<CanvasInfo, CanvasError>> + Send;
    fn download(&self, url: &str) -> impl Future<Output = Result<Vec<u8>, CanvasError>> + Send;
}

impl CanvasSource for SlackApi {
    fn info(&self, file_id: &str) -> impl Future<Output = Result<CanvasInfo, CanvasError>> + Send {
        self.canvas_info(file_id)
    }

    fn download(&self, url: &str) -> impl Future<Output = Result<Vec<u8>, CanvasError>> + Send {
        self.download_canvas(url)
    }
}

/// One file id's load gate. `changes` counts realtime changes seen while a
/// load holds or waits on the gate, so a load notices an edit that landed
/// after it planned and keeps its result stale.
#[derive(Default)]
struct Gate {
    lock: Arc<AsyncMutex<()>>,
    changes: AtomicU64,
}

type Gates = Arc<Mutex<HashMap<String, Arc<Gate>>>>;

/// Shared by every command task of a connection: the cache plus one gate per
/// file id, so concurrent loads of a canvas run as one.
#[derive(Clone)]
pub(crate) struct CanvasLoader {
    cache: Arc<Mutex<CanvasCache>>,
    gates: Gates,
    titles: Arc<Mutex<TitleBook>>,
    /// Caps the `files.info` calls of title requests across commands.
    title_slots: Arc<Semaphore>,
}

impl CanvasLoader {
    pub(crate) fn new() -> Self {
        Self::with_clock(CANVAS_CACHE_CAPACITY, system_clock())
    }

    pub(crate) fn with_clock(capacity: usize, clock: CanvasClock) -> Self {
        Self {
            cache: Arc::new(Mutex::new(CanvasCache::new(capacity, clock))),
            gates: Arc::default(),
            titles: Arc::default(),
            title_slots: Arc::new(Semaphore::new(CANVAS_TITLE_CONCURRENCY)),
        }
    }

    /// Loads one canvas. A cached canvas checked less than
    /// `CANVAS_RECHECK_AFTER` ago is returned without a Slack call; an older
    /// or changed one is kept when its edit timestamp is unchanged, so the
    /// same `Arc` comes back and the window rebuilds nothing. `force` always refetches, unless a
    /// load that started after this request already did. When Slack fails
    /// for any reason but `NoAccess`, a cached canvas is served as it is and
    /// stays due for revalidation; `NoAccess` evicts it.
    pub(crate) async fn load<S: CanvasSource>(
        &self,
        source: &S,
        file_id: &str,
        force: bool,
    ) -> Result<CanvasSnapshot, CanvasError> {
        let requested_at = self.lock_cache().now();
        let lease = self.enter(file_id).await;
        let load = Load {
            file_id,
            gate: &lease.gate,
            changes: lease.gate.changes.load(Ordering::SeqCst),
        };
        let plan = self.lock_cache().plan(file_id, force, requested_at);
        let (cached, result) = match plan {
            CanvasPlan::Fresh(snapshot) => return Ok(snapshot),
            CanvasPlan::Revalidate(cached) => {
                let result = self.revalidate(source, &load, cached.clone()).await;
                (Some(cached), result)
            }
            CanvasPlan::Fetch(cached) => {
                let known = if force || cached.is_some() {
                    None
                } else {
                    self.recent_info(file_id)
                };
                let info = match known {
                    Some(info) => Ok(info),
                    None => source.info(file_id).await.inspect(|info| {
                        self.note_info(file_id, info);
                    }),
                };
                let result = match info {
                    Ok(info) => self.fetch(source, &load, info).await,
                    Err(error) => Err(error),
                };
                (cached, result)
            }
        };
        match (result, cached) {
            (Err(CanvasError::NoAccess), _) => {
                self.lock_cache().remove(file_id);
                self.forget_info(file_id);
                Err(CanvasError::NoAccess)
            }
            (Err(error), Some(cached)) => {
                tracing::debug!(file_id, %error, "canvas load failed, serving the cached canvas");
                Ok(cached)
            }
            (result, _) => result,
        }
    }

    /// Marks a canvas as edited elsewhere. The event is only produced for
    /// canvases the cache holds or a load is fetching; a hidden tab then
    /// reloads on activation and a visible one when the window reacts to it.
    pub(crate) fn observe_event(&self, event: &SocketModeEvent) -> Option<RuntimeEventKind> {
        let SocketModeEvent::FileChanged { file_id } = event else {
            return None;
        };
        // The cache lock orders this against a load storing its result.
        let mut cache = self.lock_cache();
        let in_flight = match self.lock_gates().get(file_id) {
            Some(gate) => {
                gate.changes.fetch_add(1, Ordering::SeqCst);
                true
            }
            None => false,
        };
        let cached = cache.mark_stale(file_id);
        (cached || in_flight).then(|| RuntimeEventKind::CanvasStale {
            file_id: file_id.clone(),
        })
    }

    async fn revalidate<S: CanvasSource>(
        &self,
        source: &S,
        load: &Load<'_>,
        cached: CanvasSnapshot,
    ) -> Result<CanvasSnapshot, CanvasError> {
        let info = source.info(load.file_id).await?;
        self.note_info(load.file_id, &info);
        if info.edited.is_some() && info.edited == cached.edited {
            let mut cache = self.lock_cache();
            cache.renew(load.file_id, info.title.clone(), info.permalink.clone());
            if load.changed() {
                cache.mark_stale(load.file_id);
            }
            return Ok(CanvasSnapshot {
                title: info.title,
                permalink: info.permalink,
                ..cached
            });
        }
        self.fetch(source, load, info).await
    }

    async fn fetch<S: CanvasSource>(
        &self,
        source: &S,
        load: &Load<'_>,
        info: CanvasInfo,
    ) -> Result<CanvasSnapshot, CanvasError> {
        let body = source.download(&info.url_private).await?;
        // One bad byte must not cost the whole canvas.
        let html = String::from_utf8_lossy(&body).into_owned();
        let document = tokio::task::spawn_blocking(move || convert(&html))
            .await
            .map_err(|error| CanvasError::Other(format!("canvas conversion failed: {error}")))?;
        let snapshot = CanvasSnapshot {
            title: info.title,
            permalink: info.permalink,
            edited: info.edited,
            document: Arc::new(document),
        };
        let mut cache = self.lock_cache();
        cache.insert(load.file_id, snapshot.clone());
        if load.changed() {
            cache.mark_stale(load.file_id);
        }
        Ok(snapshot)
    }

    fn lock_cache(&self) -> std::sync::MutexGuard<'_, CanvasCache> {
        self.cache.lock().expect("canvas cache lock poisoned")
    }

    fn lock_gates(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Gate>>> {
        self.gates.lock().expect("canvas gate lock poisoned")
    }

    async fn enter(&self, file_id: &str) -> GateLease {
        let gate = self
            .lock_gates()
            .entry(file_id.to_string())
            .or_default()
            .clone();
        GateLease {
            guard: Some(gate.lock.clone().lock_owned().await),
            gate,
            gates: self.gates.clone(),
            file_id: file_id.to_string(),
        }
    }
}

/// One load in progress: its file id and the change count it planned at.
struct Load<'a> {
    file_id: &'a str,
    gate: &'a Gate,
    changes: u64,
}

impl Load<'_> {
    /// Whether the canvas changed elsewhere since this load planned. Read
    /// under the cache lock, like `observe_event` bumps it.
    fn changed(&self) -> bool {
        self.gate.changes.load(Ordering::SeqCst) != self.changes
    }
}

/// Holds a file id's gate and removes the map entry again once nobody else
/// waits on it, so the map never outgrows the loads in flight.
struct GateLease {
    guard: Option<OwnedMutexGuard<()>>,
    gate: Arc<Gate>,
    gates: Gates,
    file_id: String,
}

impl Drop for GateLease {
    fn drop(&mut self) {
        drop(self.guard.take());
        let mut gates = self.gates.lock().expect("canvas gate lock poisoned");
        // The map and this lease hold the last two references.
        if gates
            .get(&self.file_id)
            .is_some_and(|gate| Arc::strong_count(gate) == 2)
        {
            gates.remove(&self.file_id);
        }
    }
}

#[path = "canvas_titles.rs"]
mod titles;

#[cfg(test)]
#[path = "canvas_tests.rs"]
mod tests;
