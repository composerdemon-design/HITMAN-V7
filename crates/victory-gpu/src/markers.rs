//! Diagnostics: markers for captures, so that what PIX, Nsight Graphics or a
//! device-removed report shows leads back to the line of ours that recorded
//! it. Off by default; a build without `diagnostics` has none of it, and with
//! it off each place below costs one load of a flag.
//!
//! - `VICTORY_MARKERS=1`: every recording of a host list is a region named by
//!   the list and the frame; every submission is a region on the queue,
//!   named by its number, its lists and the line that sent it; every present
//!   is a marker on the queue. Host objects keep their names, as with
//!   `VICTORY_D3D12_DRED`: pipelines by their title shader hashes, buffers
//!   and textures by what they hold.
//! - `VICTORY_MARKERS=2`: also a marker before every command a list notes
//!   (`HostList::note_op`: draws, dispatches, copies, resolves), with what it
//!   does, its pipeline and the line that recorded it. Making those texts
//!   costs time: for captures of a few frames, not for measuring.
//!
//! A pipeline's name and a draw's marker carry the title shader hashes;
//! `VICTORY_SHADER_SAVE=<folder>` writes each of those shaders as the title
//! gave it and as translated (`<hash>.<stage>.dxil`, for `dxc -dumpbin`).
//!
//! The GPU texts are UTF-16 with metadata 0 (PIX's `WINPIX_EVENT_UNICODE_VERSION`),
//! which PIX, Nsight Graphics and DRED read without a runtime library.
//!
//! CPU: with markers on, every span of ours (`crate::timeline::span`: the
//! title's calls, the submitting thread's stages, page mapping, refreshes) is
//! also a PIX CPU event, `<span> @ <file>:<line>`, for PIX timing captures.
//! They go through Microsoft's `WinPixEventRuntime.dll` (`VICTORY_PIX_EVENTS`
//! names it, else the one beside our program); without it there are none.
//! While no timing capture is attached the runtime gives no buffer and an
//! event costs two calls.

use std::panic::Location;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12GraphicsCommandList};

/// PIX's metadata for a UTF-16 text.
const UNICODE: u32 = 0;

/// 0 (off), 1 (regions, names) or 2 (also every noted command).
pub(crate) fn level() -> u8 {
    static LEVEL: OnceLock<u8> = OnceLock::new();
    *LEVEL.get_or_init(|| {
        if !cfg!(feature = "diagnostics") {
            return 0;
        }
        let level = std::env::var("VICTORY_MARKERS")
            .ok()
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(0)
            .min(2);
        if level > 0 {
            tracing::info!(level, "capture markers on (VICTORY_MARKERS)");
        }
        level
    })
}

/// Regions and names.
#[inline]
pub(crate) fn on() -> bool {
    level() >= 1
}

/// A marker before every noted command too.
#[inline]
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn ops() -> bool {
    level() >= 2
}

/// `host.rs:6438` for a place in our sources.
fn place(at: &Location<'_>) -> String {
    let file = at.file().rsplit(['/', '\\']).next().unwrap_or(at.file());
    format!("{file}:{}", at.line())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A region from here to [`end_list`] on an open list, named `text` and the
/// line that opened it.
#[track_caller]
pub(crate) fn begin_list(list: &ID3D12GraphicsCommandList, text: impl FnOnce() -> String) {
    if !on() {
        return;
    }
    let text = wide(&format!("{} @ {}", text(), place(Location::caller())));
    // SAFETY: an open list; the text is copied when recorded.
    unsafe { list.BeginEvent(UNICODE, Some(text.as_ptr().cast()), 2 * text.len() as u32) };
}

/// The end of the region [`begin_list`] opened on this recording.
pub(crate) fn end_list(list: &ID3D12GraphicsCommandList) {
    if !on() {
        return;
    }
    // SAFETY: an open list with a region open.
    unsafe { list.EndEvent() };
}

/// A marker before a command: `what` it does and the line of ours that
/// recorded it.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn command(list: &ID3D12GraphicsCommandList, what: &str, at: &Location<'_>) {
    let text = wide(&format!("{what} @ {}", place(at)));
    // SAFETY: an open list; the text is copied when recorded.
    unsafe { list.SetMarker(UNICODE, Some(text.as_ptr().cast()), 2 * text.len() as u32) };
}

