//! A CPU model of the console's GFX10 compute waves, for checking translations of whole title
//! programs: it runs the machine code itself, 64 (or 32) lanes a wave, with EXEC, VCC, SCC,
//! the SGPRs and VGPRs, the group's LDS, and the memory a test gives it (descriptor tables,
//! buffers, constant buffers and textures), and keeps what the program stores.
//!
//! It covers the instructions of the programs it was written for (the transmission volumetrics
//! programs, `volumetrics_tests.rs`); any other instruction stops it with its name. Floats follow
//! the console's float mode as the title's records give it (`FLOAT_MODE` 0xC0: 32-bit results
//! round to nearest even with denormals flushed in and out; 16- and 64-bit ones round to nearest
//! even and keep denormals; IEEE mode off: a NaN operand of a minimum or maximum gives the other
//! one). The transcendental instructions (`v_rcp_f32`, `v_exp_f32`...) are the exact functions,
//! where the console's are within an ulp or so of them; texture filtering is done in f32 here,
//! in fixed point by a GPU. So a translation is checked against it to a tolerance, not bit for
//! bit, wherever such an instruction or a filter is on the way.
//!
//! Memory: a scalar load at byte address `a` reads dword `a % 32 / 4` of descriptor slot
//! `a / 32` (the translation's heap index is the same address over 32). Every slot holds the
//! words of [`descriptor`]: the slot's number, tagged, which resource instructions look up in
//! [`Env::heap`]. Immediate samplers are the program's own words.

use std::collections::HashMap;

use crate::gfx10::{self, Dpp, Encoding, Fields, Instruction, Operand, Valu};
use crate::native::{NativeProgram, StageIo};

/// The tag in dword 1 (and 5) of every descriptor the model's tables hold.
pub(crate) const TAG: u32 = 0xC0DE_0000;

/// The eight words of descriptor slot `slot` as the model's tables hold them.
pub(crate) fn descriptor(slot: u32) -> [u32; 8] {
    [slot << 8, TAG | slot, 0, 0, slot << 8, TAG | slot, 0, 0]
}

/// What an access to an empty slot asked of it ([`Model::wants`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Want {
    /// `s_buffer_load_*`.
    Scalar,
    /// `buffer_load_*`: typed (`format`) or by index (`idxen`).
    Buffer { typed: bool, indexed: bool },
    Image { dim: Dim, store: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dim {
    D1,
    D2,
    D2Array,
    D3,
    Cube,
}

/// A texture: texel (x, y, z) at `x + w * (y + h * z)`, z the slice, layer or cube face.
#[derive(Debug, Clone)]
pub(crate) struct Image {
    pub dim: Dim,
    pub size: [u32; 3],
    pub texels: Vec<[f32; 4]>,
}

impl Image {
    pub fn new(dim: Dim, size: [u32; 3]) -> Self {
        let n = (size[0] * size[1] * size[2]) as usize;
        Image {
            dim,
            size,
            texels: vec![[0.0; 4]; n],
        }
    }

    fn at(&self, x: i64, y: i64, z: i64) -> Option<usize> {
        let [w, h, d] = self.size.map(i64::from);
        ((0..w).contains(&x) && (0..h).contains(&y) && (0..d).contains(&z))
            .then(|| (x + w * (y + h * z)) as usize)
    }
}

/// What a descriptor slot holds.
#[derive(Debug, Clone)]
pub(crate) enum Res {
    None,
    /// Read as bytes (`ByteAddressBuffer` on the host).
    Raw(Vec<u32>),
    /// Elements of `stride` bytes, read by index and offset.
    Structured { stride: u32, data: Vec<u32> },
    /// Elements of four 32-bit channels, read by `buffer_load_format_*`.
    Typed(Vec<[u32; 4]>),
    /// A constant buffer, read by `s_buffer_load_*`.
    Cbv(Vec<u32>),
    Image(Image),
}

/// The memory and dispatch a run of the model gets.
#[derive(Debug, Clone)]
pub(crate) struct Env {
    /// The user SGPRs, s0 up.
    pub user: Vec<u32>,
    pub heap: Vec<Res>,
    pub groups: [u32; 3],
}

/// A refusal or fault of the model: where, and why.
#[derive(Debug, Clone)]
pub(crate) struct Fault {
    pub offset: usize,
    pub what: String,
}

type R<T> = Result<T, String>;

/// The decoded program.
pub(crate) struct Model {
    insts: Vec<Instruction>,
    fields: Vec<Fields>,
    at: HashMap<usize, usize>,
    wave64: bool,
    threads: [u32; 3],
    rsrc2: u32,
    /// Instructions run before a wave is taken to be stuck.
    pub limit: u64,
    /// `(group, lane)` whose writes [`Model::run`] records in [`Model::trace`].
    pub watch: Option<([u32; 3], usize)>,
    pub trace: Vec<String>,
    /// The empty slots the program read or wrote, and as what (they read as 0).
    pub wants: std::cell::RefCell<std::collections::BTreeMap<usize, Want>>,
    /// How often each instruction ran (by its place in the program).
    pub counts: std::cell::RefCell<Vec<u64>>,
    /// Instructions by offset, and the registers each writes (the IR's order): each lane's
    /// values after its last run, and its EXEC bit before, in [`Model::probed`] by
    /// (offset, group, lane).
    pub probe: Vec<(usize, Vec<crate::ir::Reg>)>,
    pub probed: std::cell::RefCell<HashMap<(usize, u32, usize), ([u32; 4], bool)>>,
}

const VCC: usize = 106;
const NULL: usize = 125;
const EXEC: usize = 126;

struct Wave {
    s: [u32; 128],
    v: Vec<[u32; 64]>,
    scc: bool,
    pc: usize,
    done: bool,
    lanes: usize,
    /// MODE bits 2-3 (16- and 64-bit rounding), as `s_setreg` leaves them.
    round_16_64: u32,
}

impl Wave {
    fn exec(&self) -> u64 {
        u64::from(self.s[EXEC]) | u64::from(self.s[EXEC + 1]) << 32
    }
    fn set_exec(&mut self, m: u64) {
        let m = if self.lanes == 32 { m & 0xFFFF_FFFF } else { m };
        self.s[EXEC] = m as u32;
        self.s[EXEC + 1] = (m >> 32) as u32;
    }
    fn on(&self, lane: usize) -> bool {
        self.exec() >> lane & 1 != 0
    }
    fn mask(&self, code: usize) -> u64 {
        if code >= 126 && code != EXEC {
            return 0;
        }
        u64::from(self.s[code]) | if self.lanes == 64 { u64::from(self.s[code + 1]) << 32 } else { 0 }
    }
    fn set_mask(&mut self, code: usize, m: u64) {
        if code == NULL {
            return;
        }
        if code == EXEC {
            return self.set_exec(m);
        }
        self.s[code] = m as u32;
        if self.lanes == 64 {
            self.s[code + 1] = (m >> 32) as u32;
        }
    }
}

/// An f32 with a denormal flushed to a zero of its sign (FP32 denormals off).
fn ftz(x: f32) -> f32 {
    if x.is_subnormal() { 0.0f32.copysign(x) } else { x }
}

fn fbits(x: f32) -> u32 {
    ftz(x).to_bits()
}

fn f(b: u32) -> f32 {
    ftz(f32::from_bits(b))
}

/// The console's non-IEEE minimum and maximum: a NaN operand gives the other one; -0 < +0.
fn fmin(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return b;
    }
    if b.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { a } else { b };
    }
    if a < b { a } else { b }
}

fn fmax(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return b;
    }
    if b.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { b } else { a };
    }
    if a > b { a } else { b }
}

