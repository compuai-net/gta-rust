//! Phase-5 gate: cartridge backup media (Rust port of the C++
//! `tests/cart_save_test.cpp`, 96 checks -- the count is asserted below).
//!
//! Self-checking against GBATEK "GBA Cart Backup": SRAM byte bus + CARTCNT
//! unlock/protect, CFI Flash (ID mode, chip/sector erase, byte program with
//! NOR 1->0 semantics, bank switching), EEPROM bitstream over the DMA3 window
//! (write/read request, 68-bit response, ready polling), `.sav` load/save
//! round-trip, and Bus/DMA3 integration.
//!
//! The C++ reference run (`build/gba_cart_tests`) reports
//! "cart_save_tests: 96 checks, 0 failures" -- this port must match.

use gba_core::bus::Bus;
use gba_core::cart_save::{CartMedia, CartSave};

const CART: u32 = 0x0E00_0000; // SRAM/Flash window
const EEPWIN: u32 = 0x0DFF_FF00; // EEPROM DMA3 window
const CARTCNT: u32 = 0x0400_00F8;
const PC: u32 = 0;

/// Check counter (C++ g_checks/g_failures).
struct Checks {
    n: u32,
    fails: u32,
}

impl Checks {
    fn new() -> Self {
        Checks { n: 0, fails: 0 }
    }
    fn check(&mut self, cond: bool, _msg: &str) {
        self.n += 1;
        if !cond {
            self.fails += 1;
            eprintln!("FAIL check #{}: {}", self.n, _msg);
        }
    }
}

// --- EEPROM bitstream helpers (GBATEK protocol) -----------------------------

fn eep_write_stream(addr_bits: u32, addr: u32, data: u64) -> Vec<u16> {
    let mut s = vec![1u16, 0]; // "10" write request
    for i in (0..addr_bits).rev() {
        s.push(((addr >> i) & 1) as u16);
    }
    for i in (0..64).rev() {
        s.push(((data >> i) & 1) as u16); // MSB first
    }
    s.push(0); // trailing "0"
    s
}

fn eep_read_stream(addr_bits: u32, addr: u32) -> Vec<u16> {
    let mut s = vec![1u16, 1]; // "11" read request
    for i in (0..addr_bits).rev() {
        s.push(((addr >> i) & 1) as u16);
    }
    s.push(0); // trailing "0"
    s
}

/// Pull a 68-bit read response from the cart; returns the 64 data bits.
/// The 4 ignore bits must be 0 (C++ CHECK per ignore bit = 4 checks/call).
fn eep_read_response(cs: &mut CartSave, ck: &mut Checks) -> u64 {
    let mut d = 0u64;
    for i in 0..68 {
        let b = cs.eeprom_dma_read() & 1;
        if i >= 4 {
            d = (d << 1) | u64::from(b);
        } else {
            ck.check(b == 0, "EEPROM response ignore-bits must be 0");
        }
    }
    d
}

/// Push a bitstream as a DMA3 burst: each bit gets write_size = remaining
/// count (mGBA dma.c:310 semantics).  The last bit gets write_size = 1
/// (the terminator that programs the row / starts the read).
fn eep_push_stream(cs: &mut CartSave, s: &[u16]) {
    let n = s.len() as u32;
    for (i, &hw) in s.iter().enumerate() {
        cs.eeprom_dma_write(hw, n - i as u32);
    }
}

// --- CFI Flash helpers -------------------------------------------------------

fn cfi_unlock(bus: &mut Bus) {
    bus.write8(CART + 0x5555, 0xAA, PC);
    bus.write8(CART + 0x2AAA, 0x55, PC);
}

// --- SRAM --------------------------------------------------------------------

