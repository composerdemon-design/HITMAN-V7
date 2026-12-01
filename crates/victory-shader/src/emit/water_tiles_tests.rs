//! `water_shading:CS_TransmissionVolumetrics_GenerateTiles` (1aa247ed3653b616: console wave64,
//! groups of 8 x 8, two tile lists in one buffer) run on the CPU model of the console's waves
//! (`console_model`) and in its translation on a hardware device of 32-lane waves, with the same
//! memory; the lists' counters and entries are compared ([`super::water_tile_slots`]).
//!
//! The container is the title's (not part of the repository): `VICTORY_VOLUMETRICS_DIR` names a
//! folder holding `<hash>.bin` files. Without it, or without a 32-lane hardware device, the test
//! says so on stderr and passes.
//!
//! What the program reads, and what it is given (descriptor tables at heap slots 256, user data 4,
//! and 384, user data 5, as in `volumetrics_tests.rs`): a tile `(x, y)` (a thread) is listed when
//! its bit of the mask texture (t427, a texel a block of 8 x 4 tiles) is set; it walks depth cells
//! `0..=k` of its column, `k` from the depth texture (t428 over t42, through the half at t43[1024]),
//! and goes to the back of the list when a cell's light bitmask (t41[13 cell]) names a light whose
//! word (t41[13 cell + 1 + bit]) is not 0, else to the front. The lists' counters are u60 at bytes
//! 0 and 32; the list is u61, `size` (b5 at 0xbc) entries, the front from 0 up, the back from
//! `size - 1` down; u58 gets the tile's bit. Rows of tiles below 16 are left unlisted, so that
//! every entry (`y << 19 | x << 3`) and every mask is a normal float's bits (the host's views of
//! the typed buffers and textures are float ones). The order within a list is not defined (the
//! console takes a wave's slots at once; the rewrite takes them lane after lane), so per list the
//! sorted entries and the counters are compared.

use super::console_model::{Dim, Env, Image, Model, Res};
use super::host::{Dispatch, Root, Stride, View};
use super::volumetrics_tests::{CONFIRMED, Rng, in_a_process_of_its_own, wave32_hardware};
use super::*;
use crate::native::StageIo;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32A32_FLOAT;

const DIR: &str = "VICTORY_VOLUMETRICS_DIR";
const HASH: &str = "1aa247ed3653b616";
const TABLE0: usize = 256;
const TABLE1: usize = 384;
const HEAP: usize = 448;
/// Groups of 8 x 8 tiles: 32 x 48 tiles, rows 16 to 43 in range (b5's 4 x 11 blocks of 8 x 4).
const GROUPS: [u32; 2] = [4, 6];
/// Depth cells a column (t10 0x514) and the depth texture's steps (t428 = (k + 0.4) / CELLS).
const CELLS: u32 = 4;
/// What an unwritten list slot holds.
const NONE: u32 = 0x7f7f_7f7f;

// table 1 (user data 5)
const T13: usize = TABLE1; // structured, stride 288: 0x34 the half's floor, 0x44 x and y scales
const MASK: usize = TABLE1 + 1; // t427: the tiles to list
const DEPTH: usize = TABLE1 + 2; // t428
const COUNTERS: usize = TABLE1 + 3; // u60, raw
const LIST: usize = TABLE1 + 4; // u61, typed
const DONE: usize = TABLE1 + 5; // u58, the tiles listed
const B5: usize = TABLE1 + 6;
// table 0 (user data 4)
const HALF: usize = TABLE0 + 6; // t43, typed: the half at 1024
const GRID: usize = TABLE0 + 15; // t10, stride 2048: 0x510 rows, cells a column, the divisor
const LIGHTS: usize = TABLE0 + 22; // t41, typed
const T42: usize = TABLE0 + 45; // channel 1: the depth's divisor

fn container() -> Option<Vec<u8>> {
    let dir = std::env::var_os(DIR)?;
    std::fs::read(std::path::Path::new(&dir).join(format!("{HASH}.bin"))).ok()
}