/// f32 to the bits of an f16, rounded to nearest even, denormals kept.
pub(crate) fn f16_bits(x: f32) -> u32 {
    let b = x.to_bits();
    let sign = (b >> 16) & 0x8000;
    let exp = ((b >> 23) & 0xFF) as i32;
    let man = b & 0x7F_FFFF;
    if exp == 0xFF {
        return sign | 0x7C00 | if man != 0 { 0x200 | (man >> 13) } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 0x1F {
        return sign | 0x7C00;
    }
    let full = man | if exp != 0 { 0x80_0000 } else { 0 };
    let (shift, base) = if e <= 0 {
        // a denormal half (or zero): the significand shifted further
        let shift = 14 - e;
        if shift > 24 {
            return sign;
        }
        (shift as u32, 0)
    } else {
        (13, (e as u32) << 10)
    };
    let kept = full >> shift;
    let rest = full & ((1 << shift) - 1);
    let half = 1 << (shift - 1);
    let mut h = if e <= 0 { kept } else { base | (kept & 0x3FF) };
    if rest > half || (rest == half && h & 1 != 0) {
        h += 1;
    }
    sign | h
}

pub(crate) fn f16_to_f32(h: u32) -> f32 {
    let sign = (h & 0x8000) << 16;
    let exp = (h >> 10) & 0x1F;
    let man = h & 0x3FF;
    let bits = if exp == 0 {
        if man == 0 {
            sign
        } else {
            // a denormal half is a normal float
            let mut e = 127 - 15 + 1;
            let mut m = man;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | (e as u32) << 23 | (m & 0x3FF) << 13
        }
    } else if exp == 0x1F {
        sign | 0x7F80_0000 | man << 13
    } else {
        sign | (exp + 127 - 15) << 23 | man << 13
    };
    f32::from_bits(bits)
}

fn inline(code: u8) -> Option<u32> {
    crate::resource::inline(code)
}

/// An inline constant as a 64-bit operand: integers sign-extended, floats as doubles.
fn inline64(code: u8) -> Option<u64> {
    let d = |x: f64| Some(x.to_bits());
    match code {
        128..=192 => Some(u64::from(code) - 128),
        193..=208 => Some((192 - i64::from(code)) as u64),
        240 => d(0.5),
        241 => d(-0.5),
        242 => d(1.0),
        243 => d(-1.0),
        244 => d(2.0),
        245 => d(-2.0),
        246 => d(4.0),
        247 => d(-4.0),
        248 => Some(0x3FC4_5F30_6DC9_C882),
        _ => None,
    }
}

impl Model {
    pub fn new(native: &NativeProgram) -> R<Self> {
        let StageIo::Cs(cs) = native.io else {
            return Err("not a compute program".into());
        };
        let insts = gfx10::decode(&native.code).map_err(|e| e.to_string())?;
        let fields = insts.iter().map(|i| i.fields(native.wave64)).collect();
        let at = insts.iter().enumerate().map(|(n, i)| (i.offset, n)).collect();
        let counts = std::cell::RefCell::new(vec![0; insts.len()]);
        Ok(Model {
            insts,
            fields,
            at,
            wave64: native.wave64,
            threads: cs.threads,
            rsrc2: cs.rsrc2,
            limit: 20_000_000,
            watch: None,
            trace: Vec::new(),
            wants: Default::default(),
            counts,
            probe: Vec::new(),
            probed: Default::default(),
        })
    }

    /// The instructions that ran, of all.
    pub fn coverage(&self) -> (usize, usize) {
        let c = self.counts.borrow();
        (c.iter().filter(|&&n| n > 0).count(), c.len())
    }

    /// The offsets and names of the instructions that never ran.
    pub fn missed(&self) -> Vec<String> {
        let c = self.counts.borrow();
        self.insts
            .iter()
            .zip(c.iter())
            .filter(|(_, n)| **n == 0)
            .map(|(i, _)| format!("{:06x} {}", i.offset, i.text(self.wave64)))
            .collect()
    }

    /// Runs every group of the dispatch; `env.heap` keeps what the program stored.
    pub fn run(&mut self, env: &mut Env) -> Result<(), Fault> {
        let [gx, gy, gz] = env.groups;
        let mut trace = std::mem::take(&mut self.trace);
        let mut r = Ok(());
        'all: for z in 0..gz {
            for y in 0..gy {
                for x in 0..gx {
                    r = self.group(env, [x, y, z], &mut trace);
                    if r.is_err() {
                        break 'all;
                    }
                }
            }
        }
        self.trace = trace;
        r
    }

    fn group(&self, env: &mut Env, id: [u32; 3], trace: &mut Vec<String>) -> Result<(), Fault> {
        let lanes = if self.wave64 { 64 } else { 32 };
        let [tx, ty, tz] = self.threads;
        let threads = (tx * ty * tz) as usize;
        let waves = threads.div_ceil(lanes);
        let lds_bytes = (self.rsrc2 >> 15 & 0x1FF) * 512;
        let mut lds = vec![0u32; (lds_bytes / 4) as usize];
        let user = (self.rsrc2 >> 1 & 0x1F) as usize;
        let mut ws: Vec<Wave> = (0..waves)
            .map(|w| {
                let mut s = [0u32; 128];
                for (i, &u) in env.user.iter().enumerate().take(user) {
                    s[i] = u;
                }
                let mut next = user;
                for (bit, c) in [(7, 0), (8, 1), (9, 2)] {
                    if self.rsrc2 >> bit & 1 != 0 {
                        s[next] = id[c];
                        next += 1;
                    }
                }
                if self.rsrc2 >> 10 & 1 != 0 {
                    // thread-group info: the wave's number and the count
                    s[next] = w as u32 | (waves as u32) << 6;
                }
                let mut v = vec![[0u32; 64]; 256];
                let ids = (self.rsrc2 >> 11 & 3) as usize + 1;
                let mut exec = 0u64;
                for l in 0..lanes {
                    let t = w * lanes + l;
                    if t >= threads {
                        continue;
                    }
                    exec |= 1 << l;
                    let t = t as u32;
                    let id = [t % tx, t / tx % ty, t / (tx * ty)];
                    for c in 0..ids {
                        v[c][l] = id[c];
                    }
                }
                let mut wave = Wave {
                    s,
                    v,
                    scc: false,
                    pc: 0,
                    done: false,
                    lanes,
                    round_16_64: 0,
                };
                wave.set_exec(exec);
                wave
            })
            .collect();
        let mut steps = 0u64;
        // each wave runs to its end or to a barrier, then the next
        loop {
            let mut waiting = 0;
            for w in 0..waves {
                if ws[w].done {
                    continue;
                }
                loop {
                    if ws[w].done {
                        break;
                    }
                    steps += 1;
                    if steps > self.limit {
                        return Err(Fault {
                            offset: self.insts[ws[w].pc].offset,
                            what: "the step limit".into(),
                        });
                    }
                    let n = ws[w].pc;
                    let barrier = self.insts[n].name() == Some("s_barrier");
                    match self.step(&mut ws[w], env, &mut lds, id, w) {
                        Err(what) => {
                            return Err(Fault {
                                offset: self.insts[n].offset,
                                what,
                            });
                        }
                        Ok(Some(line)) => trace.push(line),
                        Ok(None) => {}
                    }
                    if barrier {
                        waiting += 1;
                        break;
                    }
                }
            }
            if ws.iter().all(|w| w.done) {
                return Ok(());
            }
            if waiting == 0 {
                return Err(Fault {
                    offset: 0,
                    what: "a group that neither ends nor meets".into(),
                });
            }
        }
    }

    fn read(&self, w: &Wave, op: &Operand, lane: usize) -> R<u32> {
        Ok(match *op {
            Operand::Scalar { code, .. } => {
                let c = usize::from(code);
                if c == NULL { 0 } else { w.s[c] }
            }
            Operand::Vector { reg, .. } => w.v[usize::from(reg)][lane],
            Operand::Const(c) => match c {
                251 => u32::from(w.mask(VCC) == 0),
                252 => u32::from(w.exec() == 0),
                253 => u32::from(w.scc),
                _ => inline(c).ok_or_else(|| format!("operand code {c}"))?,
            },
            Operand::Literal(k) => k,
            Operand::Attr { .. } => return Err("an attribute operand".into()),
        })
    }

    fn read64(&self, w: &Wave, op: &Operand, lane: usize) -> R<u64> {
        Ok(match *op {
            Operand::Scalar { code, .. } => {
                let c = usize::from(code);
                if c == NULL { 0 } else { u64::from(w.s[c]) | u64::from(w.s[c + 1]) << 32 }
            }
            Operand::Vector { reg, .. } => {
                let r = usize::from(reg);
                u64::from(w.v[r][lane]) | u64::from(w.v[r + 1][lane]) << 32
            }
            Operand::Const(c) => inline64(c).ok_or_else(|| format!("64-bit operand code {c}"))?,
            Operand::Literal(k) => u64::from(k) << 32,
            Operand::Attr { .. } => return Err("an attribute operand".into()),
        })
    }

    fn sgpr_write(&self, w: &mut Wave, op: &Option<Operand>, words: &[u32]) -> R<()> {
        let Some(Operand::Scalar { code, .. }) = op else {
            return Err("a scalar destination".into());
        };
        let c = usize::from(*code);
        for (i, &x) in words.iter().enumerate() {
            if c + i == NULL {
                continue;
            }
            if c + i == EXEC + 1 && w.lanes == 32 {
                continue;
            }
            w.s[c + i] = x;
        }
        Ok(())
    }

    fn branch(&self, w: &mut Wave, imm: u16) -> R<()> {
        let i = &self.insts[w.pc];
        let target = (i.offset as i64 + 4 + 4 * i64::from(imm as i16)) as usize;
        w.pc = *self.at.get(&target).ok_or("a branch into no instruction")?;
        Ok(())
    }

    fn step(&self, w: &mut Wave, env: &mut Env, lds: &mut [u32], id: [u32; 3], wave: usize) -> R<Option<String>> {
        let n = w.pc;
        let inst = &self.insts[n];
        let name = inst.name().ok_or("an opcode not in the table")?;
        let fields = &self.fields[n];
        let before = self.watched(w, id, wave);
        self.counts.borrow_mut()[n] += 1;
        let probing = self.probe.iter().find(|p| p.0 == inst.offset).map(|p| (w.exec(), &p.1));
        w.pc += 1;
        match (fields, inst.encoding) {
            (Fields::Sopp { imm }, _) => self.sopp(w, name, *imm, n)?,
            (Fields::Sop { dst, src, imm }, Encoding::Sopk) => self.sopk(w, name, dst, src, *imm)?,
            (Fields::Sop { dst, src, .. }, _) => self.salu(w, name, dst, src)?,
            (Fields::Smem { .. }, _) => self.smem(w, env, name, fields)?,
            (Fields::Valu(v), _) => self.valu(w, name, v, inst.encoding)?,
            (Fields::Ds { .. }, _) => self.ds(w, lds, name, fields)?,
            (Fields::Buffer { .. }, _) => self.buffer(w, env, name, fields)?,
            (Fields::Image { .. }, _) => self.image(w, env, name, fields)?,
            _ => return Err(format!("{name}: an encoding the model does not run")),
        }
        if let Some((exec, regs)) = probing {
            let mut p = self.probed.borrow_mut();
            for l in 0..w.lanes {
                let mut words = [0u32; 4];
                for (k, r) in regs.iter().take(4).enumerate() {
                    words[k] = match *r {
                        crate::ir::Reg::V(v) => w.v[usize::from(v)][l],
                        crate::ir::Reg::S(s) => w.s[usize::from(s)],
                        crate::ir::Reg::Scc => u32::from(w.scc),
                    };
                }
                p.insert((inst.offset, id[0], wave * w.lanes + l), (words, exec >> l & 1 != 0));
            }
        }
        Ok(before.map(|before| self.record(w, n, &before)))
    }

    /// The watched lane's registers before an instruction, when this is the watched wave.
    fn watched(&self, w: &Wave, id: [u32; 3], wave: usize) -> Option<(Vec<u32>, Vec<u32>, bool)> {
        let (g, lane) = self.watch?;
        if g != id || lane / w.lanes != wave {
            return None;
        }
        let l = lane % w.lanes;
        Some((w.s.to_vec(), w.v.iter().map(|r| r[l]).collect(), w.scc))
    }

    fn record(&self, w: &Wave, n: usize, before: &(Vec<u32>, Vec<u32>, bool)) -> String {
        let l = self.watch.map_or(0, |(_, l)| l % w.lanes);
        let mut changes = Vec::new();
        for (i, (&a, &b)) in before.0.iter().zip(w.s.iter()).enumerate() {
            if a != b {
                changes.push(format!("s{i}={b:#x}"));
            }
        }
        for (i, &a) in before.1.iter().enumerate() {
            if a != w.v[i][l] {
                changes.push(format!("v{i}={:#x}({})", w.v[i][l], f32::from_bits(w.v[i][l])));
            }
        }
        if before.2 != w.scc {
            changes.push(format!("scc={}", u8::from(w.scc)));
        }
        let i = &self.insts[n];
        format!(
            "{:06x} {} exec_bit={} {}",
            i.offset,
            i.text(self.wave64),
            u8::from(w.on(l)),
            changes.join(" ")
        )
    }

    fn sopp(&self, w: &mut Wave, name: &str, imm: u16, n: usize) -> R<()> {
        let take = match name {
            "s_nop" | "s_waitcnt" | "s_inst_prefetch" | "s_barrier" | "s_sleep" | "s_setprio" => return Ok(()),
            "s_endpgm" => {
                w.done = true;
                return Ok(());
            }
            "s_branch" => true,
            "s_cbranch_execz" => w.exec() == 0,
            "s_cbranch_execnz" => w.exec() != 0,
            "s_cbranch_scc0" => !w.scc,
            "s_cbranch_scc1" => w.scc,
            "s_cbranch_vccz" => w.mask(VCC) == 0,
            "s_cbranch_vccnz" => w.mask(VCC) != 0,
            _ => return Err(format!("{name}")),
        };
        if take {
            w.pc = n;
            self.branch(w, imm)?;
        }
        Ok(())
    }

    fn sopk(&self, w: &mut Wave, name: &str, dst: &Option<Operand>, src: &[Operand], imm: Option<u16>) -> R<()> {
        let k = imm.unwrap_or(0);
        let sk = i32::from(k as i16);
        let d = match dst {
            Some(op) => self.read(w, op, 0)?,
            None => 0,
        };
        match name {
            "s_movk_i32" => self.sgpr_write(w, dst, &[sk as u32]),
            "s_addk_i32" => {
                let (r, o) = (d as i32).overflowing_add(sk);
                w.scc = o;
                self.sgpr_write(w, dst, &[r as u32])
            }
            "s_mulk_i32" => self.sgpr_write(w, dst, &[(d as i32).wrapping_mul(sk) as u32]),
            "s_setreg_imm32_b32" => {
                let value = match src.first() {
                    Some(Operand::Literal(v)) => *v,
                    _ => return Err("s_setreg_imm32_b32 without its value".into()),
                };
                let (id, offset, size) = (k & 0x3F, (k >> 6) & 0x1F, ((k >> 11) & 0x1F) + 1);
                if id != 1 {
                    return Err(format!("s_setreg of hardware register {id}"));
                }
                for b in offset..offset + size {
                    let bit = value >> (b - offset) & 1;
                    match b {
                        2 | 3 => w.round_16_64 = (w.round_16_64 & !(1 << (b - 2))) | bit << (b - 2),
                        // the FP32 mode, or anything else: not modelled, so not taken
                        _ => return Err(format!("s_setreg of MODE bit {b}")),
                    }
                }
                Ok(())
            }
            _ => Err(name.to_string()),
        }
    }

    fn salu(&self, w: &mut Wave, name: &str, dst: &Option<Operand>, src: &[Operand]) -> R<()> {
        let s32 = |i: usize| self.read(w, &src[i], 0);
        let s64 = |i: usize| self.read64(w, &src[i], 0);
        let one = |w: &mut Wave, x: u32, scc: Option<bool>| -> R<()> {
            if let Some(c) = scc {
                w.scc = c;
            }
            self.sgpr_write(w, dst, &[x])
        };
        let two = |w: &mut Wave, x: u64, scc: Option<bool>| -> R<()> {
            if let Some(c) = scc {
                w.scc = c;
            }
            if let Some(Operand::Scalar { code, .. }) = dst
                && usize::from(*code) == EXEC
            {
                w.set_exec(x);
                return Ok(());
            }
            self.sgpr_write(w, dst, &[x as u32, (x >> 32) as u32])
        };
        let wide = |op: &Operand| -> R<u64> {
            match op {
                Operand::Scalar { code, .. } if usize::from(*code) == EXEC => Ok(w.exec()),
                Operand::Scalar { code, .. } if usize::from(*code) == VCC => Ok(w.mask(VCC)),
                _ => self.read64(w, op, 0),
            }
        };
        let cmp = |w: &mut Wave, c: bool| {
            w.scc = c;
            Ok(())
        };
        match name {
            "s_mov_b32" => one(w, s32(0)?, None),
            "s_mov_b64" => two(w, wide(&src[0])?, None),
            "s_brev_b32" => one(w, s32(0)?.reverse_bits(), None),
            "s_not_b32" => {
                let r = !s32(0)?;
                one(w, r, Some(r != 0))
            }
            "s_ff1_i32_b32" => {
                let x = s32(0)?;
                one(w, if x == 0 { u32::MAX } else { x.trailing_zeros() }, None)
            }
            "s_wqm_b64" => {
                let x = wide(&src[0])?;
                let mut r = 0u64;
                for q in 0..16 {
                    if x >> (4 * q) & 0xF != 0 {
                        r |= 0xF << (4 * q);
                    }
                }
                two(w, r, Some(r != 0))
            }
            "s_and_saveexec_b64" | "s_or_saveexec_b64" | "s_andn2_saveexec_b64" => {
                let s = wide(&src[0])?;
                let old = w.exec();
                let new = match name {
                    "s_and_saveexec_b64" => s & old,
                    "s_or_saveexec_b64" => s | old,
                    _ => s & !old,
                };
                self.sgpr_write(w, dst, &[old as u32, (old >> 32) as u32])?;
                w.set_exec(new);
                w.scc = w.exec() != 0;
                Ok(())
            }
            "s_add_u32" => {
                let (a, b) = (s32(0)?, s32(1)?);
                let (r, c) = a.overflowing_add(b);
                one(w, r, Some(c))
            }
            "s_add_i32" => {
                let (r, o) = (s32(0)? as i32).overflowing_add(s32(1)? as i32);
                one(w, r as u32, Some(o))
            }
            "s_sub_i32" => {
                let (r, o) = (s32(0)? as i32).overflowing_sub(s32(1)? as i32);
                one(w, r as u32, Some(o))
            }
            "s_sub_u32" => {
                let (a, b) = (s32(0)?, s32(1)?);
                one(w, a.wrapping_sub(b), Some(b > a))
            }
            "s_mul_i32" => one(w, (s32(0)? as i32).wrapping_mul(s32(1)? as i32) as u32, None),
            "s_mul_hi_u32" => one(w, ((u64::from(s32(0)?) * u64::from(s32(1)?)) >> 32) as u32, None),
            "s_min_i32" => {
                let (a, b) = (s32(0)? as i32, s32(1)? as i32);
                one(w, a.min(b) as u32, Some(a < b))
            }
            "s_max_i32" => {
                let (a, b) = (s32(0)? as i32, s32(1)? as i32);
                one(w, a.max(b) as u32, Some(a > b))
            }
            "s_min_u32" => {
                let (a, b) = (s32(0)?, s32(1)?);
                one(w, a.min(b), Some(a < b))
            }
            "s_max_u32" => {
                let (a, b) = (s32(0)?, s32(1)?);
                one(w, a.max(b), Some(a > b))
            }
            "s_and_b32" | "s_or_b32" | "s_xor_b32" | "s_andn2_b32" | "s_orn2_b32" | "s_nand_b32" | "s_nor_b32" => {
                let (a, b) = (s32(0)?, s32(1)?);
                let r = match name {
                    "s_and_b32" => a & b,
                    "s_or_b32" => a | b,
                    "s_xor_b32" => a ^ b,
                    "s_andn2_b32" => a & !b,
                    "s_orn2_b32" => a | !b,
                    "s_nand_b32" => !(a & b),
                    _ => !(a | b),
                };
                one(w, r, Some(r != 0))
            }
            "s_and_b64" | "s_or_b64" | "s_xor_b64" | "s_andn2_b64" | "s_orn2_b64" | "s_nand_b64" | "s_nor_b64" => {
                let (a, b) = (wide(&src[0])?, wide(&src[1])?);
                let r = match name {
                    "s_and_b64" => a & b,
                    "s_or_b64" => a | b,
                    "s_xor_b64" => a ^ b,
                    "s_andn2_b64" => a & !b,
                    "s_orn2_b64" => a | !b,
                    "s_nand_b64" => !(a & b),
                    _ => !(a | b),
                };
                let r = if w.lanes == 32 { r & 0xFFFF_FFFF } else { r };
                two(w, r, Some(r != 0))
            }
            "s_lshl_b32" => {
                let r = s32(0)? << (s32(1)? & 31);
                one(w, r, Some(r != 0))
            }
            "s_lshr_b32" => {
                let r = s32(0)? >> (s32(1)? & 31);
                one(w, r, Some(r != 0))
            }
            "s_ashr_i32" => {
                let r = ((s32(0)? as i32) >> (s32(1)? & 31)) as u32;
                one(w, r, Some(r != 0))
            }
            "s_bfe_u32" | "s_bfe_i32" => {
                let (x, k) = (s32(0)?, s32(1)?);
                let (offset, width) = (k & 31, (k >> 16) & 0x7F);
                let r = if width == 0 {
                    0
                } else if name == "s_bfe_u32" {
                    let v = x >> offset;
                    if width >= 32 { v } else { v & ((1 << width) - 1) }
                } else {
                    let v = (x >> offset) as i32;
                    if width >= 32 { v as u32 } else { ((v << (32 - width)) >> (32 - width)) as u32 }
                };
                one(w, r, Some(r != 0))
            }
            "s_cselect_b32" => {
                let r = if w.scc { s32(0)? } else { s32(1)? };
                one(w, r, None)
            }
            "s_cselect_b64" => {
                let r = if w.scc { wide(&src[0])? } else { wide(&src[1])? };
                two(w, r, None)
            }
            "s_bcnt1_i32_b64" => {
                let r = wide(&src[0])?.count_ones();
                one(w, r, Some(r != 0))
            }
            "s_bcnt1_i32_b32" => {
                let r = s32(0)?.count_ones();
                one(w, r, Some(r != 0))
            }
            "s_ff1_i32_b64" => {
                let x = wide(&src[0])?;
                one(w, if x == 0 { u32::MAX } else { x.trailing_zeros() }, None)
            }
            "s_lshl_b64" => {
                let r = s64(0)? << (s32(1)? & 63);
                two(w, r, Some(r != 0))
            }
            "s_cmp_eq_u32" => cmp(w, s32(0)? == s32(1)?),
            "s_cmp_lg_u32" => cmp(w, s32(0)? != s32(1)?),
            "s_cmp_gt_u32" => cmp(w, s32(0)? > s32(1)?),
            "s_cmp_ge_u32" => cmp(w, s32(0)? >= s32(1)?),
            "s_cmp_lt_u32" => cmp(w, s32(0)? < s32(1)?),
            "s_cmp_le_u32" => cmp(w, s32(0)? <= s32(1)?),
            "s_cmp_eq_i32" => cmp(w, s32(0)? == s32(1)?),
            "s_cmp_lg_i32" => cmp(w, s32(0)? != s32(1)?),
            "s_cmp_gt_i32" => cmp(w, (s32(0)? as i32) > (s32(1)? as i32)),
            "s_cmp_ge_i32" => cmp(w, (s32(0)? as i32) >= (s32(1)? as i32)),
            "s_cmp_lt_i32" => cmp(w, (s32(0)? as i32) < (s32(1)? as i32)),
            "s_cmp_le_i32" => cmp(w, (s32(0)? as i32) <= (s32(1)? as i32)),
            "s_cmp_eq_u64" => cmp(w, wide(&src[0])? == wide(&src[1])?),
            "s_cmp_lg_u64" => cmp(w, wide(&src[0])? != wide(&src[1])?),
            _ => Err(name.to_string()),
        }
    }

    fn smem(&self, w: &mut Wave, env: &Env, name: &str, fields: &Fields) -> R<()> {
        let Fields::Smem {
            data,
            base,
            offset,
            soffset,
            ..
        } = fields
        else {
            unreachable!()
        };
        let count = match name.rsplit('_').next() {
            Some("dword") => 1,
            Some("dwordx2") => 2,
            Some("dwordx4") => 4,
            Some("dwordx8") => 8,
            Some("dwordx16") => 16,
            _ => return Err(name.to_string()),
        };
        let so = self.read(w, soffset, 0)?;
        let at = (*offset as u32).wrapping_add(so);
        let mut out = vec![0u32; count];
        if name.starts_with("s_buffer_load") {
            let Operand::Scalar { code, .. } = base else {
                return Err("a buffer descriptor".into());
            };
            let words: Vec<u32> = (0..4).map(|i| w.s[usize::from(*code) + i]).collect();
            let slot = slot_of(&words)?;
            let at = at & !3;
            match env.heap.get(slot) {
                Some(Res::Cbv(d) | Res::Raw(d) | Res::Structured { data: d, .. }) => {
                    for (k, o) in out.iter_mut().enumerate() {
                        *o = d.get((at / 4) as usize + k).copied().unwrap_or(0);
                    }
                }
                Some(Res::Typed(d)) => {
                    for (k, o) in out.iter_mut().enumerate() {
                        let dw = (at / 4) as usize + k;
                        *o = d.get(dw / 4).map_or(0, |e| e[dw % 4]);
                    }
                }
                Some(Res::None) | None => {
                    self.wants.borrow_mut().entry(slot).or_insert(Want::Scalar);
                }
                _ => return Err(format!("{name} of slot {slot}, which is not a buffer")),
            }
        } else if name.starts_with("s_load") {
            let a = (self.read64(w, base, 0)? as u32).wrapping_add(at) & !3;
            for (k, o) in out.iter_mut().enumerate() {
                let b = a + 4 * k as u32;
                *o = descriptor(b / 32)[(b % 32 / 4) as usize];
            }
        } else {
            return Err(name.to_string());
        }
        self.sgpr_write(w, data, &out)
    }

    /// The value of source `i` of `v` in `lane`, with DPP (on source 0) from `dpp`.
    fn src(&self, w: &Wave, v: &Valu, i: usize, lane: usize, dpp: &Option<[Option<u32>; 64]>) -> R<u32> {
        if i == 0
            && let Some(d) = dpp
        {
            return Ok(d[lane].unwrap_or(0));
        }
        let x = self.read(w, &v.src[i], lane)?;
        Ok(match v.sdwa {
            Some(s) if i < 2 => {
                let sel = s.src_sel[i];
                let sext = s.sext >> i & 1 != 0;
                let (shift, bits) = match sel {
                    0..=3 => (8 * u32::from(sel), 8),
                    4 | 5 => (16 * u32::from(sel - 4), 16),
                    _ => (0, 32),
                };
                if bits == 32 {
                    x
                } else {
                    let field = (x >> shift) & ((1 << bits) - 1);
                    if sext && field >> (bits - 1) & 1 != 0 { field | !((1 << bits) - 1) } else { field }
                }
            }
            _ => x,
        })
    }

    /// DPP: what each lane's source 0 reads from the lanes it names (`None`: the lane is not
    /// written). `mov`: a move, whose lanes not written keep the destination.
    fn dpp(&self, w: &Wave, v: &Valu) -> R<Option<[Option<u32>; 64]>> {
        let Some(dpp) = v.dpp else {
            return Ok(None);
        };
        let Operand::Vector { reg, .. } = v.src[0] else {
            return Err("DPP of a non-VGPR".into());
        };
        let r = &w.v[usize::from(reg)];
        let exec = w.exec();
        let mut out = [None; 64];
        match dpp {
            Dpp::Lanes { sel, fi } => {
                for l in 0..w.lanes {
                    let from = (l & !7) | (sel >> (3 * (l & 7)) & 7) as usize;
                    out[l] = Some(if fi || exec >> from & 1 != 0 { r[from] } else { 0 });
                }
            }
            Dpp::Row {
                ctrl,
                row_mask,
                bank_mask,
                bound_ctrl,
                fi,
            } => {
                for l in 0..w.lanes {
                    let (row, x) = (l / 16, l % 16);
                    if row_mask >> row & 1 == 0 || bank_mask >> (x / 4) & 1 == 0 {
                        continue;
                    }
                    let c = u32::from(ctrl);
                    let from: Option<usize> = match c {
                        0x000..=0x0FF => Some((l & !3) | (c >> (2 * (l & 3)) & 3) as usize),
                        0x101..=0x10F => {
                            let s = (c & 0xF) as usize;
                            (x >= s).then(|| l - s)
                        }
                        0x111..=0x11F => {
                            let s = (c & 0xF) as usize;
                            (x + s < 16).then(|| l + s)
                        }
                        0x121..=0x12F => Some(row * 16 + (x + 16 - (c & 0xF) as usize) % 16),
                        0x140 => Some(row * 16 + 15 - x),
                        0x141 => Some(row * 16 + (x & 8) + 7 - (x & 7)),
                        0x150..=0x15F => Some(row * 16 + (c & 0xF) as usize),
                        0x160..=0x16F => Some(row * 16 + (x ^ (c & 0xF) as usize)),
                        _ => return Err(format!("DPP control {c:#x}")),
                    };
                    let valid = from.filter(|&f| fi || exec >> f & 1 != 0);
                    out[l] = match valid {
                        Some(f) => Some(r[f]),
                        None if bound_ctrl => Some(0),
                        None => None,
                    };
                }
            }
        }
        Ok(Some(out))
    }

    fn valu(&self, w: &mut Wave, name: &str, v: &Valu, enc: Encoding) -> R<()> {
        if matches!(name, "v_nop") {
            return Ok(());
        }
        let lanes = w.lanes;
        let exec = w.exec();
        match name {
            "v_readlane_b32" => {
                let lane = (self.read(w, &v.src[1], 0)? & (lanes as u32 - 1)) as usize;
                let x = self.read(w, &v.src[0], lane)?;
                return self.sgpr_write(w, &v.dst, &[x]);
            }
            "v_readfirstlane_b32" => {
                let lane = if exec == 0 { 0 } else { exec.trailing_zeros() as usize };
                let x = self.read(w, &v.src[0], lane)?;
                return self.sgpr_write(w, &v.dst, &[x]);
            }
            "v_writelane_b32" => {
                let x = self.read(w, &v.src[0], 0)?;
                let lane = (self.read(w, &v.src[1], 0)? & (lanes as u32 - 1)) as usize;
                let Some(Operand::Vector { reg, .. }) = v.dst else {
                    return Err("v_writelane_b32's destination".into());
                };
                w.v[usize::from(reg)][lane] = x;
                return Ok(());
            }
            "v_permlanex16_b32" | "v_permlane16_b32" => {
                let Operand::Vector { reg, .. } = v.src[0] else {
                    return Err("a permute of a non-VGPR".into());
                };
                let sel = u64::from(self.read(w, &v.src[1], 0)?) | u64::from(self.read(w, &v.src[2], 0)?) << 32;
                let (fi, bc) = (v.opsel & 1 != 0, v.opsel & 2 != 0);
                let r = w.v[usize::from(reg)];
                let Some(Operand::Vector { reg: d, .. }) = v.dst else {
                    return Err("a permute's destination".into());
                };
                for l in 0..lanes {
                    if exec >> l & 1 == 0 {
                        continue;
                    }
                    let row = l / 16;
                    let x = (sel >> (4 * (l % 16)) & 0xF) as usize;
                    let other = if name == "v_permlanex16_b32" { row ^ 1 } else { row };
                    let from = other * 16 + x;
                    if fi || exec >> from & 1 != 0 {
                        w.v[usize::from(d)][l] = r[from];
                    } else if bc {
                        w.v[usize::from(d)][l] = 0;
                    }
                }
                return Ok(());
            }
            _ => {}
        }
        if name.starts_with("v_cmp") {
            return self.compare(w, name, v);
        }
        let dpp = self.dpp(w, v)?;
        let float_mods = |x: u32, i: usize| -> u32 {
            let mut x = x;
            if v.abs >> i & 1 != 0 {
                x &= 0x7FFF_FFFF;
            }
            if v.neg >> i & 1 != 0 {
                x ^= 0x8000_0000;
            }
            x
        };
        let Some(dst) = v.dst else {
            return Err(format!("{name} without a destination"));
        };
        // 64-bit results
        if matches!(name, "v_add_f64" | "v_mul_f64" | "v_fma_f64") {
            let Operand::Vector { reg, .. } = dst else {
                return Err("an f64 destination".into());
            };
            for l in 0..lanes {
                if exec >> l & 1 == 0 {
                    continue;
                }
                let g = |i: usize| -> R<f64> {
                    let mut b = self.read64(w, &v.src[i], l)?;
                    if v.abs >> i & 1 != 0 {
                        b &= !(1 << 63);
                    }
                    if v.neg >> i & 1 != 0 {
                        b ^= 1 << 63;
                    }
                    Ok(f64::from_bits(b))
                };
                if w.round_16_64 != 0 {
                    return Err("f64 rounding other than to nearest".into());
                }
                let r = match name {
                    "v_add_f64" => g(0)? + g(1)?,
                    "v_mul_f64" => g(0)? * g(1)?,
                    _ => g(0)?.mul_add(g(1)?, g(2)?),
                };
                let r = r.to_bits();
                w.v[usize::from(reg)][l] = r as u32;
                w.v[usize::from(reg) + 1][l] = (r >> 32) as u32;
            }
            return Ok(());
        }
        let mut out = [None::<u32>; 64];
        for l in 0..lanes {
            if exec >> l & 1 == 0 {
                continue;
            }
            if let Some(d) = &dpp
                && d[l].is_none()
            {
                continue;
            }
            let s = |i: usize| self.src(w, v, i, l, &dpp);
            let fl = |i: usize| -> R<f32> { Ok(f(float_mods(s(i)?, i))) };
            let r: f32 = match name {
                "v_mov_b32" => {
                    out[l] = Some(s(0)?);
                    continue;
                }
                "v_add_f32" => fl(0)? + fl(1)?,
                "v_sub_f32" => fl(0)? - fl(1)?,
                "v_subrev_f32" => fl(1)? - fl(0)?,
                "v_mul_f32" => fl(0)? * fl(1)?,
                "v_mul_legacy_f32" => {
                    let (a, b) = (fl(0)?, fl(1)?);
                    if a == 0.0 || b == 0.0 { 0.0 } else { a * b }
                }
                "v_min_f32" => fmin(fl(0)?, fl(1)?),
                "v_max_f32" => fmax(fl(0)?, fl(1)?),
                "v_min3_f32" => fmin(fmin(fl(0)?, fl(1)?), fl(2)?),
                "v_max3_f32" => fmax(fmax(fl(0)?, fl(1)?), fl(2)?),
                "v_med3_f32" => {
                    let (a, b, c) = (fl(0)?, fl(1)?, fl(2)?);
                    if a.is_nan() || b.is_nan() || c.is_nan() {
                        fmin(fmin(a, b), c)
                    } else {
                        let m = fmax(fmin(a, b), fmin(fmax(a, b), c));
                        m
                    }
                }
                "v_fma_f32" => fl(0)?.mul_add(fl(1)?, fl(2)?),
                "v_mad_f32" => ftz(fl(0)? * fl(1)?) + fl(2)?,
                "v_fmac_f32" => {
                    let d = f(float_mods(self.read(w, &dst, l)?, 2));
                    fl(0)?.mul_add(fl(1)?, d)
                }
                "v_mac_f32" => {
                    let d = f(self.read(w, &dst, l)?);
                    ftz(fl(0)? * fl(1)?) + d
                }
                "v_fmaak_f32" => fl(0)?.mul_add(fl(1)?, f(s(2)?)),
                "v_fmamk_f32" => fl(0)?.mul_add(f(s(1)?), fl(2)?),
                "v_fma_mix_f32" => {
                    let mix = |i: usize| -> R<f32> {
                        let x = s(i)?;
                        let mut y = if v.opsel_hi >> i & 1 != 0 {
                            f16_to_f32(if v.opsel >> i & 1 != 0 { x >> 16 } else { x & 0xFFFF })
                        } else {
                            f(x)
                        };
                        if v.neg_hi >> i & 1 != 0 {
                            y = y.abs();
                        }
                        if v.neg >> i & 1 != 0 {
                            y = -y;
                        }
                        Ok(y)
                    };
                    mix(0)?.mul_add(mix(1)?, mix(2)?)
                }
                "v_rcp_f32" | "v_rcp_iflag_f32" => 1.0 / fl(0)?,
                "v_rsq_f32" => 1.0 / fl(0)?.sqrt(),
                "v_sqrt_f32" => fl(0)?.sqrt(),
                "v_exp_f32" => fl(0)?.exp2(),
                "v_log_f32" => fl(0)?.log2(),
                "v_sin_f32" => (fl(0)? * std::f32::consts::TAU).sin(),
                "v_cos_f32" => (fl(0)? * std::f32::consts::TAU).cos(),
                "v_fract_f32" => {
                    let x = fl(0)?;
                    if x.is_infinite() { f32::NAN } else { (x - x.floor()).min(f32::from_bits(0x3F7F_FFFF)) }
                }
                "v_trunc_f32" => fl(0)?.trunc(),
                "v_floor_f32" => fl(0)?.floor(),
                "v_ceil_f32" => fl(0)?.ceil(),
                "v_rndne_f32" => fl(0)?.round_ties_even(),
                "v_cvt_f32_u32" => s(0)? as f32,
                "v_cvt_f32_i32" => s(0)? as i32 as f32,
                "v_cvt_f32_ubyte0" | "v_cvt_f32_ubyte1" | "v_cvt_f32_ubyte2" | "v_cvt_f32_ubyte3" => {
                    let b = u32::from(name.as_bytes()[name.len() - 1] - b'0');
                    ((s(0)? >> (8 * b)) & 0xFF) as f32
                }
                "v_cvt_f32_f16" => f16_to_f32(s(0)? & 0xFFFF),
                "v_cvt_f32_f64" => {
                    let mut b = self.read64(w, &v.src[0], l)?;
                    if v.abs & 1 != 0 {
                        b &= !(1 << 63);
                    }
                    if v.neg & 1 != 0 {
                        b ^= 1 << 63;
                    }
                    f64::from_bits(b) as f32
                }
                "v_cubeid_f32" | "v_cubesc_f32" | "v_cubetc_f32" | "v_cubema_f32" => {
                    let (x, y, z) = (fl(0)?, fl(1)?, fl(2)?);
                    let (ax, ay, az) = (x.abs(), y.abs(), z.abs());
                    let zmaj = az >= ax && az >= ay;
                    let ymaj = !zmaj && ay >= ax;
                    match name {
                        "v_cubeid_f32" => {
                            if zmaj {
                                if z < 0.0 { 5.0 } else { 4.0 }
                            } else if ymaj {
                                if y < 0.0 { 3.0 } else { 2.0 }
                            } else if x < 0.0 {
                                1.0
                            } else {
                                0.0
                            }
                        }
                        "v_cubesc_f32" => {
                            if zmaj {
                                if z < 0.0 { -x } else { x }
                            } else if ymaj {
                                x
                            } else if x < 0.0 {
                                z
                            } else {
                                -z
                            }
                        }
                        "v_cubetc_f32" => {
                            if zmaj {
                                -y
                            } else if ymaj {
                                if y < 0.0 { -z } else { z }
                            } else {
                                -y
                            }
                        }
                        _ => {
                            2.0 * if zmaj {
                                z
                            } else if ymaj {
                                y
                            } else {
                                x
                            }
                        }
                    }
                }
                _ => {
                    let u = |i: usize| s(i);
                    let r: u32 = match name {
                        "v_and_b32" => u(0)? & u(1)?,
                        "v_or_b32" => u(0)? | u(1)?,
                        "v_xor_b32" => u(0)? ^ u(1)?,
                        "v_or3_b32" => u(0)? | u(1)? | u(2)?,
                        "v_lshlrev_b32" => u(1)? << (u(0)? & 31),
                        "v_lshrrev_b32" => u(1)? >> (u(0)? & 31),
                        "v_ashrrev_i32" => ((u(1)? as i32) >> (u(0)? & 31)) as u32,
                        "v_lshl_or_b32" => (u(0)? << (u(1)? & 31)) | u(2)?,
                        "v_lshl_add_u32" => (u(0)? << (u(1)? & 31)).wrapping_add(u(2)?),
                        "v_add_nc_u32" => u(0)?.wrapping_add(u(1)?),
                        "v_sub_nc_u32" => u(0)?.wrapping_sub(u(1)?),
                        "v_subrev_nc_u32" => u(1)?.wrapping_sub(u(0)?),
                        "v_add3_u32" => u(0)?.wrapping_add(u(1)?).wrapping_add(u(2)?),
                        "v_xad_u32" => (u(0)? ^ u(1)?).wrapping_add(u(2)?),
                        "v_and_or_b32" => (u(0)? & u(1)?) | u(2)?,
                        // the set bits of the mask below this lane (its low and high halves)
                        "v_mbcnt_lo_u32_b32" => (u(0)? & ((1u64 << l) - 1) as u32).count_ones().wrapping_add(u(1)?),
                        "v_mbcnt_hi_u32_b32" => {
                            (u(0)? & (((1u64 << l) - 1) >> 32) as u32).count_ones().wrapping_add(u(1)?)
                        }
                        "v_min_u32" => u(0)?.min(u(1)?),
                        "v_max_u32" => u(0)?.max(u(1)?),
                        "v_min_i32" => (u(0)? as i32).min(u(1)? as i32) as u32,
                        "v_max_i32" => (u(0)? as i32).max(u(1)? as i32) as u32,
                        "v_med3_i32" => {
                            let (a, b, c) = (u(0)? as i32, u(1)? as i32, u(2)? as i32);
                            a.min(b).max(a.max(b).min(c)) as u32
                        }
                        "v_med3_u32" => {
                            let (a, b, c) = (u(0)?, u(1)?, u(2)?);
                            a.min(b).max(a.max(b).min(c))
                        }
                        "v_mul_lo_u32" => u(0)?.wrapping_mul(u(1)?),
                        "v_mul_hi_u32" => ((u64::from(u(0)?) * u64::from(u(1)?)) >> 32) as u32,
                        "v_mad_u32_u24" => (u(0)? & 0xFF_FFFF).wrapping_mul(u(1)? & 0xFF_FFFF).wrapping_add(u(2)?),
                        "v_mul_u32_u24" => (u(0)? & 0xFF_FFFF).wrapping_mul(u(1)? & 0xFF_FFFF),
                        "v_bfe_u32" => {
                            let (x, o, n) = (u(0)?, u(1)? & 31, u(2)? & 31);
                            if n == 0 { 0 } else { (x >> o) & ((1u64 << n) - 1) as u32 }
                        }
                        "v_bfe_i32" => {
                            let (x, o, n) = (u(0)? as i32, u(1)? & 31, u(2)? & 31);
                            if n == 0 { 0 } else { (((x >> o) << (32 - n)) >> (32 - n)) as u32 }
                        }
                        "v_bfm_b32" => (((1u64 << (u(0)? & 31)) - 1) << (u(1)? & 31)) as u32,
                        "v_bfi_b32" => (u(0)? & u(1)?) | (!u(0)? & u(2)?),
                        "v_ffbl_b32" => {
                            let x = u(0)?;
                            if x == 0 { u32::MAX } else { x.trailing_zeros() }
                        }
                        "v_ffbh_u32" => {
                            let x = u(0)?;
                            if x == 0 { u32::MAX } else { x.leading_zeros() }
                        }
                        "v_bfrev_b32" => u(0)?.reverse_bits(),
                        "v_not_b32" => !u(0)?,
                        "v_cndmask_b32" => {
                            let m = match enc {
                                Encoding::Vop3 => match v.src[2] {
                                    Operand::Scalar { code, .. } => w.mask(usize::from(code)),
                                    _ => return Err("v_cndmask_b32's mask".into()),
                                },
                                _ => w.mask(VCC),
                            };
                            let (a, b) = (float_mods(u(0)?, 0), float_mods(u(1)?, 1));
                            if m >> l & 1 != 0 { b } else { a }
                        }
                        "v_cvt_u32_f32" => {
                            let x = fl(0)?;
                            if x.is_nan() { 0 } else { x.clamp(0.0, 4_294_967_295.0) as u32 }
                        }
                        "v_cvt_i32_f32" => {
                            let x = fl(0)?;
                            if x.is_nan() { 0 } else { x as i32 as u32 }
                        }
                        "v_cvt_f16_f32" => {
                            if w.round_16_64 != 0 {
                                return Err("f16 rounding other than to nearest".into());
                            }
                            let x = fl(0)?;
                            let h = f16_bits(if v.clamp { x.clamp(0.0, 1.0) } else { x });
                            h
                        }
                        _ => return Err(name.to_string()),
                    };
                    out[l] = Some(r);
                    continue;
                }
            };
            let mut r = ftz(r);
            r = match v.omod {
                1 => r * 2.0,
                2 => r * 4.0,
                3 => r * 0.5,
                _ => r,
            };
            if v.clamp {
                // DX10 clamp: NaN to 0
                r = if r.is_nan() { 0.0 } else { r.clamp(0.0, 1.0) };
            }
            out[l] = Some(fbits(r));
        }
        // write
        let Operand::Vector { reg, .. } = dst else {
            return Err(format!("{name}: a destination the model does not write"));
        };
        let reg = usize::from(reg);
        for l in 0..lanes {
            let Some(x) = out[l] else { continue };
            let x = match v.sdwa {
                Some(s) if s.dst_sel != 6 => {
                    let (shift, bits) = match s.dst_sel {
                        0..=3 => (8 * u32::from(s.dst_sel), 8),
                        _ => (16 * u32::from(s.dst_sel - 4), 16),
                    };
                    let field = x & ((1u32 << bits) - 1);
                    let place = ((1u32 << bits) - 1) << shift;
                    match s.dst_unused {
                        0 => field << shift,
                        1 => {
                            // the bits above the field copy its sign
                            let above = if field >> (bits - 1) & 1 != 0 { !(place | (place - 1)) } else { 0 };
                            field << shift | above
                        }
                        _ => (w.v[reg][l] & !place) | field << shift,
                    }
                }
                _ => x,
            };
            w.v[reg][l] = x;
        }
        Ok(())
    }

    fn compare(&self, w: &mut Wave, name: &str, v: &Valu) -> R<()> {
        let cmpx = name.starts_with("v_cmpx_");
        let rest = name.trim_start_matches("v_cmpx_").trim_start_matches("v_cmp_");
        let (op, ty) = rest.rsplit_once('_').ok_or("a compare's type")?;
        let exec = w.exec();
        let mut m = 0u64;
        for l in 0..w.lanes {
            if exec >> l & 1 == 0 {
                continue;
            }
            let none = None;
            let a = self.src(w, v, 0, l, &none)?;
            let b = self.src(w, v, 1, l, &none)?;
            let fm = |x: u32, i: usize| {
                let mut x = x;
                if v.abs >> i & 1 != 0 {
                    x &= 0x7FFF_FFFF;
                }
                if v.neg >> i & 1 != 0 {
                    x ^= 0x8000_0000;
                }
                x
            };
            let r = match ty {
                "f32" => {
                    let (x, y) = (f(fm(a, 0)), f(fm(b, 1)));
                    if op == "class" {
                        let x = f32::from_bits(fm(a, 0));
                        let class = if x.is_nan() {
                            if x.to_bits() & 0x40_0000 != 0 { 1 } else { 0 }
                        } else if x.is_infinite() {
                            if x < 0.0 { 2 } else { 9 }
                        } else if x == 0.0 {
                            if x.is_sign_negative() { 5 } else { 6 }
                        } else if x.is_subnormal() {
                            if x < 0.0 { 4 } else { 7 }
                        } else if x < 0.0 {
                            3
                        } else {
                            8
                        };
                        b >> class & 1 != 0
                    } else {
                        let unord = x.is_nan() || y.is_nan();
                        match op {
                            "f" => false,
                            "lt" => x < y,
                            "eq" => x == y,
                            "le" => x <= y,
                            "gt" => x > y,
                            "lg" => !unord && x != y,
                            "ge" => x >= y,
                            "o" => !unord,
                            "u" => unord,
                            "nge" => !(x >= y),
                            "nlg" => unord || x == y,
                            "ngt" => !(x > y),
                            "nle" => !(x <= y),
                            "neq" => x != y,
                            "nlt" => !(x < y),
                            "tru" => true,
                            _ => return Err(name.to_string()),
                        }
                    }
                }
                "u32" | "i32" => {
                    let (x, y) = if ty == "i32" {
                        (i64::from(a as i32), i64::from(b as i32))
                    } else {
                        (i64::from(a), i64::from(b))
                    };
                    match op {
                        "f" => false,
                        "lt" => x < y,
                        "eq" => x == y,
                        "le" => x <= y,
                        "gt" => x > y,
                        "ne" | "lg" => x != y,
                        "ge" => x >= y,
                        "t" => true,
                        _ => return Err(name.to_string()),
                    }
                }
                _ => return Err(name.to_string()),
            };
            if r {
                m |= 1 << l;
            }
        }
        if cmpx {
            w.set_exec(m);
            return Ok(());
        }
        match v.dst {
            Some(Operand::Scalar { code, .. }) => {
                w.set_mask(usize::from(code), m);
                Ok(())
            }
            _ => Err("a compare's destination".into()),
        }
    }

    fn ds(&self, w: &mut Wave, lds: &mut [u32], name: &str, fields: &Fields) -> R<()> {
        let Fields::Ds {
            dst,
            addr,
            data,
            offset0,
            offset1,
            gds,
        } = fields
        else {
            unreachable!()
        };
        if *gds {
            return Err("GDS".into());
        }
        let exec = w.exec();
        let n = lds.len() as u32;
        let vreg = |op: &Operand| match op {
            Operand::Vector { reg, .. } => Ok(usize::from(*reg)),
            _ => Err("an LDS operand".to_string()),
        };
        let addr = vreg(addr.as_ref().ok_or("an LDS address")?)?;
        let single = u32::from(*offset0) | u32::from(*offset1) << 8;
        let (o0, o1) = (u32::from(*offset0), u32::from(*offset1));
        for l in 0..w.lanes {
            if exec >> l & 1 == 0 {
                continue;
            }
            let a = w.v[addr][l];
            let get = |at: u32| -> u32 { if at / 4 < n { lds[(at / 4) as usize] } else { 0 } };
            let d = |i: usize| -> R<u32> { Ok(w.v[vreg(&data[i])?][l]) };
            match name {
                "ds_write_b32" => {
                    let at = a.wrapping_add(single);
                    if at / 4 < n {
                        lds[(at / 4) as usize] = d(0)?;
                    }
                }
                "ds_write2_b32" | "ds_write2st64_b32" => {
                    let unit = if name == "ds_write2_b32" { 4 } else { 256 };
                    let (x, y) = (d(0)?, d(1)?);
                    for (o, v) in [(o0, x), (o1, y)] {
                        let at = a.wrapping_add(o * unit);
                        if at / 4 < n {
                            lds[(at / 4) as usize] = v;
                        }
                    }
                }
                "ds_read_b32" => {
                    let r = get(a.wrapping_add(single));
                    let dreg = vreg(dst.as_ref().ok_or("ds_read's destination")?)?;
                    w.v[dreg][l] = r;
                }
                "ds_read2_b32" | "ds_read2st64_b32" => {
                    let unit = if name == "ds_read2_b32" { 4 } else { 256 };
                    let x = get(a.wrapping_add(o0 * unit));
                    let y = get(a.wrapping_add(o1 * unit));
                    let dreg = vreg(dst.as_ref().ok_or("ds_read2's destination")?)?;
                    w.v[dreg][l] = x;
                    w.v[dreg + 1][l] = y;
                }
                "ds_min_u32" | "ds_max_u32" | "ds_add_u32" | "ds_add_rtn_u32" | "ds_min_rtn_u32" | "ds_max_rtn_u32"
                | "ds_cmpst_rtn_b32" | "ds_cmpst_b32" => {
                    let at = a.wrapping_add(single);
                    let old = get(at);
                    let new = match name {
                        "ds_min_u32" | "ds_min_rtn_u32" => old.min(d(0)?),
                        "ds_max_u32" | "ds_max_rtn_u32" => old.max(d(0)?),
                        "ds_add_u32" | "ds_add_rtn_u32" => old.wrapping_add(d(0)?),
                        // DS_CMPST: data0 is the compare value, data1 the new one
                        _ => {
                            if old == d(0)? { d(1)? } else { old }
                        }
                    };
                    if at / 4 < n {
                        lds[(at / 4) as usize] = new;
                    }
                    if name.contains("_rtn") {
                        let dreg = vreg(dst.as_ref().ok_or("an LDS atomic's destination")?)?;
                        w.v[dreg][l] = old;
                    }
                }
                _ => return Err(name.to_string()),
            }
        }
        Ok(())
    }

    fn buffer(&self, w: &mut Wave, env: &mut Env, name: &str, fields: &Fields) -> R<()> {
        let Fields::Buffer {
            data,
            addr,
            rsrc,
            soffset,
            offset,
            offen,
            idxen,
            format,
            lds,
            tfe,
            cache,
        } = fields
        else {
            unreachable!()
        };
        if *lds || *tfe || format.is_some() {
            return Err(format!("{name} with lds, tfe or a format"));
        }
        let Operand::Scalar { code, .. } = rsrc else {
            return Err("a buffer descriptor".into());
        };
        let words: Vec<u32> = (0..4).map(|i| w.s[usize::from(*code) + i]).collect();
        let slot = slot_of(&words)?;
        // (a slot past the heap reads as an empty one)
        let res = env.heap.get(slot).unwrap_or(&Res::None);
        if matches!(res, Res::None) && w.exec() != 0 {
            let want = Want::Buffer {
                typed: name.contains("format"),
                indexed: *idxen,
            };
            self.wants.borrow_mut().entry(slot).or_insert(want);
        }
        let Operand::Vector { reg: a, .. } = addr else {
            return Err("a buffer address".into());
        };
        let Some(Operand::Vector { reg: d, .. }) = data else {
            return Err("buffer data".into());
        };
        let (a, d) = (usize::from(*a), usize::from(*d));
        if matches!(name, "buffer_atomic_add" | "buffer_store_format_xyzw") {
            // (`water_tiles_tests.rs`): a counter's add, the old value returned with `glc`, lane
            // after lane; a typed store of four channels by index. Out of range: dropped (0).
            let so = self.read(w, soffset, 0)?;
            let exec = w.exec();
            for l in 0..w.lanes {
                if exec >> l & 1 == 0 {
                    continue;
                }
                let index = if *idxen { w.v[a][l] } else { 0 };
                let voff = if *offen { w.v[a + usize::from(*idxen)][l] } else { 0 };
                let off = u32::from(*offset).wrapping_add(so).wrapping_add(voff);
                match (name, env.heap.get_mut(slot)) {
                    (_, Some(Res::None) | None) => {
                        if name == "buffer_atomic_add" && cache.glc {
                            w.v[d][l] = 0;
                        }
                    }
                    ("buffer_atomic_add", Some(Res::Raw(b))) if !*idxen && off % 4 == 0 => {
                        let old = b.get((off / 4) as usize).copied().unwrap_or(0);
                        if let Some(x) = b.get_mut((off / 4) as usize) {
                            *x = old.wrapping_add(w.v[d][l]);
                        }
                        if cache.glc {
                            w.v[d][l] = old;
                        }
                    }
                    ("buffer_store_format_xyzw", Some(Res::Typed(e))) if off == 0 => {
                        if let Some(el) = e.get_mut(index as usize) {
                            *el = std::array::from_fn(|k| w.v[d + k][l]);
                        }
                    }
                    (_, Some(res)) => return Err(format!("{name} of slot {slot} ({})", kind_name(res))),
                }
            }
            return Ok(());
        }
        let count = match name {
            "buffer_load_dword" | "buffer_load_format_x" => 1,
            "buffer_load_dwordx2" | "buffer_load_format_xy" => 2,
            "buffer_load_dwordx3" | "buffer_load_format_xyz" => 3,
            "buffer_load_dwordx4" | "buffer_load_format_xyzw" => 4,
            _ => return Err(name.to_string()),
        };
        let so = self.read(w, soffset, 0)?;
        let exec = w.exec();
        for l in 0..w.lanes {
            if exec >> l & 1 == 0 {
                continue;
            }
            let index = if *idxen { w.v[a][l] } else { 0 };
            let voff = if *offen { w.v[a + usize::from(*idxen)][l] } else { 0 };
            let off = u32::from(*offset).wrapping_add(so).wrapping_add(voff);
            let mut out = [0u32; 4];
            match res {
                Res::Typed(e) if name.contains("format") => {
                    if off != 0 {
                        return Err("a typed load at an offset".into());
                    }
                    if let Some(el) = e.get(index as usize) {
                        out = *el;
                    }
                }
                Res::Raw(b) if !*idxen && !name.contains("format") => {
                    for (k, o) in out.iter_mut().enumerate().take(count) {
                        let at = off.wrapping_add(4 * k as u32);
                        *o = if at % 4 == 0 { b.get((at / 4) as usize).copied().unwrap_or(0) } else { 0 };
                    }
                }
                Res::Structured { stride, data: b } if !name.contains("format") => {
                    // by index (the element's bytes), or as bytes
                    let (index, stride) = if *idxen { (index, *stride) } else { (0, 0) };
                    for (k, o) in out.iter_mut().enumerate().take(count) {
                        let at = index.wrapping_mul(stride).wrapping_add(off).wrapping_add(4 * k as u32);
                        *o = b.get((at / 4) as usize).copied().unwrap_or(0);
                    }
                }
                Res::None => {}
                _ => return Err(format!("{name} of slot {slot} ({})", kind_name(res))),
            }
            for k in 0..count {
                w.v[d + k][l] = out[k];
            }
        }
        Ok(())
    }

    fn image(&self, w: &mut Wave, env: &mut Env, name: &str, fields: &Fields) -> R<()> {
        let Fields::Image {
            data,
            addr,
            rsrc,
            sampler,
            dmask,
            dim,
            a16,
            d16,
            tfe,
            lwe,
            ..
        } = fields
        else {
            unreachable!()
        };
        if *a16 || *d16 || *tfe || *lwe {
            return Err(format!("{name} with a16, d16, tfe or lwe"));
        }
        let Operand::Scalar { code, .. } = rsrc else {
            return Err("an image descriptor".into());
        };
        let words: Vec<u32> = (0..8).map(|i| w.s[usize::from(*code) + i]).collect();
        let slot = slot_of(&words)?;
        let samp = match sampler {
            Some(Operand::Scalar { code, .. }) => {
                let s: Vec<u32> = (0..4).map(|i| w.s[usize::from(*code) + i]).collect();
                Some(super::sampler::StaticSampler::from_words([s[0], s[1], s[2], s[3]]))
            }
            _ => None,
        };
        let Operand::Vector { reg: d, .. } = data else {
            return Err("image data".into());
        };
        let d = usize::from(*d);
        // the address VGPRs in order, one range or one each (NSA)
        let addr_regs: Vec<usize> = addr
            .iter()
            .flat_map(|op| match op {
                Operand::Vector { reg, dwords } => (0..usize::from(*dwords)).map(|k| usize::from(*reg) + k).collect(),
                _ => Vec::new(),
            })
            .collect();
        let exec = w.exec();
        let atomic_or = name == "image_atomic_or";
        let store = name == "image_store" || atomic_or;
        let gather = name.starts_with("image_gather4");
        let channels: Vec<usize> = (0..4).filter(|c| dmask >> c & 1 != 0).collect();
        let want = match dim {
            0 => Dim::D1,
            1 => Dim::D2,
            2 => Dim::D3,
            3 => Dim::Cube,
            5 => Dim::D2Array,
            _ => return Err(format!("image dimension {dim}")),
        };
        let Some(Res::Image(img)) = env.heap.get(slot) else {
            if matches!(env.heap.get(slot), Some(Res::None) | None) {
                if exec != 0 {
                    self.wants.borrow_mut().entry(slot).or_insert(Want::Image { dim: want, store });
                }
                // a null view reads 0 and keeps nothing
                for l in 0..w.lanes {
                    if exec >> l & 1 != 0 && !store {
                        let n = if gather { 4 } else { channels.len().max(1) };
                        for k in 0..n {
                            w.v[d + k][l] = 0;
                        }
                    }
                }
                return Ok(());
            }
            return Err(format!("{name} of slot {slot}, which is no texture"));
        };
        if img.dim != want {
            return Err(format!("{name} of slot {slot} as {want:?}, a {:?}", img.dim));
        }
        if atomic_or {
            // (`water_tiles_tests.rs`): channel 0's bits, lane after lane, the old ones with `glc`
            let glc = matches!(fields, Fields::Image { cache, .. } if cache.glc);
            let Some(Res::Image(img)) = env.heap.get_mut(slot) else { unreachable!() };
            for l in 0..w.lanes {
                if exec >> l & 1 == 0 {
                    continue;
                }
                let av = |k: usize| addr_regs.get(k).map(|&r| w.v[r][l]).unwrap_or(0);
                let (x, y, z) = match want {
                    Dim::D1 => (av(0), 0, 0),
                    Dim::D2 => (av(0), av(1), 0),
                    _ => (av(0), av(1), av(2)),
                };
                let at = img.at(i64::from(x as i32), i64::from(y as i32), i64::from(z as i32));
                let old = at.map_or(0, |at| img.texels[at][0].to_bits());
                if let Some(at) = at {
                    img.texels[at][0] = f32::from_bits(old | w.v[d][l]);
                }
                if glc {
                    w.v[d][l] = old;
                }
            }
            return Ok(());
        }
        let mut writes: Vec<(usize, [f32; 4])> = Vec::new();
        for l in 0..w.lanes {
            if exec >> l & 1 == 0 {
                continue;
            }
            let av = |k: usize| addr_regs.get(k).map(|&r| w.v[r][l]).unwrap_or(0);
            match name {
                "image_load" | "image_store" => {
                    let (x, y, z) = match want {
                        Dim::D1 => (av(0), 0, 0),
                        Dim::D2 => (av(0), av(1), 0),
                        _ => (av(0), av(1), av(2)),
                    };
                    let at = img.at(i64::from(x as i32), i64::from(y as i32), i64::from(z as i32));
                    if store {
                        if let Some(at) = at {
                            let mut t = img.texels[at];
                            for (k, &c) in channels.iter().enumerate() {
                                t[c] = f32::from_bits(w.v[d + k][l]);
                            }
                            writes.push((at, t));
                        }
                    } else {
                        let t = at.map_or([0.0; 4], |at| img.texels[at]);
                        for (k, &c) in channels.iter().enumerate() {
                            w.v[d + k][l] = t[c].to_bits();
                        }
                    }
                }
                _ => {
                    let samp = samp.ok_or("a sample without a sampler")?;
                    let fa = |k: usize| f32::from_bits(av(k));
                    let mut k = 0;
                    let reference = if name.contains("_c") {
                        k += 1;
                        Some(fa(0))
                    } else {
                        None
                    };
                    let coords = match want {
                        // (a 1-D texture is one row: its texel centre)
                        Dim::D1 => [fa(k), 0.5, 0.0],
                        Dim::D2 => [fa(k), fa(k + 1), 0.0],
                        _ => [fa(k), fa(k + 1), fa(k + 2)],
                    };
                    let t = sample(img, &samp, coords, reference, gather.then(|| channels.first().copied().unwrap_or(0)))?;
                    if gather {
                        for (k, x) in t.iter().enumerate() {
                            w.v[d + k][l] = x.to_bits();
                        }
                    } else {
                        for (k, &c) in channels.iter().enumerate() {
                            w.v[d + k][l] = t[c].to_bits();
                        }
                    }
                }
            }
        }
        if !writes.is_empty() {
            let Some(Res::Image(img)) = env.heap.get_mut(slot) else { unreachable!() };
            for (at, t) in writes {
                img.texels[at] = t;
            }
        }
        Ok(())
    }
}

