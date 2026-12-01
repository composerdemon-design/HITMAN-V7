//! The paired tests' programs in the forms `emit` tries before the paired one, which the
//! title's console wave64 compute programs take on a host of 32-lane waves today, and a
//! console wave32 program: on the hardware device of 32-lane waves, every UAV dword against
//! the same lane-by-lane model of the console (`paired_tests`' `*_expected`). Each program
//! runs as `emit` gives it, then with the paired form off (`VICTORY_WAVE_PAIRS=0`) and the
//! local waves that are approximate by design left out (`VICTORY_WAVE_LOCAL=idiom`), so that
//! only the earlier exact forms remain, also with wave-wide branches on
//! (`VICTORY_WAVE_WIDE=1`), and with local waves off (`VICTORY_WAVE_LOCAL=0`). A form gives
//! the console's dwords or refuses the program (said on stderr); with every form on the
//! program must translate.
//! Elsewhere (no 32-lane hardware device) the GPU checks say so on stderr and pass.
//! The checks found three defects of these forms: `v_writelane_b32` writing its lane only
//! under EXEC, a lane count and a first-lane read in a region inside a region given as 0
//! and lane 0's value, and a wave-wide `s_cbranch_vccz` taken by each lane on its own bit.

use super::*;

/// The settings each check runs with, in a process of its own (the switches are read once):
/// `emit` as the game has it; its exact forms before the paired one (not the local waves
/// that are approximate by design, `VICTORY_WAVE_LOCAL=idiom`); those with wave-wide
/// branches on; those without local waves.
const FORMS: [(&str, &[(&str, &str)]); 4] = [
    ("every form", &[]),
    ("no paired form", &[("VICTORY_WAVE_PAIRS", "0"), ("VICTORY_WAVE_LOCAL", "idiom")]),
    (
        "no paired form, wave-wide branches",
        &[("VICTORY_WAVE_PAIRS", "0"), ("VICTORY_WAVE_LOCAL", "idiom"), ("VICTORY_WAVE_WIDE", "1")],
    ),
    ("no paired form, no local waves", &[("VICTORY_WAVE_PAIRS", "0"), ("VICTORY_WAVE_LOCAL", "0")]),
];

/// The switches a check's process is started without (the forms', and the fixes' own).
const SWITCHES: [&str; 7] = [
    "VICTORY_WAVE_PAIRS",
    "VICTORY_WAVE_WIDE",
    "VICTORY_WAVE_LOCAL",
    "VICTORY_WAVE_DEEP_SKIPS",
    "VICTORY_WRITELANE_EXEC",
    "VICTORY_LANE_JOIN_ZERO",
    "VICTORY_VCCZ_PER_LANE",
];

/// Runs `check` (with the index of its [`FORMS`] entry) in a process of its own for each
/// entry; `test` is the test's name.
fn in_each_form(test: &str, check: impl Fn(usize)) {
    if let Some(form) = std::env::var("LANE_FORMS_FORM").ok().and_then(|n| n.parse().ok()) {
        check(form);
        return;
    }
    for (n, (name, set)) in FORMS.iter().enumerate() {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args([test, "--nocapture"]).env("LANE_FORMS_FORM", n.to_string());
        for switch in SWITCHES {
            command.env_remove(switch);
        }
        for (k, v) in *set {
            command.env(k, v);
        }
        let output = command.output().unwrap();
        // (what the GPU checks there said)
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "{name}: {output:?}");
    }
}

/// `native` as `emit` translates it for a host of 32-lane waves with the switches of
/// `FORMS[form]`, on the hardware device: every UAV dword (`per_thread` a console thread)
/// against `expected`, for each pair of root constants (s0, s1) of `cases`. A refusal passes
/// (said on stderr) but with every form on.
fn execute_forms(
    form: usize,
    label: &str,
    native: &NativeProgram,
    per_thread: u32,
    cases: &[(u32, u32)],
    expected: impl Fn(u32, u32) -> Vec<u32>,
) {
    let _one = crate::emit::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = wave32_hardware() else {
        return;
    };
    let name = FORMS[form].0;
    let p = crate::spill::build(native).expect("build native shader");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, native).expect("io::raise");
    let bytes = crate::dxbc::build(&[]);
    let c = crate::dxbc::Container::parse(&bytes).unwrap();
    let old = lower::TEST_HOST_WAVE.replace(Some(32));
    let translated = crate::emit::emit(&c, native, &p, &st, &io, &res);
    lower::TEST_HOST_WAVE.set(old);
    let mut shader = match translated {
        Ok(shader) => shader,
        Err(ShaderError::Unsupported { offset, what }) if form != 0 => {
            eprintln!("{label}, {name}: refused at {offset:#x}: {what}");
            return;
        }
        Err(e) => panic!("{label}, {name}: {e}"),
    };
    let StageIo::Cs(cs) = native.io else {
        unreachable!()
    };
    let threads = cs.threads.iter().product::<u32>();
    let paired = native.wave64 && group(&shader) == [threads / 2, 1, 1];
    assert!(form == 0 || !paired, "{label}, {name}: the paired form, which is off");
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
                "{label}, {name}: word {i} (console thread {}, dword {}): got {:#x}, expected {:#x} \
                 (s0={s0:#x}, s1={s1:#x}); {wrong} of {} dwords differ",
                i as u32 / per_thread,
                i as u32 % per_thread,
                got[0][i],
                want[i],
                want.len()
            );
        }
    }
    eprintln!(
        "32-lane hardware, {label}, {name}: {} form, {} cases x {} dwords as the console",
        if paired { "the paired" } else { "an earlier" },
        cases.len(),
        threads * per_thread
    );
}