fn native_of(bytes: &[u8]) -> NativeProgram {
    let c = crate::dxbc::Container::parse(bytes).unwrap();
    let part = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)).unwrap();
    crate::native_programs(part.data).unwrap().into_iter().find(|p| p.stage == HwStage::Cs).unwrap()
}

/// The memory of one case.
fn memory(seed: u64) -> Env {
    let mut rng = Rng(seed | 1);
    let [gx, gy] = GROUPS;
    let (tw, th) = (8 * gx, 8 * gy);
    let size = tw * th;
    let mut heap = vec![Res::None; HEAP];
    let mut t13 = vec![0u32; 72];
    t13[13] = 0.25f32.to_bits();
    t13[17] = 1.0f32.to_bits();
    t13[18] = 1.0f32.to_bits();
    heap[T13] = Res::Structured { stride: 288, data: t13 };
    let mut mask = Image::new(Dim::D2, [gx, 2 * gy, 1]);
    for (n, t) in mask.texels.iter_mut().enumerate() {
        if n as u32 / gx < 4 {
            continue;
        }
        // about 3 tiles in 4; bit 23 set and bit 30 clear: a normal float's bits
        let bits = (rng.next() | rng.next()) | 1 << 23;
        t[0] = f32::from_bits(bits & !(1 << 30));
    }
    heap[MASK] = Res::Image(mask);
    let mut depth = Image::new(Dim::D2, [tw, th, 1]);
    for t in &mut depth.texels {
        t[0] = ((rng.next() % CELLS) as f32 + 0.4) / CELLS as f32;
    }
    heap[DEPTH] = Res::Image(depth);
    heap[COUNTERS] = Res::Raw(vec![0; 16]);
    heap[LIST] = Res::Typed(vec![[NONE; 4]; size as usize]);
    heap[DONE] = Res::Image(Image::new(Dim::D2, [gx, 2 * gy, 1]));
    let mut b5 = vec![0u32; 64];
    b5[6] = 1.0f32.to_bits();
    b5[7] = 1.0f32.to_bits();
    b5[36] = gx;
    b5[37] = 2 * gy - 1;
    b5[47] = size;
    heap[B5] = Res::Cbv(b5);
    // the half 1.0 in the low 16 bits of a normal float
    heap[HALF] = Res::Typed(vec![[0x4000_3c00, 0, 0, 0]; 1025]);
    let mut grid = vec![0u32; 512];
    grid[324..327].copy_from_slice(&[th, CELLS, 8]);
    heap[GRID] = Res::Structured { stride: 2048, data: grid };
    let cells = (CELLS * size) as usize;
    let mut lights = vec![[0u32; 4]; 13 * cells];
    for c in 0..cells {
        if rng.next() % 2 == 0 {
            continue;
        }
        lights[13 * c][0] = 0x3f80_0000 | (rng.next() & rng.next() & 0x1fff);
        for k in 1..13 {
            if rng.next() % 3 == 0 {
                lights[13 * c + k][0] = 1.0f32.to_bits();
            }
        }
    }
    heap[LIGHTS] = Res::Typed(lights);
    let mut t42 = Image::new(Dim::D2, [tw, th, 1]);
    for t in &mut t42.texels {
        t[1] = 1.0;
    }
    heap[T42] = Res::Image(t42);
    Env {
        user: vec![0, 0, 0, 0, (TABLE0 * 32) as u32, (TABLE1 * 32) as u32],
        heap,
        groups: [gx, gy, 1],
    }
}

/// A run's lists: the counters (front, back), the entries of each (sorted), every slot.
struct Lists {
    counts: [u32; 2],
    front: Vec<u32>,
    back: Vec<u32>,
    slots: Vec<u32>,
    done: Vec<u32>,
}

