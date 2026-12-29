//! Allocator policy: keeps memory the app has freed from staying resident.
//!
//! glibc gives every allocating thread its own arena and, once a large block
//! has been freed, serves later large blocks from the heap instead of `mmap`.
//! With a worker pool that parses bulk Slack payloads and decodes images,
//! both habits leave hundreds of megabytes of free but resident pages. The
//! policy here caps the arenas, keeps large blocks on `mmap` (so a free
//! returns them at once) and trims the heaps after bulk work.
//!
//! Everything is a no-op on other allocators, and under `cargo test`.

use std::time::Duration;

/// Arenas shared by all threads. The GTK thread keeps the main arena mostly
/// to itself; small allocations stay lock-free through each thread's tcache.
const ARENA_MAX: i32 = 4;
const LOW_MEMORY_ARENA_MAX: i32 = 2;

/// Blocks of at least this size are mapped on their own and unmapped when
/// freed. Setting it also switches off glibc's dynamic threshold, which
/// otherwise grows up to 32 MiB as large blocks are freed.
const MMAP_THRESHOLD: i32 = 512 * 1024;
const LOW_MEMORY_MMAP_THRESHOLD: i32 = 64 * 1024;

const WATCH_INTERVAL: Duration = Duration::from_secs(15);
/// Resident size above which [`watch`] trims.
const SOFT_RESIDENT_LIMIT_BYTES: usize = 280 * 1024 * 1024;
/// Growth over the resident size left by the last trim before [`watch`]
/// trims again, so memory that is really in use is not trimmed every tick.
const RETRIM_GROWTH_BYTES: usize = 32 * 1024 * 1024;

static COMPACT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub(crate) fn compact() -> bool {
    COMPACT.get().copied().unwrap_or(false)
}

pub(crate) fn auto_low_memory() -> bool {
    std::env::var_os("CONDUIT_LOW_MEMORY").map_or_else(
        || std::fs::read_to_string("/proc/meminfo").is_ok_and(|info| small_machine(&info)),
        |value| value == "1",
    )
}

fn small_machine(info: &str) -> bool {
    info.lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|line| line.split_ascii_whitespace().next()?.parse::<u64>().ok())
        .is_some_and(|kib| (1..=8 * 1024 * 1024).contains(&kib))
}

#[test]
fn compact_mode_uses_installed_memory_not_transient_free_pages() {
    assert!(small_machine("MemTotal: 8388608 kB"));
    assert!(!small_machine("MemTotal: 16000000 kB\nMemFree: 3 kB"));
    assert!(!small_machine("MemTotal: unknown"));
}

/// Sets the allocator policy. Call once at startup, before any other thread
/// exists. A setting the user made through the environment wins.
pub(crate) fn configure(low_memory: bool) {
    let _ = COMPACT.set(low_memory);
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let tunables = std::env::var("GLIBC_TUNABLES").unwrap_or_default();
        let user_set = |variable: &str, tunable: &str| {
            std::env::var_os(variable).is_some()
                || tunables
                    .split(':')
                    .any(|setting| setting.starts_with(tunable))
        };
        let (arena_max, mmap_threshold) = if low_memory {
            (LOW_MEMORY_ARENA_MAX, LOW_MEMORY_MMAP_THRESHOLD)
        } else {
            (ARENA_MAX, MMAP_THRESHOLD)
        };
        // SAFETY: mallopt takes integer policy values and no pointers, and
        // no other thread is allocating yet.
        unsafe {
            if !user_set("MALLOC_ARENA_MAX", "glibc.malloc.arena_max=") {
                libc::mallopt(libc::M_ARENA_MAX, arena_max);
            }
            if !user_set("MALLOC_MMAP_THRESHOLD_", "glibc.malloc.mmap_threshold=") {
                libc::mallopt(libc::M_MMAP_THRESHOLD, mmap_threshold);
            }
        }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    let _ = (
        low_memory,
        ARENA_MAX,
        LOW_MEMORY_ARENA_MAX,
        MMAP_THRESHOLD,
        LOW_MEMORY_MMAP_THRESHOLD,
    );
}

/// Returns free heap pages to the system, off the async workers. Call after
/// bulk work (bootstrap, a workspace refresh, a discovery sweep) whose
/// temporary allocations have just been dropped.
pub(crate) async fn trim() {
    if cfg!(test) {
        return;
    }
    let _ = tokio::task::spawn_blocking(|| trim_now("bulk")).await;
}

