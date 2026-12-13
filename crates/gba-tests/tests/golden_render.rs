//! Phase-4 gate: framebuffer pixel parity vs. the C++ golden renders.
//!
//! The C++ reference (`gba-emulator`) recorded `tests/golden/<name>.png`
//! with `gba_cli --frames 10 --png ...` (scripts/run-tests.sh, FRAMES=10).
//! This harness re-renders the same ROMs for the same 10 frames in Rust and
//! compares the RGB888 stream produced with the EXACT conversion the C++
//! CLI uses (src/cli/main.cpp `rgb555_to_rgb888`: R = bits 10-14,
//! G = bits 5-9, B = bits 0-4, each 5->8 bits via `(x5 << 3) | (x5 >> 2)`)
//! against raw golden dumps `golden/<name>.rgb` (240*160*3 bytes).
//!
//! The raw dumps were produced from the committed golden PNGs with
//! ImageMagick AFTER verifying that a fresh C++ render is byte-identical
//! to each committed golden (all 7 ROMs, 2026-12-13), so the comparison is
//! pixel-exact against the reference implementation's own output.
//!
//! Coverage (MIGRATION.md Phase 4): mode3 (384 B/line stride), mode4
//! (240 B/line, 2 frames), scroll (HOFS/VOFS), winfx (windows + color
//! special effects), affine (BG2 matrices), timerscroll (timer-driven
//! scrolling), dma3stream (DMA3 + FIFO audio stream feeding the visuals).
//!
//! Drive protocol: the C++ CLI runs ONE absolute budget (`frames *
//! Ppu::kFrameCycles`, gba.cpp run()) -- NOT per-frame relative targets.
//! run_frame() (relative) would accumulate the boundary overshoot across
//! frames, so the harness below reproduces the CLI's single
//! run_to_cycle(10 * 280_896) call exactly. The per-ROM expected cycle
//! totals below were recorded from the C++ CLI (gba_cli --frames 10) and
//! double-checked against the golden PNGs in the same run.

use gba_core::machine::{Machine, SavOpts};

const FRAMES: u32 = 10; // scripts/run-tests.sh FRAMES default
const FB_W: usize = 240;
const FB_H: usize = 160;

/// C++ src/cli/main.cpp rgb555_to_rgb888 -- 1:1 port (GBATEK BGR555:
/// blue = bits 0-4, green = 5-9, red = 10-14).
fn rgb555_to_rgb888(v: u32, dst: &mut [u8; 3]) {
    let r5 = (v >> 10) & 0x1F;
    let g5 = (v >> 5) & 0x1F;
    let b5 = v & 0x1F;
    dst[0] = ((r5 << 3) | (r5 >> 2)) as u8;
    dst[1] = ((g5 << 3) | (g5 >> 2)) as u8;
    dst[2] = ((b5 << 3) | (b5 >> 2)) as u8;
}

fn golden_rgb(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("golden")
        .join(format!("{name}.rgb"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("golden {name}.rgb missing: {e}"))
}

/// Render `name.gba` for FRAMES frames, assert the C++-recorded cycle
/// total, and compare the RGB888 stream byte-for-byte against the golden
/// dump.
fn assert_frame_parity(name: &str, cpp_cycles: u64) {
    let rom = concat!(env!("CARGO_MANIFEST_DIR"), "/data/").to_string() + name + ".gba";
    let mut m = Machine::new();
    assert!(m.boot(&rom, &SavOpts::default()), "boot {name} failed");
    // Single absolute budget -- C++ CLI drive protocol (gba.cpp).
    m.run_to_cycle(u64::from(FRAMES) * 280_896, 0);
    let total = m.cpu.cycles;

    assert_eq!(
        total, cpp_cycles,
        "{name}: cycle total must match the C++ CLI record"
    );

    let fb = m.fb();
    assert_eq!(fb.len(), FB_W * FB_H);
    let mut out = vec![0u8; FB_W * FB_H * 3];
    let mut tmp = [0u8; 3];
    for (i, &w) in fb.iter().enumerate() {
        rgb555_to_rgb888(w, &mut tmp);
        out[i * 3..i * 3 + 3].copy_from_slice(&tmp);
    }

    let golden = golden_rgb(name);
    assert_eq!(
        golden.len(),
        out.len(),
        "{name}: golden dump size ({}) != framebuffer stream ({})",
        golden.len(),
        out.len()
    );
    if golden != out {
        // First-difference diagnostics: pixel index, RGB555 word, expected
        // vs. actual RGB888 (the C++ golden is ground truth).
        let first = golden
            .iter()
            .zip(out.iter())
            .position(|(g, o)| g != o)
            .expect("compare said mismatch");
        let px = first / 3;
        let (x, y) = (px % FB_W, px / FB_W);
        let mut diff = 0usize;
        for (&g, &o) in golden.iter().zip(out.iter()) {
            diff += usize::from(g != o);
        }
        panic!(
            "{name}: framebuffer MISMATCH -- {diff} differing bytes; first at \
             pixel ({x},{y}) (idx {px}): fb word {:#06x}, expected rgb {:?}, got {:?} \
             (golden byte {first})",
            fb[px],
            &golden[px * 3..px * 3 + 3],
            &out[px * 3..px * 3 + 3],
        );
    }
}

#[test]
fn mode3_bitmap_stride_384() {
    assert_frame_parity("mode3", 2808961);
}

#[test]
fn mode4_bitmap_stride_240_two_frames() {
    assert_frame_parity("mode4", 2808960);
}

#[test]
fn scroll_hofs_vofs() {
    assert_frame_parity("scroll", 2808961);
}

#[test]
fn winfx_windows_and_color_effects() {
    assert_frame_parity("winfx", 2808961);
}

#[test]
fn affine_bg2_matrices() {
    assert_frame_parity("affine", 2808961);
}

#[test]
fn timerscroll_timer_driven() {
    assert_frame_parity("timerscroll", 2808960);
}

#[test]
fn dma3stream_dma3_fifo_stream() {
    assert_frame_parity("dma3stream", 2808961);
}
