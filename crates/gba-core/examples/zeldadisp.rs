// Zelda Minish Cap white-screen triage: boot --bios, run N frames, dump the
// display registers + palette + framebuffer statistics.
// usage: zeldadisp <rom> <bios> [frames=300]
use gba_core::machine::{Machine, SavOpts};
const FRAME: u64 = 280_896;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 { eprintln!("usage: zeldadisp <rom> <bios> [frames=300]"); std::process::exit(2); }
    let rom = &a[1]; let bios = &a[2];
    let frames: u64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(300);
    let mut m = Machine::new();
    assert!(m.load_bios(bios), "bios load failed");
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(rom, &sav), "boot failed");
    let mut cyc = 0u64;
    for _ in 0..frames { cyc += FRAME; m.run_to_cycle(cyc, 0); }
    let regs: [( &str, u32 ); 9] = [
        ("DISPCNT 0x04000000", 0x0400_0000),
        ("BG0CNT  0x04000008", 0x0400_0008),
        ("BG1CNT  0x0400000A", 0x0400_000A),
        ("BG2CNT  0x0400000C", 0x0400_000C),
        ("BG3CNT  0x0400000E", 0x0400_000E),
        ("affine  0x04000020", 0x0400_0020),
        ("affine  0x04000024", 0x0400_0024),
        ("affine  0x04000028", 0x0400_0028),
        ("affine  0x0400002C", 0x0400_002C),
    ];
    println!("== after {} frames (cycles={}) ==", frames, cyc);
    for (name, ad) in regs { println!("{} = {:08X}", name, m.bus.read32(ad, 0x0800_0000, false)); }
    println!("-- palette (0x05000000) first 16 halfwords --");
    let mut nz = 0; let mut palsum = 0u64;
    for i in 0..16 {
        let v = m.bus.read32(0x0500_0000 + i as u32 * 2, 0x0800_0000, false) & 0xFFFF;
        if v != 0 { nz += 1; } palsum += v as u64;
        println!("  [{:2}] {:04X}", i, v);
    }
    println!("palette nonzero(first16)={} sum={}", nz, palsum);
    let fb = m.fb();
    let mut white = 0u64; let mut black = 0u64; let mut other = 0u64; let mut mn = u32::MAX; let mut mx = 0u32;
    for &v in fb.iter() {
        if v == 0 { black += 1; } else if (v & 0x7FFF) == 0x7FFF { white += 1; } else { other += 1; }
        let x = v & 0x7FFF; if x < mn { mn = x; } if x > mx { mx = x; }
    }
    println!("-- framebuffer ({}) --", fb.len());
    println!("white(0x7FFF)={} black(0)={} other={} min={:04X} max={:04X}", white, black, other, mn, mx);
    println!("sample: fb[0]={:04X} fb[1]={:04X} fb[60]={:04X} fb[38399]={:04X}", fb[0], fb[1], fb[60], fb[fb.len()-1]);
}
