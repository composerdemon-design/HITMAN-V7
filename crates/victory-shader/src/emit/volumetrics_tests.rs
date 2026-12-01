//! The title's two tiled transmission volumetrics programs (`CS_TransmissionVolumetrics_Tiled`
//! 5dc3b25986622949 and `_LocalLights` 6f225b641c5b0708: console wave64, groups of 8 x 8, LDS,
//! whole-wave FP32 sums), run on the CPU model of the console's waves (`console_model`) and in
//! their paired translation on a hardware device of 32-lane waves, with the same pseudo-random
//! memory; every texel the programs store is compared.
//!
//! The containers are the title's (not part of the repository): `VICTORY_VOLUMETRICS_DIR` names a
//! folder holding `<hash>.bin` files. Without it, or without a 32-lane hardware device, the test
//! says so on stderr and passes.
//!
//! What the memory is: descriptor tables at heap slots 256 (user data 4) and 384 (user data 5),
//! the root constant (user data 6) 0 or 1, the resource heap's base (user data 7) 0. A slot the
//! program reads is filled the first time a run of the model finds it empty, as what it asked for:
//! textures of random texels in [0, 1) with some 8 x 8 blocks of zeros, buffers and constant
//! buffers of random floats in [0, 1), except the tile list (each group's tile, from row 128 on)
//! and the frame size (64 x 180 pixels, texel steps 1/64 and 1/256 of 64 x 256 textures).

use super::console_model::{Dim, Env, Image, Model, Res, Want};
use super::host::{Dispatch, Host, Root, Stride, View};
use super::*;
use crate::native::{ResourceType, StageIo};

const DIR: &str = "VICTORY_VOLUMETRICS_DIR";
const TABLE0: usize = 256;
const TABLE1: usize = 384;
const HEAP: usize = 448;
const TILES: [u32; 2] = [8, 7];

pub(super) struct Rng(pub(super) u64);

impl Rng {
    pub(super) fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    pub(super) fn unit(&mut self) -> f32 {
        (self.next() >> 8) as f32 / (1u32 << 24) as f32
    }
}

fn container(hash: &str) -> Option<Vec<u8>> {
    let dir = std::env::var_os(DIR)?;
    std::fs::read(std::path::Path::new(&dir).join(format!("{hash}.bin"))).ok()
}

fn native_of(bytes: &[u8]) -> NativeProgram {
    let c = crate::dxbc::Container::parse(bytes).unwrap();
    let part = c.part(FourCC::DXIL).unwrap();
    crate::native_programs(part.data)
        .unwrap()
        .into_iter()
        .find(|p| p.stage == crate::native::HwStage::Cs)
        .unwrap()
}

/// The used-resource entry of the table slot `slot` (user data 4 or 5).
fn used_of(native: &NativeProgram, slot: usize) -> Option<crate::native::UsedResource> {
    let (ud, base) = if (TABLE1..HEAP).contains(&slot) {
        (5, TABLE1)
    } else if (TABLE0..TABLE1).contains(&slot) {
        (4, TABLE0)
    } else {
        return None;
    };
    let dword = ((slot - base) * 8) as u32;
    native
        .used
        .iter()
        .filter(|u| u.user_data == ud && u.table_offset_dwords <= dword)
        .max_by_key(|u| u.table_offset_dwords)
        .copied()
}

