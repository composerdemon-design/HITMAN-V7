//! The paired form of a console wave64 compute program (`emit::paired`): what it refuses,
//! and, on a hardware device of 32-lane waves, what it stores against what the console's 64
//! lanes store, computed here lane by lane from the ISA's rules (each `*_expected`): EXEC
//! masks the two halves go different ways with, lane reads and writes, EXEC as data, DPP,
//! `ds_swizzle`, `ds_bpermute`, whole-wave reductions inside lane branches, LDS within a
//! console wave and between the waves of a group around barriers, and the ordered FP32
//! reductions. Every UAV dword is compared. Elsewhere (no 32-lane hardware device) the GPU
//! checks say so on stderr and pass.
//! Ported from fxceless's fork (`wave64_after_loop.rs` at e3307c77; its ISA encoders from
//! fork PR #993 and its loop fixture from darkworldhm 08fdf0b, as that file says). The
//! hardware tests ask for the paired form itself: here it is the last form `emit` tries, so
//! these programs, which other forms take, would come out in another one.

use super::*;

const EXEC: u32 = 126;
const LIT: u32 = 255;

const fn v(n: u32) -> u32 {
    256 + n
}

const fn k(n: u32) -> u32 {
    128 + n
}

const fn sop1(op: u32, sdst: u32, src0: u32) -> u32 {
    0xBE80_0000 | sdst << 16 | op << 8 | src0
}

const fn sop2(op: u32, sdst: u32, src0: u32, src1: u32) -> u32 {
    0x8000_0000 | op << 23 | sdst << 16 | src1 << 8 | src0
}

/// A branch by `imm` dwords from the next instruction (or `s_barrier`, `imm` 0).
const fn sopp(op: u32, imm: i16) -> u32 {
    0xBF80_0000 | op << 16 | imm as u16 as u32
}

const fn vop1(op: u32, vdst: u32, src0: u32) -> u32 {
    0x7E00_0000 | vdst << 17 | op << 9 | src0
}

const fn vop2(op: u32, vdst: u32, src0: u32, vsrc1: u32) -> u32 {
    op << 25 | vdst << 17 | vsrc1 << 9 | src0
}

const fn vopc(op: u32, src0: u32, vsrc1: u32) -> u32 {
    0x7C00_0000 | op << 17 | vsrc1 << 9 | src0
}

const fn vop3(op: u32, dst: u32, src0: u32, src1: u32) -> [u32; 2] {
    [0xD400_0000 | op << 16 | dst, src0 | src1 << 9]
}

/// `buffer_store_dword v<data>, v<addr>, s[8:11], 0 offen offset:<offset>`
const fn store(data: u32, addr: u32, offset: u32) -> [u32; 2] {
    [0xE070_1000 | offset, 0x8002_0000 | data << 8 | addr]
}

/// `v<regs>` stored as each thread's dwords of the UAV, the thread's index (v0) times 16 on.
fn stores(regs: [u32; 4]) -> Vec<u32> {
    let mut w = vec![vop2(0x1A, 15, k(4), 0)]; // v_lshlrev_b32 v15, 4, v0
    for (n, r) in regs.into_iter().enumerate() {
        w.extend(store(r, 15, 4 * n as u32));
    }
    w
}

/// `native` in the paired form, as for a host of 32-lane waves, and the wave size it asks for.
fn paired(native: &NativeProgram) -> Result<(HostShader, Option<u32>), ShaderError> {
    let p = crate::spill::build(native).expect("build native shader");
    let bytes = crate::dxbc::build(&[]);
    let c = crate::dxbc::Container::parse(&bytes).unwrap();
    let old = lower::TEST_HOST_WAVE.replace(Some(32));
    let result = crate::emit::paired(&c, native, &p);
    lower::TEST_HOST_WAVE.set(old);
    result
}

/// The thread group a translated compute program declares (PSV0).
fn group(shader: &HostShader) -> [u32; 3] {
    let container = crate::dxbc::Container::parse(&shader.dxil).unwrap();
    let psv = container.part(crate::dxbc::FourCC::PSV0).unwrap();
    [40, 44, 48].map(|at| u32::from_le_bytes(psv.data[at..at + 4].try_into().unwrap()))
}

/// One console wave of 64 threads. Lane t goes round a loop `(t & s0) + 1` times, adding
/// `t & s1` to its sum each round; the loop is the compiler's usual one for lanes that leave
/// apart (a mask of the lanes still going round, the wave's branch back while some lane is
/// left). After it, over the lanes whose `t & s1` is not 0: their count (`s_bcnt1_i32_b64`),
/// the first of them (`v_readfirstlane_b32` of the thread index) and each one's number among
/// them (`v_mbcnt_lo/hi`). Every thread stores its sum, its number (0x55 where it has none),
/// the count and the first.
fn loop_program() -> NativeProgram {
    let mut w = vec![
        vop2(0x1B, 4, 0, 0), // v_and_b32 v4, s0, v0: the lane's last round
        vop2(0x1B, 5, 1, 0), // v_and_b32 v5, s1, v0: what the lane adds a round
        vop1(0x01, 7, k(0)), // v_mov_b32 v7, 0
        vop1(0x01, 8, LIT),  // v_mov_b32 v8, 0x55
        0x55,
        sop1(0x03, 6, k(0)),      // s_mov_b32 s6, 0: the round
        sop1(0x04, 2, EXEC),      // s_mov_b64 s[2:3], exec
        sop1(0x04, 12, EXEC),     // s_mov_b64 s[12:13], exec: the lanes still going round
        sop1(0x04, 14, EXEC),     // s_mov_b64 s[14:15], exec
        sop2(0x0F, EXEC, 14, 12), // loop: s_and_b64 exec, s[14:15], s[12:13]
        vop2(0x25, 7, v(5), 7),   // v_add_nc_u32 v7, v5, v7
        sop1(0x04, EXEC, 14),     // s_mov_b64 exec, s[14:15]
        sop2(0x02, 6, 6, k(1)),   // s_add_i32 s6, s6, 1
    ];
    w.extend(vop3(0xC4, 14, 6, v(4))); // v_cmp_gt_u32 s[14:15], s6, v4: the lanes that are done
    w.extend([
        sop1(0x24, 14, 14),       // s_and_saveexec_b64 s[14:15], s[14:15]
        sop2(0x15, 12, 12, EXEC), // s_andn2_b64 s[12:13], s[12:13], exec
        sopp(0x05, -9),           // s_cbranch_scc1 loop
        sop1(0x04, EXEC, 2),      // s_mov_b64 exec, s[2:3]
        vopc(0xD5, k(0), 5),      // v_cmpx_ne_u32 exec, 0, v5
        sop1(0x10, 7, EXEC),      // s_bcnt1_i32_b64 s7, exec
        vop1(0x02, 16, v(0)),     // v_readfirstlane_b32 s16, v0
    ]);
    w.extend(vop3(0x365, 8, EXEC, k(0))); // v_mbcnt_lo_u32_b32 v8, exec_lo, 0
    w.extend(vop3(0x366, 8, EXEC + 1, v(8))); // v_mbcnt_hi_u32_b32 v8, exec_hi, v8
    w.extend([
        sop1(0x04, EXEC, 2), // s_mov_b64 exec, s[2:3]
        vop1(0x01, 9, 7),    // v_mov_b32 v9, s7
        vop1(0x01, 10, 16),  // v_mov_b32 v10, s16
    ]);
    w.extend(stores([7, 8, 9, 10]));
    native(&w)
}

/// What the console's lanes store with the root constants `s0` and `s1` ([`loop_program`]).
fn console(threads: u32, s0: u32, s1: u32) -> Vec<u32> {
    (0..threads)
        .flat_map(|t| {
            let first = t / 64 * 64;
            let counted: Vec<u32> = (first..first + 64).filter(|t| t & s1 != 0).collect();
            let number = if t & s1 != 0 {
                counted.iter().filter(|&&u| u < t).count() as u32
            } else {
                0x55
            };
            [
                (t & s1) * ((t & s0) + 1),
                number,
                counted.len() as u32,
                counted[0],
            ]
        })
        .collect()
}

#[test]
fn paired_lanes_after_a_divergent_loop_match_the_console() {
    let cases = [(0, 1), (3, 1), (7, 5), (24, 63), (7, 32), (7, 16), (63, 9)];
    execute_paired(&loop_program(), &cases, |s0, s1| console(64, s0, s1));
}