fn test_sram(ck: &mut Checks) {
    let mut cs = CartSave::new();
    cs.force_media(CartMedia::Sram, 0);
    ck.check(
        cs.media() == CartMedia::Sram && cs.size() == 0x8000,
        "SRAM default 32K",
    );
    cs.write8(CART + 0x100, 0xA5);
    ck.check(cs.read8(CART + 0x100) == 0xA5, "SRAM write/read8");
    // modulo mirroring (small forced size)
    let mut cs2 = CartSave::new();
    cs2.force_media(CartMedia::Sram, 0x100);
    cs2.write8(CART + 0x100, 0x77);
    ck.check(cs2.read8(CART) == 0x77, "SRAM modulo mirror");
    // wide access decomposition (little-endian)
    let mut cs3 = CartSave::new();
    cs3.force_media(CartMedia::Sram, 0);
    cs3.write32(CART + 0x40, 0x1234_5678);
    ck.check(
        cs3.read8(CART + 0x40) == 0x78 && cs3.read8(CART + 0x43) == 0x12,
        "SRAM write32 LE decomposition",
    );
    ck.check(
        cs3.read16(CART + 0x40) == 0x5678 && cs3.read32(CART + 0x40) == 0x1234_5678,
        "SRAM read16/read32",
    );
    // CARTCNT protect/unlock (plan Step 11: unlock/protect control)
    cs3.set_cart_cnt(0);
    cs3.write8(CART + 0x40, 0x00);
    ck.check(cs3.read8(CART + 0x40) == 0x78, "SRAM locked: write ignored");
    cs3.set_cart_cnt(1);
    cs3.write8(CART + 0x40, 0x99);
    ck.check(cs3.read8(CART + 0x40) == 0x99, "SRAM unlocked: write works");
    ck.check(cs3.dirty(), "SRAM write marks dirty");
    // fresh SRAM reads 0xFF (erased state)
    let mut cs4 = CartSave::new();
    cs4.force_media(CartMedia::Sram, 0);
    ck.check(cs4.read8(CART + 0x7777) == 0xFF, "fresh SRAM = 0xFF");
}

// --- Bus integration: sniff, CARTCNT, open-bus reads -------------------------

fn test_bus_sram(ck: &mut Checks) {
    let mut bus = Bus::new();
    // unknown media: reads answer open-bus 0 and do NOT sniff
    ck.check(
        bus.read8(CART, PC, false) == 0,
        "unknown media: cart read = 0",
    );
    ck.check(
        bus.cart_save().media() == CartMedia::None,
        "read does not sniff",
    );
    // first write sniffs -> Sram
    bus.write8(CART, 0xA5, PC);
    ck.check(
        bus.cart_save().media() == CartMedia::Sram,
        "plain write sniffs Sram",
    );
    ck.check(bus.read8(CART, PC, false) == 0xA5, "SRAM via Bus read8");
    // CARTCNT via Bus (all widths route; bit0 gates)
    ck.check(
        bus.read8(CARTCNT, PC, false) == 1,
        "CARTCNT default unlocked",
    );
    bus.write8(CARTCNT, 0, PC);
    bus.write8(CART, 0x00, PC);
    ck.check(
        bus.read8(CART, PC, false) == 0xA5,
        "CARTCNT=0 protects SRAM",
    );
    ck.check(bus.read8(CARTCNT, PC, false) == 0, "CARTCNT readback 0");
    bus.write16(CARTCNT, 1, PC);
    bus.write8(CART, 0x5A, PC);
    ck.check(bus.read8(CART, PC, false) == 0x5A, "CARTCNT=1 unlocks SRAM");
    ck.check(
        bus.read16(CARTCNT, PC, false) == 1 && bus.read32(CARTCNT, PC, false) == 1,
        "CARTCNT wide readback",
    );
    // write@0x5555 sniffs Flash (CFI command address)
    let mut bus2 = Bus::new();
    bus2.write8(CART + 0x5555, 0xAA, PC);
    ck.check(
        bus2.cart_save().media() == CartMedia::Flash,
        "write@0x5555 sniffs Flash",
    );
    // write@0x2AAA also sniffs Flash
    let mut bus3 = Bus::new();
    bus3.write8(CART + 0x2AAA, 0x55, PC);
    ck.check(
        bus3.cart_save().media() == CartMedia::Flash,
        "write@0x2AAA sniffs Flash",
    );
    // EEPROM window write sniffs the full 64Kbit device (8 KiB store).
    // INTENTIONAL DEVIATION from the C++ reference (cart_save.cpp:70 forces
    // Eeprom4K/512 B, the same bug gta-rust shipped with): the C++ ref is
    // retired; ground truth is mGBA. mGBA bounds EEPROM writes against
    // GBA_SIZE_EEPROM (8192, savedata.c:536) and _ensureEeprom (savedata.c:
    // 487) grows the 512 B autodetect store to 8 KiB on the first write
    // past byte 511. A 4Kbit chip only ever addresses its low 512 bytes,
    // so an 8 KiB store is a safe superset -- whereas forcing 512 B (as the
    // C++ ref does) silently drops every write of a 64Kbit game (Zelda,
    // Pokemon, ...), the "corrupt save" symptom. Same precedent as the DMA
    // counter fix (mGBA dma.c + GBATEK over the C++ ref).
    let mut bus4 = Bus::new();
    bus4.write16(EEPWIN, 1, PC);
    ck.check(
        bus4.cart_save().media() == CartMedia::Eeprom8K,
        "EEP window write sniffs 64Kbit/8KiB (mGBA parity, deviates from C++ ref 512 B bug)",
    );
    ck.check(
        bus4.read16(EEPWIN, PC, false) == 1,
        "EEP window idle read = ready (bit0=1)",
    );
}

