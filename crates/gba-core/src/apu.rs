//! gba-core APU -- faithful Rust port of gba-emulator/src/core/apu.{hpp,cpp}
//! (Step 10/10a/10b semantics, GBATEK "GBA Sound").
//!
//! Parity contract: every integer expression, clamp and truncation matches the
//! C++ reference exactly (the C++ goldens `psg.gba` WAV + the 25 apu_test.cpp
//! cases are the verification oracle).  Bus integration (timer-block-driven
//! replay, DMA->FIFO path) lands with the bus module (MIGRATION.md phase 3/4).
//!
//! Documented deviations from C++ (safety only, same observable behavior):
//!   * Wave-RAM 16-bit read at offset 15 returns 0 for the second byte
//!     instead of reading one byte out of bounds (C++ UB; the Bus never
//!     issues that read).
//!   * No Bus pointer is stored (the C++ member `bus_` is never dereferenced
//!     inside apu.cpp).
//!   * Savestate (GBASTATE) serialization ships with the savestate module.

use gta_log::{gdebug, gtrace};

pub const MASTER_CLOCK: u32 = 16_777_216; // 16.78 MHz
pub const SAMPLE_RATE: u32 = 48_000; // matches AudioRing

// Sound MMIO window (GBATEK "Sound Control Registers").
const K_SND_BASE: u32 = 0x0400_0060;
const K_SND_END: u32 = 0x0400_00B0;

const SND1_CNT_L: u32 = 0x0400_0060; // ch1 sweep (NR10)
const SND1_CNT_H: u32 = 0x0400_0062; // ch1 duty/len/env (NR11/NR12)
const SND1_CNT_X: u32 = 0x0400_0064; // ch1 freq/ctrl  (NR13/NR14)
const SND2_CNT_L: u32 = 0x0400_0068; // ch2 duty/len/env (NR21/NR22)
const SND2_CNT_X: u32 = 0x0400_006C; // ch2 freq/ctrl  (NR23/NR24)
const SND3_CNT_L: u32 = 0x0400_0070; // ch3 stop/wave select (NR30)
const SND3_CNT_H: u32 = 0x0400_0072; // ch3 length/volume (NR31/NR32)
const SND3_CNT_X: u32 = 0x0400_0074; // ch3 freq/ctrl  (NR33/NR34)
const SND4_CNT_L: u32 = 0x0400_0078; // ch4 length/env (NR41/NR42)
const SND4_CNT_H: u32 = 0x0400_007C; // ch4 freq/ctrl  (NR43/NR44)
const SND_CNT_L: u32 = 0x0400_0080; // PSG master volume/stereo enable
const SND_CNT_H: u32 = 0x0400_0082; // FIFO volume/enable/timer/reset
const SND_CNT_X: u32 = 0x0400_0084; // master enable (bit 7) + ON flags
const SND_BIAS: u32 = 0x0400_0088; // sound bias (GBATEK: 0x88)
const WAVE_RAM: u32 = 0x0400_0090; // ch3 wave RAM (16 bytes)
const FIFO_A: u32 = 0x0400_00A0;
const FIFO_B: u32 = 0x0400_00A4;

/// 32-byte sound FIFO (GBATEK: capacity 8 x 32bit), signed 8-bit samples.
#[derive(Clone, Copy, Default)]
pub struct SoundFifo {
    data: [u8; 32],
    head: u32,
    tail: u32,
    count: u32,
}

impl SoundFifo {
    fn push_byte(&mut self, b: u8) {
        if self.count >= 32 {
            return; // full: drop (game paces via DMA trigger)
        }
        self.data[self.head as usize] = b;
        self.head = (self.head + 1) & 31;
        self.count += 1;
    }
    fn pop_byte(&mut self) -> u8 {
        if self.count == 0 {
            return 0;
        }
        let b = self.data[self.tail as usize];
        self.tail = (self.tail + 1) & 31;
        self.count -= 1;
        b
    }
    fn level(&self) -> u32 {
        self.count
    }
    fn reset(&mut self) {
        self.head = 0;
        self.tail = 0;
        self.count = 0;
    }
}

// ---------------------------------------------------------------------------
// PSG channel state (C++ apu.hpp: PsgEnv/PsgLen/PsgTone/PsgCh3/PsgCh4)
// ---------------------------------------------------------------------------

/// Volume envelope shared by CH1/CH2/CH4 (NRx2: step time n/64 s).
#[derive(Clone, Copy, Default)]
struct PsgEnv {
    period: u8, // 0 = no envelope
    dir: u8,    // 0 = decrease, 1 = increase
    init: u8,   // initial volume (0 = no sound)
    vol: u8,    // current volume 0-15
    acc: u32,   // 16.16 step accumulator
}

/// Length counter (CH1/2/4: units of (64-n)/256 s, CH3: (256-n)/256 s).
#[derive(Clone, Copy, Default)]
struct PsgLen {
    value: u8,
    flag: bool, // NRx4 bit 14
    acc: u32,   // 16.16; +kLenInc per 48 kHz tick (= 256 Hz)
}

/// CH1 (+ sweep) and CH2 tone channel.
#[derive(Clone, Copy)]
struct PsgTone {
    freq: u16,
    duty: u8, // 0=12.5% 1=25% 2=50% 3=75%
    env: PsgEnv,
    len: PsgLen,
    started: bool,
    off: bool,
    phase: u32, // 16.16 phase accumulator (mod 65536)
    tone_inc: u32,
    sweep_shift: u8,
    sweep_time: u8,
    sweep_dir: u8,
    sweep_acc: u32,
}

