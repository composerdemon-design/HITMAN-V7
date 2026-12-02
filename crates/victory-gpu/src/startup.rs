//! LOCAL (2026-12-03): startup progress for the launcher's panel.
//!
//! `VICTORY_STARTUP_PROGRESS=<file>`: while the title starts, this process
//! keeps one line in `<file>` (replaced whole, at most every 100 ms and only
//! when something changed) that says how far the pipeline warm-up has come:
//!
//! `v=1 pid=<pid> total=<n|-> started=<n> ready=<n> failed=<n> frames=<n> idle_ms=<n> ms=<n>`
//!
//! - `total`: the keys on the early list the run started with (`VICTORY_EARLY_LIST`
//!   or the pipelines folder's list); `-` until the list is read. 0 means no warm-up.
//! - `started`: listed pipelines the title has created and the warm-up has
//!   started (each key once). A started pipeline is not a ready one.
//! - `ready`: listed pipelines that have a host pipeline, each key once,
//!   whether compiled now or found in a cache.
//! - `failed`: listed pipelines whose host pipeline could not be made.
//! - `frames`: frames shown so far; `idle_ms`: since `started`, `ready` or
//!   `failed` last changed; `ms`: since the process started.
//!
//! Unset: nothing is written and each hook is one check of a cell.
//! The panel reads the counts as they are; it decides nothing here.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// `u64::MAX` until the list is read.
static TOTAL: AtomicU64 = AtomicU64::new(u64::MAX);
static STARTED: AtomicU64 = AtomicU64::new(0);
static READY: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
/// [`since`] at the last change of `started`, `ready` or `failed`.
static CHANGED_MS: AtomicU64 = AtomicU64::new(0);

/// The keys counted as started, and those counted as ready or failed.
static KEYS: Mutex<Option<(HashSet<String>, HashSet<String>)>> = Mutex::new(None);

fn file() -> Option<&'static PathBuf> {
    static FILE: OnceLock<Option<PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| {
        let file = std::env::var_os("VICTORY_STARTUP_PROGRESS").filter(|v| !v.is_empty()).map(PathBuf::from);
        if let Some(path) = &file {
            let path = path.clone();
            let spawned = std::thread::Builder::new().name("startup progress".into()).spawn(move || writer(&path));
            if let Err(e) = spawned {
                tracing::warn!(error = %e, "startup progress not written: no thread");
            }
        }
        file
    })
    .as_ref()
}

/// Milliseconds since the first hook (about the process's start: the first
/// one runs when the title creates its first pipeline or shows a frame).
fn since() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The early list was read with `total` keys.
pub(crate) fn listed(total: usize) {
    if file().is_none() {
        return;
    }
    TOTAL.store(total as u64, Ordering::Relaxed);
    CHANGED_MS.store(since(), Ordering::Relaxed);
}

/// The warm-up started the listed pipeline `key`.
pub(crate) fn started(key: &str) {
    if file().is_none() {
        return;
    }
    let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    let (started, _) = keys.get_or_insert_with(Default::default);
    if started.insert(key.to_owned()) {
        STARTED.fetch_add(1, Ordering::Relaxed);
        CHANGED_MS.store(since(), Ordering::Relaxed);
    }
}

/// The listed pipeline `key` was made (`ok`) or refused.
pub(crate) fn finished(key: &str, ok: bool) {
    if file().is_none() {
        return;
    }
    let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    let (_, finished) = keys.get_or_insert_with(Default::default);
    if finished.insert(key.to_owned()) {
        if ok { &READY } else { &FAILED }.fetch_add(1, Ordering::Relaxed);
        CHANGED_MS.store(since(), Ordering::Relaxed);
    }
}

/// A frame was shown.
pub(crate) fn presented() {
    if file().is_none() {
        return;
    }
    FRAMES.fetch_add(1, Ordering::Relaxed);
}

/// The progress line as it stands.
fn line() -> String {
    let total = TOTAL.load(Ordering::Relaxed);
    let now = since();
    format!(
        "v=1 pid={} total={} started={} ready={} failed={} frames={} idle_ms={} ms={}",
        std::process::id(),
        if total == u64::MAX { "-".to_owned() } else { total.to_string() },
        STARTED.load(Ordering::Relaxed),
        READY.load(Ordering::Relaxed),
        FAILED.load(Ordering::Relaxed),
        FRAMES.load(Ordering::Relaxed),
        now.saturating_sub(CHANGED_MS.load(Ordering::Relaxed)),
        now,
    )
}

/// Keeps `path` current until the warm-up has nothing left (every listed
/// pipeline ready or failed, or no change for two minutes), then writes
/// the last line and stops.
fn writer(path: &std::path::Path) {
    let tmp = path.with_extension("tmp");
    let mut last = String::new();
    let mut last_written = Instant::now();
    loop {
        let total = TOTAL.load(Ordering::Relaxed);
        let done = READY.load(Ordering::Relaxed) + FAILED.load(Ordering::Relaxed);
        let finished = total != u64::MAX && done >= total;
        let idle = since().saturating_sub(CHANGED_MS.load(Ordering::Relaxed)) > 120_000;
        let line = line();
        // The counts, without the clocks: write when they changed, else
        // once a second so that `idle_ms` moves.
        let counts = line.split(" idle_ms=").next().unwrap_or_default().to_owned();
        if counts != last || last_written.elapsed() >= Duration::from_secs(1) || finished || idle {
            let written = std::fs::write(&tmp, format!("{line}\n")).and_then(|()| std::fs::rename(&tmp, path));
            if let Err(e) = written {
                tracing::warn!(error = %e, file = %path.display(), "startup progress not written");
                return;
            }
            last = counts;
            last_written = Instant::now();
        }
        if finished || idle {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_line_names_every_count() {
        let line = super::line();
        for field in ["v=1 ", "pid=", "total=", "started=", "ready=", "failed=", "frames=", "idle_ms=", "ms="] {
            assert!(line.contains(field), "{field} missing in {line}");
        }
    }
}