// --- CFI Flash protocol ------------------------------------------------------

fn test_flash(ck: &mut Checks) {
    let mut bus = Bus::new();
    cfi_unlock(&mut bus); // sniffs Flash on first write
    ck.check(
        bus.cart_save().media() == CartMedia::Flash,
        "CFI unlock -> Flash",
    );
    // chip erase: AA/55/80 + AA/55/10
    bus.write8(CART + 0x5555, 0x80, PC);
    cfi_unlock(&mut bus);
    bus.write8(CART + 0x5555, 0x10, PC);
    ck.check(
        bus.read8(CART, PC, false) == 0xFF && bus.read8(CART + 0x8000, PC, false) == 0xFF,
        "chip erase -> all 0xFF",
    );
    ck.check(
        bus.read8(CART + 0xFFFF, PC, false) == 0xFF,
        "chip erase covers whole 64K",
    );
    // ID mode: AA/55/90 -> [0]=man [1]=dev; writes ignored; F0 exits
    cfi_unlock(&mut bus);
    bus.write8(CART + 0x5555, 0x90, PC);
    ck.check(
        bus.read8(CART, PC, false) == 0xC2 && bus.read8(CART + 1, PC, false) == 0x09,
        "ID mode returns man/dev (0x09C2, Gen-3 SDK Flash driver table)",
    );
    bus.write8(CART + 0x100, 0x00, PC); // ignored in ID mode
    cfi_unlock(&mut bus);
    bus.write8(CART + 0x5555, 0xF0, PC); // terminate ID mode
    ck.check(
        bus.read8(CART, PC, false) == 0xFF,
        "ID mode exited: raw data readable",
    );
    // byte program with NOR semantics (bits only 1 -> 0)
    cfi_unlock(&mut bus);
    bus.write8(CART + 0x5555, 0xA0, PC);
    bus.write8(CART + 0x200, 0xA5, PC);
    ck.check(
        bus.read8(CART + 0x200, PC, false) == 0xA5,
        "byte program A5",
    );
    cfi_unlock(&mut bus);
    bus.write8(CART + 0x5555, 0xA0, PC);
    bus.write8(CART + 0x200, 0x0F, PC);
    ck.check(
        bus.read8(CART + 0x200, PC, false) == 0x05,
        "byte program ANDs (A5&0F=05)",
    );
    cfi_unlock(&mut bus);
    bus.write8(CART + 0x5555, 0xA0, PC);
    bus.write8(CART + 0x200, 0xFF, PC);
    ck.check(
        bus.read8(CART + 0x200, PC, false) == 0x05,
        "programming 0xFF changes nothing",
    );
    // sector erase: AA/55/80 + AA/55/30@sector (only that 4K sector)
    cfi_unlock(&mut bus);
    bus.write8(CART + 0x5555, 0x80, PC);
    cfi_unlock(&mut bus);
    bus.write8(CART + 0x3000, 0x30, PC); // sector at 0x3000
    ck.check(
        bus.read8(CART + 0x3000, PC, false) == 0xFF && bus.read8(CART + 0x3FFF, PC, false) == 0xFF,
        "sector erase clears the sector",
    );
    ck.check(
        bus.read8(CART + 0x200, PC, false) == 0x05,
        "sector erase leaves other sectors",
    );
    // plain writes outside a command sequence are ignored (CFI)
    bus.write8(CART + 0x400, 0x11, PC);
    ck.check(
        bus.read8(CART + 0x400, PC, false) == 0xFF,
        "plain write outside command ignored",
    );
    // broken sequence resets the machine
    bus.write8(CART + 0x5555, 0xAA, PC);
    bus.write8(CART + 0x1234, 0x99, PC); // wrong follow-up
    ck.check(
        bus.read8(CART + 0x1234, PC, false) == 0xFF,
        "broken sequence ignored",
    );
}