fn lists(counters: &[u32], slots: &[[u32; 4]], done: Vec<u32>) -> Lists {
    let n = slots.len();
    let counts = [counters[0], counters[8]];
    for s in slots {
        assert!(s.iter().all(|&c| c == s[0]), "a slot of four different channels: {s:x?}");
    }
    let slots: Vec<u32> = slots.iter().map(|s| s[0]).collect();
    let f = (counts[0] as usize).min(n);
    let b = n.saturating_sub(counts[1] as usize);
    let mut front = slots[..f].to_vec();
    let mut back = slots[b.max(f)..].to_vec();
    front.sort_unstable();
    back.sort_unstable();
    Lists { counts, front, back, slots, done }
}

fn model_lists(native: &NativeProgram, env: &Env) -> Lists {
    let mut model = Model::new(native).unwrap();
    let mut cpu = env.clone();
    if let Err(f) = model.run(&mut cpu) {
        panic!("the model stopped at {:#x}: {}", f.offset, f.what);
    }
    let (ran, all) = model.coverage();
    eprintln!("  the model ran {ran} of {all} instructions");
    let (Res::Raw(c), Res::Typed(s), Res::Image(d)) = (&cpu.heap[COUNTERS], &cpu.heap[LIST], &cpu.heap[DONE]) else {
        unreachable!()
    };
    lists(c, s, d.texels.iter().map(|t| t[0].to_bits()).collect())
}

/// How a list on the GPU differs from the model's: entries lost, entries listed twice or more
/// (the extra ones), slots in range never written.
fn differ(model: &[u32], gpu: &[u32]) -> (usize, usize, usize) {
    let count = |v: &[u32]| {
        let mut m = std::collections::BTreeMap::<u32, usize>::new();
        for &x in v {
            *m.entry(x).or_default() += 1;
        }
        m
    };
    let (want, got) = (count(model), count(gpu));
    let lost = want.iter().map(|(x, &n)| n.saturating_sub(got.get(x).copied().unwrap_or(0))).sum();
    let twice = got.iter().filter(|(x, _)| **x != NONE).map(|(_, &n)| n.saturating_sub(1)).sum();
    (lost, twice, got.get(&NONE).copied().unwrap_or(0))
}

