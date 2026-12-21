//! gba-cli -- headless GBA driver (Phase 6: Rust rewrite of
//! gba-emulator/src/cli/main.cpp + the gba.h C-API surface).
//!
//! Argument handling, exit codes, stdout/stderr formats and the bench line
//! are reproduced 1:1 so existing tooling (scripts/run-tests.sh, golden
//! comparisons, compat sweeps) works unchanged against the Rust core.
//!
//! PNG export uses the `png` crate (encoder output differs byte-wise from
//! the C++ stb_image_write stream; pixel parity is the contract -- the
//! cli_parity gate decodes both sides). WAV export is hand-rolled with the
//! exact C++ RIFF/fmt/data layout, so WAV output is BYTE-identical to the
//! C++ goldens (stronger than pixel parity).

use std::io::Write;

use gba_core::driver::{self, Config};
use gba_core::machine::{K_FB_H, K_FB_W};

fn usage() {
    // Exact copy of the C++ usage() text (src/cli/main.cpp).
    print!(
        "gba_cli - headless GBA emulator driver\n\
         \n\
         Usage: gba_cli --rom <file.gba> [options]\n\
         \n\
         Options:\n\
         \x20 -h, --help            show this help\n\
         \x20     --rom <path>      ROM file to run (required)\n\
         \x20     --frames <N>      number of frames to run (default 60)\n\
         \x20     --max-cycles <N>  cycle budget (overrides frames-based budget)\n\
         \x20     --dump-ewram      scripted EWRAM self-test through the Bus\n\
         \x20     --trace <path>    write access/instruction trace log\n\
         \x20     --png <path>      write framebuffer as 240x160 PNG\n\
         \x20     --wav <path>      write audio ring as 48 kHz mono 16-bit WAV\n\
         \x20     --wav-full         with --wav: record the whole run, not only the last 2 s\n\"
         \x20     --sav <path>      cartridge save file (default <rom>.sav)   [Step 11]\n\
         \x20     --sav-state <p>   alias of --sav\n\
         \x20     --save <media>    force save media: sram/flash/eeprom4k/\n\
         \x20     eeprom8k/none (default auto)\n\
         \x20     --sav-size <N>    force backing-store size in bytes (e.g. 128K flash)\n\
         \x20     --save-state <p>  write the full machine state to <p> after the run [Step 12]\n\
         \x20     --load-state <p>  load machine state from <p> at boot, then run --frames more\n\
         \x20     --bios <path>     real GBA BIOS image (emibios/gba_bios.bin); boot enters at 0x00000000\n\
         \x20     --keys <script>   headless key script frame:key[:hold], comma-separated (a b select start up down left right r l)\n\
         \x20     --bench           print wall-clock speed vs. real GBA (Step 13 perf)\n\
         \x20 -- Rust-side extensions:\n\
         \x20     --guard           CPU debug guard: dump full state when the\n\
         \x20                         processor halts / the core sees an error\n\
         \x20                         (log: <rom>.dbglog; exit 5=panic, 6=hard trigger)\n\
         \x20     --guard-log <p>   enable guard with explicit log path\n\
         \x20     --guard-freeze <N>  soft freeze-watchdog threshold in frames (default 240)\n\
         \x20     --guard-spin <N>    spin-watchdog threshold in instructions (default 4M)\n"
    );
}

/// RGB555 (GBA framebuffer/palette word) -> RGB888 triple. The GBA stores
/// 15-bit colour as B bits 0-4, G bits 5-9, R bits 10-14 (GBATEK BGR555).
/// NOTE: R and B were swapped here for a long time (the 2026-12-13
/// 'fix' got it backwards) -- orange sprites rendered blue. Correct
/// mapping: R = bits 0-4, G = bits 5-9, B = bits 10-14 (see PPU
/// apply_fade / obj_flip_test RED=0x001F).
fn rgb555_to_rgb888(v: u32, dst: &mut [u8; 3]) {
    let r5 = v & 0x1F;
    let g5 = (v >> 5) & 0x1F;
    let b5 = (v >> 10) & 0x1F;
    dst[0] = ((r5 << 3) | (r5 >> 2)) as u8;
    dst[1] = ((g5 << 3) | (g5 >> 2)) as u8;
    dst[2] = ((b5 << 3) | (b5 >> 2)) as u8;
}

