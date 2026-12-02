//! The Hitman-X HUD (`VICTORY_HUD=play|benchmark|diagnostics|off`, or 1, 2,
//! 3; not set: Play, the default since 2026-12-02; `panel`: the older
//! diagnostics panel of [`super::panel`]; shown while `VICTORY_PANEL=1`). F3
//! steps Off, Play, Benchmark, Diagnostics while our window has the focus.
//! The design is the user's reference `hitman-x-hud.html` (2026-12-01): the
//! Play view a strip with the rendered and displayed frame rates, a spark line
//! and the frame-generation and ray-tracing state; the Benchmark view a card
//! with the 1 % low, the 99th percentile frame, the last 120 rendered frames,
//! the card's and the PC's load and memory, the console and the upscaling.
//! The Diagnostics view (the user's picture of 2026-12-02) is a column of
//! every reading with its unit and the window it was taken over: the frame
//! rates (the output rate marked measured or estimated), the scene, the card,
//! the panel's layer counters, memory, the processor, the machine's parts by
//! name, and four graphs of the last 60 seconds placed by elapsed time.
//!
//! What it costs the frame: the presenting thread notes each frame's time in a
//! fixed history and, twice a second, hands a snapshot of the counters to a
//! thread of its own (taken with `try_lock`: nobody waits). That thread draws
//! the picture with Windows' fonts into a bitmap of its own (GDI), turns it
//! into the swap chain's format and writes it into one of four upload buffers;
//! the presenting thread then records one copy of it into a buffer in the
//! card's memory and, every frame, the copy of that box onto the swap chain's
//! buffer, as the panel does. No read back from the card, no allocation per
//! frame, no wait. A value the run does not have shows as an em dash.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::Foundation::{POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi as gdi;

use super::{Host, HostList, transition};

/// What is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum View {
    Off,
    Play,
    Benchmark,
    Diagnostics,
}

impl View {
    fn code(self) -> u8 {
        match self {
            View::Off => 0,
            View::Play => 1,
            View::Benchmark => 2,
            View::Diagnostics => 3,
        }
    }

    fn of(code: u8) -> View {
        match code {
            1 => View::Play,
            2 => View::Benchmark,
            3 => View::Diagnostics,
            _ => View::Off,
        }
    }

    fn name(self) -> &'static str {
        match self {
            View::Off => "off",
            View::Play => "play",
            View::Benchmark => "benchmark",
            View::Diagnostics => "diagnostics",
        }
    }

    /// The view F3 steps to.
    fn next(self) -> View {
        match self {
            View::Off => View::Play,
            View::Play => View::Benchmark,
            View::Benchmark => View::Diagnostics,
            View::Diagnostics => View::Off,
        }
    }

    /// A `VICTORY_HUD` value; anything else is Off.
    fn parse(value: &str) -> View {
        match value.trim().to_ascii_lowercase().as_str() {
            "play" | "1" => View::Play,
            "benchmark" | "bench" | "2" => View::Benchmark,
            "diagnostics" | "diag" | "3" => View::Diagnostics,
            _ => View::Off,
        }
    }
}

/// `VICTORY_HUD`: the view at the start. Not set: the Play view (2026-12-02,
/// the user: "make our HUD the default"); `VICTORY_HUD=panel`: `None`, the
/// older panel as before.
pub(super) fn asked() -> Option<View> {
    static ASKED: OnceLock<Option<View>> = OnceLock::new();
    *ASKED.get_or_init(|| asked_from(std::env::var("VICTORY_HUD").ok().as_deref()))
}

fn asked_from(value: Option<&str>) -> Option<View> {
    match value {
        None => Some(View::Play),
        Some(v) if v.trim().eq_ignore_ascii_case("panel") => None,
        Some(v) => Some(View::parse(v)),
    }
}

#[cfg(test)]
#[test]
fn the_hud_is_the_default_and_panel_brings_the_old_one_back() {
    assert_eq!(asked_from(None), Some(View::Play));
    assert_eq!(asked_from(Some(" Panel ")), None);
    assert_eq!(asked_from(Some("benchmark")), Some(View::Benchmark));
    assert_eq!(asked_from(Some("off")), Some(View::Off));
}

static VIEW: AtomicU8 = AtomicU8::new(0);

/// F3 was pressed since the last call, with one of our windows in front.
fn pressed() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_F3};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    static DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // SAFETY: a plain query.
    let down = unsafe { GetAsyncKeyState(i32::from(VK_F3)) } < 0;
    if DOWN.swap(down, Relaxed) || !down {
        return false;
    }
    let mut process = 0;
    // SAFETY: plain queries; room for the answer.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    process == std::process::id()
}

/// Rendered frames kept for the 1 % low and the 99th percentile.
const HISTORY: usize = 1024;
/// Frames the Benchmark view plots, and the Play view's spark line.
const PLOTTED: usize = 120;
const SPARK: usize = 36;
/// How often the picture is made again.
const EVERY: Duration = Duration::from_millis(500);
/// Upload buffers the pictures go through in turn (at two a second the card
/// copied one two seconds before it is written again).
const UPLOADS: usize = 4;
/// Frame times counted as hitches in the Diagnostics view, milliseconds.
const HITCH_MS: [f32; 2] = [100.0, 250.0];
/// The elapsed time the Diagnostics view's graphs and hitch counts cover
/// (time, not frames: at 5 frames a second a frame count would reach back
/// minutes).
const WINDOW: Duration = Duration::from_secs(60);

/// Frame generation as the HUD says it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum FrameGen {
    /// Not asked for (or asked and off now: menus, loads).
    Off,
    /// On: frames shown per frame of the title.
    On(u32),
    /// Asked for, but Streamline did not make it ready.
    Unknown,
}

/// What the presenting thread hands over: the frame times and the counters'
/// differences over the last half second. The rest the drawing thread asks
/// itself.
#[derive(Clone)]
struct Snapshot {
    view: View,
    format: DXGI_FORMAT,
    out: (u32, u32),
    times: [f32; HISTORY],
    count: usize,
    head: usize,
    rendered: Option<f64>,
    /// The output frame rate where it was measured: the presents without
    /// frame generation, Streamline's count of frames it presented with it.
    displayed: Option<f64>,
    /// The output frame rate where it could only be estimated (frame
    /// generation on without Streamline's count: the rendered rate times its
    /// multiplier).
    output_estimate: Option<f64>,
    gpu_busy: Option<f64>,
    framegen: FrameGen,
    /// What the presenting thread spent on the HUD, microseconds a frame.
    cost_us: f64,
    /// When the window these readings cover ended, and its length in seconds.
    at: Instant,
    seconds: f64,
    /// Frames in the window.
    frames: f64,
    /// Its longest frame, milliseconds.
    longest_ms: Option<f64>,
    /// Its frames over each of [`HITCH_MS`].
    hitches: [u32; 2],
    /// Per frame over the window: the frame, the card busy (by the layer's
    /// card clock, no read back), the submitting thread waiting for the card,
    /// all milliseconds; draws and draws dropped.
    frame_ms: Option<f64>,
    gpu_ms: Option<f64>,
    wait_ms: Option<f64>,
    draws: Option<f64>,
    dropped: Option<f64>,
    /// The panel's layer counters per frame: the submitting thread at work,
    /// the card idle while it worked, recording, copying back (all
    /// milliseconds), and megabytes sent up, of textures refreshed and copied
    /// back.
    submit_ms: Option<f64>,
    behind_ms: Option<f64>,
    record_ms: Option<f64>,
    copy_back_ms: Option<f64>,
    up_mb: Option<f64>,
    textures_mb: Option<f64>,
    back_mb: Option<f64>,
}

impl Snapshot {
    fn empty() -> Snapshot {
        Snapshot {
            view: View::Off,
            format: DXGI_FORMAT_UNKNOWN,
            out: (0, 0),
            times: [0.0; HISTORY],
            count: 0,
            head: 0,
            rendered: None,
            displayed: None,
            output_estimate: None,
            gpu_busy: None,
            framegen: FrameGen::Off,
            cost_us: 0.0,
            at: Instant::now(),
            seconds: 0.0,
            frames: 0.0,
            longest_ms: None,
            hitches: [0; 2],
            frame_ms: None,
            gpu_ms: None,
            wait_ms: None,
            draws: None,
            dropped: None,
            submit_ms: None,
            behind_ms: None,
            record_ms: None,
            copy_back_ms: None,
            up_mb: None,
            textures_mb: None,
            back_mb: None,
        }
    }

    /// The last `n` frame times, oldest first, into `out` (its first `n`).
    fn last(&self, n: usize, out: &mut [f32]) -> usize {
        let n = n.min(self.count).min(out.len());
        for (i, slot) in out[..n].iter_mut().enumerate() {
            let at = (self.head + HISTORY - n + i) % HISTORY;
            *slot = self.times[at];
        }
        n
    }
}

/// The 1 % low (frames a second over the slowest 1 % of the frames) and the
/// 99th percentile frame time of `times` (sorted in place). `None` under 30
/// frames.
fn lows(times: &mut [f32]) -> Option<(f64, f64)> {
    let n = times.len();
    if n < 30 {
        return None;
    }
    times.sort_unstable_by(|a, b| a.total_cmp(b));
    let p99 = f64::from(times[(n * 99).div_ceil(100) - 1]);
    let slow = n.div_ceil(100);
    let mean: f64 = times[n - slow..].iter().map(|&t| f64::from(t)).sum::<f64>() / slow as f64;
    Some((1e3 / mean.max(0.001), p99))
}

/// A picture made, for the presenting thread.
#[derive(Clone)]
struct Done {
    serial: u64,
    surfaces: Arc<Surfaces>,
    upload: usize,
    size: (u32, u32),
}

/// The buffers pictures of one format and scale go through.
struct Surfaces {
    format: DXGI_FORMAT,
    scale: u32,
    pitch: u32,
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    card: ID3D12Resource,
}

// SAFETY: free-threaded resources; an upload buffer is written by the drawing
// thread alone, two seconds after the card copied it.
unsafe impl Send for Surfaces {}
unsafe impl Sync for Surfaces {}

/// Between the presenting and the drawing thread.
struct Shared {
    asked: Mutex<Option<Box<Snapshot>>>,
    wake: Condvar,
    done: Mutex<Option<Done>>,
    /// Snapshots drawn, for the presenting thread to fill again.
    spare: Mutex<Option<Box<Snapshot>>>,
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| Shared { asked: Mutex::new(None), wake: Condvar::new(), done: Mutex::new(None), spare: Mutex::new(None) })
}

/// The HUD of a presenter.
pub(super) struct Hud {
    times: [f32; HISTORY],
    count: usize,
    head: usize,
    last: Option<Instant>,
    since: Instant,
    frames: u32,
    /// The window's longest frame and its frames over each of [`HITCH_MS`].
    longest: f32,
    hitches: [u32; 2],
    before: [u64; COUNTED],
    format: DXGI_FORMAT,
    out: (u32, u32),
    cost: Duration,
    spare: Option<Box<Snapshot>>,
    shown: Option<Done>,
    thread: bool,
}

impl Hud {
    pub(super) fn new(view: View) -> Hud {
        VIEW.store(view.code(), Relaxed);
        tracing::info!(view = view.name(), "HUD (VICTORY_HUD): F3 steps off, play, benchmark, diagnostics");
        Hud {
            times: [0.0; HISTORY],
            count: 0,
            head: 0,
            last: None,
            since: Instant::now(),
            frames: 0,
            longest: 0.0,
            hitches: [0; 2],
            before: counters(),
            format: DXGI_FORMAT_UNKNOWN,
            out: (0, 0),
            cost: Duration::ZERO,
            spare: None,
            shown: None,
            thread: false,
        }
    }

    /// A frame of the title was presented.
    pub(super) fn frame(&mut self) {
        let now = Instant::now();
        if pressed() {
            let was = View::of(VIEW.load(Relaxed));
            let next = was.next();
            VIEW.store(next.code(), Relaxed);
            // (Each step in the log: run 20:34 switched once with no key of ours.)
            tracing::info!(from = was.name(), to = next.name(), "HUD (VICTORY_HUD): F3 down with our window in front");
        }
        if let Some(last) = self.last.replace(now) {
            let ms = (now - last).as_secs_f32() * 1e3;
            self.times[self.head] = ms;
            self.head = (self.head + 1) % HISTORY;
            self.count = (self.count + 1).min(HISTORY);
            self.longest = self.longest.max(ms);
            self.hitches[0] += u32::from(ms > HITCH_MS[0]);
            self.hitches[1] += u32::from(ms > HITCH_MS[1]);
        }
        self.frames += 1;
        let view = View::of(VIEW.load(Relaxed));
        let elapsed = now - self.since;
        if elapsed < EVERY {
            return;
        }
        let counters = counters();
        let frames = f64::from(self.frames);
        let seconds = elapsed.as_secs_f64();
        if view != View::Off && self.format != DXGI_FORMAT_UNKNOWN {
            let began = Instant::now();
            self.post(view, frames, seconds, now, counters);
            self.cost += began.elapsed();
        }
        (self.since, self.frames, self.before, self.longest, self.hitches) = (now, 0, counters, 0.0, [0; 2]);
        HUD_COST_NS.fetch_add(self.cost.as_nanos() as u64, Relaxed);
        HUD_FRAMES.fetch_add(frames as u64, Relaxed);
        self.cost = Duration::ZERO;
    }

