//! Overall coverage inventory (meta-test).
//!
//! Pins the coverage matrix documented in `docs/COVERAGE.md`: if a covered
//! hardware component, golden ROM, MMIO device group, or test category
//! disappears from the tree, this test fails so the documentation cannot
//! silently drift away from reality.

use gba_core::mmio::{Mmio, KTABLE};

/// Every major GBA peripheral group must be declared in the 97-entry
/// registry (GBATEK 1:1 port of the C++ mmio_table.inc).
#[test]
fn mmio_device_surface() {
    let names: Vec<&str> = KTABLE.iter().map(|r| r.name).collect();
    assert_eq!(names.len(), 97, "registry size must stay 97");
    let required: &[&str] = &[
        // Display / PPU
        "DISPCNT",
        "DISPSTAT",
        "VCOUNT",
        "BG0CNT",
        "BG1CNT",
        "BG2CNT",
        "BG3CNT",
        "BG0HOFS",
        "BG0VOFS",
        "BG2PA",
        "BG2X",
        "BG3Y",
        "WIN0H",
        "WIN0V",
        "WIN1H",
        "WIN1V",
        "WININ",
        "WINOUT",
        "MOSAIC",
        "BLDCNT",
        "BLDY",
        "BLDALPHA",
        "WAITCNT",
        // Timers
        "TM0CNT_L",
        "TM0CNT_H",
        "TM1CNT_L",
        "TM1CNT_H",
        "TM2CNT_L",
        "TM2CNT_H",
        "TM3CNT_L",
        "TM3CNT_H",
        "RCNT",
        // DMA (all 4 channels, all 4 registers)
        "DMA0SAD",
        "DMA0DAD",
        "DMA0CNT_L",
        "DMA0CNT_H",
        "DMA1SAD",
        "DMA1DAD",
        "DMA1CNT_L",
        "DMA1CNT_H",
        "DMA2SAD",
        "DMA2DAD",
        "DMA2CNT_L",
        "DMA2CNT_H",
        "DMA3SAD",
        "DMA3DAD",
        "DMA3CNT_L",
        "DMA3CNT_H",
        // Interrupts / system
        "IME",
        "IF",
        "IE",
        "POSTFLG",
        "HALTCNT",
        // Input
        "KEYCNT",
        "KEYINPUT",
        "JOYCNT",
        "JOY_RECV",
        "JOY_TRANS",
        "SIOCNT",
        "SIODATA8",
        "SIODATA32",
        "SIOMLT_SEND",
        // Sound
        "SOUND1CNT_L",
        "SOUND1CNT_H",
        "SOUND1CNT_X",
        "SOUND2CNT_L",
        "SOUND2CNT_H",
        "SOUND3CNT_L",
        "SOUND3CNT_H",
        "SOUND3CNT_X",
        "SOUND4CNT_L",
        "SOUND4CNT_H",
        "SOUNDCNT_L",
        "SOUNDCNT_H",
        "SOUNDCNT_X",
        "FIFO_A",
        "FIFO_B",
    ];
    for req in required {
        assert!(names.contains(req), "MMIO registry lost device {req}");
    }
    // Spot-check that find() resolves the live path (registry -> Mmio).
    let m = Mmio::new();
    assert!(m.read(0x0400_0000, 2).is_some(), "DISPCNT readable");
    assert!(m.read(0x0400_0130, 2).is_some(), "KEYINPUT readable");
    assert!(m.read(0x0400_0060, 4).is_some(), "FIFO_A readable");
}

/// All golden/test ROMs must stay present (PPU modes, cart media, SWI,
/// APU, keys, DMA stream) plus the C++ MMIO table parity source.
#[test]
fn golden_rom_inventory() {
    let data = concat!(env!("CARGO_MANIFEST_DIR"), "/data/");
    let roms = [
        "affine",
        "cart_eeprom",
        "cart_flash",
        "cart_sram",
        "dma3stream",
        "dummy",
        "fifo_stress",
        "keys",
        "mode3",
        "mode4",
        "psg",
        "scroll",
        "swi_div",
        "swi_div_thumb",
        "timerscroll",
        "winfx",
    ];
    for r in roms {
        let path = format!("{data}{r}.gba");
        let md =
            std::fs::metadata(&path).unwrap_or_else(|e| panic!("golden ROM {r}.gba missing: {e}"));
        assert!(
            md.len() >= 512,
            "{r}.gba suspiciously small: {} bytes",
            md.len()
        );
    }
    assert!(
        std::path::Path::new(&format!("{data}mmio_table.inc")).exists(),
        "C++ mmio_table.inc parity source missing"
    );
}

/// Every test category file must stay present. Deleting a test file is a
/// coverage regression -- this fails loudly.
#[test]
fn test_category_inventory() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
    let files = [
        "gba-cli/tests/cli_parity.rs",
        "gba-core/tests/apu_parity.rs",
        "gba-core/src/cpu.rs", // unit tests inside the CPU module
        "gta-log/tests/logging.rs",
        "gba-tests/tests/audio_ring.rs",
        "gba-tests/tests/bus_mmio.rs",
        "gba-tests/tests/cart_persistence.rs",
        "gba-tests/tests/cart_save.rs",
        "gba-tests/tests/cpu_arm.rs",
        "gba-tests/tests/cpu_thumb.rs",
        "gba-tests/tests/coverage_inventory.rs",
        "gba-tests/tests/golden_render.rs",
        "gba-tests/tests/golden_smoke.rs",
        "gba-tests/tests/machine_boot.rs",
        "gba-tests/tests/savestate_blob_parity.rs",
        "gba-tests/tests/savestate_rt.rs",
        "gba-tests/tests/swi_div_cpu.rs",
        "gba-tests/tests/swi_rom_vectors.rs",
        "gba-tests/tests/swi_suite.rs",
        "gba-tests/tests/thumb_imm_offsets.rs",
        "gba-tests/tests/trace_contract.rs",
    ];
    for f in files {
        let path = format!("{root}/{f}");
        assert!(
            std::path::Path::new(&path).exists(),
            "test category {f} vanished -- coverage regressed"
        );
    }
}

/// The native SWI surface is exactly #6 (Div) -- see docs/swi-gap-report.md
/// for the open backlog. Pin that the one implemented service still works.
#[test]
fn swi_surface_div_native() {
    let mut cpu = gba_core::cpu::Cpu::default();
    cpu.r[0] = 100;
    cpu.r[1] = 7;
    cpu.r[3] = 0xCAFE_0000;
    cpu.svc_div();
    assert_eq!(cpu.r[0], 14, "100/7 quotient");
    assert_eq!(cpu.r[1], 2, "100%7 remainder");
    assert_eq!(cpu.r[3], 14, "r3 = |q|");
}