impl Default for PsgTone {
    fn default() -> Self {
        Self {
            freq: 0,
            duty: 2, // C++ in-class default
            env: PsgEnv::default(),
            len: PsgLen::default(),
            started: false,
            off: false,
            phase: 0,
            tone_inc: 0,
            sweep_shift: 0,
            sweep_time: 0,
            sweep_dir: 0,
            sweep_acc: 0,
        }
    }
}

impl PsgTone {
    fn set_freq(&mut self, f: u16) {
        let f = f.min(2047);
        self.freq = f;
        self.tone_inc = tone_inc_for(f);
    }
    /// "Initial" (NRx4 bit 15): restart sound -- length, envelope, phase reset.
    fn restart(&mut self) {
        self.len.acc = 0;
        self.off = false;
        self.phase = 0;
        self.env.vol = self.env.init;
        self.env.acc = 0;
        self.started = true;
    }
}

#[derive(Clone, Copy, Default)]
struct PsgCh3 {
    enabled: bool,   // NR30 bit 7
    bank: u8,        // NR30 bit 6: playing bank select
    two_banks: bool, // NR30 bit 5
    length: u8,      // NR31 bits 0-7
    /// C++ `PsgCh3::lengthFlag` (NR34 bit 14): the C++ declares and
    /// SERIALIZES it in the savestate but never sets it anywhere (dead
    /// field). Kept 1:1 so the GBASTATE-v2 blob layout stays byte-compatible
    /// with the C++ format (always false here).
    length_flag: bool,
    vol_sel: u8,     // NR32 bits 13-14: 0=mute 1=100% 2=50% 3=25%
    force_vol: bool, // NR32 bit 15: force 75%
    rate: u16,       // NR33 bits 0-10
    started: bool,
    off: bool,
    len: PsgLen,
    length_acc: u32,
    digit_acc: u32, // 16.16 digit accumulator
    digit_inc: u32,
    sh_lo: u64,
    sh_hi: u64, // active 128-bit shift register (GBATEK)
    cur_bank: u8,
    digits_played: u32, // digits shifted from cur_bank (0-32)
    wave_ram: [[u8; 16]; 2],
}

impl PsgCh3 {
    fn restart(&mut self) {
        self.len.acc = 0;
        self.length_acc = 0;
        self.off = false;
        self.digit_acc = 0;
        self.digits_played = 0;
        self.cur_bank = self.bank;
        self.load_bank(self.cur_bank);
        self.started = true;
    }
    fn load_bank(&mut self, b: u8) {
        // GBATEK playback order: MSB of byte 0, LSB of byte 0, MSB of byte 1...
        // Digit 0 falls out FIRST, so it sits in the least significant nibble.
        let ram = &self.wave_ram[(b & 1) as usize];
        let mut lo: u64 = 0;
        let mut hi: u64 = 0;
        for (i, &byte) in ram.iter().enumerate() {
            let d_hi = (byte >> 4) as u64;
            let d_lo = (byte & 0xF) as u64;
            if i < 8 {
                lo |= d_hi << (8 * i);
                lo |= d_lo << (8 * i + 4);
            } else {
                hi |= d_hi << (8 * (i - 8));
                hi |= d_lo << (8 * (i - 8) + 4);
            }
        }
        self.sh_lo = lo;
        self.sh_hi = hi;
    }
    fn shift_digit(&mut self) {
        // "the entire 128 bits are shifted, and the 4 least significant bits
        // are output" -- output = current low nibble, then shift right by 4.
        self.sh_lo = (self.sh_lo >> 4) | (self.sh_hi << 60);
        self.sh_hi >>= 4;
        self.digits_played += 1;
        if self.digits_played >= 32 {
            if self.two_banks {
                self.cur_bank ^= 1;
            }
            self.load_bank(self.cur_bank);
            self.digits_played = 0;
        }
    }
}

#[derive(Clone, Copy)]
struct PsgCh4 {
    div_r: u8,    // NR43 bits 0-2 (r; 0 => 0.5)
    width7: bool, // NR43 bit 3
    shift_s: u8,  // NR43 bits 4-7
    env: PsgEnv,
    len: PsgLen,
    started: bool,
    off: bool,
    length_acc: u32,
    noise_acc: u32, // 16.16 LFSR-step accumulator
    noise_inc: u32,
    lfsr: u16, // polynomial counter (initial 0x4000/0x40)
    noise_out: u8,
}

impl Default for PsgCh4 {
    fn default() -> Self {
        Self {
            div_r: 0,
            width7: false,
            shift_s: 0,
            env: PsgEnv::default(),
            len: PsgLen::default(),
            started: false,
            off: false,
            length_acc: 0,
            noise_acc: 0,
            noise_inc: 0,
            lfsr: 0x4000,
            noise_out: 0,
        }
    }
}

