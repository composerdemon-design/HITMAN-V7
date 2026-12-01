//! The 16-bit float rounding each instruction runs under: MODE bits 2-3 (`FP_ROUND` for 16 and
//! 64 bits), as the program's own `s_setreg_imm32_b32 hwreg(HW_REG_MODE, ...)` writes leave
//! them along every path to it.
//!
//! A wave starts with the rounding of its record's float mode: word +0x44 is 0xC0 in each of
//! the title's 19,102 programs (`native.rs`), which as `COMPUTE_PGM_RSRC1.FLOAT_MODE` (LLVM's
//! `SIDefines.h`: bits 1:0 the 32-bit rounding, 3:2 the 16/64-bit rounding, 5:4 and 7:6 the
//! denormal modes) is round to nearest even for both, 32-bit denormals flushed, 16/64-bit ones
//! kept: what LLVM's `getFPMode` makes for a shader whose f32 denormals are flushed. 3,501 of
//! the title's pixel programs write bits 2-3 to 3 (round toward zero) before their
//! `v_interp_p2_f16`s, and 606 of them back to 0 before 16-bit arithmetic; 1,312 more write
//! 0 alone. Measured over the whole book: every `v_interp_p2_f16` (45,182) runs toward zero,
//! every other 16-bit float result to nearest.

use std::collections::HashMap;

use crate::gfx10::{Fields, Operand};
use crate::ir::Program;

/// MODE bits 2-3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Round16 {
    /// 0: to nearest, ties to even (the records' float mode).
    Nearest,
    /// 1: toward +infinity.
    Up,
    /// 2: toward -infinity.
    Down,
    /// 3: toward zero.
    TowardZero,
    /// Paths that disagree, or a write whose value is not known here.
    Unknown,
}

impl Round16 {
    fn of(bits: u32) -> Self {
        match bits & 3 {
            0 => Self::Nearest,
            1 => Self::Up,
            2 => Self::Down,
            _ => Self::TowardZero,
        }
    }

    fn bits(self) -> Option<u32> {
        match self {
            Self::Nearest => Some(0),
            Self::Up => Some(1),
            Self::Down => Some(2),
            Self::TowardZero => Some(3),
            Self::Unknown => None,
        }
    }

    fn meet(a: Option<Self>, b: Self) -> Self {
        match a {
            None => b,
            Some(a) if a == b => a,
            Some(_) => Self::Unknown,
        }
    }
}

/// What `name` (with `fields`) leaves of the rounding `before`.
fn after(name: &str, fields: &Fields, before: Round16) -> Round16 {
    const HW_REG_MODE: u16 = 1;
    match (name, fields) {
        ("s_setreg_imm32_b32", Fields::Sop { imm: Some(h), src, .. }) => {
            let (id, offset, size) = (h & 0x3F, u32::from((h >> 6) & 0x1F), u32::from((h >> 11) & 0x1F) + 1);
            if id != HW_REG_MODE || offset > 3 || offset + size <= 2 {
                return before;
            }
            let (Some(Operand::Literal(value)), Some(mut bits)) = (src.first(), before.bits()) else {
                return Round16::Unknown;
            };
            for b in 2..4 {
                if (offset..offset + size).contains(&b) {
                    let bit = value >> (b - offset) & 1;
                    bits = bits & !(1 << (b - 2)) | bit << (b - 2);
                }
            }
            Round16::of(bits)
        }
        ("s_setreg_imm32_b32", _) => Round16::Unknown,
        ("s_setreg_b32", Fields::Sop { imm: Some(h), .. }) => {
            let (id, offset, size) = (h & 0x3F, (h >> 6) & 0x1F, ((h >> 11) & 0x1F) + 1);
            if id != HW_REG_MODE || offset > 3 || offset + size <= 2 { before } else { Round16::Unknown }
        }
        // `s_round_mode` sets bits 0-3 from its immediate. It is a SOPP
        // instruction (the decoder gives `Fields::Sopp`), so the `Sop` arm
        // never matched and every one read as an unknown rounding (found in
        // the review of trustno1-coder 10597ed80).
        ("s_round_mode", Fields::Sopp { imm }) => Round16::of(u32::from(*imm) >> 2),
        ("s_round_mode", Fields::Sop { imm: Some(k), .. }) => Round16::of(u32::from(*k) >> 2),
        ("s_setreg_b32" | "s_round_mode", _) => Round16::Unknown,
        _ => before,
    }
}

