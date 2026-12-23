//! Regression test for the BIOS data-access gate (mGBA LOAD_BIOS).
//!
//! Only code EXECUTING from the BIOS region may read the BIOS image. From
//! ROM/IWRAM the same address must return `bios_prefetch` -- the word
//! captured when the CPU last left the BIOS -- not the BIOS bytes.
//!
//! This is the Zelda Minish-Cap post-intro hang: with a real BIOS loaded,
//! a null animation-pointer lookup read the genuine BIOS word 0xEA000018
//! at address 0 instead of the prefetch word, and the game followed it
//! into unmapped memory (open bus = 0) forever.

use gba_core::bus::Bus;

fn fake_bios() -> Vec<u8> {
    let mut b = vec![0u8; 0x4000];
    // The "bad pointer" the Zelda report saw at address 0x0C.
    b[0x0C..0x10].copy_from_slice(&0xEA00_0018u32.to_le_bytes());
    // Fetch site inside the BIOS, and the word after it (prefetch target).
    b[0x100..0x104].copy_from_slice(&0x1122_3344u32.to_le_bytes());
    b[0x104..0x108].copy_from_slice(&0x5566_7788u32.to_le_bytes());
    b
}

fn fetch(b: &mut Bus, addr: u32) -> u32 {
    // CPU fetch paths call read32(addr, addr, trace=false).
    b.read32(addr, addr, false)
}

fn data32(b: &mut Bus, addr: u32, pc: u32) -> u32 {
    // Data accesses are traced (trace=true) and pc != addr.
    b.read32(addr, pc, true)
}

#[test]
fn bios_data_access_gated_by_exec_region() {
    let mut b = Bus::new();
    assert!(b.load_bios(&fake_bios()));

    // Executing inside the BIOS: the real word is readable as data.
    assert_eq!(fetch(&mut b, 0x100), 0x1122_3344);
    assert_eq!(data32(&mut b, 0x0C, 0x100), 0xEA00_0018);

    // First fetch outside the BIOS captures bios_prefetch = word after
    // the last BIOS fetch (0x100 -> 0x104).
    let _ = fetch(&mut b, 0x0800_0000);

    // From ROM, BIOS reads now return the prefetch word, not BIOS bytes.
    assert_eq!(data32(&mut b, 0x0C, 0x0800_0004), 0x5566_7788);
    assert_eq!(data32(&mut b, 0x100, 0x0800_0004), 0x5566_7788);
    // Halfword / byte slices of the prefetch word.
    assert_eq!(b.read16(0x0C, 0x0800_0004, true), 0x7788);
    assert_eq!(b.read16(0x0E, 0x0800_0004, true), 0x5566);
    assert_eq!(b.read8(0x0D, 0x0800_0004, true), 0x77);
}

#[test]
fn bios_access_restored_when_executing_from_bios_again() {
    let mut b = Bus::new();
    assert!(b.load_bios(&fake_bios()));

    let _ = fetch(&mut b, 0x100);
    let _ = fetch(&mut b, 0x0800_0000);
    assert_eq!(data32(&mut b, 0x0C, 0x0800_0004), 0x5566_7788);

    // Re-enter the BIOS (SWI / IRQ vector): real words visible again.
    let _ = fetch(&mut b, 0x08);
    assert_eq!(data32(&mut b, 0x0C, 0x08), 0xEA00_0018);
    assert_eq!(data32(&mut b, 0x100, 0x08), 0x1122_3344);
}

#[test]
fn bios_less_shim_unaffected_by_gate() {
    // No BIOS loaded: the shim must stay data-accessible from ROM
    // (parity-preserving default path).
    let mut b = Bus::new();
    let _ = fetch(&mut b, 0x0800_0000);
    // BIOS_SHIM[3] = 0xEAFFFFFE (vector at 0x0C).
    assert_eq!(data32(&mut b, 0x0C, 0x0800_0004), 0xEAFF_FFFE);
    // Addresses >= 0x4000 are not BIOS at all: open bus.
    assert_eq!(data32(&mut b, 0x4000, 0x0800_0004), 0);
}