impl PsgCh4 {
    fn set_noise_inc(&mut self) {
        // GBATEK: freq = 524288 / r / 2^(s+1) (r=0 -> 0.5); with r2 = max(r,1):
        // inc = (524288<<16)/(r2*2^s*48000).
        let r2 = if self.div_r != 0 {
            self.div_r as u32
        } else {
            1
        };
        let d = r2 << self.shift_s; // r2 * 2^s (s <= 15, r2 <= 7)
        self.noise_inc = ((524_288u64 << 16) / ((d as u64) * 48_000)) as u32;
    }
    fn restart(&mut self) {
        self.len.acc = 0;
        self.length_acc = 0;
        self.off = false;
        self.noise_acc = 0;
        self.lfsr = if self.width7 { 0x40 } else { 0x4000 };
        self.noise_out = 0;
        self.env.vol = self.env.init;
        self.env.acc = 0;
        self.started = true;
        self.set_noise_inc();
    }
    fn lfsr_step(&mut self) {
        // GBATEK: X = X SHR 1; IF carry THEN Out=HIGH, X ^= 60h/6000h ELSE LOW.
        let carry = self.lfsr & 1;
        self.lfsr >>= 1;
        if carry != 0 {
            self.lfsr ^= if self.width7 { 0x60 } else { 0x6000 };
            self.noise_out = 1;
        } else {
            self.noise_out = 0;
        }
    }
}

// ---------------------------------------------------------------------------
// Precomputed increments (C++ apu.hpp constants)
// ---------------------------------------------------------------------------

/// Length counter rate: 256 Hz -> (256<<16)/48000 = 349 per tick.
const K_LEN_INC: u32 = (256 << 16) / SAMPLE_RATE;
/// Envelope step-time increments (rate = 64/period Hz), precomputed.
const K_ENV_INC: [u32; 8] = [0, 87, 43, 29, 21, 17, 14, 12];
/// Sweep period increments (period = time x 7.8 ms), precomputed.
const K_SWEEP_INC: [u32; 8] = [0, 175, 87, 58, 43, 35, 29, 25];
/// Duty high-window sizes in 8-step phase (GBATEK Wave Duty table).
const K_DUTY_STEPS: [u8; 4] = [1, 2, 4, 6];
/// GBATEK half-empty refill point: 4 x 32bit = 16 bytes.
const K_FIFO_REFILL_BYTES: u32 = 16;

/// Tone frequency index -> per-tick 16.16 phase increment.
fn tone_inc_for(n: u16) -> u32 {
    let n = n.min(2047);
    ((131_072u64 << 16) / (((2048 - n) as u64) * 48_000)) as u32
}

/// CH3 sample-rate index -> per-tick 16.16 digit increment.
fn digit_inc_for(n: u16) -> u32 {
    let n = n.min(2047);
    ((2_097_152u64 << 16) / (((2048 - n) as u64) * 48_000)) as u32
}

// ---------------------------------------------------------------------------
// Apu
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
pub struct Apu {
    snd_cnt_l: u16,
    snd_cnt_h: u16,
    snd_cnt_x: u16,
    snd_bias: u16,
    master_en: bool,
    on_flags: u8,      // SOUNDCNT_X bits 0-3 (PSG channel ON flags)
    ch_cnt: [u16; 16], // ch1-4 PSG CNT slots (0x4000060-0x400007E)
    fifo_a: SoundFifo,
    fifo_b: SoundFifo,
    fifo_cur_a: i16,
    fifo_cur_b: i16,
    sample_count: u64,
    ch1: PsgTone,
    ch2: PsgTone,
    ch3: PsgCh3,
    ch4: PsgCh4,
}

impl Apu {
    pub fn new() -> Self {
        Self::default()
    }

