//! Zelda Minish Cap boot probe with per-frame PPU/register diagnostics.
//! Runs the machine on a big-stack thread (same as gba-cli/gba-gui) so the
//! release build does not hit STATUS_STACK_OVERFLOW on Windows.
//!
//! usage: zeldaboot <rom> <bios> [frames=300]
use gba_core::machine::{Machine, SavOpts};

fn real_main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 {
        eprintln!("usage: zeldaboot <rom> <bios> [frames=300]");
        std::process::exit(2);
    }
    let rom = &a[1];
    let bios = &a[2];
    let frames: u64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(300);

    let mut m = Machine::new();
    assert!(m.load_bios(bios), "bios load failed");
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(rom, &sav), "boot failed");

    const FRAME: u64 = 280_896;
    let mut cyc = 0u64;
    let mut last_sig = String::new();

    for f in 0..frames {
        cyc += FRAME;
        m.run_to_cycle(cyc, 0);
        if f % 30 == 0 || f == frames - 1 {
            let dispcnt = m.bus.read32(0x0400_0000, 0x0800_0000, false);
            let bg0 = m.bus.read32(0x0400_0008, 0x0800_0000, false);
            let bg1 = m.bus.read32(0x0400_000A, 0x0800_0000, false);
            let bg2 = m.bus.read32(0x0400_000C, 0x0800_0000, false);
            let bg3 = m.bus.read32(0x0400_000E, 0x0800_0000, false);
            let fb = m.fb();
            let mut white = 0u64;
            let mut other = 0u64;
            for &v in fb.iter() {
                if v == 0 { white += 1; } else { other += 1; }
            }
            let mut nonzero_pal = 0u32;
            for i in 0..256 {
                let v = m.bus.read32(0x0500_0000 + i as u32 * 2, 0x0800_0000, false) & 0xFFFF;
                if v != 0 { nonzero_pal += 1; }
            }
            let sig = format!("{:04X}/{:04X}/{:04X}/{:04X}/{:04X}/pal{}", dispcnt, bg0, bg1, bg2, bg3, nonzero_pal);
            println!(
                "f={:4} cyc={:>12} DISPCNT={:04X} bg={:04X}/{:04X}/{:04X}/{:04X} pal_nz={:>3} fb_white={:>6} fb_other={:>6}",
                f, cyc, dispcnt, bg0, bg1, bg2, bg3, nonzero_pal, white, other
            );
            if sig != last_sig { println!("    ^^ register signature changed: {}", sig); last_sig = sig; }
        }
    }
}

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
