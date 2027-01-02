use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gtk::prelude::TextureExt;

use crate::message_markup::MessageRenderContext;

pub(crate) const MAX_TEXTURE_CACHE_SIZE: usize = 256;
/// Approximate memory (width x height x 4) each texture cache may hold. The
/// entry cap alone lets 256 full-size photos reach gigabytes.
/// Full-size textures serve the media viewer, canvases and small assets;
/// inline images use the display-sized previews below.
pub(crate) const MAX_TEXTURE_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Inline previews, each at most `decode::PREVIEW_MAX_SIDE` a side.
const MAX_PREVIEW_TEXTURE_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// The same two budgets in low-memory mode.
const COMPACT_TEXTURE_CACHE_BYTES: usize = 16 * 1024 * 1024;
const COMPACT_PREVIEW_TEXTURE_CACHE_BYTES: usize = 8 * 1024 * 1024;

pub(crate) type CacheEntry = gtk::gdk::Texture;

fn texture_bytes(texture: &CacheEntry) -> usize {
    let side = |side: i32| usize::try_from(side).unwrap_or(0);
    side(texture.width())
        .saturating_mul(side(texture.height()))
        .saturating_mul(4)
}

/// Least-recently-used texture cache bounded by entry count and by bytes.
/// A single texture over the byte budget is still kept, alone, so it is not
/// decoded again on every row build.
pub(crate) struct BoundedTextureCache {
    entries: HashMap<PathBuf, CacheEntry>,
    order: VecDeque<PathBuf>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl BoundedTextureCache {
    pub(crate) fn new() -> Self {
        Self::with_limits(
            MAX_TEXTURE_CACHE_SIZE,
            if crate::heap::compact() {
                COMPACT_TEXTURE_CACHE_BYTES
            } else {
                MAX_TEXTURE_CACHE_BYTES
            },
        )
    }

    fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            max_entries,
            max_bytes,
        }
    }

    pub(crate) fn get(&mut self, path: &Path) -> Option<CacheEntry> {
        if let Some(entry) = self.entries.get(path) {
            if let Some(pos) = self.order.iter().position(|p| p == path) {
                self.order.remove(pos);
            }
            self.order.push_back(path.to_path_buf());
            return Some(entry.clone());
        }
        None
    }

    pub(crate) fn insert(&mut self, path: PathBuf, value: CacheEntry) {
        if let Some(previous) = self.entries.remove(&path) {
            self.bytes -= texture_bytes(&previous);
            if let Some(pos) = self.order.iter().position(|p| p == &path) {
                self.order.remove(pos);
            }
        }
        let added = texture_bytes(&value);
        while !self.order.is_empty()
            && (self.entries.len() >= self.max_entries || self.bytes + added > self.max_bytes)
        {
            if let Some(oldest) = self.order.pop_front() {
                if let Some(evicted) = self.entries.remove(&oldest) {
                    self.bytes -= texture_bytes(&evicted);
                }
            }
        }
        self.bytes += added;
        self.entries.insert(path.clone(), value);
        self.order.push_back(path);
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
    }
}

thread_local! {
    pub(crate) static TEXTURE_CACHE: RefCell<BoundedTextureCache> =
        RefCell::new(BoundedTextureCache::new());
    static PREVIEW_TEXTURE_CACHE: RefCell<BoundedTextureCache> = RefCell::new(
        BoundedTextureCache::with_limits(
            MAX_TEXTURE_CACHE_SIZE,
            if crate::heap::compact() {
                COMPACT_PREVIEW_TEXTURE_CACHE_BYTES
            } else {
                MAX_PREVIEW_TEXTURE_CACHE_BYTES
            },
        ),
    );
    // Reaction emoji pre-scaled to 64px (2x HiDPI density for 32x32 request). Kept apart from TEXTURE_CACHE, which
    // stores full-size textures for the same paths (inline emoji, media): a
    // shared cache hands whichever size loaded first to the other caller.
    pub(crate) static REACTION_TEXTURE_CACHE: RefCell<BoundedTextureCache> =
        RefCell::new(BoundedTextureCache::new());
    // Collapsed image/video attachments, in-memory only (reset on app restart).
    // Pooled rows may still be evicted or rebuilt across context changes, so
    // collapse state lives here keyed by a stable ts+slot pair.
    pub(crate) static COLLAPSED_MEDIA: RefCell<HashSet<String>> =
        RefCell::new(HashSet::new());
    pub(crate) static COLLAPSED_MEDIA_GENERATION: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
}

/// Entry-bounded clock-LRU shared by timeline row pools and text-markup caches.
pub(super) struct BoundedLru<K, V> {
    entries: HashMap<K, (V, u64)>,
    clock: u64,
    max_entries: usize,
}

impl<K: Eq + std::hash::Hash + Clone, V> BoundedLru<K, V> {
    pub(super) fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            max_entries,
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        self.entries.contains_key(key)
    }

    #[cfg(test)]
    pub(super) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter().map(|(key, (value, _))| (key, value))
    }

    pub(super) fn get<Q>(&mut self, key: &Q) -> Option<&V>
    where
        K: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        if let Some((value, used)) = self.entries.get_mut(key) {
            self.clock = self.clock.wrapping_add(1);
            *used = self.clock;
            return Some(&*value);
        }
        None
    }

    pub(super) fn take<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        self.entries.remove(key).map(|(value, _)| value)
    }

    pub(super) fn insert(&mut self, key: K, value: V) -> Vec<V> {
        let mut evicted = Vec::new();
        if let Some((previous, _)) = self.entries.remove(&key) {
            evicted.push(previous);
        }
        while self.entries.len() >= self.max_entries {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some((removed, _)) = self.entries.remove(&oldest) {
                evicted.push(removed);
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.entries.insert(key, (value, self.clock));
        evicted
    }

    pub(super) fn remove_matching(&mut self, mut predicate: impl FnMut(&K, &V) -> bool) -> Vec<V> {
        let keys: Vec<K> = self
            .entries
            .iter()
            .filter(|(key, (value, _))| predicate(key, value))
            .map(|(key, _)| key.clone())
            .collect();
        keys.into_iter()
            .filter_map(|key| self.entries.remove(&key).map(|(value, _)| value))
            .collect()
    }

    pub(super) fn clear(&mut self) -> Vec<V> {
        self.entries.drain().map(|(_, (value, _))| value).collect()
    }
}

/// Drop only reusable data. Keep collapsed state, pending decodes, image
/// metadata and the live rows' own references to their textures.
pub(crate) fn release_cached_media() {
    TEXTURE_CACHE.with(|cache| cache.borrow_mut().clear());
    PREVIEW_TEXTURE_CACHE.with(|cache| cache.borrow_mut().clear());
    REACTION_TEXTURE_CACHE.with(|cache| cache.borrow_mut().clear());
    super::text::clear_text_model_cache();
    crate::animated_image::release_unmapped_frames();
}

/// Resets thread-local timeline texture, animation, metadata, media-collapse
/// and text-markup caches (e.g. on workspace reset). Callers holding live
/// [`super::view::NativeTimelineView`] instances must also call
/// `NativeTimelineView::invalidate_all` so pooled and bound row widgets do not
/// retain stale `COLLAPSED_MEDIA` toggle states or cached textures.
pub fn clear_timeline_view_caches() {
    COLLAPSED_MEDIA.with(|set| {
        let mut set = set.borrow_mut();
        if !set.is_empty() {
            set.clear();
            COLLAPSED_MEDIA_GENERATION.with(|cell| cell.set(cell.get().wrapping_add(1)));
        }
    });
    TEXTURE_CACHE.with(|cache| cache.borrow_mut().clear());
    PREVIEW_TEXTURE_CACHE.with(|cache| cache.borrow_mut().clear());
    decode::reset_texture_decodes();
    REACTION_TEXTURE_CACHE.with(|cache| cache.borrow_mut().clear());
    crate::animated_image::clear_caches();
    crate::image_metadata::clear();
    forget_asset_misses();
    crate::timeline_document_widget::clear_document_accent_cache();
    super::text::clear_text_model_cache();
}

pub(crate) fn collapsed_media_generation() -> u64 {
    COLLAPSED_MEDIA_GENERATION.with(|cell| cell.get())
}

pub(crate) fn media_collapse_key(ts: &str, slot: &str) -> String {
    format!("{ts}:{slot}")
}

pub(crate) fn is_media_collapsed(ts: &str, slot: &str) -> bool {
    let key = media_collapse_key(ts, slot);
    COLLAPSED_MEDIA.with(|set| set.borrow().contains(&key))
}

pub(crate) fn set_media_collapsed(ts: &str, slot: &str, collapsed: bool) {
    let key = media_collapse_key(ts, slot);
    let changed = COLLAPSED_MEDIA.with(|set| {
        if collapsed {
            set.borrow_mut().insert(key)
        } else {
            set.borrow_mut().remove(&key)
        }
    });
    if changed {
        COLLAPSED_MEDIA_GENERATION.with(|cell| cell.set(cell.get().wrapping_add(1)));
    }
}

const EXTENSIONS: &[&str] = &[
    ".png", ".gif", ".jpg", ".jpeg", ".webp", ".avif", ".mp4", ".webm", ".mov", ".ogv", ".ogg",
];

/// Cache keys are file stems (hex digests in practice). Anything carrying a
/// path separator, `.`/`..` segment or other punctuation is not a key we wrote.
fn is_safe_cache_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Returns the resolved path of `candidate` only when it is a regular file
/// that still lives inside `cache_root` after symlinks are followed.
/// `cache_root` must already be canonical.
fn contained_cache_file(cache_root: &Path, candidate: &Path) -> Option<PathBuf> {
    let resolved = candidate.canonicalize().ok()?;
    (resolved.starts_with(cache_root) && resolved.is_file()).then_some(resolved)
}

/// How long the in-memory snapshot of the asset cache directory is trusted
/// before a lookup rebuilds it. Row binds hammer `resolve_cached_asset_path`
/// for URLs the runtime has not reported yet (once per visible row, on every
/// scroll/recycle); without this, each call
/// re-walked the cache directory and probed every known extension for every
/// candidate path. A short TTL turns that into one directory walk every few
/// seconds. Misses are never trusted from the snapshot alone (see
/// [`probe_cache_key`]), so a freshly downloaded asset resolves immediately.
const RESOLVED_ASSET_INDEX_TTL: Duration = Duration::from_secs(2);

/// Snapshot of the per-workspace asset cache directories: every file stem
/// (the content-addressed cache key, sans extension) mapped to its
/// *unverified* on-disk path, plus the top-level directory names (candidate
/// workspace keys) used to probe URL-hash based lookups. Building it is just
/// `read_dir` calls; the containment check runs per lookup hit instead, so a
/// rebuild costs no per-file syscalls.
struct ResolvedAssetIndex {
    cache_root: PathBuf,
    built_at: Instant,
    entries: HashMap<String, PathBuf>,
    workspace_dirs: Vec<String>,
}

impl ResolvedAssetIndex {
    /// Returns the indexed path for `key` only if it still passes the
    /// containment check (regular file inside the cache root after symlinks).
    fn verified(&self, key: &str) -> Option<PathBuf> {
        let path = self.entries.get(key)?;
        contained_cache_file(&self.cache_root, path)
    }
}

fn index_cache_file(path: PathBuf, entries: &mut HashMap<String, PathBuf>) {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let Some(stem) = EXTENSIONS.iter().find_map(|ext| name.strip_suffix(ext)) else {
        return;
    };
    if is_safe_cache_key(stem) {
        entries.insert(stem.to_string(), path);
    }
}

/// Top-level subdirectories of `cache_root`. The root only holds one
/// directory per workspace, so this listing is tiny.
fn cache_workspace_dirs(cache_root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(root_entries) = std::fs::read_dir(cache_root) else {
        return Vec::new();
    };
    root_entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_str()?.to_string();
            path.is_dir().then_some((name, path))
        })
        .collect()
}

