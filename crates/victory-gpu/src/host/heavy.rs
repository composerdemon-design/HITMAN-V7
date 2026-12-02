//! LOCAL (2026-12-01, the frame-limit read): which pass the heavy host lists
//! are. PIX timing captures show one kind of list a frame with about
//! 800-975 ExecuteIndirect (and up to 200 DispatchMesh) taking 9.5-14 ms of
//! card time, but cannot name it: no marker text and no call arguments.
//!
//! With `VICTORY_HEAVY_LISTS=<n>` every host list tallies its indirect
//! executions and mesh dispatches by render-target set and by pipeline (the
//! pipeline's name carries the title shader hashes). A list closed with at
//! least `n` of them joins a line every 5 s: per target set, the lists, their
//! executions, and the pipelines that ran most. Unset or 0: off, one load of
//! a flag per execution (diagnostics builds only).
//!
//! Card time (2026-12-01, "cost ExecuteIndirect"): while it is on, every host
//! list also writes a timestamp when it opens and one at its close
//! ([`Stamps`]); when the list is reset (its runs have finished) the
//! difference goes to its kind, or to the other lists: card time a list, a
//! second, and an execution, by pass. Upper bounds: a list's opening stamp can be
//! written while earlier lists still run (the sums reach more than the card's second,
//! 2026-12-01 22:50 run), so lists overlap; compare kinds, do not add them up.
//!
//! Recording time (2026-12-02, the hitch trace: frames over 250 ms are CPU
//! time, and the recording load per 5 s follows them): while it is on, every
//! host list also adds up the time inside the list calls that recorded into
//! it, and of that the pipeline waits. At its close that goes to its kind (or
//! to the light lists): a line after each kind's line, and in the summary.
//! A list that took at least `VICTORY_HEAVY_RECORD_MS` (20 if unset) is
//! logged when it closes, with its kind (at most 20 such lines in 5 s), so
//! its time can be matched with the long frames.
//!
//! Clamp paths (2026-12-03, the heavy list read: 1.6-4.6 us of card time an
//! execution, where an argument clamp of its own costs 4.95 us and one in a
//! window 0.22 us, `crate::indirect` bench): while it is on, every list also
//! counts how each indirect execution's arguments were clamped
//! (`crate::draw`'s `execute_indirect`): in the open batch, in a new batch and
//! why the one before ended, in a window, or by a clamp of its own and why.
//! A line after each kind's line: per list, and the clamp passes a list.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK, D3D12_QUERY_HEAP_DESC,
    D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP, D3D12_RANGE, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Device,
    ID3D12GraphicsCommandList, ID3D12QueryHeap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

/// A list's two timestamps (its start, its close) and where they are read.
pub(crate) struct Stamps {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
}

// SAFETY: free-threaded D3D12 objects; the read-back is mapped only in `read_ms`.
unsafe impl Send for Stamps {}
// SAFETY: as above.
unsafe impl Sync for Stamps {}

impl Stamps {
    /// For a new list, while naming is on.
    pub(crate) fn make(device: &ID3D12Device) -> Option<Stamps> {
        if threshold() == 0 {
            return None;
        }
        let mut heap: Option<ID3D12QueryHeap> = None;
        let mut back: Option<ID3D12Resource> = None;
        let readback = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 16,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        // SAFETY: plain object creation.
        unsafe {
            device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut heap)
                .ok()?;
            device
                .CreateCommittedResource(&readback, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
                .ok()?;
        }
        Some(Stamps { heap: heap?, back: back? })
    }

    /// The list opened (made or reset).
    pub(crate) fn begin(&self, list: &ID3D12GraphicsCommandList) {
        // SAFETY: an open list and our heap.
        unsafe { list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
    }

    /// The list is about to close.
    pub(crate) fn end(&self, list: &ID3D12GraphicsCommandList) {
        // SAFETY: an open list, our heap and read-back buffer.
        unsafe {
            list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            list.ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &self.back, 0);
        }
    }

