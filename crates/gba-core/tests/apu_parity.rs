//! APU parity tests: 1:1 port of gba-emulator/tests/apu_test.cpp (Step 10/10a/10b
//! acceptance tests).  The two Bus-integration cases (test_timer_block_drives_fifo,
//! test_dma_to_fifo_playback) land with the bus module (MIGRATION.md phase 3/4).
//! Expected values are the C++ golden numbers (2730, 10837, -10922, -5461, 1152).

use gba_core::apu::Apu;

// Sound MMIO (GBATEK).
const CNT_L: u32 = 0x0400_0080;
const CNT_H: u32 = 0x0400_0082;
const CNT_X: u32 = 0x0400_0084;
const BIAS: u32 = 0x0400_0088;
const FIFO_A: u32 = 0x0400_00A0;
const FIFO_B: u32 = 0x0400_00A4;

// SOUNDCNT_H bits used by these tests.
const H_A_VOL100: u16 = 0x0004; // bit 2
const H_A_EN_R: u16 = 0x0100; // bit 8
const H_A_EN_L: u16 = 0x0200; // bit 9
const H_A_TM1: u16 = 0x0400; // bit 10
const H_A_RST: u16 = 0x0800; // bit 11
const H_B_EN_R: u16 = 0x1000; // bit 12
const H_B_EN_L: u16 = 0x2000; // bit 13
const H_B_TM1: u16 = 0x4000; // bit 14
const H_B_RST: u16 = 0x8000; // bit 15

// PSG channel registers.
const CH1_L: u32 = 0x0400_0060;
const CH1_H: u32 = 0x0400_0062;
const CH1_X: u32 = 0x0400_0064;
const CH2_L: u32 = 0x0400_0068;
const CH2_X: u32 = 0x0400_006C;
const CH3_L: u32 = 0x0400_0070;
const CH3_H: u32 = 0x0400_0072;
const CH3_X: u32 = 0x0400_0074;
const CH4_L: u32 = 0x0400_0078;
const CH4_X: u32 = 0x0400_007C;
const WAVE0: u32 = 0x0400_0090;

// Helpers mirroring the C++ Harness (Bus write16/read16 -> Apu on_write/on_read).
fn w16(a: &mut Apu, addr: u32, v: u16) {
    a.on_write(addr, v as u32, 2);
}
fn w8(a: &mut Apu, addr: u32, v: u8) {
    a.on_write(addr, v as u32, 1);
}
fn w32(a: &mut Apu, addr: u32, v: u32) {
    a.on_write(addr, v, 4);
}
fn r16(a: &Apu, addr: u32) -> u16 {
    a.on_read(addr, 2) as u16
}
fn r8(a: &Apu, addr: u32) -> u8 {
    a.on_read(addr, 1) as u8
}

/// Master on + PSG 100% volume (SOUNDCNT_H bits 0-1 = 2) + given SOUNDCNT_L.
fn psg_setup(a: &mut Apu, cnt_l: u16) {
    w16(a, CNT_X, 0x0080);
    w16(a, CNT_L, cnt_l);
    w16(a, CNT_H, 0x0002);
}

/// CH1: 50% duty, initial volume 15, no envelope/length. CNT_H = 0xF080.
fn ch1_setup50(a: &mut Apu, freq_idx: u16) {
    w16(a, CH1_L, 0); // sweep off
    w16(a, CH1_H, 0xF080); // duty 50%, init vol 15
    w16(a, CH1_X, freq_idx); // start (lenient model)
}

#[test]
fn master_off_silence() {
    let mut h = Apu::new();
    assert!(!h.master_enabled(), "master disabled by default");
    assert_eq!(h.sample_tick(), 0, "master-off: sampleTick is silent");
}

