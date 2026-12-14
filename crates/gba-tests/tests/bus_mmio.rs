//! Bus + MMIO registry parity tests (Phase 4).
//!
//! Ports of the C++ `tests/mmio_test.cpp` registry / reset-values /
//! access-semantics / loop-trace sections (the timer section of that file
//! rides with the Phase 5 timer port), plus region-map, HALT/key, APU
//! routing and a hard table-parity gate against the verbatim C++
//! `mmio_table.inc` (copied to `crates/gba-tests/data/`).

use gba_core::bus::{Bus, MemBus, MemTrace};
use gba_core::cart_save::CartMedia;
use gba_core::mmio::{Mmio, MmioAccess, IO_BASE, KTABLE};

const PC: u32 = 0x0800_0000;

// ------------------------------------------------------------- registry
#[test]
fn registry_sanity() {
    assert_eq!(
        Mmio::reg_count(),
        97,
        "registry must hold the 97 parsed GBATEK entries"
    );
    // Spot-check a few known names via find().
    let expect: [(u32, &str, u8, MmioAccess); 6] = [
        (0x04000000, "DISPCNT", 2, MmioAccess::Rw),
        (0x04000006, "VCOUNT", 2, MmioAccess::Ro),
        (0x04000010, "BG0HOFS", 2, MmioAccess::Wo),
        (0x04000130, "KEYINPUT", 2, MmioAccess::Ro),
        (0x04000200, "IE", 2, MmioAccess::Rw),
        (0x04000300, "POSTFLG", 1, MmioAccess::Rw),
    ];
    for (addr, name, size, acc) in expect {
        let r = Mmio::find(addr).expect("find() must locate declared register");
        assert_eq!(r.name, name, "name matches GBATEK");
        assert_eq!(r.size, size, "size matches GBATEK");
        assert_eq!(r.access, acc, "access matches GBATEK");
    }
    // Every declared register must sit inside the IO window; reads below /
    // above the window are rejected.
    let m = Mmio::new();
    assert!(m.read(0x04000000, 2).is_some(), "read inside window OK");
    assert!(
        m.read(0x03FFFFFC, 1).is_none(),
        "read below window rejected"
    );
    assert!(
        m.read(0x04000400, 1).is_none(),
        "read above window rejected"
    );
}

// -------------------------------------------------------- reset values
// Sampled list; sources in docs/mmio-registers.md (GBATEK citations).
#[test]
fn reset_values() {
    let mut bus = Bus::new();
    let rw16: [(u32, u16, &str); 7] = [
        (0x04000000, 0x0000, "DISPCNT reset 0x0000 (mode 0)"),
        (0x04000004, 0x0000, "DISPSTAT reset 0x0000 (no flags)"),
        (0x04000006, 0x0000, "VCOUNT reset 0 (LY starts at 0)"),
        (0x04000200, 0x0000, "IE reset 0x0000"),
        (0x04000202, 0x0000, "IF reset 0x0000"),
        (0x04000204, 0x0000, "WAITCNT reset 0x0000"),
        (0x04000208, 0x0000, "IME reset 0 (BIOS EI later)"),
    ];
    for (addr, val, what) in rw16 {
        assert_eq!(bus.read16(addr, PC, false), val, "reset {what}");
    }
    // POSTFLG: GBATEK "After initial reset, the GBA BIOS initializes the
    // register to 01h".
    assert_eq!(
        bus.read8(0x04000300, PC, false),
        0x01,
        "POSTFLG reset 0x01 (GBATEK)"
    );
    // KEYINPUT idle: "0=Pressed, 1=Released", bits 10-15 unused => 0x03FF.
    assert_eq!(
        bus.read16(0x04000130, PC, false),
        0x03FF,
        "KEYINPUT idle read 0x03FF"
    );
}