    /// MMIO write. Bus routes 0x04000060-0x040000AF here, incl. the CH3 wave
    /// RAM window 0x90-0x9F.
    pub fn on_write(&mut self, a: u32, val: u32, size: u8) {
        gtrace!(
            "apu mmio write a=0x{:08X} val=0x{:04X} size={}",
            a,
            val,
            size
        );
        if !(K_SND_BASE..K_SND_END).contains(&a) {
            return;
        }
        if a == FIFO_A {
            write_fifo(&mut self.fifo_a, val, size);
            return;
        }
        if a == FIFO_B {
            write_fifo(&mut self.fifo_b, val, size);
            return;
        }
        // CH3 wave RAM: MMIO addresses the bank that is NOT playing.
        if (WAVE_RAM..WAVE_RAM + 16).contains(&a) {
            let off = (a - WAVE_RAM) as usize;
            let bank_idx = ((self.ch3.bank ^ 1) & 1) as usize;
            let lanes = lane_count(size);
            for i in 0..lanes {
                if off + i < 16 {
                    self.ch3.wave_ram[bank_idx][off + i] = (val >> (8 * i)) as u8;
                }
            }
            return;
        }
        // PSG CNT slots: always stored for echo.
        if a < SND_CNT_L {
            self.ch_cnt[((a - K_SND_BASE) / 2) as usize] = val as u16;
        }

        let v = val as u16;
        match a {
            SND_CNT_L => self.snd_cnt_l = v,
            SND_CNT_H => {
                // FIFO A/B reset pulses, modelled RISING-EDGE (0->1): games may
                // hold the bit high (SpongeBob writes 0xda06 once).
                if (v & 0x0800) != 0 && (self.snd_cnt_h & 0x0800) == 0 {
                    self.fifo_a.reset();
                    self.fifo_cur_a = 0;
                }
                if (v & 0x8000) != 0 && (self.snd_cnt_h & 0x8000) == 0 {
                    self.fifo_b.reset();
                    self.fifo_cur_b = 0;
                }
                self.snd_cnt_h = v;
            }
            SND_CNT_X => self.set_snd_cnt_x(v),
            SND_BIAS => self.snd_bias = v,

            // --- CH1 ---
            SND1_CNT_L => {
                // sweep (NR10)
                self.ch1.sweep_shift = (v & 7) as u8;
                self.ch1.sweep_dir = ((v >> 3) & 1) as u8; // 0=up, 1=down
                self.ch1.sweep_time = ((v >> 4) & 7) as u8; // 0 disables
            }
            SND1_CNT_H => {
                // duty/length/envelope (NR11/NR12)
                self.ch1.len.value = (v & 0x3F) as u8;
                self.ch1.duty = ((v >> 6) & 3) as u8;
                self.ch1.env.period = ((v >> 8) & 7) as u8;
                self.ch1.env.dir = ((v >> 11) & 1) as u8;
                self.ch1.env.init = ((v >> 12) & 0xF) as u8;
            }
            SND1_CNT_X => {
                // frequency/control (NR13/NR14)
                self.ch1.len.flag = ((v >> 14) & 1) != 0;
                if self.ch1.len.flag {
                    // GBATEK: length counter starts from the write that
                    // arms the flag; a stale accumulator from a previous
                    // segment would expire the channel instantly.
                    self.ch1.len.acc = 0;
                }
                self.ch1.set_freq(v & 0x7FF);
                self.ch1.restart(); // lenient: any CNT_X write starts
                self.on_flags |= 0x1;
            }

            // --- CH2 ---
            SND2_CNT_L => {
                self.ch2.len.value = (v & 0x3F) as u8;
                self.ch2.duty = ((v >> 6) & 3) as u8;
                self.ch2.env.period = ((v >> 8) & 7) as u8;
                self.ch2.env.dir = ((v >> 11) & 1) as u8;
                self.ch2.env.init = ((v >> 12) & 0xF) as u8;
            }
            SND2_CNT_X => {
                self.ch2.len.flag = ((v >> 14) & 1) != 0;
                if self.ch2.len.flag {
                    self.ch2.len.acc = 0;
                }
                self.ch2.set_freq(v & 0x7FF);
                self.ch2.restart();
                self.on_flags |= 0x2;
            }

            // --- CH3 ---
            SND3_CNT_L => {
                // stop/wave-RAM select (NR30)
                self.ch3.enabled = ((v >> 7) & 1) != 0;
                self.ch3.bank = ((v >> 6) & 1) as u8;
                self.ch3.two_banks = ((v >> 5) & 1) != 0;
            }
            SND3_CNT_H => {
                // length/volume (NR31/NR32)
                self.ch3.length = (v & 0xFF) as u8;
                self.ch3.len.value = (v & 0xFF) as u8;
                self.ch3.vol_sel = ((v >> 13) & 3) as u8;
                self.ch3.force_vol = ((v >> 15) & 1) != 0;
            }
            SND3_CNT_X => {
                // frequency/control (NR33/NR34)
                self.ch3.len.flag = ((v >> 14) & 1) != 0;
                if self.ch3.len.flag {
                    self.ch3.len.acc = 0;
                }
                self.ch3.rate = v & 0x7FF;
                self.ch3.digit_inc = digit_inc_for(self.ch3.rate);
                self.ch3.restart();
                self.on_flags |= 0x4;
            }

            // --- CH4 ---
            SND4_CNT_L => {
                // length/envelope (NR41/NR42)
                self.ch4.len.value = (v & 0x3F) as u8;
                self.ch4.env.period = ((v >> 8) & 7) as u8;
                self.ch4.env.dir = ((v >> 11) & 1) as u8;
                self.ch4.env.init = ((v >> 12) & 0xF) as u8;
            }
            SND4_CNT_H => {
                // frequency/control (NR43/NR44)
                self.ch4.len.flag = ((v >> 14) & 1) != 0;
                if self.ch4.len.flag {
                    self.ch4.len.acc = 0;
                }
                self.ch4.div_r = (v & 7) as u8;
                self.ch4.width7 = ((v >> 3) & 1) != 0;
                self.ch4.shift_s = ((v >> 4) & 0xF) as u8;
                self.ch4.restart();
                self.on_flags |= 0x8;
            }

            _ => {} // remaining PSG CNT slots: echoed via ch_cnt above
        }
    }

    /// MMIO read. Returns the raw register value (Bus applies size masking).
    pub fn on_read(&self, a: u32, size: u8) -> u32 {
        if !(K_SND_BASE..K_SND_END).contains(&a) {
            return 0;
        }
        if a == FIFO_A || a == FIFO_B {
            return 0; // FIFOs are write-only
        }
        // CH3 wave RAM: reads address the non-playing bank too.
        if (WAVE_RAM..WAVE_RAM + 16).contains(&a) {
            let off = (a - WAVE_RAM) as usize;
            let bank = &self.ch3.wave_ram[((self.ch3.bank ^ 1) & 1) as usize];
            if size >= 2 {
                let b1 = if off + 1 < 16 {
                    bank[off + 1] as u32
                } else {
                    0
                };
                bank[off] as u32 | (b1 << 8)
            } else {
                bank[off] as u32
            }
        } else {
            match a {
                SND_CNT_L => self.snd_cnt_l as u32,
                SND_CNT_H => self.snd_cnt_h as u32,
                SND_CNT_X => ((self.snd_cnt_x & 0x80) | self.on_flags as u16) as u32,
                SND_BIAS => self.snd_bias as u32,
                _ => {
                    if a < SND_CNT_L {
                        self.ch_cnt[((a - K_SND_BASE) / 2) as usize] as u32
                    } else {
                        0
                    }
                }
            }
        }
    }