/// Trims whenever the resident size passes [`SOFT_RESIDENT_LIMIT_BYTES`] and
/// has grown by [`RETRIM_GROWTH_BYTES`] since the last trim. Never returns.
pub(crate) async fn watch() {
    let mut timer =
        tokio::time::interval_at(tokio::time::Instant::now() + WATCH_INTERVAL, WATCH_INTERVAL);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut retrim_above = SOFT_RESIDENT_LIMIT_BYTES;
    loop {
        timer.tick().await;
        let after_trim = tokio::task::spawn_blocking(move || {
            if resident_bytes()? <= retrim_above {
                return None;
            }
            trim_now("watch");
            resident_bytes()
        })
        .await;
        if let Ok(Some(resident)) = after_trim {
            retrim_above = retrim_threshold(resident);
        }
    }
}

/// The resident size [`watch`] waits for after a trim left `resident` bytes.
fn retrim_threshold(resident: usize) -> usize {
    resident
        .saturating_add(RETRIM_GROWTH_BYTES)
        .max(SOFT_RESIDENT_LIMIT_BYTES)
}

/// Resident set size from `/proc/self/statm`; `None` where that is missing.
fn resident_bytes() -> Option<usize> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: sysconf takes a constant query selector and no pointers.
        let page_size = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        parse_resident_pages(&statm)?.checked_mul(page_size)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    None
}

#[cfg_attr(not(all(target_os = "linux", target_env = "gnu")), allow(dead_code))]
fn parse_resident_pages(statm: &str) -> Option<usize> {
    statm.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// Logs the allocator's counters under `--debug`, to compare memory before
/// and after a step while investigating. Costs nothing otherwise.
#[cfg_attr(
    not(all(target_os = "linux", target_env = "gnu")),
    allow(unused_variables)
)]
pub(crate) fn log_usage(label: &str) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if crate::debug::enabled() && !cfg!(test) {
        let megabytes = |bytes: usize| bytes / (1024 * 1024);
        // SAFETY: mallinfo2 takes no arguments and returns counters by value.
        let info = unsafe { libc::mallinfo2() };
        crate::debug::log(
            "performance",
            &format!(
                "heap_usage label={label} resident_mb={} in_use_mb={} free_mb={} mapped_mb={}",
                megabytes(resident_bytes().unwrap_or(0)),
                megabytes(info.uordblks),
                megabytes(info.fordblks),
                megabytes(info.hblkhd),
            ),
        );
    }
}

#[cfg_attr(
    not(all(target_os = "linux", target_env = "gnu")),
    allow(unused_variables)
)]
pub(crate) fn trim_now(reason: &str) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let before = resident_bytes().unwrap_or(0);
        let started = std::time::Instant::now();
        // SAFETY: malloc_trim is thread-safe. Zero asks it to keep no extra
        // padding at the top of the heap.
        unsafe { libc::malloc_trim(0) };
        if crate::debug::enabled() {
            let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
            let megabytes = |bytes: usize| bytes / (1024 * 1024);
            // SAFETY: mallinfo2 takes no arguments and returns counters by value.
            let info = unsafe { libc::mallinfo2() };
            crate::debug::log(
                "performance",
                &format!(
                    "heap_trim reason={reason} elapsed_ms={elapsed_ms:.2} \
                     resident_before_mb={} resident_after_mb={} in_use_mb={} free_mb={} \
                     mapped_mb={}",
                    megabytes(before),
                    megabytes(resident_bytes().unwrap_or(0)),
                    megabytes(info.uordblks),
                    megabytes(info.fordblks),
                    megabytes(info.hblkhd),
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resident_pages_are_the_second_statm_field() {
        assert_eq!(
            parse_resident_pages("90000 1234 300 1 0 5000 0\n"),
            Some(1234)
        );
        assert_eq!(parse_resident_pages("90000"), None);
        assert_eq!(parse_resident_pages("90000 many"), None);
    }

    #[test]
    fn perf_guard_heap_watch_waits_for_growth_before_trimming_again() {
        // Below the limit after a trim: the limit itself is the next trigger.
        assert_eq!(
            retrim_threshold(100 * 1024 * 1024),
            SOFT_RESIDENT_LIMIT_BYTES
        );
        // Still above it (the memory is in use): only growth triggers again,
        // so a large workspace is not trimmed on every tick.
        let in_use = SOFT_RESIDENT_LIMIT_BYTES + 1;
        assert_eq!(retrim_threshold(in_use), in_use + RETRIM_GROWTH_BYTES);
    }
}
