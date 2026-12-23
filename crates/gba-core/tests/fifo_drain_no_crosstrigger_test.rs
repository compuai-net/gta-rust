//! Sound-FIFO DMAs must not be drained by accesses to a neighbouring
//! FIFO port. `dma_drain` used to run any queued channel whose destination
//! range covered the accessed address; for a FIFO channel that range is
//! [port, port+16), so DMA2's word writes to FIFO B (0x040000A4) fell
//! inside DMA1's range [FIFO A 0x040000A0, +16). Every DMA2 word write
//! re-ran DMA1: FIFO A received 5x pushes (1 own refill + 4 cross-triggers),
//! most dropped in a full FIFO, and DMA1's source advanced 5x too fast --
//! SpongeBob's garbled sound (measured: pushA 166960/s vs. popA 32951/s,
//! pushB 33392/s vs. popB 32951/s). FIFO DMAs are pumped only by the
//! half-empty condition (`dma_trigger_special`).

use gba_core::apu::Apu;
use gba_core::bus::Bus;

const EWRAM: u32 = 0x0200_0000;
const FIFO_A: u32 = 0x0400_00A0;
const FIFO_B: u32 = 0x0400_00A4;
const DMA_BASE: u32 = 0x0400_00B0; // 12-byte blocks: ch1 at +0x0C, ch2 at +0x18

fn arm_apu(b: &mut Bus) {
    b.write16(0x0400_0084, 0x80, 0); // SOUNDCNT_X master ON
    b.write16(0x0400_0080, 0x7FFF, 0); // SOUNDCNT_L volume
    // SOUNDCNT_H: both FIFOs enabled, A on TM0, B on TM1.
    b.write16(0x0400_0082, 0xda06, 0);
}

fn arm_fifo_dma(b: &mut Bus, ch: usize, sad: u32, dad: u32) {
    let base = DMA_BASE + ch as u32 * 12;
    b.write32(base, sad, 0); // SAD
    b.write32(base + 4, dad, 0); // DAD
    b.write16(base + 8, 0, 0); // CNT_L (FIFO: fixed 4 words regardless)
    b.write16(base + 10, 0xB640, 0); // enable|special|repeat|32-bit|src-inc|dst-fixed
}

#[test]
fn fifo_b_writes_do_not_drain_fifo_a_channel() {
    let mut b = Bus::new();
    b.attach_apu(Apu::new());
    arm_apu(&mut b);

    // Distinct words at both sources (two refills' worth each).
    for i in 0..8u32 {
        b.write32(EWRAM + 0x100 + i * 4, 0x1111_1111 + i, 0);
        b.write32(EWRAM + 0x200 + i * 4, 0x2222_2222 + i, 0);
    }
    arm_fifo_dma(&mut b, 1, EWRAM + 0x100, FIFO_A);
    arm_fifo_dma(&mut b, 2, EWRAM + 0x200, FIFO_B);
    assert!(b.dma().ch[1].queued && b.dma().ch[2].queued);

    // One legitimate half-empty refill for both channels.
    b.dma_trigger_special();
    assert_eq!(b.apu().unwrap().fifo_level(0), 16, "FIFO A refilled once");
    assert_eq!(b.apu().unwrap().fifo_level(1), 16, "FIFO B refilled once");
    assert_eq!(b.dma().ch[1].cur_sad, EWRAM + 0x110, "DMA1 advanced 16 bytes");
    assert_eq!(b.dma().ch[2].cur_sad, EWRAM + 0x210, "DMA2 advanced 16 bytes");

    // Simulate DMA2's transfer: 4 word writes to the FIFO B port. Each
    // write32 passes through dma_drain -- before the fix, all four also
    // re-ran DMA1 (0xA4 is inside DMA1's [0xA0, 0xB0) drain range).
    for i in 0..4u32 {
        b.write32(FIFO_B, 0x3333_3333 + i, 0);
    }

    assert_eq!(
        b.dma().ch[1].cur_sad,
        EWRAM + 0x110,
        "FIFO B port writes must not re-run the FIFO A channel"
    );
    assert_eq!(
        b.apu().unwrap().fifo_level(0),
        16,
        "FIFO A must not be flooded by cross-triggered refills"
    );
    // The writes themselves still land in FIFO B (16 refill bytes + 4 direct
    // words, capped at 32): the port write path is unaffected.
    assert_eq!(b.apu().unwrap().fifo_level(1), 32, "direct FIFO B writes land");
}