fn kind_name(r: &Res) -> &'static str {
    match r {
        Res::None => "nothing",
        Res::Raw(_) => "raw",
        Res::Structured { .. } => "structured",
        Res::Typed(_) => "typed",
        Res::Cbv(_) => "a constant buffer",
        Res::Image(_) => "a texture",
    }
}

/// The slot a descriptor's words name.
fn slot_of(words: &[u32]) -> R<usize> {
    if words[1] & 0xFFFF_0000 != TAG {
        return Err(format!("a descriptor the model did not give: {words:x?}"));
    }
    Ok((words[1] & 0xFFFF) as usize)
}

/// A texel coordinate along an axis of `n` texels by address mode `mode` (D3D's numbers);
/// `None` for the border.
fn address(i: i64, n: i64, mode: u32) -> Option<i64> {
    match mode {
        1 => Some(i.rem_euclid(n)),
        2 => {
            let p = i.rem_euclid(2 * n);
            Some(if p < n { p } else { 2 * n - 1 - p })
        }
        3 => Some(i.clamp(0, n - 1)),
        4 => (0..n).contains(&i).then_some(i),
        5 => {
            let m = if i < 0 { -1 - i } else { i };
            Some(m.min(n - 1))
        }
        _ => Some(i.clamp(0, n - 1)),
    }
}