#[test]
fn control_reg_echo() {
    let mut h = Apu::new();
    w16(&mut h, CNT_L, 0x1234);
    w16(&mut h, CNT_H, 0x0A00);
    w16(&mut h, CNT_X, 0x0080);
    w16(&mut h, BIAS, 0x0200);
    assert_eq!(r16(&h, CNT_L), 0x1234, "SOUNDCNT_L echo");
    assert_eq!(r16(&h, CNT_H), 0x0A00, "SOUNDCNT_H echo");
    assert_eq!(r16(&h, CNT_X), 0x0080, "SOUNDCNT_X echo");
    assert_eq!(r16(&h, BIAS), 0x0200, "SOUNDBIAS echo @ 0x04000088");
    assert!(h.master_enabled(), "SOUNDCNT_X bit7 enables the master");
    w16(&mut h, 0x0400_0060, 0x00FF);
    assert_eq!(r16(&h, 0x0400_0060), 0x00FF, "SOUND1CNT_L echo");
    assert_eq!(r16(&h, FIFO_A), 0, "FIFO_A reads as 0 (WO)");
}

#[test]
fn fifo_byte_order() {
    let mut h = Apu::new();
    w16(&mut h, CNT_X, 0x0080); // master on
    w16(&mut h, CNT_H, H_A_TM1); // A -> TM1 (not enabled yet)
    w32(&mut h, FIFO_A, 0x0806_0402); // bytes 02,04,06,08 (LSB first)
    assert_eq!(h.fifo_level(0), 4, "32-bit FIFO write pushes 4 BYTES");
    w16(&mut h, CNT_H, H_A_TM1 | H_A_EN_R); // + A enable RIGHT
    h.on_timer_overflow(1); // TM1 overflow pops one byte
    assert_eq!(h.fifo_cur(0), 0x02, "replay order: LSB (0x02) first");
    h.on_timer_overflow(1);
    assert_eq!(h.fifo_cur(0), 0x04, "then 0x04");
    h.on_timer_overflow(1);
    assert_eq!(h.fifo_cur(0), 0x06, "then 0x06");
    h.on_timer_overflow(1);
    assert_eq!(h.fifo_cur(0), 0x08, "then 0x08 (MSB)");
    // 16-bit write: low byte first; signed interpretation.
    w16(&mut h, FIFO_A, 0x019C); // bytes 0x9C (-100), 0x01
    h.on_timer_overflow(1);
    assert_eq!(
        h.fifo_cur(0),
        -100,
        "16-bit write: low byte (0x9C = -100) first"
    );
    h.on_timer_overflow(1);
    assert_eq!(h.fifo_cur(0), 1, "16-bit write: high byte (0x01) second");
}

#[test]
fn fifo_push_level() {
    let mut h = Apu::new();
    w16(&mut h, CNT_X, 0x0080);
    w16(&mut h, CNT_H, H_A_EN_L); // bit 9 = DMA A enable LEFT
    w8(&mut h, FIFO_A, 100);
    w8(&mut h, FIFO_A, 156); // -100
    assert_eq!(
        h.fifo_level(0),
        2,
        "FIFO A level=2 bytes after two 8-bit pushes"
    );
    assert_eq!(h.fifo_level(1), 0, "FIFO B level=0");
    assert!(
        h.fifo_low(),
        "FIFO low at level 2 (<= 16 bytes), DMA A enabled"
    );
}

#[test]
fn fifo_low_gating() {
    let mut h = Apu::new();
    w16(&mut h, CNT_X, 0x0080);
    for i in 0..16u16 {
        w16(&mut h, FIFO_B, 100 + i); // B full (32 B)
    }
    assert!(
        !h.fifo_low(),
        "no DMA-enable bits: fifoLow false (empty A ignored)"
    );
    w16(&mut h, CNT_H, H_A_EN_L);
    assert!(
        h.fifo_low(),
        "A enabled + A empty -> low (B full irrelevant)"
    );
    w16(&mut h, CNT_H, H_B_EN_R);
    assert!(!h.fifo_low(), "B enabled + B full (32 B > 16) -> not low");
    w16(&mut h, CNT_H, H_A_EN_R);
    assert!(h.fifo_low(), "A-RIGHT enable also counts");
    w16(&mut h, CNT_H, H_B_EN_L);
    assert!(!h.fifo_low(), "B-LEFT enable also counts (B still full)");
    w16(&mut h, CNT_H, 0x0000);
    assert!(!h.fifo_low(), "enable bits cleared: fifoLow false again");
}