    /// Timer-driven FIFO replay (GBATEK "DMA-Sound Playback Procedure"): each
    /// overflow of the FIFO's selected sound timer (which = 0/1, TM0/TM1) moves
    /// ONE signed 8-bit sample, independent of the Timer IRQ-enable bit.
    pub fn on_timer_overflow(&mut self, which: i32) {
        gdebug!("apu fifo replay request: timer {}", which);
        if !self.master_en {
            return;
        }
        if which != 0 && which != 1 {
            return; // sound timers are TM0/TM1 only
        }
        // FIFO A: timer select = SOUNDCNT_H bit 10; enable bits 8/9.
        if ((self.snd_cnt_h >> 10) & 1) as u32 == which as u32 && (self.snd_cnt_h & 0x0300) != 0 {
            let b = self.fifo_a.pop_byte();
            self.fifo_cur_a = b as i8 as i16;
        }
        // FIFO B: timer select = bit 14; enable bits 12/13.
        if ((self.snd_cnt_h >> 14) & 1) as u32 == which as u32 && (self.snd_cnt_h & 0x3000) != 0 {
            let b = self.fifo_b.pop_byte();
            self.fifo_cur_b = b as i8 as i16;
        }
    }

    /// Advance one output tick (~350 master cycles = 48 kHz): clock the PSG
    /// channels and mix latched FIFO samples + PSG channels -> mono s16.
    /// 0 when the master is off.
    pub fn sample_tick(&mut self) -> i16 {
        self.sample_count += 1;
        if !self.master_en {
            return 0;
        }
        self.clock_psg();

        // Mixer (GBATEK "Max Output Levels"): each FIFO spans the FULL range
        // (+/-512; 8-bit samples scaled x4 / x2), each PSG channel a QUARTER
        // (+/-128); the sum maps onto the 16-bit WAV domain (x32768/1536).
        let mut total: i32 = 0;
        if (self.snd_cnt_h & 0x0300) != 0 {
            total += self.fifo_cur_a as i32 * if (self.snd_cnt_h & 0x0004) != 0 { 4 } else { 2 };
        }
        if (self.snd_cnt_h & 0x3000) != 0 {
            total += self.fifo_cur_b as i32 * if (self.snd_cnt_h & 0x0008) != 0 { 4 } else { 2 };
        }
        total += self.psg_sample();

        let out = (total as i64 * 32768) / 1536; // C++ i32 cannot overflow here
        let out = out.clamp(-32768, 32767);
        out as i16
    }

    /// FIFO levels in bytes (0=A, 1=B).
    pub fn fifo_level(&self, which: i32) -> u32 {
        if which == 0 {
            self.fifo_a.level()
        } else {
            self.fifo_b.level()
        }
    }

    /// Latched (currently replayed) sample (0=A, 1=B).
    pub fn fifo_cur(&self, which: i32) -> i16 {
        if which == 0 {
            self.fifo_cur_a
        } else {
            self.fifo_cur_b
        }
    }

    /// "needs refill" hint for the DMA trigger: an ENABLED FIFO holding
    /// <= 16 bytes (GBATEK half-empty point).  Step 09 gating fix.
    pub fn fifo_low(&self) -> bool {
        if !self.master_en {
            return false;
        }
        let dma_a = (self.snd_cnt_h & 0x0300) != 0;
        let dma_b = (self.snd_cnt_h & 0x3000) != 0;
        if dma_a && self.fifo_a.level() <= K_FIFO_REFILL_BYTES {
            return true;
        }
        if dma_b && self.fifo_b.level() <= K_FIFO_REFILL_BYTES {
            return true;
        }
        false
    }

    pub fn master_enabled(&self) -> bool {
        self.master_en
    }
    pub fn sample_count(&self) -> u64 {
        self.sample_count
    }

    /// Test hooks: current tone frequency index (after sweep) / CH3 digit.
    pub fn psg_tone_freq(&self, which: i32) -> u16 {
        if which == 0 {
            self.ch1.freq
        } else {
            self.ch2.freq
        }
    }
    pub fn psg_ch3_digit(&self) -> i32 {
        (self.ch3.sh_lo & 0xF) as i32
    }

    // --- private ---------------------------------------------------------

    fn set_snd_cnt_x(&mut self, v: u16) {
        let was_on = self.master_en;
        self.snd_cnt_x = v;
        self.master_en = ((v >> 7) & 1) != 0;
        // GBATEK: while bit 7 is cleared, PSG + FIFO sounds are disabled, all
        // PSG registers (0x4000060-0x400007E) reset to zero, FIFOs + replay
        // latches + channel state + ON flags reset.  (SOUNDCNT_L at 0x80 is
        // deliberately NOT zeroed -- see apu.hpp deviation note.)
        if was_on && !self.master_en {
            self.fifo_a.reset();
            self.fifo_b.reset();
            self.fifo_cur_a = 0;
            self.fifo_cur_b = 0;
            for c in self.ch_cnt.iter_mut() {
                *c = 0;
            }
            self.reset_psg();
        }
    }

    fn reset_psg(&mut self) {
        self.ch1 = PsgTone::default();
        self.ch2 = PsgTone::default();
        self.ch3 = PsgCh3::default();
        self.ch4 = PsgCh4::default();
        self.on_flags = 0;
    }