// --------------------------------------------------- access semantics
#[test]
fn access_semantics() {
    let mut bus = Bus::new();
    // RW round-trips at 8/16/32-bit width.
    bus.write16(0x04000008, 0xABCD, PC); // BG0CNT
    assert_eq!(
        bus.read16(0x04000008, PC, false),
        0xABCD,
        "BG0CNT 16-bit round-trip"
    );
    bus.write8(0x04000008, 0x34, PC);
    assert_eq!(
        bus.read8(0x04000008, PC, false),
        0x34,
        "BG0CNT 8-bit write visible"
    );
    assert_eq!(
        bus.read16(0x04000008, PC, false) & 0xFF,
        0x34,
        "byte write keeps high byte"
    );
    bus.write32(0x04000028, 0x11223344, PC); // BG2X (size 4, WO)
    assert_eq!(
        bus.read32(0x04000028, PC, false),
        0x11223344,
        "BG2X 32-bit round-trip (WO stub readable)"
    );
    // RO: writes ignored (VCOUNT, KEYINPUT).
    bus.write16(0x04000006, 0xFFFF, PC);
    assert_eq!(
        bus.read16(0x04000006, PC, false),
        0x0000,
        "VCOUNT write ignored (RO)"
    );
    bus.write16(0x04000130, 0x0000, PC);
    assert_eq!(
        bus.read16(0x04000130, PC, false),
        0x03FF,
        "KEYINPUT write ignored (RO)"
    );
    // IF write-1-to-clear (GBATEK), exercised via the device hook raiseIrq().
    let mut mm = Mmio::new();
    mm.raise_irq(0x0001); // V-Blank flag set
    assert_eq!(
        mm.read(0x04000202, 2).unwrap(),
        0x0001,
        "raiseIrq sets IF bit"
    );
    mm.write(0x04000202, 2, 0x0001); // ack: write 1 clears
    assert_eq!(
        mm.read(0x04000202, 2).unwrap(),
        0x0000,
        "IF write-1-to-clear"
    );
    // Unknown IO byte: must not crash, reads 0xFF-ish, writes dropped.
    const UNK: u32 = 0x040003FC;
    assert!(Mmio::find(UNK).is_none(), "0x040003FC is undeclared");
    assert_eq!(
        bus.read8(UNK, PC, false),
        0xFF,
        "unknown IO reads 0xFF (no crash)"
    );
    bus.write8(UNK, 0x5A, PC);
    assert_eq!(bus.read8(UNK, PC, false), 0xFF, "unknown IO write dropped");
}

// --------------------------------------------------------- loop trace
// "Trace log shows every access with PC context" (Step 03 acceptance).
// Without a CPU, a loop of synthetic accesses through the real Bus stands
// in for a loop ROM: same registry, same trace plumbing (the C++ test uses
// a TraceSink file; the Rust test captures the MemTrace stream directly).
#[test]
fn loop_trace() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let mut bus = Bus::new();
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&events);
    bus.set_mem_trace(move |t: &MemTrace| sink.borrow_mut().push(*t));

    const LOOP: [(u32, u8); 12] = [
        (0x04000000, 2),
        (0x04000004, 2),
        (0x04000006, 2),
        (0x04000008, 2),
        (0x04000010, 2),
        (0x04000028, 4),
        (0x04000130, 2),
        (0x04000200, 2),
        (0x04000202, 2),
        (0x04000208, 2),
        (0x04000300, 1),
        (0x04000301, 1),
    ];
    for iter in 0..16u32 {
        let pc = PC + iter * 0x40; // synthetic ARM PC
        for &(addr, size) in LOOP.iter() {
            match size {
                1 => {
                    bus.write8(addr, iter as u8, pc);
                    let _ = bus.read8(addr, pc, true);
                }
                2 => {
                    bus.write16(addr, (iter * 0x111) as u16, pc);
                    let _ = bus.read16(addr, pc, true);
                }
                _ => {
                    bus.write32(addr, 0xDEADBEEF + iter, pc);
                    let _ = bus.read32(addr, pc, true);
                }
            }
        }
    }
    let events = events.borrow();
    // 16 iters x 12 regs, each a write + a read.
    assert_eq!(
        events.len(),
        16 * 12 * 2,
        "16 iters x 12 regs: R and W counts"
    );
    let mut saw_r = [false; 12];
    let mut saw_w = [false; 12];
    for e in events.iter() {
        assert!(
            (IO_BASE..IO_BASE + 0x400).contains(&e.addr),
            "every traced access is MMIO (C++ classified < 0x04000400)"
        );
        assert!(
            e.pc >= PC && e.pc < PC + 16 * 0x40,
            "every line carries PC context"
        );
        for (i, &(addr, _)) in LOOP.iter().enumerate() {
            if e.addr == addr {
                if e.is_write {
                    saw_w[i] = true;
                } else {
                    saw_r[i] = true;
                }
            }
        }
    }
    for i in 0..12 {
        assert!(
            saw_r[i] && saw_w[i],
            "each sampled register appears as R and W"
        );
    }
}