fn test_flash_bank(ck: &mut Checks) {
    let mut cs = CartSave::new();
    cs.force_media(CartMedia::Flash, 0x20000); // 128K part
    ck.check(cs.size() == 0x20000, "128K flash size");
    // program bank 0
    cs.write8(CART + 0x5555, 0xAA);
    cs.write8(CART + 0x2AAA, 0x55);
    cs.write8(CART + 0x5555, 0xA0);
    cs.write8(CART + 0x10, 0x11);
    // bank switch + program bank 1
    cs.write8(CART + 0x5555, 0xAA);
    cs.write8(CART + 0x2AAA, 0x55);
    cs.write8(CART + 0x5555, 0xB0);
    cs.write8(CART, 0x01);
    cs.write8(CART + 0x5555, 0xAA);
    cs.write8(CART + 0x2AAA, 0x55);
    cs.write8(CART + 0x5555, 0xA0);
    cs.write8(CART + 0x10, 0x22);
    ck.check(cs.read8(CART + 0x10) == 0x22, "bank 1 data");
    cs.write8(CART + 0x5555, 0xAA);
    cs.write8(CART + 0x2AAA, 0x55);
    cs.write8(CART + 0x5555, 0xB0);
    cs.write8(CART, 0x00);
    ck.check(
        cs.read8(CART + 0x10) == 0x11,
        "bank 0 data intact after switch",
    );
    // chip erase covers both banks
    cs.write8(CART + 0x5555, 0xAA);
    cs.write8(CART + 0x2AAA, 0x55);
    cs.write8(CART + 0x5555, 0x80);
    cs.write8(CART + 0x5555, 0xAA);
    cs.write8(CART + 0x2AAA, 0x55);
    cs.write8(CART + 0x5555, 0x10);
    let mut all_ff = true;
    for i in (0..0x20000u32).step_by(0x111) {
        if cs.read8(CART + i) != 0xFF {
            all_ff = false;
        }
    }
    ck.check(all_ff, "128K chip erase covers both banks");
}

// --- EEPROM bitstream protocol ------------------------------------------------

fn test_eeprom(ck: &mut Checks) {
    // 4Kbit (512B, 6-bit row address)
    let mut cs = CartSave::new();
    cs.force_media(CartMedia::Eeprom4K, 0);
    let pat: u64 = 0xDEAD_BEEF_CAFE_BABE;
    eep_push_stream(&mut cs, &eep_write_stream(6, 3, pat)); // row 3
                                                            // ready polling: idle reads return bit0=1
    ck.check((cs.eeprom_dma_read() & 1) == 1, "EEPROM idle read = ready");
    // read request row 3 -> 68-bit response
    eep_push_stream(&mut cs, &eep_read_stream(6, 3));
    let w = eep_read_response(&mut cs, ck);
    ck.check(w == pat, "EEPROM 4K write/read round-trip");
    // other rows untouched (fresh = 0x00)
    eep_push_stream(&mut cs, &eep_read_stream(6, 4));
    let w = eep_read_response(&mut cs, ck);
    ck.check(w == 0, "EEPROM other row = 0");
    // write auto-erases the old 64 bits (overwrite, not AND)
    eep_push_stream(&mut cs, &eep_write_stream(6, 3, 0));
    eep_push_stream(&mut cs, &eep_read_stream(6, 3));
    let w = eep_read_response(&mut cs, ck);
    ck.check(w == 0, "EEPROM write overwrites (auto-erase)");
    // invalid command bits are dropped, stream recovers
    cs.eeprom_dma_write(0, 1); // CPU-style write (write_size=1)
    cs.eeprom_dma_write(1, 1); // "01" = invalid
    eep_push_stream(&mut cs, &eep_write_stream(6, 7, 0x1122_3344_5566_7788));
    eep_push_stream(&mut cs, &eep_read_stream(6, 7));
    let w = eep_read_response(&mut cs, ck);
    ck.check(
        w == 0x1122_3344_5566_7788,
        "EEPROM recovers after invalid cmd",
    );

    // 64Kbit (8KB, 10-bit row address)
    let mut cs2 = CartSave::new();
    cs2.force_media(CartMedia::Eeprom8K, 0);
    ck.check(cs2.size() == 8192, "EEPROM 8K size");
    let pat2: u64 = 0x0123_4567_89AB_CDEF;
    eep_push_stream(&mut cs2, &eep_write_stream(10, 1000, pat2));
    eep_push_stream(&mut cs2, &eep_read_stream(10, 1000));
    let w = eep_read_response(&mut cs2, ck);
    ck.check(w == pat2, "EEPROM 8K row 1000 round-trip");
    eep_push_stream(&mut cs2, &eep_read_stream(10, 1023));
    let w = eep_read_response(&mut cs2, ck);
    ck.check(w == 0, "EEPROM 8K last row");
}