    fn clock_psg(&mut self) {
        // Length expiry: CH1/2/4 units of (64-n)/256 s, CH3 of (256-n)/256 s.
        let exp_len = |l: &mut PsgLen, n: u8, max_n: u32| -> bool {
            if !l.flag {
                return false;
            }
            l.acc = l.acc.wrapping_add(K_LEN_INC);
            let target = (max_n - n as u32) << 16;
            l.acc >= target
        };

        // --- CH1 ---
        if self.ch1.started && !self.ch1.off {
            let n = self.ch1.len.value;
            if exp_len(&mut self.ch1.len, n, 64) {
                self.ch1.off = true;
                self.on_flags &= !0x1;
            }
            if self.ch1.env.period != 0 {
                self.ch1.env.acc = self
                    .ch1
                    .env
                    .acc
                    .wrapping_add(K_ENV_INC[(self.ch1.env.period & 7) as usize]);
                while self.ch1.env.acc >= 65536 {
                    self.ch1.env.acc -= 65536;
                    if self.ch1.env.dir != 0 {
                        if self.ch1.env.vol < 15 {
                            self.ch1.env.vol += 1;
                        }
                    } else if self.ch1.env.vol > 0 {
                        self.ch1.env.vol -= 1;
                    }
                }
            }
            // sweep: X(t) = X(t-1) +/- X(t-1)/2^n, period = time x 7.8 ms
            if self.ch1.sweep_time != 0 {
                self.ch1.sweep_acc = self
                    .ch1
                    .sweep_acc
                    .wrapping_add(K_SWEEP_INC[(self.ch1.sweep_time & 7) as usize]);
                while self.ch1.sweep_acc >= 65536 {
                    self.ch1.sweep_acc -= 65536;
                    let f = self.ch1.freq as u32;
                    // GBATEK: shift 0 disables the sweep (delta 0).
                    let delta = if self.ch1.sweep_shift == 0 {
                        0
                    } else {
                        f >> self.ch1.sweep_shift
                    };
                    let (nf, overflow) = if self.ch1.sweep_dir != 0 {
                        // down: f - delta underflows below 0 -> channel off
                        if delta > f {
                            (f, true)
                        } else {
                            (f - delta, false)
                        }
                    } else if f + delta > 2047 {
                        // up: result above 2047 -> channel off (overflow)
                        (f, true)
                    } else {
                        (f + delta, false)
                    };
                    if overflow {
                        self.ch1.off = true;
                        self.on_flags &= !0x1;
                    } else {
                        self.ch1.set_freq(nf as u16);
                    }
                }
            }
            self.ch1.phase = (self.ch1.phase + self.ch1.tone_inc) & 0xFFFF;
        }

        // --- CH2 (no sweep) ---
        if self.ch2.started && !self.ch2.off {
            let n = self.ch2.len.value;
            if exp_len(&mut self.ch2.len, n, 64) {
                self.ch2.off = true;
                self.on_flags &= !0x2;
            }
            if self.ch2.env.period != 0 {
                self.ch2.env.acc = self
                    .ch2
                    .env
                    .acc
                    .wrapping_add(K_ENV_INC[(self.ch2.env.period & 7) as usize]);
                while self.ch2.env.acc >= 65536 {
                    self.ch2.env.acc -= 65536;
                    if self.ch2.env.dir != 0 {
                        if self.ch2.env.vol < 15 {
                            self.ch2.env.vol += 1;
                        }
                    } else if self.ch2.env.vol > 0 {
                        self.ch2.env.vol -= 1;
                    }
                }
            }
            self.ch2.phase = (self.ch2.phase + self.ch2.tone_inc) & 0xFFFF;
        }

        // --- CH3 ---
        if self.ch3.started && !self.ch3.off {
            if exp_len(&mut self.ch3.len, self.ch3.length, 256) {
                self.ch3.off = true;
                self.on_flags &= !0x4;
            }
            if self.ch3.enabled {
                self.ch3.digit_acc = self.ch3.digit_acc.wrapping_add(self.ch3.digit_inc);
                while self.ch3.digit_acc >= 65536 {
                    self.ch3.digit_acc -= 65536;
                    self.ch3.shift_digit();
                }
            }
        }

        // --- CH4 ---
        if self.ch4.started && !self.ch4.off {
            let n = self.ch4.len.value;
            if exp_len(&mut self.ch4.len, n, 64) {
                self.ch4.off = true;
                self.on_flags &= !0x8;
            }
            if self.ch4.env.period != 0 {
                self.ch4.env.acc = self
                    .ch4
                    .env
                    .acc
                    .wrapping_add(K_ENV_INC[(self.ch4.env.period & 7) as usize]);
                while self.ch4.env.acc >= 65536 {
                    self.ch4.env.acc -= 65536;
                    if self.ch4.env.dir != 0 {
                        if self.ch4.env.vol < 15 {
                            self.ch4.env.vol += 1;
                        }
                    } else if self.ch4.env.vol > 0 {
                        self.ch4.env.vol -= 1;
                    }
                }
            }
            self.ch4.noise_acc = self.ch4.noise_acc.wrapping_add(self.ch4.noise_inc);
            while self.ch4.noise_acc >= 65536 {
                self.ch4.noise_acc -= 65536;
                self.ch4.lfsr_step();
            }
        }
    }