    /// The two stamps (card ticks), once the list's runs have finished (at
    /// its reset); `None` when they look unwritten.
    pub(crate) fn read(&self, frequency: u64) -> Option<(u64, u64)> {
        let mut data = std::ptr::null_mut();
        // SAFETY: a read-back buffer the finished list resolved into.
        let [begin, end] = unsafe {
            self.back.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 16 }), Some(&mut data)).ok()?;
            let s = std::ptr::read_unaligned(data.cast::<[u64; 2]>());
            self.back.Unmap(0, None);
            s
        };
        ticks_ms(begin, end, frequency).map(|_| (begin, end))
    }
}

/// The host queue's timestamp ticks a second.
pub(crate) fn frequency() -> u64 {
    static TICKS: OnceLock<u64> = OnceLock::new();
    *TICKS.get_or_init(|| {
        // SAFETY: a plain query.
        super::host().and_then(|h| unsafe { h.queue.GetTimestampFrequency() }.ok()).unwrap_or(0)
    })
}

/// Milliseconds between two timestamps; `None` for unwritten or reversed
/// stamps, or more than a second (a list waits for nothing that long).
fn ticks_ms(begin: u64, end: u64, frequency: u64) -> Option<f64> {
    if begin == 0 || end <= begin || frequency == 0 {
        return None;
    }
    let ms = (end - begin) as f64 * 1e3 / frequency as f64;
    (ms < 1_000.0).then_some(ms)
}

/// The fewest executions that make a list heavy; 0 is off.
pub(crate) fn threshold() -> u32 {
    static AT: OnceLock<u32> = OnceLock::new();
    *AT.get_or_init(|| {
        let n = std::env::var("VICTORY_HEAVY_LISTS")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(0);
        if n > 0 {
            tracing::info!(at_least = n, "heavy host lists named every 5 s (VICTORY_HEAVY_LISTS)");
        }
        n
    })
}

/// How an execution's arguments were clamped ([`PATH_NAMES`]).
pub(crate) const PATHS: usize = 13;

/// In the open batch; in a new batch, after the one before ended (none yet
/// in this title list, another host list, a draw whose shaders store, a
/// copy, dispatches that wrote then a wait or a draw, the batch full, a
/// source the batch cannot read); in a window; a window clamped ahead; a
/// clamp of its own (a count buffer, several records, one record).
pub(crate) const PATH_NAMES: [&str; PATHS] = [
    "batched",
    "new batch, first",
    "new batch after another list",
    "new batch after a storing draw",
    "new batch after a copy",
    "new batch after writes",
    "new batch after a full one",
    "new batch for another source",
    "window",
    "window clamped ahead",
    "own clamp, count buffer",
    "own clamp, several records",
    "own clamp, one record",
];

/// The first path that opens a new batch, and the first after them.
pub(crate) const PATH_NEW: usize = 1;
const PATH_WINDOW: usize = 8;

/// Where executions drew: the colour formats (8) and the depth format, as
/// DXGI numbers (0: none), and the first viewport's size.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub(crate) struct Target {
    formats: [u32; 9],
    width: u32,
    height: u32,
}

/// One list's executions since it was opened.
#[derive(Default)]
pub(crate) struct Tally {
    executions: u32,
    mesh: u32,
    /// Direct draws (not executions; counted only).
    direct: u32,
    by_target: HashMap<Target, u32>,
    by_pipeline: HashMap<String, u32>,
    /// List calls that recorded into it, the nanoseconds inside them, and of
    /// that the pipeline waits (microseconds).
    calls: u32,
    record_ns: u64,
    wait_us: u64,
    /// Executions by clamp path ([`PATH_NAMES`]).
    paths: [u32; PATHS],
}

impl Tally {
    pub(crate) fn note_path(&mut self, path: usize) {
        if let Some(n) = self.paths.get_mut(path) {
            *n += 1;
        }
    }

