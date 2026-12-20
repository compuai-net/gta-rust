//! DMA pointer latching (GBATEK "DMA Transfer Channels").
//!
//! A repeating DMA channel latches SAD/DAD on the 0->1 enable edge and keeps
//! advancing them across repeats; it does NOT re-read the programmed
//! registers. The pre-fix code re-read `sad`/`dad` on every run, so a
//! repeating FIFO DMA replayed the same 16 bytes forever (Crash Bandicoot:
//! 22 refills/frame, identical four words, DMA1 source stuck at
//! 0x03001b80; spectral line at 21 kHz / 16 samples).
//!
//! FIFO (special-timing) refills always move exactly 4 words regardless of
//! CNT_L (GBATEK).

use gba_core::apu::Apu;
use gba_core::bus::Bus;

const EWRAM: u32 = 0x0200_0000;
const FIFO_A: u32 = 0x0400_00A0;
const DMA_BASE: u32 = 0x0400_00B0;

fn arm_apu(b: &mut Bus) {
    // master ON, SOUNDCNT_L vol 7/7 all L+R
    b.write16(0x0400_0084, 0x80, 0);
    b.write16(0x0400_0080, 0x7FFF, 0);
    // SOUNDCNT_H: FIFO A on TM0 (bit 10 = 0), DMA A enabled L+R (bits 8/9)
    b.write16(0x0400_0082, 0x0300, 0);
}

fn write_word(b: &mut Bus, addr: u32, v: u32) {
    b.write32(addr, v, 0);
}

#[test]
fn fifo_dma_advances_source_across_refills() {
    let mut b = Bus::new();
    b.attach_apu(Apu::new());
    arm_apu(&mut b);

    // 4 distinct words (16 bytes) at EWRAM+0x30; each byte in a word is
    // unique so the FIFO byte order is unambiguous.
    write_word(&mut b, EWRAM + 0x30, 0x0403_0201);
    write_word(&mut b, EWRAM + 0x34, 0x0807_0605);
    write_word(&mut b, EWRAM + 0x38, 0x0C0B_0A09);
    write_word(&mut b, EWRAM + 0x3C, 0x100F_0E0D);

    // DMA0: SAD=EWRAM+0x30, DAD=FIFO A, CNT_L=4 (32-bit),
    // CNT_H=0xB640 = enable|32-bit|special(3)|repeat|src-inc|dst-fixed.
    b.write32(DMA_BASE + 0x00, EWRAM + 0x30, 0);
    b.write32(DMA_BASE + 0x04, FIFO_A, 0);
    b.write16(DMA_BASE + 0x08, 4, 0);
    b.write16(DMA_BASE + 0x0A, 0xB640, 0);
    assert!(b.dma().ch[0].queued, "special timing queues channel 0");
    assert_eq!(b.dma().ch[0].cur_sad, EWRAM + 0x30, "latched on enable");

    // Refill 1: bytes 01..10 in FIFO A.
    b.dma_trigger_special();
    assert_eq!(b.apu().unwrap().fifo_level(0), 16, "refill 1: 4 words");
    assert_eq!(
        b.dma().ch[0].cur_sad,
        EWRAM + 0x40,
        "source advanced by 16 bytes after refill 1"
    );

    // Drain the FIFO through timer overflows (TM0) and refill again. The
    // second refill must come from EWRAM+0x40 -- the next 16 bytes -- not
    // replay word 0x04030201.
    write_word(&mut b, EWRAM + 0x40, 0x1413_1211);
    write_word(&mut b, EWRAM + 0x44, 0x1817_1615);
    write_word(&mut b, EWRAM + 0x48, 0x1C1B_1A19);
    write_word(&mut b, EWRAM + 0x4C, 0x201F_1E1D);
    for _ in 0..16 {
        b.apu_mut().unwrap().on_timer_overflow(0);
    }
    assert_eq!(b.apu().unwrap().fifo_level(0), 0, "FIFO drained");

    b.dma_trigger_special();
    assert_eq!(b.apu().unwrap().fifo_level(0), 16, "refill 2: 4 words");
    assert_eq!(
        b.dma().ch[0].cur_sad,
        EWRAM + 0x50,
        "source advanced by another 16 bytes after refill 2"
    );

    // First byte of refill 2 is 0x11 (LSB of word 0x14131211). The pre-fix
    // code would replay 0x01 here.
    b.apu_mut().unwrap().on_timer_overflow(0);
    assert_eq!(b.apu().unwrap().fifo_cur(0), 0x11, "refill 2 first sample");
    // Programmed SAD untouched (hardware keeps it).
    assert_eq!(b.dma().ch[0].sad, EWRAM + 0x30);
}