#[test]
fn two_paired_waves_of_a_group_go_on_independently() {
    let mut native = loop_program();
    let StageIo::Cs(cs) = &mut native.io else {
        unreachable!()
    };
    cs.threads = [128, 1, 1];
    // Bit 6 distinguishes the two waves' trip counts and masks.
    execute_paired(
        &native,
        &[(127, 65), (63, 65), (7, 32), (7, 16)],
        |s0, s1| console(128, s0, s1),
    );
}

/// Each lane writes its thread index plus one to its own LDS dword and reads the dword of
/// the lane 32 away, with no barrier between (one console wave shares LDS without one);
/// with `threads` over 64, each console wave its own dwords.
fn lds_program(threads: u32) -> NativeProgram {
    let mut body = vec![
        vop2(0x1a, 1, k(2), 0), // v1 = byte address of this lane
        vop2(0x25, 2, k(1), 0), // v2 = thread index + 1
        0xd834_0000,
        0x0000_0201,             // ds_write_b32 v1, v2
        vop2(0x1d, 3, k(32), 0), // v3 = partner lane
        vop2(0x1a, 3, k(2), 3),
        0xd8d8_0000,
        0x0400_0003, // ds_read_b32 v4, v3, no explicit s_barrier
    ];
    body.extend(vop3(0x365, 5, 193, k(0))); // v_mbcnt_lo
    body.extend(vop3(0x366, 5, 193, v(5))); // v_mbcnt_hi
    body.extend(stores([4, 5, 2, 0]));
    let mut native = native(&body);
    if let StageIo::Cs(cs) = &mut native.io {
        cs.threads = [threads, 1, 1];
        cs.rsrc2 |= 1 << 15; // one 512-byte LDS unit
    }
    native
}

fn lds_expected(threads: u32) -> Vec<u32> {
    (0..threads)
        .flat_map(|lane| [(lane ^ 32) + 1, lane % 64, lane + 1, lane])
        .collect()
}

#[test]
fn paired_lds_between_the_halves_of_a_wave_matches_the_console() {
    execute_paired(&lds_program(64), &[(0, 0)], |_, _| lds_expected(64));
}

#[test]
fn paired_lds_in_a_group_of_two_waves_matches_the_console() {
    execute_paired(&lds_program(128), &[(0, 0)], |_, _| lds_expected(128));
}

#[test]
fn paired_lds_across_the_waves_of_a_group_matches_the_console() {
    let mut body = vec![
        vop2(0x1a, 1, k(2), 0),
        vop2(0x25, 2, k(1), 0),
        0xd834_0000,
        0x0000_0201,   // ds_write_b32 v1, v2
        sopp(0x0a, 0), // s_barrier
        vop2(0x1d, 3, k(64), 0),
        vop2(0x1a, 3, k(2), 3),
        0xd8d8_0000,
        0x0400_0003, // ds_read_b32 v4, v3: the thread 64 away, in the other wave
    ];
    body.extend(stores([4, 2, 0, 0]));
    let mut native = native(&body);
    if let StageIo::Cs(cs) = &mut native.io {
        cs.threads = [128, 1, 1];
        cs.rsrc2 |= 1 << 15;
    }
    execute_paired(&native, &[(0, 0)], |_, _| {
        (0..128).flat_map(|t| [(t ^ 64) + 1, t + 1, t, t]).collect()
    });
}

/// The water programs' LDS exchange: `ds_write2_b32` and `ds_read2_b32` of the lane 32 away.
#[test]
fn paired_lds_pairs_are_exchanged_as_on_the_console() {
    let mut body = vec![
        vop2(0x1a, 1, k(3), 0),
        vop2(0x25, 2, k(1), 0),
        vop2(0x25, 3, k(64), 0),
        0xd838_0100,
        0x0003_0201, // ds_write2_b32 v1, v2, v3 offset1:1
        vop2(0x1d, 4, k(32), 0),
        vop2(0x1a, 4, k(3), 4),
        0xd8dc_0001,
        0x0700_0004, // ds_read2_b32 v[7:8], v4 offset0:1
    ];
    body.extend(stores([7, 8, 2, 3]));
    let mut native = native(&body);
    if let StageIo::Cs(cs) = &mut native.io {
        cs.rsrc2 |= 1 << 15;
    }
    execute_paired(&native, &[(0, 0)], |_, _| {
        (0..64)
            .flat_map(|lane| [(lane ^ 32) + 64, (lane ^ 32) + 1, lane + 1, lane + 64])
            .collect()
    });
}

/// The water programs' `ds_max_u32` and `ds_min_u32` under a mask of some lanes of either
/// half: the wave's maximum and minimum over those lanes, read back by every lane.
#[test]
fn paired_lds_minimum_and_maximum_under_a_mask_match_the_console() {
    let mut body = vec![
        vop2(0x1a, 1, k(3), 0),
        vop1(0x01, 2, k(0)),
        vop1(0x01, 3, 193),
        0xd838_0100,
        0x0003_0201,
        vop1(0x01, 4, k(0)),
        vop2(0x25, 5, k(1), 0),
        vop2(0x1d, 6, 1, 0),
        sop1(0x04, 2, EXEC),
        vopc(0xd4, 0, 6),
        sopp(0x08, 4),
        0xd81c_0004,
        0x0000_0504,
        0xd820_0000,
        0x0000_0504,
        sop1(0x04, EXEC, 2),
        0xd8dc_0100,
        0x0700_0004,
    ];
    body.extend(stores([7, 8, 0, 5]));
    let mut native = native(&body);
    if let StageIo::Cs(cs) = &mut native.io {
        cs.rsrc2 |= 1 << 15;
    }
    execute_paired(
        &native,
        &[(0, 0), (1, 0), (31, 0), (32, 32), (33, 32), (64, 0)],
        |limit, xor| {
            let active = (0..64)
                .filter(|lane| (lane ^ xor) < limit)
                .map(|lane| lane + 1);
            let max = active.clone().max().unwrap_or(0);
            let min = active.min().unwrap_or(u32::MAX);
            (0..64)
                .flat_map(|lane| [max, min, lane, lane + 1])
                .collect()
        },
    );
}

#[test]
fn a_paired_wave_reduction_and_lane_read_match_the_console() {
    // The low half contributes bit 0 and the high half bit 1.
    let mut body = vec![vop2(0x16, 7, k(5), 0), vop2(0x25, 7, k(1), 7)];
    body.extend(crate::emit::wave::WAVE_OR_V7_TO_S7);
    body.extend(vop3(0x360, 16, v(0), k(37))); // v_readlane_b32 s16, v0, 37
    body.extend([vop1(0x01, 9, 7), vop1(0x01, 10, 16)]);
    body.extend(stores([9, 10, 0, 0]));
    execute_paired(&native(&body), &[(0, 0)], |_, _| {
        (0..64).flat_map(|lane| [3, 37, lane, lane]).collect()
    });
}

/// `ds_bpermute_b32` under a mask of the lanes below s0: each lane reads within its own
/// 32-lane half (GFX10), 0 from a lane outside EXEC, and keeps its value outside EXEC.
#[test]
fn a_paired_backward_permute_stays_in_its_half_and_obeys_exec() {
    for offset in [0u32, 4, 128] {
        let mut body = vec![
            sop1(0x04, 2, EXEC),
            vop2(0x25, 2, k(1), 0),
            vop2(0x1d, 3, k(33), 0),
            vop2(0x1a, 3, k(2), 3),
            vop1(0x01, 4, k(17)),
            vopc(0xd4, 0, 0),
            0xdacc_0000 | offset,
            0x0400_0203,
            sop1(0x04, EXEC, 2),
        ];
        body.extend(stores([4, 0, 2, 0]));
        execute_paired(
            &native(&body),
            &[(0, 0), (1, 0), (31, 0), (32, 0), (33, 0), (63, 0), (64, 0)],
            |limit, _| {
                (0..64)
                    .flat_map(|lane| {
                        let partner = (lane & 32) | (((lane ^ 33) + offset / 4) & 31);
                        let value = if lane >= limit {
                            17
                        } else if partner >= limit {
                            0
                        } else {
                            partner + 1
                        };
                        [value, lane, lane + 1, lane]
                    })
                    .collect()
            },
        );
    }
}