// --- Bus + DMA3 integration (the real GBATEK path) ----------------------------

fn arm_dma3(bus: &mut Bus, src: u32, dst: u32, transfers: u32) {
    // The DMA register block sits at DMA_BASE 0x040000B0 (4 ch x 12 bytes).
    // Hardware/mGBA semantics: the DMA3 word count is the NUMBER of transfers
    // (0 = max), so program CNT_L3 = `transfers` directly. The old
    // `transfers - 1` encoded the removed cntL+1 off-by-one bug.
    bus.write32(0x0400_00D4, src, PC); // SAD3
    bus.write32(0x0400_00D8, dst, PC); // DAD3
    bus.write16(0x0400_00DC, transfers as u16, PC); // CNT_L3 = number of transfers
    bus.write16(0x0400_00DE, 0x8000, PC); // CNT_H3: enable, 16-bit, inc/inc, immediate
}

fn test_eeprom_bus_dma3(ck: &mut Checks) {
    let mut bus = Bus::new();
    // Build the write bitstream in EWRAM (GBATEK: buffer of halfwords, bit0).
    let pat: u64 = 0xFEED_FACE_DEAD_BEEF;
    let ws = eep_write_stream(6, 9, pat);
    for (i, &hw) in ws.iter().enumerate() {
        bus.write16(0x0200_0000 + 2 * i as u32, hw, PC);
    }
    arm_dma3(&mut bus, 0x0200_0000, EEPWIN, ws.len() as u32); // DMA3 write request
    ck.check(
        bus.cart_save().media() == CartMedia::Eeprom8K,
        "DMA3 write sniffs 64Kbit/8KiB (mGBA parity, deviates from C++ ref 512 B bug)",
    );
    // Read request + response via a second DMA3 (src = window).
    let rs = eep_read_stream(6, 9);
    for (i, &hw) in rs.iter().enumerate() {
        bus.write16(0x0200_0100 + 2 * i as u32, hw, PC);
    }
    arm_dma3(&mut bus, 0x0200_0100, EEPWIN, rs.len() as u32); // DMA3 read request
    arm_dma3(&mut bus, EEPWIN, 0x0200_0200, 68); // DMA3 pull 68 bits
    let mut got = 0u64;
    for i in 4..68 {
        let hw = bus.read16(0x0200_0200 + 2 * i as u32, PC, false);
        got = (got << 1) | u64::from(hw & 1);
    }
    ck.check(got == pat, "EEPROM via DMA3 + window round-trip");
    // dirty -> saveFile -> fresh CartSave loadFile round-trip
    ck.check(bus.cart_save().dirty(), "EEPROM write marks dirty");
}

// --- .sav persistence ------------------------------------------------------------

