use gba_core::apu::Apu;
use gba_core::bus::Bus;

#[test]
fn fifo_b_dma_trigger_special() {
    let mut b = Bus::new();
    b.attach_apu(Apu::new());
    // master ON
    b.write16(0x0400_0084, 0x80, 0);
    // SOUNDCNT_L vol 7/7 all L+R
    b.write16(0x0400_0080, 0x7FFF, 0);
    // source buffer: 16 bytes of 0x80 (-128)
    for i in 0..16u32 {
        b.write8(0x0200_0030 + i, 0x80, 0);
    }
    // DMA1: SAD=0x02000030, DAD=0x040000A4, CNT_L=4 (32-bit), CNT_H=0xB640
    b.write32(0x0400_00BC, 0x0200_0030, 0);
    b.write32(0x0400_00C0, 0x0400_00A4, 0);
    b.write16(0x0400_00C4, 4, 0);
    b.write16(0x0400_00C6, 0xB640, 0);
    assert!(b.dma().ch[1].queued, "CNT_H 0xB640 queues channel 1");
    // SOUNDCNT_H: FIFO B on TM0, L+R, vol 100%
    b.write16(0x0400_0082, 0x3008, 0);
    // fifo_low should now be true (master on, dma_b active, level 0 <= 16)
    let low = b.apu().unwrap().fifo_low();
    println!("fifo_low after arm = {low}");
    assert!(low, "fifo_low must be true with empty active FIFO B");
    // trigger special DMA
    b.dma_trigger_special();
    let level = b.apu().unwrap().fifo_level(1);
    println!("fifo_b level after trigger = {level}");
    assert_eq!(level, 16, "4 x 32-bit transfers = 16 bytes in FIFO B");
    assert!(b.dma().ch[1].queued, "repeat re-arms");
}