fn build_resolved_asset_index(cache_root: &Path) -> ResolvedAssetIndex {
    #[cfg(test)]
    INDEX_BUILDS.with(|builds| builds.set(builds.get() + 1));
    let mut entries = HashMap::new();
    let workspace_dirs = cache_workspace_dirs(cache_root);
    for (_, dir) in &workspace_dirs {
        if let Ok(sub_entries) = std::fs::read_dir(dir) {
            for sub_entry in sub_entries.flatten() {
                index_cache_file(sub_entry.path(), &mut entries);
            }
        }
    }
    ResolvedAssetIndex {
        cache_root: cache_root.to_path_buf(),
        built_at: Instant::now(),
        entries,
        workspace_dirs: workspace_dirs.into_iter().map(|(name, _)| name).collect(),
    }
}

thread_local! {
    static RESOLVED_ASSET_INDEX: RefCell<Option<ResolvedAssetIndex>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static INDEX_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Looks up `cache_root` in the thread-local index, rebuilding it (one
/// `read_dir` of the root plus one per workspace subdirectory) only when the
/// root changed or the cached snapshot has aged past
/// [`RESOLVED_ASSET_INDEX_TTL`].
fn with_resolved_asset_index<T>(
    cache_root: &Path,
    f: impl FnOnce(&mut ResolvedAssetIndex) -> T,
) -> T {
    RESOLVED_ASSET_INDEX.with(|cell| {
        let mut slot = cell.borrow_mut();
        let stale = match slot.as_ref() {
            Some(index) => {
                index.cache_root != cache_root
                    || index.built_at.elapsed() >= RESOLVED_ASSET_INDEX_TTL
            }
            None => true,
        };
        if stale {
            *slot = Some(build_resolved_asset_index(cache_root));
        }
        f(slot.as_mut().expect("index was just built"))
    })
}

/// Test-only escape hatch: forces the next lookup to rebuild the index
/// instead of waiting out the TTL, so tests can assert on freshly-scanned
/// state without sleeping.
#[cfg(test)]
fn reset_resolved_asset_index_for_tests() {
    RESOLVED_ASSET_INDEX.with(|cell| *cell.borrow_mut() = None);
}

#[cfg(test)]
fn resolved_asset_index_builds_for_tests() -> usize {
    INDEX_BUILDS.with(std::cell::Cell::get)
}

fn hashed_cache_key(workspace_dir_name: &str, url: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(workspace_dir_name.as_bytes());
    hasher.update([0]);
    hasher.update(url.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Direct on-disk probe for one key in one directory, used when the index
/// misses: the snapshot may predate a download that just landed, so a miss
/// is re-checked against the filesystem instead of being trusted for the
/// rest of the TTL window. A plain `exists()` filters candidates before the
/// (costlier) containment check. A hit is recorded in the index.
fn probe_cache_key(index: &mut ResolvedAssetIndex, dir: &Path, key: &str) -> Option<PathBuf> {
    let (path, resolved) = EXTENSIONS.iter().find_map(|ext| {
        let path = dir.join(format!("{key}{ext}"));
        if !path.exists() {
            return None;
        }
        let resolved = contained_cache_file(&index.cache_root, &path)?;
        Some((path, resolved))
    })?;
    index.entries.insert(key.to_string(), path);
    Some(resolved)
}

/// Verifies that a cache path the runtime reported still points at a regular
/// file inside the image asset cache (symlinks followed).
pub(crate) fn verified_cached_asset_path(path: &Path) -> Option<PathBuf> {
    let cache_root = canonical_cache_root(&crate::config::image_asset_cache_dir())?;
    contained_cache_file(&cache_root, path)
}

/// How long a URL with no cache file is answered from memory before the
/// disk is probed for it again. A download the window hears of ends it at
/// once ([`forget_asset_miss`]).
const ASSET_MISS_TTL: Duration = Duration::from_secs(5);
/// Misses remembered before the memo starts over.
const MAX_ASSET_MISSES: usize = 4096;

thread_local! {
    /// Each cache directory's canonical path. The root is fixed for a
    /// session, so `canonicalize` runs once instead of on every lookup.
    static CANONICAL_ROOTS: RefCell<HashMap<PathBuf, PathBuf>> = RefCell::new(HashMap::new());
    /// URLs that resolved to no file: the canonical root asked and when.
    static ASSET_MISSES: RefCell<HashMap<String, (PathBuf, Instant)>> =
        RefCell::new(HashMap::new());
}

#[cfg(test)]
thread_local! {
    /// Lookups that probed the disk after missing the index.
    static ASSET_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn canonical_cache_root(cache_dir: &Path) -> Option<PathBuf> {
    if let Some(root) = CANONICAL_ROOTS.with(|roots| roots.borrow().get(cache_dir).cloned()) {
        return Some(root);
    }
    // Not remembered until the directory exists.
    let root = cache_dir.canonicalize().ok()?;
    CANONICAL_ROOTS.with(|roots| {
        roots
            .borrow_mut()
            .insert(cache_dir.to_path_buf(), root.clone())
    });
    Some(root)
}

fn is_known_asset_miss(cache_root: &Path, url: &str) -> bool {
    ASSET_MISSES.with(|misses| {
        misses
            .borrow()
            .get(url)
            .is_some_and(|(root, at)| root.as_path() == cache_root && at.elapsed() < ASSET_MISS_TTL)
    })
}

fn remember_asset_miss(cache_root: &Path, url: &str) {
    ASSET_MISSES.with(|misses| {
        let mut misses = misses.borrow_mut();
        if misses.len() >= MAX_ASSET_MISSES {
            misses.retain(|_, (_, at)| at.elapsed() < ASSET_MISS_TTL);
            if misses.len() >= MAX_ASSET_MISSES {
                misses.clear();
            }
        }
        misses.insert(url.to_string(), (cache_root.to_path_buf(), Instant::now()));
    });
}

/// A file for `url` was just written: the next lookup probes the disk
/// again instead of trusting a remembered miss. Covers custom emoji too.
/// Call it on the GTK thread: asset misses are remembered per thread.
pub(crate) fn forget_asset_miss(url: &str) {
    ASSET_MISSES.with(|misses| misses.borrow_mut().remove(url));
    crate::emoji_picker_window::forget_custom_emoji_miss(url);
}

/// Forgets every remembered asset miss, e.g. on workspace sign-out.
fn forget_asset_misses() {
    ASSET_MISSES.with(|misses| misses.borrow_mut().clear());
}

/// Maps a Slack-provided URL to a file inside the image asset cache: the
/// path the runtime reported for it (`context.image_assets`), or else the
/// URL-hash file a previous session left behind. Never returns a path
/// outside the cache directory, so untrusted message data cannot point the
/// UI at arbitrary local files (`/dev/zero`, `~/.ssh/...`, FIFOs).
pub(crate) fn resolve_cached_asset_path(
    url: &str,
    context: &MessageRenderContext,
) -> Option<PathBuf> {
    resolve_cached_asset_path_in(&crate::config::image_asset_cache_dir(), url, context)
}

fn resolve_cached_asset_path_in(
    cache_dir: &Path,
    url: &str,
    context: &MessageRenderContext,
) -> Option<PathBuf> {
    let cache_root = canonical_cache_root(cache_dir)?;
    if let Some(path) = context
        .image_assets
        .get(url)
        .and_then(|path| contained_cache_file(&cache_root, path))
    {
        return Some(path);
    }
    if is_known_asset_miss(&cache_root, url) {
        return None;
    }

    let found = with_resolved_asset_index(&cache_root, |index| {
        // Fast path: answer from the snapshot (one containment check).
        let hit = index
            .workspace_dirs
            .iter()
            .find_map(|dir_name| index.verified(&hashed_cache_key(dir_name, url)));
        if hit.is_some() {
            return hit;
        }

        // Miss: re-check the disk for just this URL. The root listing is
        // re-read (it holds only workspace dirs) so a workspace directory
        // created after the snapshot is found too.
        #[cfg(test)]
        ASSET_PROBES.with(|probes| probes.set(probes.get() + 1));
        cache_workspace_dirs(&cache_root)
            .iter()
            .find_map(|(dir_name, dir)| {
                probe_cache_key(index, dir, &hashed_cache_key(dir_name, url))
            })
    });
    if found.is_none() {
        // Row binds ask again on every scroll: probe the disk once per
        // window, or until a download for `url` lands.
        remember_asset_miss(&cache_root, url);
    }
    found
}

#[cfg(test)]
mod path_tests {
    use super::*;
    use crate::timeline::tests::test_context;

    /// Lays out `<root>/cache` plus a sibling `<root>/secret.png` the
    /// resolver must never reach.
    struct Fixture {
        root: PathBuf,
        cache: PathBuf,
        secret: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("conduit-cache-path-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let cache = root.join("cache");
            std::fs::create_dir_all(cache.join("workspace")).unwrap();
            let secret = root.join("secret.png");
            std::fs::write(&secret, b"secret").unwrap();
            Self {
                root,
                cache,
                secret,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// A render context in which the runtime reported `path` for `url`.
    fn context_with_asset(url: &str, path: PathBuf) -> MessageRenderContext {
        let mut ctx = test_context();
        ctx.image_assets.insert(url.to_string(), path);
        ctx
    }

    /// Where the runtime stores `url` for the fixture's `workspace` dir.
    fn hashed_file(fx: &Fixture, url: &str, ext: &str) -> PathBuf {
        fx.cache
            .join("workspace")
            .join(format!("{}{ext}", hashed_cache_key("workspace", url)))
    }

    #[test]
    fn resolves_registered_path_inside_cache_dir() {
        let fx = Fixture::new("inside");
        let file = fx
            .cache
            .join("workspace")
            .join(format!("{}.png", "a".repeat(64)));
        std::fs::write(&file, b"img").unwrap();
        let url = "https://example.com/inside.png";
        let found =
            resolve_cached_asset_path_in(&fx.cache, url, &context_with_asset(url, file.clone()));
        assert_eq!(found, Some(file.canonicalize().unwrap()));
    }

    #[test]
    fn rejects_registered_paths_escaping_cache_dir() {
        let fx = Fixture::new("dotdot");
        let url = "https://example.com/escape.png";
        for path in [
            fx.cache.join("workspace").join("../../secret.png"),
            fx.cache.join("../secret.png"),
            fx.secret.clone(),
            PathBuf::from("/dev/zero"),
            fx.cache.join("workspace"),
        ] {
            let ctx = context_with_asset(url, path.clone());
            assert_eq!(
                resolve_cached_asset_path_in(&fx.cache, url, &ctx),
                None,
                "{}",
                path.display()
            );
        }
        assert!(fx.secret.is_file());
    }

    #[test]
    fn legacy_asset_uris_do_not_resolve() {
        let fx = Fixture::new("legacy-uri");
        let key = "a".repeat(64);
        std::fs::write(
            fx.cache.join("workspace").join(format!("{key}.png")),
            b"img",
        )
        .unwrap();
        let ctx = test_context();
        for uri in [
            format!("conduit-asset://{key}"),
            format!("conduit-cache://{key}"),
            "conduit-asset://../secret".to_string(),
        ] {
            assert_eq!(
                resolve_cached_asset_path_in(&fx.cache, &uri, &ctx),
                None,
                "{uri}"
            );
        }
    }

    #[test]
    fn rejects_bare_local_paths_outside_cache_dir() {
        let fx = Fixture::new("outside");
        let ctx = test_context();
        let secret = fx.secret.to_str().unwrap();
        assert_eq!(resolve_cached_asset_path_in(&fx.cache, secret, &ctx), None);
        assert_eq!(
            resolve_cached_asset_path_in(&fx.cache, "/dev/zero", &ctx),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_registered_symlink_escaping_cache_dir() {
        let fx = Fixture::new("symlink");
        let link = fx.cache.join("workspace").join("escape.png");
        std::os::unix::fs::symlink(&fx.secret, &link).unwrap();
        let url = "https://example.com/escape.png";
        let found = resolve_cached_asset_path_in(&fx.cache, url, &context_with_asset(url, link));
        assert_eq!(found, None);
    }

    #[test]
    fn rejects_extensionless_cache_entries() {
        reset_resolved_asset_index_for_tests();
        let fx = Fixture::new("noext");
        let url = "https://example.com/bare";
        std::fs::write(hashed_file(&fx, url, ""), b"img").unwrap();
        let found = resolve_cached_asset_path_in(&fx.cache, url, &test_context());
        assert_eq!(found, None);
    }

    #[test]
    fn contained_cache_file_requires_regular_file_under_root() {
        let fx = Fixture::new("contained");
        let root = fx.cache.canonicalize().unwrap();
        assert_eq!(contained_cache_file(&root, &fx.secret), None);
        assert_eq!(contained_cache_file(&root, Path::new("/dev/zero")), None);
        assert_eq!(
            contained_cache_file(&root, &fx.cache.join("workspace")),
            None
        );
    }

    /// A repeated URL-hash lookup must come from the in-memory index, not a
    /// fresh directory scan: only one index build happens across both
    /// lookups until the index is reset (standing in for TTL expiry).
    #[test]
    fn resolve_uses_cached_index_instead_of_rescanning_on_repeat_lookup() {
        reset_resolved_asset_index_for_tests();
        let fx = Fixture::new("index-reuse");
        let url = "https://example.com/reuse.png";
        let file = hashed_file(&fx, url, ".png");
        std::fs::write(&file, b"img").unwrap();
        let ctx = test_context();

        let builds = resolved_asset_index_builds_for_tests();
        let first = resolve_cached_asset_path_in(&fx.cache, url, &ctx);
        assert_eq!(first, Some(file.canonicalize().unwrap()));
        assert_eq!(resolved_asset_index_builds_for_tests(), builds + 1);

        let second = resolve_cached_asset_path_in(&fx.cache, url, &ctx);
        assert_eq!(second, first);
        assert_eq!(resolved_asset_index_builds_for_tests(), builds + 1);

        // A hit is still verified at lookup time: a file deleted after the
        // snapshot is not returned.
        std::fs::remove_file(&file).unwrap();
        let third = resolve_cached_asset_path_in(&fx.cache, url, &ctx);
        assert_eq!(third, None);
    }

    /// Regression: a lookup before the download lands must not leave a
    /// stale miss that hides the file for the rest of the TTL window.
    #[test]
    fn resolve_finds_asset_written_after_a_miss_without_waiting_for_ttl() {
        reset_resolved_asset_index_for_tests();
        let fx = Fixture::new("stale-miss");
        let ctx = test_context();

        let url = "https://example.com/early.webp";
        assert_eq!(resolve_cached_asset_path_in(&fx.cache, url, &ctx), None);
        let builds = resolved_asset_index_builds_for_tests();

        let file = hashed_file(&fx, url, ".webp");
        std::fs::write(&file, b"img").unwrap();
        // The window hears of every download it asked for.
        forget_asset_miss(url);
        assert_eq!(
            resolve_cached_asset_path_in(&fx.cache, url, &ctx),
            Some(file.canonicalize().unwrap())
        );

        // Same in a workspace dir created after the snapshot was taken.
        let url = "https://example.com/late.png";
        assert_eq!(resolve_cached_asset_path_in(&fx.cache, url, &ctx), None);
        let late_ws = fx.cache.join("late_ws");
        std::fs::create_dir_all(&late_ws).unwrap();
        let hashed = late_ws.join(format!("{}.png", hashed_cache_key("late_ws", url)));
        std::fs::write(&hashed, b"img").unwrap();
        forget_asset_miss(url);
        assert_eq!(
            resolve_cached_asset_path_in(&fx.cache, url, &ctx),
            Some(hashed.canonicalize().unwrap())
        );
        assert_eq!(resolved_asset_index_builds_for_tests(), builds);
    }

    fn asset_probes() -> usize {
        ASSET_PROBES.with(std::cell::Cell::get)
    }

    /// Row binds ask for URLs that have no file yet on every scroll: a miss
    /// probes the disk once, until the TTL passes or the download lands.
    #[test]
    fn perf_guard_repeated_asset_misses_probe_the_disk_once() {
        reset_resolved_asset_index_for_tests();
        let fx = Fixture::new("miss-memo");
        let ctx = test_context();
        let url = "https://example.com/not-yet.png";

        let before = asset_probes();
        for _ in 0..8 {
            assert_eq!(resolve_cached_asset_path_in(&fx.cache, url, &ctx), None);
        }
        assert_eq!(asset_probes() - before, 1, "a miss is remembered");

        let file = hashed_file(&fx, url, ".png");
        std::fs::write(&file, b"img").unwrap();
        forget_asset_miss(url);
        assert_eq!(
            resolve_cached_asset_path_in(&fx.cache, url, &ctx),
            Some(file.canonicalize().unwrap())
        );
    }

    #[test]
    fn a_remembered_miss_answers_only_for_its_cache_root() {
        reset_resolved_asset_index_for_tests();
        let first = Fixture::new("miss-root-a");
        let second = Fixture::new("miss-root-b");
        let ctx = test_context();
        let url = "https://example.com/per-root.png";
        assert_eq!(resolve_cached_asset_path_in(&first.cache, url, &ctx), None);
        let file = hashed_file(&second, url, ".png");
        std::fs::write(&file, b"img").unwrap();
        assert_eq!(
            resolve_cached_asset_path_in(&second.cache, url, &ctx),
            Some(file.canonicalize().unwrap())
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escaping_cache_dir_inside_workspace_dir() {
        reset_resolved_asset_index_for_tests();
        let fx = Fixture::new("symlink-ws");
        let url = "https://example.com/symlink.png";
        std::os::unix::fs::symlink(&fx.secret, hashed_file(&fx, url, ".png")).unwrap();
        let found = resolve_cached_asset_path_in(&fx.cache, url, &test_context());
        assert_eq!(found, None);
    }
}

#[cfg(test)]
mod texture_cache_tests {
    use super::*;

    /// A texture of `side` x `side` pixels: `side * side * 4` budgeted bytes.
    fn texture(side: i32) -> CacheEntry {
        let pixbuf = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, side, side)
            .expect("allocate pixbuf");
        gtk::gdk::Texture::for_pixbuf(&pixbuf)
    }

    fn path(name: &str) -> PathBuf {
        PathBuf::from(name)
    }

    fn has(cache: &mut BoundedTextureCache, name: &str) -> bool {
        cache.get(&path(name)).is_some()
    }

    #[test]
    fn evicts_least_recently_used_entries_to_stay_within_the_byte_budget() {
        // Room for two 16x16 textures (1 KiB each), not three.
        let mut cache = BoundedTextureCache::with_limits(100, 2 * 1024);
        cache.insert(path("a"), texture(16));
        cache.insert(path("b"), texture(16));
        assert!(has(&mut cache, "a"), "touch a so b is the oldest");
        cache.insert(path("c"), texture(16));
        assert!(!has(&mut cache, "b"));
        assert!(has(&mut cache, "a") && has(&mut cache, "c"));
        assert_eq!(cache.bytes, 2 * 1024);
    }

    #[test]
    fn one_large_texture_evicts_as_many_entries_as_it_needs() {
        let mut cache = BoundedTextureCache::with_limits(100, 4 * 1024);
        for name in ["a", "b", "c"] {
            cache.insert(path(name), texture(16));
        }
        // 32x32 is 4 KiB: the whole budget.
        cache.insert(path("big"), texture(32));
        assert_eq!(cache.entries.len(), 1);
        assert!(has(&mut cache, "big"));
        assert_eq!(cache.bytes, 4 * 1024);
    }

    #[test]
    fn a_texture_over_the_budget_is_kept_alone() {
        let mut cache = BoundedTextureCache::with_limits(100, 1024);
        cache.insert(path("a"), texture(16));
        cache.insert(path("huge"), texture(64));
        assert!(!has(&mut cache, "a"));
        assert!(has(&mut cache, "huge"));
        cache.insert(path("b"), texture(16));
        assert!(!has(&mut cache, "huge"));
        assert_eq!(cache.bytes, 1024);
    }

    #[test]
    fn replacing_an_entry_swaps_its_bytes_and_clear_resets_them() {
        let mut cache = BoundedTextureCache::with_limits(100, 8 * 1024);
        cache.insert(path("a"), texture(16));
        cache.insert(path("a"), texture(32));
        assert_eq!(cache.bytes, 4 * 1024);
        assert_eq!(cache.entries.len(), 1);
        cache.clear();
        assert_eq!(cache.bytes, 0);
        assert!(!has(&mut cache, "a"));
    }

    #[test]
    fn the_entry_cap_still_applies() {
        let mut cache = BoundedTextureCache::with_limits(2, usize::MAX);
        for name in ["a", "b", "c"] {
            cache.insert(path(name), texture(4));
        }
        assert!(!has(&mut cache, "a"));
        assert!(has(&mut cache, "b") && has(&mut cache, "c"));
    }
}

/// Static textures decoded off the GTK thread.
///
/// A worker reads each file once, checks the decode budget on those bytes
/// and decodes the same bytes, so a cache prune or atomic rename between
/// check and decode cannot hand the loader another file. Results come back
/// to the GTK thread, which alone fills the texture caches and paints.
pub(crate) mod decode {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::hash::Hash;
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::rc::{Rc, Weak};
    use std::time::{Duration, Instant};

    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use gtk::{gdk, gio, glib};

    use super::{
        BoundedTextureCache, PREVIEW_TEXTURE_CACHE, REACTION_TEXTURE_CACHE, TEXTURE_CACHE,
    };

    /// Two physical pixels per logical pixel for the widest inline preview.
    const PREVIEW_MAX_SIDE: i32 = 1200;

    /// Decodes running at once: each may be a sandboxed glycin subprocess,
    /// and GIO's worker pool is shared with file I/O.
    pub(crate) const MAX_IN_FLIGHT: usize = 3;
    /// Retries of a transient failure (missing file, read error).
    pub(crate) const MAX_TRANSIENT_RETRIES: u32 = 1;
    pub(crate) const RETRY_DELAY: Duration = Duration::from_secs(2);
    /// How long a key whose retries ran out is refused before trying again.
    pub(crate) const TRANSIENT_COOLDOWN: Duration = Duration::from_secs(30);
    const MAX_FAILED: usize = 4096;
    /// Largest file a worker reads. Downloads are capped at this size.
    pub(crate) const MAX_ASSET_BYTES: usize = crate::slack::MAX_PREVIEW_IMAGE_BYTES;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum DecodeError {
        /// Decoding again cannot help: over budget, too large, corrupt or an
        /// unsupported format.
        Permanent(String),
        /// The file may be back shortly: missing (pruned and re-downloaded)
        /// or unreadable for now.
        Transient(String),
    }

    /// How an image is decoded. Part of the dedupe key, so scaled decodes
    /// can join later without sharing a full-size result.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub(crate) enum TextureSpec {
        Full,
        /// A static inline preview, capped at HiDPI display dimensions.
        Preview,
        /// A reaction emoji: small PNG and JPEG at full size, anything else
        /// scaled to [`crate::timeline::reactions::REACTION_EMOJI_SIZE`] in
        /// the worker.
        Reaction,
        /// A GIF or WebP loaded as an animation, by gdk-pixbuf's own task
        /// thread. One per file: players per display size share it.
        Animation,
    }

    impl TextureSpec {
        fn cache(self) -> Option<&'static std::thread::LocalKey<RefCell<BoundedTextureCache>>> {
            match self {
                Self::Full => Some(&TEXTURE_CACHE),
                Self::Preview => Some(&PREVIEW_TEXTURE_CACHE),
                Self::Reaction => Some(&REACTION_TEXTURE_CACHE),
                Self::Animation => None,
            }
        }

        /// The cached texture of `path` for this spec. Animations are not
        /// cached here; their players are (see [`crate::animated_image`]).
        pub(crate) fn cached(self, path: &Path) -> Option<gdk::Texture> {
            let texture = self.cache()?.with(|cache| cache.borrow_mut().get(path));
            if texture.is_some() || self != Self::Preview {
                return texture;
            }
            TEXTURE_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                let full = cache.entries.get(path)?;
                if full.width().max(full.height()) > PREVIEW_MAX_SIDE {
                    return None;
                }
                cache.get(path)
            })
        }
    }

    /// What a decode produced.
    #[derive(Debug, Clone)]
    pub(crate) enum Decoded {
        Texture(gdk::Texture),
        /// An animation and the frames in one loop of it, counted from its
        /// headers in the worker (`None` when they could not say).
        Animation(gdk_pixbuf::PixbufAnimation, Option<u32>),
        /// An animation request found a single frame: decode it as a still.
        Still,
    }

    fn lookup(key: &TextureKey) -> Option<Decoded> {
        if key.spec == TextureSpec::Animation {
            return crate::animated_image::is_known_static(&key.path).then_some(Decoded::Still);
        }
        key.spec.cached(&key.path).map(Decoded::Texture)
    }

    fn store(key: &TextureKey, decoded: &Decoded) {
        match decoded {
            Decoded::Texture(texture) => {
                if let Some(cache) = key.spec.cache() {
                    cache.with(|cache| {
                        cache.borrow_mut().insert(key.path.clone(), texture.clone());
                    });
                }
            }
            Decoded::Still => crate::animated_image::remember_static(&key.path),
            // Held by its players only: a WebP animation keeps every frame.
            Decoded::Animation(..) => {}
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    pub(crate) struct TextureKey {
        pub(crate) path: PathBuf,
        pub(crate) spec: TextureSpec,
    }

    pub(crate) type Done<T> = Box<dyn FnOnce(Result<T, DecodeError>)>;
    /// Told that a decode a waiter asked for failed for good.
    pub(crate) type Fail = Box<dyn FnOnce(&DecodeError)>;
    type Lookup<K, T> = Box<dyn Fn(&K) -> Option<T>>;
    type Store<K, T> = Box<dyn Fn(&K, &T)>;
    pub(crate) type Timer = Box<dyn FnOnce()>;

    /// Where decodes run. `spawn` and `after` must call back later on the
    /// GTK thread, never from inside the call itself.
    pub(crate) trait DecodeExecutor<K, T> {
        fn spawn(&self, key: K, done: Done<T>);
        fn after(&self, delay: Duration, fire: Timer);
        fn now(&self) -> Instant;
    }

    /// A waiter's liveness and generation. The requester keeps the ticket;
    /// dropping it kills its waiters and [`DecodeTicket::invalidate`] makes
    /// them stale. Results for either are still cached, never applied.
    #[derive(Debug, Clone, Default)]
    pub(crate) struct DecodeTicket(Rc<Cell<u64>>);

    impl DecodeTicket {
        pub(crate) fn invalidate(&self) {
            self.0.set(self.0.get().wrapping_add(1));
        }
    }

    struct Waiter<T> {
        ticket: Weak<Cell<u64>>,
        generation: u64,
        deliver: Box<dyn FnOnce(&T)>,
        fail: Option<Fail>,
    }

    impl<T> Waiter<T> {
        fn is_current(&self) -> bool {
            self.ticket
                .upgrade()
                .is_some_and(|generation| generation.get() == self.generation)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum JobState {
        Queued,
        Running,
        AwaitingRetry,
    }

    struct Job<T> {
        waiters: Vec<Waiter<T>>,
        state: JobState,
        retries: u32,
    }

    /// How a decode ended for the waiters it had.
    enum Settled<T> {
        Decoded(T, Vec<Waiter<T>>),
        /// Failed for good: permanent, or transient with the retries spent.
        Failed(DecodeError, Vec<Waiter<T>>),
    }

    #[derive(Debug, Clone, Copy)]
    enum Failure {
        Permanent,
        TransientUntil(Instant),
    }

    /// What a request found.
    pub(crate) enum Requested<T> {
        /// Already cached: apply it now.
        Ready(T),
        /// Queued or joined a running decode; `deliver` runs on completion
        /// if the ticket is still current.
        Pending,
        /// Known to fail; show the empty placeholder.
        Failed,
    }

    struct State<K, T> {
        executor: Rc<dyn DecodeExecutor<K, T>>,
        lookup: Lookup<K, T>,
        store: Store<K, T>,
        /// Bumped by [`Scheduler::reset`]; older completions are dropped.
        epoch: u64,
        /// Decodes executing, whatever their epoch.
        running: usize,
        jobs: HashMap<K, Job<T>>,
        /// Queued keys; the last requested is dispatched first, since it is
        /// what was bound most recently.
        queue: Vec<K>,
        failed: HashMap<K, Failure>,
    }

    /// Deduplicating decode queue with at most [`MAX_IN_FLIGHT`] decodes
    /// running. GTK-free, so tests drive it with a [`ManualExecutor`].
    pub(crate) struct Scheduler<K, T> {
        state: Rc<RefCell<State<K, T>>>,
    }

    impl<K, T> Clone for Scheduler<K, T> {
        fn clone(&self) -> Self {
            Self {
                state: self.state.clone(),
            }
        }
    }

    impl<K: Clone + Eq + Hash + 'static, T: Clone + 'static> Scheduler<K, T> {
        pub(crate) fn new(
            executor: Rc<dyn DecodeExecutor<K, T>>,
            lookup: impl Fn(&K) -> Option<T> + 'static,
            store: impl Fn(&K, &T) + 'static,
        ) -> Self {
            Self {
                state: Rc::new(RefCell::new(State {
                    executor,
                    lookup: Box::new(lookup),
                    store: Box::new(store),
                    epoch: 0,
                    running: 0,
                    jobs: HashMap::new(),
                    queue: Vec::new(),
                    failed: HashMap::new(),
                })),
            }
        }

        /// Asks for `key` on behalf of `ticket`'s current generation.
        pub(crate) fn request(
            &self,
            key: K,
            ticket: &DecodeTicket,
            deliver: impl FnOnce(&T) + 'static,
        ) -> Requested<T> {
            self.request_notifying(key, ticket, deliver, None)
        }

        /// [`Scheduler::request`], where `fail` also hears of a decode that
        /// fails after this returned [`Requested::Pending`], for a caller
        /// that cannot leave its user waiting on an image that never comes.
        pub(crate) fn request_notifying(
            &self,
            key: K,
            ticket: &DecodeTicket,
            deliver: impl FnOnce(&T) + 'static,
            fail: Option<Fail>,
        ) -> Requested<T> {
            let mut state = self.state.borrow_mut();
            if let Some(value) = (state.lookup)(&key) {
                return Requested::Ready(value);
            }
            match state.failed.get(&key) {
                Some(Failure::Permanent) => return Requested::Failed,
                Some(Failure::TransientUntil(until)) => {
                    if state.executor.now() < *until {
                        return Requested::Failed;
                    }
                    state.failed.remove(&key);
                }
                None => {}
            }
            let waiter = Waiter {
                ticket: Rc::downgrade(&ticket.0),
                generation: ticket.0.get(),
                deliver: Box::new(deliver),
                fail,
            };
            let job = state.jobs.entry(key.clone()).or_insert_with(|| Job {
                waiters: Vec::new(),
                state: JobState::Queued,
                retries: 0,
            });
            job.waiters.retain(Waiter::is_current);
            job.waiters.push(waiter);
            if job.state == JobState::Queued {
                // Re-requesting moves the key to the front of the line.
                state.queue.retain(|queued| queued != &key);
                state.queue.push(key);
            }
            self.pump(&mut state);
            Requested::Pending
        }

        /// Whether `key` is known to fail right now.
        pub(crate) fn is_failed(&self, key: &K) -> bool {
            let state = self.state.borrow();
            match state.failed.get(key) {
                Some(Failure::Permanent) => true,
                Some(Failure::TransientUntil(until)) => state.executor.now() < *until,
                None => false,
            }
        }

        /// Forgets known failures and results in progress: decodes already
        /// running finish, but are neither cached nor delivered. Waiters
        /// still current are queued afresh, so no visible image is left
        /// waiting on a dropped result.
        pub(crate) fn reset(&self) {
            let mut state = self.state.borrow_mut();
            state.epoch = state.epoch.wrapping_add(1);
            state.failed.clear();
            state.queue.clear();
            let mut requeued = Vec::new();
            state.jobs.retain(|key, job| {
                job.waiters.retain(Waiter::is_current);
                job.state = JobState::Queued;
                job.retries = 0;
                let keep = !job.waiters.is_empty();
                if keep {
                    requeued.push(key.clone());
                }
                keep
            });
            state.queue = requeued;
            self.pump(&mut state);
        }

        fn pump(&self, state: &mut State<K, T>) {
            while state.running < MAX_IN_FLIGHT {
                let Some(key) = state.queue.pop() else {
                    return;
                };
                let Some(job) = state.jobs.get_mut(&key) else {
                    continue;
                };
                job.waiters.retain(Waiter::is_current);
                if job.waiters.is_empty() {
                    // Scrolled past before its turn: skip the decode.
                    state.jobs.remove(&key);
                    continue;
                }
                job.state = JobState::Running;
                state.running += 1;
                let weak = Rc::downgrade(&self.state);
                let epoch = state.epoch;
                let done_key = key.clone();
                state.executor.spawn(
                    key,
                    Box::new(move |result| {
                        if let Some(state) = weak.upgrade() {
                            Scheduler { state }.complete(epoch, done_key, result);
                        }
                    }),
                );
            }
        }

        fn complete(&self, epoch: u64, key: K, result: Result<T, DecodeError>) {
            let delivery = {
                let mut state = self.state.borrow_mut();
                state.running = state.running.saturating_sub(1);
                let delivery = if epoch == state.epoch {
                    self.settle(&mut state, key, result)
                } else {
                    None
                };
                self.pump(&mut state);
                delivery
            };
            // Outside the borrow: a delivery may request more textures.
            match delivery {
                Some(Settled::Decoded(value, waiters)) => {
                    for waiter in waiters.into_iter().filter(Waiter::is_current) {
                        (waiter.deliver)(&value);
                    }
                }
                Some(Settled::Failed(error, waiters)) => {
                    for waiter in waiters.into_iter().filter(Waiter::is_current) {
                        if let Some(fail) = waiter.fail {
                            fail(&error);
                        }
                    }
                }
                None => {}
            }
        }

        fn settle(
            &self,
            state: &mut State<K, T>,
            key: K,
            result: Result<T, DecodeError>,
        ) -> Option<Settled<T>> {
            match result {
                Ok(value) => {
                    (state.store)(&key, &value);
                    let job = state.jobs.remove(&key)?;
                    Some(Settled::Decoded(value, job.waiters))
                }
                Err(DecodeError::Transient(message)) => {
                    let job = state.jobs.get_mut(&key)?;
                    if job.retries < MAX_TRANSIENT_RETRIES {
                        job.retries += 1;
                        job.state = JobState::AwaitingRetry;
                        let weak = Rc::downgrade(&self.state);
                        let epoch = state.epoch;
                        state.executor.after(
                            RETRY_DELAY,
                            Box::new(move || {
                                if let Some(state) = weak.upgrade() {
                                    Scheduler { state }.retry(epoch, key);
                                }
                            }),
                        );
                        None
                    } else {
                        let job = state.jobs.remove(&key)?;
                        let until = state.executor.now() + TRANSIENT_COOLDOWN;
                        remember_failure(state, key, Failure::TransientUntil(until));
                        Some(Settled::Failed(
                            DecodeError::Transient(message),
                            job.waiters,
                        ))
                    }
                }
                Err(DecodeError::Permanent(message)) => {
                    let job = state.jobs.remove(&key);
                    remember_failure(state, key, Failure::Permanent);
                    Some(Settled::Failed(
                        DecodeError::Permanent(message),
                        job?.waiters,
                    ))
                }
            }
        }

        fn retry(&self, epoch: u64, key: K) {
            let mut state = self.state.borrow_mut();
            if epoch != state.epoch {
                return;
            }
            let Some(job) = state.jobs.get_mut(&key) else {
                return;
            };
            if job.state != JobState::AwaitingRetry {
                return;
            }
            job.state = JobState::Queued;
            state.queue.push(key);
            self.pump(&mut state);
        }
    }

    fn remember_failure<K: Eq + Hash, T>(state: &mut State<K, T>, key: K, failure: Failure) {
        if state.failed.len() >= MAX_FAILED {
            state.failed.clear();
        }
        state.failed.insert(key, failure);
    }

    /// Decodes the still `key` as its spec asks. Runs on a worker thread.
    /// Animations load through [`load_animation`] instead.
    pub(crate) fn decode_key(key: &TextureKey) -> Result<gdk::Texture, DecodeError> {
        match key.spec {
            TextureSpec::Full => decode_texture_file(&key.path),
            TextureSpec::Preview => decode_preview_texture(&key.path),
            TextureSpec::Reaction => {
                let bytes = read_within_budget(&key.path)?;
                crate::timeline::reactions::decode_reaction_bytes(bytes, &key.path)
            }
            TextureSpec::Animation => Err(DecodeError::Permanent(
                "animations are not decoded to a texture".into(),
            )),
        }
    }

    /// Reads `path` once and checks the decode budget on those bytes, which
    /// are then the only ones decoded. Formats the header parser does not
    /// know fall back to gdk-pixbuf's probe here, in the worker.
    fn read_within_budget(path: &Path) -> Result<Vec<u8>, DecodeError> {
        let bytes = read_capped(path, MAX_ASSET_BYTES)?;
        if !crate::animated_image::bytes_within_decode_budget(&bytes, path) {
            return Err(DecodeError::Permanent("over the decode budget".into()));
        }
        Ok(bytes)
    }

    /// Reads `path` once, checks the decode budget on those bytes and
    /// decodes them. Runs on a worker thread.
    pub(crate) fn decode_texture_file(path: &Path) -> Result<gdk::Texture, DecodeError> {
        decode_texture_bytes(read_within_budget(path)?, path)
    }

    /// GTK's own loaders decode `bytes` at full size, unless the image needs
    /// a rotation they would ignore (see `image_header::needs_reorientation`).
    fn decode_texture_bytes(bytes: Vec<u8>, path: &Path) -> Result<gdk::Texture, DecodeError> {
        if crate::image_header::needs_reorientation(&mut std::io::Cursor::new(&bytes)) {
            return decode_pixbuf_texture(bytes, path, "oriented", None);
        }
        crate::debug::trace_image_decode(
            "texture",
            path,
            crate::debug::ImageLoader::Texture,
            || gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)),
        )
        .map_err(|error| classify_glib_error(&error))
    }

    fn preview_size(width: i32, height: i32) -> (i32, i32) {
        if width.max(height) <= PREVIEW_MAX_SIDE {
            return (width, height);
        }
        crate::timeline::reactions::fit_within(width, height, PREVIEW_MAX_SIDE)
    }

    fn decode_preview_texture(path: &Path) -> Result<gdk::Texture, DecodeError> {
        let bytes = read_within_budget(path)?;
        let header = crate::image_header::header(&mut std::io::Cursor::new(&bytes));
        if header.is_some_and(|(_, width, height)| width.max(height) <= PREVIEW_MAX_SIDE as u32) {
            return decode_texture_bytes(bytes, path);
        }
        // Only a format whose size the header vouches for is scaled while it
        // loads; anything else loads as it is and is scaled afterwards.
        decode_pixbuf_texture(bytes, path, "preview", Some(header.is_some()))
    }

    /// Decodes `bytes` through gdk-pixbuf, upright. `preview` caps the
    /// result at [`PREVIEW_MAX_SIDE`]; `Some(true)` also lets the loader
    /// scale while decoding.
    fn decode_pixbuf_texture(
        bytes: Vec<u8>,
        path: &Path,
        label: &str,
        preview: Option<bool>,
    ) -> Result<gdk::Texture, DecodeError> {
        let bytes = glib::Bytes::from_owned(bytes);
        let pixbuf = crate::debug::trace_image_decode(
            label,
            path,
            crate::debug::ImageLoader::Pixbuf,
            || {
                let stream = gio::MemoryInputStream::from_bytes(&bytes);
                if preview == Some(true) {
                    gdk_pixbuf::Pixbuf::from_stream_at_scale(
                        &stream,
                        PREVIEW_MAX_SIDE,
                        PREVIEW_MAX_SIDE,
                        true,
                        gio::Cancellable::NONE,
                    )
                } else {
                    gdk_pixbuf::Pixbuf::from_stream(&stream, gio::Cancellable::NONE)
                }
            },
        )
        .map_err(|error| classify_glib_error(&error))?;
        let pixbuf = crate::timeline::reactions::upright(pixbuf);
        let size = match preview {
            Some(_) => preview_size(pixbuf.width(), pixbuf.height()),
            None => (pixbuf.width(), pixbuf.height()),
        };
        let pixbuf = if size == (pixbuf.width(), pixbuf.height()) {
            pixbuf
        } else {
            pixbuf
                .scale_simple(size.0, size.1, gdk_pixbuf::InterpType::Bilinear)
                .ok_or_else(|| DecodeError::Permanent("could not scale image preview".into()))?
        };
        Ok(crate::timeline::reactions::memory_texture(&pixbuf))
    }

    fn read_capped(path: &Path, cap: usize) -> Result<Vec<u8>, DecodeError> {
        let transient = |error: std::io::Error| DecodeError::Transient(error.to_string());
        let file = std::fs::File::open(path).map_err(transient)?;
        let limit = u64::try_from(cap).unwrap_or(u64::MAX).saturating_add(1);
        let mut bytes = Vec::new();
        file.take(limit)
            .read_to_end(&mut bytes)
            .map_err(transient)?;
        if bytes.len() > cap {
            return Err(DecodeError::Permanent(format!("larger than {cap} bytes")));
        }
        Ok(bytes)
    }

    /// File errors may clear once the asset is downloaded again; loader
    /// errors (`gdk-pixbuf-error`, `gdk-texture-error`) mean the bytes are bad.
    pub(crate) fn classify_glib_error(error: &glib::Error) -> DecodeError {
        if error.kind::<glib::FileError>().is_some() {
            DecodeError::Transient(error.to_string())
        } else {
            DecodeError::Permanent(error.to_string())
        }
    }

    /// An animation's encoded bytes and the frames in one loop of it.
    pub(crate) type AnimationBytes = (Vec<u8>, Option<u32>);

    /// The worker half of an animation load: reads `path` once, judges the
    /// budget on those bytes and counts their frames from the headers.
    /// `None` for a still, which needs no animation decoder; otherwise the
    /// bytes and the frames in one loop.
    pub(crate) fn read_animation(path: &Path) -> Result<Option<AnimationBytes>, DecodeError> {
        let bytes = read_within_budget(path)?;
        let frames = crate::image_header::loop_frame_count(&mut std::io::Cursor::new(&bytes));
        Ok((frames != Some(1)).then_some((bytes, frames)))
    }

    fn animated_or_still(animation: gdk_pixbuf::PixbufAnimation, frames: Option<u32>) -> Decoded {
        if animation.is_static_image() {
            Decoded::Still
        } else {
            Decoded::Animation(animation, frames)
        }
    }

    /// Loads the animation at `path`: the bytes are read and judged in a
    /// worker, then those same bytes are decoded by gdk-pixbuf's task
    /// thread. Completes on the GTK thread.
    async fn load_animation(path: PathBuf) -> Result<Decoded, DecodeError> {
        let Some((bytes, frames)) = gio::spawn_blocking(move || read_animation(&path))
            .await
            .unwrap_or_else(|_| Err(DecodeError::Permanent("read panicked".into())))?
        else {
            return Ok(Decoded::Still);
        };
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
        gdk_pixbuf::PixbufAnimation::from_stream_future(&stream)
            .await
            .map(|animation| animated_or_still(animation, frames))
            .map_err(|error| classify_glib_error(&error))
    }

    /// Decodes on GIO's blocking pool and completes on the GTK thread.
    struct GioExecutor;

    impl DecodeExecutor<TextureKey, Decoded> for GioExecutor {
        fn spawn(&self, key: TextureKey, done: Done<Decoded>) {
            glib::spawn_future_local(async move {
                let result = if key.spec == TextureSpec::Animation {
                    load_animation(key.path).await
                } else {
                    gio::spawn_blocking(move || decode_key(&key))
                        .await
                        .unwrap_or_else(|_| Err(DecodeError::Permanent("decode panicked".into())))
                        .map(Decoded::Texture)
                };
                done(result);
            });
        }

        fn after(&self, delay: Duration, fire: Timer) {
            glib::timeout_add_local_once(delay, fire);
        }

        fn now(&self) -> Instant {
            Instant::now()
        }
    }

    type ImageScheduler = Scheduler<TextureKey, Decoded>;

    fn image_scheduler(executor: Rc<dyn DecodeExecutor<TextureKey, Decoded>>) -> ImageScheduler {
        Scheduler::new(executor, lookup, store)
    }

    thread_local! {
        static SCHEDULER: RefCell<Option<ImageScheduler>> = const { RefCell::new(None) };
    }

    fn scheduler() -> ImageScheduler {
        SCHEDULER.with(|slot| {
            slot.borrow_mut()
                .get_or_insert_with(|| image_scheduler(Rc::new(GioExecutor)))
                .clone()
        })
    }

    fn texture_key(path: &Path, spec: TextureSpec) -> TextureKey {
        TextureKey {
            path: path.to_path_buf(),
            spec,
        }
    }

    /// The texture of `path` decoded as `spec` asks: [`Requested::Ready`]
    /// from the cache, or decoded off the GTK thread and passed to `deliver`
    /// while `ticket` stays current.
    pub(crate) fn request_texture(
        path: &Path,
        spec: TextureSpec,
        ticket: &DecodeTicket,
        deliver: impl FnOnce(&gdk::Texture) + 'static,
    ) -> Requested<gdk::Texture> {
        request_texture_notifying(path, spec, ticket, deliver, None)
    }

    /// [`request_texture`], where `fail` hears of a decode that fails after
    /// this returned [`Requested::Pending`].
    pub(crate) fn request_texture_notifying(
        path: &Path,
        spec: TextureSpec,
        ticket: &DecodeTicket,
        deliver: impl FnOnce(&gdk::Texture) + 'static,
        fail: Option<Fail>,
    ) -> Requested<gdk::Texture> {
        let deliver = move |decoded: &Decoded| {
            if let Decoded::Texture(texture) = decoded {
                deliver(texture);
            }
        };
        let requested =
            scheduler().request_notifying(texture_key(path, spec), ticket, deliver, fail);
        match requested {
            Requested::Ready(Decoded::Texture(texture)) => Requested::Ready(texture),
            Requested::Pending => Requested::Pending,
            Requested::Ready(_) | Requested::Failed => Requested::Failed,
        }
    }

    /// Loads the GIF or WebP at `path` as an animation, off the GTK thread:
    /// [`Requested::Ready`] with [`Decoded::Still`] when it is known to hold
    /// one frame, else `deliver` gets [`Decoded::Animation`] (or `Still`)
    /// while `ticket` stays current. Animations are not cached here, so each
    /// request on a miss loads the file again; concurrent ones share the load.
    pub(crate) fn request_animation(
        path: &Path,
        ticket: &DecodeTicket,
        deliver: impl FnOnce(&Decoded) + 'static,
    ) -> Requested<Decoded> {
        scheduler().request(texture_key(path, TextureSpec::Animation), ticket, deliver)
    }

    /// Whether decoding `path` as `spec` is known to fail, so a row can skip
    /// the placeholder.
    pub(crate) fn texture_failed(path: &Path, spec: TextureSpec) -> bool {
        scheduler().is_failed(&texture_key(path, spec))
    }

    pub(crate) fn reset_texture_decodes() {
        SCHEDULER.with(|slot| {
            if let Some(scheduler) = slot.borrow().as_ref() {
                scheduler.reset();
            }
        });
    }

    /// Runs `apply` with the full-size texture of `path`: now when cached,
    /// else once a worker has decoded it. Not gated on mapping, so it suits
    /// a single persistent widget; one that is reused for other content must
    /// check in `apply` that the result is still wanted.
    pub(crate) fn with_texture(path: &Path, apply: impl FnOnce(&gdk::Texture) + 'static) {
        if let Some(texture) = TextureSpec::Full.cached(path) {
            apply(&texture);
            return;
        }
        let ticket = DecodeTicket::default();
        let alive = ticket.clone();
        // Missed the cache just now, so this is pending or known to fail.
        let _ = request_texture(path, TextureSpec::Full, &ticket, move |texture| {
            // The waiter owns its ticket, so it stays current until then.
            let _alive = alive;
            apply(texture);
        });
    }

    /// Shows the full-size texture of `path` as `avatar`'s custom image: at
    /// once when cached, else decoded off the GTK thread while the avatar is
    /// mapped. The avatar keeps its fixed size and its initials until then.
    pub(crate) fn set_avatar_image_when_mapped(avatar: &adw::Avatar, path: &Path) {
        if let Some(texture) = TextureSpec::Full.cached(path) {
            avatar.set_custom_image(Some(&texture));
            return;
        }
        if texture_failed(path, TextureSpec::Full) {
            return;
        }
        let ticket = DecodeTicket::default();
        let on_map = ticket.clone();
        let path = path.to_path_buf();
        avatar.connect_map(move |avatar| {
            if avatar.custom_image().is_some() {
                return;
            }
            let weak = avatar.downgrade();
            let requested = request_texture(&path, TextureSpec::Full, &on_map, move |texture| {
                if let Some(avatar) = weak.upgrade() {
                    avatar.set_custom_image(Some(texture));
                }
            });
            if let Requested::Ready(texture) = requested {
                avatar.set_custom_image(Some(&texture));
            }
        });
        avatar.connect_unmap(move |_| ticket.invalidate());
    }

    mod imp {
        use std::cell::{Cell, RefCell};

        use gtk::prelude::*;
        use gtk::subclass::prelude::*;
        use gtk::{gdk, glib};

        #[derive(Default)]
        pub struct DeferredPaintable {
            /// The decoded texture or animation player, once it arrives.
            pub(super) content: RefCell<Option<gdk::Paintable>>,
            /// Forwards a player's frames as this paintable's own.
            pub(super) frames: RefCell<Option<glib::SignalHandlerId>>,
            /// Whether the owning picture is currently mapped on screen.
            pub(super) mapped: Cell<bool>,
            /// Size the image's header declares, shown until it decodes.
            pub(super) declared: Cell<(i32, i32)>,
            /// Longest side the intrinsic size is fitted to; 0 keeps it.
            pub(super) fit: Cell<i32>,
        }

        impl DeferredPaintable {
            pub(super) fn size(&self) -> (i32, i32) {
                let (width, height) = self
                    .content
                    .borrow()
                    .as_ref()
                    .map_or(self.declared.get(), |content| {
                        (content.intrinsic_width(), content.intrinsic_height())
                    });
                let fit = self.fit.get();
                if fit > 0 && width > 0 && height > 0 {
                    crate::timeline::reactions::fit_within(width, height, fit)
                } else {
                    (width, height)
                }
            }
        }

        #[glib::object_subclass]
        impl ObjectSubclass for DeferredPaintable {
            const NAME: &'static str = "ConduitDeferredPaintable";
            type Type = super::DeferredPaintable;
            type Interfaces = (gdk::Paintable,);
        }

        impl ObjectImpl for DeferredPaintable {
            fn dispose(&self) {
                if self.mapped.replace(false) {
                    if let Some(player) = self
                        .content
                        .borrow()
                        .as_ref()
                        .and_then(|c| c.downcast_ref::<crate::animated_image::AnimatedImage>())
                    {
                        player.viewer_unmapped();
                    }
                }
                // Players are shared: do not leave a handler on one.
                if let (Some(content), Some(handler)) =
                    (self.content.borrow().as_ref(), self.frames.take())
                {
                    content.disconnect(handler);
                }
            }
        }

        impl PaintableImpl for DeferredPaintable {
            fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
                if let Some(content) = self.content.borrow().as_ref() {
                    content.snapshot(snapshot, width, height);
                }
            }

            fn intrinsic_width(&self) -> i32 {
                self.size().0
            }

            fn intrinsic_height(&self) -> i32 {
                self.size().1
            }
        }
    }

    glib::wrapper! {
        /// An image that paints nothing at its declared size until its
        /// texture or animation arrives, then paints in place: a picture
        /// showing it keeps its layout and its row is never rebound. With a
        /// fit, both sizes are fitted to it and GTK scales when it paints.
        pub struct DeferredPaintable(ObjectSubclass<imp::DeferredPaintable>)
            @implements gdk::Paintable;
    }

    impl DeferredPaintable {
        fn new(declared: (i32, i32), fit: i32) -> Self {
            let paintable: Self = glib::Object::new();
            paintable.imp().declared.set(declared);
            paintable.imp().fit.set(fit);
            paintable
        }

        /// `content`, laid out as if its longest side were `fit`.
        pub(crate) fn fitted(content: &gdk::Paintable, fit: i32) -> Self {
            let paintable = Self::new((0, 0), fit);
            paintable.set_content(content);
            paintable
        }

        /// The texture or player shown, once it has arrived.
        pub(crate) fn content(&self) -> Option<gdk::Paintable> {
            self.imp().content.borrow().clone()
        }

        fn set_mapped(&self, mapped: bool) {
            let imp = self.imp();
            if imp.mapped.replace(mapped) == mapped {
                return;
            }
            if let Some(player) = imp
                .content
                .borrow()
                .as_ref()
                .and_then(|c| c.downcast_ref::<crate::animated_image::AnimatedImage>())
            {
                if mapped {
                    player.viewer_mapped();
                } else {
                    player.viewer_unmapped();
                }
            }
        }

        /// Builds a [`gtk::Picture`] showing `paintable` and forwarding its
        /// map state so offscreen pooled [`crate::animated_image::AnimatedImage`]
        /// players pause their timers.
        pub(crate) fn picture_for(paintable: &Self) -> gtk::Picture {
            let picture = gtk::Picture::for_paintable(paintable);
            if picture.is_mapped() {
                paintable.set_mapped(true);
            }
            let weak = paintable.downgrade();
            {
                let weak = weak.clone();
                picture.connect_map(move |pic| {
                    if let Some(paintable) = weak.upgrade() {
                        if pic.paintable().as_ref() == Some(paintable.upcast_ref()) {
                            paintable.set_mapped(true);
                        }
                    }
                });
            }
            {
                let weak = weak.clone();
                picture.connect_unmap(move |_| {
                    if let Some(paintable) = weak.upgrade() {
                        paintable.set_mapped(false);
                    }
                });
            }
            picture.connect_paintable_notify(move |pic| {
                if let Some(paintable) = weak.upgrade() {
                    let matches = pic.paintable().as_ref() == Some(paintable.upcast_ref());
                    if !matches {
                        paintable.set_mapped(false);
                    } else if pic.is_mapped() {
                        paintable.set_mapped(true);
                    }
                }
            });
            picture
        }

        fn set_content(&self, content: &gdk::Paintable) {
            let imp = self.imp();
            let before = imp.size();
            let was_mapped = imp.mapped.get();
            if let Some(old) = imp.content.take() {
                if let Some(handler) = imp.frames.take() {
                    old.disconnect(handler);
                }
                if was_mapped {
                    if let Some(player) = old.downcast_ref::<crate::animated_image::AnimatedImage>()
                    {
                        player.viewer_unmapped();
                    }
                }
            }
            if !content.is::<gdk::Texture>() {
                let weak = self.downgrade();
                let handler = content.connect_invalidate_contents(move |_| {
                    if let Some(paintable) = weak.upgrade() {
                        paintable.invalidate_contents();
                    }
                });
                imp.frames.replace(Some(handler));
            }
            if was_mapped {
                if let Some(player) = content.downcast_ref::<crate::animated_image::AnimatedImage>()
                {
                    player.viewer_mapped();
                }
            }
            imp.content.replace(Some(content.clone()));
            if before != imp.size() {
                // Header unknown or wrong: the one case that relayouts.
                self.invalidate_size();
            }
            self.invalidate_contents();
        }
    }

    /// A preview of the static image at `path`. A cached texture shows at
    /// once; otherwise the picture holds a [`DeferredPaintable`] sized from
    /// the image header and requests the decode only while it is mapped.
    /// Unmapping makes the request stale, and mapping again requests it anew.
    pub(crate) fn deferred_texture_picture(path: &Path) -> gtk::Picture {
        if let Some(texture) = TextureSpec::Preview.cached(path) {
            return gtk::Picture::for_paintable(&texture);
        }
        deferred_picture(path, TextureSpec::Preview, 0, None)
    }

    /// A picture of `path` decoded as `spec` asks, waiting in a
    /// [`DeferredPaintable`] fitted to `fit` (0 for none) until mapped and
    /// decoded. With `animate_at`, a GIF or WebP first loads as an animation
    /// played for that display size, and only a still falls back to `spec`.
    /// Callers check the caches first.
    pub(crate) fn deferred_picture(
        path: &Path,
        spec: TextureSpec,
        fit: i32,
        animate_at: Option<i32>,
    ) -> gtk::Picture {
        let animate_at = animate_at.filter(|_| crate::animated_image::may_animate(path));
        let failed = match animate_at {
            Some(_) => texture_failed(path, TextureSpec::Animation),
            None => texture_failed(path, spec),
        };
        if failed {
            // Decoding again would not help.
            return gtk::Picture::new();
        }
        let declared = crate::image_metadata::metadata(path)
            .and_then(
                |crate::image_metadata::ImageMetadata { width, height, .. }| {
                    let (width, height) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
                    Some(match animate_at {
                        Some(size) => crate::animated_image::frame_size(width, height, size),
                        None if spec == TextureSpec::Preview => preview_size(width, height),
                        None => (width, height),
                    })
                },
            )
            .unwrap_or((0, 0));
        let paintable = DeferredPaintable::new(declared, fit);
        let picture = DeferredPaintable::picture_for(&paintable);
        let ticket = DecodeTicket::default();
        let request = DeferredRequest {
            target: paintable.downgrade(),
            path: path.to_path_buf(),
            spec,
            animate_at,
        };
        let on_map = ticket.clone();
        picture.connect_map(move |_| request.send(&on_map));
        picture.connect_unmap(move |_| ticket.invalidate());
        picture
    }

    /// What a [`DeferredPaintable`] waits for.
    #[derive(Clone)]
    struct DeferredRequest {
        target: glib::WeakRef<DeferredPaintable>,
        path: PathBuf,
        spec: TextureSpec,
        animate_at: Option<i32>,
    }

    impl DeferredRequest {
        fn send(&self, ticket: &DecodeTicket) {
            let Some(paintable) = self.target.upgrade() else {
                return;
            };
            if paintable.content().is_some() {
                return;
            }
            if let Some(size) = self.animate_at {
                if let Some(player) = crate::animated_image::existing_player(&self.path, size) {
                    paintable.set_content(&player);
                    return;
                }
                let request = self.clone();
                // Weak, so a dropped picture's request still dies with it.
                let next = Rc::downgrade(&ticket.0);
                let key = texture_key(&self.path, TextureSpec::Animation);
                let requested = scheduler().request(key, ticket, move |decoded| {
                    if let Some(next) = next.upgrade() {
                        request.animation_arrived(decoded, &DecodeTicket(next));
                    }
                });
                if let Requested::Ready(decoded) = requested {
                    self.animation_arrived(&decoded, ticket);
                }
                return;
            }
            let target = self.target.clone();
            let requested = request_texture(&self.path, self.spec, ticket, move |texture| {
                if let Some(paintable) = target.upgrade() {
                    paintable.set_content(texture.upcast_ref());
                }
            });
            if let Requested::Ready(texture) = requested {
                paintable.set_content(texture.upcast_ref());
            }
        }

        fn animation_arrived(&self, decoded: &Decoded, ticket: &DecodeTicket) {
            let (Some(paintable), Some(size)) = (self.target.upgrade(), self.animate_at) else {
                return;
            };
            match decoded {
                Decoded::Animation(animation, frames) => {
                    let player =
                        crate::animated_image::player(&self.path, size, animation, *frames);
                    paintable.set_content(&player);
                }
                // One frame after all: decode it as a still.
                Decoded::Still | Decoded::Texture(_) => DeferredRequest {
                    animate_at: None,
                    ..self.clone()
                }
                .send(ticket),
            }
        }
    }

    /// Replaces this thread's scheduler with a fresh one on `executor`.
    /// `run_gtk_test` runs every GTK test on one thread, so tests that
    /// count decodes start from here.
    #[cfg(test)]
    pub(crate) fn install_texture_executor_for_tests(
        executor: Rc<dyn DecodeExecutor<TextureKey, Decoded>>,
    ) {
        SCHEDULER.with(|slot| *slot.borrow_mut() = Some(image_scheduler(executor)));
    }

    /// Back to a fresh scheduler on the real worker pool.
    #[cfg(test)]
    pub(crate) fn reset_texture_decoder_for_tests() {
        SCHEDULER.with(|slot| *slot.borrow_mut() = None);
    }

    /// What the real executor would produce for `key`, computed here and
    /// now, for tests standing in for the workers.
    #[cfg(test)]
    pub(crate) fn decode_now_for_tests(key: &TextureKey) -> Result<Decoded, DecodeError> {
        if key.spec != TextureSpec::Animation {
            return decode_key(key).map(Decoded::Texture);
        }
        let Some((bytes, frames)) = read_animation(&key.path)? else {
            return Ok(Decoded::Still);
        };
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
        gdk_pixbuf::PixbufAnimation::from_stream(&stream, gio::Cancellable::NONE)
            .map(|animation| animated_or_still(animation, frames))
            .map_err(|error| classify_glib_error(&error))
    }

    /// Records jobs and timers; the test completes them in any order.
    #[cfg(test)]
    pub(crate) struct ManualExecutor<K, T> {
        jobs: RefCell<Vec<(K, Done<T>)>>,
        timers: RefCell<Vec<(Duration, Timer)>>,
        now: Cell<Instant>,
    }

    #[cfg(test)]
    impl<K: Clone, T> ManualExecutor<K, T> {
        pub(crate) fn new() -> Rc<Self> {
            Rc::new(Self {
                jobs: RefCell::new(Vec::new()),
                timers: RefCell::new(Vec::new()),
                now: Cell::new(Instant::now()),
            })
        }

        /// Keys of the decodes running now, in dispatch order.
        pub(crate) fn running(&self) -> Vec<K> {
            self.jobs
                .borrow()
                .iter()
                .map(|(key, _)| key.clone())
                .collect()
        }

        /// Finishes the `index`th running decode with `result`.
        pub(crate) fn complete(&self, index: usize, result: Result<T, DecodeError>) {
            let (_, done) = self.jobs.borrow_mut().remove(index);
            done(result);
        }

        pub(crate) fn advance(&self, by: Duration) {
            self.now.set(self.now.get() + by);
        }

        /// Fires every pending timer, as the main loop would once due.
        pub(crate) fn fire_timers(&self) {
            let timers = std::mem::take(&mut *self.timers.borrow_mut());
            for (_, fire) in timers {
                fire();
            }
        }

        pub(crate) fn timer_delays(&self) -> Vec<Duration> {
            self.timers
                .borrow()
                .iter()
                .map(|(delay, _)| *delay)
                .collect()
        }
    }

    #[cfg(test)]
    impl<K, T> DecodeExecutor<K, T> for ManualExecutor<K, T> {
        fn spawn(&self, key: K, done: Done<T>) {
            self.jobs.borrow_mut().push((key, done));
        }

        fn after(&self, delay: Duration, fire: Timer) {
            self.timers.borrow_mut().push((delay, fire));
        }

        fn now(&self) -> Instant {
            self.now.get()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::collections::HashSet;

        /// A JPEG stored `width` x `height`, red on its left half and blue
        /// on its right, tagged with EXIF `orientation`.
        fn two_tone_jpeg(width: i32, height: i32, orientation: u8) -> Vec<u8> {
            let pixbuf =
                gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, width, height)
                    .expect("test pixbuf");
            pixbuf.fill(0xff0000ff);
            pixbuf
                .new_subpixbuf(width / 2, 0, width - width / 2, height)
                .fill(0x0000ffff);
            let jpeg = pixbuf
                .save_to_bufferv("jpeg", &[("quality", "95")])
                .expect("encode JPEG");
            crate::image_header::jpeg_with_orientation(&jpeg, orientation, true)
        }

        /// Whether the pixel at `(x, y)` is mostly red; otherwise mostly blue.
        fn is_red(texture: &gdk::Texture, x: i32, y: i32) -> bool {
            let stride = texture.width() as usize * 4;
            let mut pixels = vec![0u8; stride * texture.height() as usize];
            texture.download(&mut pixels, stride);
            let pixel = &pixels[y as usize * stride + x as usize * 4..][..4];
            // Cairo ARGB32 in memory on little-endian: blue, green, red, alpha.
            pixel[2] > pixel[0]
        }

        #[test]
        fn rotated_jpeg_decodes_upright_at_full_and_preview_size() {
            let temp_dir = crate::timeline::tests::TempTestDir::new("exif-orientation");
            for (name, stored, spec, shown) in [
                ("small.jpg", (64, 32), TextureSpec::Full, (32, 64)),
                ("small.jpg", (64, 32), TextureSpec::Preview, (32, 64)),
                ("large.jpg", (2400, 1200), TextureSpec::Full, (1200, 2400)),
                ("large.jpg", (2400, 1200), TextureSpec::Preview, (600, 1200)),
            ] {
                let path = temp_dir.path().join(name);
                // Orientation 6: the stored left edge is the displayed top.
                std::fs::write(&path, two_tone_jpeg(stored.0, stored.1, 6)).unwrap();
                assert_eq!(
                    crate::image_header::declared_dimensions(&path),
                    Some((stored.1 as u32, stored.0 as u32)),
                    "the placeholder takes the displayed size"
                );
                let texture = decode_key(&TextureKey { path, spec }).expect("decoded");
                assert_eq!(
                    (texture.width(), texture.height()),
                    shown,
                    "{name} {spec:?}"
                );
                let (middle, last) = (shown.0 / 2, shown.1 - 2);
                assert!(is_red(&texture, middle, 1), "{name} {spec:?} top");
                assert!(!is_red(&texture, middle, last), "{name} {spec:?} bottom");
            }

            // An upright file keeps GTK's own loader and its stored size.
            let path = temp_dir.path().join("upright.jpg");
            std::fs::write(&path, two_tone_jpeg(64, 32, 1)).unwrap();
            let texture = decode_texture_file(&path).expect("decoded");
            assert_eq!((texture.width(), texture.height()), (64, 32));
            assert!(is_red(&texture, 1, 16));
            assert!(!is_red(&texture, 62, 16));
        }

        type TestScheduler = Scheduler<&'static str, u32>;

        struct Harness {
            executor: Rc<ManualExecutor<&'static str, u32>>,
            scheduler: TestScheduler,
            cache: Rc<RefCell<HashMap<&'static str, u32>>>,
            delivered: Rc<RefCell<Vec<(&'static str, u32)>>>,
        }

        impl Harness {
            fn new() -> Self {
                let executor = ManualExecutor::new();
                let cache = Rc::new(RefCell::new(HashMap::new()));
                let lookup = cache.clone();
                let store = cache.clone();
                let scheduler = Scheduler::new(
                    executor.clone(),
                    move |key: &&'static str| lookup.borrow().get(key).copied(),
                    move |key: &&'static str, value: &u32| {
                        store.borrow_mut().insert(*key, *value);
                    },
                );
                Self {
                    executor,
                    scheduler,
                    cache,
                    delivered: Rc::default(),
                }
            }

            fn request(&self, key: &'static str, ticket: &DecodeTicket) -> Requested<u32> {
                let delivered = self.delivered.clone();
                self.scheduler.request(key, ticket, move |value| {
                    delivered.borrow_mut().push((key, *value));
                })
            }

            fn complete(&self, key: &'static str, result: Result<u32, DecodeError>) {
                let index = self
                    .executor
                    .running()
                    .iter()
                    .position(|running| *running == key)
                    .expect("decode is running");
                self.executor.complete(index, result);
            }
        }

        fn pending(requested: Requested<u32>) -> bool {
            matches!(requested, Requested::Pending)
        }

        fn transient() -> Result<u32, DecodeError> {
            Err(DecodeError::Transient("missing".into()))
        }

        #[test]
        fn repeat_requests_share_one_decode() {
            let harness = Harness::new();
            let tickets: Vec<DecodeTicket> = (0..40).map(|_| DecodeTicket::default()).collect();
            for ticket in &tickets {
                assert!(pending(harness.request("a", ticket)));
            }
            assert_eq!(harness.executor.running(), vec!["a"]);
            harness.complete("a", Ok(7));
            assert_eq!(harness.delivered.borrow().len(), 40);
            assert!(matches!(
                harness.request("a", &tickets[0]),
                Requested::Ready(7)
            ));
            assert!(harness.executor.running().is_empty());
        }

        #[test]
        fn at_most_three_decodes_run_and_the_newest_request_goes_first() {
            let harness = Harness::new();
            let ticket = DecodeTicket::default();
            for key in ["a", "b", "c", "d", "e"] {
                harness.request(key, &ticket);
            }
            assert_eq!(harness.executor.running(), vec!["a", "b", "c"]);
            // Completions arrive out of order; each frees one slot.
            harness.complete("b", Ok(2));
            assert_eq!(harness.executor.running(), vec!["a", "c", "e"]);
            harness.complete("e", Ok(5));
            harness.complete("a", Ok(1));
            assert_eq!(harness.executor.running(), vec!["c", "d"]);
            harness.complete("d", Ok(4));
            harness.complete("c", Ok(3));
            let delivered: HashSet<_> = harness.delivered.borrow().iter().copied().collect();
            assert_eq!(
                delivered,
                HashSet::from([("a", 1), ("b", 2), ("c", 3), ("d", 4), ("e", 5)])
            );
        }

        #[test]
        fn stale_and_dead_waiters_are_cached_but_not_applied() {
            let harness = Harness::new();
            let stale = DecodeTicket::default();
            let dead = DecodeTicket::default();
            let live = DecodeTicket::default();
            harness.request("a", &stale);
            harness.request("a", &dead);
            harness.request("a", &live);
            stale.invalidate();
            drop(dead);
            harness.complete("a", Ok(1));
            assert_eq!(*harness.delivered.borrow(), vec![("a", 1)]);
            assert_eq!(harness.cache.borrow().get("a"), Some(&1));

            // A running decode nobody waits for any more is still cached.
            let gone = DecodeTicket::default();
            harness.request("b", &gone);
            gone.invalidate();
            harness.complete("b", Ok(2));
            assert_eq!(harness.delivered.borrow().len(), 1);
            assert_eq!(harness.cache.borrow().get("b"), Some(&2));
        }

        #[test]
        fn queued_work_without_current_waiters_is_never_decoded() {
            let harness = Harness::new();
            let visible = DecodeTicket::default();
            let scrolled_past = DecodeTicket::default();
            for key in ["a", "b", "c"] {
                harness.request(key, &visible);
            }
            harness.request("d", &scrolled_past);
            scrolled_past.invalidate();
            harness.complete("a", Ok(1));
            assert_eq!(harness.executor.running(), vec!["b", "c"]);
            // Requested again on map: queued afresh and decoded.
            harness.request("d", &scrolled_past);
            assert_eq!(harness.executor.running(), vec!["b", "c", "d"]);
        }

        #[test]
        fn reset_drops_results_from_before_it() {
            let harness = Harness::new();
            let ticket = DecodeTicket::default();
            harness.request("a", &ticket);
            let gone = DecodeTicket::default();
            harness.request("b", &gone);
            drop(gone);
            harness.scheduler.reset();
            // The live waiter's decode starts over; the dead one's does not.
            assert_eq!(harness.executor.running(), vec!["a", "b", "a"]);
            harness.executor.complete(0, Ok(1));
            harness.executor.complete(0, Ok(2));
            assert!(harness.delivered.borrow().is_empty());
            assert!(harness.cache.borrow().is_empty());
            harness.complete("a", Ok(3));
            assert_eq!(*harness.delivered.borrow(), vec![("a", 3)]);
        }

        #[test]
        fn permanent_failures_are_never_decoded_again() {
            let harness = Harness::new();
            let ticket = DecodeTicket::default();
            harness.request("a", &ticket);
            harness.complete("a", Err(DecodeError::Permanent("corrupt".into())));
            assert!(harness.executor.timer_delays().is_empty());
            assert!(harness.scheduler.is_failed(&"a"));
            assert!(matches!(harness.request("a", &ticket), Requested::Failed));
            harness.executor.advance(TRANSIENT_COOLDOWN * 10);
            assert!(matches!(harness.request("a", &ticket), Requested::Failed));
            assert!(harness.executor.running().is_empty());
        }

        #[test]
        fn transient_failures_retry_once_after_a_delay_then_cool_down() {
            let harness = Harness::new();
            let ticket = DecodeTicket::default();
            harness.request("a", &ticket);
            harness.complete("a", transient());
            assert!(harness.executor.running().is_empty());
            assert_eq!(harness.executor.timer_delays(), vec![RETRY_DELAY]);
            // Requests meanwhile join the pending retry.
            assert!(pending(harness.request("a", &ticket)));
            assert!(harness.executor.running().is_empty());

            harness.executor.fire_timers();
            assert_eq!(harness.executor.running(), vec!["a"]);
            harness.complete("a", transient());
            assert!(harness.executor.timer_delays().is_empty(), "no retry storm");
            assert!(matches!(harness.request("a", &ticket), Requested::Failed));

            harness.executor.advance(TRANSIENT_COOLDOWN);
            assert!(pending(harness.request("a", &ticket)));
            harness.complete("a", Ok(1));
            assert_eq!(*harness.delivered.borrow(), vec![("a", 1)]);
        }

        /// Requests `key` the way a caller that must not wait forever does.
        fn request_notifying(
            harness: &Harness,
            key: &'static str,
            ticket: &DecodeTicket,
            failures: &Rc<RefCell<Vec<DecodeError>>>,
        ) -> Requested<u32> {
            let failures = failures.clone();
            harness.scheduler.request_notifying(
                key,
                ticket,
                |_| {},
                Some(Box::new(move |error| {
                    failures.borrow_mut().push(error.clone())
                })),
            )
        }

        #[test]
        fn failures_reach_the_waiters_that_asked_to_hear_of_them() {
            let harness = Harness::new();
            let failures = Rc::default();
            let ticket = DecodeTicket::default();
            let silent = DecodeTicket::default();
            assert!(pending(request_notifying(
                &harness, "a", &ticket, &failures
            )));
            // Waiters that did not ask, or are stale, hear nothing.
            harness.request("a", &silent);
            let stale = DecodeTicket::default();
            assert!(pending(request_notifying(&harness, "a", &stale, &failures)));
            stale.invalidate();
            harness.complete("a", Err(DecodeError::Permanent("corrupt".into())));
            assert_eq!(
                *failures.borrow(),
                vec![DecodeError::Permanent("corrupt".into())]
            );
            assert!(harness.delivered.borrow().is_empty());
        }

        #[test]
        fn transient_failures_are_reported_once_the_retry_fails_too() {
            let harness = Harness::new();
            let failures = Rc::default();
            let ticket = DecodeTicket::default();
            request_notifying(&harness, "a", &ticket, &failures);
            harness.complete("a", transient());
            assert!(failures.borrow().is_empty(), "a retry is still coming");
            harness.executor.fire_timers();
            harness.complete("a", transient());
            assert_eq!(
                *failures.borrow(),
                vec![DecodeError::Transient("missing".into())]
            );
        }

        #[test]
        fn successful_decodes_are_not_reported_as_failures() {
            let harness = Harness::new();
            let failures = Rc::default();
            let ticket = DecodeTicket::default();
            request_notifying(&harness, "a", &ticket, &failures);
            harness.complete("a", Ok(7));
            assert!(failures.borrow().is_empty());
        }

        #[test]
        fn glib_errors_split_into_transient_and_permanent() {
            let missing = glib::Error::new(glib::FileError::Noent, "gone");
            assert!(matches!(
                classify_glib_error(&missing),
                DecodeError::Transient(_)
            ));
            let corrupt = glib::Error::new(gdk_pixbuf::PixbufError::CorruptImage, "bad");
            assert!(matches!(
                classify_glib_error(&corrupt),
                DecodeError::Permanent(_)
            ));
            let unsupported = glib::Error::new(gdk::TextureError::UnsupportedFormat, "?");
            assert!(matches!(
                classify_glib_error(&unsupported),
                DecodeError::Permanent(_)
            ));
        }

        fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
            let path = std::env::temp_dir().join(format!("conduit-{}-{name}", std::process::id()));
            std::fs::write(&path, bytes).expect("write temp image");
            path
        }

        #[test]
        fn oversized_header_is_rejected_from_the_bytes_without_decoding() {
            // A 1x1 GIF whose header declares a 30000x30000 canvas.
            let mut bomb = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;".to_vec();
            bomb[6..10].copy_from_slice(&[0x30, 0x75, 0x30, 0x75]);
            let path = temp_file("decode-bomb.gif", &bomb);
            let before = crate::debug::IMAGE_DECODES.get();
            let result = decode_texture_file(&path);
            std::fs::remove_file(&path).ok();
            assert!(matches!(result, Err(DecodeError::Permanent(_))));
            assert_eq!(crate::debug::IMAGE_DECODES.get(), before, "never decoded");
        }

        #[test]
        fn missing_files_are_transient_and_oversized_files_permanent() {
            let missing = std::env::temp_dir().join("conduit-decode-missing.png");
            assert!(matches!(
                decode_texture_file(&missing),
                Err(DecodeError::Transient(_))
            ));
            let path = temp_file("decode-large.bin", &[0u8; 64]);
            let result = read_capped(&path, 63);
            std::fs::remove_file(&path).ok();
            assert!(matches!(result, Err(DecodeError::Permanent(_))));
        }

        /// Tests that create GTK widgets. They run only when
        /// `CONDUIT_GRAPHICAL_TESTS` is set (see `run_gtk_test`).
        mod graphical {
            use super::*;

            #[test]
            fn corrupt_images_fail_permanently() {
                crate::timeline::tests::run_gtk_test(|| {
                    // A valid PNG header over garbage.
                    let mut corrupt = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x10\0\0\0\x10".to_vec();
                    corrupt.extend_from_slice(&[0x5a; 64]);
                    let path = temp_file("decode-corrupt.png", &corrupt);
                    let result = decode_texture_file(&path);
                    std::fs::remove_file(&path).ok();
                    assert!(
                        matches!(result, Err(DecodeError::Permanent(_))),
                        "{result:?}"
                    );
                });
            }
        }
    }
}
