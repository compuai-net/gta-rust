//! DMA writes into the IO window land in the register file.
//!
//! Castlevania: Harmony of Dissonance programs BGCNT0..3 (scrbase 28..31)
//! and BG0_HOFS (0x83) exclusively via DMA. The IO-skip added in e45a2eb
//! ("DMA writes into the IO window outside the APU FIFO ports are
//! ignored") dropped those transfers, so every BGCNT stayed 0 and the
//! title screen rendered all four layers from screen block 0.
//!
//! Sound-FIFO DMAs cannot overflow the IO block anymore: their
//! destination is fixed (dad0, see fifo_dma_fixed_dest_test), so a
//! CNT_L=0 FIFO DMA writes 0x4000 units to the FIFO port itself, never
//! to IE/IF/IME. Non-FIFO DMA writes to IO must therefore land.

use gba_core::bus::Bus;

const EWRAM: u32 = 0x0200_0000;
const DMA0: u32 = 0x0400_00B0; // SAD0
const BGCNT0: u32 = 0x0400_0008;
const BG0_HOFS: u32 = 0x0400_0010;

#[test]
fn dma_32bit_write_to_bgcnt_lands() {
    let mut b = Bus::new();
    // Source: one 32-bit word holding BGCNT0=0x1C02, BGCNT1=0x1D02.
    b.write32(EWRAM, 0x1D02_1C02, 0);
    // DMA0: SAD=EWRAM, DAD=BGCNT0, CNT_L=1, CNT_H=0x8400 (enable | immediate | 32-bit).
    b.write32(DMA0, EWRAM, 0);
    b.write32(DMA0 + 4, BGCNT0, 0);
    b.write16(DMA0 + 8, 1, 0);
    b.write16(DMA0 + 10, 0x8400, 0);
    assert_eq!(b.read16(BGCNT0, 0, false), 0x1C02, "DMA must program BGCNT0");
    assert_eq!(b.read16(BGCNT0 + 2, 0, false), 0x1D02, "DMA must program BGCNT1");
}

#[test]
fn dma_16bit_write_to_hofs_lands() {
    let mut b = Bus::new();
    b.write16(EWRAM, 0x0083, 0);
    // DMA0: SAD=EWRAM, DAD=BG0_HOFS, CNT_L=1, CNT_H=0x8000 (enable | immediate | 16-bit).
    b.write32(DMA0, EWRAM, 0);
    b.write32(DMA0 + 4, BG0_HOFS, 0);
    b.write16(DMA0 + 8, 1, 0);
    b.write16(DMA0 + 10, 0x8000, 0);
    assert_eq!(b.read16(BG0_HOFS, 0, false), 0x0083, "DMA must program BG0_HOFS");
}