#[test]
fn fifo_dma_ignores_cnt_l() {
    let mut b = Bus::new();
    b.attach_apu(Apu::new());
    arm_apu(&mut b);

    // CNT_L = 0 means hardware-max 0x4000 units for ch 0-2 -- a FIFO DMA
    // must still move exactly 4 words (16 bytes), never 64 KiB.
    for i in 0..16u32 {
        b.write8(EWRAM + 0x30 + i, 0x80, 0);
    }
    b.write32(DMA_BASE + 0x00, EWRAM + 0x30, 0);
    b.write32(DMA_BASE + 0x04, FIFO_A, 0);
    b.write16(DMA_BASE + 0x08, 0, 0);
    b.write16(DMA_BASE + 0x0A, 0xB640, 0);
    b.dma_trigger_special();
    assert_eq!(b.apu().unwrap().fifo_level(0), 16, "FIFO refill = 4 words");
    assert_eq!(b.dma().ch[0].cur_sad, EWRAM + 0x40);
    assert!(b.dma().ch[0].queued, "repeat re-arms");
}

#[test]
fn vblank_repeat_dma_advances_dest() {
    let mut b = Bus::new();
    // 2-word source at EWRAM+0x60.
    write_word(&mut b, EWRAM + 0x60, 0xAABB_CCDD);
    write_word(&mut b, EWRAM + 0x64, 0x1122_3344);
    // DMA2: SAD=EWRAM+0x60, DAD=EWRAM+0x80, CNT_L=2 (32-bit),
    // CNT_H=0x9400 = enable|32-bit|VBlank(1)|repeat|src-inc|dst-inc.
    b.write32(DMA_BASE + 2 * 12 + 0x00, EWRAM + 0x60, 0);
    b.write32(DMA_BASE + 2 * 12 + 0x04, EWRAM + 0x80, 0);
    b.write16(DMA_BASE + 2 * 12 + 0x08, 2, 0);
    b.write16(DMA_BASE + 2 * 12 + 0x0A, 0x9400, 0);

    b.dma_signal_vblank();
    assert_eq!(b.read32(EWRAM + 0x80, 0, false), 0xAABB_CCDD, "frame 1 word 0");
    assert_eq!(b.read32(EWRAM + 0x84, 0, false), 0x1122_3344, "frame 1 word 1");
    assert_eq!(b.dma().ch[2].cur_sad, EWRAM + 0x68, "src advanced 8 bytes");
    assert_eq!(b.dma().ch[2].cur_dad, EWRAM + 0x88, "dst advanced 8 bytes");

    // Frame 2 must continue at cur_sad/cur_dad (both now zero-filled),
    // not replay the source into the same destination.
    b.dma_signal_vblank();
    assert_eq!(
        b.read32(EWRAM + 0x80, 0, false),
        0xAABB_CCDD,
        "frame 1 data still at EWRAM+0x80"
    );
    assert_eq!(
        b.read32(EWRAM + 0x88, 0, false),
        0,
        "frame 2 wrote zeros from cur_sad"
    );
}

#[test]
fn reprogram_without_disable_relatches_only_on_enable_edge() {
    let mut b = Bus::new();
    b.attach_apu(Apu::new());
    arm_apu(&mut b);
    for i in 0..32u32 {
        b.write8(EWRAM + 0x30 + i, 0x80, 0);
    }
    b.write32(DMA_BASE + 0x00, EWRAM + 0x30, 0);
    b.write32(DMA_BASE + 0x04, FIFO_A, 0);
    b.write16(DMA_BASE + 0x08, 4, 0);
    b.write16(DMA_BASE + 0x0A, 0xB640, 0);
    b.dma_trigger_special();
    assert_eq!(b.dma().ch[0].cur_sad, EWRAM + 0x40);

    // Rewriting SAD while enable stays set must NOT relatch (no 0->1 edge).
    b.write32(DMA_BASE + 0x00, EWRAM + 0x30, 0);
    assert_eq!(
        b.dma().ch[0].cur_sad,
        EWRAM + 0x40,
        "no relatch while enable stays set"
    );

    // Disable, then re-enable: latches from the new programmed address.
    b.write16(DMA_BASE + 0x0A, 0x3640, 0);
    b.write16(DMA_BASE + 0x0A, 0xB640, 0);
    assert_eq!(
        b.dma().ch[0].cur_sad,
        EWRAM + 0x30,
        "relatch on fresh 0->1 enable edge"
    );
}
