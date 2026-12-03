//! LOCAL (2026-12-03): in a frame sampled by `VICTORY_GPU_SAMPLE`, the
//! parts of each main submission are stamped on the card: the send-up list,
//! the title lists with their state preludes, and the compare list after
//! them. The card spans (`VICTORY_CARD_SPANS`) put 53 ms a frame of card work
//! in these submissions, and the sampled lists' commands, list starts, closes
//! and preludes about 42 ms: this says where the rest is, and whether the
//! sampled lists are all of the title lists. Lists made once, each a
//! timestamp and its way into memory the PC reads, go between the parts;
//! the stamps are read when the next frame is sampled (seconds later) and
//! summed with the sampled commands as "submission send-up", "submission
//! title-lists" and "submission compare".

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

use windows::core::Interface;

use super::*;

/// Stamps, enough for the parts of a frame's submissions many times over.
const SLOTS: usize = 2048;

struct Parts {
    lists: Vec<ID3D12CommandList>,
    /// The mapped results, a tick count a slot.
    data: usize,
    ticks_per_ms: f64,
    next: usize,
    /// Intervals stamped and not read yet: first slot, last slot, kind.
    pending: Vec<(usize, usize, &'static str)>,
    /// `SAMPLED_FRAMES` when they were stamped.
    frame: u64,
    _kept: (ID3D12CommandAllocator, ID3D12QueryHeap, ID3D12Resource),
}

// SAFETY: free-threaded objects and a mapping only used behind the lock.
unsafe impl Send for Parts {}

static PARTS: Mutex<Option<Option<Parts>>> = Mutex::new(None);

impl Parts {
    fn read(&self, slot: usize) -> u64 {
        // SAFETY: inside the mapping; written by the card at whole words.
        unsafe { (self.data as *const u64).add(slot).read_volatile() }
    }

    /// The intervals stamped in an earlier sampled frame (long run) go to
    /// the sums, and the slots are used again.
    fn harvest(&mut self) {
        for (from, to, kind) in std::mem::take(&mut self.pending) {
            let (begin, end) = (self.read(from), self.read(to));
            if begin != 0 && end > begin {
                crate::copystat::command_sampled(kind, (end - begin) as f64 / self.ticks_per_ms);
            }
        }
        self.next = 0;
    }
}

impl Host {
    /// For a submission of `sampled` lists, the stamp lists for its parts of
    /// `kinds`: one before the first, one between each two, one after the
    /// last. `None` otherwise.
    pub(super) fn part_stamps(&self, sampled: bool, kinds: &[&'static str]) -> Option<Vec<ID3D12CommandList>> {
        if !sampled || kinds.is_empty() {
            return None;
        }
        let mut made = PARTS.lock().unwrap_or_else(|e| e.into_inner());
        let parts = made
            .get_or_insert_with(|| {
                self.make_parts()
                    .inspect_err(|e| tracing::warn!(error = %e, "no stamps for submission parts"))
                    .ok()
            })
            .as_mut()?;
        let frame = super::SAMPLED_FRAMES.load(Ordering::Relaxed);
        if frame != parts.frame {
            parts.harvest();
            parts.frame = frame;
        }
        let n = kinds.len() + 1;
        if parts.next + n > SLOTS {
            return None;
        }
        let at = parts.next;
        parts.next += n;
        for slot in at..at + n {
            // SAFETY: inside the mapping; the slot's earlier stamp was read.
            unsafe { (parts.data as *mut u64).add(slot).write_volatile(0) };
        }
        for (i, kind) in kinds.iter().enumerate() {
            parts.pending.push((at + i, at + i + 1, kind));
        }
        Some(parts.lists[at..at + n].to_vec())
    }

    fn make_parts(&self) -> windows::core::Result<Parts> {
        let device = &self.device;
        // SAFETY: plain object creation; lists of one allocator recorded one
        // after the other.
        unsafe {
            let mut heap: Option<ID3D12QueryHeap> = None;
            device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: SLOTS as u32, NodeMask: 0 },
                &mut heap,
            )?;
            let heap = heap.ok_or_else(windows::core::Error::empty)?;
            let back = self.read_back_buffer(8 * SLOTS as u64).ok_or_else(windows::core::Error::empty)?;
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data))?;
            std::ptr::write_bytes(data.cast::<u8>(), 0, 8 * SLOTS);
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let mut lists = Vec::with_capacity(SLOTS);
            for i in 0..SLOTS as u32 {
                let list: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i);
                list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i, 1, &back, u64::from(i) * 8);
                list.Close()?;
                lists.push(list.cast()?);
            }
            Ok(Parts {
                lists,
                data: data as usize,
                ticks_per_ms: self.queue.GetTimestampFrequency()? as f64 / 1000.0,
                next: 0,
                pending: Vec::new(),
                frame: u64::MAX,
                _kept: (allocator, heap, back),
            })
        }
    }
}