/// The rounding at each instruction (by byte offset; the copies of a block that a loop's
/// second entry makes share theirs, and their roundings meet) where it is not to nearest.
pub(super) fn states(p: &Program) -> HashMap<usize, Round16> {
    let changes = p
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .any(|i| matches!(i.name(), "s_setreg_imm32_b32" | "s_setreg_b32" | "s_round_mode"));
    if !changes {
        return HashMap::new();
    }
    let n = p.blocks.len();
    let mut entry: Vec<Option<Round16>> = vec![None; n];
    if n > 0 {
        entry[0] = Some(Round16::Nearest);
    }
    let out = |entry: &[Option<Round16>], b: usize| {
        entry[b].map(|s| p.blocks[b].insts.iter().fold(s, |s, i| after(i.name(), &i.fields, s)))
    };
    loop {
        let mut changed = false;
        for b in 0..n {
            let mut s = if b == 0 { Some(Round16::Nearest) } else { None };
            for &q in &p.blocks[b].preds {
                if let Some(o) = out(&entry, q) {
                    s = Some(Round16::meet(s, o));
                }
            }
            if s != entry[b] {
                entry[b] = s;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut at: HashMap<usize, Option<Round16>> = HashMap::new();
    for (b, block) in p.blocks.iter().enumerate() {
        let Some(mut s) = entry[b] else { continue };
        for i in &block.insts {
            let e = at.entry(i.machine.offset).or_insert(None);
            *e = Some(Round16::meet(*e, s));
            s = after(i.name(), &i.fields, s);
        }
    }
    at.into_iter()
        .filter_map(|(k, s)| s.filter(|&s| s != Round16::Nearest).map(|s| (k, s)))
        .collect()
}

#[cfg(test)]
#[test]
fn mode_writes_set_the_16_bit_rounding_of_what_follows() {
    let sop = |h: u16, v: u32| Fields::Sop { dst: None, src: vec![Operand::Literal(v)], imm: Some(h) };
    let n = Round16::Nearest;
    // hwreg(HW_REG_MODE, 2, 2) = 3: toward zero (the title's pixel programs), = 0: nearest
    assert_eq!(after("s_setreg_imm32_b32", &sop(1 | 2 << 6 | 1 << 11, 3), n), Round16::TowardZero);
    assert_eq!(after("s_setreg_imm32_b32", &sop(1 | 2 << 6 | 1 << 11, 0), Round16::TowardZero), n);
    // hwreg(HW_REG_MODE, 0, 4) = 0b1101: 16/64-bit bits 3:2 = 0b11
    assert_eq!(after("s_setreg_imm32_b32", &sop(1 | 3 << 11, 0xD), n), Round16::TowardZero);
    // hwreg(HW_REG_MODE, 3, 1) = 1: bit 3 alone, 0b10, toward -infinity
    assert_eq!(after("s_setreg_imm32_b32", &sop(1 | 3 << 6, 1), n), Round16::Down);
    // the 32-bit rounding, the denormal fields, other registers: no change
    assert_eq!(after("s_setreg_imm32_b32", &sop(1 | 1 << 11, 3), n), n);
    assert_eq!(after("s_setreg_imm32_b32", &sop(1 | 4 << 6 | 3 << 11, 0xF), n), n);
    assert_eq!(after("s_setreg_imm32_b32", &sop(20 | 1 << 11, 3), n), n);
    // a value from an SGPR: not known
    let reg = Fields::Sop { dst: None, src: vec![], imm: Some(1 | 2 << 6 | 1 << 11) };
    assert_eq!(after("s_setreg_b32", &reg, n), Round16::Unknown);
    // s_round_mode, as the decoder gives it (SOPP): bits 3:2 of the immediate
    assert_eq!(after("s_round_mode", &Fields::Sopp { imm: 0b1100 }, n), Round16::TowardZero);
    assert_eq!(after("s_round_mode", &Fields::Sopp { imm: 0b0011 }, Round16::TowardZero), n);
}