#[test]
fn sndcnth_fifo_reset_pulse() {
    let mut h = Apu::new();
    w16(&mut h, CNT_X, 0x0080);
    w16(&mut h, CNT_H, H_A_RST); // bit 11 rising edge (A empty)
    w8(&mut h, FIFO_A, 111);
    w8(&mut h, FIFO_A, 222);
    assert_eq!(h.fifo_level(0), 2, "pushed 2 bytes into A");
    w16(&mut h, CNT_H, 0x0000); // bit falls
    w16(&mut h, CNT_H, H_A_RST); // rising edge -> reset A
    assert_eq!(h.fifo_level(0), 0, "bit-11 rising edge resets FIFO A");
    w8(&mut h, FIFO_A, 0x4D);
    w16(&mut h, CNT_H, H_A_RST); // same value: NO edge
    assert_eq!(h.fifo_level(0), 1, "bit held high: no repeated reset");
    w8(&mut h, FIFO_B, 0xBC);
    w16(&mut h, CNT_H, H_B_RST); // bit 15 rising edge -> reset B
    assert_eq!(h.fifo_level(1), 0, "bit-15 rising edge resets FIFO B");
}

#[test]
fn timer_driven_consumption() {
    let mut h = Apu::new();
    w16(&mut h, CNT_X, 0x0080); // master on
    w16(&mut h, CNT_H, H_A_TM1); // A selects TM1, NOT enabled
    w8(&mut h, FIFO_A, 0x41); // 'A' = +65
    h.on_timer_overflow(0); // TM0 overflow: A selects TM1
    assert_eq!(
        h.fifo_level(0),
        1,
        "TM0 overflow: A (selects TM1) untouched"
    );
    w16(&mut h, CNT_H, H_A_TM1 | H_A_EN_R); // + A enable
    h.on_timer_overflow(1); // TM1 overflow -> pops one byte
    assert_eq!(
        h.fifo_level(0),
        0,
        "TM1 overflow + A enabled: byte consumed"
    );
    assert_eq!(h.fifo_cur(0), 0x41, "latched 0x41");
    // FIFO B on TM0 (bit 14 = 0), disabled -> untouched by a TM0 overflow.
    w16(&mut h, CNT_H, 0x0000);
    w8(&mut h, FIFO_B, 0x5F); // '_' = +95
    h.on_timer_overflow(0);
    assert_eq!(
        h.fifo_level(1),
        1,
        "disabled B: timer overflow does not consume"
    );
    w16(&mut h, CNT_H, H_B_EN_R); // B enable RIGHT (timer still TM0)
    h.on_timer_overflow(0);
    assert_eq!(
        h.fifo_level(1),
        0,
        "B enabled + TM0 select: TM0 overflow consumes"
    );
    assert_eq!(h.fifo_cur(1), 0x5F, "B latched 0x5F");
}

#[test]
fn playback_mix_level() {
    let mut h = Apu::new();
    w16(&mut h, CNT_X, 0x0080);
    w16(&mut h, CNT_H, H_A_TM1 | H_A_EN_R | H_A_VOL100);
    w8(&mut h, FIFO_A, 0x7F); // +127
    h.on_timer_overflow(1);
    assert_eq!(h.fifo_cur(0), 127, "latched +127");
    assert_eq!(
        h.sample_tick(),
        10837,
        "FIFO-only full-scale: 508/1536 -> 10837"
    );
    w8(&mut h, FIFO_A, 0x80); // -128
    h.on_timer_overflow(1);
    assert_eq!(
        h.sample_tick(),
        -10922,
        "FIFO-only negative full-scale: -512 -> -10922"
    );
    // 50% volume (bit 2 clear): x2 gain -> -128*2 = -256 -> -5461.
    w16(&mut h, CNT_H, H_A_TM1 | H_A_EN_R); // A volume 50%
    w8(&mut h, FIFO_A, 0x80);
    h.on_timer_overflow(1);
    assert_eq!(
        h.sample_tick(),
        -5461,
        "FIFO A at 50% volume: -256 -> -5461"
    );
}