fn image(rng: &mut Rng, dim: Dim, store: bool, noise: bool) -> Image {
    let size = match (dim, store) {
        (Dim::D3, true) => [64, 64, 72],
        (Dim::D3, false) => [32, 32, 32],
        (Dim::D2Array, _) => [64, 256, 4],
        (Dim::Cube, _) => [32, 32, 6],
        (Dim::D1, _) => [64, 1, 1],
        _ => [64, 256, 1],
    };
    let mut img = Image::new(dim, size);
    if !store {
        let [w, h, _] = size;
        // smooth in x, y and z (a few hundredths a texel), so that a filter's fixed-point
        // weights, and the host's approximate exp and log before them, move a sample little
        let waves: Vec<[f32; 4]> = (0..4).map(|_| [0.02 + 0.1 * rng.unit(), 0.02 + 0.1 * rng.unit(), 0.02 + 0.1 * rng.unit(), 6.28 * rng.unit()]).collect();
        for (n, t) in img.texels.iter_mut().enumerate() {
            let (x, y, z) = ((n as u32 % w) as f32, (n as u32 / w % h) as f32, (n as u32 / (w * h)) as f32);
            *t = std::array::from_fn(|c| {
                let [a, b, d, p] = waves[c];
                0.5 + 0.45 * (a * x + b * y + d * z + p).sin()
            });
            if noise {
                // or random texels in [0, 1): sharp edges everywhere (filtering differs more)
                *t = [rng.unit(), rng.unit(), rng.unit(), rng.unit()];
            }
        }
        // some 8 x 8 blocks of zeros (of each layer)
        let blocks = (w.div_ceil(8) * h.div_ceil(8)) as usize;
        let zero: Vec<bool> = (0..blocks).map(|_| rng.next() % 8 == 0).collect();
        for (n, t) in img.texels.iter_mut().enumerate() {
            let (x, y) = (n as u32 % w, n as u32 / w % h);
            if zero[(y / 8 * w.div_ceil(8) + x / 8) as usize] {
                *t = [0.0; 4];
            }
        }
    }
    img
}

/// What the empty slots asked for, filled.
fn fill(native: &NativeProgram, env: &mut Env, wants: &std::collections::BTreeMap<usize, Want>, rng: &mut Rng, noise: bool) {
    let floats = |rng: &mut Rng, n: usize| (0..n).map(|_| rng.unit().to_bits()).collect::<Vec<u32>>();
    for (&slot, &want) in wants {
        // (a slot past the heap stays empty: the model reads it as 0)
        if !matches!(env.heap.get(slot), Some(Res::None)) {
            continue;
        }
        let used = used_of(native, slot);
        env.heap[slot] = match want {
            Want::Image { dim, store } => Res::Image(image(rng, dim, store, noise)),
            // the tile list: tile n at (8 (n % 8), 128 + 8 (n / 8))
            Want::Buffer { typed: true, .. } if slot == TABLE1 + 2 => Res::Typed(
                (0..TILES[0] * TILES[1])
                    .map(|n| [(128 + 8 * (n / TILES[0])) << 16 | 8 * (n % TILES[0]), 0, 0, 0])
                    .collect(),
            ),
            // the local lights' index range per depth bin (t43, `_LocalLights` only): first after
            // last (1.0's bits, 0), so that no light is walked (the light loop is not covered)
            Want::Buffer { typed: true, .. } if slot == TABLE0 + 6 => Res::Typed(vec![[1.0f32.to_bits(), 0, 0, 0]; 1024]),
            Want::Buffer { typed: true, .. } => Res::Typed((0..256).map(|_| [0; 4].map(|_: u32| rng.unit().to_bits())).collect()),
            Want::Buffer { indexed: true, .. } => Res::Structured {
                stride: used.map_or(16, |u| u.stride.max(4)),
                data: floats(rng, 4096),
            },
            Want::Buffer { .. } => Res::Raw(floats(rng, 4096)),
            Want::Scalar => {
                let mut data = floats(rng, 1024);
                if slot == TABLE1 + 23 {
                    // the frame: size, then a texel's step
                    data[4..8].copy_from_slice(&[64.0f32, 180.0, 1.0 / 64.0, 1.0 / 256.0].map(f32::to_bits));
                }
                if slot == TABLE0 + 76 {
                    // the froxel grid over the frame (b14 at 0x1d0): a column for each tile, so
                    // that no two groups store the same texels
                    data[116..118].copy_from_slice(&[8.0f32, 32.0].map(f32::to_bits));
                }
                match used.map(|u| u.kind) {
                    Some(ResourceType::Srv) => Res::Structured {
                        stride: used.map_or(16, |u| u.stride.max(4)),
                        data,
                    },
                    _ => Res::Cbv(data),
                }
            }
        };
    }
}

