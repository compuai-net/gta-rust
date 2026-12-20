//! Temporary probe for the 0x68 (CH3 bank 1) and 0x62/0x63 (sweep) failures.
//! Replays the ROM's exact register sequence through Apu directly.
use gba_core::apu::Apu;

fn base() -> Apu {
    let mut a = Apu::new();
    a.on_write(0x0400_0084, 0x80, 2); // SOUNDCNT_X master ON
    a.on_write(0x0400_0080, 0x7FFF, 2); // SOUNDCNT_L
    a.on_write(0x0400_0082, 0x2, 2); // SOUNDCNT_H PSG 100%
    a
}

#[test]
fn probe_68_ch3_bank1_ff() {
    let mut a = base();
    // NR30 bit 6 = bank SELECT.  To write bank 1, the playing bank must be 0:
    // NR30 = 0x80 (enabled, bank 0) -> writes hit non-playing bank 1.
    a.on_write(0x0400_0070, 0x80, 2);
    for i in 0..16u32 {
        a.on_write(0x0400_0090 + i, 0xFF, 1);
    }
    a.on_write(0x0400_0070, 0xC0, 2); // playing bank 1, ENABLED
    a.on_write(0x0400_0072, 0x2000, 2); // NR31 length 0, NR32 vol 100%
    a.on_write(0x0400_0074, 0x8100, 2); // NR34 start, rate 0x100
    for _ in 0..4800 {
        a.sample_tick();
    }
    assert_eq!(a.psg_ch3_digit(), 15, "CH3 digit should be 15 (wave 0xFF)");
}

#[test]
fn probe_62_sweep_overflow() {
    let mut a = base();
    a.on_write(0x0400_0060, 0x21, 2); // NR10 time 2, up, shift 1
    a.on_write(0x0400_0062, 0xF0F0, 2);
    a.on_write(0x0400_0064, 0x8700, 2); // start, freq 0x700
    // First ~754 ticks still sound (sweep interval 15.6 ms); measure the
    // tail only: after 0.05 s the sweep must have overflowed (>2047) -> off.
    for _ in 0..2400 {
        a.sample_tick();
    }
    let mut peak = 0i16;
    for _ in 0..2400 {
        peak = peak.max(a.sample_tick().abs());
    }
    println!("sweep overflow tail peak: {peak}, freq idx {}", a.psg_tone_freq(0));
    assert_eq!(peak, 0, "sweep overflow should silence the channel");
}

#[test]
fn probe_63_sweep_shift0() {
    let mut a = base();
    a.on_write(0x0400_0060, 0x20, 2); // NR10 time 2, up, shift 0
    a.on_write(0x0400_0062, 0xF0F0, 2);
    a.on_write(0x0400_0064, 0x8200, 2); // start, freq 0x200
    for _ in 0..4800 {
        a.sample_tick();
    }
    assert_eq!(a.psg_tone_freq(0), 0x200, "shift 0 -> delta 0 -> freq constant");
}