// ------------------------------------------------------- region map
#[test]
fn bios_shim_region() {
    let mut bus = Bus::new();
    assert_eq!(bus.read32(0x00000000, PC, false), 0xE1B0F00E, "vector 0");
    assert_eq!(
        bus.read32(0x0000001C, PC, false),
        0xEA000047,
        "IRQ dispatch vector"
    );
    // Handler block at 0x140 + literal pool at 0x160 (addresses per the
    // generated bios_shim.inc; the vector at 0x18 branches to 0x140). An
    // earlier version of this test pinned the block at 0x100/0x120 -- it
    // encoded the very transcription bug it should have caught.
    assert_eq!(
        bus.read32(0x00000140, PC, false),
        0xE92D500F,
        "IRQ handler prologue"
    );
    assert_eq!(
        bus.read32(0x00000160, PC, false),
        0x03007FFC,
        "literal pool: handler-ptr address"
    );
    assert_eq!(
        bus.read32(0x00000200, PC, false),
        0,
        "0x200..0x3FFF unused -> 0"
    );
    assert_eq!(
        bus.read16(0x00000002, PC, false),
        0xE1B0,
        "halfword select by a&2"
    );
    assert_eq!(bus.read8(0x00000001, PC, false), 0xF0, "byte 1 LE");
    assert_eq!(bus.read8(0x00000003, PC, false), 0xE1, "byte 3 LE");
    bus.write32(0x00000000, 0xDEADBEEF, PC);
    assert_eq!(
        bus.read32(0x00000000, PC, false),
        0xE1B0F00E,
        "BIOS is read-only"
    );
}

#[test]
fn iwram_mirror_region() {
    let mut bus = Bus::new();
    bus.write32(0x03007F00, 0xAABBCCDD, PC);
    assert_eq!(bus.read32(0x03007F00, PC, false), 0xAABBCCDD);
    assert_eq!(
        bus.read32(0x03FFFF00, PC, false),
        0xAABBCCDD,
        "mirror of 03007F00"
    );
    assert_eq!(bus.read8(0x03FFFF03, PC, false), 0xAA, "mirror byte 3");
    assert_eq!(
        bus.read16(0x03FFFF01, PC, false),
        0xBBCC,
        "unaligned mirror halfword"
    );
    bus.write8(0x03007FF8, 0x42, PC);
    assert_eq!(
        bus.read8(0x03FFFFF8, PC, false),
        0x42,
        "mirror byte 03007FF8 -> 03FFFFF8"
    );
}