/// The compiler's whole-wave reduction of v7 ([`crate::emit::wave::WAVE_OR_V7_TO_S7`]) with
/// its OR made the FP32 operation `op` (`v_add_f32` 3, `v_min_f32` 15, `v_max_f32` 16) and
/// `identity` put into the lanes outside the mask.
fn fp32_reduce(op: u32, identity: u32) -> Vec<u32> {
    let mut words = crate::emit::wave::WAVE_OR_V7_TO_S7.to_vec();
    if identity != 0 {
        words[2] = (words[2] & !0x1ff) | LIT;
        words.insert(3, identity);
    }
    for w in &mut words {
        if *w >> 25 == 28 {
            *w = (*w & 0x01ff_ffff) | op << 25;
        }
    }
    words
}

/// Lane t holds s1 where `t & 3` is 0 and `other[(t & 3) - 1]` elsewhere (with `lds`: what
/// the lane 32 away holds, through LDS); the reduction runs over the lanes whose `t ^ 45` is
/// below s0, and every lane stores the result.
fn fp32_program(op: u32, identity: u32, other: [u32; 3], lds: bool) -> NativeProgram {
    let mut body = vec![vop1(1, 7, 1), vop2(0x1b, 4, k(3), 0)];
    for (i, bits) in other.into_iter().enumerate() {
        body.extend([
            vopc(0xc5, k(i as u32 + 1), 4), // v_cmp_ne_u32 vcc, i+1, v4
            vop2(1, 7, LIT, 7),
            bits, // v_cndmask_b32 v7, bits, v7, vcc
        ]);
    }
    if lds {
        body.extend([
            vop2(0x1a, 2, k(2), 0),
            0xd834_0000,
            0x0000_0702, // ds_write_b32 v2, v7
            vop2(0x1d, 3, k(32), 0),
            vop2(0x1a, 3, k(2), 3),
        ]);
    }
    body.extend([
        sop1(4, 12, EXEC),
        vop2(0x1d, 5, k(45), 0), // sparse EXEC across either half
        vopc(0xd4, 0, 5),
    ]);
    if lds {
        body.extend([0xd8d8_0000, 0x0700_0003]); // ds_read_b32 v7, v3, under EXEC
    }
    body.extend(fp32_reduce(op, identity));
    body.extend([sop1(4, EXEC, 12), vop1(1, 9, 7)]);
    body.extend(stores([9, 0, 0, 0]));
    let mut program = native(&body);
    if lds && let StageIo::Cs(cs) = &mut program.io {
        cs.rsrc2 |= 1 << 15;
    }
    program
}

/// `v_add_f32` (3), `v_min_f32` (15) or `v_max_f32` (16) of two FP32 values as the console
/// gives it in its non-IEEE mode, rounding to nearest even and flushing denormals.
fn fp32_reference(op: u32, a: u32, b: u32) -> u32 {
    let flush = |bits| {
        if bits & 0x7fff_ffff < 0x0080_0000 {
            bits & 0x8000_0000
        } else {
            bits
        }
    };
    let (a, b) = (flush(a), flush(b));
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    if op == 3 {
        if x.is_nan() {
            return a;
        }
        if y.is_nan() {
            return b;
        }
        if x.is_infinite() && y == -x {
            return 0xffc0_0000;
        }
        return flush((x + y).to_bits());
    }
    if y.is_nan() {
        return a;
    }
    if x.is_nan() {
        return b;
    }
    if x == 0.0 && y == 0.0 {
        return if op == 15 { a | b } else { a & b };
    }
    if (op == 15 && x < y) || (op == 16 && x > y) {
        a
    } else {
        b
    }
}

/// What every lane of [`fp32_program`] stores: the reduction in the console's order.
fn fp32_expected(op: u32, ident: u32, values: [u32; 4], active: u32, lds: bool) -> Vec<u32> {
    let mut lanes: [u32; 64] = std::array::from_fn(|lane| {
        if (lane as u32 ^ 45) < active {
            values[(if lds { lane ^ 32 } else { lane }) & 3]
        } else {
            ident
        }
    });
    for (width, indices) in [
        (8, &[1, 0, 3, 2, 5, 4, 7, 6][..]),
        (8, &[2, 2, 0, 0, 6, 6, 4, 4][..]),
        (8, &[4, 4, 4, 4, 0, 0, 0, 0][..]),
    ] {
        let old = lanes;
        lanes = std::array::from_fn(|i| {
            fp32_reference(op, old[i / width * width + indices[i % width]], old[i])
        });
    }
    let old = lanes;
    lanes = std::array::from_fn(|i| fp32_reference(op, old[i ^ 15], old[i]));
    let old = lanes;
    lanes = std::array::from_fn(|i| fp32_reference(op, old[(i / 16 ^ 1) * 16], old[i]));
    let result = fp32_reference(op, lanes[32], lanes[0]);
    (0..64)
        .flat_map(|lane| [result, lane, lane, lane])
        .collect()
}

#[test]
fn a_paired_fp32_sum_is_the_consoles_in_its_order() {
    const TEST: &str = "a_paired_fp32_sum_is_the_consoles_in_its_order";
    if in_a_process_of_its_own(TEST, "WAVE64_FP32_SUM_GPU", &CONFIRMED, &[]) {
        return;
    }
    let other = [
        1.0f32.to_bits(),
        (-16_777_216.0f32).to_bits(),
        1.0f32.to_bits(),
    ];
    let values = [16_777_216.0f32.to_bits(), other[0], other[1], other[2]];
    // (a sum whose order counts: adding the lanes one after the other gives another)
    let linear = values
        .into_iter()
        .cycle()
        .take(64)
        .fold(0, |sum, term| fp32_reference(3, sum, term));
    assert_ne!(fp32_expected(3, 0, values, 64, false)[0], linear);
    let cases = [
        (0, 0),
        (32, 16_777_216.0f32.to_bits()),
        (33, 16_777_216.0f32.to_bits()),
        (64, 16_777_216.0f32.to_bits()),
        (64, 0x7f80_0021),
        (19, 0x7fc0_0011),
    ];
    execute_paired(&fp32_program(3, 0, other, false), &cases, |n, src| {
        fp32_expected(3, 0, [src, other[0], other[1], other[2]], n, false)
    });
    let other = [0x8000_0000; 3];
    execute_paired(
        &fp32_program(3, 0x8000_0000, other, false),
        &[(1, 0x8000_0001), (64, 0x8000_0000)],
        |n, src| {
            fp32_expected(
                3,
                0x8000_0000,
                [src, other[0], other[1], other[2]],
                n,
                false,
            )
        },
    );
    let other = [0xff80_0000, 0x0080_0001, 0x8080_0000];
    execute_paired(
        &fp32_program(3, 0, other, true),
        &[(7, 0x7f80_0000), (64, 0x7f80_0000), (64, 0x0080_0000)],
        |n, src| fp32_expected(3, 0, [src, other[0], other[1], other[2]], n, true),
    );
    let other = [0, 0x8080_0000, 0x8000_0000];
    execute_paired(
        &fp32_program(3, 0, other, false),
        &[(64, 0x0080_0001), (64, 0x0080_0002)],
        |n, src| fp32_expected(3, 0, [src, other[0], other[1], other[2]], n, false),
    );
    let other = [0x8080_0001, 0x0080_0000, 0x8080_0001];
    execute_paired(
        &fp32_program(3, 0, other, false),
        &[(64, 0x0080_0000)],
        |n, src| {
            let expected = fp32_expected(3, 0, [src, other[0], other[1], other[2]], n, false);
            assert_eq!(expected[0], 0x8000_0000);
            expected
        },
    );
}

#[test]
fn a_paired_fp32_minimum_and_maximum_are_the_consoles() {
    const TEST: &str = "a_paired_fp32_minimum_and_maximum_are_the_consoles";
    if in_a_process_of_its_own(TEST, "WAVE64_FP32_MIN_MAX_GPU", &CONFIRMED, &[]) {
        return;
    }
    for (op, ident) in [(15, 0x7f80_0000), (16, 0xff80_0000)] {
        for other in [
            [0, 0x8000_0000, 0x8000_0001],
            [0x7fc0_0001, 0x7f80_0002, 0xffc0_0003],
        ] {
            let cases = [
                (0, 0),
                (17, 0x7fc0_0011),
                (32, 0x7f80_0000),
                (64, 0x7f80_0011),
                (64, 1),
            ];
            execute_paired(&fp32_program(op, ident, other, false), &cases, |n, src| {
                fp32_expected(op, ident, [src, other[0], other[1], other[2]], n, false)
            });
        }
    }
}

