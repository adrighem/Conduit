//! Canvas tab titles: Slack sends an empty label for every canvas tab, so
//! the window asks for the files' titles. A request makes only `files.info`
//! calls, never a download, and keeps what it learns for the session (never
//! persisted) so a later full load can reuse the metadata and a repeated
//! request costs nothing.

use std::collections::HashMap;
use std::time::Instant;

use crate::canvas::{CanvasError, CANVAS_RECHECK_AFTER, CANVAS_TITLE_BATCH};

use super::{CanvasInfo, CanvasLoader, CanvasSource};

/// Most `files.info` calls of title requests in flight at once.
pub(super) const CANVAS_TITLE_CONCURRENCY: usize = 3;
/// File ids the title book remembers; a request for more is left alone.
const CANVAS_TITLE_CAPACITY: usize = 256;

enum TitleState {
    /// A request for this file id is in flight.
    Loading,
    /// `files.info` answered at the given time.
    Known(CanvasInfo, Instant),
    /// The file has no title to show: no access, or no usable answer.
    Unavailable,
}

/// What the runtime learned about canvas files, keyed by file id.
#[derive(Default)]
pub(super) struct TitleBook {
    entries: HashMap<String, TitleState>,
}

/// The title of `info`, unless Slack had none and `canvas_info` made up the
/// file id.
fn usable_title<'a>(file_id: &str, info: &'a CanvasInfo) -> Option<&'a str> {
    let title = info.title.trim();
    (!title.is_empty() && title != file_id).then_some(title)
}

impl CanvasLoader {
    /// Titles of up to `CANVAS_TITLE_BATCH` canvases, each file id asked of
    /// Slack once per session (`files.info` only, at most
    /// `CANVAS_TITLE_CONCURRENCY` calls at once over all requests). `emit`
    /// gets the titles already known first, then each one as it lands. A
    /// canvas without access or title is never reported, and a failed call
    /// is forgotten so a later request may try again.
    pub(crate) async fn load_titles<S: CanvasSource>(
        &self,
        source: &S,
        file_ids: &[String],
        emit: impl Fn(Vec<(String, String)>),
    ) {
        let mut known = Vec::new();
        let mut wanted = Vec::new();
        {
            let mut book = self.lock_titles();
            for file_id in file_ids.iter().take(CANVAS_TITLE_BATCH) {
                match book.entries.get(file_id) {
                    Some(TitleState::Known(info, _)) => {
                        if let Some(title) = usable_title(file_id, info) {
                            known.push((file_id.clone(), title.to_string()));
                        }
                    }
                    Some(TitleState::Loading | TitleState::Unavailable) => {}
                    None if book.entries.len() < CANVAS_TITLE_CAPACITY => {
                        book.entries.insert(file_id.clone(), TitleState::Loading);
                        wanted.push(file_id.as_str());
                    }
                    None => {}
                }
            }
        }
        if !known.is_empty() {
            emit(known);
        }
        let emit = &emit;
        futures_util::future::join_all(wanted.into_iter().map(|file_id| async move {
            let Ok(_slot) = self.title_slots.acquire().await else {
                return;
            };
            let result = source.info(file_id).await;
            let title = self.settle_title(file_id, result);
            if let Some(title) = title {
                emit(vec![(file_id.to_string(), title)]);
            }
        }))
        .await;
    }

    fn settle_title(
        &self,
        file_id: &str,
        result: Result<CanvasInfo, CanvasError>,
    ) -> Option<String> {
        let now = self.lock_cache().now();
        let mut book = self.lock_titles();
        match result {
            Ok(info) => {
                let title = usable_title(file_id, &info).map(str::to_string);
                book.entries
                    .insert(file_id.to_string(), TitleState::Known(info, now));
                title
            }
            Err(CanvasError::Network) => {
                book.entries.remove(file_id);
                None
            }
            Err(error) => {
                tracing::debug!(file_id, %error, "canvas title unavailable");
                book.entries
                    .insert(file_id.to_string(), TitleState::Unavailable);
                None
            }
        }
    }

    /// What a load of the canvas just learned; a title request reuses it.
    pub(super) fn note_info(&self, file_id: &str, info: &CanvasInfo) {
        let now = self.lock_cache().now();
        let mut book = self.lock_titles();
        if book.entries.len() < CANVAS_TITLE_CAPACITY || book.entries.contains_key(file_id) {
            book.entries
                .insert(file_id.to_string(), TitleState::Known(info.clone(), now));
        }
    }

    /// The canvas is out of reach: no title, and nothing to reuse.
    pub(super) fn forget_info(&self, file_id: &str) {
        self.lock_titles()
            .entries
            .insert(file_id.to_string(), TitleState::Unavailable);
    }

    /// The metadata a title request fetched less than `CANVAS_RECHECK_AFTER`
    /// ago, so a first load right after it skips its own `files.info`.
    pub(super) fn recent_info(&self, file_id: &str) -> Option<CanvasInfo> {
        let now = self.lock_cache().now();
        match self.lock_titles().entries.get(file_id) {
            Some(TitleState::Known(info, at))
                if now.saturating_duration_since(*at) < CANVAS_RECHECK_AFTER =>
            {
                Some(info.clone())
            }
            _ => None,
        }
    }

    fn lock_titles(&self) -> std::sync::MutexGuard<'_, TitleBook> {
        self.titles.lock().expect("canvas title lock poisoned")
    }
}

#[cfg(test)]
#[path = "canvas_titles_tests.rs"]
mod tests;