    /// The snapshot of the last half second, to the drawing thread.
    fn post(&mut self, view: View, frames: f64, seconds: f64, now: Instant, counters: [u64; COUNTED]) {
        let mut snap = match self.spare.take().or_else(|| shared().spare.try_lock().ok().and_then(|mut s| s.take())) {
            Some(s) => s,
            None => Box::new(Snapshot::empty()),
        };
        let delta = |i: usize| {
            let (was, is) = (self.before[i], counters[i]);
            if is >= was { is - was } else { is }
        };
        let fg = crate::streamline::hud_framegen();
        let (on, shown) = (delta(1), delta(2));
        let framegen = if !fg.asked {
            FrameGen::Off
        } else if !fg.ready {
            FrameGen::Unknown
        } else if on > 0 {
            FrameGen::On(fg.times)
        } else {
            FrameGen::Off
        };
        let rendered = (frames >= 2.0).then(|| frames / seconds);
        let (output, measured) = output_fps(framegen, rendered, shown, seconds);
        let per_frame = |v: u64, unit: f64| Some(v as f64 / unit / frames.max(1.0));
        // The card's idle time while nothing of ours was queued, per frame.
        let idle_ms = delta(0) as f64 / 1e3 / frames.max(1.0);
        let frame_ms = seconds * 1e3 / frames.max(1.0);
        let gpu_busy = (delta(0) > 0).then(|| ((frame_ms - idle_ms.min(frame_ms)) / frame_ms * 100.0).clamp(0.0, 100.0));
        snap.view = view;
        snap.format = self.format;
        snap.out = self.out;
        snap.times = self.times;
        snap.count = self.count;
        snap.head = self.head;
        snap.rendered = rendered;
        snap.displayed = output.filter(|_| measured);
        snap.output_estimate = output.filter(|_| !measured);
        snap.gpu_busy = gpu_busy;
        snap.framegen = framegen;
        snap.cost_us = self.cost.as_secs_f64() * 1e6 / frames.max(1.0);
        snap.at = now;
        snap.seconds = seconds;
        snap.frames = frames;
        snap.longest_ms = (self.longest > 0.0).then_some(f64::from(self.longest));
        snap.hitches = self.hitches;
        snap.frame_ms = Some(frame_ms);
        snap.gpu_ms = (delta(0) > 0).then(|| frame_ms - idle_ms.min(frame_ms));
        snap.wait_ms = per_frame(delta(3), 1e3);
        snap.draws = per_frame(delta(4), 1.0);
        snap.dropped = per_frame(delta(5), 1.0);
        snap.submit_ms = per_frame(delta(6), 1e3);
        snap.behind_ms = per_frame(delta(7), 1e3);
        snap.copy_back_ms = per_frame(delta(8), 1e3);
        snap.up_mb = per_frame(delta(9), 1e6);
        snap.textures_mb = per_frame(delta(10), 1e6);
        snap.record_ms = per_frame(delta(11), 1e6);
        snap.back_mb = per_frame(delta(12), 1e6);
        if !self.thread {
            self.thread = std::thread::Builder::new().name("hud".into()).spawn(drawing).is_ok();
        }
        if let Ok(mut asked) = shared().asked.try_lock() {
            self.spare = asked.replace(snap);
            shared().wake.notify_one();
        } else {
            self.spare = Some(snap);
        }
    }

    /// Records the copy of the HUD onto `back`, a buffer of the swap chain of
    /// that size and format in the state to be copied into.
    pub(super) fn draw(&mut self, _host: &Host, list: &HostList, back: &ID3D12Resource, (width, height): (u32, u32), format: DXGI_FORMAT) {
        let began = Instant::now();
        (self.format, self.out) = (format, (width, height));
        if View::of(VIEW.load(Relaxed)) == View::Off {
            self.shown = None;
            return;
        }
        // Not the title's: the frame recorder leaves it out.
        let _ours = crate::replay::record::unrecorded();
        let fresh = shared().done.try_lock().ok().and_then(|d| d.clone()).filter(|d| self.shown.as_ref().is_none_or(|s| s.serial != d.serial));
        let list = &list.list;
        if let Some(done) = fresh {
            if done.surfaces.format != format {
                return;
            }
            let bytes = u64::from(done.surfaces.pitch) * u64::from(done.size.1);
            // SAFETY: an open list; buffers of the picture's size, the upload written two seconds after the card last read it.
            unsafe {
                list.CopyBufferRegion(&done.surfaces.card, 0, &done.surfaces.uploads[done.upload].0, 0, bytes);
                list.ResourceBarrier(&[transition(&done.surfaces.card, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            }
            self.shown = Some(done);
        }
        let Some(shown) = &self.shown else { return };
        if shown.surfaces.format != format {
            return;
        }
        let margin = 20 * shown.surfaces.scale / 4;
        let (w, h) = (shown.size.0.min(width.saturating_sub(margin)), shown.size.1.min(height.saturating_sub(margin)));
        if w == 0 || h == 0 {
            return;
        }
        // SAFETY: an open list and live resources; the box lies within both.
        unsafe {
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&shown.surfaces.card),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: shown.size.0,
                            Height: shown.size.1,
                            Depth: 1,
                            RowPitch: shown.surfaces.pitch,
                        },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let part = D3D12_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
            list.CopyTextureRegion(&to, margin, margin, 0, &from, Some(&part));
        }
        self.cost += began.elapsed();
    }
}

/// How many counters [`counters`] reads.
const COUNTED: usize = 13;

/// The counters the HUD takes differences of (those that go back to 0 with
/// the frame-rate line count from there): the card's idle time with nothing
/// of ours queued (microseconds), presents with frame generation on, frames
/// Streamline says it presented, the submitting thread waiting for the card
/// (microseconds), draws, draws dropped; then the panel's: the submitting
/// thread's work (microseconds), the card idle while it worked
/// (microseconds), copying back (microseconds), bytes sent up, bytes of
/// textures refreshed, recording (nanoseconds), bytes copied back.
fn counters() -> [u64; COUNTED] {
    use super::{CARD_CLOCK_US, COPY_BACK, PREPARING};
    let fg = crate::streamline::hud_framegen();
    let get = |a: &AtomicU64| a.load(Relaxed);
    [
        get(&CARD_CLOCK_US[0]),
        fg.on_presents,
        fg.shown,
        get(&CARD_CLOCK_US[2]),
        crate::draw::drawn(),
        crate::draw::dropped_now(),
        super::worked(),
        get(&CARD_CLOCK_US[1]),
        get(&COPY_BACK[0]),
        get(&crate::shadow::CARD_STATS[0]),
        get(&PREPARING[3]),
        crate::copystat::peek(crate::copystat::C::RecordNs),
        get(&COPY_BACK[1]),
    ]
}

/// The output frame rate over `seconds` and whether it was measured: without
/// frame generation the presents (the rendered rate); with it the frames
/// Streamline says it presented, and without that count the rendered rate
/// times the multiplier, an estimate.
fn output_fps(framegen: FrameGen, rendered: Option<f64>, shown: u64, seconds: f64) -> (Option<f64>, bool) {
    match framegen {
        FrameGen::Off => (rendered, true),
        FrameGen::On(_) if shown > 0 && seconds > 0.0 => (Some(shown as f64 / seconds), true),
        FrameGen::On(times) => (rendered.map(|r| r * f64::from(times.max(1))), false),
        FrameGen::Unknown => (None, false),
    }
}

/// For the HUD's line in the log: nanoseconds the presenting thread spent on
/// it, and frames.
static HUD_COST_NS: AtomicU64 = AtomicU64::new(0);
static HUD_FRAMES: AtomicU64 = AtomicU64::new(0);

/// The drawing thread: a picture for each snapshot.
fn drawing() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: this thread's own priority.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let mut painter: Option<Painter> = None;
    let mut surfaces: Option<Arc<Surfaces>> = None;
    let mut serial = 0u64;
    let mut turn = 0usize;
    let mut machine = Machine::new();
    let mut history = History::default();
    let mut pictures = Pictures::default();
    let (mut drawn, mut spent, mut longest, mut logged) = (0u64, Duration::ZERO, Duration::ZERO, Instant::now());
    loop {
        let snap = {
            let mut asked = shared().asked.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(s) = asked.take() {
                    break s;
                }
                asked = shared().wake.wait(asked).unwrap_or_else(|e| e.into_inner());
            }
        };
        let began = Instant::now();
        let scale = scale_quarters(snap.out.1);
        let Some(bytes_per_pixel) = pixel_bytes(snap.format) else {
            *shared().spare.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap);
            continue;
        };
        if painter.as_ref().is_none_or(|p| p.scale != scale) {
            painter = Painter::new(scale);
        }
        let Some(painter) = painter.as_mut() else { continue };
        if surfaces.as_ref().is_none_or(|s| s.format != snap.format || s.scale != scale) {
            // (What the card may still read stays: the size changes once or twice in a run.)
            std::mem::forget(surfaces.take());
            surfaces = make_surfaces(snap.format, scale, painter.width, painter.height, bytes_per_pixel);
        }
        let Some(target) = surfaces.clone() else { continue };
        machine.sample();
        history.push(Sample {
            at: snap.at,
            seconds: snap.seconds,
            fps: snap.rendered,
            hitches: snap.hitches,
            cpu_game: machine.cpu_game,
            cpu_pc: machine.cpu_load,
            ram: machine.ram.map(|(u, t)| u as f64 / t.max(1) as f64),
            vram: machine.vram.map(|(u, b)| u as f64 / b.max(1) as f64),
        });
        let size = match snap.view {
            View::Benchmark => painter.benchmark(&snap, &machine),
            View::Diagnostics => painter.diagnostics(&snap, &machine, &history, pictures.costs(Instant::now())),
            _ => painter.play(&snap),
        };
        turn = (turn + 1) % UPLOADS;
        // SAFETY: the upload buffer holds `pitch` bytes for each of the painter's rows; the card read it two seconds ago.
        unsafe { painter.convert(snap.format, size, target.uploads[turn].1, target.pitch as usize) };
        serial += 1;
        *shared().done.lock().unwrap_or_else(|e| e.into_inner()) = Some(Done { serial, surfaces: target, upload: turn, size });
        *shared().spare.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap);
        let took = began.elapsed();
        pictures.push(Instant::now(), took);
        (drawn, spent, longest) = (drawn + 1, spent + took, longest.max(took));
        if logged.elapsed() >= Duration::from_secs(60) {
            let (ns, frames) = (HUD_COST_NS.swap(0, Relaxed), HUD_FRAMES.swap(0, Relaxed));
            tracing::info!(
                "HUD (VICTORY_HUD): view {}, {drawn} pictures drawn on its own thread in {:.2} ms each ({:.2} the longest); the presenting thread {:.1} us a frame",
                View::of(VIEW.load(Relaxed)).name(),
                spent.as_secs_f64() * 1e3 / drawn.max(1) as f64,
                longest.as_secs_f64() * 1e3,
                ns as f64 / 1e3 / frames.max(1) as f64,
            );
            (drawn, spent, longest, logged) = (0, Duration::ZERO, Duration::ZERO, Instant::now());
        }
    }
}

/// One snapshot's readings for the Diagnostics view's graphs and hitch
/// counts: the window it covers ends at `at` and lasts `seconds`.
#[derive(Clone, Copy, Debug)]
struct Sample {
    at: Instant,
    seconds: f64,
    /// Rendered frames a second.
    fps: Option<f64>,
    hitches: [u32; 2],
    /// Percent of all logical processors: this process, the whole PC.
    cpu_game: Option<f64>,
    cpu_pc: Option<f64>,
    /// Shares: the PC's memory in use of installed, the card's in use of
    /// the system's budget.
    ram: Option<f64>,
    vram: Option<f64>,
}

/// The samples of the last [`WINDOW`] of elapsed time (snapshots come only
/// while a view is shown: what was not seen stays empty).
#[derive(Default)]
struct History {
    samples: std::collections::VecDeque<Sample>,
}

impl History {
    fn push(&mut self, sample: Sample) {
        let newest = sample.at;
        self.samples.push_back(sample);
        // (Those whose window ended before the graph's left edge.)
        while self.samples.front().is_some_and(|s| newest.duration_since(s.at) > WINDOW) {
            self.samples.pop_front();
        }
    }

    /// Frames over each of [`HITCH_MS`] in the windows that ended within the
    /// last [`WINDOW`] before `now`, and the seconds those windows cover.
    fn hitches(&self, now: Instant) -> ([u32; 2], f64) {
        let (mut n, mut covered) = ([0u32; 2], 0.0);
        for s in self.samples.iter().filter(|s| now.saturating_duration_since(s.at) <= WINDOW) {
            n[0] += s.hitches[0];
            n[1] += s.hitches[1];
            covered += s.seconds;
        }
        (n, covered.min(WINDOW.as_secs_f64()))
    }
}