/// `v_readlane`, `v_readfirstlane`, `v_writelane` into lanes in and out of EXEC, EXEC as data,
/// DPP and `ds_swizzle` under a partial EXEC ([`lane_reads_program`]), one and two console
/// waves.
#[test]
fn lane_reads_and_writes_under_a_partial_exec_match_the_console_before_pairs() {
    in_each_form("lane_reads_and_writes_under_a_partial_exec_match_the_console_before_pairs", |form| {
        let cases = [(64, 0), (0, 0), (32, 0), (32, 32), (20, 45), (2, 41), (46, 13), (62, 1)];
        execute_forms(form, "lane reads, 64 threads", &lane_reads_program(64), 8, &cases, |s0, s1| {
            lane_reads_expected(64, s0, s1)
        });
        let cases = [(128, 0), (64, 64), (100, 3), (40, 90)];
        execute_forms(form, "lane reads, 128 threads", &lane_reads_program(128), 8, &cases, |s0, s1| {
            lane_reads_expected(128, s0, s1)
        });
    });
}

/// The two halves of a console wave on different paths, a lane count and a first-lane read
/// in a region inside a region, and a wave-wide `s_cbranch_vccz` ([`halves_program`]), one
/// and two console waves.
#[test]
fn divergent_halves_and_nested_masks_match_the_console_before_pairs() {
    in_each_form("divergent_halves_and_nested_masks_match_the_console_before_pairs", |form| {
        let cases = [(64, 1), (32, 3), (0, 5), (33, 32), (48, 0x11), (17, 0), (31, 0x1C), (5, 0xFFFF)];
        execute_forms(form, "halves, 64 threads", &halves_program(64), 8, &cases, |s0, s1| {
            halves_expected(64, s0, s1)
        });
        let cases = [(128, 0x41), (100, 64), (64, 0x21), (65, 0x40), (96, 0x7F), (1, 1)];
        execute_forms(form, "halves, 128 threads", &halves_program(128), 8, &cases, |s0, s1| {
            halves_expected(128, s0, s1)
        });
    });
}

/// LDS written and read inside one lane-branch region ([`lds_region_program`]).
#[test]
fn lds_in_one_lane_branch_region_matches_the_console_before_pairs() {
    in_each_form("lds_in_one_lane_branch_region_matches_the_console_before_pairs", |form| {
        let cases = [(64, 0), (0, 0), (32, 0), (32, 32), (20, 45), (33, 7), (1, 63), (63, 21)];
        execute_forms(form, "LDS in a region", &lds_region_program(), 4, &cases, lds_region_expected);
    });
}

/// A console wave32 program (the host's waves are the console's): `v_cmpx` leaves the
/// lanes below s0 in EXEC, then `v_writelane_b32` puts s1 into lane 5 and s0 into lane 20,
/// in EXEC or not.
#[test]
fn a_wave32_lane_write_outside_exec_matches_the_console() {
    let mut w = vec![
        vop1(1, 7, LIT),
        0x55,
        sop1(0x03, 2, EXEC), // s_mov_b32 s2, exec_lo
        vopc(0xD4, 0, 0),    // v_cmpx_gt_u32 exec_lo, s0, v0
    ];
    w.extend(vop3(0x361, 7, 1, k(5))); // v_writelane_b32 v7, s1, 5
    w.extend(vop3(0x361, 7, 0, k(20))); // v_writelane_b32 v7, s0, 20
    w.push(sop1(0x03, EXEC, 2)); // s_mov_b32 exec_lo, s2
    w.extend(stores([7, 0, 0, 0]));
    let native = super::super::native_of(&w, false, 32);
    in_each_form("a_wave32_lane_write_outside_exec_matches_the_console", |form| {
        let cases = [(0, 7), (32, 9), (5, 11), (21, 3), (6, 0x1234), (20, 0xFFFF_FFFF)];
        execute_forms(form, "wave32 lane writes", &native, 4, &cases, |s0, s1| {
            (0..32)
                .flat_map(|t| {
                    let v7 = match t {
                        5 => s1,
                        20 => s0,
                        _ => 0x55,
                    };
                    [v7, t, t, t]
                })
                .collect()
        });
    });
}