/// A sample (or a gather of `gather`'s channel) of level 0 at `coords` (normalized; the
/// array layer unnormalized), compared with `reference` when given.
fn sample(
    img: &Image,
    s: &super::sampler::StaticSampler,
    coords: [f32; 3],
    reference: Option<f32>,
    gather: Option<usize>,
) -> R<[f32; 4]> {
    let border = match s.border {
        1 => [0.0, 0.0, 0.0, 1.0],
        2 => [1.0; 4],
        _ => [0.0; 4],
    };
    let [w, h, depth] = img.size.map(i64::from);
    // a NaN coordinate samples as 0 (D3D's conversion to fixed point; the host's)
    let mut coords = coords.map(|c| if c.is_nan() { 0.0 } else { c });
    let (layer, layers3d) = match img.dim {
        Dim::D1 | Dim::D2 => (0, false),
        Dim::D2Array => ((coords[2].round_ties_even() as i64).clamp(0, depth - 1), false),
        Dim::D3 => (0, true),
        Dim::Cube => {
            // the console's cube coordinates: s and t from 1 to 2 on face `z` (the compiler's
            // `v_cube*` projection); a face's edge is clamped (no filtering across faces)
            let face = (coords[2].round_ties_even() as i64).clamp(0, 5);
            coords = [coords[0] - 1.0, coords[1] - 1.0, 0.0];
            (face, false)
        }
    };
    let cube = img.dim == Dim::Cube;
    let fetch = |x: i64, y: i64, z: i64| -> [f32; 4] {
        let (mx, my) = if cube { (3, 3) } else { (s.address[0], s.address[1]) };
        let (Some(x), Some(y)) = (address(x, w, mx), address(y, h, my)) else {
            return border;
        };
        let z = if layers3d {
            match address(z, depth, s.address[2]) {
                Some(z) => z,
                None => return border,
            }
        } else {
            layer
        };
        let t = img.texels[img.at(x, y, z).expect("addressed")];
        match reference {
            Some(r) => {
                let pass = compare(s.comparison, r, t[0]);
                [if pass { 1.0 } else { 0.0 }; 4]
            }
            None => t,
        }
    };
    let (x, y, z) = (coords[0] * w as f32, coords[1] * h as f32, coords[2] * depth as f32);
    if let Some(c) = gather {
        let (x, y) = (x - 0.5, y - 0.5);
        let (i, j) = (x.floor() as i64, y.floor() as i64);
        return Ok([
            fetch(i, j + 1, 0)[c],
            fetch(i + 1, j + 1, 0)[c],
            fetch(i + 1, j, 0)[c],
            fetch(i, j, 0)[c],
        ]);
    }
    // the magnification filter (level 0, no minification here)
    let linear = s.filter & 0x4 != 0 || s.filter & 0x40 != 0;
    if !linear {
        return Ok(fetch(x.floor() as i64, y.floor() as i64, z.floor() as i64));
    }
    let (x, y, z) = (x - 0.5, y - 0.5, z - 0.5);
    // texel positions in fixed point, 8 bits below the texel (as filtering hardware takes them)
    let fixed = |t: f32| (t * 256.0).round() / 256.0;
    let (x, y, z) = (fixed(x), fixed(y), fixed(z));
    let (i, j, k) = (x.floor() as i64, y.floor() as i64, z.floor() as i64);
    let (a, b, c) = (x - x.floor(), y - y.floor(), z - z.floor());
    let lerp = |p: [f32; 4], q: [f32; 4], t: f32| std::array::from_fn(|n| p[n] + (q[n] - p[n]) * t);
    let plane = |k: i64| {
        let top = lerp(fetch(i, j, k), fetch(i + 1, j, k), a);
        let bottom = lerp(fetch(i, j + 1, k), fetch(i + 1, j + 1, k), a);
        lerp(top, bottom, b)
    };
    Ok(if layers3d { lerp(plane(k), plane(k + 1), c) } else { plane(0) })
}

