//! yossm -- Yoshi state-machine probe: read the VBlank-handler state byte
//! @0x03006af6, the jump table @0x08166b40, and the dispatched handler. Also
//! traces the state byte over frames to see if/where it is stuck.
use gba_core::machine::{Machine, SavOpts};
use gba_core::disasm::thumb_disasm;

const STATE: u32 = 0x03006af6;   // r5(0x03002200) + 0x48f6
const JTAB: u32 = 0x08166b40;    // jump table base
const FLAG: u32 = 0x030069bc;    // main-loop polled flag

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage: yossm <rom>");
    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), force_type: "".into(), force_size: 0 }) { std::process::exit(1); }
    // Run ~30 frames, tracing state byte each VBlank-ish window.
    let mut last_state = u32::MAX;
    let mut frame = 0u64;
    let mut step: u64 = 0;
    while m.cpu.cycles < 30 * 280_896 && step < 200_000_000 {
        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;
        // sample state byte every ~280896 cycles (1 frame)
        if step % 280_896 == 0 {
            frame += 1;
            let st = m.bus.read8(STATE, 0, false) as u32;
            let fl = m.bus.read8(FLAG, 0, false);
            if st != last_state {
                println!("frame {:3}: state={:3} (0x{:02x}) flag={:3}", frame, st, st, fl);
                last_state = st;
            }
        }
    }
    let st = m.bus.read8(STATE, 0, false) as u32;
    println!("\n=== final state byte @ {:08x} = {} ===", STATE, st);
    let target = m.bus.read32(JTAB + st * 4, 0, false);
    println!("=== jump table @ {:08x} (entry[{}] = {:08x}) ===", JTAB, st, target);
    println!("--- dispatched handler (Thumb) @ {:08x} ---", target & !1);
    let mut a = target & !1;
    for _ in 0..40 {
        let hw = m.bus.read16(a, 0, false);
        println!("  {:08x}: {:04x}  {}", a, hw, thumb_disasm(a, hw as u32, 0));
        a += 2;
    }
}