/// Where a window ending `age` seconds before now and lasting `seconds` lies
/// on a graph of [`WINDOW`] from `left` to `left + width` (now at the right):
/// its first and last column, at least one wide; `None` off the graph.
fn span_x(age: f64, seconds: f64, left: i32, width: i32) -> Option<(i32, i32)> {
    let window = WINDOW.as_secs_f64();
    let (start, end) = (age + seconds, age);
    if end >= window || width <= 0 {
        return None;
    }
    let at = |a: f64| left + width - ((a.min(window) / window) * f64::from(width)).round() as i32;
    let (x0, x1) = (at(start).max(left), at(end).min(left + width));
    Some(((x0.min(x1 - 1)).max(left), x1))
}

/// The drawing thread's time per picture over the last [`WINDOW`].
#[derive(Default)]
struct Pictures {
    took: std::collections::VecDeque<(Instant, Duration)>,
}

/// [`Pictures`] summed up: mean and longest milliseconds a picture, and how
/// many.
#[derive(Clone, Copy, Debug, Default)]
struct PictureCosts {
    mean_ms: Option<f64>,
    longest_ms: f64,
    count: usize,
}

impl Pictures {
    fn push(&mut self, at: Instant, took: Duration) {
        self.took.push_back((at, took));
        while self.took.front().is_some_and(|(t, _)| at.duration_since(*t) > WINDOW) {
            self.took.pop_front();
        }
    }

    fn costs(&self, now: Instant) -> PictureCosts {
        let kept: Vec<f64> = self.took.iter().filter(|(t, _)| now.saturating_duration_since(*t) <= WINDOW).map(|(_, d)| d.as_secs_f64() * 1e3).collect();
        PictureCosts {
            mean_ms: (!kept.is_empty()).then(|| kept.iter().sum::<f64>() / kept.len() as f64),
            longest_ms: kept.iter().copied().fold(0.0, f64::max),
            count: kept.len(),
        }
    }
}

/// Quarters of a design pixel to a screen pixel: 4 at 1440 lines, 6 at 2160.
fn scale_quarters(height: u32) -> u32 {
    (height * 4 / 1440).clamp(3, 8)
}

/// Bytes of a pixel of the swap chain formats the HUD writes.
fn pixel_bytes(format: DXGI_FORMAT) -> Option<usize> {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
        | DXGI_FORMAT_B8G8R8A8_UNORM
        | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
        | DXGI_FORMAT_R10G10B10A2_UNORM => Some(4),
        DXGI_FORMAT_R16G16B16A16_FLOAT => Some(8),
        _ => None,
    }
}

fn make_surfaces(format: DXGI_FORMAT, scale: u32, width: u32, height: u32, bytes_per_pixel: usize) -> Option<Arc<Surfaces>> {
    let host = super::host()?;
    let pitch = (width * bytes_per_pixel as u32).next_multiple_of(256);
    let bytes = u64::from(pitch) * u64::from(height);
    let uploads = (0..UPLOADS).map(|_| host.upload_buffer(bytes)).collect::<Option<Vec<_>>>()?;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut card: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a buffer.
    unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut card).ok()? };
    Some(Arc::new(Surfaces { format, scale, pitch, uploads, card: card? }))
}

/// What the HUD asks of the machine on its own thread: the card's memory, its
/// name, the processor's name and load, the PC's memory, ray tracing and the
/// upscaling.
struct Machine {
    gpu: String,
    cpu: String,
    /// Percent of all logical processors over the last sample: the whole
    /// PC, this process.
    cpu_load: Option<f64>,
    cpu_game: Option<f64>,
    /// The PC's memory in use and installed (as Windows counts it).
    ram: Option<(u64, u64)>,
    /// The card's memory in use and the system's budget for us.
    vram: Option<(u64, u64)>,
    times: Option<(u64, u64)>,
    /// This process's processor time (100 ns) and when it was read.
    process: Option<(u64, Instant)>,
    rt: &'static str,
    upscale: Option<(&'static str, [u32; 2], [u32; 2])>,
    console: &'static str,
    /// For the Diagnostics view: the parts by name and what they hold.
    parts: Parts,
    /// The processors' clock now (MHz: the base clock times their
    /// performance against it, as Task Manager's speed).
    clock_mhz: Option<f64>,
    clock: Option<Pdh>,
    /// This process's committed memory, the card's shared memory in use,
    /// the PC's memory free, the memory and page file left to commit.
    game_ram: Option<u64>,
    shared: Option<u64>,
    free: Option<u64>,
    commit_left: Option<u64>,
    /// Pipelines queued and not made yet.
    pipelines: u64,
}

/// What the machine is, asked once.
#[derive(Clone, Debug, Default)]
struct Parts {
    /// The processor's full name ("AMD Ryzen 7 7800X3D 8-Core").
    cpu_name: Option<String>,
    cores: Option<u32>,
    threads: Option<u32>,
    base_mhz: Option<u32>,
    dimms: Option<Dimms>,
    /// Installed memory (bytes, what the firmware reports).
    installed: Option<u64>,
    /// The card's own memory (bytes).
    gpu_memory: Option<u64>,
}

impl Machine {
    /// Nothing asked yet (each reading an em dash).
    fn blank() -> Machine {
        Machine {
            gpu: "\u{2014}".into(),
            cpu: "\u{2014}".into(),
            cpu_load: None,
            cpu_game: None,
            ram: None,
            vram: None,
            times: None,
            process: None,
            rt: "RT \u{2014}",
            upscale: None,
            console: "\u{2014}",
            parts: Parts::default(),
            clock_mhz: None,
            clock: None,
            game_ram: None,
            shared: None,
            free: None,
            commit_left: None,
            pipelines: 0,
        }
    }

    fn new() -> Machine {
        let mut m = Machine::blank();
        let gpu = gpu_info();
        let raw = cpu_raw();
        m.gpu = gpu.as_ref().map_or_else(dash, |g| g.0.clone());
        m.cpu = raw.as_deref().map_or_else(dash, short_cpu);
        m.parts = Parts {
            cpu_name: raw.as_deref().map(long_cpu),
            cores: cores(),
            // SAFETY: a plain query.
            threads: Some(unsafe { windows_sys::Win32::System::Threading::GetActiveProcessorCount(windows_sys::Win32::System::Threading::ALL_PROCESSOR_GROUPS) }).filter(|&n| n > 0),
            base_mhz: base_mhz(),
            dimms: smbios().as_deref().and_then(dimms),
            installed: installed(),
            gpu_memory: gpu.map(|g| g.1).filter(|&b| b > 0),
        };
        m.clock = Pdh::open();
        m
    }

    fn sample(&mut self) {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes, GetSystemTimes};
        let mut idle = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut kernel, mut user) = (idle, idle);
        let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        // SAFETY: plain queries into our structures.
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0 {
            let (busy_all, idle) = (ticks(kernel) + ticks(user), ticks(idle));
            if let Some((was_all, was_idle)) = self.times.replace((busy_all, idle)) {
                let all = busy_all.saturating_sub(was_all);
                self.cpu_load = (all > 0).then(|| (1.0 - idle.saturating_sub(was_idle) as f64 / all as f64).clamp(0.0, 1.0) * 100.0);
            }
        }
        let (mut created, mut ended) = (idle, idle);
        let now = Instant::now();
        // SAFETY: our own process; structures to fill.
        if unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut ended, &mut kernel, &mut user) } != 0 {
            let used = ticks(kernel) + ticks(user);
            if let (Some((was, then)), Some(threads)) = (self.process.replace((used, now)), self.parts.threads) {
                let wall = now.duration_since(then).as_secs_f64() * 1e7 * f64::from(threads);
                self.cpu_game = (wall > 0.0).then(|| (used.saturating_sub(was) as f64 / wall * 100.0).clamp(0.0, 100.0));
            }
        }
        // SAFETY: plain data the call fills in.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: a sized structure.
        let ok = unsafe { GlobalMemoryStatusEx(&mut m) } != 0;
        self.ram = ok.then(|| (m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys));
        self.free = ok.then_some(m.ullAvailPhys);
        self.commit_left = ok.then_some(m.ullAvailPageFile);
        let video = super::host().and_then(|h| h.video_memory());
        self.vram = video.map(|[budget, used, ..]| (used, budget));
        self.shared = video.map(|[.., shared]| shared);
        self.game_ram = Some(crate::copystat::process_memory().1).filter(|&b| b > 0);
        self.pipelines = crate::pipeline::making();
        self.clock_mhz = match (&self.clock, self.parts.base_mhz) {
            (Some(pdh), Some(base)) => pdh.read().map(|percent| f64::from(base) * percent / 100.0),
            _ => None,
        };
        self.rt = if crate::pipeline::builder_runs() { "RT SW" } else { "RT OFF" };
        self.upscale = crate::streamline::hud_upscale();
        self.console = match crate::console::current() {
            crate::console::Console::SeriesX => "SERIES X",
            crate::console::Console::SeriesS => "SERIES S",
        };
    }
}

/// The card's name and own memory: the device's adapter, or before there is
/// one (the sample pictures) the first adapter.
fn gpu_info() -> Option<(String, u64)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};
    // SAFETY: plain queries of the adapters.
    let desc = unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1().ok()?;
        let adapter: IDXGIAdapter1 = match super::host() {
            Some(host) => factory.EnumAdapterByLuid(host.device.GetAdapterLuid()).ok()?,
            None => factory.EnumAdapters1(0).ok()?,
        };
        adapter.GetDesc1().ok()?
    };
    let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
    let name = String::from_utf16_lossy(&desc.Description[..len]);
    Some((name.trim_start_matches("NVIDIA ").trim_start_matches("AMD ").trim().to_owned(), desc.DedicatedVideoMemory as u64))
}

/// A value of the first processor's registry key.
fn processor_value(name: &str, kind: u32, out: &mut [u8]) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RegGetValueW};
    let key: Vec<u16> = "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0\0".encode_utf16().collect();
    let value: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut size = out.len() as u32;
    // SAFETY: plain registry query into our buffer of `size` bytes.
    let code = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), kind, std::ptr::null_mut(), out.as_mut_ptr().cast(), &mut size) };
    (code == 0).then_some(size)
}

/// The processor's name as Windows has it.
fn cpu_raw() -> Option<String> {
    let mut bytes = [0u8; 256];
    let size = processor_value("ProcessorNameString", windows_sys::Win32::System::Registry::RRF_RT_REG_SZ, &mut bytes)? as usize;
    let wide: Vec<u16> = bytes[..size.min(bytes.len())].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    Some(String::from_utf16_lossy(&wide))
}

/// The processor's base clock in MHz (its registry `~MHz`).
fn base_mhz() -> Option<u32> {
    let mut bytes = [0u8; 4];
    processor_value("~MHz", windows_sys::Win32::System::Registry::RRF_RT_REG_DWORD, &mut bytes)?;
    Some(u32::from_le_bytes(bytes)).filter(|&mhz| mhz > 0)
}

/// Physical cores (one record of each in the processor topology).
fn cores() -> Option<u32> {
    use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore};
    let mut len = 0u32;
    // SAFETY: asks the size only.
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return None;
    }
    let mut buffer = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: a buffer of `len` bytes, 8-aligned.
    if unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, buffer.as_mut_ptr().cast(), &mut len) } == 0 {
        return None;
    }
    // SAFETY: the bytes of our own buffer.
    let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), len as usize) };
    let (mut at, mut n) = (0usize, 0u32);
    while at + 8 <= bytes.len() {
        let size = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]) as usize;
        if size == 0 {
            break;
        }
        n += 1;
        at += size;
    }
    (n > 0).then_some(n)
}

/// Installed memory as the firmware reports it.
fn installed() -> Option<u64> {
    let mut kib = 0u64;
    // SAFETY: a plain query into our variable.
    (unsafe { windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory(&mut kib) } != 0 && kib > 0).then_some(kib << 10)
}

/// The SMBIOS table as Windows gives it (`RSMB`).
fn smbios() -> Option<Vec<u8>> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemFirmwareTable, RSMB};
    // SAFETY: asks the size only.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if size == 0 {
        return None;
    }
    let mut table = vec![0u8; size as usize];
    // SAFETY: a buffer of `size` bytes.
    let got = unsafe { GetSystemFirmwareTable(RSMB, 0, table.as_mut_ptr(), size) };
    (got != 0 && got <= size).then(|| {
        table.truncate(got as usize);
        table
    })
}

/// The memory sticks: how many, their total size, and the fastest one's
/// speed as it runs (MT/s).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Dimms {
    sticks: u32,
    bytes: u64,
    mts: Option<u32>,
}