/// The memory of one case: run the model until it reads no empty slot. `noise`: textures of
/// random texels, else smooth ones.
fn memory(native: &NativeProgram, seed: u64, constant: u32, noise: bool) -> (Env, std::collections::BTreeSet<usize>) {
    let mut rng = Rng(seed | 1);
    let mut env = Env {
        user: vec![0, 0, 0, 0, (TABLE0 * 32) as u32, (TABLE1 * 32) as u32, constant, 0],
        heap: vec![Res::None; HEAP],
        groups: [TILES[0] * TILES[1], 1, 1],
    };
    let mut uavs = std::collections::BTreeSet::new();
    for _ in 0..8 {
        let mut model = Model::new(native).unwrap();
        let mut trial = env.clone();
        if let Err(f) = model.run(&mut trial) {
            panic!("the model stopped at {:#x}: {}", f.offset, f.what);
        }
        let wants: std::collections::BTreeMap<usize, Want> =
            model.wants.borrow().iter().filter(|(s, _)| **s < HEAP).map(|(s, w)| (*s, *w)).collect();
        if let Some(past) = model.wants.borrow().keys().find(|&&s| s >= HEAP) {
            eprintln!("(the model read slot {past}, past the heap, as 0)");
        }
        if wants.is_empty() {
            return (env, uavs);
        }
        for (&slot, want) in &wants {
            if matches!(want, Want::Image { store: true, .. }) {
                uavs.insert(slot);
            }
        }
        fill(native, &mut env, &wants, &mut rng, noise);
    }
    panic!("the model kept finding empty slots");
}

fn view_of<'a>(res: &'a Res, uav: bool, flat: &'a [u32]) -> View<'a> {
    match res {
        Res::None => View::Null,
        Res::Raw(d) | Res::Structured { data: d, .. } => View::Buffer { data: d, stride: Stride::Raw },
        Res::Typed(_) => View::Buffer { data: flat, stride: Stride::Typed },
        Res::Cbv(d) => View::Cbv(d),
        Res::Image(img) => {
            let [w, h, n] = img.size;
            match (img.dim, uav) {
                (Dim::D2, false) => View::Texture(w, h, &img.texels),
                (Dim::D2, true) => View::TextureUav(w, h),
                (Dim::D2Array, false) => View::TextureArray(w, h, n, &img.texels),
                (Dim::D3, false) => View::Texture3D(w, h, n, &img.texels),
                (Dim::D3, true) => View::Texture3DUav(w, h, n),
                (Dim::D1, false) => View::Texture1D(w, &img.texels),
                (Dim::Cube, false) => View::Cube(w, 1, &img.texels),
                (dim, uav) => panic!("no host view of a {dim:?} texture (UAV {uav})"),
            }
        }
    }
}

/// How the two runs' stores compare.
#[derive(Default)]
struct Tally {
    dwords: usize,
    exact: usize,
    near: usize,
    loose: usize,
    far_count: usize,
    far: Vec<String>,
    /// Far dwords by tile (pixel x / 8, y / 8) of 2-D UAVs.
    tiles: std::collections::BTreeMap<(u32, u32), usize>,
    /// Far dwords by slot, and the first few of each.
    slots: std::collections::BTreeMap<usize, (usize, Vec<String>)>,
    /// Far dwords of 3-D stores by (seed, slot, x, y) column: how many, the first's two values.
    columns: std::collections::BTreeMap<(u64, usize, u32, u32), (usize, u32, u32)>,
}

/// Within `rel` of each other (relative, plus a hundredth of it absolute), or both NaN.
fn within(a: u32, b: u32, rel: f32) -> bool {
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    if x.is_nan() && y.is_nan() {
        return true;
    }
    (x - y).abs() <= rel * x.abs().max(y.abs()) + rel / 1000.0
}

fn near(a: u32, b: u32) -> bool {
    within(a, b, 1e-3)
}

