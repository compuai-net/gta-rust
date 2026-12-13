//! Phase-5 parity hardening: the savestate blob at frame 100 of scroll.gba
//! must be BYTE-FOR-BYTE identical to the C++ reference's `--save-state`
//! output at the same absolute budget (100 * 280,896 cycles -> the CPU ends
//! at cycle 28,089,601 in both implementations).
//!
//! The golden blob was recorded from the C++ CLI on 2026-12-13:
//!   gba_cli --rom tests/roms/scroll.gba --frames 100 \
//!           --save-state savestate_scroll_f100.bin
//! SHA256 3584cb0e5846ce77629140b6a2f6959ecc28673231daeb68cd0f9bea54776153
//!
//! This is the strongest Phase-5 gate: identical field order, identical
//! little-endian encoding, identical machine state at the save point.

use gba_core::machine::{Machine, SavOpts};
use gba_core::ppu::K_FRAME_CYCLES;

const ROM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data/scroll.gba");
const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/golden/savestate_scroll_f100.bin"
);

#[test]
fn savestate_blob_matches_cpp_byte_for_byte() {
    let h = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            let golden = std::fs::read(GOLDEN).expect("golden blob missing");
            let mut m = Machine::new();
            assert!(m.boot(ROM, &SavOpts::default()), "scroll.gba must load");
            m.run_to_cycle(100 * K_FRAME_CYCLES, 0);
            assert_eq!(m.cpu.cycles, 28_089_601, "same cycle end as the C++ CLI");
            let blob = m.save_state_blob();
            assert_eq!(
                blob.len(),
                golden.len(),
                "blob size differs ({} vs {})",
                blob.len(),
                golden.len()
            );
            // First-difference report (like cmp -l).
            for (i, (&a, &b)) in blob.iter().zip(golden.iter()).enumerate() {
                if a != b {
                    panic!(
                        "blob differs at byte {}: rust=0x{:02x} cpp=0x{:02x}",
                        i, a, b
                    );
                }
            }
            eprintln!(
                "savestate blob: {} bytes byte-identical to the C++ reference",
                blob.len()
            );
        })
        .expect("spawn big-stack thread");
    h.join().expect("parity test panicked");
}
