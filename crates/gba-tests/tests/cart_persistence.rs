//! Phase-5 gate: cart-ROM persistence (Rust port of the stateful cart section
//! of the C++ `scripts/run-tests.sh`: fresh run paints GREEN, a reload with
//! the written .sav paints BLUE -- the save survived).
//!
//! Reference colors captured from the C++ build (2026-12-13,
//! `gba_cli --rom tests/roms/cart_<m>.gba --frames 10 --sav <tmp> --png ...`,
//! pixel p{120,20}):
//!   fresh  = srgb(0,255,0)  -> RGB555 word 0x03E0 (g5=31)
//!   reload = srgb(0,0,255)  -> BGR555 word 0x001F (r5=31; the ROM paints
//!     bits 0-4, which are RED in BGR555 -- the 'BLUE' acceptance name
//!     came from the swapped-channel C++ converter)
//! FRAMES=10 like the C++ default (run-tests.sh FRAMES:-10). The C++
//! acceptance is one GREEN/BLUE pixel pair per media (run-tests.sh lines
//! 94-104); this harness checks 5 per media (15 total): fresh pixel,
//! flush_sav wrote a file, sav_loaded on reload, reload pixel BLUE, and
//! a second reload matching the first (persistence across generations).
//!
//! STACK NOTE: `Machine` is ~554 KB (Bus 404 KB + PPU 150 KB). The test
//! harness thread default stack (~2 MB) cannot host several concurrent
//! Machines, so the work runs on a thread with an explicit 64 MB stack.

use gba_core::machine::{Machine, SavOpts};
use gba_core::ppu::K_FRAME_CYCLES;

const FRAMES: u64 = 10;
const FB_W: usize = 240;
const PIX: usize = 20 * FB_W + 120; // pixel p{120,20}
const GREEN555: u32 = 0x03E0;
const BLUE555: u32 = 0x001F;

fn persistence(media: &str, ck: &mut (u32, u32)) {
    let rom = concat!(env!("CARGO_MANIFEST_DIR"), "/data/cart_").to_string() + media + ".gba";
    let sav = concat!(env!("CARGO_MANIFEST_DIR"), "/.cart_persist_").to_string() + media + ".sav";
    std::fs::remove_file(&sav).ok(); // start fresh

    // --- fresh run: writes the cart -> GREEN, flush_sav writes the .sav ----
    let fresh;
    {
        let mut m = Machine::new();
        assert!(
            m.boot(
                &rom,
                &SavOpts {
                    path: sav.clone(),
                    ..Default::default()
                }
            ),
            "boot cart_{}",
            media
        );
        m.run_to_cycle(FRAMES * K_FRAME_CYCLES, 0);
        fresh = m.fb()[PIX];
        ck.0 += 1;
        if fresh != GREEN555 {
            ck.1 += 1;
            eprintln!(
                "FAIL cart_{}: fresh pixel = 0x{:04X}, expected GREEN 0x03E0",
                media, fresh
            );
        }
        ck.0 += 1;
        if !m.flush_sav() {
            ck.1 += 1;
            eprintln!("FAIL cart_{}: flush_sav did not write a file", media);
        }
    } // m dropped here -- only one Machine alive at a time

    // --- reload 1: boot loads the .sav -> BLUE ------------------------------
    {
        let mut r1 = Machine::new();
        assert!(
            r1.boot(
                &rom,
                &SavOpts {
                    path: sav.clone(),
                    ..Default::default()
                }
            ),
            "reload boot cart_{}",
            media
        );
        ck.0 += 1;
        if !r1.sav_loaded {
            ck.1 += 1;
            eprintln!("FAIL cart_{}: sav_loaded must be true after flush", media);
        }
        r1.run_to_cycle(FRAMES * K_FRAME_CYCLES, 0);
        let reload1 = r1.fb()[PIX];
        ck.0 += 1;
        if reload1 != BLUE555 {
            ck.1 += 1;
            eprintln!(
                "FAIL cart_{}: reload pixel = 0x{:04X}, expected BLUE 0x001F (fresh=0x{:04X})",
                media, reload1, fresh
            );
        }

        // --- reload 2: persistence across another generation ----------------
        // (fresh Machine after r1 is dropped)
        {
            let mut r2 = Machine::new();
            assert!(
                r2.boot(
                    &rom,
                    &SavOpts {
                        path: sav.clone(),
                        ..Default::default()
                    }
                ),
                "reload2 boot cart_{}",
                media
            );
            r2.run_to_cycle(FRAMES * K_FRAME_CYCLES, 0);
            ck.0 += 1;
            if r2.fb()[PIX] != reload1 {
                ck.1 += 1;
                eprintln!(
                    "FAIL cart_{}: second reload differs (not persistent)",
                    media
                );
            }
        }
    }

    std::fs::remove_file(&sav).ok();
}

fn run_all() -> Result<(), String> {
    let mut ck = (0u32, 0u32); // (checks, failures) -- 6 per media
    for media in ["sram", "flash", "eeprom"] {
        persistence(media, &mut ck);
    }
    eprintln!(
        "cart_persistence: {} checks, {} failures (C++ acceptance: GREEN/BLUE per media)",
        ck.0, ck.1
    );
    if ck.0 != 15 {
        return Err(format!("check count {} != 15", ck.0));
    }
    if ck.1 != 0 {
        return Err(format!("{} persistence checks failed", ck.1));
    }
    Ok(())
}

#[test]
fn cart_rom_persistence_green_blue() {
    // 64 MB stack: three sequential ~554 KB Machines + harness frames.
    let h = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(run_all)
        .expect("spawn big-stack thread");
    match h.join() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => panic!("cart persistence: {}", e),
        Err(p) => std::panic::resume_unwind(p),
    }
}