#[test]
fn fifo_ab_mix() {
    let mut h = Apu::new();
    w16(&mut h, CNT_X, 0x0080);
    // A: timer TM0 (bit10=0), enable R, 100% | B: timer TM1, enable R, 50%
    w16(&mut h, CNT_H, H_B_TM1 | H_B_EN_R | H_A_EN_R | H_A_VOL100);
    w8(&mut h, FIFO_A, 0x40); // +64
    w8(&mut h, FIFO_B, 0xC0); // -64
    h.on_timer_overflow(0); // A consumed (TM0)
    h.on_timer_overflow(1); // B consumed (TM1)
    assert_eq!(h.fifo_cur(0), 64, "A latched +64");
    assert_eq!(h.fifo_cur(1), -64, "B latched -64");
    assert_eq!(h.sample_tick(), 2730, "A(+256) + B(-128) = 128 -> 2730");
}

#[test]
fn master_off_resets_fifo() {
    let mut h = Apu::new();
    w16(&mut h, CNT_X, 0x0080);
    w8(&mut h, FIFO_A, 99);
    assert_eq!(h.fifo_level(0), 1, "FIFO holds the byte");
    w16(&mut h, CNT_X, 0x0000); // master off -> FIFO reset
    assert_eq!(h.fifo_level(0), 0, "master-off resets the FIFO");
    assert_eq!(h.sample_tick(), 0, "master-off is silent");
}

#[test]
fn master_off_resets_psg_regs() {
    let mut h = Apu::new();
    w16(&mut h, CNT_X, 0x0080);
    w16(&mut h, 0x0400_0060, 0x00FF);
    w16(&mut h, 0x0400_0064, 0xABCD);
    assert_eq!(r16(&h, 0x0400_0060), 0x00FF, "PSG reg stored while on");
    w16(&mut h, CNT_X, 0x0000);
    assert_eq!(r16(&h, 0x0400_0060), 0, "master-off resets PSG regs (0x60)");
    assert_eq!(r16(&h, 0x0400_0064), 0, "master-off resets PSG regs (0x64)");
}

#[test]
fn fifo_overflow_caps() {
    let mut h = Apu::new();
    w16(&mut h, CNT_X, 0x0080);
    for i in 0..20u16 {
        w16(&mut h, FIFO_A, i);
    }
    assert_eq!(
        h.fifo_level(0),
        32,
        "FIFO caps at 32 bytes (drops when full)"
    );
}

#[test]
fn psg_ch1_tone_duty() {
    let mut h = Apu::new();
    psg_setup(&mut h, (7 << 4) | (1 << 12)); // master vol L=7, CH1 LEFT
    ch1_setup50(&mut h, 1024);
    let mut highs = 0;
    let mut edges = 0;
    let mut prev = -1;
    for _ in 0..3750 {
        let v = h.sample_tick();
        // Bipolar output (GBATEK): high phase -> +2730, low phase -> -2730.
        assert!(
            v == 2730 || v == -2730,
            "CH1 50% duty @ vol 15: bipolar output -2730/+2730"
        );
        if v == 2730 {
            highs += 1;
            if prev == -2730 {
                edges += 1;
            }
        }
        prev = v;
    }
    assert!(
        highs > 3750 * 4 / 10 && highs < 3750 * 6 / 10,
        "CH1 128 Hz 50% duty: ~50% high (got {highs}/3750)"
    );
    assert!(
        (8..=12).contains(&edges),
        "CH1 128 Hz: ~10 rising edges (got {edges})"
    );
}

#[test]
fn psg_ch1_duty_25() {
    let mut h = Apu::new();
    psg_setup(&mut h, (7 << 4) | (1 << 12));
    w16(&mut h, CH1_L, 0);
    w16(&mut h, CH1_H, (15 << 12) | (1 << 6)); // duty 25%, init vol 15
    w16(&mut h, CH1_X, 1024);
    let mut highs = 0;
    for _ in 0..3750 {
        if h.sample_tick() == 2730 {
            highs += 1;
        }
    }
    assert!(
        highs > 3750 / 8 && highs < 3750 * 2 / 5,
        "CH1 25% duty: high fraction ~25% (got {highs}/3750)"
    );
}