/// Runs `hash` on the model and on the GPU for each seed; the tally of every stored dword.
fn compare(hash: &str, host: &Host, seeds: &[u64]) -> Option<Tally> {
    let bytes = container(hash)?;
    let native = native_of(&bytes);
    // `VICTORY_VOLUMETRICS_PROBE=<hex offset>,...`: what the instructions there write, lane by lane
    let offsets: Vec<usize> = std::env::var("VICTORY_VOLUMETRICS_PROBE")
        .ok()
        .map(|s| s.split(',').map(|x| usize::from_str_radix(x.trim().trim_start_matches("0x"), 16).unwrap()).collect())
        .unwrap_or_default();
    let probes: Vec<(usize, Vec<crate::ir::Reg>)> = if offsets.is_empty() {
        Vec::new()
    } else {
        let p = crate::spill::build(&native).unwrap();
        offsets
            .iter()
            .map(|&at| {
                let inst = p.blocks.iter().flat_map(|b| &b.insts).find(|i| i.machine.offset == at).expect("an instruction there");
                (at, inst.writes.iter().map(|w| w.0).take(4).collect())
            })
            .collect()
    };
    lower::PROBE.set(offsets.iter().enumerate().map(|(n, &at)| (at, (HEAP + n) as u32)).collect());
    let old = lower::TEST_HOST_WAVE.replace(Some(32));
    let shader = translate(&bytes);
    lower::TEST_HOST_WAVE.set(old);
    lower::PROBE.set(Vec::new());
    let mut shader = shader.unwrap_or_else(|e| panic!("{hash}: {e}"));
    let StageIo::Cs(cs) = native.io else { unreachable!() };
    assert_eq!(cs.threads, [8, 8, 1]);
    validator::Validator::load(validator::Validator::default_path().as_deref())
        .expect("dxil.dll required")
        .validate(&mut shader.dxil)
        .expect("DXIL validation");
    let (root, pso) = host.compute_pipeline(&shader).expect("compute pipeline");
    let mut tally = Tally::default();
    for (n, &seed) in seeds.iter().enumerate() {
        // root constant 0 or 1, smooth or random textures: the four kinds of case in turn
        let (env, uavs) = memory(&native, seed, (n % 2) as u32, n / 2 % 2 == 1);
        let mut model = Model::new(&native).unwrap();
        model.probe = probes.clone();
        if let Ok(spec) = std::env::var("VICTORY_VOLUMETRICS_WATCH") {
            // `<group>,<lane>`: that lane's writes, to VICTORY_VOLUMETRICS_TRACE
            let v: Vec<u32> = spec.split(',').map(|x| x.trim().parse().unwrap()).collect();
            model.watch = Some(([v[0], 0, 0], v[1] as usize));
        }
        let mut cpu = env.clone();
        if let Err(f) = model.run(&mut cpu) {
            panic!("{hash}: the model stopped at {:#x}: {}", f.offset, f.what);
        }
        if let Ok(path) = std::env::var("VICTORY_VOLUMETRICS_TRACE") {
            std::fs::write(path, model.trace.join("\n")).unwrap();
        }
        let (ran, all) = model.coverage();
        eprintln!("{hash} seed {seed:#x}: the model ran {ran} of {all} instructions; {} slots, {} stored", env.heap.iter().filter(|r| !matches!(r, Res::None)).count(), uavs.len());
        if let Ok(path) = std::env::var("VICTORY_VOLUMETRICS_MISSED") {
            std::fs::write(path, model.missed().join("\n")).unwrap();
        }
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
        let mut views: Vec<View> = env
            .heap
            .iter()
            .enumerate()
            .map(|(slot, r)| view_of(r, uavs.contains(&slot), &flats[slot]))
            .collect();
        let lanes = (env.groups[0] * 64) as usize;
        for _ in &probes {
            views.push(View::RawUav(8 * lanes as u32));
        }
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
        assert_eq!(got.len(), uavs.len() + probes.len());
        // `VICTORY_VOLUMETRICS_PROBE_LANE=<g>,<l>`: only that lane, with the relative difference
        let one: Option<(u32, usize)> = std::env::var("VICTORY_VOLUMETRICS_PROBE_LANE").ok().map(|s| {
            let v: Vec<usize> = s.split(',').map(|x| x.trim().parse().unwrap()).collect();
            (v[0] as u32, v[1])
        });
        for (n, (at, probe_regs)) in probes.iter().enumerate() {
            let at = *at;
            let dump = &got[uavs.len() + n];
            let probed = model.probed.borrow();
            if let Some((g, l)) = one {
                let k = probe_regs.len();
                let base = 8 * (g as usize * 64 + l);
                let Some(&(want, on)) = probed.get(&(at, g, l)) else {
                    eprintln!("probe {at:#x} seed {seed:#x} lane {g},{l}: not run");
                    continue;
                };
                let rel = (0..k)
                    .map(|i| {
                        let (a, b) = (f32::from_bits(want[i]), f32::from_bits(dump[base + i]));
                        if a.is_nan() && b.is_nan() || a == b { 0.0 } else { ((a - b).abs() / a.abs().max(b.abs())) as f64 }
                    })
                    .fold(0.0, f64::max);
                eprintln!(
                    "probe {at:#x} seed {seed:#x} lane {g},{l}: EXEC {} / {}, rel {rel:.2e}, model {:x?} GPU {:x?}",
                    u8::from(on),
                    dump[base + 4],
                    &want[..k],
                    &dump[base..base + k]
                );
                continue;
            }
            let (mut same, mut differ, mut exec_differ, mut lines) = (0, 0, 0, Vec::new());
            // `VICTORY_VOLUMETRICS_PROBE_GROUP=<g>`: every lane of that group, alike or not
            let only: Option<u32> = std::env::var("VICTORY_VOLUMETRICS_PROBE_GROUP").ok().and_then(|g| g.parse().ok());
            for g in 0..env.groups[0] {
                if let Some(o) = only {
                    for l in 0..64usize {
                        if g != o {
                            break;
                        }
                        let Some(&(want, on)) = probed.get(&(at, g, l)) else { continue };
                        let base = 8 * (g as usize * 64 + l);
                        let k = probe_regs.len();
                        lines.push(format!(
                            "group {g} lane {l}: model {:x?} EXEC {}, GPU {:x?} EXEC {}",
                            &want[..k],
                            u8::from(on),
                            &dump[base..base + k],
                            dump[base + 4]
                        ));
                    }
                }
                for l in 0..64usize {
                    let Some(&(want, on)) = probed.get(&(at, g, l)) else { continue };
                    let base = 8 * (g as usize * 64 + l);
                    let got_on = dump[base + 4];
                    if u32::from(on) != got_on {
                        exec_differ += 1;
                        if lines.len() < 24 && only.is_none() {
                            lines.push(format!("group {g} lane {l}: EXEC model {} GPU {got_on}", u8::from(on)));
                        }
                    }
                    if !on {
                        continue;
                    }
                    let k = probe_regs.len();
                    if want[..k] == dump[base..base + k] {
                        same += 1;
                    } else {
                        differ += 1;
                        if lines.len() < 24 && only.is_none() {
                            lines.push(format!("group {g} lane {l}: model {:x?}, GPU {:x?} (EXEC {got_on})", &want[..k], &dump[base..base + k]));
                        }
                    }
                }
            }
            eprintln!(
                "probe {at:#x} {probe_regs:?}, seed {seed:#x}: {same} lanes alike, {differ} differ, {exec_differ} with another EXEC bit"
            );
            for l in lines {
                eprintln!("  {l}");
            }
        }
        for (words, &slot) in got.iter().zip(&uavs) {
            let Res::Image(img) = &cpu.heap[slot] else { unreachable!() };
            let [w, h, _] = img.size;
            for (t, texel) in img.texels.iter().enumerate() {
                for c in 0..4 {
                    let (a, b) = (texel[c].to_bits(), words[4 * t + c]);
                    tally.dwords += 1;
                    if a == b {
                        tally.exact += 1;
                    } else if near(a, b) {
                        tally.near += 1;
                    } else if within(a, b, 1e-2) {
                        // (the host's approximate exp and log, moved further by a filter's
                        // fixed-point weights over random texels: see `compare`)
                        tally.loose += 1;
                    } else {
                        tally.far_count += 1;
                        let (x, y, z) = (t as u32 % w, t as u32 / w % h, t as u32 / (w * h));
                        if img.dim == Dim::D2 {
                            *tally.tiles.entry((x / 8, y / 8)).or_default() += 1;
                        } else {
                            let e = tally.columns.entry((seed, slot, x, y)).or_insert((0, a, b));
                            e.0 += 1;
                        }
                        let line = format!(
                            "seed {seed:#x} slot {slot} ({:?}) texel ({x}, {y}, {z}).{c}: model {:#x} ({}), GPU {b:#x} ({})",
                            img.dim,
                            a,
                            f32::from_bits(a),
                            f32::from_bits(b)
                        );
                        let e = tally.slots.entry(slot).or_default();
                        e.0 += 1;
                        if e.1.len() < 6 {
                            e.1.push(line.clone());
                        }
                        if tally.far.len() < 40 {
                            tally.far.push(line);
                        }
                    }
                }
            }
        }
    }
    Some(tally)
}