#[test]
fn ewram_palette_vram_oam_regions() {
    let mut bus = Bus::new();
    // EWRAM + its 8M mirror (index a & 0x3FFFF).
    bus.write32(0x02000000, 0x12345678, PC);
    assert_eq!(bus.read32(0x02000000, PC, false), 0x12345678);
    assert_eq!(bus.read16(0x02000000, PC, false), 0x5678);
    assert_eq!(bus.read8(0x02000002, PC, false), 0x34);
    assert_eq!(
        bus.read32(0x02040000, PC, false),
        0x12345678,
        "EWRAM mirror alias"
    );
    // Region-end word stays in-region.
    bus.write32(0x0203FFFC, 0xDEADBEEF, PC);
    assert_eq!(bus.read32(0x0203FFFC, PC, false), 0xDEADBEEF);
    // Palette: halfword zero-extends to 32-bit; byte writes pick the half.
    bus.write16(0x05000000, 0x1234, PC);
    assert_eq!(bus.read16(0x05000000, PC, false), 0x1234);
    assert_eq!(
        bus.read32(0x05000000, PC, false),
        0x00001234,
        "palette read zero-extends"
    );
    bus.write8(0x05000001, 0x99, PC);
    assert_eq!(
        bus.read16(0x05000000, PC, false),
        0x9934,
        "odd byte writes the high half"
    );
    bus.write8(0x05000000, 0x78, PC);
    assert_eq!(
        bus.read16(0x05000000, PC, false),
        0x9978,
        "even byte writes the low half"
    );
    bus.write16(0x05000002, 0xABCD, PC);
    assert_eq!(bus.read16(0x05000002, PC, false), 0xABCD, "palette entry 1");
    // VRAM (96K flat).
    bus.write32(0x06000000, 0xDEADBEEF, PC);
    assert_eq!(bus.read32(0x06000000, PC, false), 0xDEADBEEF);
    assert_eq!(bus.read16(0x06000000, PC, false), 0xBEEF);
    bus.write8(0x06017FFF, 0x5A, PC);
    assert_eq!(bus.read8(0x06017FFF, PC, false), 0x5A, "VRAM last byte");
    // OAM (1K).
    bus.write32(0x07000000, 0x11223344, PC);
    assert_eq!(bus.read32(0x07000000, PC, false), 0x11223344);
    bus.write8(0x070003FF, 0x5A, PC);
    assert_eq!(bus.read8(0x070003FF, PC, false), 0x5A, "OAM last byte");
}

#[test]
fn rom_region_and_mirroring() {
    let mut bus = Bus::new();
    bus.load_rom_bytes((0..32u8).collect());
    assert_eq!(bus.rom_size(), 32);
    assert_eq!(bus.read8(0x08000005, PC, false), 5);
    assert_eq!(bus.read16(0x08000000, PC, false), 0x0100);
    assert_eq!(bus.read32(0x08000000, PC, false), 0x03020100);
    assert_eq!(
        bus.read32(0x08000001, PC, false),
        0x04030201,
        "unaligned ROM word (byte-wise like C++)"
    );
    assert_eq!(
        bus.read8(0x08000020, PC, false),
        0,
        "ROM mirrors by romSize (idx % 32)"
    );
    assert_eq!(bus.read8(0x08000021, PC, false), 1);
    bus.write32(0x08000000, 0xFFFFFFFF, PC);
    assert_eq!(
        bus.read32(0x08000000, PC, false),
        0x03020100,
        "ROM writes ignored"
    );
    // Empty ROM: deterministic 0 (C++ is UB here -- documented deviation).
    let mut empty = Bus::new();
    assert_eq!(empty.read32(0x08000000, PC, false), 0);
}

#[test]
fn load_rom_from_disk() {
    let path = std::env::temp_dir().join("gta_rust_bus_mmio_test.rom");
    std::fs::write(&path, vec![0x12, 0x34, 0x56, 0x78]).unwrap();
    let mut bus = Bus::new();
    assert!(bus.load_rom(path.to_str().unwrap()), "load_rom OK");
    assert_eq!(bus.read32(0x08000000, PC, false), 0x78563412);
    assert!(
        !bus.load_rom("/nonexistent/gba.rom"),
        "missing file -> false"
    );
    std::fs::write(&path, b"").unwrap();
    assert!(
        !bus.load_rom(path.to_str().unwrap()),
        "empty file -> false (C++ size > 0)"
    );
    std::fs::remove_file(&path).ok();
}