/// The guest float mode the ordered FP32 replay asks to be confirmed (`paired_fp32`).
const CONFIRMED: [(&str, &str); 1] = [("VICTORY_WAVE_PAIRS_FP32", "non-ieee-rne-ftz")];

/// Runs this test again in a process of its own with `set` in its environment and `unset`
/// out of it (the switches are read from the environment, which other tests of this
/// process share); `false` in that process, which does the work.
fn in_a_process_of_its_own(test: &str, mark: &str, set: &[(&str, &str)], unset: &[&str]) -> bool {
    if std::env::var_os(mark).is_some() {
        return false;
    }
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args([test, "--nocapture"]).env(mark, "1");
    for (name, value) in set {
        command.env(name, value);
    }
    for name in unset {
        command.env_remove(name);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    // (what the GPU checks there said)
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    true
}

#[test]
fn paired_fp32_refuses_an_unconfirmed_guest_mode() {
    const TEST: &str = "paired_fp32_refuses_an_unconfirmed_guest_mode";
    if in_a_process_of_its_own(
        TEST,
        "WAVE64_FP32_MODE_TEST",
        &[],
        &["VICTORY_WAVE_PAIRS_FP32"],
    ) {
        return;
    }
    let result = paired(&fp32_program(3, 0, [0; 3], false));
    assert!(
        matches!(
            result,
            Err(ShaderError::Unsupported {
                what: "paired FP32 reduction requires a confirmed non-IEEE RNE/FTZ guest mode",
                ..
            })
        ),
        "{:?}",
        result.map(|r| r.1)
    );
}

/// The water's whole-wave sums as the console compiler expands them (the transmission
/// volumetrics programs 5dc3b25986622949 and 6f225b641c5b0708): two FP32 sums in a row, the
/// first leaving its partial sums in v1 and v2, which the second clears in every lane
/// (`v_cndmask_b32 v1, 0, v7, s[4:5]`, `v_permlanex16_b32 v2, v1, 0, 0`); then the 64-bit
/// float count of the lanes (a sum of `term`, 1.0 in the water: `None` a uniform that is not
/// a constant). `seen`: the second sum's partials are read afterwards.
fn water_sums(seen: bool, term: Option<u32>) -> NativeProgram {
    let mut body = vec![
        vop1(1, 7, 1), // v_mov_b32 v7, s1
        sop1(4, 12, EXEC),
        vop2(0x1d, 5, k(45), 0), // sparse EXEC across either half
        vopc(0xd4, 0, 5),
    ];
    body.extend(fp32_reduce(3, 0));
    body.push(vop1(1, 8, 7)); // v_mov_b32 v8, s7: the first sum
    body.extend(fp32_reduce(3, 0));
    body.push(vop1(1, 10, k(0))); // v_mov_b32 v10, 0
    match term {
        Some(hi) => body.extend([vop1(1, 11, LIT), hi]),
        None => body.push(vop1(1, 11, 2)), // v_mov_b32 v11, s2
    }
    body.extend([
        0xBE92_25C1, // s_or_saveexec_b64 s[18:19], -1
        0x7E04_0280, // v_mov_b32 v2, 0
        0x7E06_0280, // v_mov_b32 v3, 0
        0xD501_0002,
        0x004A_1502, // v_cndmask_b32 v2, v2, v10, s[18:19]
        0xD501_0003,
        0x004A_1703, // v_cndmask_b32 v3, v3, v11, s[18:19]
    ]);
    for dpp in [0xDE54_C100, 0x9360_1200, 0x0009_2400] {
        body.extend([
            0x7E08_02E9,
            dpp | 2, // v_mov_b32 v4, v2 dpp8:[...]
            0x7E0A_02E9,
            dpp | 3, // v_mov_b32 v5, v3 dpp8:[...]
            0xD564_0002,
            0x0002_0504, // v_add_f64 v[2:3], v[4:5], v[2:3]
        ]);
    }
    body.extend([
        0x7E08_02FA,
        0xFF09_4002, // v_mov_b32 v4, v2 row_mirror bound_ctrl:1
        0x7E0A_02FA,
        0xFF09_4003, // v_mov_b32 v5, v3 row_mirror bound_ctrl:1
        0xD564_0002,
        0x0002_0504,
        0xD778_0004,
        0x0201_0102, // v_permlanex16_b32 v4, v2, 0, 0
        0xD778_0005,
        0x0201_0103, // v_permlanex16_b32 v5, v3, 0, 0
        0xD564_0002,
        0x0002_0504,
        0xD760_0010,
        0x0001_4102, // v_readlane_b32 s16, v2, 32
        0xD760_0011,
        0x0001_4103, // v_readlane_b32 s17, v3, 32
        0xD564_0002,
        0x0002_0410, // v_add_f64 v[2:3], s[16:17], v[2:3]
        0xD760_0010,
        0x0001_0102, // v_readlane_b32 s16, v2, 0
        0xD760_0011,
        0x0001_0103, // v_readlane_b32 s17, v3, 0
        sop1(3, 14, 16),
        sop1(3, 15, 17),
        sop1(4, EXEC, 18), // s_mov_b64 exec, s[18:19]
        sop1(4, EXEC, 12),
        vop1(1, 9, 7),   // the second sum
        vop1(1, 10, 14), // the count's low dword
        vop1(1, 11, if seen { v(1) } else { 15 }),
    ]);
    body.extend(stores([8, 9, 10, 11]));
    native(&body)
}

#[test]
fn paired_fp32_takes_the_water_sums() {
    const TEST: &str = "paired_fp32_takes_the_water_sums";
    let confirmed = [("VICTORY_WAVE_PAIRS_FP32", "non-ieee-rne-ftz")];
    // (the default passes run over it)
    if in_a_process_of_its_own(
        TEST,
        "WAVE64_FP32_WATER_TEST",
        &confirmed,
        &["VICTORY_SHADER_OPT"],
    ) {
        return;
    }
    let translate =
        |program: NativeProgram| paired(&program).map(|(shader, wave)| (group(&shader), wave));
    let one = Some(0x3FF0_0000);
    assert!(matches!(
        translate(water_sums(false, one)),
        Ok(([32, 1, 1], Some(32)))
    ));
    // -1.0 and 0.0 count too
    assert!(matches!(
        translate(water_sums(false, Some(0xBFF0_0000))),
        Ok((_, Some(32)))
    ));
    assert!(matches!(
        translate(water_sums(false, Some(0))),
        Ok((_, Some(32)))
    ));
    // a partial sum read afterwards is no full reduction
    assert!(matches!(
        translate(water_sums(true, one)),
        Err(ShaderError::Unsupported {
            what: "a paired FP32 section without a proven full reduction",
            ..
        })
    ));
    // 64-bit float sums that may round (2^1023 overflows), or of a term not known: refused
    for term in [Some(0x7FE0_0000), None] {
        assert!(matches!(
            translate(water_sums(false, term)),
            Err(ShaderError::Unsupported {
                what: "a paired FP64 reduction",
                ..
            })
        ));
    }
}

#[test]
fn paired_permute_rejects_gds() {
    let mut body = vec![vop1(0x01, 2, k(11)), 0xdace_0000, 0x0100_0200];
    body.extend(stores([1, 0, 2, 0]));
    let result = paired(&native(&body));
    assert!(
        matches!(result, Err(ShaderError::Unsupported { what: "GDS", .. })),
        "{:?}",
        result.map(|r| r.1)
    );
}

#[test]
fn paired_lds_respects_host_shared_memory_limit() {
    let mut body = vec![
        vop2(0x1a, 1, k(2), 0),
        0xd834_0000,
        0x0000_0001, // ds_write_b32 v1, v0
    ];
    body.extend(stores([0; 4]));
    for (threads, lds_units, allowed) in [(64, 64, true), (64, 65, false), (128, 64, false)] {
        let mut native = native(&body);
        let StageIo::Cs(cs) = &mut native.io else {
            unreachable!()
        };
        cs.threads = [threads, 1, 1];
        cs.rsrc2 |= lds_units << 15;
        assert_eq!(
            paired(&native).is_ok(),
            allowed,
            "{threads} threads, {lds_units} LDS units"
        );
    }
}

/// The paired form is the last one `emit` tries: a program another form takes keeps that
/// form's translation, whatever the paired form would make of it.
#[test]
fn a_program_another_form_takes_is_not_paired() {
    // (one console wave whose cross-lane code stays in its halves: 32-lane waves as they are)
    let mut body = vec![vop2(0x16, 7, k(5), 0), vop2(0x25, 7, k(1), 7)];
    body.extend(stores([7, 0, 0, 0]));
    let native = native(&body);
    let p = crate::spill::build(&native).unwrap();
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
    let io = io::raise(&p, &native).unwrap();
    let bytes = crate::dxbc::build(&[]);
    let c = crate::dxbc::Container::parse(&bytes).unwrap();
    let old = lower::TEST_HOST_WAVE.replace(Some(32));
    let plain = crate::emit::emit(&c, &native, &p, &st, &io, &res);
    let forced = crate::emit::paired(&c, &native, &p);
    lower::TEST_HOST_WAVE.set(old);
    // the console's group of 64 threads, not the paired form's 32
    assert_eq!(
        group(&plain.expect("translates without the paired form")),
        [64, 1, 1]
    );
    assert_eq!(
        group(&forced.expect("the paired form takes it too").0),
        [32, 1, 1]
    );
}

// ---- EXEC, cross-lane code, LDS and barriers against a CPU model of the console's 64 lanes ----

/// Points the branch at `at` (a SOPP word) to the next word to be pushed.
fn land(w: &mut [u32], at: usize) {
    let imm = (w.len() - at - 1) as u16;
    w[at] = (w[at] & 0xFFFF_0000) | u32::from(imm);
}

/// `v<regs>` stored as each thread's eight dwords of the UAV, from the thread's index (v0)
/// times 32 on.
fn stores8(regs: [u32; 8]) -> Vec<u32> {
    let mut w = vec![vop2(0x1A, 15, k(5), 0)]; // v_lshlrev_b32 v15, 5, v0
    for (n, r) in regs.into_iter().enumerate() {
        w.extend(store(r, 15, 4 * n as u32));
    }
    w
}

/// The second dword of a DPP16 operand: VGPR `src`, `ctrl`, `bound_ctrl`, bank and row masks.
const fn dpp16(src: u32, ctrl: u32, bound_ctrl: bool, bank_mask: u32, row_mask: u32) -> u32 {
    src | ctrl << 8 | (bound_ctrl as u32) << 19 | bank_mask << 24 | row_mask << 28
}

/// The second dword of a DPP8 operand: VGPR `src`, lane i of each 8 reading lane `sel[i]`.
const fn dpp8(src: u32, sel: [u32; 8]) -> u32 {
    let mut w = 0;
    let mut i = 0;
    while i < 8 {
        w |= sel[i] << (3 * i);
        i += 1;
    }
    src | w << 8
}

/// `threads` console threads (`threads` / 64 console waves) whose lanes 0-31 and 32-63 can
/// go different ways: `if (t < s0) { A; if (t & s1) { N } } else { B; if (some lane of B
/// has bit 1 of t) { V } }`, the compiler's `s_and_saveexec` / `s_cbranch_execz` /
/// `s_andn2_b64` / `s_cbranch_vccz` form, EXEC restored after each. N counts its lanes
/// (`s_bcnt1_i32_b64 exec`) and reads its first (`v_readfirstlane_b32`); a lane outside a
/// region keeps the value it had (0x55 .. 0xAA).
fn halves_program(threads: u32) -> NativeProgram {
    let mut w = vec![
        vop1(1, 7, LIT),
        0x55,
        vop1(1, 8, LIT),
        0x66,
        vop1(1, 9, LIT),
        0x77,
        vop1(1, 10, LIT),
        0x88,
        vop1(1, 11, LIT),
        0x99,
        vop1(1, 12, LIT),
        0xAA,
        sop1(0x04, 2, EXEC), // s_mov_b64 s[2:3], exec
    ];
    w.extend(vop3(0xC4, 16, 0, v(0))); // v_cmp_gt_u32 s[16:17], s0, v0: A is t < s0
    w.push(sop1(0x24, 12, 16)); // s_and_saveexec_b64 s[12:13], s[16:17]
    let skip_a = w.len();
    w.push(sopp(0x08, 0)); // s_cbranch_execz past A
    w.extend([vop2(0x25, 7, LIT, 0), 0x100]); // v_add_nc_u32 v7, 0x100, v0
    w.push(vop2(0x1B, 4, 1, 0)); // v_and_b32 v4, s1, v0
    w.extend(vop3(0xC5, 18, k(0), v(4))); // v_cmp_ne_u32 s[18:19], 0, v4
    w.push(sop1(0x24, 14, 18)); // s_and_saveexec_b64 s[14:15], s[18:19]
    let skip_n = w.len();
    w.push(sopp(0x08, 0)); // s_cbranch_execz past N
    w.extend([vop2(0x25, 8, LIT, 0), 0x200]); // v_add_nc_u32 v8, 0x200, v0
    w.push(sop1(0x10, 20, EXEC)); // s_bcnt1_i32_b64 s20, exec
    w.push(vop1(0x02, 21, v(0))); // v_readfirstlane_b32 s21, v0
    w.push(vop1(1, 10, 20)); // v_mov_b32 v10, s20
    w.push(vop1(1, 11, 21)); // v_mov_b32 v11, s21
    land(&mut w, skip_n);
    w.push(sop1(0x04, EXEC, 14)); // s_mov_b64 exec, s[14:15]
    land(&mut w, skip_a);
    w.push(sop2(0x15, EXEC, 12, 16)); // s_andn2_b64 exec, s[12:13], s[16:17]: the others
    let skip_b = w.len();
    w.push(sopp(0x08, 0)); // s_cbranch_execz past B
    w.extend([vop2(0x25, 9, LIT, 0), 0x300]); // v_add_nc_u32 v9, 0x300, v0
    w.push(vop2(0x1B, 5, k(2), 0)); // v_and_b32 v5, 2, v0
    w.push(vopc(0xC5, k(0), 5)); // v_cmp_ne_u32 vcc, 0, v5 (0 in the lanes outside EXEC)
    let skip_v = w.len();
    w.push(sopp(0x06, 0)); // s_cbranch_vccz past V
    w.extend([vop2(0x25, 12, LIT, 0), 0x400]); // v_add_nc_u32 v12, 0x400, v0
    land(&mut w, skip_v);
    land(&mut w, skip_b);
    w.push(sop1(0x04, EXEC, 2)); // s_mov_b64 exec, s[2:3]
    w.extend(stores8([7, 8, 9, 10, 11, 12, 0, 0]));
    let mut native = native(&w);
    if let StageIo::Cs(cs) = &mut native.io {
        cs.threads = [threads, 1, 1];
    }
    native
}

/// What the console's lanes of [`halves_program`] store.
fn halves_expected(threads: u32, s0: u32, s1: u32) -> Vec<u32> {
    (0..threads)
        .flat_map(|t| {
            let wave = t / 64 * 64..t / 64 * 64 + 64;
            let a = |u: u32| u < s0;
            let n = |u: u32| a(u) && u & s1 != 0;
            let nested: Vec<u32> = wave.clone().filter(|&u| n(u)).collect();
            let v = wave.clone().any(|u| !a(u) && u & 2 != 0);
            [
                if a(t) { t + 0x100 } else { 0x55 },
                if n(t) { t + 0x200 } else { 0x66 },
                if a(t) { 0x77 } else { t + 0x300 },
                if n(t) { nested.len() as u32 } else { 0x88 },
                if n(t) { nested[0] } else { 0x99 },
                if !a(t) && v { t + 0x400 } else { 0xAA },
                t,
                t,
            ]
        })
        .collect()
}

/// The two halves of a console wave on different paths, a half with no lane in a region, a
/// region skipped by every lane (`s_cbranch_execz`), regions inside regions, a wave-wide
/// `s_cbranch_vccz`, and in groups of two console waves each wave on its own.
#[test]
fn divergent_halves_and_nested_masks_match_the_console() {
    let cases = [
        (64, 1),     // A every lane, B none (skipped)
        (32, 3),     // A the low half, B the high half
        (0, 5),      // A none (skipped)
        (33, 32),    // N one lane, lane 32 (the high half's first)
        (48, 0x11),  // A and N partial in both halves
        (17, 0),     // N none (skipped)
        (31, 0x1C),  // A all but lane 31 of the low half
        (5, 0xFFFF), // B with and without bit 1 in both halves
    ];
    execute_paired_words(&halves_program(64), 8, &cases, |s0, s1| {
        halves_expected(64, s0, s1)
    });
    let cases = [
        (128, 0x41),
        (100, 64),
        (64, 0x21),
        (65, 0x40),
        (96, 0x7F),
        (1, 1),
    ];
    execute_paired_words(&halves_program(128), 8, &cases, |s0, s1| {
        halves_expected(128, s0, s1)
    });
}

/// One block (so groups of several console waves too), EXEC the lanes whose `t ^ s1` is
/// below s0 (`v_cmpx`): `v_readlane_b32` of lanes 37 and 5, `v_readfirstlane_b32`,
/// `v_writelane_b32` into lanes 40 and 3 (EXEC or not), EXEC as data (`v_mbcnt_lo/hi`,
/// `s_bcnt1_i32_b64`, `s_ff1_i32_b64`), a DPP quad permutation and a `ds_swizzle_b32` of
/// the lane next to each (s0 even: its neighbour is in EXEC when it is).
fn lane_reads_program(threads: u32) -> NativeProgram {
    let mut w = vec![
        vop1(1, 7, LIT),
        0x55,
        vop2(0x25, 9, k(1), 0), // v_add_nc_u32 v9, 1, v0
        vop1(1, 10, LIT),
        0x66,
        vop1(1, 12, LIT),
        0x77,
        vop1(1, 13, LIT),
        0x88,
        sop1(0x04, 2, EXEC),
        vop2(0x1D, 6, 1, 0), // v_xor_b32 v6, s1, v0
        vopc(0xD4, 0, 6),    // v_cmpx_gt_u32 exec, s0, v6
    ];
    w.extend(vop3(0x360, 16, v(9), k(37))); // v_readlane_b32 s16, v9, 37
    w.extend(vop3(0x360, 17, v(9), k(5))); // v_readlane_b32 s17, v9, 5
    w.push(vop1(0x02, 18, v(9))); // v_readfirstlane_b32 s18, v9
    w.extend(vop3(0x361, 7, 16, k(40))); // v_writelane_b32 v7, s16, 40
    w.extend(vop3(0x361, 7, 17, k(3))); // v_writelane_b32 v7, s17, 3
    w.push(sop1(0x04, 20, EXEC)); // s_mov_b64 s[20:21], exec
    w.extend(vop3(0x365, 10, 20, k(0))); // v_mbcnt_lo_u32_b32 v10, s20, 0
    w.extend(vop3(0x366, 10, 21, v(10))); // v_mbcnt_hi_u32_b32 v10, s21, v10
    w.push(sop1(0x10, 22, EXEC)); // s_bcnt1_i32_b64 s22, exec
    w.push(sop1(0x14, 23, EXEC)); // s_ff1_i32_b64 s23, exec
    w.extend([vop1(1, 12, 0xFA), dpp16(9, 0xB1, false, 0xF, 0xF)]); // v_mov_b32 v12, v9 quad_perm:[1,0,3,2]
    w.extend([0xD8D4_0000 | 0x041F, 0x0D00_0009]); // ds_swizzle_b32 v13, v9 offset:swizzle(BITMASK_PERM, xor 1)
    w.push(sop1(0x04, EXEC, 2)); // s_mov_b64 exec, s[2:3]
    w.extend([
        vop1(1, 11, 16),
        vop1(1, 14, 18),
        vop1(1, 5, 22),
        vop1(1, 6, 23),
    ]);
    w.extend(stores8([7, 10, 12, 13, 11, 14, 5, 6]));
    let mut native = native(&w);
    if let StageIo::Cs(cs) = &mut native.io {
        cs.threads = [threads, 1, 1];
    }
    native
}

fn lane_reads_expected(threads: u32, s0: u32, s1: u32) -> Vec<u32> {
    (0..threads)
        .flat_map(|t| {
            let base = t / 64 * 64;
            let u = t - base;
            let on = |u: u32| ((base + u) ^ s1) < s0;
            let val = |u: u32| base + u + 1;
            let first = (0..64).find(|&u| on(u));
            let below = (0..u).filter(|&x| on(x)).count() as u32;
            [
                match u {
                    40 => val(37),
                    3 => val(5),
                    _ => 0x55,
                },
                if on(u) { below } else { 0x66 },
                if on(u) { val(u ^ 1) } else { 0x77 },
                if on(u) { val(u ^ 1) } else { 0x88 },
                val(37),
                val(first.unwrap_or(0)),
                (0..64).filter(|&x| on(x)).count() as u32,
                first.unwrap_or(u32::MAX),
            ]
        })
        .collect()
}

/// Lane reads and writes, EXEC as data and lane permutations under a partial EXEC: either
/// half alone, both, none, a sparse mask, in one and in two console waves.
#[test]
fn cross_lane_operations_under_a_partial_exec_match_the_console() {
    let cases = [
        (64, 0),
        (0, 0),
        (32, 0),
        (32, 32),
        (20, 45),
        (2, 41),
        (46, 13),
        (62, 1),
    ];
    execute_paired_words(&lane_reads_program(64), 8, &cases, |s0, s1| {
        lane_reads_expected(64, s0, s1)
    });
    let cases = [(128, 0), (64, 64), (100, 3), (40, 90)];
    execute_paired_words(&lane_reads_program(128), 8, &cases, |s0, s1| {
        lane_reads_expected(128, s0, s1)
    });
}

/// DPP across the rows of both halves (every lane in EXEC): `row_shr:1` into rows 0 and 2
/// only (bound_ctrl off: the first lane of a row keeps its value), `row_ror:3` into rows 1
/// and 3, banks 1 and 2 (bound_ctrl on), `row_mirror` as an operand of `v_add_nc_u32`, DPP8,
/// `row_share:5` and `row_xmask:9`.
fn dpp_program() -> NativeProgram {
    let mut w = vec![
        vop2(0x25, 9, k(1), 0), // v_add_nc_u32 v9, 1, v0
        vop1(1, 12, LIT),
        0x77,
        vop1(1, 13, LIT),
        0x88,
    ];
    w.extend([vop1(1, 12, 0xFA), dpp16(9, 0x111, false, 0xF, 0x5)]); // row_shr:1 row_mask:0x5
    w.extend([vop1(1, 13, 0xFA), dpp16(9, 0x123, true, 0x6, 0xA)]); // row_ror:3 row_mask:0xa bank_mask:0x6
    w.extend([vop2(0x25, 7, 0xFA, 9), dpp16(9, 0x140, true, 0xF, 0xF)]); // v_add_nc_u32 v7, v9, v9 row_mirror
    w.extend([vop1(1, 10, 0xE9), dpp8(9, [7, 6, 5, 4, 3, 2, 1, 0])]); // dpp8:[7,6,5,4,3,2,1,0]
    w.extend([vop1(1, 11, 0xFA), dpp16(9, 0x155, false, 0xF, 0xF)]); // row_share:5
    w.extend([vop1(1, 14, 0xFA), dpp16(9, 0x169, false, 0xF, 0xF)]); // row_xmask:9
    w.extend(stores8([12, 13, 7, 10, 11, 14, 9, 0]));
    native(&w)
}

fn dpp_expected() -> Vec<u32> {
    (0..64u32)
        .flat_map(|u| {
            let (row, pos, bank) = (u >> 4, u & 15, u >> 2 & 3);
            let val = |x: u32| x + 1;
            [
                if 0x5 >> row & 1 != 0 && pos >= 1 {
                    val(u - 1)
                } else {
                    0x77
                },
                if 0xA >> row & 1 != 0 && 0x6 >> bank & 1 != 0 {
                    val(row * 16 + ((pos + 16 - 3) & 15))
                } else {
                    0x88
                },
                val(row * 16 + (15 - pos)) + val(u),
                val((u & !7) | (7 - (u & 7))),
                val(row * 16 + 5),
                val(row * 16 + (pos ^ 9)),
                val(u),
                u,
            ]
        })
        .collect()
}

#[test]
fn dpp_rows_of_both_halves_match_the_console() {
    execute_paired_words(&dpp_program(), 8, &[(0, 0)], |_, _| dpp_expected());
}

/// LDS written and read inside one lane-branch region: every lane sets its dword to 0x55,
/// then in `if ((t ^ s1) < s0)` each lane there writes t + 1, reads the dword of the lane
/// 32 away (the other half), writes what it read and reads the dword of the lane next to it;
/// after the region every lane reads its own dword.
fn lds_region_program() -> NativeProgram {
    let mut w = vec![
        vop2(0x1A, 1, k(2), 0), // v_lshlrev_b32 v1, 2, v0
        vop1(1, 2, LIT),
        0x55,
        0xD834_0000,
        0x0000_0201, // ds_write_b32 v1, v2
        vop1(1, 4, LIT),
        0x66,
        vop1(1, 7, LIT),
        0x77,
        vop2(0x1D, 6, 1, 0), // v_xor_b32 v6, s1, v0
        sop1(0x04, 2, EXEC),
    ];
    w.extend(vop3(0xC4, 16, 0, v(6))); // v_cmp_gt_u32 s[16:17], s0, v6
    w.push(sop1(0x24, 12, 16)); // s_and_saveexec_b64 s[12:13], s[16:17]
    let skip = w.len();
    w.push(sopp(0x08, 0)); // s_cbranch_execz
    w.extend([
        vop2(0x25, 2, k(1), 0), // v_add_nc_u32 v2, 1, v0
        0xD834_0000,
        0x0000_0201,             // ds_write_b32 v1, v2
        vop2(0x1D, 3, k(32), 0), // v_xor_b32 v3, 32, v0
        vop2(0x1A, 3, k(2), 3),  // v_lshlrev_b32 v3, 2, v3
        0xD8D8_0000,
        0x0400_0003, // ds_read_b32 v4, v3
        0xD834_0000,
        0x0000_0401,            // ds_write_b32 v1, v4
        vop2(0x1D, 8, k(1), 0), // v_xor_b32 v8, 1, v0
        vop2(0x1A, 8, k(2), 8), // v_lshlrev_b32 v8, 2, v8
        0xD8D8_0000,
        0x0700_0008, // ds_read_b32 v7, v8
    ]);
    land(&mut w, skip);
    w.push(sop1(0x04, EXEC, 2)); // s_mov_b64 exec, s[2:3]
    w.extend([0xD8D8_0000, 0x0500_0001]); // ds_read_b32 v5, v1
    w.extend(stores([2, 4, 7, 5]));
    let mut native = native(&w);
    if let StageIo::Cs(cs) = &mut native.io {
        cs.rsrc2 |= 1 << 15; // one 512-byte LDS unit
    }
    native
}

fn lds_region_expected(s0: u32, s1: u32) -> Vec<u32> {
    let on = |u: u32| (u ^ s1) < s0;
    let first: Vec<u32> = (0..64).map(|u| if on(u) { u + 1 } else { 0x55 }).collect();
    let read: Vec<u32> = (0..64)
        .map(|u| {
            if on(u) {
                first[(u ^ 32) as usize]
            } else {
                0x66
            }
        })
        .collect();
    let second: Vec<u32> = (0..64)
        .map(|u| {
            if on(u) {
                read[u as usize]
            } else {
                first[u as usize]
            }
        })
        .collect();
    (0..64)
        .flat_map(|u| {
            let i = u as usize;
            [
                first[i],
                read[i],
                if on(u) { second[i ^ 1] } else { 0x77 },
                second[i],
            ]
        })
        .collect()
}

#[test]
fn lds_read_and_written_in_one_lane_branch_region_matches_the_console() {
    let cases = [
        (64, 0),
        (0, 0),
        (32, 0),
        (32, 32),
        (20, 45),
        (33, 7),
        (1, 63),
        (63, 21),
    ];
    execute_paired(&lds_region_program(), &cases, lds_region_expected);
}

/// A group of two console waves (four host waves of 32 on the host, two in the paired
/// form): every lane sets its LDS dword to 0x55, `s_barrier`, the lanes whose `t ^ s1` is
/// below s0 write t + 1 (`v_cmpx`), `s_barrier`, and every lane reads the dwords of the
/// threads 64 and 97 away (the other console wave, the other half of it).
fn lds_waves_program() -> NativeProgram {
    let mut w = vec![
        vop2(0x1A, 1, k(2), 0), // v_lshlrev_b32 v1, 2, v0
        vop1(1, 2, LIT),
        0x55,
        0xD834_0000,
        0x0000_0201,         // ds_write_b32 v1, v2
        sopp(0x0A, 0),       // s_barrier
        vop2(0x1D, 6, 1, 0), // v_xor_b32 v6, s1, v0
        sop1(0x04, 2, EXEC),
        vopc(0xD4, 0, 6),       // v_cmpx_gt_u32 exec, s0, v6
        vop2(0x25, 2, k(1), 0), // v_add_nc_u32 v2, 1, v0
        0xD834_0000,
        0x0000_0201,             // ds_write_b32 v1, v2
        sop1(0x04, EXEC, 2),     // s_mov_b64 exec, s[2:3]
        sopp(0x0A, 0),           // s_barrier
        vop2(0x1D, 3, k(64), 0), // v_xor_b32 v3, 64, v0
        vop2(0x1A, 3, k(2), 3),
        0xD8D8_0000,
        0x0400_0003, // ds_read_b32 v4, v3
        vop2(0x1D, 8, LIT, 0),
        97, // v_xor_b32 v8, 97, v0
        vop2(0x1A, 8, k(2), 8),
        0xD8D8_0000,
        0x0700_0008, // ds_read_b32 v7, v8
    ];
    w.extend(stores([2, 4, 7, 0]));
    let mut native = native(&w);
    if let StageIo::Cs(cs) = &mut native.io {
        cs.threads = [128, 1, 1];
        cs.rsrc2 |= 1 << 15;
    }
    native
}

fn lds_waves_expected(s0: u32, s1: u32) -> Vec<u32> {
    let mine = |t: u32| if (t ^ s1) < s0 { t + 1 } else { 0x55 };
    (0..128)
        .flat_map(|t| [mine(t), mine(t ^ 64), mine(t ^ 97), t])
        .collect()
}

#[test]
fn lds_between_the_console_waves_of_a_group_around_barriers_matches_the_console() {
    let cases = [
        (128, 0),
        (0, 0),
        (64, 0),
        (64, 64),
        (32, 96),
        (50, 77),
        (100, 5),
    ];
    execute_paired(&lds_waves_program(), &cases, lds_waves_expected);
}

/// The compiler's whole-wave reduction ([`fp32_reduce`]) of `(t ^ s1) + 3` by the integer
/// operation `op` (identity `ident`) inside `if ((t ^ 45) < s0)`: the console wave's result
/// over the lanes of the region, in the region's lanes (the others keep 0x55).
fn reduce_in_region_program(op: u32, ident: u32, threads: u32) -> NativeProgram {
    let mut w = vec![
        vop2(0x1D, 7, 1, 0),    // v_xor_b32 v7, s1, v0
        vop2(0x25, 7, k(3), 7), // v_add_nc_u32 v7, 3, v7
        vop1(1, 9, LIT),
        0x55,
        vop2(0x1D, 5, k(45), 0), // v_xor_b32 v5, 45, v0
        sop1(0x04, 2, EXEC),
    ];
    w.extend(vop3(0xC4, 16, 0, v(5))); // v_cmp_gt_u32 s[16:17], s0, v5
    w.push(sop1(0x24, 12, 16)); // s_and_saveexec_b64 s[12:13], s[16:17]
    let skip = w.len();
    w.push(sopp(0x08, 0));
    w.extend(fp32_reduce(op, ident));
    w.push(vop1(1, 9, 7)); // v_mov_b32 v9, s7
    land(&mut w, skip);
    w.push(sop1(0x04, EXEC, 2));
    w.extend(stores([9, 7, 0, 0]));
    let mut native = native(&w);
    if let StageIo::Cs(cs) = &mut native.io {
        cs.threads = [threads, 1, 1];
    }
    native
}

#[test]
fn integer_wave_reductions_inside_a_lane_branch_match_the_console() {
    type Fold = fn(u32, u32) -> u32;
    let ops: [(&str, u32, u32, Fold); 7] = [
        ("v_add_nc_u32", 0x25, 0, u32::wrapping_add),
        ("v_or_b32", 0x1C, 0, |a, b| a | b),
        ("v_and_b32", 0x1B, u32::MAX, |a, b| a & b),
        ("v_xor_b32", 0x1D, 0, |a, b| a ^ b),
        ("v_min_u32", 0x13, u32::MAX, u32::min),
        ("v_max_u32", 0x14, 0, u32::max),
        ("v_max_i32", 0x12, 0x8000_0000, |a, b| {
            (a as i32).max(b as i32) as u32
        }),
    ];
    for threads in [64, 128] {
        for (name, op, ident, fold) in ops {
            let cases = [
                (64, 0),
                (0, 0),
                (32, 5),
                (1, 9),
                (45, 77),
                (20, 0x8000_0003),
                (100, 0xFFFF_FFF0),
            ];
            let ran = execute_paired_words(
                &reduce_in_region_program(op, ident, threads),
                4,
                &cases,
                |s0, s1| {
                    (0..threads)
                        .flat_map(|t| {
                            let base = t / 64 * 64;
                            let on = |t: u32| (t ^ 45) < s0;
                            let total = (base..base + 64)
                                .filter(|&u| on(u))
                                .map(|u| (u ^ s1).wrapping_add(3))
                                .fold(ident, fold);
                            // (v7, the lane's own term, as the section leaves it)
                            [
                                if on(t) { total } else { 0x55 },
                                (t ^ s1).wrapping_add(3),
                                t,
                                t,
                            ]
                        })
                        .collect()
                },
            );
            if ran {
                eprintln!("  ({name}, {threads} threads)");
            }
        }
    }
}

/// [`fp32_program`]'s sum, inside `if ((t ^ 45) < s0)` instead of under a `v_cmpx`: the
/// replayed reduction where the host wave runs the region with all its lanes and the
/// console's EXEC is a guard.
fn fp32_in_region_program(op: u32, identity: u32, other: [u32; 3]) -> NativeProgram {
    let mut body = vec![vop1(1, 7, 1), vop2(0x1b, 4, k(3), 0)];
    for (i, bits) in other.into_iter().enumerate() {
        body.extend([vopc(0xc5, k(i as u32 + 1), 4), vop2(1, 7, LIT, 7), bits]);
    }
    body.extend([vop2(0x1d, 5, k(45), 0), sop1(4, 2, EXEC)]);
    body.extend(vop3(0xC4, 16, 0, v(5))); // v_cmp_gt_u32 s[16:17], s0, v5
    body.push(sop1(0x24, 12, 16));
    let skip = body.len();
    body.push(sopp(0x08, 0));
    body.extend(fp32_reduce(op, identity));
    body.push(vop1(1, 9, 7)); // v_mov_b32 v9, s7
    land(&mut body, skip);
    body.push(sop1(4, EXEC, 2));
    body.extend(stores([9, 0, 0, 0]));
    native(&body)
}

#[test]
fn a_paired_fp32_sum_inside_a_lane_branch_is_the_consoles() {
    const TEST: &str = "a_paired_fp32_sum_inside_a_lane_branch_is_the_consoles";
    if in_a_process_of_its_own(TEST, "WAVE64_FP32_REGION_GPU", &CONFIRMED, &[]) {
        return;
    }
    for (op, ident, other) in [
        (
            3,
            0,
            [
                1.0f32.to_bits(),
                (-16_777_216.0f32).to_bits(),
                1.0f32.to_bits(),
            ],
        ),
        (3, 0x8000_0000, [0x8080_0001, 0x0080_0000, 0x7f80_0000]),
        (15, 0x7f80_0000, [0, 0x8000_0000, 0x7fc0_0001]),
        (16, 0xff80_0000, [0x7f80_0002, 0x8000_0001, 0x3f80_0000]),
    ] {
        let cases = [
            (64, 16_777_216.0f32.to_bits()),
            (0, 0),
            (33, 0x7fc0_0011),
            (19, 0x4000_0000),
            (1, 0xbf80_0000),
        ];
        execute_paired(
            &fp32_in_region_program(op, ident, other),
            &cases,
            |n, src| {
                let whole = fp32_expected(op, ident, [src, other[0], other[1], other[2]], n, false);
                (0..64u32)
                    .flat_map(|lane| [if (lane ^ 45) < n { whole[0] } else { 0 }, lane, lane, lane])
                    .collect()
            },
        );
    }
}

/// The hardware device, when its waves are 32 lanes (the host the paired form is for); else
/// `None`, and the GPU check is skipped (said on stderr).
fn wave32_hardware() -> Option<Host> {
    use windows::Win32::Graphics::Direct3D12::*;
    let host = match Host::new(false) {
        Ok(host) => host,
        Err(e) => {
            eprintln!("paired form: no SM 6.6 hardware adapter ({e}); GPU check skipped");
            return None;
        }
    };
    let mut caps = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
    // SAFETY: the query writes the options structure of the supplied size.
    unsafe {
        host.device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS1,
                (&raw mut caps).cast(),
                size_of_val(&caps) as u32,
            )
            .ok()?;
    }
    if (caps.WaveLaneCountMin, caps.WaveLaneCountMax) != (32, 32) {
        eprintln!(
            "paired form: hardware waves {}..{}, not a 32-lane host; GPU check skipped",
            caps.WaveLaneCountMin, caps.WaveLaneCountMax
        );
        return None;
    }
    Some(host)
}