fn test_save_file(ck: &mut Checks) {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/.cart_save_test.sav");
    // SRAM round-trip
    {
        let mut cs = CartSave::new();
        cs.force_media(CartMedia::Sram, 0);
        for i in 0..64u32 {
            cs.write8(CART + i, (i * 7 + 3) as u8);
        }
        ck.check(cs.save_file(path), "SRAM saveFile");
        let mut cs2 = CartSave::new();
        ck.check(cs2.load_file(path), "SRAM loadFile");
        ck.check(
            cs2.media() == CartMedia::Sram && cs2.size() == 0x8000,
            "loaded media/size",
        );
        let mut ok = true;
        for i in 0..64u32 {
            if cs2.read8(CART + i) != (i * 7 + 3) as u8 {
                ok = false;
            }
        }
        ck.check(ok, "SRAM .sav round-trip content");
        ck.check(!cs2.dirty(), "loaded save not dirty");
    }
    // Flash round-trip (with a programmed pattern surviving)
    {
        let mut cs = CartSave::new();
        cs.force_media(CartMedia::Flash, 0);
        cs.write8(CART + 0x5555, 0xAA);
        cs.write8(CART + 0x2AAA, 0x55);
        cs.write8(CART + 0x5555, 0xA0);
        cs.write8(CART + 0x50, 0x5C);
        ck.check(cs.save_file(path), "Flash saveFile");
        let mut cs2 = CartSave::new();
        ck.check(cs2.load_file(path), "Flash loadFile");
        ck.check(cs2.media() == CartMedia::Flash, "loaded Flash media");
        ck.check(
            cs2.read8(CART + 0x50) == 0x5C,
            "Flash .sav round-trip content",
        );
    }
    // EEPROM round-trip
    {
        let mut cs = CartSave::new();
        cs.force_media(CartMedia::Eeprom8K, 0);
        eep_push_stream(&mut cs, &eep_write_stream(10, 500, 0xAABB_CCDD_EEFF_0011));
        ck.check(cs.save_file(path), "EEPROM saveFile");
        let mut cs2 = CartSave::new();
        ck.check(cs2.load_file(path), "EEPROM loadFile");
        ck.check(
            cs2.media() == CartMedia::Eeprom8K && cs2.size() == 8192,
            "loaded EEPROM media/size",
        );
        eep_push_stream(&mut cs2, &eep_read_stream(10, 500));
        let w = eep_read_response(&mut cs2, ck);
        ck.check(w == 0xAABB_CCDD_EEFF_0011, "EEPROM .sav round-trip content");
    }
    // .sav is authoritative over a forced media
    {
        let mut cs = CartSave::new();
        cs.force_media(CartMedia::Sram, 0);
        for i in 0..8u32 {
            cs.write8(CART + i, i as u8);
        }
        ck.check(cs.save_file(path), "save SRAM file");
        let mut cs2 = CartSave::new();
        cs2.force_media(CartMedia::Flash, 0); // user forces Flash...
        ck.check(cs2.load_file(path), "...but the .sav (SRAM) wins on load");
        ck.check(
            cs2.media() == CartMedia::Sram,
            "loaded file overrides force",
        );
    }
    // bad magic / truncated file rejected; None cannot save
    {
        std::fs::write(path, b"NOTASAVFILE!!!!").ok();
        let mut cs = CartSave::new();
        ck.check(!cs.load_file(path), "bad magic rejected");
        let cs_none = CartSave::new();
        ck.check(!cs_none.save_file(path), "None media cannot saveFile");
        let missing = concat!(env!("CARGO_MANIFEST_DIR"), "/does_not_exist_cart.sav");
        ck.check(!cs.load_file(missing), "missing file -> false");
        std::fs::remove_file(path).ok();
    }
}

#[test]
fn cart_save_media_parity() {
    // Each media sub-test builds a full `Machine` (~554 KB) on the stack; the
    // default test-thread stack overflows on it. Run the whole body on a 64 MB
    // thread -- the same pattern cart_persistence uses.
    let run_all = || {
        let mut ck = Checks::new();
        test_sram(&mut ck);
        test_bus_sram(&mut ck);
        test_flash(&mut ck);
        test_flash_bank(&mut ck);
        test_eeprom(&mut ck);
        test_eeprom_bus_dma3(&mut ck);
        test_save_file(&mut ck);
        eprintln!(
            "cart_save_tests (rust): {} checks, {} failures",
            ck.n, ck.fails
        );
        // The C++ reference (build/gba_cart_tests) reports exactly 96 checks.
        assert_eq!(ck.n, 96, "check count must match the C++ reference");
        assert_eq!(ck.fails, 0, "all cart-media checks must pass");
    };
    let h = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(run_all)
        .expect("spawn big-stack thread");
    if let Err(p) = h.join() {
        std::panic::resume_unwind(p);
    }
}