    pub(crate) fn note_direct(&mut self) {
        self.direct += 1;
    }

    pub(crate) fn recorded(&mut self, took: std::time::Duration, waited_us: u64) {
        self.calls += 1;
        self.record_ns += took.as_nanos() as u64;
        self.wait_us += waited_us;
    }

    pub(crate) fn note(&mut self, pipeline: &str, mesh: bool, formats: &[u32; 9], size: (u32, u32)) {
        self.executions += 1;
        if mesh {
            self.mesh += 1;
        }
        *self.by_target.entry(Target { formats: *formats, width: size.0, height: size.1 }).or_default() += 1;
        match self.by_pipeline.get_mut(pipeline) {
            Some(n) => *n += 1,
            None => {
                self.by_pipeline.insert(pipeline.to_owned(), 1);
            }
        }
    }
}

/// The heavy lists that mostly drew into one target set.
#[derive(Default)]
struct Kind {
    lists: u32,
    executions: u64,
    mesh: u64,
    direct: u64,
    /// Their executions into other target sets.
    elsewhere: u64,
    pipelines: HashMap<String, u64>,
    /// Card time of those timed (`Stamps`), and how many (set when logged).
    card_ms: f64,
    timed: u32,
    recorded: Recorded,
    paths: [u64; PATHS],
}

/// Recording time of closed lists: how many, the nanoseconds inside their
/// list calls, the longest list's, and their pipeline waits (microseconds).
#[derive(Default, Clone, Copy)]
struct Recorded {
    lists: u64,
    ns: u64,
    max_ns: u64,
    wait_us: u64,
}

impl Recorded {
    fn add(&mut self, t: &Tally) {
        self.lists += 1;
        self.ns += t.record_ns;
        self.max_ns = self.max_ns.max(t.record_ns);
        self.wait_us += t.wait_us;
    }

    fn merge(&mut self, o: &Recorded) {
        self.lists += o.lists;
        self.ns += o.ns;
        self.max_ns = self.max_ns.max(o.max_ns);
        self.wait_us += o.wait_us;
    }

    /// "<ms> ms a list (longest <ms>), <ms> ms a second, <ms> of it waiting for pipelines".
    fn text(&self, secs: f64) -> String {
        let secs = secs.max(0.001);
        format!(
            "{:.2} ms a list (longest {:.1}), {:.0} ms a second, {:.0} of it waiting for pipelines",
            self.ns as f64 / 1e6 / self.lists.max(1) as f64,
            self.max_ns as f64 / 1e6,
            self.ns as f64 / 1e6 / secs,
            self.wait_us as f64 / 1e3 / secs
        )
    }
}

