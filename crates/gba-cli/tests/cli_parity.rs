//! Phase-6 gate: the Rust `gba-cli` reproduces the C++ `gba_cli` outputs.
//!
//! Contract (recorded from the C++ reference, goldens copied into
//! crates/gba-cli/golden/):
//! - cycle totals per ROM (== C++ `gba_cli --frames 10`, scripts FRAMES=10)
//! - PNG pixel parity (decode both sides; encoders differ byte-wise)
//! - WAV BYTE parity (the hand-rolled RIFF writer is layout-identical)
//! - --trace log BYTE parity with --dump-ewram (the goldens were recorded
//!   that way -- verified empirically against the C++ CLI)
//! - bench line, savestate round-trip, cart .sav wiring, error paths.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_gba-cli");
const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/golden");
const ROMS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../gba-tests/data");
const TMP: &str = env!("CARGO_TARGET_TMPDIR");

/// C++ cycle totals for `--frames 10` (recorded 2026-12-13, identical to the
/// golden_render.rs table -- re-derived from the C++ CLI).
const CYCLES: [(&str, u64); 11] = [
    ("dummy", 2_808_960),
    ("scroll", 2_808_961),
    ("mode3", 2_808_961),
    ("mode4", 2_808_960),
    ("winfx", 2_808_961),
    ("affine", 2_808_961),
    ("timerscroll", 2_808_960),
    ("dma3stream", 2_808_961),
    // Phase 7 sweep additions (recorded 2026-12-13 from the C++ CLI).
    ("keys", 2_808_961),
    ("psg", 2_808_961),
    ("fifo_stress", 2_808_960),
];

fn run(args: &[&str]) -> (String, String, i32) {
    let out = Command::new(BIN)
        .args(args)
        .output()
        .expect("spawn gba-cli");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn decode_png_rgb(path: &str) -> Vec<u8> {
    let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("open {path}: {e}"));
    let dec = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = dec.read_info().unwrap();
    let info = reader.info().clone();
    assert_eq!((info.width, info.height), (240, 160), "{path}: geometry");
    let mut buf = vec![0u8; reader.output_buffer_size()];
    reader.next_frame(&mut buf).unwrap();
    buf
}

/// PNG pixels + WAV bytes + cycle total for one ROM (FRAMES=10).
#[test]
fn png_wav_cycle_parity_all_roms() {
    std::fs::create_dir_all(TMP).unwrap();
    for (name, cycles) in CYCLES {
        let rom = format!("{ROMS}/{name}.gba");
        let png_out = format!("{TMP}/{name}_parity.png");
        let wav_out = format!("{TMP}/{name}_parity.wav");
        let (stdout, _stderr, rc) = run(&[
            "--rom", &rom, "--frames", "10", "--png", &png_out, "--wav", &wav_out,
        ]);
        assert_eq!(rc, 0, "{name}: rc {rc}, stdout {stdout}");
        // Exact C++ stdout line (frames = cycles / 280896 integer division).
        let golden_wav = std::fs::read(format!("{GOLDEN}/{name}.wav")).unwrap();
        let samples = (golden_wav.len() - 44) / 2;
        let want = format!(
            "ran {} frames, {} cycles, ROM={rom}, png={png_out} (240x160 fb), wav={wav_out} ({samples} samples)\n",
            cycles / 280_896, cycles
        );
        assert_eq!(stdout, want, "{name}: stdout mismatch");
        // WAV: byte-identical to the C++ golden (hand-rolled RIFF layout).
        let got_wav = std::fs::read(&wav_out).unwrap();
        assert_eq!(got_wav, golden_wav, "{name}: WAV bytes differ");
        // PNG: pixel parity (encoders differ, pixels must not).
        let got = decode_png_rgb(&png_out);
        let want_rgb = decode_png_rgb(&format!("{GOLDEN}/{name}.png"));
        assert_eq!(got.len(), want_rgb.len(), "{name}: PNG size");
        if got != want_rgb {
            let first = got.iter().zip(&want_rgb).position(|(a, b)| a != b).unwrap();
            panic!("{name}: PNG pixels differ at byte {first}");
        }
    }
}

/// --trace logs: byte parity with the C++ goldens (recorded WITH --dump-ewram;
/// verified empirically against the C++ CLI before writing this test).
/// Phase 7: every trace under 1 MB is checked in and byte-compared. The three
/// huge ones (fifo_stress 4.3 MB, dma3stream 11 MB, affine 23 MB) stay out of
/// git; those ROMs are covered by cycle+PNG+WAV parity instead.
#[test]
fn trace_parity_dump_ewram() {
    std::fs::create_dir_all(TMP).unwrap();
    for name in [
        "dummy",
        "psg",
        "winfx",
        "keys",
        "scroll",
        "timerscroll",
        "mode4",
        "mode3",
    ] {
        let rom = format!("{ROMS}/{name}.gba");
        let trace_out = format!("{TMP}/{name}_parity.trace.log");
        let (_so, _se, rc) = run(&[
            "--rom",
            &rom,
            "--frames",
            "10",
            "--dump-ewram",
            "--trace",
            &trace_out,
        ]);
        assert_eq!(rc, 0, "{name}: rc");
        let got = std::fs::read_to_string(&trace_out).unwrap();
        let want = std::fs::read_to_string(format!("{GOLDEN}/{name}.trace.log")).unwrap();
        // Goldens were recorded on Linux (LF); on a Windows checkout git
        // may materialise them with CRLF while the CLI writes LF.
        // Compare newline-normalised so the byte-parity check is about
        // content, not about the checkout's line endings.
        let want = want.replace("\r\n", "\n");
        assert_eq!(got, want, "{name}: trace log differs");
    }
}