    /// Mixed PSG contribution in the +/-1536 domain (each channel spans a
    /// QUARTER = +/-128 of the six-channel sum).
    fn psg_sample(&self) -> i32 {
        // SOUNDCNT_H bits 0-1: PSG volume (0=25%, 1=50%, 2=100%, 3=100%).
        const PSG_PCT: [i32; 4] = [25, 50, 100, 100];
        let psg_pct = PSG_PCT[(self.snd_cnt_h & 3) as usize];

        // SOUNDCNT_L: master volume R (bits 0-2) / L (bits 4-6), 0-7 (0=silent);
        // per-channel enable R (bits 8-11) / L (bits 12-15).  Mono dump: a
        // channel counts once if either side is enabled; RIGHT master volume
        // wins when both are enabled (documented deviation).
        let vol_r = (self.snd_cnt_l & 7) as i32;
        let vol_l = ((self.snd_cnt_l >> 4) & 7) as i32;

        // CH1/CH2: square output is BIPOLAR (GBATEK): high -> +vol, low -> -vol
        // (unipolar 0/+vol here produced a large DC offset and a
        // sinusoid-like tone -- the Crash "blockiger Ton" report).
        let tone_level = |t: &PsgTone| -> i32 {
            if !t.started || t.off {
                return 0;
            }
            let high = ((t.phase >> 13) & 7) < K_DUTY_STEPS[(t.duty & 3) as usize] as u32;
            if high {
                t.env.vol as i32
            } else {
                -(t.env.vol as i32)
            }
        };
        // CH3: wave digit (0-15) x NR32 volume factor.
        let mut ch3_level = 0i32;
        if self.ch3.started && !self.ch3.off && self.ch3.enabled {
            let digit = (self.ch3.sh_lo & 0xF) as i32;
            let pct = if self.ch3.force_vol {
                75
            } else {
                match self.ch3.vol_sel {
                    0 => 0,
                    1 => 100,
                    2 => 50,
                    _ => 25,
                }
            };
            // CH3 wave output is BIPOLAR: digit 0..15 -> -(8..8) (centre 7.5).
            ch3_level = (digit * 2 - 15) * pct / 100; // -15..15
        }
        // CH4: noise (0/1) x envelope volume (0-15).
        // CH4 noise output is BIPOLAR too: 0 -> +vol, 1 -> -vol.
        let ch4_level = if self.ch4.started && !self.ch4.off {
            if self.ch4.noise_out != 0 {
                -(self.ch4.env.vol as i32)
            } else {
                self.ch4.env.vol as i32
            }
        } else {
            0
        };

        // level(-15..15) -> +/-128 domain (level 0 = centre, silent),
        // then PSG volume + master volume/pan.  Integer chain, truncating;
        // keep the sign: -15 -> -128, +15 -> +128 (was unsigned before).
        let contrib = |level: i32, en_r: i32, en_l: i32| -> i32 {
            if en_r == 0 && en_l == 0 {
                return 0;
            }
            let vol = if en_r != 0 { vol_r } else { vol_l };
            if vol == 0 {
                return 0;
            }
            let scaled = (128 * level).abs() / 15 * psg_pct / 100 * vol / 7;
            if level < 0 { -scaled } else { scaled }
        };

        // Pan bits: CH1 R=8/L=12, CH2 R=9/L=13, CH3 R=10/L=14, CH4 R=11/L=15.
        let mut total = 0;
        total += contrib(
            tone_level(&self.ch1),
            ((self.snd_cnt_l >> 8) & 1) as i32,
            ((self.snd_cnt_l >> 12) & 1) as i32,
        );
        total += contrib(
            tone_level(&self.ch2),
            ((self.snd_cnt_l >> 9) & 1) as i32,
            ((self.snd_cnt_l >> 13) & 1) as i32,
        );
        total += contrib(
            ch3_level,
            ((self.snd_cnt_l >> 10) & 1) as i32,
            ((self.snd_cnt_l >> 14) & 1) as i32,
        );
        total += contrib(
            ch4_level,
            ((self.snd_cnt_l >> 11) & 1) as i32,
            ((self.snd_cnt_l >> 15) & 1) as i32,
        );
        total
    }
}

/// GBATEK: signed 8-bit samples, write pushes bytes low-to-high.
fn write_fifo(f: &mut SoundFifo, val: u32, size: u8) {
    let lanes = lane_count(size);
    for i in 0..lanes {
        f.push_byte((val >> (8 * i)) as u8);
    }
}

fn lane_count(size: u8) -> usize {
    if size >= 4 {
        4
    } else if size == 2 {
        2
    } else {
        1
    }
}