/// The memory devices (SMBIOS type 17) with a size in `raw`, Windows' `RSMB`
/// table: an 8-byte header (its length at bytes 4-7), then the structures,
/// each its formatted part and then strings up to a double zero.
fn dimms(raw: &[u8]) -> Option<Dimms> {
    let len = u32::from_le_bytes(raw.get(4..8)?.try_into().ok()?) as usize;
    let table = raw.get(8..)?;
    let table = &table[..len.min(table.len())];
    let mut out = Dimms::default();
    let mut at = 0usize;
    while at + 4 <= table.len() {
        let (kind, size) = (table[at], usize::from(table[at + 1]));
        if size < 4 || at + size > table.len() || kind == 127 {
            break;
        }
        let record = &table[at..at + size];
        let word = |o: usize| record.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let dword = |o: usize| record.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        if kind == 17 {
            // Size: 0 no device, 0xFFFF unknown, 0x7FFF the extended size
            // (MiB) at 0x1C; bit 15 set: KiB, else MiB.
            let bytes = match word(0x0C) {
                None | Some(0) | Some(0xFFFF) => None,
                Some(0x7FFF) => dword(0x1C).map(|mib| u64::from(mib & 0x7FFF_FFFF) << 20),
                Some(s) if s & 0x8000 != 0 => Some(u64::from(s & 0x7FFF) << 10),
                Some(s) => Some(u64::from(s) << 20),
            };
            if let Some(bytes) = bytes.filter(|&b| b > 0) {
                // The configured (running) speed at 0x20, else the rated at
                // 0x15; 0xFFFF: the extended one at 0x58 or 0x54.
                let speed = |at: usize, extended: usize| match word(at) {
                    Some(0xFFFF) => dword(extended).filter(|&v| v > 0),
                    Some(v) if v > 0 => Some(u32::from(v)),
                    _ => None,
                };
                let mts = speed(0x20, 0x58).or_else(|| speed(0x15, 0x54));
                out.sticks += 1;
                out.bytes += bytes;
                out.mts = out.mts.max(mts);
            }
        }
        // The strings end with a double zero.
        let mut end = at + size;
        while end + 1 < table.len() && !(table[end] == 0 && table[end + 1] == 0) {
            end += 1;
        }
        at = end + 2;
    }
    (out.sticks > 0).then_some(out)
}

/// The processors' performance counter (percent of their base clock), read
/// on the drawing thread; PDH, no administrator rights needed.
struct Pdh {
    query: isize,
    counter: isize,
}

impl Pdh {
    fn open() -> Option<Pdh> {
        use windows_sys::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhOpenQueryW};
        let path: Vec<u16> = "\\Processor Information(_Total)\\% Processor Performance\0".encode_utf16().collect();
        let (mut query, mut counter) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: plain PDH calls with our handles; the query is closed on failure.
        unsafe {
            if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                return None;
            }
            if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) != 0 {
                PdhCloseQuery(query);
                return None;
            }
            PdhCollectQueryData(query);
        }
        Some(Pdh { query: query as isize, counter: counter as isize })
    }

    /// Percent of the base clock since the last read.
    fn read(&self) -> Option<f64> {
        use windows_sys::Win32::System::Performance::{PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PdhCollectQueryData, PdhGetFormattedCounterValue};
        // SAFETY: our open query and counter; a structure to fill.
        unsafe {
            if PdhCollectQueryData(self.query as _) != 0 {
                return None;
            }
            let mut value: PDH_FMT_COUNTERVALUE = std::mem::zeroed();
            if PdhGetFormattedCounterValue(self.counter as _, PDH_FMT_DOUBLE, std::ptr::null_mut(), &mut value) != 0 {
                return None;
            }
            let percent = value.Anonymous.doubleValue;
            (percent.is_finite() && percent > 0.0).then_some(percent)
        }
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        // SAFETY: our own query.
        unsafe { windows_sys::Win32::System::Performance::PdhCloseQuery(self.query as _) };
    }
}