fn write_png(path: &str, fb: &[u32]) -> bool {
    let mut rgb = vec![0u8; fb.len() * 3];
    for (i, &v) in fb.iter().enumerate() {
        let mut triple = [0u8; 3];
        rgb555_to_rgb888(v, &mut triple);
        rgb[i * 3..i * 3 + 3].copy_from_slice(&triple);
    }
    let file = match std::fs::File::create(path) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let mut enc = png::Encoder::new(file, K_FB_W as u32, K_FB_H as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = match enc.write_header() {
        Ok(w) => w,
        Err(_) => return false,
    };
    w.write_image_data(&rgb).is_ok()
}

/// Byte-exact port of the C++ writeWav(): RIFF/WAVE, canonical 16-byte fmt
/// chunk (PCM, mono, 48 kHz, 16-bit), data chunk. Byte-identical to the C++
/// golden WAVs by construction.
fn write_wav(path: &str, samples: &[i16]) -> bool {
    let rate: u32 = 48000;
    let data_size = (samples.len() as u32) * 2;
    let chunk_size = 36 + data_size;
    let mut out: Vec<u8> = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&chunk_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&(s as u16).to_le_bytes());
    }
    let mut f = match std::fs::File::create(path) {
        Ok(f) => f,
        Err(_) => return false,
    };
    f.write_all(&out).is_ok()
}

fn parse_u32(what: &str, s: &str) -> u32 {
    match s.parse::<u64>() {
        Ok(v) => v as u32,
        Err(_) => {
            eprintln!("error: {} needs a value", what);
            std::process::exit(2);
        }
    }
}

/// Big-stack wrapper: the emulator frame loop recurses deeper than the
/// default 1 MiB Windows thread stack (Zelda/Yoshi/Castlevania all died
/// with a stack overflow on this box), so run main() on a 256 MiB thread.
fn main() {
    let child = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(real_main)
        .expect("spawn big-stack thread");
    match child.join() {
        Ok(()) => {}
        Err(_) => std::process::exit(101),
    }
}