// ---------------------------------------------------------------------------
// Savestate (Step 12 / Phase 5): GBASTATE payload -- field order 1:1 the C++
// `Apu::saveState`/`loadState` member implementations (savestate.cpp), incl.
// the dead CH3 lengthFlag bit (PsgCh3::length_flag doc comment).
// ---------------------------------------------------------------------------
impl Apu {
    pub fn save_state(&self, w: &mut crate::savestate::Writer) {
        w.u16(self.snd_cnt_l);
        w.u16(self.snd_cnt_h);
        w.u16(self.snd_cnt_x);
        w.u16(self.snd_bias);
        w.u8(self.master_en as u8);
        w.u8(self.on_flags);
        for &v in self.ch_cnt.iter() {
            w.u16(v);
        }
        let fifo = |w: &mut crate::savestate::Writer, f: &SoundFifo| {
            w.bytes(&f.data);
            w.u32(f.head);
            w.u32(f.tail);
            w.u32(f.count);
        };
        fifo(w, &self.fifo_a);
        fifo(w, &self.fifo_b);
        w.i16(self.fifo_cur_a);
        w.i16(self.fifo_cur_b);
        w.u64(self.sample_count);
        let env = |w: &mut crate::savestate::Writer, e: &PsgEnv| {
            w.u8(e.period);
            w.u8(e.dir);
            w.u8(e.init);
            w.u8(e.vol);
            w.u32(e.acc);
        };
        let len = |w: &mut crate::savestate::Writer, l: &PsgLen| {
            w.u8(l.value);
            w.u8(l.flag as u8);
            w.u32(l.acc);
        };
        let tone = |w: &mut crate::savestate::Writer, t: &PsgTone| {
            w.u16(t.freq);
            w.u8(t.duty);
            env(w, &t.env);
            len(w, &t.len);
            w.u8((t.started as u8) | ((t.off as u8) << 1));
            w.u32(t.phase);
            w.u32(t.tone_inc);
            w.u8(t.sweep_shift);
            w.u8(t.sweep_time);
            w.u8(t.sweep_dir);
            w.u32(t.sweep_acc);
        };
        tone(w, &self.ch1);
        tone(w, &self.ch2);
        {
            // CH3
            let c = &self.ch3;
            w.u8((c.enabled as u8)
                | ((c.two_banks as u8) << 1)
                | ((c.length_flag as u8) << 2)
                | ((c.force_vol as u8) << 3));
            w.u8(c.bank);
            w.u8(c.length);
            w.u8(c.vol_sel);
            w.u16(c.rate);
            w.u8((c.started as u8) | ((c.off as u8) << 1));
            len(w, &c.len);
            w.u32(c.length_acc);
            w.u32(c.digit_acc);
            w.u32(c.digit_inc);
            w.u64(c.sh_lo);
            w.u64(c.sh_hi);
            w.u8(c.cur_bank);
            w.u32(c.digits_played);
            w.bytes(&c.wave_ram[0]);
            w.bytes(&c.wave_ram[1]);
        }
        {
            // CH4
            let c = &self.ch4;
            w.u8(c.div_r);
            w.u8((c.width7 as u8) | ((c.started as u8) << 1) | ((c.off as u8) << 2));
            w.u8(c.shift_s);
            env(w, &c.env);
            len(w, &c.len);
            w.u32(c.length_acc);
            w.u32(c.noise_acc);
            w.u32(c.noise_inc);
            w.u16(c.lfsr);
            w.u8(c.noise_out);
        }
    }

    pub fn load_state(&mut self, r: &mut crate::savestate::Reader) -> bool {
        self.snd_cnt_l = r.u16();
        self.snd_cnt_h = r.u16();
        self.snd_cnt_x = r.u16();
        self.snd_bias = r.u16();
        self.master_en = r.u8() & 1 != 0;
        self.on_flags = r.u8();
        for slot in self.ch_cnt.iter_mut() {
            *slot = r.u16();
        }
        let fifo = |r: &mut crate::savestate::Reader, f: &mut SoundFifo| {
            r.bytes(&mut f.data);
            f.head = r.u32();
            f.tail = r.u32();
            f.count = r.u32();
        };
        fifo(r, &mut self.fifo_a);
        fifo(r, &mut self.fifo_b);
        self.fifo_cur_a = r.i16();
        self.fifo_cur_b = r.i16();
        self.sample_count = r.u64();
        let env = |r: &mut crate::savestate::Reader, e: &mut PsgEnv| {
            e.period = r.u8();
            e.dir = r.u8();
            e.init = r.u8();
            e.vol = r.u8();
            e.acc = r.u32();
        };
        let len = |r: &mut crate::savestate::Reader, l: &mut PsgLen| {
            l.value = r.u8();
            l.flag = r.u8() & 1 != 0;
            l.acc = r.u32();
        };
        let tone = |r: &mut crate::savestate::Reader, t: &mut PsgTone| {
            t.freq = r.u16();
            t.duty = r.u8();
            env(r, &mut t.env);
            len(r, &mut t.len);
            let f = r.u8();
            t.started = f & 1 != 0;
            t.off = f & 2 != 0;
            t.phase = r.u32();
            t.tone_inc = r.u32();
            t.sweep_shift = r.u8();
            t.sweep_time = r.u8();
            t.sweep_dir = r.u8();
            t.sweep_acc = r.u32();
        };
        tone(r, &mut self.ch1);
        tone(r, &mut self.ch2);
        {
            // CH3
            let f = r.u8();
            self.ch3.enabled = f & 1 != 0;
            self.ch3.two_banks = f & 2 != 0;
            self.ch3.length_flag = f & 4 != 0;
            self.ch3.force_vol = f & 8 != 0;
            self.ch3.bank = r.u8();
            self.ch3.length = r.u8();
            self.ch3.vol_sel = r.u8();
            self.ch3.rate = r.u16();
            let f = r.u8();
            self.ch3.started = f & 1 != 0;
            self.ch3.off = f & 2 != 0;
            len(r, &mut self.ch3.len);
            self.ch3.length_acc = r.u32();
            self.ch3.digit_acc = r.u32();
            self.ch3.digit_inc = r.u32();
            self.ch3.sh_lo = r.u64();
            self.ch3.sh_hi = r.u64();
            self.ch3.cur_bank = r.u8();
            self.ch3.digits_played = r.u32();
            let mut flat = [0u8; 32];
            r.bytes(&mut flat);
            self.ch3.wave_ram[0].copy_from_slice(&flat[0..16]);
            self.ch3.wave_ram[1].copy_from_slice(&flat[16..32]);
        }
        {
            // CH4
            let c = &mut self.ch4;
            c.div_r = r.u8();
            let f = r.u8();
            c.width7 = f & 1 != 0;
            c.started = f & 2 != 0;
            c.off = f & 4 != 0;
            c.shift_s = r.u8();
            env(r, &mut c.env);
            len(r, &mut c.len);
            c.length_acc = r.u32();
            c.noise_acc = r.u32();
            c.noise_inc = r.u32();
            c.lfsr = r.u16();
            c.noise_out = r.u8();
        }
        r.ok()
    }
}
