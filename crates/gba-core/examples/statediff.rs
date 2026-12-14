// Full-State diff: home (P0) vs BitUnPack detail (P4).
use gba_core::machine::{Machine, SavOpts};
const SUMMARY: u32 = 0x0202_6800;
const UI_MAGIC: u32 = 0x4B4F_4955;
const FRAME: u64 = 280_896;
const KEY_A: u16 = 0x0001;
const KEY_DOWN: u16 = 0x0080;
fn main() {
    let mut m = Machine::new();
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot("/workspace/uploads/ecac6cb4adcc-test_rom.gba", &sav), "boot");
    let mut cyc = 0u64;
    let mut magic = 0u32;
    for _ in 0..3000 {
        magic = m.bus.read32(SUMMARY, 0x0800_0000, false);
        if magic == UI_MAGIC { break; }
        cyc += FRAME; m.run_to_cycle(cyc, 0);
    }
    assert_eq!(magic, UI_MAGIC);
    cyc += 30 * FRAME; m.run_to_cycle(cyc, 0);
    let base = 0x0200_0000u32;
    let mut s0 = vec![0u32; 0x14000 / 4];
    for i in 0..s0.len() { s0[i] = m.bus.read32(base + i as u32 * 4, 0x0800_0000, false); }
    // from home: 9xDOWN (navigate), then A (open BitUnPack detail)
    for _ in 0..9 {
        m.bus.set_key(KEY_DOWN, true); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
        m.bus.set_key(KEY_DOWN, false); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
    }
    m.bus.set_key(KEY_A, true); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
    m.bus.set_key(KEY_A, false); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0); 
    let mut s4 = vec![0u32; s0.len()];
    for i in 0..s4.len() { s4[i] = m.bus.read32(base + i as u32 * 4, 0x0800_0000, false); }
    for i in 0..s0.len() {
        if s0[i] != s4[i] {
            println!("diff @ {:08X}: home={:08X} detail={:08X}", base + i as u32 * 4, s0[i], s4[i]);
        }
    }
}