#[test]
fn open_bus_and_cart_stubs() {
    let mut bus = Bus::new();
    assert_eq!(
        bus.read32(0x02800000, PC, false),
        0,
        "unused region reads open-bus 0"
    );
    assert_eq!(
        bus.read16(0x04000700, PC, false),
        0,
        "IO window upper gap reads 0"
    );
    assert_eq!(bus.read8(0x0C000000, PC, false), 0);
    assert_eq!(bus.read32(0x00004000, PC, false), 0, "past BIOS shim -> 0");
    // Cart SRAM window: media None -> reads 0x00; the first WRITE sniffs
    // SRAM and stores (Phase 5, C++ parity: sniff happens on writes only).
    assert_eq!(bus.read32(0x0E000000, PC, false), 0);
    assert_eq!(bus.read8(0x0E00FFFF, PC, false), 0);
    assert_eq!(
        bus.cart_save().media(),
        CartMedia::None,
        "reads do NOT sniff (C++)"
    );
    bus.write8(0x0E000000, 0xFF, PC);
    assert_eq!(
        bus.cart_save().media(),
        CartMedia::Sram,
        "write sniffs SRAM"
    );
    assert_eq!(
        bus.read8(0x0E000000, PC, false),
        0xFF,
        "SRAM stores the write (fresh store = 0xFF erased)"
    );
    // EEPROM DMA3 window: idle poll returns bit0=1 (GBATEK).
    assert_eq!(bus.read16(0x0DFFFF00, PC, false), 1);
    assert_eq!(
        bus.read32(0x0DFFFF00, PC, false),
        0x00010001,
        "two idle pops like C++"
    );
    // Write on the EEPROM window sniffs Eeprom4K and feeds the bitstream
    // (two halfword pops, C++ write32 parity); reads keep polling ready=1.
    bus.write32(0x0DFFFF00, 0x1234, PC);
    // CARTCNT (Step 11): default 1 = unlocked, truncates to 8-bit.
    assert_eq!(bus.read16(0x040000F8, PC, false), 1);
    bus.write16(0x040000F8, 0x0081, PC);
    assert_eq!(
        bus.read16(0x040000F8, PC, false),
        0x81,
        "CARTCNT truncates to 8-bit"
    );
}

// ------------------------------------------------- HALT latch and keys
#[test]
fn halt_latch_and_keys() {
    let mut bus = Bus::new();
    assert!(!bus.consume_halt());
    bus.write8(0x04000301, 0x01, PC); // bit0=1: no halt
    assert!(!bus.consume_halt());
    bus.write8(0x04000301, 0x00, PC); // bit0=0: halt requested
    assert!(bus.consume_halt(), "HALTCNT bit0=0 latches a halt request");
    assert!(!bus.consume_halt(), "halt request is consumed once");
    bus.write16(0x04000301, 0x0000, PC);
    assert!(bus.consume_halt());
    // Keys (Step 14): 0=pressed; idle reproduces 0x03FF exactly.
    assert_eq!(bus.read16(0x04000130, PC, false), 0x03FF);
    bus.set_key(1 << 0, true); // A
    assert_eq!(bus.read16(0x04000130, PC, false), 0x03FE);
    bus.set_key(1 << 8, true); // R
    assert_eq!(bus.read16(0x04000130, PC, false), 0x02FE);
    bus.set_key(1 << 0, false); // release A
    assert_eq!(bus.read16(0x04000130, PC, false), 0x02FF);
    bus.set_key(1 << 8, false);
    assert_eq!(
        bus.read16(0x04000130, PC, false),
        0x03FF,
        "idle reproduces 0x03FF"
    );
}

// ------------------------------------------------------ APU routing
#[test]
fn sound_window_routing() {
    let mut bus = Bus::new();
    assert!(bus.apu().is_none());
    bus.attach_apu(gba_core::apu::Apu::new());
    assert!(bus.apu().is_some());
    // SOUNDCNT_X master enable (bit7) must reach the APU, not the registry.
    bus.write16(0x04000084, 0x0080, PC);
    assert!(
        bus.apu().unwrap().master_enabled(),
        "sound window write routed to the APU (C++ apu_ hook parity)"
    );
    // FIFO push goes to the APU too.
    bus.write32(0x040000A0, 0x11223344, PC);
    // Non-sound IO still answers from the registry.
    bus.write16(0x04000000, 0x9444, PC);
    assert_eq!(bus.read16(0x04000000, PC, false), 0x9444);
    // Negative control: without an APU the registry stores SOUNDCNT_X.
    let mut plain = Bus::new();
    plain.write16(0x04000084, 0x0080, PC);
    assert_eq!(
        plain.read16(0x04000084, PC, false),
        0x0080,
        "no APU -> registry fallback"
    );
}

