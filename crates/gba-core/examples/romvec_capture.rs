//! Probe: capture the SWITESTS ROM's Div test vectors at runtime.
//!
//! The ROM's generic Div runner (0x08001428) loads each table entry with
//! `ldm r7, {r0,r1,r2,r3,r7}` at 0x0800149c, then calls `svc #0x60000`
//! at 0x080014b0. The instruction-trace hook fires PRE-execution, so:
//!   * hook at 0x080014a0  => r0=a r1=b r2=exp_q r3=exp_r r7=flag
//!   * hook at 0x080014b4  => r0=measured_q r1=measured_r
//!
//! Usage: romvec_capture <rom> [frames]
use gba_core::machine::{Machine, SavOpts};
use std::cell::RefCell;
use std::rc::Rc;

const KEY_A: u16 = 0x0001;
const KEY_B: u16 = 0x0002;
const KEY_DOWN: u16 = 0x0080;
const KEY_START: u16 = 0x0008;

fn main() {
    let rom = std::env::args().nth(1).unwrap_or_default();
    let frames: u64 = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);
    let mut m = Machine::new();
    assert!(m.boot(
        &rom,
        &SavOpts {
            path: "/dev/null".into(),
            ..Default::default()
        }
    ));

    let caps: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let svc_count = Rc::new(std::cell::Cell::new(0u64));
    let c2 = caps.clone();
    let c3 = svc_count.clone();
    m.cpu.trace_instr = Some(Box::new(
        move |pc: u32, raw: u32, r: &[u32; 16], _cpsr: u32| {
            if (raw & 0xFF00_0000) == 0xEF00_0000 && ((raw >> 16) & 0xFF) == 6 {
                c3.set(c3.get() + 1);
            }
            if pc == 0x0800_14a0 {
                c2.borrow_mut().push(format!(
                    "VEC a={:08x} b={:08x} eq={:08x} er={:08x} flag={:08x}",
                    r[0], r[1], r[2], r[3], r[7]
                ));
            } else if pc == 0x0800_14b4 {
                c2.borrow_mut()
                    .push(format!("MEAS q={:08x} r={:08x}", r[0], r[1]));
            }
        },
    ));

    // Key script: pulse A / DOWN / START periodically to navigate the menu.
    let mut frame = 0u64;
    while frame < frames {
        let f = frame % 60;
        let mut a = false;
        let mut d = false;
        let mut s = false;
        if f == 10 {
            a = true;
        }
        if f == 12 {
            a = false;
        }
        if f == 20 {
            d = true;
        }
        if f == 22 {
            d = false;
        }
        if f == 35 {
            s = true;
        }
        if f == 37 {
            s = false;
        }
        if a {
            m.bus.set_key(KEY_A, true);
        }
        if d {
            m.bus.set_key(KEY_DOWN, true);
        }
        if s {
            m.bus.set_key(KEY_START, true);
        }
        if f == 13 {
            m.bus.set_key(KEY_A, false);
        }
        if f == 23 {
            m.bus.set_key(KEY_DOWN, false);
        }
        if f == 38 {
            m.bus.set_key(KEY_START, false);
        }
        let _ = KEY_B;
        m.run_frame();
        frame += 1;
    }

    let caps = caps.borrow();
    println!("svc#6 words seen: {}", svc_count.get());
    println!("captures: {}", caps.len());
    for (i, c) in caps.iter().enumerate() {
        println!("{:04} {}", i, c);
        if i > 5000 {
            println!("... truncated");
            break;
        }
    }
}
