//! Regression test for GBATEK "Reading from Unused Memory" (open bus).
//!
//! Accessing unused memory returns the recently pre-fetched opcode,
//! rotated by the address alignment -- NOT zero. Zelda Minish Cap's
//! post-intro animation walk follows a null-pointer lookup into
//! unmapped memory; with open-bus = 0 the duration byte never became
//! non-zero and the walk looped forever. With the prefetch word the
//! byte read is non-zero and the walk terminates.

use gba_core::bus::Bus;

fn rom_with_arm_word(word: u32) -> Vec<u8> {
    let mut r = vec![0u8; 0x100];
    r[0..4].copy_from_slice(&word.to_le_bytes());
    r
}

fn rom_with_thumb_hw(hw: u16) -> Vec<u8> {
    let mut r = vec![0u8; 0x100];
    r[0..2].copy_from_slice(&hw.to_le_bytes());
    r
}

fn fetch32(b: &mut Bus, addr: u32) -> u32 {
    b.read32(addr, addr, false)
}

fn fetch16(b: &mut Bus, addr: u32) -> u16 {
    b.read16(addr, addr, false)
}

fn data32(b: &mut Bus, addr: u32, pc: u32) -> u32 {
    b.read32(addr, pc, true)
}

fn data8(b: &mut Bus, addr: u32, pc: u32) -> u8 {
    b.read8(addr, pc, true)
}

#[test]
fn arm_fetch_sets_open_bus_word_rotated_by_alignment() {
    let mut b = Bus::new();
    b.load_rom_bytes(rom_with_arm_word(0x1122_3344));

    assert_eq!(fetch32(&mut b, 0x0800_0000), 0x1122_3344);

    // Aligned unmapped read returns the fetched word verbatim.
    assert_eq!(data32(&mut b, 0x0E01_0000, 0x0800_0004), 0x1122_3344);
    // Unaligned reads rotate the 32-bit value by (addr & 3) * 8.
    assert_eq!(data32(&mut b, 0x0E01_0001, 0x0800_0004), 0x4411_2233);
    assert_eq!(data32(&mut b, 0x0E01_0002, 0x0800_0004), 0x3344_1122);
    assert_eq!(data32(&mut b, 0x0E01_0003, 0x0800_0004), 0x2233_4411);
}

#[test]
fn thumb_fetch_duplicates_halfword_into_both_halves() {
    let mut b = Bus::new();
    b.load_rom_bytes(rom_with_thumb_hw(0x78CB));

    assert_eq!(fetch16(&mut b, 0x0800_0000), 0x78CB);

    // GBATEK THUMB: LSW = MSW = [$+4] (halfword duplicated).
    assert_eq!(data32(&mut b, 0x0E01_0000, 0x0800_0002), 0x78CB_78CB);
    // The Zelda case: byte at odd offset 1 of the duplicated word is
    // 0x78 (non-zero), so the animation walk exits instead of spinning
    // on zeros.
    assert_eq!(data8(&mut b, 0x0E01_0001, 0x0800_0002), 0x78);
    assert_eq!(data8(&mut b, 0x0E01_0003, 0x0800_0002), 0x78);
}

#[test]
fn data_reads_do_not_clobber_open_bus_word() {
    let mut b = Bus::new();
    b.load_rom_bytes(rom_with_arm_word(0xDEAD_BEEF));

    assert_eq!(fetch32(&mut b, 0x0800_0000), 0xDEAD_BEEF);
    // A data read from EWRAM must not change the open-bus value.
    assert_eq!(data32(&mut b, 0x0200_0000, 0x0800_0004), 0);
    assert_eq!(data32(&mut b, 0x0E01_0000, 0x0800_0004), 0xDEAD_BEEF);
}

#[test]
fn open_bus_before_any_fetch_is_zero() {
    let mut b = Bus::new();
    assert_eq!(data32(&mut b, 0x0E01_0000, 0x0800_0000), 0);
}
