use gba_core::disasm::arm_disasm;
fn main() {
    let d = std::fs::read("crates/gba-tests/data/intr_wait.gba").unwrap();
    let base = 0x08000000 + 0xC0;
    let mut off = 0xC0;
    while off + 4 <= d.len() {
        let w = u32::from_le_bytes([d[off], d[off+1], d[off+2], d[off+3]]);
        println!("{:08x}: {:08x}  {}", base + (off-0xC0) as u32, w, arm_disasm((base + (off-0xC0) as u32) & !3, w));
        off += 4;
    }
}