#[test]
fn psg_ch2_tone() {
    let mut h = Apu::new();
    psg_setup(&mut h, (7 << 4) | (2 << 12)); // CH2 LEFT (bit 13)
    w16(&mut h, CH2_L, (15 << 12) | (2 << 6)); // duty 50%, init vol 15
    w16(&mut h, CH2_X, 512);
    let mut highs = 0;
    let mut edges = 0;
    let mut prev = -1;
    for _ in 0..5625 {
        let v = h.sample_tick();
        assert!(v == 2730 || v == -2730, "CH2: bipolar output -2730/+2730");
        if v == 2730 {
            highs += 1;
            if prev == -2730 {
                edges += 1;
            }
        }
        prev = v;
    }
    assert!(
        highs > 5625 * 4 / 10 && highs < 5625 * 6 / 10,
        "CH2 85 Hz: ~50% high"
    );
    assert!(
        (8..=12).contains(&edges),
        "CH2: ~10 rising edges in 5625 ticks"
    );
}

#[test]
fn psg_envelope_down() {
    let mut h = Apu::new();
    psg_setup(&mut h, (7 << 4) | (1 << 12));
    w16(&mut h, CH1_L, 0);
    // init vol 15, envelope period 1, direction 0 (decrease), duty 50%
    w16(&mut h, CH1_H, (15 << 12) | (1 << 8) | (2 << 6));
    w16(&mut h, CH1_X, 1024);
    assert_eq!(
        h.sample_tick(),
        2730,
        "envelope start: first tick high at vol 15"
    );
    for _ in 0..12500 {
        h.sample_tick();
    }
    let mut any_sound = false;
    for _ in 0..1000 {
        if h.sample_tick() != 0 {
            any_sound = true;
        }
    }
    assert!(
        !any_sound,
        "envelope (period 1, decrease, init 15) reaches silence"
    );
}

#[test]
fn psg_length_expiry() {
    let mut h = Apu::new();
    psg_setup(&mut h, (7 << 4) | (1 << 12));
    w16(&mut h, CH1_L, 0);
    w16(&mut h, CH1_H, (15 << 12) | (2 << 6)); // duty 50%, vol 15, len 0
    w16(&mut h, CH1_X, 0x4000 | 1024); // length flag + freq
    assert_ne!(r16(&h, CNT_X) & 1, 0, "CH1 ON flag set while playing");
    let mut any_sound = false;
    for _ in 0..100 {
        if h.sample_tick() != 0 {
            any_sound = true;
        }
    }
    assert!(any_sound, "CH1 sounds before length expiry");
    for _ in 0..12100 {
        h.sample_tick();
    }
    let mut any_after = false;
    for _ in 0..200 {
        if h.sample_tick() != 0 {
            any_after = true;
        }
    }
    assert!(!any_after, "CH1 silent after length expiry (64/256 s)");
    assert_eq!(
        r16(&h, CNT_X) & 1,
        0,
        "CH1 ON flag cleared by length expiry"
    );
}

#[test]
fn psg_ch1_sweep() {
    let mut h = Apu::new();
    psg_setup(&mut h, (7 << 4) | (1 << 12));
    // NR10: shift 3, direction decrease (1), time 1 -> 0b0001_1011 = 0x1B
    w16(&mut h, CH1_L, 0x1B);
    w16(&mut h, CH1_H, 0xF080);
    w16(&mut h, CH1_X, 1024);
    assert_eq!(
        h.psg_tone_freq(0),
        1024,
        "sweep start: frequency = written index"
    );
    for _ in 0..3745 {
        h.sample_tick(); // ~10 sweep periods
    }
    let f = h.psg_tone_freq(0);
    assert!(
        f < 512 && f > 0,
        "sweep decrease: frequency dropped below half (got {f})"
    );
    // time=0 disables the sweep: frequency stays put.
    let mut h2 = Apu::new();
    psg_setup(&mut h2, (7 << 4) | (1 << 12));
    w16(&mut h2, CH1_L, 0);
    w16(&mut h2, CH1_H, 0xF080);
    w16(&mut h2, CH1_X, 1024);
    for _ in 0..3745 {
        h2.sample_tick();
    }
    assert_eq!(
        h2.psg_tone_freq(0),
        1024,
        "sweep time 0: frequency unchanged"
    );
}

