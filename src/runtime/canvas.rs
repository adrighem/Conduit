//! Runtime side of canvas tabs: one load pipeline per canvas file id
//! (`files.info`, content download, conversion) behind an in-memory cache.
//! Everything here runs on the runtime workers, never on the GTK thread.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use crate::canvas::{
    convert, system_clock, CanvasCache, CanvasClock, CanvasError, CanvasPlan, CanvasSnapshot,
    CANVAS_CACHE_CAPACITY,
};
use crate::slack::SlackApi;
use crate::socket_mode::SocketModeEvent;

use super::RuntimeEventKind;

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

type Gates = Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>;

/// Shared by every command task of a connection: the cache plus one gate per
/// file id, so concurrent loads of a canvas run as one.
#[derive(Clone)]
pub(crate) struct CanvasLoader {
    cache: Arc<Mutex<CanvasCache>>,
    gates: Gates,
}

impl CanvasLoader {
    pub(crate) fn new() -> Self {
        Self::with_clock(CANVAS_CACHE_CAPACITY, system_clock())
    }

    pub(crate) fn with_clock(capacity: usize, clock: CanvasClock) -> Self {
        Self {
            cache: Arc::new(Mutex::new(CanvasCache::new(capacity, clock))),
            gates: Arc::default(),
        }
    }

    /// Loads one canvas. A cached canvas younger than the revalidation window
    /// is returned without a Slack call; an older one is kept when its edit
    /// timestamp is unchanged. `force` always refetches, unless a load that
    /// started after this request already did.
    pub(crate) async fn load<S: CanvasSource>(
        &self,
        source: &S,
        file_id: &str,
        force: bool,
    ) -> Result<CanvasSnapshot, CanvasError> {
        let requested_at = self.lock_cache().now();
        let _lease = self.enter(file_id).await;
        let plan = self.lock_cache().plan(file_id, force, requested_at);
        let result = match plan {
            CanvasPlan::Fresh(snapshot) => return Ok(snapshot),
            CanvasPlan::Revalidate(cached) => self.revalidate(source, file_id, cached).await,
            CanvasPlan::Fetch => match source.info(file_id).await {
                Ok(info) => self.fetch(source, file_id, info).await,
                Err(error) => Err(error),
            },
        };
        if matches!(result, Err(CanvasError::NoAccess)) {
            self.lock_cache().remove(file_id);
        }
        result
    }

    /// Marks a cached canvas as edited elsewhere. The event is only produced
    /// for canvases the cache holds; a hidden tab then reloads on activation
    /// and a visible one when the window reacts to it.
    pub(crate) fn observe_event(&self, event: &SocketModeEvent) -> Option<RuntimeEventKind> {
        let SocketModeEvent::FileChanged { file_id } = event else {
            return None;
        };
        self.lock_cache()
            .mark_stale(file_id)
            .then(|| RuntimeEventKind::CanvasStale {
                file_id: file_id.clone(),
            })
    }

    async fn revalidate<S: CanvasSource>(
        &self,
        source: &S,
        file_id: &str,
        cached: CanvasSnapshot,
    ) -> Result<CanvasSnapshot, CanvasError> {
        let info = source.info(file_id).await?;
        if info.edited.is_some() && info.edited == cached.edited {
            self.lock_cache()
                .renew(file_id, info.title.clone(), info.permalink.clone());
            return Ok(CanvasSnapshot {
                title: info.title,
                permalink: info.permalink,
                ..cached
            });
        }
        self.fetch(source, file_id, info).await
    }

    async fn fetch<S: CanvasSource>(
        &self,
        source: &S,
        file_id: &str,
        info: CanvasInfo,
    ) -> Result<CanvasSnapshot, CanvasError> {
        let body = source.download(&info.url_private).await?;
        let html = String::from_utf8(body)
            .map_err(|_| CanvasError::Other("Slack returned a canvas that is not UTF-8".into()))?;
        let document = tokio::task::spawn_blocking(move || convert(&html))
            .await
            .map_err(|error| CanvasError::Other(format!("canvas conversion failed: {error}")))?;
        let snapshot = CanvasSnapshot {
            title: info.title,
            permalink: info.permalink,
            edited: info.edited,
            document: Arc::new(document),
        };
        self.lock_cache().insert(file_id, snapshot.clone());
        Ok(snapshot)
    }

    fn lock_cache(&self) -> std::sync::MutexGuard<'_, CanvasCache> {
        self.cache.lock().expect("canvas cache lock poisoned")
    }

    async fn enter(&self, file_id: &str) -> GateLease {
        let gate = self
            .gates
            .lock()
            .expect("canvas gate lock poisoned")
            .entry(file_id.to_string())
            .or_default()
            .clone();
        GateLease {
            guard: Some(gate.lock_owned().await),
            gates: self.gates.clone(),
            file_id: file_id.to_string(),
        }
    }
}

/// Holds a file id's gate and removes the map entry again once nobody else
/// waits on it, so the map never outgrows the loads in flight.
struct GateLease {
    guard: Option<OwnedMutexGuard<()>>,
    gates: Gates,
    file_id: String,
}

impl Drop for GateLease {
    fn drop(&mut self) {
        drop(self.guard.take());
        let mut gates = self.gates.lock().expect("canvas gate lock poisoned");
        if gates
            .get(&self.file_id)
            .is_some_and(|gate| Arc::strong_count(gate) == 1)
        {
            gates.remove(&self.file_id);
        }
    }
}

#[cfg(test)]
#[path = "canvas_tests.rs"]
mod tests;