// --- EEPROM savestate round-trip (mGBA writeSize protocol) -------------------
//
// The mGBA-compatible EEPROM state machine keeps its progress in three fields
// that the savestate must preserve: `eep_state` (command), `eep_addr`
// (writeAddress / readAddress) and `eep_resp_pos` (readBitsRemaining), plus the
// partially-programmed `eeprom` array. These tests save a cart MID-transaction,
// load it into a fresh CartSave, finish the transaction and verify the data --
// proving the full savestate stack (Machine -> Bus -> CartSave -> EEPROM) loses
// nothing across a save/load.

/// Mid-WRITE: split a 73-bit write burst across a save/load boundary (32 data
/// bits before, 32 after + terminator). The resumed write must complete the row
/// and read back the exact pattern.
#[test]
fn cart_eeprom_savestate_midwrite_resume() {
    use gba_core::savestate::{Reader, Writer};
    let pat: u64 = 0xDEAD_BEEF_CAFE_BABE;
    let full = eep_write_stream(6, 3, pat); // 2 cmd + 6 addr + 64 data + 1 term = 73
    let n = full.len() as u32;
    assert_eq!(n, 73, "write burst length");

    let mut cs = CartSave::new();
    cs.force_media(CartMedia::Eeprom4K, 0);
    // First 40 bits (cmd + addr + 32 data) as a DMA3 burst, write_size = remaining.
    for i in 0..40u32 {
        cs.eeprom_dma_write(full[i as usize], n - i);
    }
    // Save mid-write.
    let mut w = Writer::new();
    cs.save_state(&mut w);
    let blob = w.buf;
    // Load into a fresh cart.
    let mut cs2 = CartSave::new();
    let mut r = Reader::new(&blob);
    assert!(cs2.load_state(&mut r), "load_state must succeed");
    assert!(r.ok(), "reader must be ok: {}", r.err());
    // Resume: remaining 32 data bits + terminator.
    for i in 40..n {
        cs2.eeprom_dma_write(full[i as usize], n - i);
    }
    // Read row 3 back as a DMA3 burst.
    let rs = eep_read_stream(6, 3);
    let rn = rs.len() as u32;
    for (i, &hw) in rs.iter().enumerate() {
        cs2.eeprom_dma_write(hw, rn - i as u32);
    }
    let mut ck = Checks::new();
    let got = eep_read_response(&mut cs2, &mut ck);
    assert_eq!(ck.fails, 0, "read ignore-bits must be 0");
    assert_eq!(got, pat, "mid-write savestate resume must complete the row");
}

/// Mid-READ: start a 68-bit read response, consume 10 bits (4 ignore + 6 data),
/// save/load, then consume the remaining 58 bits. The reassembled 64 data bits
/// must equal the stored pattern -- proving readBitsRemaining (eep_resp_pos),
/// readAddress (eep_addr) and the data array all survive the round-trip.
#[test]
fn cart_eeprom_savestate_midread_resume() {
    use gba_core::savestate::{Reader, Writer};
    let pat: u64 = 0x0123_4567_89AB_CDEF;
    let mut cs = CartSave::new();
    cs.force_media(CartMedia::Eeprom4K, 0);
    eep_push_stream(&mut cs, &eep_write_stream(6, 5, pat)); // write row 5
    eep_push_stream(&mut cs, &eep_read_stream(6, 5)); // start read of row 5

    // Consume 10 response bits (4 ignore + 6 data).
    let mut collected = 0u64;
    for i in 0..10 {
        let b = cs.eeprom_dma_read() & 1;
        if i >= 4 {
            collected = (collected << 1) | u64::from(b);
        }
    }
    // Save mid-read.
    let mut w = Writer::new();
    cs.save_state(&mut w);
    let blob = w.buf;
    let mut cs2 = CartSave::new();
    let mut r = Reader::new(&blob);
    assert!(cs2.load_state(&mut r), "load_state must succeed");
    assert!(r.ok(), "reader must be ok: {}", r.err());
    // Resume: consume the remaining 58 response bits (all data).
    for _ in 0..58 {
        let b = cs2.eeprom_dma_read() & 1;
        collected = (collected << 1) | u64::from(b);
    }
    assert_eq!(collected, pat, "mid-read savestate resume must reassemble the pattern");
}