// ------------------------------------------------- Bus implements MemBus
#[test]
fn bus_implements_mem_bus() {
    fn via_trait(b: &mut impl MemBus) -> u16 {
        b.read16(0x04000000, PC, false)
    }
    let mut bus = Bus::new();
    bus.write16(0x04000000, 0x9444, PC);
    assert_eq!(
        via_trait(&mut bus),
        0x9444,
        "concrete Bus satisfies the CPU's MemBus bound"
    );
}

// --------------------------------------------------- table parity gate
/// Parse a C-hex field like "0x04000084u" or "0x0000" -> u32.
/// `from_str_radix` does NOT accept a "0x" prefix -- strip it explicitly.
fn hex_u32(s: &str) -> u32 {
    u32::from_str_radix(s.trim().trim_start_matches("0x").trim_end_matches('u'), 16)
        .unwrap_or_else(|e| panic!("hex field {s:?}: {e}"))
}

/// Hard gate: every entry of the C++ `mmio_table.inc` (copied verbatim to
/// `crates/gba-tests/data/`) must exist in the Rust `KTABLE` with identical
/// address, size, access and reset value -- in the same order. This catches
/// any transcription drift in the 97-entry port.
#[test]
fn cpp_table_parity() {
    let inc = include_str!("../data/mmio_table.inc");
    let mut cpp: Vec<(u32, u8, MmioAccess, String, u16)> = Vec::new();
    for line in inc.lines() {
        let t = line.trim();
        if !t.starts_with('{') || !t.ends_with("},") {
            continue;
        }
        let body = &t[1..t.len() - 2]; // strip '{' and '},'
        let mut f = body.split(',').map(|s| s.trim());
        let addr = hex_u32(f.next().expect("addr field"));
        let size: u8 = f.next().expect("size field").parse().expect("size");
        let acc = match f
            .next()
            .expect("access field")
            .trim_start_matches("MmioAccess::")
        {
            "RW" => MmioAccess::Rw,
            "RO" => MmioAccess::Ro,
            "WO" => MmioAccess::Wo,
            other => panic!("unknown access {other}"),
        };
        let name = f.next().expect("name field").trim_matches('"').to_string();
        let reset = hex_u32(f.next().expect("reset field")) as u16;
        cpp.push((addr, size, acc, name, reset));
    }
    assert_eq!(cpp.len(), KTABLE.len(), "entry count parity");
    assert_eq!(cpp.len(), 97, "GBATEK I/O map has 97 entries");
    for (i, (c_addr, c_size, c_acc, c_name, c_reset)) in cpp.iter().enumerate() {
        let r = &KTABLE[i];
        assert_eq!(*c_addr, r.addr, "entry {i}: addr parity");
        assert_eq!(*c_size, r.size, "entry {i}: size parity");
        assert_eq!(*c_acc, r.access, "entry {i}: access parity");
        assert_eq!(c_name.as_str(), r.name, "entry {i}: name parity");
        assert_eq!(*c_reset, r.reset, "entry {i}: reset parity");
    }
}