/// A marker on the queue, between submissions.
#[track_caller]
pub(crate) fn queue_marker(queue: &ID3D12CommandQueue, text: impl FnOnce() -> String) {
    if !on() {
        return;
    }
    let text = wide(&format!("{} @ {}", text(), place(Location::caller())));
    // SAFETY: a live queue; the text is copied.
    unsafe { queue.SetMarker(UNICODE, Some(text.as_ptr().cast()), 2 * text.len() as u32) };
}

/// A region on the queue until it is dropped (the submissions sent in it).
pub(crate) struct QueueRegion<'a>(Option<&'a ID3D12CommandQueue>);

#[track_caller]
pub(crate) fn queue_region<'a>(queue: &'a ID3D12CommandQueue, text: impl FnOnce() -> String) -> QueueRegion<'a> {
    if !on() {
        return QueueRegion(None);
    }
    let text = wide(&format!("{} @ {}", text(), place(Location::caller())));
    // SAFETY: a live queue; the text is copied.
    unsafe { queue.BeginEvent(UNICODE, Some(text.as_ptr().cast()), 2 * text.len() as u32) };
    QueueRegion(Some(queue))
}

impl Drop for QueueRegion<'_> {
    fn drop(&mut self) {
        if let Some(queue) = self.0 {
            // SAFETY: the region this one began.
            unsafe { queue.EndEvent() };
        }
    }
}

// CPU events, encoded as WinPixEventRuntime 1.0.240308001's PIXEvents.h and
// PIXEventsCommon.h do: a qword of event information (timestamp, type, size,
// metadata), for a begin the colour and the text in 8-byte pieces, then the
// block's end marker after the event.

/// `PIXEventsThreadInfo`.
#[repr(C)]
struct ThreadInfo {
    block: *mut std::ffi::c_void,
    biased_limit: *mut u64,
    destination: *mut u64,
}

struct Runtime {
    /// `PIXGetThreadInfo`.
    thread_info: unsafe extern "system" fn() -> *mut ThreadInfo,
    /// `PIXEventsReplaceBlock(threadInfo, getEarliestTime)`.
    replace_block: unsafe extern "system" fn(*mut ThreadInfo, bool) -> u64,
}

const END_EVENT: u64 = 0;
const BEGIN_EVENT: u64 = 1;
/// `PIXEventsBlockEndMarker`.
const BLOCK_END: u64 = 0x000F_FF80;
/// `PIXEventsSafeFastCopySpaceQwords`: the room past the biased limit.
const SAFE_COPY: usize = 62;
/// `PIX_EVENT_METADATA_HAS_COLOR | PIX_EVENT_METADATA_STRING_IS_ANSI`.
const COLOURED_ANSI: u64 = 0xF2;
/// `PIX_COLOR(64, 160, 224)`.
const COLOUR: u64 = 0xFF40_A0E0;

/// `PIXEncodeEventInfo`.
fn event_info(time: u64, kind: u64, size: u64, metadata: u64) -> u64 {
    ((time & 0x0000_0FFF_FFFF_FFFF) << 20) | ((kind & 0x1F) << 7) | ((metadata & 0xFF) << 12) | (size & 0x7F)
}

fn timestamp() -> u64 {
    let mut now = 0i64;
    // SAFETY: a plain out parameter.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut now) };
    now as u64
}

/// The runtime, loaded the first time a CPU event is asked for with markers on.
fn runtime() -> Option<&'static Runtime> {
    static RUNTIME: OnceLock<Option<Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            if !on() {
                return None;
            }
            let path = std::env::var_os("VICTORY_PIX_EVENTS").map(std::path::PathBuf::from).or_else(|| {
                std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("WinPixEventRuntime.dll")))
            })?;
            use std::os::windows::ffi::OsStrExt;
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
            // SAFETY: a null-terminated path; the module stays loaded for the process.
            let module = match unsafe { LoadLibraryW(windows::core::PCWSTR(wide.as_ptr())) } {
                Ok(module) => module,
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "VICTORY_MARKERS: no WinPixEventRuntime.dll, so no CPU markers");
                    return None;
                }
            };
            // SAFETY: the runtime's exports, with pix3_win.h's and PIXEventsCommon.h's signatures.
            let made = unsafe {
                let info = GetProcAddress(module, windows::core::s!("PIXGetThreadInfo"))?;
                let replace = GetProcAddress(module, windows::core::s!("PIXEventsReplaceBlock"))?;
                Runtime {
                    thread_info: std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn() -> *mut ThreadInfo>(info),
                    replace_block: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        unsafe extern "system" fn(*mut ThreadInfo, bool) -> u64,
                    >(replace),
                }
            };
            tracing::info!(path = %path.display(), "VICTORY_MARKERS: CPU markers through WinPixEventRuntime");
            Some(made)
        })
        .as_ref()
}