/// "Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz" -> "Intel Core i7-9700K";
/// "AMD Ryzen 7 7800X3D 8-Core Processor" -> "AMD Ryzen 7 7800X3D 8-Core".
fn long_cpu(name: &str) -> String {
    let clean = name.replace("(R)", "").replace("(TM)", "").replace("Processor", "");
    let clean = clean.split(" CPU @").next().unwrap_or(&clean).split('@').next().unwrap_or("").to_owned();
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "12th Gen Intel(R) Core(TM) i9-12900K" -> "Core i9-12900K";
/// "AMD Ryzen 9 5950X 16-Core Processor" -> "Ryzen 9 5950X".
fn short_cpu(name: &str) -> String {
    let clean = name.replace("(R)", "").replace("(TM)", "").replace("Processor", "");
    let words: Vec<&str> = clean.split_whitespace().collect();
    let from = words.iter().position(|w| *w == "Core" || *w == "Ryzen" || *w == "Xeon" || *w == "Threadripper").unwrap_or(0);
    let mut kept: Vec<&str> = Vec::new();
    for w in &words[from..] {
        if w.ends_with("-Core") {
            break;
        }
        kept.push(w);
    }
    kept.join(" ")
}

/// Colours as COLORREF (0x00BBGGRR) from 0xRRGGBB.
const fn rgb(c: u32) -> u32 {
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

const SHELL: u32 = 0x111716;
const SHELL_EDGE: u32 = 0x45504a;
const ORANGE: u32 = 0xff8c4d;
const INK: u32 = 0xeef2ec;
const MUTED: u32 = 0xa6afa9;
const COLD: u32 = 0x92cfbd;
const HOT: u32 = 0xff6654;
const LINE: u32 = 0x313b38;
const PLOT: u32 = 0x0c1110;
const HARDWARE: u32 = 0x19201d;
const TRACK: u32 = 0x303a35;
const NOTCH: u32 = 0x15201c;

/// A font of the design: height in design pixels, weight, italic, face,
/// letter spacing in design pixels.
#[derive(Clone, Copy)]
struct FontSpec(f32, u32, bool, &'static str, f32);

const BRAND: FontSpec = FontSpec(24.0, 700, true, "Bahnschrift", 1.0);
const BUILD: FontSpec = FontSpec(10.0, 400, false, "Consolas", 1.8);
const BADGE: FontSpec = FontSpec(11.0, 400, false, "Consolas", 0.7);
const EYEBROW: FontSpec = FontSpec(10.0, 600, false, "Consolas", 1.2);
const READ: FontSpec = FontSpec(39.0, 600, false, "Bahnschrift SemiBold", -1.4);
const UNIT: FontSpec = FontSpec(11.0, 400, false, "Consolas", 0.0);
const PLOTHEAD: FontSpec = FontSpec(12.0, 700, false, "Bahnschrift", 1.3);
const MONO: FontSpec = FontSpec(10.0, 400, false, "Consolas", 0.6);
const DEVICE: FontSpec = FontSpec(15.0, 600, false, "Bahnschrift SemiBold", 0.0);
const FIG: FontSpec = FontSpec(24.0, 600, false, "Bahnschrift SemiBold", 0.0);
/// The Diagnostics view's rows, its figures, and the windows and units beside them.
const ROW: FontSpec = FontSpec(13.0, 400, false, "Consolas", 0.2);
const ROW_BOLD: FontSpec = FontSpec(13.0, 700, false, "Consolas", 0.2);
const TAG: FontSpec = FontSpec(10.5, 400, false, "Consolas", 0.1);
const FONTS: [FontSpec; 13] = [BRAND, BUILD, BADGE, EYEBROW, READ, UNIT, PLOTHEAD, MONO, DEVICE, FIG, ROW, ROW_BOLD, TAG];

/// The Benchmark card's size in design pixels (the widest picture).
const CARD: (f32, f32) = (792.0, 456.0);
/// The Play strip's.
const STRIP: (f32, f32) = (515.0, 50.0);
/// The Diagnostics column's (the tallest picture).
const DIAG: (f32, f32) = (340.0, 842.0);
/// Its rows' height, side margin and graphs' height, design pixels.
const DIAG_ROW: f32 = 16.0;
const DIAG_PAD: f32 = 12.0;
const DIAG_GRAPH: f32 = 22.0;

/// The Diagnostics view's colours: labels, windows and units, the graphs'.
const LABEL: u32 = 0xb6c1b9;
const DIM: u32 = 0x7d8a82;
const WARM: u32 = 0xf4a66c;
const CPU_INK: u32 = 0xff7aa8;
const CPU_PC_INK: u32 = 0x7a4458;
const RAM_INK: u32 = 0xf2d36b;
const VRAM_INK: u32 = 0xd77bff;

/// GDI drawing into a bitmap of the largest picture at one scale.
struct Painter {
    scale: u32,
    k: f32,
    width: u32,
    height: u32,
    dc: gdi::HDC,
    bitmap: gdi::HBITMAP,
    bits: *mut u8,
    fonts: [gdi::HFONT; FONTS.len()],
    wide: Vec<u16>,
    plot: [f32; HISTORY],
    /// Diagnostics rows whose window tag did not fit beside the value.
    crowded: Vec<String>,
}

// SAFETY: the painter is made and used on the drawing thread only.
unsafe impl Send for Painter {}

impl Painter {
    fn new(scale: u32) -> Option<Painter> {
        let k = scale as f32 / 4.0;
        let width = (CARD.0.max(DIAG.0) * k).ceil() as u32 + 2;
        let height = (CARD.1.max(DIAG.1) * k).ceil() as u32 + 2;
        // SAFETY: plain GDI object creation; the bitmap's bits stay valid while it lives.
        unsafe {
            let dc = gdi::CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut info: gdi::BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = size_of::<gdi::BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width as i32;
            info.bmiHeader.biHeight = -(height as i32);
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = gdi::BI_RGB;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap = gdi::CreateDIBSection(dc, &info, gdi::DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                gdi::DeleteDC(dc);
                return None;
            }
            gdi::SelectObject(dc, bitmap);
            gdi::SetBkMode(dc, gdi::TRANSPARENT as i32);
            let fonts = FONTS.map(|f| {
                let face: Vec<u16> = f.3.encode_utf16().chain(Some(0)).collect();
                gdi::CreateFontW(
                    -((f.0 * k).round() as i32),
                    0,
                    0,
                    0,
                    f.1 as i32,
                    u32::from(f.2),
                    0,
                    0,
                    u32::from(gdi::DEFAULT_CHARSET),
                    u32::from(gdi::OUT_TT_PRECIS),
                    u32::from(gdi::CLIP_DEFAULT_PRECIS),
                    u32::from(gdi::ANTIALIASED_QUALITY),
                    u32::from(gdi::DEFAULT_PITCH),
                    face.as_ptr(),
                )
            });
            Some(Painter { scale, k, width, height, dc, bitmap, bits: bits.cast(), fonts, wide: Vec::with_capacity(64), plot: [0.0; HISTORY], crowded: Vec::new() })
        }
    }

    fn px(&self, v: f32) -> i32 {
        (v * self.k).round() as i32
    }

    fn fill(&self, x: i32, y: i32, w: i32, h: i32, colour: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let r = RECT { left: x, top: y, right: x + w, bottom: y + h };
        // SAFETY: our device context; the brush is deleted after use.
        unsafe {
            let brush = gdi::CreateSolidBrush(rgb(colour));
            gdi::FillRect(self.dc, &r, brush);
            gdi::DeleteObject(brush);
        }
    }

    /// A 1-pixel (at least) frame.
    fn edge(&self, x: i32, y: i32, w: i32, h: i32, colour: u32) {
        let t = self.px(1.0).max(1);
        self.fill(x, y, w, t, colour);
        self.fill(x, y + h - t, w, t, colour);
        self.fill(x, y, t, h, colour);
        self.fill(x + w - t, y, t, h, colour);
    }

    fn font(&self, spec: FontSpec) {
        let i = FONTS.iter().position(|f| f.0 == spec.0 && f.1 == spec.1 && f.3 == spec.3).unwrap_or(0);
        // SAFETY: our device context and fonts.
        unsafe {
            gdi::SelectObject(self.dc, self.fonts[i]);
            gdi::SetTextCharacterExtra(self.dc, (spec.4 * self.k).round() as i32);
        }
    }

    fn encode(&mut self, text: &str) {
        self.wide.clear();
        self.wide.extend(text.encode_utf16());
    }

    fn measure(&mut self, spec: FontSpec, text: &str) -> i32 {
        self.font(spec);
        self.encode(text);
        let mut size = SIZE { cx: 0, cy: 0 };
        // SAFETY: our device context and string.
        unsafe { gdi::GetTextExtentPoint32W(self.dc, self.wide.as_ptr(), self.wide.len() as i32, &mut size) };
        size.cx
    }

    /// Draws `text` with its cell's top at `y`; returns its width.
    fn text(&mut self, x: i32, y: i32, spec: FontSpec, colour: u32, text: &str) -> i32 {
        let width = self.measure(spec, text);
        // SAFETY: our device context and string.
        unsafe {
            gdi::SetTextColor(self.dc, rgb(colour));
            gdi::TextOutW(self.dc, x, y, self.wide.as_ptr(), self.wide.len() as i32);
        }
        width
    }

    /// Draws `text` ending at `right`.
    fn text_right(&mut self, right: i32, y: i32, spec: FontSpec, colour: u32, text: &str) -> i32 {
        let width = self.measure(spec, text);
        self.text(right - width, y, spec, colour, text)
    }

    /// The design's mark: a slanted H with a bar, `w` by `h` design pixels.
    fn mark(&self, x: i32, y: i32, w: f32, h: f32) {
        let tan = (-14f32).to_radians().tan();
        let (k, cy) = (self.k, h / 2.0);
        let at = |px: f32, py: f32| POINT { x: x + ((px * w + tan * (py * h - cy)) * k).round() as i32, y: y + (py * h * k).round() as i32 };
        let h_shape = [
            (0.0, 0.0),
            (0.23, 0.0),
            (0.23, 0.34),
            (0.55, 0.34),
            (0.55, 0.0),
            (0.78, 0.0),
            (0.78, 1.0),
            (0.55, 1.0),
            (0.55, 0.59),
            (0.23, 0.59),
            (0.23, 1.0),
            (0.0, 1.0),
        ]
        .map(|(a, b)| at(a, b));
        let bar = [(0.86, 0.0), (1.0, 0.0), (1.0, 1.0), (0.86, 1.0)].map(|(a, b)| at(a, b));
        // SAFETY: our device context; the brush is deleted after use.
        unsafe {
            let brush = gdi::CreateSolidBrush(rgb(ORANGE));
            let old_brush = gdi::SelectObject(self.dc, brush);
            let old_pen = gdi::SelectObject(self.dc, gdi::GetStockObject(gdi::NULL_PEN));
            gdi::Polygon(self.dc, h_shape.as_ptr(), h_shape.len() as i32);
            gdi::Polygon(self.dc, bar.as_ptr(), bar.len() as i32);
            gdi::SelectObject(self.dc, old_pen);
            gdi::SelectObject(self.dc, old_brush);
            gdi::DeleteObject(brush);
        }
    }

    fn line(&self, points: &[POINT], colour: u32, width: f32) {
        // SAFETY: our device context; the pen is deleted after use.
        unsafe {
            let pen = gdi::CreatePen(gdi::PS_SOLID, ((width * self.k).round() as i32).max(1), rgb(colour));
            let old = gdi::SelectObject(self.dc, pen);
            gdi::Polyline(self.dc, points.as_ptr(), points.len() as i32);
            gdi::SelectObject(self.dc, old);
            gdi::DeleteObject(pen);
        }
    }

    /// The Play view; returns its size in pixels.
    fn play(&mut self, s: &Snapshot) -> (u32, u32) {
        let (w, h) = (self.px(STRIP.0), self.px(STRIP.1));
        self.fill(0, 0, w, h, SHELL);
        self.edge(0, 0, w, h, SHELL_EDGE);
        self.fill(0, 0, self.px(41.0), self.px(2.0).max(1), ORANGE);
        let mut x = self.px(15.0);
        self.mark(x, (h - self.px(19.0)) / 2, 22.0, 19.0);
        x += self.px(22.0 + 13.0);
        let fig_y = (h - self.px(24.0)) / 2 - self.px(2.0);
        let small_y = fig_y + self.px(11.0);
        x += self.text(x, fig_y, FIG, ORANGE, &fps(s.rendered));
        x += self.px(4.0);
        x += self.text(x, small_y, MONO, 0xbecac0, "REND");
        x += self.px(13.0);
        x += self.text(x, fig_y, FIG, INK, &fps(s.displayed));
        x += self.px(4.0);
        x += self.text(x, small_y, MONO, 0xbecac0, "DISP");
        x += self.px(13.0);
        let fg = fg_label(s.framegen);
        let flags_w = self.measure(MONO, &fg).max(self.measure(MONO, "RT OFF")) + self.px(10.0);
        let flags_x = w - self.px(15.0) - flags_w;
        let spark_w = flags_x - self.px(13.0) - x;
        if spark_w > self.px(20.0) {
            let n = s.last(SPARK, &mut self.plot);
            let (top, height) = ((h - self.px(28.0)) / 2, self.px(28.0));
            let points: Vec<POINT> = (0..n)
                .map(|i| {
                    let sx = i as f32 * 4.0 / 140.0;
                    let sy = (29.0 - self.plot[i] * 0.15).clamp(0.0, 30.0) / 30.0;
                    POINT { x: x + (sx * spark_w as f32).round() as i32, y: top + (sy * height as f32).round() as i32 }
                })
                .collect();
            if points.len() >= 2 {
                self.line(&points, COLD, 1.6);
            }
        }
        self.fill(flags_x, self.px(8.0), self.px(1.0).max(1), h - self.px(16.0), LINE);
        let fx = flags_x + self.px(9.0);
        self.text(fx, h / 2 - self.px(13.0), MONO, COLD, &fg);
        let rt = Machine::new_rt_only();
        self.text(fx, h / 2, MONO, 0xbecac0, rt);
        (w as u32, h as u32)
    }

    /// The Benchmark view; returns its size in pixels.
    fn benchmark(&mut self, s: &Snapshot, m: &Machine) -> (u32, u32) {
        let w = self.px(CARD.0);
        let pad = self.px(23.0);
        // Header.
        let header = self.px(73.0);
        let full = self.px(CARD.1);
        self.fill(0, 0, w, full, SHELL);
        let bands = 24;
        for i in 0..bands {
            let t = (i as f32 / (bands - 1) as f32 / 0.64).min(1.0);
            let mix = |a: u32, b: u32, sh: u32| (((a >> sh) & 0xFF) as f32 * (1.0 - t) + ((b >> sh) & 0xFF) as f32 * t) as u32 & 0xFF;
            let c = (mix(0x202724, 0x151c19, 16) << 16) | (mix(0x202724, 0x151c19, 8) << 8) | mix(0x202724, 0x151c19, 0);
            let x0 = w * i / bands;
            self.fill(x0, 0, w * (i + 1) / bands - x0, header, c);
        }
        self.fill(0, header, w, self.px(1.0).max(1), LINE);
        self.fill(0, 0, self.px(92.0), self.px(3.0).max(1), ORANGE);
        self.mark(pad, self.px(18.0 + 6.5), 33.0, 27.0);
        let bx = pad + self.px(33.0 + 13.0);
        let hit = self.text(bx, self.px(16.0), BRAND, INK, "HITMAN");
        self.text(bx + hit, self.px(16.0), BRAND, ORANGE, "\u{2013}X");
        self.text(bx, self.px(18.0 + 24.0 + 4.0), BUILD, 0xa7b3ab, BUILD_NAME);
        let mut right = w - pad;
        for (label, colour, border) in [
            (m.rt.to_string(), 0xa2aaa5, 0x4a5852),
            (fg_label(s.framegen), COLD, 0x48695e),
            ("D3D12".to_string(), 0xd1dad3, 0x4a5852),
        ] {
            let tw = self.measure(BADGE, &label);
            let (bw, bh) = (tw + self.px(14.0), self.px(11.0 + 12.0));
            let by = (header - bh) / 2;
            self.edge(right - bw, by, bw, bh, border);
            self.text(right - bw + self.px(7.0), by + self.px(5.0), BADGE, colour, &label);
            right -= bw + self.px(6.0);
        }
        // The four readings.
        let stats = header + self.px(1.0).max(1);
        let inner = w - 2 * pad;
        let shares = [1.34f32, 1.05, 1.0, 1.0];
        let total: f32 = shares.iter().sum();
        let mut sorted = [0f32; HISTORY];
        let n = s.last(HISTORY, &mut sorted);
        let found = lows(&mut sorted[..n]);
        let readings: [(&str, String, &str, bool); 4] = [
            ("RENDERED", fps(s.rendered), "FPS", true),
            ("DISPLAYED", fps(s.displayed), "FPS", false),
            ("1% LOW", found.map_or_else(dash, |l| format!("{:.1}", l.0)), "FPS", false),
            ("P99 FRAME", found.map_or_else(dash, |l| format!("{:.0}", l.1)), "ms", false),
        ];
        let mut cx = pad;
        for (i, (label, value, unit, primary)) in readings.iter().enumerate() {
            let cw = (inner as f32 * shares[i] / total).round() as i32;
            let mut tx = cx;
            if i > 0 {
                self.fill(cx, stats + self.px(20.0), self.px(1.0).max(1), self.px(57.0), LINE);
                tx += self.px(21.0);
            }
            self.text(tx, stats + self.px(20.0), EYEBROW, 0xb6c1b9, label);
            let vw = self.text(tx, stats + self.px(36.0), READ, if *primary { ORANGE } else { INK }, value);
            self.text(tx + vw + self.px(5.0), stats + self.px(58.0), UNIT, 0xa9b6ac, unit);
            cx += cw;
        }
        // The frame-time plot.
        let plot_top = stats + self.px(95.0);
        self.text(pad, plot_top, PLOTHEAD, INK, "FRAME TIME");
        self.text_right(w - pad, plot_top + self.px(1.0), MONO, MUTED, "LAST 120 RENDERED FRAMES");
        let (bx0, by0) = (pad, plot_top + self.px(22.0));
        let (bw, bh) = (inner, self.px(126.0));
        self.fill(bx0, by0, bw, bh, PLOT);
        let sx = bw as f32 / 736.0;
        let sy = bh as f32 / 124.0;
        let at_x = |v: f32| bx0 + (v * sx).round() as i32;
        let at_y = |ms: f32| by0 + ((124.0 - ms * 0.66).max(0.0) * sy).round() as i32;
        for (ms, label) in [(33.3f32, "33.3"), (67.0, "67"), (100.0, "100"), (150.0, "150")] {
            let y = at_y(ms);
            if ms == 33.3 {
                let mut x = at_x(39.0);
                while x < at_x(736.0) {
                    self.fill(x, y, self.px(4.0), self.px(1.0).max(1), 0x7e9b8b);
                    x += self.px(8.0);
                }
            } else {
                self.fill(at_x(39.0), y, at_x(736.0) - at_x(39.0), self.px(1.0).max(1), 0x2b3530);
            }
            self.text(at_x(3.0), y - self.px(6.0), MONO, 0x9aa79e, label);
        }
        self.text(at_x(3.0), by0, MONO, 0x9aa79e, "ms");
        let n = s.last(PLOTTED, &mut self.plot);
        let first = PLOTTED - n;
        for i in 0..n {
            let ms = self.plot[i];
            let colour = if ms > 100.0 { HOT } else if ms >= 67.0 { 0xf4a66c } else { 0x90c7b4 };
            let x = at_x(39.0 + (first + i) as f32 * 5.76);
            let top = at_y(ms);
            self.fill(x, top, ((4.25 * sx).round() as i32).max(1), by0 + bh - top, colour);
        }
        let legend = by0 + bh + self.px(6.0);
        self.text(pad, legend, MONO, 0x95a39a, "OLDER");
        let mid = "33.3 ms target";
        let mw = self.measure(MONO, mid) + self.px(22.0) + self.measure(MONO, "over 100 ms");
        let mx = (w - mw) / 2;
        let tw = self.text(mx, legend, MONO, 0x95a39a, mid);
        self.fill(mx + tw + self.px(11.0), legend + self.px(4.0), self.px(6.0), self.px(6.0), HOT);
        self.text(mx + tw + self.px(22.0), legend, MONO, 0x95a39a, "over 100 ms");
        self.text_right(w - pad, legend, MONO, 0xb4c2b7, "NOW \u{25B8}");
        // The card and the processor.
        let hw = plot_top + self.px(178.0);
        let hh = self.px(74.0);
        self.fill(0, hw, w, hh, HARDWARE);
        self.fill(0, hw, w, self.px(1.0).max(1), LINE);
        self.fill(0, hw + hh, w, self.px(1.0).max(1), LINE);
        self.fill(w / 2, hw, self.px(1.0).max(1), hh, LINE);
        let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
        let gpu_util = s.gpu_busy.map_or_else(|| "\u{2014} busy".to_string(), |b| format!("{b:.0}% busy"));
        let vram = m.vram.map(|(u, b)| (format!("{:.1} / {:.1} GiB", gib(u), gib(b)), u as f64 / b.max(1) as f64));
        let cpu_util = m.cpu_load.map_or_else(|| "\u{2014} load".to_string(), |l| format!("{l:.0}% load"));
        let ram = m.ram.map(|(u, t)| (format!("{:.1} / {:.0} GiB", gib(u), gib(t)), u as f64 / t.max(1) as f64));
        let (gpu, cpu) = (m.gpu.clone(), m.cpu.clone());
        for (i, (kind, name, util, label, meter)) in
            [("GPU", gpu, gpu_util, "VRAM / OS budget", vram), ("CPU", cpu, cpu_util, "RAM / installed", ram)].into_iter().enumerate()
        {
            let x0 = if i == 0 { 0 } else { w / 2 };
            let (x, x1) = (x0 + pad, x0 + w / 2 - pad);
            let y = hw + self.px(12.0);
            let kw = self.text(x, y + self.px(4.0), MONO, COLD, kind);
            self.text(x + kw + self.px(7.0), y, DEVICE, INK, &name);
            self.text_right(x1, y + self.px(4.0), MONO, 0xb3bfb7, &util);
            let ty = y + self.px(18.0 + 9.0);
            let track_w = x1 - x;
            self.fill(x, ty, track_w, self.px(4.0), TRACK);
            if let Some((_, share)) = &meter {
                self.fill(x, ty, (track_w as f64 * share.clamp(0.0, 1.0)).round() as i32, self.px(4.0), COLD);
            }
            for t in 1..10 {
                self.fill(x + track_w * t / 10 - self.px(1.0).max(1), ty, self.px(1.0).max(1), self.px(4.0), NOTCH);
            }
            let ly = ty + self.px(4.0 + 6.0);
            self.text(x, ly, MONO, 0xb3bfb7, label);
            self.text_right(x1, ly, MONO, 0xb3bfb7, &meter.map_or_else(dash, |m| m.0));
        }
        // The foot.
        let foot = hw + hh + self.px(1.0).max(1) + self.px(10.0);
        let mode = m.upscale.map_or_else(|| "DLSS \u{2014}".to_string(), |u| format!("DLSS {}", u.0.to_ascii_uppercase()));
        let lw = self.text(pad, foot, MONO, 0xdce4dc, m.console);
        self.text(pad + lw, foot, MONO, 0xaab6ae, &format!(" \u{00B7} {mode}"));
        let scene = m.upscale.map_or_else(dash, |u| format!("{}\u{00D7}{} SCENE \u{2192} ", u.1[0], u.1[1]));
        let out = format!("{}\u{00D7}{} OUT", s.out.0, s.out.1);
        let ow = self.text_right(w - pad, foot, MONO, 0xdce4dc, &out);
        self.text_right(w - pad - ow, foot, MONO, 0xaab6ae, &scene);
        let h = (foot + self.px(12.0 + 10.0)).min(self.height as i32 - 1);
        self.edge(0, 0, w, h, SHELL_EDGE);
        self.fill(0, 0, self.px(92.0), self.px(3.0).max(1), ORANGE);
        (w as u32, h as u32)
    }

    /// One row of the Diagnostics view: `label` with the window or note `tag`
    /// after it at the left, `value` (with its unit) in `colour` at the
    /// right; returns the next row's top.
    fn row(&mut self, y: i32, label: &str, tag: &str, value: &str, colour: u32) -> i32 {
        let (x, right) = (self.px(DIAG_PAD), self.px(DIAG.0 - DIAG_PAD));
        let vw = self.measure(ROW, value);
        let lw = self.text(x, y, ROW, LABEL, label);
        if !tag.is_empty() {
            // (A tag that would run into the value is left out and counted: the tests keep that at none.)
            if x + lw + self.px(5.0) + self.measure(TAG, tag) + self.px(6.0) <= right - vw {
                self.text(x + lw + self.px(5.0), y + self.px(3.0), TAG, DIM, tag);
            } else {
                self.crowded.push(format!("{label} [{tag}] {value}"));
            }
        }
        self.text_right(right, y, ROW, colour, value);
        y + self.px(DIAG_ROW)
    }

    /// A part of the machine: `kind` in the left column, `text` after it,
    /// `tag` after that; returns the next row's top.
    fn part(&mut self, y: i32, kind: &str, text: &str, tag: &str) -> i32 {
        let x = self.px(DIAG_PAD);
        self.text(x, y, ROW_BOLD, COLD, kind);
        let tw = self.text(x + self.px(36.0), y, ROW, INK, text);
        if !tag.is_empty() {
            self.text(x + self.px(36.0) + tw + self.px(5.0), y + self.px(3.0), TAG, DIM, tag);
        }
        y + self.px(DIAG_ROW)
    }

    /// A rule between sections; returns the next row's top.
    fn rule(&self, y: i32) -> i32 {
        self.fill(self.px(DIAG_PAD), y + self.px(2.0), self.px(DIAG.0 - 2.0 * DIAG_PAD), self.px(1.0).max(1), LINE);
        y + self.px(7.0)
    }

    /// A graph of the last [`WINDOW`] before `now` (at the right edge):
    /// `title` and `note` above it, then for each sample and layer a bar of
    /// the layer's share (0 to 1) over the columns the sample's window
    /// covers, by elapsed time; `ticks` marks windows with a frame over
    /// 100 ms at the top. Returns the next row's top.
    #[allow(clippy::too_many_arguments)]
    fn graph(&mut self, y: i32, title: &str, note: &str, colour: u32, h: &History, now: Instant, layers: &[(&dyn Fn(&Sample) -> Option<f64>, u32)], ticks: bool) -> i32 {
        let (x, right) = (self.px(DIAG_PAD), self.px(DIAG.0 - DIAG_PAD));
        self.text(x, y, TAG, colour, title);
        self.text_right(right, y, TAG, DIM, note);
        let top = y + self.px(12.0);
        let (width, height) = (right - x, self.px(DIAG_GRAPH));
        self.fill(x, top, width, height, PLOT);
        for q in 1..4 {
            self.fill(x, top + height * q / 4, width, 1, 0x1b2421);
        }
        for s in &h.samples {
            let age = now.saturating_duration_since(s.at).as_secs_f64();
            let Some((x0, x1)) = span_x(age, s.seconds, x, width) else { continue };
            for (value, colour) in layers {
                if let Some(v) = value(s) {
                    let bar = (f64::from(height) * v.clamp(0.0, 1.0)).round() as i32;
                    self.fill(x0, top + height - bar, x1 - x0, bar, *colour);
                }
            }
            if ticks && s.hitches[0] > 0 {
                self.fill(x0, top, (x1 - x0).max(self.px(2.0).max(1)), self.px(3.0).max(2), HOT);
            }
        }
        top + height + self.px(6.0)
    }

    /// The Diagnostics view; returns its size in pixels.
    fn diagnostics(&mut self, s: &Snapshot, m: &Machine, h: &History, costs: PictureCosts) -> (u32, u32) {
        let w = self.px(DIAG.0);
        self.fill(0, 0, w, self.px(DIAG.1).min(self.height as i32), SHELL);
        let pad = self.px(DIAG_PAD);
        let right = w - pad;
        self.mark(pad, self.px(8.0), 17.0, 14.0);
        self.text(pad + self.px(25.0), self.px(8.0), PLOTHEAD, INK, "DIAGNOSTICS");
        self.text_right(right, self.px(11.0), TAG, DIM, "F3 \u{25B8} OFF");
        self.fill(0, self.px(30.0), w, self.px(1.0).max(1), LINE);
        let mut y = self.px(36.0);
        let win = format!("{:.1} s", s.seconds);
        let per = format!("per frame, {win}");
        let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
        let ms1 = |v: Option<f64>| v.map_or_else(dash, |v| format!("{v:.1} ms"));
        // The frame rate (measured at the presents over the window).
        y = self.row(y, "FPS RENDERED", &win, &s.rendered.map_or_else(dash, |v| format!("{v:.1} fps")), COLD);
        let (output, colour) = match (s.displayed, s.output_estimate) {
            (Some(v), _) => (format!("{v:.1} fps measured"), INK),
            (None, Some(v)) => (format!("{v:.1} fps estimate"), WARM),
            _ => (dash(), INK),
        };
        y = self.row(y, "FPS OUTPUT", &win, &output, colour);
        y = self.row(y, "FRAME", &format!("mean, {win}"), &ms1(s.frame_ms), INK);
        let long = s.longest_ms.is_some_and(|v| v > f64::from(HITCH_MS[0]));
        y = self.row(y, "LONGEST", &win, &s.longest_ms.map_or_else(dash, |v| format!("{v:.0} ms")), if long { HOT } else { INK });
        let mut sorted = [0f32; HISTORY];
        let n = s.last(HISTORY, &mut sorted);
        let found = lows(&mut sorted[..n]);
        y = self.row(y, "1% LOW / P99", &format!("{n} frames"), &found.map_or_else(dash, |l| format!("{:.1} fps / {:.0} ms", l.0, l.1)), INK);
        let (hitches, covered) = h.hitches(s.at);
        y = self.row(y, "HITCHES >100/>250 ms", &format!("last {covered:.0} s"), &format!("{} / {}", hitches[0], hitches[1]), if hitches[0] > 0 { HOT } else { INK });
        y = self.rule(y);
        // The scene.
        y = self.row(y, "CONSOLE", "", m.console, INK);
        y = self.row(y, "BUILD", "", BUILD_NAME, INK);
        y = self.row(y, "SCENE", "rendered", &m.upscale.map_or_else(dash, |u| format!("{}\u{00D7}{}", u.1[0], u.1[1])), INK);
        y = self.row(y, "OUTPUT", "swap chain", &format!("{}\u{00D7}{}", s.out.0, s.out.1), INK);
        y = self.row(y, "DLSS", "", &m.upscale.map_or_else(dash, |u| u.0.to_ascii_uppercase()), COLD);
        let fg = match s.framegen {
            FrameGen::Off => "OFF".to_string(),
            FrameGen::On(t) => format!("ON {t}\u{00D7}"),
            FrameGen::Unknown => dash(),
        };
        y = self.row(y, "FRAME GEN", "", &fg, if matches!(s.framegen, FrameGen::On(_)) { COLD } else { INK });
        y = self.row(y, "RAY TRACING", "", m.rt.trim_start_matches("RT "), INK);
        y = self.rule(y);
        // The card, by the layer's clock (no read back).
        let busy = match (s.gpu_ms, s.gpu_busy) {
            (Some(ms), Some(p)) => format!("{ms:.1} ms \u{00B7} {p:.0} %"),
            _ => dash(),
        };
        y = self.row(y, "GPU BUSY", &per, &busy, INK);
        y = self.row(y, "WAITS FOR GPU", &per, &ms1(s.wait_ms), INK);
        y = self.row(y, "DRAWS", &per, &s.draws.map_or_else(dash, |v| format!("{v:.0}")), INK);
        let dropped = s.dropped.is_some_and(|v| v >= 0.5);
        y = self.row(y, "DROPPED", &per, &s.dropped.map_or_else(dash, |v| format!("{v:.0}")), if dropped { HOT } else { INK });
        y = self.rule(y);
        // The layer: the panel's counters.
        y = self.row(y, "SUBMIT THREAD BUSY", &per, &ms1(s.submit_ms), INK);
        y = self.row(y, "GPU IDLE BEHIND US", &per, &ms1(s.behind_ms), INK);
        // (The title's list calls on every thread, summed: more than a frame when they record side by side.)
        y = self.row(y, "RECORDING", "all threads, per frame", &ms1(s.record_ms), INK);
        let back = match (s.copy_back_ms, s.back_mb) {
            (Some(t), Some(b)) => format!("{t:.1} ms \u{00B7} {} MB", megabytes(b)),
            _ => dash(),
        };
        y = self.row(y, "COPY BACK", &per, &back, INK);
        let up = match (s.up_mb, s.textures_mb) {
            (Some(u), Some(t)) => format!("{} / {} MB", megabytes(u), megabytes(t)),
            _ => dash(),
        };
        y = self.row(y, "UP / TEXTURES", &per, &up, INK);
        y = self.rule(y);
        // Memory and the processors.
        y = self.row(y, "GAME RAM", "committed, now", &m.game_ram.map_or_else(dash, |b| format!("{:.1} GiB", gib(b))), INK);
        let full = m.vram.is_some_and(|(u, b)| u as f64 > 0.95 * b as f64);
        y = self.row(y, "VRAM / BUDGET", "now", &m.vram.map_or_else(dash, |(u, b)| format!("{:.1} / {:.1} GiB", gib(u), gib(b))), if full { HOT } else { INK });
        y = self.row(y, "SHARED GPU MEMORY", "now", &m.shared.map_or_else(dash, |b| format!("{:.1} GiB", gib(b))), INK);
        y = self.row(y, "CPU GAME", &format!("all threads, {win}"), &m.cpu_game.map_or_else(dash, |v| format!("{v:.0} %")), INK);
        y = self.row(y, "CPU PC", &win, &m.cpu_load.map_or_else(dash, |v| format!("{v:.0} %")), INK);
        let free = match (m.free, m.ram) {
            (Some(f), Some((_, t))) => format!("{:.1} / {:.0} GiB", gib(f), gib(t)),
            _ => dash(),
        };
        let scarce = m.free.is_some_and(|f| f < 1 << 30);
        y = self.row(y, "FREE RAM / TOTAL", "now", &free, if scarce { HOT } else { INK });
        let low = m.commit_left.is_some_and(|b| b < 2 << 30);
        y = self.row(y, "RAM + PAGE FILE LEFT", "now", &m.commit_left.map_or_else(dash, |b| format!("{:.1} GiB", gib(b))), if low { HOT } else { INK });
        let (pipelines, colour) = if m.pipelines == 0 { ("READY".to_string(), COLD) } else { (format!("{} queued", m.pipelines), WARM) };
        y = self.row(y, "SHADERS", "pipelines, now", &pipelines, colour);
        y = self.rule(y);
        // The machine, by name.
        let p = &m.parts;
        y = self.part(y, "CPU", &p.cpu_name.as_deref().map_or_else(dash, str::to_uppercase), "");
        let clock = m.clock_mhz.map_or_else(dash, |mhz| format!("{:.2} GHz", mhz / 1000.0));
        let cores = p.cores.map_or_else(dash, |c| c.to_string());
        let threads = p.threads.map_or_else(dash, |t| t.to_string());
        y = self.part(y, "CPU", &format!("{clock} \u{00B7} {cores} cores \u{00B7} {threads} threads"), &win);
        let installed = p.dimms.map(|d| d.bytes).or(p.installed);
        let ram = format!(
            "{} \u{00B7} {} \u{00B7} {}",
            installed.map_or_else(dash, |b| format!("{:.0} GiB", gib(b))),
            p.dimms.and_then(|d| d.mts).map_or_else(dash, |s| format!("{s} MT/s")),
            p.dimms.map_or_else(dash, |d| format!("{} sticks", d.sticks)),
        );
        y = self.part(y, "RAM", &ram, "");
        let gpu = format!("{} \u{00B7} {}", m.gpu.to_uppercase(), p.gpu_memory.map_or_else(dash, |b| format!("{:.0} GiB", gib(b))));
        y = self.part(y, "GPU", &gpu, "");
        y = self.rule(y);
        // The graphs, by elapsed time (the newest window at the right).
        let now = s.at;
        y = self.graph(y, "FPS RENDERED 0-60 \u{00B7} HITCHES >100 ms", "60 s", COLD, h, now, &[(&|x: &Sample| x.fps.map(|f| f / 60.0), COLD)], true);
        y = self.graph(
            y,
            "CPU GAME / PC 0-100 %",
            "60 s",
            CPU_INK,
            h,
            now,
            &[(&|x: &Sample| x.cpu_pc.map(|v| v / 100.0), CPU_PC_INK), (&|x: &Sample| x.cpu_game.map(|v| v / 100.0), CPU_INK)],
            false,
        );
        y = self.graph(y, "RAM IN USE / TOTAL", "60 s", RAM_INK, h, now, &[(&|x: &Sample| x.ram, RAM_INK)], false);
        y = self.graph(y, "VRAM / BUDGET", "60 s", VRAM_INK, h, now, &[(&|x: &Sample| x.vram, VRAM_INK)], false);
        y = self.rule(y);
        // What the HUD costs.
        y = self.row(y, "HUD PRESENTING", &per, &format!("{:.1} \u{00B5}s", s.cost_us), INK);
        let draw = costs.mean_ms.map_or_else(dash, |mean| format!("{mean:.1} ms, max {:.0}", costs.longest_ms));
        y = self.row(y, "HUD DRAWING", "per picture, 60 s", &draw, INK);
        let height = (y + self.px(6.0)).min(self.height as i32 - 1);
        self.edge(0, 0, w, height, SHELL_EDGE);
        self.fill(0, 0, self.px(41.0), self.px(2.0).max(1), ORANGE);
        (w as u32, height as u32)
    }

    /// Writes the picture's first `size` pixels in `format` into `out`, rows
    /// `pitch` bytes apart.
    ///
    /// # Safety
    /// `out` holds `pitch * size.1` bytes.
    unsafe fn convert(&self, format: DXGI_FORMAT, size: (u32, u32), out: *mut u8, pitch: usize) {
        // SAFETY: GDI is done drawing into the bitmap before we read it.
        unsafe { gdi::GdiFlush() };
        let stride = self.width as usize * 4;
        for y in 0..size.1 as usize {
            // SAFETY: rows within the bitmap and the caller's buffer.
            let (src, dst) = unsafe {
                (std::slice::from_raw_parts(self.bits.add(y * stride), size.0 as usize * 4), out.add(y * pitch))
            };
            for x in 0..size.0 as usize {
                let (b, g, r) = (src[4 * x], src[4 * x + 1], src[4 * x + 2]);
                // SAFETY: within the caller's row.
                unsafe { write_pixel(format, [r, g, b], dst, x) };
            }
        }
    }
}

impl Machine {
    /// Ray tracing's state for the Play view, asked where it is drawn.
    fn new_rt_only() -> &'static str {
        if crate::pipeline::builder_runs() { "RT SW" } else { "RT OFF" }
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        // SAFETY: our own GDI objects.
        unsafe {
            for f in self.fonts {
                gdi::DeleteObject(f);
            }
            gdi::DeleteObject(self.bitmap);
            gdi::DeleteDC(self.dc);
        }
    }
}

/// One pixel of sRGB `rgb` at column `x` of a row of `format`.
///
/// # Safety
/// `row` holds column `x` of that format.
unsafe fn write_pixel(format: DXGI_FORMAT, [r, g, b]: [u8; 3], row: *mut u8, x: usize) {
    // SAFETY: the caller's.
    unsafe {
        match format {
            DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => row.add(4 * x).cast::<[u8; 4]>().write_unaligned([b, g, r, 0xFF]),
            DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => row.add(4 * x).cast::<[u8; 4]>().write_unaligned([r, g, b, 0xFF]),
            DXGI_FORMAT_R10G10B10A2_UNORM => row.add(4 * x).cast::<u32>().write_unaligned(pack_10(r, g, b)),
            DXGI_FORMAT_R16G16B16A16_FLOAT => {
                let lut = linear_halves();
                row.add(8 * x).cast::<[u16; 4]>().write_unaligned([lut[usize::from(r)], lut[usize::from(g)], lut[usize::from(b)], 0x3C00]);
            }
            _ => {}
        }
    }
}

fn pack_10(r: u8, g: u8, b: u8) -> u32 {
    let ten = |c: u8| (u32::from(c) * 1023 + 127) / 255;
    ten(r) | (ten(g) << 10) | (ten(b) << 20) | (3 << 30)
}

/// sRGB bytes to linear light as halves (a picture in scRGB, white 1.0).
fn linear_halves() -> &'static [u16; 256] {
    static LUT: OnceLock<[u16; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            let l = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            half(l)
        })
    })
}