/// D3D comparison function `func` (1 never .. 8 always) of the reference and the texel.
fn compare(func: u32, r: f32, t: f32) -> bool {
    match func {
        1 => false,
        2 => r < t,
        3 => r == t,
        4 => r <= t,
        5 => r > t,
        6 => r != t,
        7 => r >= t,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_round_to_nearest_even() {
        for (x, h) in [
            (1.0f32, 0x3C00),
            (65504.0, 0x7BFF),
            (65520.0, 0x7C00),
            (-2.0, 0xC000),
            (5.960_464_5e-8, 0x0001),
            (1.0 + 1.0 / 2048.0, 0x3C00),
            (1.0 + 3.0 / 2048.0, 0x3C02),
        ] {
            assert_eq!(f16_bits(x), h, "{x}");
            if h & 0x7C00 != 0x7C00 {
                assert_eq!(f16_bits(f16_to_f32(h)), h);
            }
        }
    }

    /// A wave of 64 lanes with some lanes on in each half: each takes its rank among them
    /// (`v_mbcnt_*` of EXEC), a slot from the back (`v_xad_u32`) and the counter's old value
    /// (`buffer_atomic_add ... glc`), stores the three (`buffer_store_format_xyzw`) and ORs its
    /// thread number into one texel (`image_atomic_or`).
    #[test]
    fn a_wave_takes_slots_lane_after_lane() {
        let words: [u32; 15] = [
            0xBEFE_0404, // s_mov_b64 exec, s[4:5]
            0xD765_0006, 0x0001_007E, // v_mbcnt_lo_u32_b32 v6, exec_lo, 0
            0xD766_0005, 0x0002_0C7F, // v_mbcnt_hi_u32_b32 v5, exec_hi, v6
            0xD745_0007, 0x0009_8305, // v_xad_u32 v7, v5, -1, s2
            0x7E10_0281, // v_mov_b32 v8, 1
            0xE0C8_4000, 0x8004_0800, // buffer_atomic_add v8, v0, s[16:19], 0 glc
            0xE01C_2000, 0x8005_0507, // buffer_store_format_xyzw v[5:8], v7, s[20:23], 0 idxen
            0xF064_1108, 0x0002_000A, // image_atomic_or v0, v[10:11], s[8:15] dim:2D
            0xBF81_0000, // s_endpgm
        ];
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let native = NativeProgram {
            stage: crate::native::HwStage::Cs,
            wave64: true,
            vgprs: 16,
            layout: Vec::new(),
            used: Vec::new(),
            // 24 user SGPRs, the thread's x in v0
            io: StageIo::Cs(crate::native::ComputeIo { rsrc2: 24 << 1, threads: [64, 1, 1] }),
            code,
        };
        let mut model = Model::new(&native).unwrap();
        let texts: Vec<String> = model.insts.iter().map(|i| i.text(true)).collect();
        assert!(texts[1].starts_with("v_mbcnt_lo_u32_b32 v6, exec_lo") && texts[3].starts_with("v_xad_u32 v7"), "{texts:?}");
        assert!(texts[5].starts_with("buffer_atomic_add v8") && texts[7].starts_with("image_atomic_or v0"), "{texts:?}");
        let on: u64 = 0x8000_0F00_0000_00F1;
        let n = 40u32;
        let mut user = vec![0u32; 24];
        user[2] = n;
        (user[4], user[5]) = (on as u32, (on >> 32) as u32);
        user[8..16].copy_from_slice(&descriptor(0));
        user[16..20].copy_from_slice(&descriptor(1)[..4]);
        user[20..24].copy_from_slice(&descriptor(2)[..4]);
        let mut env = Env {
            user,
            heap: vec![Res::Image(Image::new(Dim::D2, [2, 2, 1])), Res::Raw(vec![5, 0]), Res::Typed(vec![[0; 4]; n as usize])],
            groups: [1, 1, 1],
        };
        model.run(&mut env).unwrap();
        let Res::Raw(counter) = &env.heap[1] else { unreachable!() };
        assert_eq!(counter, &[5 + on.count_ones(), 0]);
        let Res::Typed(slots) = &env.heap[2] else { unreachable!() };
        let lanes: Vec<u32> = (0..64).filter(|l| on >> l & 1 != 0).collect();
        for (rank, &l) in lanes.iter().enumerate() {
            let rank = rank as u32;
            let low = (on & ((1u64 << l) - 1) & 0xFFFF_FFFF).count_ones();
            assert_eq!(slots[(n - 1 - rank) as usize], [rank, low, n - 1 - rank, 5 + rank], "lane {l}");
        }
        assert_eq!(slots.iter().filter(|s| **s != [0; 4]).count(), lanes.len());
        let Res::Image(img) = &env.heap[0] else { unreachable!() };
        assert_eq!(img.texels[0][0].to_bits(), lanes.iter().fold(0, |m, l| m | l));
        assert_eq!(img.texels[1][0].to_bits(), 0);
    }

    #[test]
    fn non_ieee_minimum_and_maximum() {
        assert_eq!(fmin(f32::NAN, 1.0), 1.0);
        assert_eq!(fmax(2.0, f32::NAN), 2.0);
        assert!(fmin(-0.0, 0.0).is_sign_negative());
        assert!(fmax(-0.0, 0.0).is_sign_positive());
    }
}