// ------------------------------------------------------ BIOS shim parity
/// The BIOS-less shim (1:1 port of the generated bios_shim.inc) must sit at
/// the EXACT addresses the IRQ vector branches to: 0x18/0x1C -> 0x140
/// handler block, literal pool at 0x160. An earlier port transcription sat
/// the handler block 16 words low (0x100/0x120): the IRQ vector branched to
/// 0x140 and executed zeros, drifting the CPU into reserved memory (the
/// timerscroll/dma3stream black-screen bug). Values below are the generated
/// .inc words, verified programmatically against the C++ file.
#[test]
fn bios_shim_words_parity() {
    let mut bus = Bus::new();
    let expect: &[(u32, u32)] = &[
        (0x000, 0xE1B0_F00E), // movs pc, lr   (Reset)
        (0x004, 0xEAFF_FFFE), // b .           (UND)
        (0x008, 0xE1B0_F00E), // movs pc, lr   (SWI)
        (0x00C, 0xEAFF_FFFE), // b .           (PAbort)
        (0x010, 0xEAFF_FFFE), // b .           (DAbort)
        (0x014, 0xEAFF_FFFE), // b .           (reserved)
        (0x018, 0xEA00_0048), // b 0x140       (IRQ)
        (0x01C, 0xEA00_0047), // b 0x140       (FIQ)
        (0x140, 0xE92D_500F), // stmfd r13!, {r0-r3,r12,lr}
        (0x144, 0xE59F_0014), // ldr r0, [pc, #0x14]
        (0x148, 0xE28F_E000), // add r14, r15, #0
        (0x14C, 0xE590_F000), // ldr r15, [r0]
        (0x150, 0xE8BD_500F), // ldmfd r13!, {r0-r3,r12,lr}
        (0x154, 0xE25E_F004), // subs r15, r14, #4
        (0x160, 0x0300_7FFC), // literal: handler-ptr address
        // Regression guards: the mis-transcribed block must stay EMPTY.
        (0x100, 0x0000_0000),
        (0x120, 0x0000_0000),
        (0x174, 0x0000_0000),
    ];
    for &(addr, want) in expect {
        assert_eq!(
            bus.read32(addr, PC, false),
            want,
            "BIOS shim word at {addr:#05x} must be {want:#010x}"
        );
    }
}

// ------------------------------------------------- DMA transfer-count (off-by-one)
//
// Hardware/mGBA semantics (GBATEK Nocash + mGBA src/gba/dma.c): the word-count
// register is the NUMBER of units to transfer (0 = max), NOT number-minus-one.
// Regression guard for the `cntL + 1` off-by-one that wrote one extra unit per
// DMA and corrupted Crash Bandicoot XS' palette / EWRAM source window.
#[test]
fn dma_transfer_count_is_exact_not_plus_one() {
    use gba_core::dma::DmaChannel;

    // Pure count-decoder checks.
    let mut ch = DmaChannel::EMPTY;
    ch.cnt_l = 0x100;
    assert_eq!(ch.transfers(3), 256, "dma3 CNT_L=0x100 -> 256 units");
    ch.cnt_l = 0;
    assert_eq!(ch.transfers(3), 0x10000, "dma3 CNT_L=0 -> max 0x10000");
    assert_eq!(ch.transfers(0), 0x4000, "dma0 CNT_L=0 -> max 0x4000");
    ch.cnt_l = 0x3FFF;
    assert_eq!(ch.transfers(0), 0x3FFF, "dma0 CNT_L=0x3FFF -> 0x3FFF");
    ch.cnt_l = 0x4000; // bit14 ignored on dma0-2 -> masks to 0 -> 0 = max
    assert_eq!(ch.transfers(0), 0x4000, "dma0 CNT_L bit14 masked, 0 = max");

    // End-to-end: dma3 copies exactly CNT_L halfwords (not CNT_L+1).
    let src = 0x0200_0000u32;
    let dst = 0x0200_1000u32;
    let mut bus = Bus::new();
    for i in 0..16u32 {
        bus.write16(src + 2 * i, (0xAA00 | i) as u16, PC);
        bus.write16(dst + 2 * i, 0x5555, PC);
    }
    bus.write32(0x0400_00D4, src, PC); // SAD3
    bus.write32(0x0400_00D8, dst, PC); // DAD3
    bus.write16(0x0400_00DC, 8, PC); // CNT_L3 = 8 transfers
    bus.write16(0x0400_00DE, 0x8000, PC); // CNT_H3: enable,16-bit,inc/inc,imm
    for i in 0..8u32 {
        assert_eq!(
            bus.read16(dst + 2 * i, PC, false),
            (0xAA00 | i) as u16,
            "dst[{i}] copied"
        );
    }
    assert_eq!(
        bus.read16(dst + 16, PC, false),
        0x5555,
        "dst[8] NOT copied (count is exact, no +1)"
    );

    // End-to-end: dma0 same contract.
    let mut bus = Bus::new();
    for i in 0..16u32 {
        bus.write16(src + 2 * i, (0xAA00 | i) as u16, PC);
        bus.write16(dst + 2 * i, 0x5555, PC);
    }
    bus.write32(0x0400_00B0, src, PC); // SAD0
    bus.write32(0x0400_00B4, dst, PC); // DAD0
    bus.write16(0x0400_00B8, 8, PC); // CNT_L0 = 8
    bus.write16(0x0400_00BA, 0x8000, PC); // CNT_H0: enable,16-bit,inc/inc,imm
    assert_eq!(
        bus.read16(dst + 14, PC, false),
        (0xAA00 | 7) as u16,
        "dma0 dst[7] copied"
    );
    assert_eq!(
        bus.read16(dst + 16, PC, false),
        0x5555,
        "dma0 dst[8] NOT copied (count is exact, no +1)"
    );
}