#[test]
fn psg_ch3_wave() {
    let mut h = Apu::new();
    psg_setup(&mut h, (7 << 4) | (4 << 12)); // CH3 LEFT (bit 14)
                                             // NR30: bank select = 1 -> MMIO writes bank 0; not playing yet.
    w16(&mut h, CH3_L, 1 << 6);
    for i in 0..16 {
        w8(&mut h, WAVE0 + i, 0xF0); // digits: F,0,F,0,...
    }
    assert_eq!(
        r8(&h, WAVE0),
        0xF0,
        "wave RAM readback via non-playing bank"
    );
    // NR30: play (bit 7), bank 0, one bank.
    w16(&mut h, CH3_L, 0x80);
    // NR31/NR32: volume 100% (bits 13-14 = 1).
    w16(&mut h, CH3_H, 1 << 13);
    // NR33/NR34: rate index 0 -> 1024 digits/s.
    w16(&mut h, CH3_X, 0);
    let mut highs = 0;
    let mut edges = 0;
    let mut prev = -1;
    for _ in 0..4690 {
        let v = h.sample_tick();
        assert!(v == 2730 || v == -2730, "CH3 F0 wave: bipolar output -2730/+2730");
        if v == 2730 {
            highs += 1;
            if prev == -2730 {
                edges += 1;
            }
        }
        prev = v;
    }
    assert!(
        highs > 4690 * 35 / 100 && highs < 4690 * 65 / 100,
        "CH3 F0 wave: ~50% high (512 Hz square), got {highs}/4690"
    );
    assert!(
        (40..=60).contains(&edges),
        "CH3 F0 wave: ~50 rising edges (got {edges})"
    );
    // Mute (NR32 volume bits = 0) silences the channel.
    w16(&mut h, CH3_H, 0);
    let mut any = false;
    for _ in 0..500 {
        if h.sample_tick() != 0 {
            any = true;
        }
    }
    assert!(!any, "CH3 volume 0 (mute): silent");
}

#[test]
fn psg_ch4_noise() {
    let mut h = Apu::new();
    psg_setup(&mut h, (7 << 4) | (8 << 12)); // CH4 LEFT (bit 15)
    w16(&mut h, CH4_L, 0xF000); // init vol 15, no envelope
    w16(&mut h, CH4_X, 0); // 15-bit, r=0.5, s=0
    let mut highs = 0;
    let mut lows = 0;
    let mut first = [0i16; 300];
    for i in 0..1000 {
        let v = h.sample_tick();
        assert!(v == 2730 || v == -2730, "CH4 noise: bipolar output -2730/+2730");
        if v == 2730 {
            highs += 1;
        } else {
            lows += 1;
        }
        if i < 300 {
            first[i as usize] = v;
        }
    }
    assert!(highs > 0 && lows > 0, "CH4 noise: both levels appear");
    // Determinism: identical setup reproduces the identical stream.
    let mut h2 = Apu::new();
    psg_setup(&mut h2, (7 << 4) | (8 << 12));
    w16(&mut h2, CH4_L, 0xF000);
    w16(&mut h2, CH4_X, 0);
    for (i, slot) in first.iter().enumerate() {
        assert_eq!(
            h2.sample_tick(),
            *slot,
            "CH4 noise: deterministic LFSR stream (tick {i})"
        );
    }
    // 7-bit mode also produces noise (different tap).
    let mut h3 = Apu::new();
    psg_setup(&mut h3, (7 << 4) | (8 << 12));
    w16(&mut h3, CH4_L, 0xF000);
    w16(&mut h3, CH4_X, 1 << 3); // width = 7 bits
    let (mut h7, mut l7) = (0, 0);
    for _ in 0..1000 {
        if h3.sample_tick() == 2730 {
            h7 += 1;
        } else {
            l7 += 1;
        }
    }
    assert!(h7 > 0 && l7 > 0, "CH4 noise 7-bit mode: both levels appear");
}