/// `native` in the paired form on the hardware device (of 32-lane waves): validated, made a
/// pipeline of, and run once for each pair of root constants (s0, s1) of `cases`; the whole
/// UAV (four dwords a console thread) against `expected`.
fn execute_paired(
    native: &NativeProgram,
    cases: &[(u32, u32)],
    expected: impl Fn(u32, u32) -> Vec<u32>,
) {
    execute_paired_words(native, 4, cases, expected);
}

/// [`execute_paired`] with `per_thread` dwords of the UAV a console thread. False when there
/// is no 32-lane hardware device to run it on.
fn execute_paired_words(
    native: &NativeProgram,
    per_thread: u32,
    cases: &[(u32, u32)],
    expected: impl Fn(u32, u32) -> Vec<u32>,
) -> bool {
    let _one = crate::emit::valu_tests::ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(host) = wave32_hardware() else {
        return false;
    };
    let (mut shader, wave) = paired(native).expect("the paired form");
    assert_eq!(wave, Some(32));
    let StageIo::Cs(cs) = native.io else {
        unreachable!()
    };
    let threads = cs.threads.iter().product::<u32>();
    assert_eq!(group(&shader), [threads / 2, 1, 1]);
    validator::Validator::load(validator::Validator::default_path().as_deref())
        .expect("dxil.dll required")
        .validate(&mut shader.dxil)
        .expect("DXIL validation");
    let (root, pso) = host.compute_pipeline(&shader).expect("compute pipeline");
    for &(s0, s1) in cases {
        let mut ud = vec![0; shader.user_data_dwords().max(1) as usize];
        for u in &shader.user_data {
            if let (RootType::Constants, 0, d @ 0..=3) = (u.root, u.slot, u.dword) {
                ud[u.index as usize] = [s0, s1, 0, 0][d as usize];
            }
        }
        let dispatch = Dispatch {
            roots: vec![(0, Root::Constants(ud))],
            views: &[View::RawUav(threads * per_thread)],
            samplers: &[],
            groups: [1, 1, 1],
        };
        let got = host.dispatch(&root, &pso, &dispatch).expect("dispatch");
        let want = expected(s0, s1);
        assert_eq!(got[0].len(), want.len());
        if let Some(i) = got[0].iter().zip(&want).position(|(a, b)| a != b) {
            let wrong = got[0].iter().zip(&want).filter(|(a, b)| a != b).count();
            panic!(
                "word {i} (console thread {}, dword {}): got {:#x}, expected {:#x} (s0={s0:#x}, s1={s1:#x}); \
                 {wrong} of {} dwords differ",
                i as u32 / per_thread,
                i as u32 % per_thread,
                got[0][i],
                want[i],
                want.len()
            );
        }
    }
    eprintln!(
        "32-lane hardware, paired form: validated {}-byte DXIL, {} cases x {} dwords as the console",
        shader.dxil.len(),
        cases.len(),
        threads * per_thread
    );
    true
}

/// These programs in the forms `emit` tries before the paired one.
#[path = "lane_forms_tests.rs"]
mod lane_forms_tests;