/// A non-negative float of at most 1 as a half.
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    let mant = bits & 0x7F_FFFF;
    if exp <= 0 {
        // Subnormal halves.
        let m = (mant | 0x80_0000) >> (1 - exp + 13);
        return m as u16;
    }
    let rounded = (mant + 0x1000) >> 13;
    if rounded == 0x400 { ((exp as u32 + 1) << 10) as u16 } else { ((exp as u32) << 10 | rounded) as u16 }
}

/// Megabytes with a tenth under 100, whole above (the row stays narrow).
fn megabytes(v: f64) -> String {
    if v >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") }
}

fn dash() -> String {
    "\u{2014}".to_string()
}

fn fps(v: Option<f64>) -> String {
    v.map_or_else(dash, |v| format!("{v:.1}"))
}

fn fg_label(fg: FrameGen) -> String {
    match fg {
        FrameGen::Off => "FG OFF".to_string(),
        FrameGen::On(times) => format!("FG {times}\u{00D7}"),
        FrameGen::Unknown => "FG \u{2014}".to_string(),
    }
}

/// The build's name in the header (`VICTORY_BUILD_NAME` when built).
const BUILD_NAME: &str = match option_env!("VICTORY_BUILD_NAME") {
    Some(name) => name,
    None => "ENHANCED / V7",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lows_of_a_run() {
        let mut times: Vec<f32> = (0..100).map(|i| if i == 57 { 150.0 } else { 50.0 }).collect();
        let (low, p99) = lows(&mut times).unwrap();
        assert!((low - 1000.0 / 150.0).abs() < 1e-6, "{low}");
        assert_eq!(p99, 50.0);
        assert!(lows(&mut [40.0; 20]).is_none());
    }

    #[test]
    fn the_last_frames_come_oldest_first() {
        let mut s = Snapshot::empty();
        for i in 0..(HISTORY + 5) {
            s.times[s.head] = i as f32;
            s.head = (s.head + 1) % HISTORY;
            s.count = (s.count + 1).min(HISTORY);
        }
        let mut out = [0f32; 3];
        assert_eq!(s.last(3, &mut out), 3);
        assert_eq!(out, [(HISTORY + 2) as f32, (HISTORY + 3) as f32, (HISTORY + 4) as f32]);
    }

    #[test]
    fn pixels_in_each_format() {
        assert_eq!(pack_10(255, 0, 0), 1023 | (3 << 30));
        assert_eq!(pack_10(0, 255, 255), (1023 << 10) | (1023 << 20) | (3 << 30));
        assert_eq!(half(1.0), 0x3C00);
        assert_eq!(half(0.5), 0x3800);
        assert_eq!(linear_halves()[255], 0x3C00);
        assert_eq!(linear_halves()[0], 0);
        let mut row = [0u8; 8];
        // SAFETY: a row of two pixels.
        unsafe { write_pixel(DXGI_FORMAT_B8G8R8A8_UNORM, [1, 2, 3], row.as_mut_ptr(), 1) };
        assert_eq!(row[4..], [3, 2, 1, 255]);
    }

    #[test]
    fn processor_names_are_shortened() {
        assert_eq!(short_cpu("12th Gen Intel(R) Core(TM) i9-12900K"), "Core i9-12900K");
        assert_eq!(short_cpu("AMD Ryzen 9 5950X 16-Core Processor"), "Ryzen 9 5950X");
    }

    #[test]
    fn the_largest_picture_fits_every_scale() {
        for height in [720u32, 1080, 1440, 2160, 2880] {
            let q = scale_quarters(height);
            let k = q as f32 / 4.0;
            let (w, h) = ((CARD.0.max(DIAG.0) * k).ceil() as u32 + 2, (CARD.1.max(DIAG.1) * k).ceil() as u32 + 2);
            for size in [CARD, STRIP, DIAG] {
                assert!(w >= (size.0 * k).ceil() as u32 && h >= (size.1 * k).ceil() as u32);
            }
            // The Diagnostics column stays on the screen with its margin.
            if height >= 1080 {
                assert!((DIAG.1 * k) as u32 + 20 * q / 4 < height, "{height}");
            }
        }
        assert_eq!(scale_quarters(2160), 6);
        assert_eq!(scale_quarters(1440), 4);
        assert_eq!(scale_quarters(1080), 3);
    }

    #[test]
    fn f3_steps_through_every_view_and_back() {
        let mut view = View::Off;
        let mut seen = Vec::new();
        for _ in 0..4 {
            view = view.next();
            seen.push(view);
        }
        assert_eq!(seen, [View::Play, View::Benchmark, View::Diagnostics, View::Off]);
        for v in [View::Off, View::Play, View::Benchmark, View::Diagnostics] {
            assert_eq!(View::of(v.code()), v);
            assert_eq!(View::parse(v.name()), v);
        }
        assert_eq!(View::parse(" Diagnostics "), View::Diagnostics);
        assert_eq!(View::parse("diag"), View::Diagnostics);
        assert_eq!(View::parse("3"), View::Diagnostics);
        assert_eq!(View::parse("2"), View::Benchmark);
        assert_eq!(View::parse("1"), View::Play);
        assert_eq!(View::parse("off"), View::Off);
        assert_eq!(View::parse("nonsense"), View::Off);
    }

    #[test]
    fn the_output_rate_says_whether_it_was_measured() {
        assert_eq!(output_fps(FrameGen::Off, Some(16.0), 0, 0.5), (Some(16.0), true));
        assert_eq!(output_fps(FrameGen::On(2), Some(16.0), 17, 0.5), (Some(34.0), true));
        assert_eq!(output_fps(FrameGen::On(2), Some(16.0), 0, 0.5), (Some(32.0), false));
        assert_eq!(output_fps(FrameGen::On(3), None, 0, 0.5), (None, false));
        assert_eq!(output_fps(FrameGen::Unknown, Some(16.0), 0, 0.5), (None, false));
    }

    #[test]
    fn graphs_and_hitches_go_by_elapsed_time() {
        // A window that ended now and lasted a second, on 600 columns for 60 s.
        assert_eq!(span_x(0.0, 1.0, 0, 600), Some((590, 600)));
        // Thirty seconds ago: the middle.
        assert_eq!(span_x(30.0, 1.0, 0, 600), Some((290, 300)));
        // One three-second frame is three seconds wide, not one sample.
        assert_eq!(span_x(10.0, 3.0, 0, 600), Some((470, 500)));
        // Partly before the left edge: cut there; wholly before: not shown.
        assert_eq!(span_x(59.0, 3.0, 100, 600), Some((100, 110)));
        assert_eq!(span_x(61.0, 0.5, 0, 600), None);
        // A very short window still gets a column.
        assert_eq!(span_x(0.0, 0.0001, 0, 600), Some((599, 600)));
        let now = Instant::now();
        let sample = |ago: u64, seconds: f64, hitches: [u32; 2]| Sample {
            at: now - Duration::from_secs(ago),
            seconds,
            fps: Some(10.0),
            hitches,
            cpu_game: None,
            cpu_pc: None,
            ram: None,
            vram: None,
        };
        let mut h = History::default();
        h.push(sample(130, 2.0, [5, 1]));
        h.push(sample(70, 2.0, [4, 0]));
        h.push(sample(30, 4.0, [2, 1]));
        h.push(sample(0, 1.0, [1, 0]));
        // The two older than a minute are let go when the newest comes.
        assert_eq!(h.samples.len(), 2);
        assert_eq!(h.hitches(now), ([3, 1], 5.0));
        // Ninety seconds on, nothing is within the window.
        assert_eq!(h.hitches(now + Duration::from_secs(90)), ([0, 0], 0.0));
    }

    #[test]
    fn the_drawing_threads_cost_covers_the_last_minute() {
        let now = Instant::now();
        let mut p = Pictures::default();
        p.push(now - Duration::from_secs(70), Duration::from_millis(9));
        p.push(now - Duration::from_secs(1), Duration::from_millis(2));
        p.push(now, Duration::from_millis(4));
        let c = p.costs(now);
        assert_eq!(c.count, 2);
        assert!((c.mean_ms.unwrap() - 3.0).abs() < 1e-9);
        assert!((c.longest_ms - 4.0).abs() < 1e-9);
        assert!(Pictures::default().costs(now).mean_ms.is_none());
    }

    /// An `RSMB` table: the header, then `records` and the end record.
    fn rsmb(records: &[Vec<u8>]) -> Vec<u8> {
        let mut table = Vec::new();
        for r in records {
            table.extend_from_slice(r);
        }
        table.extend_from_slice(&[127, 4, 0, 0, 0, 0]);
        let mut raw = vec![0, 3, 4, 0];
        raw.extend_from_slice(&(table.len() as u32).to_le_bytes());
        raw.extend_from_slice(&table);
        raw
    }

    /// A memory device record (type 17, 0x5C bytes) with a string after it.
    fn stick(size: u16, extended_mib: u32, speed: u16, configured: u16) -> Vec<u8> {
        let mut r = vec![0u8; 0x5C];
        (r[0], r[1]) = (17, 0x5C);
        r[0x0C..0x0E].copy_from_slice(&size.to_le_bytes());
        r[0x15..0x17].copy_from_slice(&speed.to_le_bytes());
        r[0x1C..0x20].copy_from_slice(&extended_mib.to_le_bytes());
        r[0x20..0x22].copy_from_slice(&configured.to_le_bytes());
        r.extend_from_slice(b"DIMM_A1\0\0");
        r
    }

    #[test]
    fn memory_sticks_from_the_firmware_table() {
        // Two 16 GiB sticks rated 6400, running at 6000; an empty slot; a BIOS record between.
        let bios = {
            let mut r = vec![0u8; 0x18];
            (r[0], r[1]) = (0, 0x18);
            r.extend_from_slice(b"Vendor\0Version\0\0");
            r
        };
        let raw = rsmb(&[stick(16384, 0, 6400, 6000), bios, stick(0, 0, 0, 0), stick(16384, 0, 6400, 6000)]);
        assert_eq!(dimms(&raw), Some(Dimms { sticks: 2, bytes: 32 << 30, mts: Some(6000) }));
        // A 48 GiB stick by the extended size, no configured speed: the rated one.
        let raw = rsmb(&[stick(0x7FFF, 48 * 1024, 5600, 0)]);
        assert_eq!(dimms(&raw), Some(Dimms { sticks: 1, bytes: 48 << 30, mts: Some(5600) }));
        // None at all, and a cut table.
        assert_eq!(dimms(&rsmb(&[stick(0, 0, 0, 0)])), None);
        assert_eq!(dimms(&raw[..12]), None);
    }

    #[test]
    fn processor_names_in_full() {
        assert_eq!(long_cpu("AMD Ryzen 7 7800X3D 8-Core Processor           "), "AMD Ryzen 7 7800X3D 8-Core");
        assert_eq!(long_cpu("Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz"), "Intel Core i7-9700K");
        assert_eq!(long_cpu("12th Gen Intel(R) Core(TM) i9-12900K"), "12th Gen Intel Core i9-12900K");
    }

    /// A snapshot with sample numbers and a full minute of history.
    fn sample_data(framegen: FrameGen) -> (Snapshot, History) {
        let mut s = Snapshot::empty();
        for i in 0..400 {
            let t = (54.0 + 9.0 * (i as f32 * 0.29).sin() + 8.0 * (i as f32 * 1.47).sin()) as f32;
            s.times[s.head] = if i % 37 == 0 { 146.0 } else { t };
            s.head = (s.head + 1) % HISTORY;
            s.count += 1;
        }
        s.rendered = Some(16.9);
        (s.displayed, s.output_estimate) = match framegen {
            FrameGen::On(_) => (Some(33.8), None),
            _ => (Some(16.9), None),
        };
        s.gpu_busy = Some(94.0);
        s.framegen = framegen;
        s.out = (3840, 2160);
        s.seconds = 0.5;
        s.frames = 8.0;
        s.longest_ms = Some(146.0);
        s.hitches = [1, 0];
        s.frame_ms = Some(59.2);
        s.gpu_ms = Some(55.6);
        s.wait_ms = Some(1.6);
        s.draws = Some(7_564.0);
        s.dropped = Some(294.0);
        s.submit_ms = Some(24.0);
        s.behind_ms = Some(2.1);
        s.record_ms = Some(9.8);
        s.copy_back_ms = Some(0.6);
        s.back_mb = Some(0.4);
        s.up_mb = Some(0.8);
        s.textures_mb = Some(41.0);
        s.cost_us = 13.9;
        let mut h = History::default();
        for i in (0..120).rev() {
            let wave = (i as f64 * 0.21).sin();
            h.push(Sample {
                at: s.at - Duration::from_millis(500 * i),
                seconds: 0.5,
                fps: Some(17.0 + 4.0 * wave),
                hitches: [u32::from(i % 23 == 0), 0],
                cpu_game: Some(48.0 + 8.0 * wave),
                cpu_pc: Some(58.0 + 8.0 * wave),
                ram: Some(0.62 + 0.03 * wave),
                vram: Some(0.93 + 0.02 * wave),
            });
        }
        (s, h)
    }

    #[test]
    fn the_diagnostics_column_fits_its_picture() {
        let (s, h) = sample_data(FrameGen::Off);
        let mut m = Machine::blank();
        m.upscale = Some(("quality", [2560, 1440], [3840, 2160]));
        for scale in [3u32, 4, 6] {
            let mut p = Painter::new(scale).unwrap();
            let (w, height) = p.diagnostics(&s, &m, &h, PictureCosts::default());
            assert_eq!(w as i32, p.px(DIAG.0));
            // Not cut at the bitmap's foot: the column ends inside it.
            assert!(height < p.height - 1, "scale {scale}: {height} of {}", p.height);
            assert!(height as i32 <= p.px(DIAG.1));
        }
    }

    #[test]
    fn no_window_tag_is_crowded_out_at_wide_values() {
        // The widest each reading gets in a run: long frames, many draws, full memory, frame generation estimated.
        let (mut s, h) = sample_data(FrameGen::On(4));
        (s.displayed, s.output_estimate) = (None, Some(133.3));
        s.seconds = 10.5;
        s.frame_ms = Some(1_234.5);
        s.longest_ms = Some(9_999.0);
        for i in 0..HISTORY {
            s.times[i] = if i % 50 == 0 { 2_500.0 } else { 15.0 };
        }
        (s.count, s.head) = (HISTORY, 0);
        (s.gpu_ms, s.gpu_busy) = (Some(1_234.5), Some(100.0));
        (s.wait_ms, s.draws, s.dropped) = (Some(1_234.5), Some(123_456.0), Some(12_345.0));
        (s.submit_ms, s.behind_ms, s.record_ms) = (Some(1_234.5), Some(1_234.5), Some(12_345.6));
        (s.copy_back_ms, s.back_mb, s.up_mb, s.textures_mb) = (Some(123.4), Some(1_234.5), Some(1_234.5), Some(1_234.5));
        s.cost_us = 1_234.5;
        let mut history = h;
        for smp in history.samples.iter_mut() {
            // (At most 600 frames over 100 ms fit in a minute, 240 over 250 ms.)
            smp.hitches = [5, 2];
        }
        let mut m = Machine::blank();
        m.upscale = Some(("ultra_performance", [3840, 2160], [7680, 4320]));
        s.out = (7680, 4320);
        m.vram = Some((123 << 30, 124 << 30));
        m.shared = Some(123 << 30);
        m.game_ram = Some(1_234 << 30);
        m.free = Some(1_234 << 30);
        m.ram = Some((1_000 << 30, 1_234 << 30));
        m.commit_left = Some(1_234 << 30);
        m.cpu_game = Some(100.0);
        m.cpu_load = Some(100.0);
        m.pipelines = 12_345;
        let costs = PictureCosts { mean_ms: Some(12.3), longest_ms: 123.0, count: 120 };
        for scale in [3u32, 4, 6] {
            let mut p = Painter::new(scale).unwrap();
            p.diagnostics(&s, &m, &history, costs);
            assert!(p.crowded.is_empty(), "scale {scale}: {:?}", p.crowded);
        }
    }

    /// Draws the views into `%TEMP%\victory-hud-*.bmp` (GDI only, no device):
    /// `cargo test -p victory-gpu --lib --features diagnostics hud -- --ignored`.
    /// The Diagnostics column at the 1080p and 4K scales, with this PC's own
    /// parts and readings (the frame figures are sample numbers: no game).
    #[test]
    #[ignore = "writes picture files to look at"]
    fn sample_pictures() {
        let (s, h) = sample_data(FrameGen::On(2));
        let mut m = Machine::blank();
        m.gpu = "GeForce RTX 5080".into();
        m.cpu = "Core i9-12900K".into();
        m.cpu_load = Some(48.0);
        m.ram = Some((25_600 << 20, 32 << 30));
        m.vram = Some((12_800 << 20, 14_200 << 20));
        m.rt = "RT OFF";
        m.upscale = Some(("quality", [2560, 1440], [3840, 2160]));
        m.console = "SERIES X";
        let mut p = Painter::new(6).unwrap();
        let size = p.benchmark(&s, &m);
        write_bmp(&p, size, &std::env::temp_dir().join("victory-hud-benchmark.bmp"));
        let size = p.play(&s);
        write_bmp(&p, size, &std::env::temp_dir().join("victory-hud-play.bmp"));
        // This PC, read live (twice, for the loads over a half second).
        let mut live = Machine::new();
        live.sample();
        std::thread::sleep(Duration::from_millis(500));
        live.sample();
        live.upscale = Some(("quality", [2560, 1440], [3840, 2160]));
        let (mut s, h_off) = sample_data(FrameGen::Off);
        s.out = (3840, 2160);
        let costs = PictureCosts { mean_ms: Some(0.8), longest_ms: 2.9, count: 120 };
        for (scale, out, name) in [(3u32, (1920u32, 1080u32), "1080p"), (6, (3840, 2160), "4k")] {
            s.out = out;
            live.upscale = Some(("quality", [out.0 * 2 / 3, out.1 * 2 / 3], [out.0, out.1]));
            let mut p = Painter::new(scale).unwrap();
            let began = Instant::now();
            let size = p.diagnostics(&s, &live, &h_off, costs);
            let took = began.elapsed();
            write_bmp(&p, size, &std::env::temp_dir().join(format!("victory-hud-diagnostics-{name}.bmp")));
            eprintln!("diagnostics {name}: {}x{} px, first picture drawn in {:.2} ms (GDI, no conversion)", size.0, size.1, took.as_secs_f64() * 1e3);
            // Warm: what the drawing thread does per picture (sample, draw, convert to the swap chain's format).
            let pitch = (size.0 as usize * 4).next_multiple_of(256);
            let mut upload = vec![0u8; pitch * size.1 as usize];
            let mut times = Vec::new();
            for _ in 0..20 {
                let began = Instant::now();
                live.sample();
                let size = p.diagnostics(&s, &live, &h_off, costs);
                // SAFETY: a buffer of `pitch` bytes for each row.
                unsafe { p.convert(DXGI_FORMAT_B8G8R8A8_UNORM, size, upload.as_mut_ptr(), pitch) };
                times.push(began.elapsed().as_secs_f64() * 1e3);
            }
            let mean = times.iter().sum::<f64>() / times.len() as f64;
            let most = times.iter().copied().fold(0.0, f64::max);
            eprintln!("diagnostics {name}: warm, sample + draw + convert: {mean:.2} ms mean, {most:.2} ms longest over 20 pictures");
        }
        let _ = h;
    }

    fn write_bmp(p: &Painter, (w, h): (u32, u32), path: &std::path::Path) {
        // SAFETY: GDI is done with the bitmap.
        unsafe { gdi::GdiFlush() };
        let mut out = Vec::new();
        let row = w as usize * 4;
        let size = 54 + row * h as usize;
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&(size as u32).to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(w as i32).to_le_bytes());
        out.extend_from_slice(&(-(h as i32)).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&[0; 24]);
        for y in 0..h as usize {
            // SAFETY: rows of the painter's bitmap.
            let src = unsafe { std::slice::from_raw_parts(p.bits.add(y * p.width as usize * 4), row) };
            out.extend_from_slice(src);
        }
        std::fs::write(path, out).unwrap();
    }
}
