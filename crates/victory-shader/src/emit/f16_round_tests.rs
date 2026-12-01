//! The 16-bit float results of the translation on the host GPU, against an exact CPU
//! reference of IEEE 754 rounding: to nearest, ties to even, the console's rounding by default
//! (the records' `FLOAT_MODE` 0xC0, `native.rs`; 16-bit denormals kept), and toward zero
//! where the program sets MODE bits 2-3 to 3 first, as 3,501 of the title's pixel programs do
//! ([`super::round16`]). Each thread of one synthetic program reads eight dwords and computes,
//! from the low halves `a`, `b`, `c` of the first three (and the high halves for the packed
//! forms), the f32 `f` of the fourth and the f32s `x`, `y`, `z` of the next three:
//!
//! | output | instruction |
//! |---|---|
//! | 0 | `v_cvt_f16_f32 f` |
//! | 1 | `v_add_f16 a, b` |
//! | 2 | `v_sub_f16 a, b` |
//! | 3 | `v_mul_f16 a, b` |
//! | 4 | `v_fma_f16 a, b, c` |
//! | 5 | `v_pk_add_f16` (both halves) |
//! | 6 | `v_pk_mul_f16` (both halves) |
//! | 7 | `v_pk_fma_f16` (both halves) |
//! | 8 | `v_fma_mixlo_f16 a, b, c` (f16 sources) |
//! | 9 | `v_cvt_f16_u16 a` |
//! | 10 | `v_fmac_f16 c += a * b` |
//! | 11 | `v_cvt_f16_i16 a` |
//! | 12 | `v_fma_mixlo_f16 x, y, z` (f32 sources, as most of the title's) |
//! | 13 | `v_fma_mixlo_f16 x, y, 0` |
//!
//! The sample: every f16 value, the f32 midpoints between neighbours (the ties) and the
//! floats one f32 step either side of them, signed zeros, denormals, infinities, NaNs,
//! overflow past 65504, and 16.8 million pseudo-random inputs (the f32 sources of the mixed
//! forms between 2^-20 and 2^10, where the reference's fixed point is exact). Ignored: about a
//! minute on the card (`cargo test -- --ignored f16_round`).

use std::cell::Cell;

use super::host::{Dispatch, Host, Root, Stride, View};
use super::{HostShader, lower};
use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};

const GROUP: u32 = 256;
const IN: usize = 8;
const OUT: usize = 16;
/// The results compared (the rest are zeros).
const USED: usize = 14;

const fn vop1(op: u32, vdst: u32, src0: u32) -> u32 {
    0x7E00_0000 | vdst << 17 | op << 9 | src0
}
const fn vop2(op: u32, vdst: u32, src0: u32, vsrc1: u32) -> u32 {
    op << 25 | vdst << 17 | vsrc1 << 9 | src0
}
const fn vop3(op: u32, vdst: u32, s0: u32, s1: u32, s2: u32) -> [u32; 2] {
    [0xD400_0000 | op << 16 | vdst, s0 | s1 << 9 | s2 << 18]
}
/// VOP3P with `opsel` 0 and `opsel_hi` `hi` (the packed forms: 7, high halves for the high
/// result; the mixed forms: which sources are f16).
const fn vop3p(op: u32, vdst: u32, s0: u32, s1: u32, s2: u32, hi: u32) -> [u32; 2] {
    [0xCC00_0000 | op << 16 | (hi >> 2 & 1) << 14 | vdst, (hi & 3) << 27 | s0 | s1 << 9 | s2 << 18]
}
const V: u32 = 256;