/// Step 13 bench line (format + presence; timing itself is machine-dependent).
#[test]
fn bench_line_present() {
    let rom = format!("{ROMS}/scroll.gba");
    let (stdout, _se, rc) = run(&["--rom", &rom, "--frames", "10", "--bench"]);
    assert_eq!(rc, 0);
    assert!(stdout.contains("bench: "), "missing bench line: {stdout}");
    assert!(stdout.contains("ms/frame"), "missing ms/frame: {stdout}");
    assert!(
        stdout.contains("real GBA speed"),
        "missing speedup: {stdout}"
    );
}

/// Step 12 savestate round-trip through the CLI (the C++ run-tests.sh
/// acceptance: ref render == half-run + --save-state + --load-state + rest).
#[test]
fn savestate_cli_roundtrip() {
    std::fs::create_dir_all(TMP).unwrap();
    let rom = format!("{ROMS}/scroll.gba");
    let ref_png = format!("{TMP}/ss_ref.png");
    let state = format!("{TMP}/ss.state");
    let rest_png = format!("{TMP}/ss_rest.png");
    let (so1, _se1, rc1) = run(&["--rom", &rom, "--frames", "10", "--png", &ref_png]);
    assert_eq!(rc1, 0, "{so1}");
    let (so2, se2, rc2) = run(&["--rom", &rom, "--frames", "5", "--save-state", &state]);
    assert_eq!(rc2, 0, "{so2}");
    assert!(se2.contains("savestate: wrote"), "stderr: {se2}");
    let (so3, se3, rc3) = run(&[
        "--rom",
        &rom,
        "--load-state",
        &state,
        "--frames",
        "5",
        "--png",
        &rest_png,
    ]);
    assert_eq!(rc3, 0, "{so3}");
    assert!(se3.contains("savestate: loaded"), "stderr: {se3}");
    assert!(se3.contains("resuming at cycle"), "stderr: {se3}");
    let a = decode_png_rgb(&ref_png);
    let b = decode_png_rgb(&rest_png);
    assert_eq!(a, b, "savestate round-trip pixels differ");
}

/// Step 11 cart .sav wiring through the CLI (fresh write + reload read).
#[test]
fn cart_sav_cli_wiring() {
    std::fs::create_dir_all(TMP).unwrap();
    let rom = format!("{ROMS}/cart_sram.gba");
    let sav = format!("{TMP}/cli_cart_sram.sav");
    let _ = std::fs::remove_file(&sav);
    let (stdout, _se, rc) = run(&[
        "--rom", &rom, "--frames", "10", "--save", "sram", "--sav", &sav,
    ]);
    assert_eq!(rc, 0, "{stdout}");
    assert!(stdout.contains("save=sram"), "stdout: {stdout}");
    assert!(std::path::Path::new(&sav).exists(), ".sav not written");
    // Reload: the boot path must load the .sav and report the media.
    let (_so, se, rc2) = run(&["--rom", &rom, "--frames", "2", "--sav", &sav]);
    assert_eq!(rc2, 0);
    assert!(se.contains("sav: loaded"), "stderr: {se}");
    assert!(se.contains("media=sram"), "stderr: {se}");
}

/// Error paths + exit codes (C++ semantics).
#[test]
fn error_paths() {
    let (_so, se, rc) = run(&[]);
    assert_eq!(rc, 2);
    assert!(se.contains("error: --rom is required"), "{se}");
    let (_so, se, rc) = run(&["--bogus"]);
    assert_eq!(rc, 2);
    assert!(se.contains("error: unknown option '--bogus'"), "{se}");
    let (_so, se, rc) = run(&["--rom", "x", "--frames"]);
    assert_eq!(rc, 2);
    assert!(se.contains("error: --frames needs a value"), "{se}");
    let (_so, se, rc) = run(&["--rom", "/nonexistent/nope.gba"]);
    assert_eq!(rc, 1);
    assert!(se.contains("error: cannot load ROM"), "{se}");
}

/// -h/--help exits 0 with the C++ usage text.
#[test]
fn help_exits_zero() {
    let (stdout, _se, rc) = run(&["--help"]);
    assert_eq!(rc, 0);
    assert!(
        stdout.starts_with("gba_cli - headless GBA emulator driver"),
        "{stdout}"
    );
    assert!(stdout.contains("--load-state <p>"), "{stdout}");
}
