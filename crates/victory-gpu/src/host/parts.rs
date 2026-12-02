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

use std::sync::Mutex;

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
    /// In a sampled frame, the stamp lists for a submission of parts of
    /// `kinds`: one before the first, one between each two, one after the
    /// last. `None` otherwise.
    pub(super) fn part_stamps(&self, kinds: &[&'static str]) -> Option<Vec<ID3D12CommandList>> {
        if !super::in_sampled_frame() || kinds.is_empty() {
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