#[test]
fn psg_master_volume_pan() {
    let mut h = Apu::new();
    psg_setup(&mut h, 7); // master vol R=7; no pan yet
    ch1_setup50(&mut h, 1024);
    w16(&mut h, CNT_L, 7 | (1 << 8)); // CH1 RIGHT, master R vol 7
    let v = h.sample_tick();
    assert!(
        v == 2730 || v == 0,
        "CH1 pan-R full: high=2730 (or low=0 this tick)"
    );
    w16(&mut h, CNT_L, 3 | (1 << 8)); // master R vol 3
    let mut v3 = 0;
    for _ in 0..400 {
        let v = h.sample_tick();
        if v != 0 {
            v3 = v;
            break;
        }
    }
    assert_eq!(v3, 1152, "CH1 master vol 3: 128*3/7 -> 1152");
    w16(&mut h, CNT_L, (7 << 4) | (1 << 12)); // CH1 LEFT, master L vol 7
    let mut vl = 0;
    for _ in 0..400 {
        let v = h.sample_tick();
        if v != 0 {
            vl = v;
            break;
        }
    }
    assert_eq!(vl, 2730, "CH1 master L vol 7: 2730");
    w16(&mut h, CNT_L, 0); // nothing enabled
    let mut any = false;
    for _ in 0..400 {
        if h.sample_tick() != 0 {
            any = true;
        }
    }
    assert!(!any, "CH1 pan disabled: silent");
}

#[test]
fn psg_on_flags() {
    let mut h = Apu::new();
    psg_setup(&mut h, 0x77); // all four channels R, master vol 7
    w16(&mut h, CH1_H, 0xF0BF); // duty 50%, vol 15, length 63
    w16(&mut h, CH1_X, 0x4000 | 1024); // length flag + start
    w16(&mut h, CH2_L, 0xF080);
    w16(&mut h, CH2_X, 512);
    w16(&mut h, CH3_L, 0x80);
    w16(&mut h, CH3_H, 1 << 13);
    w16(&mut h, CH3_X, 0);
    w16(&mut h, CH4_L, 0xF000);
    w16(&mut h, CH4_X, 0);
    assert_eq!(r16(&h, CNT_X) & 0xF, 0xF, "all four ON flags set");
    assert_ne!(r16(&h, CNT_X) & 0x80, 0, "master enable bit echoed");
    for _ in 0..400 {
        h.sample_tick(); // CH1 length (63) expires
    }
    assert_eq!(r16(&h, CNT_X) & 0x1, 0, "CH1 ON flag cleared by length");
    assert_eq!(r16(&h, CNT_X) & 0xE, 0xE, "CH2-4 ON flags stay set");
}

#[test]
fn psg_master_off_resets_state() {
    let mut h = Apu::new();
    psg_setup(&mut h, (7 << 4) | (1 << 12));
    ch1_setup50(&mut h, 1024);
    let mut sounding = false;
    for _ in 0..100 {
        if h.sample_tick() != 0 {
            sounding = true;
        }
    }
    assert!(sounding, "CH1 sounding before master-off");
    w16(&mut h, CNT_X, 0x0000); // master off
    assert_eq!(r16(&h, CH1_X), 0, "PSG regs zeroed on master-off");
    assert_eq!(r16(&h, CNT_X) & 0xF, 0, "ON flags cleared on master-off");
    let mut any = false;
    for _ in 0..200 {
        if h.sample_tick() != 0 {
            any = true;
        }
    }
    assert!(!any, "master-off: PSG silent");
    w16(&mut h, CNT_X, 0x0080); // re-enable
    let mut any = false;
    for _ in 0..200 {
        if h.sample_tick() != 0 {
            any = true;
        }
    }
    assert!(
        !any,
        "after re-enable: still silent until the channel re-triggers"
    );
}