// ------------------------------------------------- Palette 32-bit word access
//
// mGBA memory.c (LOAD_PALETTE_RAM / STORE_PALETTE_RAM): a 32-bit access to
// palette RAM reads/writes the FULL word (two u16 entries); the address is
// masked with (GBA_SIZE_PALETTE_RAM - 4) = 0x3FC. gta-rust once implemented
// word access as a single entry (write32 kept only `v as u16`, read32
// returned one entry), silently dropping the high halfword. Caught by
// data/texture_test.gba (phase-2 palette guard read as a word), fixed
// 2026-12-14 — see docs. Regression guard below.
#[test]
fn palette_word_access_is_full_word() {
    let mut bus = Bus::new();

    // write32 -> BOTH entries; read32 -> full word round-trip.
    bus.write32(0x0500_0200, 0x1234_5678, PC);
    assert_eq!(bus.read16(0x0500_0200, PC, false), 0x5678, "low entry of word");
    assert_eq!(bus.read16(0x0500_0202, PC, false), 0x1234, "high entry of word");
    assert_eq!(bus.read32(0x0500_0200, PC, false), 0x1234_5678, "word round-trip");

    // Boundary: word access at 0x050003FE masks to 0x3FC (entries 510/511),
    // exactly like mGBA's `address & (SIZE - 4)`.
    bus.write32(0x0500_03FE, 0xABCD_EF01, PC);
    assert_eq!(bus.read16(0x0500_03FC, PC, false), 0xEF01, "entry 510");
    assert_eq!(bus.read16(0x0500_03FE, PC, false), 0xABCD, "entry 511");
    assert_eq!(bus.read32(0x0500_03FE, PC, false), 0xABCD_EF01, "boundary word");

    // 16-bit access still touches exactly one entry (no collateral).
    bus.write16(0x0500_0204, 0x00AA, PC);
    assert_eq!(bus.read16(0x0500_0206, PC, false), 0x0000, "neighbour untouched");

    // DMA3 32-bit single-word transfer into the palette writes both entries
    // (the DMA unit loop routes through Bus::write32).
    let mut bus = Bus::new();
    bus.write32(0x0200_0000, 0xCAFE_F00D, PC); // EWRAM source word
    bus.write32(0x0400_00D4, 0x0200_0000, PC); // SAD3 (increment)
    bus.write32(0x0400_00D8, 0x0500_0210, PC); // DAD3 -> entry 264
    bus.write16(0x0400_00DC, 1, PC);           // CNT_L3 = 1 transfer
    bus.write16(0x0400_00DE, 0x8400, PC);      // CNT_H3: enable + 32-bit + imm
    assert_eq!(bus.read16(0x0500_0210, PC, false), 0xF00D, "dma3 word -> low entry");
    assert_eq!(bus.read16(0x0500_0212, PC, false), 0xCAFE, "dma3 word -> high entry");
}