/// The program; with `toward_zero`, `s_setreg_imm32_b32 hwreg(HW_REG_MODE, 2, 2), 3` first.
fn program(toward_zero: bool) -> Vec<u32> {
    let mut w = Vec::new();
    if toward_zero {
        w.extend([0xBA80_0881, 3]);
    }
    w.extend([
        0xBE87_0305, // s_mov_b32 s7, s5 (the group id)
        0xBE85_0380, // s_mov_b32 s5, 0
        0xF408_0202,
        0xFA00_0000, // s_load_dwordx4 s[8:11], s[4:5], 0x0 (the inputs)
        0xF408_0302,
        0xFA00_0020, // s_load_dwordx4 s[12:15], s[4:5], 0x20 (the results)
        0x8F07_8807, // s_lshl_b32 s7, s7, 8
        vop2(0x25, 20, 7, 0),     // v_add_nc_u32 v20, s7, v0: the thread's index
        vop2(0x1A, 21, 0x85, 20), // v_lshlrev_b32 v21, 5, v20: 32 bytes in
        vop2(0x1A, 30, 0x86, 20), // v_lshlrev_b32 v30, 6, v20: 64 bytes out
        0xBF8C_0000,              // s_waitcnt 0
        0xE038_1000,
        0x8002_0115, // buffer_load_dwordx4 v[1:4], v21, s[8:11], 0 offen
        0xE038_1010,
        0x8002_0515, // buffer_load_dwordx4 v[5:8], v21, s[8:11], 0 offen offset:16
        0xBF8C_0000,
    ]);
    w.push(vop1(0x0A, 10, V + 4)); // v_cvt_f16_f32 v10, v4
    w.push(vop2(0x32, 11, V + 1, 2)); // v_add_f16 v11, v1, v2
    w.push(vop2(0x33, 12, V + 1, 2)); // v_sub_f16 v12, v1, v2
    w.push(vop2(0x35, 13, V + 1, 2)); // v_mul_f16 v13, v1, v2
    w.extend(vop3(0x34B, 14, V + 1, V + 2, V + 3)); // v_fma_f16 v14, v1, v2, v3
    w.extend(vop3p(0x0F, 15, V + 1, V + 2, 0, 7)); // v_pk_add_f16 v15, v1, v2
    w.extend(vop3p(0x10, 16, V + 1, V + 2, 0, 7)); // v_pk_mul_f16 v16, v1, v2
    w.extend(vop3p(0x0E, 17, V + 1, V + 2, V + 3, 7)); // v_pk_fma_f16 v17, v1, v2, v3
    for r in [18, 22, 23, 24, 25] {
        w.push(vop1(0x01, r, 0x80)); // v_mov_b32 vr, 0
    }
    w.extend(vop3p(0x21, 18, V + 1, V + 2, V + 3, 7)); // v_fma_mixlo_f16 v18, v1, v2, v3
    w.push(vop1(0x50, 19, V + 1)); // v_cvt_f16_u16 v19, v1
    w.push(vop1(0x01, 20, V + 3)); // v_mov_b32 v20, v3
    w.push(vop2(0x36, 20, V + 1, 2)); // v_fmac_f16 v20, v1, v2
    w.push(vop1(0x51, 21, V + 1)); // v_cvt_f16_i16 v21, v1
    w.extend(vop3p(0x21, 22, V + 5, V + 6, V + 7, 0)); // v_fma_mixlo_f16 v22, v5, v6, v7
    w.extend(vop3p(0x21, 23, V + 5, V + 6, 0x80, 0)); // v_fma_mixlo_f16 v23, v5, v6, 0
    w.extend([
        0xE078_1000,
        0x8003_0A1E, // buffer_store_dwordx4 v[10:13], v30, s[12:15], 0 offen
        0xE078_1010,
        0x8003_0E1E, // ... v[14:17] offset:16
        0xE078_1020,
        0x8003_121E, // ... v[18:21] offset:32
        0xE078_1030,
        0x8003_161E, // ... v[22:25] offset:48
        0xBF81_0000, // s_endpgm
    ]);
    w
}