pub(super) const CONFIRMED: [(&str, &str); 1] = [("VICTORY_WAVE_PAIRS_FP32", "non-ieee-rne-ftz")];

/// Runs this test again in a process of its own with `set` in its environment (the switches are
/// read from the environment, which other tests of this process share); `false` in that process.
pub(super) fn in_a_process_of_its_own(test: &str, mark: &str, set: &[(&str, &str)]) -> bool {
    if std::env::var_os(mark).is_some() {
        return false;
    }
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args([test, "--nocapture", "--include-ignored"]).env(mark, "1");
    for (name, value) in set {
        command.env(name, value);
    }
    let output = command.output().unwrap();
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    true
}

pub(super) fn wave32_hardware() -> Option<Host> {
    use windows::Win32::Graphics::Direct3D12::*;
    let host = Host::new(false).ok()?;
    let mut caps = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
    // SAFETY: the query writes the options structure of the supplied size.
    unsafe {
        host.device
            .CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS1, (&raw mut caps).cast(), size_of_val(&caps) as u32)
            .ok()?;
    }
    ((caps.WaveLaneCountMin, caps.WaveLaneCountMax) == (32, 32)).then_some(host)
}

fn check(test: &str, hash: &str) {
    if std::env::var_os(DIR).is_none() {
        eprintln!("{test}: {DIR} not set; skipped");
        return;
    }
    if in_a_process_of_its_own(test, "VOLUMETRICS_GPU", &CONFIRMED) {
        return;
    }
    let _one = crate::emit::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = wave32_hardware() else {
        eprintln!("{test}: no 32-lane hardware device; skipped");
        return;
    };
    let seeds: Vec<u64> = std::env::var("VICTORY_VOLUMETRICS_SEEDS")
        .ok()
        .map(|s| s.split(',').map(|x| u64::from_str_radix(x.trim().trim_start_matches("0x"), 16).unwrap()).collect())
        .unwrap_or_else(|| vec![0x5eed_0001, 0x5eed_0002, 0x5eed_0003, 0x5eed_0004]);
    let Some(t) = compare(hash, &host, &seeds) else {
        eprintln!("{test}: {hash}.bin not in {DIR}; skipped");
        return;
    };
    eprintln!(
        "{hash}: {} stored dwords over {} seeds: {} exact, {} within 1e-3, {} within 1e-2, {} further",
        t.dwords,
        seeds.len(),
        t.exact,
        t.near,
        t.loose,
        t.far_count
    );
    if !t.tiles.is_empty() {
        eprintln!("  far dwords by 8 x 8 tile of the 2-D stores: {:?}", t.tiles);
    }
    for ((seed, slot, x, y), (n, a, b)) in &t.columns {
        eprintln!(
            "  column seed {seed:#x} slot {slot} ({x}, {y}): {n} far dwords, first model {} GPU {}",
            f32::from_bits(*a),
            f32::from_bits(*b)
        );
    }
    for (slot, (n, lines)) in &t.slots {
        eprintln!("  slot {slot}: {n} far dwords");
        for line in lines {
            eprintln!("    {line}");
        }
    }
    assert!(t.far.is_empty(), "{hash}: the GPU stores differ from the model's");
}

#[test]
#[ignore = "needs the title's containers (VICTORY_VOLUMETRICS_DIR) and a 32-lane GPU"]
fn tiled_volumetrics_store_what_the_console_model_stores() {
    check("tiled_volumetrics_store_what_the_console_model_stores", "5dc3b25986622949");
}

#[test]
#[ignore = "needs the title's containers (VICTORY_VOLUMETRICS_DIR) and a 32-lane GPU"]
fn local_lights_volumetrics_store_what_the_console_model_stores() {
    check("local_lights_volumetrics_store_what_the_console_model_stores", "6f225b641c5b0708");
}
