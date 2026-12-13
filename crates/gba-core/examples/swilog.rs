//! Log the instructions following each div-sweep SWI (dispatcher + handler + freeze).
//! usage: swilog <rom> <bios> <out.txt> <frames>
use gba_core::machine::{Machine, SavOpts};
use std::cell::Cell;
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let rom = &a[1];
    let bios = &a[2];
    let out = &a[3];
    let frames: u64 = a[4].parse().unwrap();
    let mut m = Machine::new();
    assert!(m.load_bios(bios));
    let sav = SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    };
    assert!(m.boot(rom, &sav));
    let log: std::rc::Rc<std::cell::RefCell<Vec<String>>> =
        std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    {
        let log = log.clone();
        let logging = Cell::new(false);
        let cnt = Cell::new(0u32);
        let calls = Cell::new(0u32);
        m.cpu.trace_instr = Some(Box::new(
            move |pc: u32, raw: u32, r: &[u32; 16], _cpsr: u32| {
                if pc == 0x0800_14b0 {
                    // the svc #6 in the div wrapper: start logging this call
                    logging.set(true);
                    cnt.set(0);
                    let c = calls.get();
                    calls.set(c + 1);
                    if c >= 40 {
                        // only keep detail for calls 40+ (near the freeze)
                        logging.set(false);
                        return;
                    }
                }
                if logging.get() {
                    let c = cnt.get();
                    if c >= 260 {
                        logging.set(false);
                        return;
                    }
                    cnt.set(c + 1);
                    log.borrow_mut().push(format!(
                    "pc={:08x} raw={:08x} r0={:08x} r1={:08x} r2={:08x} r3={:08x} r7={:08x} r11={:08x} r12={:08x} lr={:08x}",
                    pc, raw, r[0], r[1], r[2], r[3], r[7], r[11], r[12], r[14]
                ));
                }
            },
        ));
    }
    m.run_to_cycle(frames * 280_896, 0);
    let mut txt = std::fs::File::create(out).unwrap();
    for line in log.borrow().iter() {
        writeln!(txt, "{}", line).unwrap();
    }
    txt.flush().unwrap();
    println!("done -> {}", out);
}