fn native(words: &[u32]) -> NativeProgram {
    let table = |kind, at| UsedResource {
        kind,
        root: RootType::Table,
        table_offset_dwords: at,
        lower_bound: 0,
        stride: 4,
        dwords: 4,
        user_data: 4,
        slot: 1,
    };
    NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 32,
        layout: vec![
            RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
            RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
        ],
        used: vec![table(ResourceType::Srv, 0), table(ResourceType::Uav, 8)],
        io: StageIo::Cs(ComputeIo {
            // 5 user SGPRs, then the group id in x (TGID_X_EN)
            rsrc2: 5 << 1 | 1 << 7,
            threads: [GROUP, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// The program translated with [`lower::TEST_F16_NEAREST`] at `nearest`.
fn shader(nearest: bool, toward_zero: bool) -> HostShader {
    let was = lower::TEST_F16_NEAREST.replace(Some(nearest));
    let built = super::intersect_tests::build_compute_shader(&native(&program(toward_zero)));
    lower::TEST_F16_NEAREST.set(was);
    built.expect("lower").0
}

// --- The reference ---------------------------------------------------------------------

thread_local! {
    /// The reference rounds toward zero (MODE bits 2-3 = 3) instead of to nearest.
    static TOWARD_ZERO: Cell<bool> = const { Cell::new(false) };
}

/// `(-1)^neg * m * 2^e` rounded to an f16: to nearest, ties to even, past the largest finite
/// half to infinity as IEEE rounds (from 65520 on); or, with [`TOWARD_ZERO`], toward zero
/// (never past 65504).
fn round(neg: bool, m: u128, e: i32) -> u16 {
    let rtz = TOWARD_ZERO.get();
    let sign = if neg { 0x8000 } else { 0 };
    let huge = sign | if rtz { 0x7BFF } else { 0x7C00 };
    if m == 0 {
        return sign;
    }
    let bits = 128 - m.leading_zeros() as i32;
    let top = e + bits - 1; // the value is in [2^top, 2^(top+1))
    if top > 16 {
        return huge;
    }
    // the quantum of the result's binade (denormals: 2^-24)
    let mut q = (top - 10).max(-24);
    let shift = e - q;
    let mut n: u128 = if shift >= 0 {
        m << shift
    } else {
        let s = (-shift) as u32;
        if s > bits as u32 + 1 {
            0
        } else {
            let whole = if s >= 128 { 0 } else { m >> s };
            let rest = if s >= 128 { m } else { m & ((1u128 << s) - 1) };
            let half = 1u128 << (s - 1);
            if !rtz && (rest > half || rest == half && whole & 1 == 1) { whole + 1 } else { whole }
        }
    };
    if q > -24 || n >= 1 << 10 {
        // normal (a denormal that rounded up to 2^-14 is the smallest normal's code)
        if n == 1 << 11 {
            n >>= 1;
            q += 1;
        }
        if q == -24 {
            return sign | n as u16;
        }
        let field = q + 25;
        if field >= 31 {
            return huge;
        }
        return sign | (field as u16) << 10 | (n as u16 & 0x3FF);
    }
    sign | n as u16
}

/// An f16 as `(neg, m, e)`, exactly; `None` for infinities and NaN.
fn half_parts(h: u16) -> Option<(bool, u128, i32)> {
    let neg = h & 0x8000 != 0;
    let field = i32::from(h >> 10 & 0x1F);
    let frac = u128::from(h & 0x3FF);
    match field {
        31 => None,
        0 => Some((neg, frac, -24)),
        _ => Some((neg, frac | 0x400, field - 25)),
    }
}

fn half_f64(h: u16) -> f64 {
    match half_parts(h) {
        Some((neg, m, e)) => {
            let x = m as f64 * 2f64.powi(e);
            if neg { -x } else { x }
        }
        None if h & 0x3FF == 0 => {
            if h & 0x8000 != 0 { f64::NEG_INFINITY } else { f64::INFINITY }
        }
        None => f64::NAN,
    }
}

/// A special (infinite or NaN) f64 result as an f16.
fn special(x: f64) -> u16 {
    if x.is_nan() {
        0x7E00
    } else if x > 0.0 {
        0x7C00
    } else {
        0xFC00
    }
}

/// An exact value as one signed integer times 2^-`SCALE`: every product of two halves is a
/// multiple of 2^-48 and of two of the mixed forms' f32s (2^-20 and up, 24 bits) one of
/// 2^-86; the largest is below 2^106.
const SCALE: i32 = 86;

fn fixed(neg: bool, m: u128, e: i32) -> i128 {
    let v = (m << (e + SCALE)) as i128;
    if neg { -v } else { v }
}

fn from_fixed(v: i128, zero_neg: bool) -> u16 {
    if v == 0 {
        return if zero_neg { 0x8000 } else { 0 };
    }
    round(v < 0, v.unsigned_abs(), -SCALE)
}

/// One rounding of the exact `p * q + r` of exact parts.
fn fma_parts(pa: (bool, u128, i32), pb: (bool, u128, i32), pc: (bool, u128, i32)) -> u16 {
    let pneg = pa.0 != pb.0;
    let p = fixed(pneg, pa.1 * pb.1, pa.2 + pb.2);
    let r = fixed(pc.0, pc.1, pc.2);
    // an exact zero sum is -0 only when both terms are -0
    from_fixed(p + r, p == 0 && r == 0 && pneg && pc.0)
}

fn fma_ref(a: u16, b: u16, c: u16) -> u16 {
    let (Some(pa), Some(pb), Some(pc)) = (half_parts(a), half_parts(b), half_parts(c)) else {
        return special(half_f64(a).mul_add(half_f64(b), half_f64(c)));
    };
    fma_parts(pa, pb, pc)
}

/// An f32 of the mixed forms' range as exact parts (zero included).
fn float_parts(f: u32) -> (bool, u128, i32) {
    let field = (f >> 23 & 0xFF) as i32;
    assert!(field == 0 && f & 0x7F_FFFF == 0 || (107..=137).contains(&field), "{f:#x}");
    if field == 0 {
        return (f >> 31 != 0, 0, 0);
    }
    (f >> 31 != 0, u128::from(f & 0x7F_FFFF | 0x80_0000), field - 150)
}

fn mix_ref(x: u32, y: u32, z: u32) -> u16 {
    fma_parts(float_parts(x), float_parts(y), float_parts(z))
}

fn add_ref(a: u16, b: u16) -> u16 {
    let (Some(pa), Some(pb)) = (half_parts(a), half_parts(b)) else {
        return special(half_f64(a) + half_f64(b));
    };
    let (x, y) = (fixed(pa.0, pa.1, pa.2), fixed(pb.0, pb.1, pb.2));
    from_fixed(x + y, x == 0 && y == 0 && pa.0 && pb.0)
}

fn mul_ref(a: u16, b: u16) -> u16 {
    let (Some(pa), Some(pb)) = (half_parts(a), half_parts(b)) else {
        return special(half_f64(a) * half_f64(b));
    };
    let neg = pa.0 != pb.0;
    let m = pa.1 * pb.1;
    if m == 0 {
        return if neg { 0x8000 } else { 0 };
    }
    round(neg, m, pa.2 + pb.2)
}

/// `v_cvt_f16_f32`: f32 denormal sources are flushed (the 32-bit denormal mode 0 of
/// `FLOAT_MODE` 0xC0) and round to a signed zero either way.
fn cvt_ref(f: u32) -> u16 {
    let neg = f >> 31 != 0;
    let field = (f >> 23 & 0xFF) as i32;
    let frac = u128::from(f & 0x7F_FFFF);
    match field {
        0xFF if frac != 0 => 0x7E00,
        0xFF => {
            if neg { 0xFC00 } else { 0x7C00 }
        }
        0 => {
            if neg { 0x8000 } else { 0 }
        }
        _ => round(neg, frac | 0x80_0000, field - 150),
    }
}

fn int_ref(a: u16, signed: bool) -> u16 {
    let v = if signed { i32::from(a as i16) } else { i32::from(a) };
    if v == 0 {
        return 0;
    }
    round(v < 0, u128::from(v.unsigned_abs()), 0)
}

fn is_nan(h: u16) -> bool {
    h & 0x7C00 == 0x7C00 && h & 0x3FF != 0
}

/// The reference results of one thread's input dwords.
fn reference(d: &[u32; IN]) -> [u32; OUT] {
    let (a, b, c) = (d[0] as u16, d[1] as u16, d[2] as u16);
    let (ah, bh, ch) = ((d[0] >> 16) as u16, (d[1] >> 16) as u16, (d[2] >> 16) as u16);
    let pk = |lo: u16, hi: u16| u32::from(lo) | u32::from(hi) << 16;
    [
        u32::from(cvt_ref(d[3])),
        u32::from(add_ref(a, b)),
        u32::from(add_ref(a, b ^ 0x8000)),
        u32::from(mul_ref(a, b)),
        u32::from(fma_ref(a, b, c)),
        pk(add_ref(a, b), add_ref(ah, bh)),
        pk(mul_ref(a, b), mul_ref(ah, bh)),
        pk(fma_ref(a, b, c), fma_ref(ah, bh, ch)),
        u32::from(fma_ref(a, b, c)),
        u32::from(int_ref(a, false)),
        u32::from(fma_ref(a, b, c)),
        u32::from(int_ref(a, true)),
        u32::from(mix_ref(d[4], d[5], d[6])),
        u32::from(mix_ref(d[4], d[5], 0)),
        0,
        0,
    ]
}

/// Which halves of each result dword are compared (16-bit results leave or zero the high
/// half; only the low one is compared).
const MASKS: [u32; OUT] = [
    0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, !0, !0, !0, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF,
    0xFFFF, 0, 0,
];
const NAMES: [&str; USED] = [
    "v_cvt_f16_f32", "v_add_f16", "v_sub_f16", "v_mul_f16", "v_fma_f16", "v_pk_add_f16",
    "v_pk_mul_f16", "v_pk_fma_f16", "v_fma_mixlo_f16", "v_cvt_f16_u16", "v_fmac_f16",
    "v_cvt_f16_i16", "mixlo f32 x*y+z", "mixlo f32 x*y+0",
];

// --- The sample ------------------------------------------------------------------------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as u32
    }
}

/// A half that is often near another: random bits, or `near` a few steps off, or an
/// interesting constant.
fn half(r: &mut Rng, near: u16) -> u16 {
    const EDGES: [u16; 14] = [
        0x0000, 0x8000, 0x0001, 0x8001, 0x03FF, 0x0400, 0x7BFF, 0xFBFF, 0x7C00, 0xFC00, 0x7E00,
        0x3C00, 0xBC00, 0x3800,
    ];
    match r.next() % 8 {
        0 => EDGES[r.next() as usize % EDGES.len()],
        1 | 2 => near.wrapping_add((r.next() % 64) as u16).wrapping_sub(32) ^ (r.next() as u16 & 0x8000),
        3 => (r.next() as u16 & 0x83FF) | ((r.next() % 3) as u16) << 10, // denormals and the first binades
        _ => r.next() as u16,
    }
}

/// An f32 for the conversion: random bits, or a value in the f16 range with random low bits.
fn float(r: &mut Rng) -> u32 {
    match r.next() % 4 {
        0 => r.next(),
        _ => {
            // exponents from 2^-27 to 2^17
            let field = 100 + r.next() % 45;
            (r.next() & 0x807F_FFFF) | field << 23
        }
    }
}

/// An f32 source of the mixed forms: 2^-20 to 2^10, now and then with few mantissa bits
/// (products and sums that land on halves and their midpoints), or zero.
fn mix_float(r: &mut Rng) -> u32 {
    let field = 107 + r.next() % 31;
    let mut frac = r.next() & 0x7F_FFFF;
    match r.next() % 8 {
        0 => frac &= 0x7F_E000, // 10 bits: a half's
        1 => frac &= 0x7F_F000, // 11 bits: a midpoint's
        2 => frac &= 0x7F_0000,
        3 if r.next() % 8 == 0 => return r.next() & 0x8000_0000,
        _ => {}
    }
    (r.next() & 0x8000_0000) | field << 23 | frac
}

fn sample() -> Vec<[u32; IN]> {
    let mut cases = Vec::new();
    let mut r = Rng(0x5EED_F16);
    // Every half, and the ties above each and the floats one f32 step either side.
    for h in 0..=0xFFFFu32 {
        let x = h as u16;
        let lo = half_f64(x);
        let (a, b, c) = (h, h.rotate_left(7) & 0xFFFF, (h * 40503) & 0xFFFF);
        let mut push = |f: u32, r: &mut Rng| {
            cases.push([a | b << 16, b | c << 16, c | a << 16, f, mix_float(r), mix_float(r), mix_float(r), 0])
        };
        if lo.is_finite() {
            push((lo as f32).to_bits(), &mut r);
            let next = half_f64(((x & 0x7FFF) + 1) | (x & 0x8000));
            let next = if next.is_finite() { next } else { 65536.0f64.copysign(lo) };
            let mid = (lo + next) / 2.0; // exact in f32: 12 bits
            let m = (mid as f32).to_bits();
            push(m, &mut r);
            push(m + 1, &mut r);
            push(m - 1, &mut r);
        } else {
            push(0x7F80_0000 | (h & 0x3FF) << 13 | (h & 0x8000) << 16, &mut r);
        }
    }
    // Overflow and the ends.
    for f in [65504.0f32, 65519.99, 65520.0, 65536.0, 1e10, f32::MAX, 5.96e-8, 2.98e-8, 2.9802322e-8, 1e-30, 1e-40] {
        for s in [1.0f32, -1.0] {
            cases.push([0x3C00, 0x3C00, 0, (f * s).to_bits(), 0x3F80_0000, 0x3F80_0000, 0, 0]);
        }
    }
    while cases.len() < (1 << 24) + (1 << 20) {
        let a = r.next() as u16;
        let b = half(&mut r, a);
        let c = half(&mut r, a.wrapping_add(b));
        let ah = r.next() as u16;
        let bh = half(&mut r, ah);
        let ch = half(&mut r, ah);
        cases.push([
            u32::from(a) | u32::from(ah) << 16,
            u32::from(b) | u32::from(bh) << 16,
            u32::from(c) | u32::from(ch) << 16,
            float(&mut r),
            mix_float(&mut r),
            mix_float(&mut r),
            mix_float(&mut r),
            0,
        ]);
    }
    cases
}

// --- The run ---------------------------------------------------------------------------

/// Runs `shader` over `cases` on the hardware device: the results, or `None` without one.
fn on_the_card(shader: &HostShader, cases: &[[u32; IN]]) -> Option<Vec<[u32; OUT]>> {
    let host = Host::new(false).ok()?;
    let (root, pso) = host.compute_pipeline(shader).expect("compute_pipeline");
    let batch = (1usize << 21).min(cases.len());
    let mut out = Vec::with_capacity(cases.len());
    for chunk in cases.chunks(batch) {
        let groups = chunk.len().div_ceil(GROUP as usize);
        let mut data: Vec<u32> = chunk.iter().flatten().copied().collect();
        data.resize(groups * GROUP as usize * IN, 0);
        let ud = vec![0u32; shader.user_data_dwords().max(1) as usize];
        let got = host
            .dispatch(
                &root,
                &pso,
                &Dispatch {
                    roots: vec![(0, Root::Constants(ud))],
                    views: &[
                        View::Buffer { data: &data, stride: Stride::Raw },
                        View::RawUav((groups * GROUP as usize * OUT) as u32),
                    ],
                    samplers: &[],
                    groups: [groups as u32, 1, 1],
                },
            )
            .unwrap_or_else(|e| panic!("dispatch failed: {e}"));
        for t in 0..chunk.len() {
            let mut r = [0u32; OUT];
            r.copy_from_slice(&got[0][OUT * t..OUT * t + OUT]);
            out.push(r);
        }
    }
    Some(out)
}

fn same(want: u32, got: u32, mask: u32) -> bool {
    let halves = if mask == !0 { 2 } else { 1 };
    (0..halves).all(|k| {
        let (w, g) = ((want >> (16 * k)) as u16, (got >> (16 * k)) as u16);
        w == g || is_nan(w) && is_nan(g)
    })
}

/// Differences of `got` from the reference, by result: (count, of which toward zero, of
/// which away from it, the first).
fn compare(cases: &[[u32; IN]], got: &[[u32; OUT]]) -> Vec<(usize, usize, usize, Option<String>)> {
    let mut by = vec![(0usize, 0usize, 0usize, None); USED];
    for (d, g) in cases.iter().zip(got) {
        let want = reference(d);
        for k in 0..USED {
            let gk = g[k] & MASKS[k];
            if !same(want[k], gk, MASKS[k]) {
                let e = &mut by[k];
                e.0 += 1;
                // which way the first differing half lies (magnitudes: codes of one sign order)
                let halves = if MASKS[k] == !0 { 2 } else { 1 };
                for h in 0..halves {
                    let (w, x) = ((want[k] >> (16 * h)) as u16 & 0x7FFF, (gk >> (16 * h)) as u16 & 0x7FFF);
                    if w != x {
                        if x < w { e.1 += 1 } else { e.2 += 1 }
                        break;
                    }
                }
                if e.3.is_none() {
                    e.3 = Some(format!("inputs {d:08x?}: got {gk:#x}, want {:#x}", want[k]));
                }
            }
        }
    }
    by
}

#[test]
fn the_reference_rounds_as_ieee_does() {
    // 1 + 3/1024 + 2: 3 + 1.5 steps, up to the even 0x4202
    assert_eq!(add_ref(0x3C03, 0x4000), 0x4202);
    assert_eq!(add_ref(0x3C01, 0x4000), 0x4200); // a tie down to even
    assert_eq!(cvt_ref(65520.0f32.to_bits()), 0x7C00);
    assert_eq!(cvt_ref(65519.996f32.to_bits()), 0x7BFF);
    assert_eq!(cvt_ref(2.9802322e-8f32.to_bits()), 0); // half the smallest denormal: to even
    assert_eq!(cvt_ref(2.9802326e-8f32.to_bits()), 1);
    assert_eq!(cvt_ref((-1.0f32).to_bits()), 0xBC00);
    assert_eq!(cvt_ref(6.097555e-5f32.to_bits()), 0x03FF); // the largest denormal
    assert_eq!(mul_ref(0x0001, 0x3800), 0); // 2^-25: a tie to the even 0
    assert_eq!(mul_ref(0x0003, 0x3800), 2); // 1.5 steps: to 2
    assert_eq!(fma_ref(0x3C00, 0x3C00, 0xBC00), 0); // 1*1-1: +0
    assert_eq!(fma_ref(0x8000, 0x3C00, 0x8000), 0x8000); // -0 + -0
    assert_eq!(fma_ref(0x7BFF, 0x7BFF, 0xFBFF), 0x7C00); // past 65504 before the sum
    assert_eq!(int_ref(0xFFFF, true), 0xBC00);
    assert_eq!(int_ref(65535, false), 0x7C00); // 65535 > 65520
    assert_eq!(int_ref(2049, false), 0x6800); // a tie to even: 2048
    // 1 + 2^-11 (a midpoint) + 2^-20: up, which an f32 sum rounded again would not give
    assert_eq!(mix_ref(0x3F80_1000, 0x3F80_0000, 0x3580_0000), 0x3C01);
    TOWARD_ZERO.set(true);
    assert_eq!(cvt_ref(65520.0f32.to_bits()), 0x7BFF);
    assert_eq!(cvt_ref(1e10f32.to_bits()), 0x7BFF);
    assert_eq!(cvt_ref((-1.0009766f32).to_bits()), 0xBC01); // exact
    assert_eq!(cvt_ref((-1.0019531f32).to_bits()), 0xBC02); // exact
    assert_eq!(cvt_ref((-1.0019f32).to_bits()), 0xBC01);
    assert_eq!(add_ref(0x3C03, 0x4000), 0x4201);
    TOWARD_ZERO.set(false);
    // the reference against f64 arithmetic: no half is nearer to the exact sum or product
    let mut r = Rng(7);
    for _ in 0..200_000 {
        let (a, b) = (r.next() as u16, r.next() as u16);
        let (x, y) = (half_f64(a), half_f64(b));
        if !(x.is_finite() && y.is_finite()) {
            continue;
        }
        for (want, exact) in [(add_ref(a, b), x + y), (mul_ref(a, b), x * y)] {
            let back = half_f64(want);
            if want & 0x7C00 != 0x7C00 && exact != 0.0 {
                let up = half_f64(((want & 0x7FFF) + 1) | (want & 0x8000));
                let down = if want & 0x7FFF == 0 { back } else { half_f64(want - 1) };
                for n in [up, down] {
                    if n.is_finite() {
                        assert!((n - exact).abs() >= (back - exact).abs(), "{a:#x} {b:#x}: {want:#x}");
                    }
                }
            }
        }
    }
}

/// Runs both programs (to nearest; toward zero after a MODE write) with the lowering on and
/// off, and requires the lowering on to give the reference in every case.
#[test]
#[ignore = "about a minute on the hardware device: 17.8 million threads, four times"]
fn f16_results_round_as_the_console_mode_says_on_the_card() {
    let cases = sample();
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    for toward_zero in [false, true] {
        for nearest in [true, false] {
            let shader = shader(nearest, toward_zero);
            let Some(got) = on_the_card(&shader, &cases) else {
                eprintln!("no SM 6.6 hardware device; not run");
                return;
            };
            TOWARD_ZERO.set(toward_zero);
            let by = compare(&cases, &got);
            TOWARD_ZERO.set(false);
            eprintln!(
                "{} threads, MODE {}, VICTORY_F16_NEAREST={}: DXIL {} bytes",
                cases.len(),
                if toward_zero { "toward zero" } else { "to nearest" },
                u8::from(nearest),
                shader.dxil.len()
            );
            for k in 0..USED {
                let (n, toward, away, first) = &by[k];
                eprintln!(
                    "  {:<16} {n:>9} differ ({toward} toward zero, {away} away){}",
                    NAMES[k],
                    first.as_ref().map(|f| format!("; first: {f}")).unwrap_or_default()
                );
            }
            if nearest {
                let total: usize = by.iter().map(|b| b.0).sum();
                assert_eq!(total, 0, "16-bit results differ from IEEE rounding (toward zero: {toward_zero})");
            }
        }
    }
}
