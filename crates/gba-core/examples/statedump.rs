use gba_core::machine::{Machine, SavOpts};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut m = Machine::new();
    let sav = SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    };
    assert!(m.boot(&a[1], &sav));
    m.run_to_cycle(600 * 280_896, 0);
    let (r4, r5, r6, r7, r8, sp, lr, pc) = {
        let r = &m.cpu.r;
        (r[4], r[5], r[6], r[7], r[8], r[13], r[14], r[15])
    };
    println!("r4={r4:08x} r5={r5:08x} r6={r6:08x} r7={r7:08x} r8={r8:08x} sp={sp:08x} lr={lr:08x} pc={pc:08x}");
    if r6 < 0x04000000 {
        let v = m.bus.read16(r6, pc, false);
        println!("[r6] = {v:04x}");
    }
    let mut vals = Vec::new();
    for _ in 0..6 {
        vals.push(format!("{:04x}", m.bus.read16(0x0400_0100, pc, false)));
        m.run_to_cycle(280_896 / 4, 0);
    }
    println!("timer0 over 6 quarter-frames: {vals:?}");
}
