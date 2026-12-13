//! Probe: trace instructions around the first svc #6 in a suite ROM.
use gba_core::machine::{Machine, SavOpts};

fn main() {
    let rom = std::env::args()
        .nth(1)
        .unwrap_or("crates/gba-tests/data/swi_div.gba".into());
    let mut m = Machine::new();
    assert!(m.boot(
        &rom,
        &SavOpts {
            path: "/dev/null".into(),
            ..Default::default()
        }
    ));
    let n = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let seen = std::rc::Rc::new(std::cell::Cell::new(false));
    let nn = n.clone();
    let nn_out = n.clone();
    let ss = seen.clone();
    m.cpu.trace_instr = Some(Box::new(
        move |pc: u32, raw: u32, r: &[u32; 16], cpsr: u32| {
            nn.set(nn.get() + 1);
            // ARM SWI: bits[27:24] == 0xF, retail number at bits[23:16].
            // (The old `(raw & 0xFF00) == 0xDF06` arm was always-false --
            // the mask dropped bits the constant needs -- clippy bad_bit_mask.)
            if (((raw >> 24) & 0x0F) == 0x0F && ((raw >> 16) & 0xFF) == 6)
                || ((raw & 0xFF00_0000) == 0xEF00_0000 && (raw >> 16) & 0xFF == 6)
            {
                ss.set(true);
            }
            let idx = r[10];
            if (15..=20).contains(&idx) {
                println!(
                    "IDX {:08x}: pc={:08x} raw={:08x} r4={:08x} r0={:08x} r1={:08x} r3={:08x}",
                    idx, pc, raw, r[4], r[0], r[1], r[3]
                );
            }
            if false {
                let mode = cpsr & 0x1F;
                println!(
                    "pc={:08x} raw={:08x} mode={:02x} r0={:08x} r1={:08x} r3={:08x} lr={:08x}",
                    pc, raw, mode, r[0], r[1], r[3], r[14]
                );
            }
        },
    ));
    m.run_to_cycle(40 * 280_896, 0);
    println!("total instrs: {}", nn_out.get());
}
