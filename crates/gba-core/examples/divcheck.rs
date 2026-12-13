//! Direct CPU-level check of svc_div against the suite's 21 cases.
use gba_core::machine::Machine;

fn main() {
    let cases: &[(i32, i32, i32, i32, i32)] = &[
        (7, 2, 3, 1, 3),
        (-7, 2, -3, -1, 3),
        (7, -2, -3, 1, 3),
        (-7, -2, 3, -1, 3),
        (1, 1, 1, 0, 1),
        (0, 5, 0, 0, 0),
        (0x7FFFFFFF, 1, 0x7FFFFFFF, 0, 0x7FFFFFFF),
        (-0x80000000i32, 1, -0x80000000i32, 0, -0x80000000i32),
        (-0x80000000i32, -1, -0x80000000i32, 0, -0x80000000i32),
        (-1, -1, 1, 0, 1),
        (100, -7, -14, 2, 14),
        (-100, 7, -14, -2, 14),
        (-0x80000000i32, 2, -0x40000000i32, 0, 0x40000000),
        (-0x80000000i32, -2, 0x40000000, 0, 0x40000000),
        (123456, -1000, -123, 456, 123),
        (-123456, 1000, -123, -456, 123),
        (1, -1, -1, 0, 1),
        (0x7FFFFFFF, -1, -0x7FFFFFFF, 0, 0x7FFFFFFF),
        (-0x80000000i32, 0x7FFFFFFF, -1, -1, 1),
        (25, 0, 25, 0, 0),
        (-9, 0, -9, 0, 0),
    ];
    let m = Machine::new();
    let _ = m;
    let mut fails = 0;
    for (i, &(a, b, eq, er, _ea)) in cases.iter().enumerate() {
        let mut cpu = gba_core::cpu::Cpu::default();
        cpu.r[0] = a as u32;
        cpu.r[1] = b as u32;
        cpu.r[3] = 0xCAFE_0000;
        cpu.svc_div();
        let ok = cpu.r[0] == eq as u32 && cpu.r[1] == er as u32;
        if !ok {
            fails += 1;
            println!(
                "case {i}: ({a}, {b}) -> r0={:08x} (exp {:08x}) r1={:08x} (exp {:08x}) r3={:08x}",
                cpu.r[0], eq as u32, cpu.r[1], er as u32, cpu.r[3]
            );
        }
    }
    println!("direct svc_div check: {fails} failures");
}