/// Whether spans are CPU events (markers on and the runtime loaded).
#[inline]
pub(crate) fn cpu_on() -> bool {
    on() && runtime().is_some()
}

/// This thread's buffer and where the next event goes, with the time of the
/// event; `None` when no timing capture takes events now.
///
/// # Safety
/// `info` is this thread's `PIXGetThreadInfo`.
unsafe fn room(runtime: &Runtime, info: *mut ThreadInfo, end: bool) -> Option<(*mut u64, *mut u64, u64)> {
    // SAFETY: the caller's; the runtime owns the fields.
    unsafe {
        if info.is_null() || (*info).biased_limit.is_null() {
            return None;
        }
        if (*info).destination < (*info).biased_limit {
            return Some(((*info).destination, (*info).biased_limit, timestamp()));
        }
        let time = (runtime.replace_block)(info, end);
        if time == 0 || (*info).destination >= (*info).biased_limit {
            return None;
        }
        Some(((*info).destination, (*info).biased_limit, time))
    }
}

/// A CPU event begins: `name @ file:line` (no `%`, which PIX would format).
/// True when [`cpu_end`] must follow, whether or not a capture took it.
pub(crate) fn cpu_begin(name: &str, at: &Location<'_>) -> bool {
    let Some(runtime) = runtime() else {
        return false;
    };
    let file = at.file().rsplit(['/', '\\']).next().unwrap_or(at.file());
    let mut digits = [0u8; 10];
    let mut n = at.line();
    let mut first = digits.len();
    loop {
        first -= 1;
        digits[first] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 || first == 0 {
            break;
        }
    }
    let parts: [&[u8]; 5] = [name.as_bytes(), b" @ ", file.as_bytes(), b":", &digits[first..]];
    // SAFETY: this thread's buffer, written up to its limit plus the room
    // the runtime keeps for one event, as PIXBeginEvent does.
    unsafe {
        let info = (runtime.thread_info)();
        let Some((start, limit, time)) = room(runtime, info, false) else {
            return true;
        };
        let limit = limit.add(SAFE_COPY);
        let mut at = start.add(1);
        *at = COLOUR;
        at = at.add(1);
        // The text, 8 bytes to a qword, zero-padded; the last qword holds
        // the terminating zero (a whole zero qword after a full one).
        let (mut word, mut count) = (0u64, 0u32);
        for &b in parts.iter().flat_map(|p| p.iter()).filter(|&&b| b != 0 && b != b'%') {
            word |= u64::from(b) << (8 * count);
            count += 1;
            if count == 8 {
                if at >= limit {
                    break;
                }
                *at = word;
                at = at.add(1);
                (word, count) = (0, 0);
            }
        }
        if at < limit {
            *at = word;
            at = at.add(1);
        }
        *at = BLOCK_END;
        let size = (at.offset_from(start) as u64).min(0x7F);
        *start = event_info(time, BEGIN_EVENT, size, COLOURED_ANSI);
        (*info).destination = at;
    }
    true
}

/// The CPU event [`cpu_begin`] began on this thread ends.
pub(crate) fn cpu_end() {
    let Some(runtime) = runtime() else {
        return;
    };
    // SAFETY: as in `cpu_begin`; an end takes one qword.
    unsafe {
        let info = (runtime.thread_info)();
        let Some((at, _, time)) = room(runtime, info, true) else {
            return;
        };
        *at = event_info(time, END_EVENT, 1, 0);
        *at.add(1) = BLOCK_END;
        (*info).destination = at.add(1);
    }
}
