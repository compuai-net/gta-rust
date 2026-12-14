//! texdbg -- debug dump for data/texture_test.gba (no BIOS).
use gba_core::machine::{Machine, SavOpts};

fn main() {
    let mut m = Machine::new();
    let rom = "/workspace/gta-rust/crates/gba-tests/data/texture_test.gba".to_string();
    assert!(m.boot(&rom, &SavOpts::default()), "boot failed");
    m.bus.texwatch_enable();
    m.run_to_cycle(3 * 280_896, 0);
    println!("flag(0x02000200)   = {:04X}", m.bus.read16(0x0200_0200, 0, false));
    println!("vram sentinel      = {:08X} (want 5A5A5A5A)", m.bus.read32(0x0601_0100, 0, false));
    println!("vram payload[63]   = {:08X}", m.bus.read32(0x0601_00FC, 0, false));
    println!("pal sentinel       = {:08X} (want 3C3C3C3C)", m.bus.read32(0x0500_0220, 0, false));
    println!("pal payload[15]    = {:04X} (want 7C0F)", m.bus.read16(0x0500_021E, 0, false));
    println!("vram first words   :");
    for i in 0..4 {
        println!("  [{i}] {:08X}", m.bus.read32(0x0601_0000 + 4 * i, 0, false));
    }
    println!("pal entries 256..  :");
    for i in 0..4 {
        println!("  [{i}] {:04X}", m.bus.read16(0x0500_0200 + 2 * i, 0, false));
    }
    let fb = m.fb();
    println!("fb[0]              = {:04X} (want 03E0 green)", fb[0] & 0x7FFF);
    println!("fb[32778]          = {:04X} (want 2BC6 = px10)", fb[32768 + 10] & 0x7FFF);
    println!("--- texwatch events ---");
    for e in m.bus.texwatch_take() {
        println!("{e:?}");
    }
}