fn real_main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cfg = Config::default();
    let mut have_rom = false;
    // PNG/WAV output paths are CLI-side state (C++ keeps them in gba::Config
    // but gba.cpp never reads them -- main.cpp does the writing).
    let mut png_path = String::new();
    let mut wav_path = String::new();
    let mut trace_out = String::new();

    let mut i = 0;
    while i < args.len() {
        let a = args[i].clone();
        let a = a.as_str();
        macro_rules! need {
            ($what:expr) => {{
                i += 1;
                if i >= args.len() {
                    eprintln!("error: {} needs a value", $what);
                    std::process::exit(2);
                }
                args[i].clone()
            }};
        }
        if a == "-h" || a == "--help" {
            usage();
            return;
        } else if a == "--rom" {
            cfg.rom_path = need!("--rom");
            have_rom = true;
        } else if a == "--frames" {
            cfg.frames = parse_u32("--frames", &need!("--frames"));
        } else if a == "--max-cycles" {
            cfg.max_cycles = parse_u32("--max-cycles", &need!("--max-cycles"));
        } else if a == "--dump-ewram" {
            cfg.dump_ewram = true;
        } else if a == "--trace" {
            let p = need!("--trace");
            cfg.trace_path = p.clone();
            trace_out = p;
        } else if a == "--png" {
            png_path = need!("--png");
        } else if a == "--wav" {
            wav_path = need!("--wav");
        } else if a == "--wav-full" {
            cfg.wav_full = true;
        } else if a == "--sav" || a == "--sav-state" {
            cfg.sav_path = need!(a);
        } else if a == "--save" {
            cfg.save_type = need!("--save");
        } else if a == "--sav-size" {
            cfg.sav_size = parse_u32("--sav-size", &need!("--sav-size"));
        } else if a == "--save-state" {
            cfg.save_state_path = need!("--save-state");
        } else if a == "--load-state" {
            cfg.load_state_path = need!("--load-state");
        } else if a == "--bench" {
            cfg.bench = true;
        } else if a == "--bios" {
            cfg.bios_path = need!("--bios");
        } else if a == "--keys" {
            cfg.key_script = need!("--keys");
        } else if a == "--guard" {
            cfg.guard = true;
        } else if a == "--guard-log" {
            cfg.guard = true;
            cfg.guard_path = need!("--guard-log");
        } else if a == "--guard-freeze" {
            cfg.guard = true;
            cfg.guard_freeze = parse_u32("--guard-freeze", &need!("--guard-freeze"));
        } else if a == "--guard-spin" {
            cfg.guard = true;
            cfg.guard_spin = parse_u32("--guard-spin", &need!("--guard-spin")) as u64;
        } else {
            eprintln!("error: unknown option '{}'", a);
            usage();
            std::process::exit(2);
        }
        i += 1;
    }
    if !have_rom {
        eprintln!("error: --rom is required");
        usage();
        std::process::exit(2);
    }
    if cfg.guard && cfg.guard_path.is_empty() {
        cfg.guard_path = format!("{}.dbglog", cfg.rom_path);
    }

    let (rc, res) = driver::run(&cfg);
    if rc != 0 {
        std::process::exit(rc);
    }
    // Self-checking test ROMs (opcode suite, save round-trip): the ROM
    // stores its verdict in EWRAM; surface failures as a non-zero exit
    // so CI/scripts see an honest pass/fail. A real game never writes
    // the opcode STATE word, so this is a no-op for games.
    if res.case_fail_count > 0 {
        eprintln!("error: {} self-check case(s) FAILED", res.case_fail_count);
        std::process::exit(1);
    }

    if !png_path.is_empty() && !write_png(&png_path, &res.fb) {
        eprintln!("error: cannot write PNG '{}'", png_path);
        std::process::exit(3);
    }
    if !wav_path.is_empty() && !write_wav(&wav_path, &res.audio) {
        eprintln!("error: cannot write WAV '{}'", wav_path);
        std::process::exit(3);
    }

    print!(
        "ran {} frames, {} cycles, ROM={}",
        res.frames, res.cycles, cfg.rom_path
    );
    if !trace_out.is_empty() {
        print!(", trace={}", trace_out);
    }
    if !png_path.is_empty() {
        print!(", png={} (240x160 fb)", png_path);
    }
    if !wav_path.is_empty() {
        print!(", wav={} ({} samples)", wav_path, res.audio.len());
    }
    if !res.save_media.is_empty() && res.save_media != "none" {
        print!(", save={}", res.save_media);
        if res.save_written {
            print!(" (written)");
        }
    }
    println!();

    // Step 13: performance bench. GBA master clock 16.78 MHz, frame =
    // 280,896 cycles (16.74 ms) -> speedup = emulated-seconds / wall.
    if cfg.bench && res.real_seconds > 0.0 {
        let gba_seconds = res.cycles as f64 / 16_780_000.0;
        let speedup = gba_seconds / res.real_seconds;
        let ms_per_frame = if res.frames != 0 {
            res.real_seconds * 1000.0 / res.frames as f64
        } else {
            0.0
        };
        println!(
            "bench: {:.3} s wall for {} frames -> {:.3} ms/frame, {:.2}x real GBA speed",
            res.real_seconds, res.frames, ms_per_frame, speedup
        );
        if ms_per_frame > 16.6 {
            println!(
                "bench: WARN {:.3} ms/frame exceeds the 16.6 ms (60 fps) budget",
                ms_per_frame
            );
        }
    }
}