/// A list recorded for at least this long is logged at its close
/// (`VICTORY_HEAVY_RECORD_MS`, 20 if unset), in nanoseconds.
fn long_ns() -> u64 {
    static AT: OnceLock<u64> = OnceLock::new();
    *AT.get_or_init(|| {
        std::env::var("VICTORY_HEAVY_RECORD_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(20)
            .max(1)
            * 1_000_000
    })
}

/// The line for a list that recorded long ("long list recording ...").
fn long_text(t: &Tally, heavy: Option<&Target>, pipelines: usize) -> String {
    let what = match heavy {
        Some(k) => format!("heavy, {} at {}x{}", formats(&k.formats), k.width, k.height),
        None => format!("light, {pipelines} pipelines"),
    };
    format!(
        "long list recording (VICTORY_HEAVY_LISTS): {:.1} ms in {} calls, {:.1} ms of it waiting for pipelines; {} executions, {} direct draws; {what}",
        t.record_ns as f64 / 1e6,
        t.calls,
        t.wait_us as f64 / 1e3,
        t.executions,
        t.direct
    )
}

/// What a closed list's card time goes to: its heavy kind, or (a light list)
/// the pipelines it bound, shared evenly.
pub(crate) enum Goes {
    Heavy(Target),
    Light(Vec<String>),
}

/// A timed list, kept until the summary is logged.
struct Timed {
    begin: u64,
    end: u64,
    goes: Goes,
}

#[derive(Default)]
struct Summary {
    since: u64,
    lists: u64,
    kinds: HashMap<Target, Kind>,
    timed: Vec<Timed>,
    /// Recording time of the light lists; lists that recorded long (all,
    /// and of them logged).
    light: Recorded,
    long: u32,
    long_logged: u32,
}

static SUMMARY: Mutex<Option<Summary>> = Mutex::new(None);

/// A list's stamps, read at its reset.
pub(crate) fn timed(goes: Goes, begin: u64, end: u64) {
    let mut guard = SUMMARY.lock().unwrap_or_else(|e| e.into_inner());
    let s = guard.get_or_insert_with(|| Summary { since: crate::host::now_ms(), ..Summary::default() });
    s.timed.push(Timed { begin, end, goes });
}

/// Card time without overlap: in the order the lists finished, each gets
/// the time from the later of its opening and the previous list's end to its
/// own end (lists run one after another on the queue; an opening stamp can
/// be written while earlier lists still run). Returns each list's
/// milliseconds, in `timed`'s order, and the card's busy share of the span.
fn without_overlap(timed: &mut [Timed], frequency: u64) -> (Vec<f64>, f64) {
    timed.sort_by_key(|t| t.end);
    let f = frequency.max(1) as f64;
    let mut last_end = 0u64;
    let mut busy = 0.0;
    let ms: Vec<f64> = timed
        .iter()
        .map(|t| {
            let start = t.begin.max(last_end);
            last_end = last_end.max(t.end);
            let ms = t.end.saturating_sub(start) as f64 * 1e3 / f;
            busy += ms;
            ms
        })
        .collect();
    let span = match (timed.iter().map(|t| t.begin).min(), timed.last()) {
        (Some(first), Some(last)) => last.end.saturating_sub(first) as f64 * 1e3 / f,
        _ => 0.0,
    };
    (ms, if span > 0.0 { busy / span } else { 0.0 })
}

/// A list was closed: a heavy tally joins the summary; the tally is emptied
/// either way. Every 5 s the summary is logged and begun again. Returns,
/// while naming is on, what the list's card time goes to (`pipelines`: those
/// it bound, for a light list).
pub(crate) fn closed(tally: &mut Tally, pipelines: &std::collections::BTreeSet<String>) -> Option<Goes> {
    let at = threshold();
    let t = std::mem::take(tally);
    if at == 0 {
        return None;
    }
    let now = crate::host::now_ms();
    let mut guard = SUMMARY.lock().unwrap_or_else(|e| e.into_inner());
    let s = guard.get_or_insert_with(|| Summary { since: now, ..Summary::default() });
    s.lists += 1;
    let mut goes = Goes::Light(pipelines.iter().cloned().collect());
    let long = t.record_ns >= long_ns();
    if long {
        s.long += 1;
    }
    // A long list is logged now, with its kind (a few each 5 s).
    let logs_long = long && s.long_logged < 20;
    if logs_long {
        s.long_logged += 1;
    }
    if t.executions >= at {
        let (main, n) = t.by_target.iter().max_by_key(|(_, n)| **n).map(|(k, n)| (*k, *n)).unwrap_or_default();
        goes = Goes::Heavy(main);
        if logs_long {
            tracing::info!("{}", long_text(&t, Some(&main), pipelines.len()));
        }
        let k = s.kinds.entry(main).or_default();
        k.recorded.add(&t);
        k.lists += 1;
        k.executions += u64::from(t.executions);
        k.mesh += u64::from(t.mesh);
        k.direct += u64::from(t.direct);
        k.elsewhere += u64::from(t.executions - n);
        for (all, n) in k.paths.iter_mut().zip(t.paths) {
            *all += u64::from(n);
        }
        for (p, n) in t.by_pipeline {
            *k.pipelines.entry(p).or_default() += u64::from(n);
        }
    } else {
        s.light.add(&t);
        if logs_long {
            tracing::info!("{}", long_text(&t, None, pipelines.len()));
        }
    }
    if now < s.since + 5_000 {
        return Some(goes);
    }
    if let Some(s) = guard.take() {
        drop(guard);
        log(s, now, at);
    }
    Some(goes)
}

/// "colour 10 28 / depth 20": the formats bound, as DXGI numbers.
fn formats(f: &[u32; 9]) -> String {
    let colour: Vec<String> = f[..8].iter().filter(|&&c| c != 0).map(u32::to_string).collect();
    let colour = if colour.is_empty() { "none".to_owned() } else { colour.join(" ") };
    let depth = if f[8] == 0 { "none".to_owned() } else { f[8].to_string() };
    format!("colour {colour} / depth {depth}")
}

fn log(mut s: Summary, now: u64, at: u32) {
    let secs = now.saturating_sub(s.since).max(1) as f64 / 1000.0;
    // Card time without overlap, to the kinds and (light lists) to their pipelines.
    let (ms, busy) = without_overlap(&mut s.timed, frequency());
    let (mut other_ms, mut light_pipelines) = (0.0, HashMap::<String, f64>::new());
    for (t, ms) in s.timed.iter().zip(&ms) {
        match &t.goes {
            Goes::Heavy(kind) => {
                let k = s.kinds.entry(*kind).or_default();
                k.card_ms += ms;
                k.timed += 1;
            }
            Goes::Light(bound) => {
                other_ms += ms;
                if bound.is_empty() {
                    *light_pipelines.entry("(no pipeline: copies, clears, barriers)".to_owned()).or_default() += ms;
                }
                for name in bound {
                    *light_pipelines.entry(name.clone()).or_default() += ms / bound.len() as f64;
                }
            }
        }
    }
    let mut kinds: Vec<(Target, Kind)> = s.kinds.into_iter().collect();
    kinds.sort_by_key(|(_, k)| std::cmp::Reverse(k.executions));
    let heavy: u32 = kinds.iter().map(|(_, k)| k.lists).sum();
    let heavy_ms: f64 = kinds.iter().fold(0.0, |sum, (_, k)| sum + k.card_ms);
    tracing::info!(
        "heavy host lists (VICTORY_HEAVY_LISTS={at}): {heavy} of {} lists closed in {secs:.1} s, in {} target sets; \
         card time a second: heavy lists {:.0} ms, other lists {:.0} ms ({} lists timed, without overlap; the card busy {:.0}% of their span)",
        s.lists,
        kinds.len(),
        heavy_ms / secs,
        other_ms / secs,
        s.timed.len(),
        busy * 100.0
    );
    for (t, k) in kinds.iter().take(4) {
        tracing::info!("  {}", kind_text(t, k, secs));
        tracing::info!("  {}", kind_recording_text(t, k, secs));
        tracing::info!("  {}", kind_paths_text(t, k));
    }
    tracing::info!("  {}", light_text(&light_pipelines, secs));
    let heavy_recorded = kinds.iter().fold(Recorded::default(), |mut all, (_, k)| {
        all.merge(&k.recorded);
        all
    });
    tracing::info!(
        "  recording: heavy lists {}; light lists {}; lists that recorded {} ms or more: {} ({} logged)",
        heavy_recorded.text(secs),
        s.light.text(secs),
        long_ns() / 1_000_000,
        s.long,
        s.long_logged
    );
}

/// A kind's recording time ("recording of that kind ..."), the line after its kind line.
fn kind_recording_text(t: &Target, k: &Kind, secs: f64) -> String {
    format!(
        "recording of that kind ({} at {}x{}): {}",
        formats(&t.formats),
        t.width,
        t.height,
        k.recorded.text(secs)
    )
}

/// A kind's clamp paths ("clamp paths of that kind ..."), a list's average:
/// the executions on each path that had any, and the clamp passes (new
/// batches, windows clamped ahead, own clamps: each a compute pass with its
/// barriers, and the graphics pipeline and root signature bound again).
fn kind_paths_text(t: &Target, k: &Kind) -> String {
    let lists = k.lists.max(1) as f64;
    let counted: u64 = k.paths.iter().sum();
    let ran: Vec<String> = k
        .paths
        .iter()
        .zip(PATH_NAMES)
        .filter(|(n, _)| **n > 0)
        .map(|(n, name)| format!("{:.1} {name}", *n as f64 / lists))
        .collect();
    let passes: u64 = k.paths[PATH_NEW..PATH_WINDOW].iter().sum::<u64>() + k.paths[PATH_WINDOW + 1..].iter().sum::<u64>();
    format!(
        "clamp paths of that kind ({} at {}x{}): {:.1} executions a list, {:.1} clamp passes a list: {}",
        formats(&t.formats),
        t.width,
        t.height,
        counted as f64 / lists,
        passes as f64 / lists,
        if ran.is_empty() { "none".to_owned() } else { ran.join(", ") }
    )
}

/// The light lists' card time by pipeline ("light lists by pipeline ..."), as `heavy_lists.py` reads it.
fn light_text(by_pipeline: &HashMap<String, f64>, secs: f64) -> String {
    let mut top: Vec<(&String, &f64)> = by_pipeline.iter().collect();
    top.sort_by(|a, b| b.1.total_cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let most: Vec<String> = top
        .iter()
        .take(15)
        .map(|(name, ms)| format!("{:.1} {}", **ms / secs.max(0.001), name.chars().take(140).collect::<String>()))
        .collect();
    format!("light lists by pipeline (card ms a second, shared evenly among a list's pipelines): {}", most.join(" | "))
}

/// One kind's line ("heavy kind: ..."), as `D:\Games\handoff\tools\heavy_lists.py` reads it. With card
/// time (`Stamps`): "; card <ms> ms a list over <n> timed, <ms> ms a second, <us> us an execution" before
/// "; most run:".
fn kind_text(t: &Target, k: &Kind, secs: f64) -> String {
    let lists = u64::from(k.lists.max(1));
    let mut ran: Vec<(&String, &u64)> = k.pipelines.iter().collect();
    ran.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let most: Vec<String> = ran
        .iter()
        .take(6)
        .map(|(name, n)| format!("{:.0} a list {}", **n as f64 / lists as f64, name.chars().take(140).collect::<String>()))
        .collect();
    let card = if k.timed > 0 {
        let per_list = k.card_ms / f64::from(k.timed);
        let per_execution = per_list * 1e3 / (k.executions as f64 / lists as f64).max(1.0);
        format!(
            "; card {per_list:.2} ms a list over {} timed, {:.0} ms a second, {per_execution:.1} us an execution",
            k.timed,
            k.card_ms / secs.max(0.001)
        )
    } else {
        String::new()
    };
    format!(
        "heavy kind: {} lists, {} executions each ({} mesh, {} into other targets) and {} direct draws, {} pipelines; {} at {}x{}{card}; most run: {}",
        k.lists,
        k.executions / lists,
        k.mesh / lists,
        k.elsewhere / lists,
        k.direct / lists,
        ran.len(),
        formats(&t.formats),
        t.width,
        t.height,
        most.join(" | ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_time_adds_up_by_list_and_reads_as_expected() {
        let mut t = Tally::default();
        t.recorded(std::time::Duration::from_micros(1500), 0);
        t.recorded(std::time::Duration::from_micros(23_500), 4000);
        t.executions = 716;
        assert_eq!((t.calls, t.record_ns, t.wait_us), (2, 25_000_000, 4000));
        let (mut r, mut other) = (Recorded::default(), Recorded::default());
        r.add(&t);
        let mut short = Tally::default();
        short.recorded(std::time::Duration::from_millis(5), 0);
        other.add(&short);
        r.merge(&other);
        assert_eq!((r.lists, r.ns, r.max_ns, r.wait_us), (2, 30_000_000, 25_000_000, 4000));
        assert_eq!(r.text(5.0), "15.00 ms a list (longest 25.0), 6 ms a second, 1 of it waiting for pipelines");
        let gbuffer = Target { formats: [28, 28, 10, 0, 0, 0, 0, 0, 20], width: 2560, height: 1440 };
        assert_eq!(
            long_text(&t, Some(&gbuffer), 40),
            "long list recording (VICTORY_HEAVY_LISTS): 25.0 ms in 2 calls, 4.0 ms of it waiting for pipelines; \
             716 executions, 0 direct draws; heavy, colour 28 28 10 / depth 20 at 2560x1440"
        );
        assert!(long_text(&short, None, 3).ends_with("; light, 3 pipelines"));
        let k = Kind { recorded: r, ..Kind::default() };
        assert!(kind_recording_text(&gbuffer, &k, 5.0).starts_with("recording of that kind (colour 28 28 10 / depth 20 at 2560x1440): 15.00 ms a list"));
        // Off in tests (no switch): closing still empties the recording time.
        assert!(closed(&mut t, &std::collections::BTreeSet::new()).is_none());
        assert_eq!((t.calls, t.record_ns), (0, 0));
    }

    #[test]
    fn a_tally_counts_by_target_and_pipeline_and_empties_at_close() {
        let mut t = Tally::default();
        let shadow = [0, 0, 0, 0, 0, 0, 0, 0, 40];
        t.note("p1", false, &shadow, (2048, 2048));
        t.note("p1", true, &shadow, (2048, 2048));
        t.note("p2", false, &[10, 0, 0, 0, 0, 0, 0, 0, 40], (2560, 1440));
        assert_eq!((t.executions, t.mesh), (3, 1));
        assert_eq!(t.by_target.len(), 2);
        assert_eq!(t.by_pipeline["p1"], 2);
        // Off (no switch in tests): the tally is still emptied, nothing to time.
        assert!(closed(&mut t, &std::collections::BTreeSet::new()).is_none());
        assert_eq!(t.executions, 0);
        assert!(t.by_pipeline.is_empty());
    }

    /// The exact text `heavy_lists.py` parses (its KIND and RUN patterns).
    #[test]
    fn a_kind_line_reads_as_the_reader_expects() {
        let t = Target { formats: [0, 0, 0, 0, 0, 0, 0, 0, 40], width: 2048, height: 2048 };
        let mut k = Kind { lists: 2, executions: 1800, mesh: 280, direct: 20, elsewhere: 4, ..Kind::default() };
        k.pipelines.insert("[mesh d4111a6e6ea49d91, pixel c0a7fe77b1862e10]".to_owned(), 600);
        k.pipelines.insert("[vertex 58d926085fca4999, pixel edc1cad8ffb79bc9]".to_owned(), 200);
        assert_eq!(
            kind_text(&t, &k, 5.0),
            "heavy kind: 2 lists, 900 executions each (140 mesh, 2 into other targets) and 10 direct draws, 2 pipelines; \
             colour none / depth 40 at 2048x2048; most run: 300 a list [mesh d4111a6e6ea49d91, pixel c0a7fe77b1862e10] | \
             100 a list [vertex 58d926085fca4999, pixel edc1cad8ffb79bc9]"
        );
        // With card time: 2 timed lists of 9 ms each in 5 s; 900 executions a list.
        k.card_ms = 18.0;
        k.timed = 2;
        assert_eq!(
            kind_text(&t, &k, 5.0),
            "heavy kind: 2 lists, 900 executions each (140 mesh, 2 into other targets) and 10 direct draws, 2 pipelines; \
             colour none / depth 40 at 2048x2048; card 9.00 ms a list over 2 timed, 4 ms a second, 10.0 us an execution; \
             most run: 300 a list [mesh d4111a6e6ea49d91, pixel c0a7fe77b1862e10] | 100 a list [vertex 58d926085fca4999, pixel edc1cad8ffb79bc9]"
        );
    }

    #[test]
    fn clamp_paths_add_up_and_read_as_expected() {
        let mut t = Tally::default();
        for path in [0, 0, 0, 3, 8, 9, 10, 12, 12, 99] {
            t.note_path(path);
        }
        assert_eq!(t.paths.iter().sum::<u32>(), 9);
        let mut k = Kind { lists: 2, ..Kind::default() };
        for (all, n) in k.paths.iter_mut().zip(t.paths) {
            *all += 2 * u64::from(n);
        }
        let g = Target { formats: [28, 0, 0, 0, 0, 0, 0, 0, 20], width: 2560, height: 1440 };
        assert_eq!(
            kind_paths_text(&g, &k),
            "clamp paths of that kind (colour 28 / depth 20 at 2560x1440): 9.0 executions a list, 5.0 clamp passes a list: \
             3.0 batched, 1.0 new batch after a storing draw, 1.0 window, 1.0 window clamped ahead, 1.0 own clamp, count buffer, \
             2.0 own clamp, one record"
        );
        assert!(kind_paths_text(&g, &Kind::default()).ends_with("0.0 clamp passes a list: none"));
    }

    #[test]
    fn stamps_turn_into_milliseconds_and_odd_ones_are_left_out() {
        assert_eq!(ticks_ms(1_000_000, 1_009_000, 1_000_000_000), Some(0.009));
        assert_eq!(ticks_ms(0, 5, 1_000), None);
        assert_eq!(ticks_ms(9, 5, 1_000), None);
        assert_eq!(ticks_ms(1, 2_000_000, 1_000), None);
    }

    /// Lists A [0, 10] and B opened at 2 (while A ran) and ended at 15, then C
    /// [20, 21] after an idle gap: 10 + 5 + 1 ms, never more than the span.
    #[test]
    fn overlapping_lists_share_the_card_without_counting_twice() {
        let light = || Goes::Light(Vec::new());
        let mut timed = vec![
            Timed { begin: 2_000, end: 15_000, goes: light() },
            Timed { begin: 20_000, end: 21_000, goes: light() },
            Timed { begin: 0, end: 10_000, goes: light() },
        ];
        // A begin of 0 is never stored (`ticks_ms`); here it stands for the first list.
        let (ms, busy) = without_overlap(&mut timed, 1_000_000);
        assert_eq!(ms, vec![10.0, 5.0, 1.0]);
        assert!((busy - 16.0 / 21.0).abs() < 1e-9);
    }

    #[test]
    fn light_lists_name_their_busiest_pipelines() {
        let mut by = HashMap::new();
        by.insert("[compute 052a2316a03b9ba1]".to_owned(), 50.0);
        by.insert("(no pipeline: copies, clears, barriers)".to_owned(), 10.0);
        assert_eq!(
            light_text(&by, 5.0),
            "light lists by pipeline (card ms a second, shared evenly among a list's pipelines): \
             10.0 [compute 052a2316a03b9ba1] | 2.0 (no pipeline: copies, clears, barriers)"
        );
    }

    #[test]
    fn formats_name_colour_and_depth() {
        assert_eq!(formats(&[0, 0, 0, 0, 0, 0, 0, 0, 40]), "colour none / depth 40");
        assert_eq!(formats(&[10, 28, 0, 0, 0, 0, 0, 0, 0]), "colour 10 28 / depth none");
    }
}
