//! Sound-FIFO DMA destination is a FIXED port (GBATEK "DMA Transfer
//! Channels": special-timing FIFO transfers ignore the destination control
//! bits and always write 4 words to the FIFO port).
//!
//! Zelda: The Minish Cap arms DMA1 with cnt_h=0xb600 = enable | special(3) |
//! repeat | 32-bit | src-inc | DEST-INC. Before the fix, `dma_run_channel`
//! honored destCtrl=increment, so `cur_dad` walked out of the 0x040000A0
//! FIFO window on the very first refill; every later refill missed the
//! FIFOs, `fifo_low()` stayed true and the machine loop re-fired the
//! channel endlessly (cur_dad advanced ~5 MB per frame, FIFO_A empty,
//! no sound). With the fix, cur_dad stays on the programmed DAD and the
//! FIFO fills on every refill.

use gba_core::apu::Apu;
use gba_core::bus::Bus;

const EWRAM: u32 = 0x0200_0000;
const FIFO_A: u32 = 0x0400_00A0;
const DMA_BASE: u32 = 0x0400_00B0;

fn arm_apu(b: &mut Bus) {
    b.write16(0x0400_0084, 0x80, 0); // SOUNDCNT_X master ON
    b.write16(0x0400_0080, 0x7FFF, 0); // SOUNDCNT_L volume
    // SOUNDCNT_H: FIFO A on TM0 (bit 10 = 0), DMA A enabled (bits 8/9)
    b.write16(0x0400_0082, 0x0300, 0);
}

fn write_word(b: &mut Bus, addr: u32, v: u32) {
    b.write32(addr, v, 0);
}

#[test]
fn fifo_dma_dest_increment_stays_on_fifo_port() {
    let mut b = Bus::new();
    b.attach_apu(Apu::new());
    arm_apu(&mut b);

    // 8 distinct words at EWRAM+0x30 (two refills' worth).
    for i in 0..8u32 {
        write_word(&mut b, EWRAM + 0x30 + i * 4, 0x0403_0201 + i * 0x0404_0404);
    }

    // DMA1: SAD=EWRAM+0x30, DAD=FIFO A, CNT_L=4, CNT_H=0xb600
    // (enable | special(3) | repeat | 32-bit | src-inc | DEST-INC).
    b.write32(DMA_BASE + 0x0C, EWRAM + 0x30, 0);
    b.write32(DMA_BASE + 0x10, FIFO_A, 0);
    b.write16(DMA_BASE + 0x14, 4, 0);
    b.write16(DMA_BASE + 0x16, 0xB600, 0);
    assert!(b.dma().ch[1].queued, "special timing queues channel 1");
    assert_eq!(b.dma().ch[1].cur_dad, FIFO_A, "latched on enable");

    // Refill 1 must land in FIFO_A, and cur_dad must NOT advance.
    b.dma_trigger_special();
    assert_eq!(b.apu().unwrap().fifo_level(0), 16, "refill 1: 4 words in FIFO A");
    assert_eq!(
        b.dma().ch[1].cur_dad,
        FIFO_A,
        "FIFO port is fixed: dest increment must be ignored"
    );
    assert_eq!(
        b.dma().ch[1].cur_sad,
        EWRAM + 0x40,
        "source still advances by 16 bytes"
    );

    // Drain the FIFO through TM0 overflows and refill again: the second
    // refill must also land in FIFO_A (not at FIFO_A+16, which is the DMA
    // window and would be skipped / corrupt state).
    for _ in 0..16 {
        b.apu_mut().unwrap().on_timer_overflow(0);
    }
    assert_eq!(b.apu().unwrap().fifo_level(0), 0, "FIFO drained");
    b.dma_trigger_special();
    assert_eq!(b.apu().unwrap().fifo_level(0), 16, "refill 2: 4 words in FIFO A");
    assert_eq!(
        b.dma().ch[1].cur_dad,
        FIFO_A,
        "dest stays fixed across refills"
    );
    assert_eq!(b.dma().ch[1].cur_sad, EWRAM + 0x50, "source advanced again");
}