#[test]
#[ignore = "needs the title's containers (VICTORY_VOLUMETRICS_DIR) and a 32-lane GPU"]
fn generate_tiles_lists_what_the_console_model_lists() {
    const TEST: &str = "generate_tiles_lists_what_the_console_model_lists";
    if std::env::var_os(DIR).is_none() {
        eprintln!("{TEST}: {DIR} not set; skipped");
        return;
    }
    if in_a_process_of_its_own(TEST, "WATER_TILES_GPU", &CONFIRMED) {
        return;
    }
    let _one = crate::emit::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(bytes) = container() else {
        eprintln!("{TEST}: {HASH}.bin not in {DIR}; skipped");
        return;
    };
    let Some(host) = wave32_hardware() else {
        eprintln!("{TEST}: no 32-lane hardware device; skipped");
        return;
    };
    let native = native_of(&bytes);
    let StageIo::Cs(cs) = native.io else { unreachable!() };
    assert_eq!(cs.threads, [8, 8, 1]);
    let on = water_tile_slots::on();
    let mut rewritten = native.clone();
    assert!(water_tile_slots::rewrite(&mut rewritten), "not the program the rewrite knows");
    let old = lower::TEST_HOST_WAVE.replace(Some(32));
    let shader = translate(&bytes);
    lower::TEST_HOST_WAVE.set(old);
    let mut shader = shader.unwrap_or_else(|e| panic!("{HASH}: {e}"));
    validator::Validator::load(validator::Validator::default_path().as_deref())
        .expect("dxil.dll required")
        .validate(&mut shader.dxil)
        .expect("DXIL validation");
    let (root, pso) = host.compute_pipeline(&shader).expect("compute pipeline");
    eprintln!("VICTORY_WATER_TILE_SLOTS {}", if on { "on" } else { "off (=0)" });
    let mut totals = [0usize; 8];
    for seed in [0x5eed_0001u64, 0x5eed_0003, 0x5eed_0005, 0x5eed_0007] {
        let env = memory(seed);
        let want = model_lists(&native, &env);
        // the rewritten program on the model: the same lists, slot for slot (its lanes take
        // their slots in the order the console's ranks give them)
        let again = model_lists(&rewritten, &env);
        assert_eq!((again.counts, &again.slots, &again.done), (want.counts, &want.slots, &want.done), "the rewrite on the model");
        let mut ud = vec![0u32; shader.user_data_dwords().max(1) as usize];
        for u in &shader.user_data {
            ud[u.index as usize] = env.user.get(u.index as usize).copied().unwrap_or(0);
        }
        let flats: Vec<Vec<u32>> = env
            .heap
            .iter()
            .map(|r| match r {
                Res::Typed(e) => e.iter().flatten().copied().collect(),
                _ => Vec::new(),
            })
            .collect();
        let views: Vec<View> = env
            .heap
            .iter()
            .enumerate()
            .map(|(slot, r)| match (slot, r) {
                (COUNTERS, Res::Raw(d)) => View::RawUav(d.len() as u32),
                (LIST, Res::Typed(_)) => View::TypedUav { data: &flats[slot], format: DXGI_FORMAT_R32G32B32A32_FLOAT, elem_bytes: 16 },
                (DONE, Res::Image(img)) => View::UintTextureUav(img.size[0], img.size[1]),
                (_, Res::None) => View::Null,
                (_, Res::Raw(d) | Res::Structured { data: d, .. }) => View::Buffer { data: d, stride: Stride::Raw },
                (_, Res::Typed(_)) => View::Buffer { data: &flats[slot], stride: Stride::Typed },
                (_, Res::Cbv(d)) => View::Cbv(d),
                (_, Res::Image(img)) => View::Texture(img.size[0], img.size[1], &img.texels),
            })
            .collect();
        let got = host
            .dispatch(
                &root,
                &pso,
                &Dispatch {
                    roots: vec![(0, Root::Constants(ud))],
                    views: &views,
                    samplers: &[],
                    groups: env.groups,
                },
            )
            .expect("dispatch");
        assert_eq!(got.len(), 3, "the counters, the list, the tiles listed");
        let slots: Vec<[u32; 4]> = got[1].chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
        let gpu = lists(&got[0], &slots, got[2].clone());
        let (fl, ft, fu) = differ(&want.front, &gpu.front);
        let (bl, bt, bu) = differ(&want.back, &gpu.back);
        // slots outside both lists the GPU wrote
        let (f, b) = (gpu.counts[0] as usize, slots.len().saturating_sub(gpu.counts[1] as usize));
        let stray = gpu.slots[f.min(b)..b.max(f)].iter().filter(|&&x| x != NONE).count();
        let done = want.done.iter().zip(&gpu.done).filter(|(a, b)| a != b).count();
        eprintln!(
            "seed {seed:#x}: counters model {:?} GPU {:?}; front {} entries: {fl} lost, {ft} listed again, {fu} slots unwritten; back {} entries: {bl} lost, {bt} listed again, {bu} slots unwritten; {stray} stray slots; {done} texels of u58 differ",
            want.counts,
            gpu.counts,
            want.front.len(),
            want.back.len()
        );
        for (t, x) in totals.iter_mut().zip([want.front.len() + want.back.len(), fl + bl, ft + bt, fu + bu, stray, done, usize::from(want.counts != gpu.counts), 0]) {
            *t += x;
        }
    }
    let [entries, lost, twice, unwritten, stray, done, counters, _] = totals;
    eprintln!(
        "{HASH}: {entries} entries over 4 seeds: {lost} lost, {twice} listed again, {unwritten} slots unwritten, {stray} stray; {counters} seeds with other counters; {done} texels of u58 differ"
    );
    if on {
        assert_eq!((lost, twice, unwritten, stray, done, counters), (0, 0, 0, 0, 0, 0), "{HASH}: the GPU's lists differ from the model's");
    } else {
        eprintln!("(the switch is off: the numbers above are the program as the title has it, translated)");
    }
}