/// LOCAL (2026-12-03): the gaps between lists. In the 02:53 run the title
/// lists' span in a submission was 47.1 ms a sampled frame and the noted
/// intervals inside the lists 32.9 ms; each list's intervals run from its
/// first stamp (its start) to its last (the end of its close), so the rest is
/// between one list's end and the next one's start. For every two sampled
/// lists that run one after the other, that gap is summed as "gap in one
/// call", "gap across calls" (a new ExecuteCommandLists call between them,
/// the cuts of a late submission) or "gap over a prelude" (a state prelude
/// list between them); "gap overlap" counts a next list that started
/// before the previous one's close ended.
pub(super) struct Ran {
    pub(super) seq: u64,
    pub(super) new_call: bool,
    pub(super) prelude: bool,
}

#[derive(Default)]
struct Gaps {
    /// Sampled submissions not read yet, lists in running order.
    pending: Vec<Vec<Ran>>,
    /// Start and end stamps of sampled lists by their number.
    ran: HashMap<u64, (u64, u64)>,
    frame: u64,
}

static GAPS: Mutex<Option<Gaps>> = Mutex::new(None);
static SEQ: AtomicU64 = AtomicU64::new(0);

/// A number for a list recorded in a sampled frame.
pub(super) fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::Relaxed) + 1
}

/// A sampled list has run: its first and last stamp.
pub(super) fn list_ran(seq: u64, start: u64, end: u64) {
    if seq == 0 {
        return;
    }
    let mut gaps = GAPS.lock().unwrap_or_else(|e| e.into_inner());
    gaps.get_or_insert_with(Gaps::default).ran.insert(seq, (start, end));
}

/// A submission with sampled lists, in running order. The submissions of
/// the earlier sampled frame (seconds ago, their lists reset since) are
/// read first.
pub(super) fn submitted(order: Vec<Ran>) {
    let mut gaps = GAPS.lock().unwrap_or_else(|e| e.into_inner());
    let gaps = gaps.get_or_insert_with(Gaps::default);
    let frame = super::SAMPLED_FRAMES.load(Ordering::Relaxed);
    if frame != gaps.frame {
        gaps.frame = frame;
        if let Some(host) = super::host() {
            // SAFETY: a plain query.
            let per_ms = unsafe { host.queue.GetTimestampFrequency() }.unwrap_or(1).max(1) as f64 / 1000.0;
            for order in std::mem::take(&mut gaps.pending) {
                // Lists of a stamped submission whose commands are in no sum:
                // recorded before the sampled frame began ("uncovered
                // unsampled"), or sampled and not read back ("uncovered
                // unread"). The frame line's count by first word gives them
                // a frame, against the sampled lists' "list start".
                for ran in &order {
                    if ran.seq == 0 {
                        crate::copystat::command_sampled("uncovered unsampled", 0.0);
                    } else if !gaps.ran.contains_key(&ran.seq) {
                        crate::copystat::command_sampled("uncovered unread", 0.0);
                    }
                }
                for pair in order.windows(2) {
                    let (Some(&(_, end)), Some(&(start, _))) = (gaps.ran.get(&pair[0].seq), gaps.ran.get(&pair[1].seq)) else {
                        continue;
                    };
                    let kind = if pair[1].new_call {
                        "gap across calls"
                    } else if pair[1].prelude {
                        "gap over a prelude"
                    } else {
                        "gap in one call"
                    };
                    if start >= end {
                        crate::copystat::command_sampled(kind, (start - end) as f64 / per_ms);
                    } else {
                        crate::copystat::command_sampled("gap overlap", (end - start) as f64 / per_ms);
                    }
                }
            }
        }
        gaps.pending.clear();
        gaps.ran.clear();
    }
    if gaps.pending.len() < 4096 {
        gaps.pending.push(order);
    }
}
