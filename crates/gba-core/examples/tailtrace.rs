use gba_core::machine::{Machine, SavOpts};
use std::rc::Rc;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut m = Machine::new();
    let sav = SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    };
    assert!(m.boot(&a[1], &sav));
    let ring: Rc<std::cell::RefCell<Vec<(u32, u32)>>> =
        Rc::new(std::cell::RefCell::new(Vec::new()));
    {
        let ring = ring.clone();
        m.cpu.trace_instr = Some(Box::new(
            move |pc: u32, raw: u32, _r: &[u32; 16], _c: u32| {
                let mut g = ring.borrow_mut();
                g.push((pc, raw));
                if g.len() > 400 {
                    g.drain(0..200);
                }
            },
        ));
    }
    m.run_to_cycle(600 * 280_896, 0);
    for (pc, raw) in ring.borrow().iter() {
        println!("pc={:08x} raw={:08x}", pc, raw);
    }
}