/// End-to-end proof of the 64Kbit EEPROM fix (the "corrupt save" symptom).
///
/// A 64Kbit game (X24C64 / 9854) addresses 1024 rows x 8 bytes = 8 KiB with a
/// 10-bit row address. The old window sniff forced Eeprom4K (512 B), so every
/// DMA3 write past byte 511 was silently dropped -- the saved game came back
/// truncated. mGBA ground truth (savedata.c:536 bounds writes against
/// GBA_SIZE_EEPROM = 8192; _ensureEeprom, savedata.c:487, grows the 512 B
/// autodetect store on demand) is now implemented.
///
/// This test drives the REAL Bus + DMA3 bitstream path with 10-bit addressing
/// to row 100 (bytes 800..807, past the old 512 B limit), reads the pattern
/// back, then round-trips the .sav through disk and re-verifies from a fresh
/// CartSave -- proving the programmed region survives a restart. With the old
/// 512 B store the read-back would mismatch (the reported symptom).
#[test]
fn eeprom_64kbit_row_beyond_512_end_to_end() {
    // 10-bit row address (64Kbit / 9854), row 100 -> bytes 800..807.
    let aw = 10u32;
    let row = 100u32;
    let pat: u64 = 0xDEAD_BEEF_CAFE_BABE;
    assert!(row * 8 >= 512, "test row must sit past the old 512 B limit");

    // --- 1. Program row 100 through the real Bus + DMA3 bitstream path ---
    let mut bus = Bus::new();
    let ws = eep_write_stream(aw, row, pat); // 2 cmd + 10 addr + 64 data + 1 term = 77
    assert_eq!(ws.len() as u32, 77, "10-bit write burst length");
    for (i, &hw) in ws.iter().enumerate() {
        bus.write16(0x0200_0000 + 2 * i as u32, hw, PC);
    }
    arm_dma3(&mut bus, 0x0200_0000, EEPWIN, ws.len() as u32);
    assert_eq!(
        bus.cart_save().media(),
        CartMedia::Eeprom8K,
        "EEP window sniff must initialise the 64Kbit/8KiB device"
    );

    // --- 2. Read row 100 back through DMA3; must equal the pattern ---
    let rs = eep_read_stream(aw, row); // 2 cmd + 10 addr + 1 term = 13
    assert_eq!(rs.len() as u32, 13, "10-bit read burst length");
    for (i, &hw) in rs.iter().enumerate() {
        bus.write16(0x0200_0100 + 2 * i as u32, hw, PC);
    }
    arm_dma3(&mut bus, 0x0200_0100, EEPWIN, rs.len() as u32);
    arm_dma3(&mut bus, EEPWIN, 0x0200_0200, 68); // pull 68 response bits
    let mut got = 0u64;
    for i in 4..68 {
        let hw = bus.read16(0x0200_0200 + 2 * i as u32, PC, false);
        got = (got << 1) | u64::from(hw & 1);
    }
    assert_eq!(got, pat, "row 100 (byte 800+) must survive the DMA3 write path");

    // --- 3. No out-of-bounds accesses: everything fit in 8 KiB ---
    let (oob_w, oob_r) = bus.cart_save().eeprom_oob();
    assert_eq!((oob_w, oob_r), (0, 0), "no OOB EEPROM accesses for row 100");

    // --- 4. .sav round-trip through disk, re-verify from a fresh CartSave ---
    assert!(bus.cart_save().dirty(), "EEPROM write must mark the cart dirty");
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/.cart_eeprom64k_test.sav");
    assert!(bus.cart_save().save_file(path), "save_file must succeed");
    let mut cs2 = CartSave::new();
    assert!(cs2.load_file(path), "load_file must succeed");
    assert_eq!(cs2.media(), CartMedia::Eeprom8K, "reloaded media must be 64Kbit");
    // Re-read row 100 from the reloaded store via the bitstream read path.
    eep_push_stream(&mut cs2, &eep_read_stream(aw, row));
    let mut got2 = 0u64;
    for i in 0..68 {
        let b = cs2.eeprom_dma_read() & 1;
        if i >= 4 {
            got2 = (got2 << 1) | u64::from(b);
        }
    }
    assert_eq!(got2, pat, "pattern must survive a .sav disk round-trip (restart)");
    std::fs::remove_file(path).ok();
}
