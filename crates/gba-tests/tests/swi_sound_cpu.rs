//! CPU-level parity gate for the native sound SWI family
//! (gba-core swi.rs `svc_sound_bias` / `svc_midi_key2_freq`),
//! independent of any ROM.
//!
//! Vectors are ported 1:1 from the emibios Zig test-suite
//! (`emibios-src/tests/audio/swi_sound_bias_test.zig`,
//! `swi_midi_key2freq_test.zig`) -- the ground truth the SWITESTS ROM
//! checks against. The Zig suites pin correctness, not cycle counts; the
//! native bridges follow the same convention (see swi.rs module docs).
//! MidiKey2Freq additionally gets a full key/fine/freq sweep cross-checked
//! against an INDEPENDENT u64 model (octave/semitone via div/mod instead of
//! the handler's mulhi trick), never with the implementation's own code.

use gba_core::bus::MemBus;
use gba_core::cpu::Cpu;

const EWRAM: u32 = 0x0200_0000;
// Ground truth: emibios `definitions.s` (`.equ REG_SOUNDBIAS, 0x04000088`),
// mGBA `io.h` (`GBA_REG_SOUNDBIAS = 0x088`), gta-rust `apu.rs` (`SND_BIAS`).
// 0x04000004 is DISPSTAT -- the service used to ramp the wrong register.
const REG_SOUNDBIAS: u32 = 0x0400_0088;

/// Minimal bus: EWRAM (Vec, heap) + a plain SOUNDBIAS register with a write
/// log so "register untouched" edges are observable.
struct SoundBus {
    ewram: Vec<u8>,
    soundbias: u16,
    sb_writes: Vec<u16>,
}

impl SoundBus {
    fn new() -> Self {
        SoundBus {
            ewram: vec![0u8; 0x40000],
            soundbias: 0x200, // Zig: "The boot state leaves SOUNDBIAS at 0x200"
            sb_writes: Vec::new(),
        }
    }
    fn put_wave(&mut self, addr: u32, freq: u32) {
        // WaveData->freq lives at offset 4 (the only field the handler reads).
        let o = (addr - EWRAM) as usize + 4;
        self.ewram[o..o + 4].copy_from_slice(&freq.to_le_bytes());
    }
}

impl MemBus for SoundBus {
    fn read32(&mut self, addr: u32, _pc: u32, _trace: bool) -> u32 {
        if (EWRAM..EWRAM + 0x40000).contains(&addr) {
            let o = (addr - EWRAM) as usize;
            return u32::from_le_bytes([
                self.ewram[o],
                self.ewram[o + 1],
                self.ewram[o + 2],
                self.ewram[o + 3],
            ]);
        }
        if addr == REG_SOUNDBIAS {
            return u32::from(self.soundbias);
        }
        0
    }
    fn read16(&mut self, addr: u32, _pc: u32, _trace: bool) -> u16 {
        if (EWRAM..EWRAM + 0x40000).contains(&addr) {
            let o = (addr - EWRAM) as usize;
            return u16::from_le_bytes([self.ewram[o], self.ewram[o + 1]]);
        }
        if addr == REG_SOUNDBIAS {
            return self.soundbias;
        }
        0
    }
    fn read8(&mut self, addr: u32, _pc: u32, _trace: bool) -> u8 {
        if (EWRAM..EWRAM + 0x40000).contains(&addr) {
            return self.ewram[(addr - EWRAM) as usize];
        }
        if addr == REG_SOUNDBIAS {
            return self.soundbias as u8;
        }
        0
    }
    fn write32(&mut self, addr: u32, val: u32, _pc: u32) {
        if (EWRAM..EWRAM + 0x40000).contains(&addr) {
            let o = (addr - EWRAM) as usize;
            self.ewram[o..o + 4].copy_from_slice(&val.to_le_bytes());
            return;
        }
        if addr == REG_SOUNDBIAS {
            self.write16(REG_SOUNDBIAS, val as u16, 0);
        }
    }
    fn write16(&mut self, addr: u32, val: u16, _pc: u32) {
        if (EWRAM..EWRAM + 0x40000).contains(&addr) {
            let o = (addr - EWRAM) as usize;
            self.ewram[o..o + 2].copy_from_slice(&val.to_le_bytes());
            return;
        }
        if addr == REG_SOUNDBIAS {
            self.soundbias = val;
            self.sb_writes.push(val);
        }
    }
    fn write8(&mut self, addr: u32, val: u8, _pc: u32) {
        if (EWRAM..EWRAM + 0x40000).contains(&addr) {
            self.ewram[(addr - EWRAM) as usize] = val;
            return;
        }
        if addr == REG_SOUNDBIAS {
            self.soundbias = (self.soundbias & !0xFF) | u16::from(val);
            self.sb_writes.push(self.soundbias);
        }
    }
    fn raise_irq(&mut self, _mask: u16) {}
    fn consume_halt(&mut self) -> bool {
        false
    }
}

/// Runs `body` on a big-stack thread and propagates panics.
fn on_big_stack<T: Send + 'static>(body: impl FnOnce() -> T + Send + 'static) -> T {
    let h = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(body)
        .expect("spawn big-stack thread");
    match h.join() {
        Ok(v) => v,
        Err(p) => std::panic::resume_unwind(p),
    }
}

fn call_sound_bias(bus: &mut SoundBus, cpu: &mut Cpu, target: u32) -> u32 {
    cpu.r[0] = target;
    cpu.r[1] = 4; // delay count, ignored on GBA (Zig cmds use r1 = 4)
    cpu.svc_sound_bias(bus);
    cpu.r[1]
}

// ---------------------------------------------------------------------------
// SWI 0x19 SoundBias
// ---------------------------------------------------------------------------

/// The full Zig sequence: boot state SOUNDBIAS = 0x200, twelve commands run
/// back-to-back (each ramps the register in place), checked after every step.
#[test]
fn sound_bias_zig_sequence() {
    let fails = on_big_stack(|| {
        let mut bus = SoundBus::new();
        let mut cpu = Cpu::default();
        let targets = [0u32, 0, 1, 0, 0xFFFF, 5, 0, 0x10000, 0x8000_0000, 0, 1, 1];
        let want = [
            0u32, 0, 0x200, 0, 0x200, 0x200, 0, 0x200, 0x200, 0, 0x200, 0x200,
        ];
        let mut fails = 0;
        for (i, (&tg, w)) in targets.iter().zip(want).enumerate() {
            let got = call_sound_bias(&mut bus, &mut cpu, tg);
            if got != w || bus.soundbias as u32 != w {
                eprintln!(
                    "cmd[{i}] target 0x{tg:X}: r1 = 0x{got:X}, SOUNDBIAS = 0x{:X}, want 0x{w:X}",
                    bus.soundbias
                );
                fails += 1;
            }
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} SoundBias zig-sequence deviation(s)");
}

/// Up-ramp from a mid value lands exactly on the 0x200 target; the down-ramp
/// walks back to 0. Intermediate stores are part of the contract but only the
/// final register value is ROM-visible (Zig pins finals only).
#[test]
fn sound_bias_ramp_up_mid() {
    let fails = on_big_stack(|| {
        let mut bus = SoundBus::new();
        bus.soundbias = 0x100;
        let mut cpu = Cpu::default();
        let got = call_sound_bias(&mut bus, &mut cpu, 1);
        let mut fails = 0;
        if got != 0x200 || bus.soundbias != 0x200 {
            eprintln!(
                "up from 0x100: r1 = 0x{got:X}, reg = 0x{:X}, want 0x200",
                bus.soundbias
            );
            fails += 1;
        }
        // Every intermediate value must have been stored (parity: 128 steps).
        if bus.sb_writes.len() != 128 || bus.sb_writes.last() != Some(&0x200) {
            eprintln!(
                "up from 0x100: {} stores, last 0x{:X}",
                bus.sb_writes.len(),
                bus.sb_writes.last().copied().unwrap_or(0)
            );
            fails += 1;
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} SoundBias up-ramp deviation(s)");
}

/// Already at target (r1 >= r3): the handler exits without storing -- the
/// register keeps its original bits (including a set bit 0) while r1 returns
/// the bit-0-cleared value.
#[test]
fn sound_bias_at_target_no_store() {
    let fails = on_big_stack(|| {
        let mut bus = SoundBus::new();
        bus.soundbias = 0x201; // bit 0 set, field already at 0x200
        bus.sb_writes.clear();
        let mut cpu = Cpu::default();
        let got = call_sound_bias(&mut bus, &mut cpu, 1);
        let mut fails = 0;
        if got != 0x200 {
            eprintln!("at target up: r1 = 0x{got:X}, want 0x200");
            fails += 1;
        }
        if bus.soundbias != 0x201 || !bus.sb_writes.is_empty() {
            eprintln!(
                "at target up: reg = 0x{:X}, {} stores, want 0x201 / none",
                bus.soundbias,
                bus.sb_writes.len()
            );
            fails += 1;
        }
        // Down target from the same state: field 0x200 walks to 0 (bit 0 was
        // part of the walk parity, cleared on read).
        let mut bus2 = SoundBus::new();
        bus2.soundbias = 0x001;
        bus2.sb_writes.clear();
        let got2 = call_sound_bias(&mut bus2, &mut cpu, 0);
        if got2 != 0 || bus2.soundbias != 0x001 || !bus2.sb_writes.is_empty() {
            eprintln!(
                "at target down from 0x001: r1 = 0x{got2:X}, reg = 0x{:X}, {} stores, want 0 / 0x001 / none",
                bus2.soundbias,
                bus2.sb_writes.len()
            );
            fails += 1;
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} SoundBias at-target deviation(s)");
}

/// Dispatch through `svc_call` (SWI #0x19) matches the direct call.
#[test]
fn sound_bias_dispatch() {
    let fails = on_big_stack(|| {
        let mut bus = SoundBus::new();
        let mut cpu = Cpu::default();
        cpu.r[0] = 1;
        cpu.r[1] = 4;
        cpu.svc_call(0x19, &mut bus);
        let mut fails = 0;
        if cpu.r[1] != 0x200 || bus.soundbias != 0x200 {
            eprintln!(
                "svc_call 0x19: r1 = 0x{:X}, reg = 0x{:X}, want 0x200",
                cpu.r[1], bus.soundbias
            );
            fails += 1;
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} SoundBias dispatch deviation(s)");
}

// ---------------------------------------------------------------------------
// SWI 0x1F MidiKey2Freq
// ---------------------------------------------------------------------------

/// emibios `mk_freqtable` (src/swi/audio/midi_key2freq.s .ltorg):
/// round(2^(n/12) * 2^30) for n = 0..12. Transcribed from the reference.
const MK_FREQTABLE: [u32; 13] = [
    1_073_741_824,
    1_137_589_835,
    1_205_234_447,
    1_276_901_417,
    1_352_829_926,
    1_433_273_380,
    1_518_500_250,
    1_608_794_973,
    1_704_458_901,
    1_805_811_301,
    1_913_190_429,
    2_026_954_652,
    2_147_483_648,
];

/// Independent model: octave/semitone via div/mod (NOT the handler's
/// (key*5462)>>16 trick), u64 arithmetic throughout, i64 for the interpolation
/// delta. Must agree with the implementation over the whole sweep below.
fn midi_model(freq: u32, key_in: u32, fine_in: u32) -> u32 {
    let (key, fine) = if key_in > 178 {
        (178u32, 255u32)
    } else {
        (key_in, fine_in)
    };
    let oct = key / 12;
    let semi = (key % 12) as usize;
    let (m0, m1) = if oct <= 13 {
        let sh = 13 - oct;
        (MK_FREQTABLE[semi] >> sh, MK_FREQTABLE[semi + 1] >> sh)
    } else {
        (MK_FREQTABLE[semi] << 1, MK_FREQTABLE[semi + 1] << 1)
    };
    let mult = if fine == 0 {
        m0
    } else {
        let d = m1.wrapping_sub(m0);
        if oct >= 11 {
            m0.wrapping_add((((d as u64) * (fine as u64)) >> 8) as u32)
        } else {
            m0.wrapping_add(d.wrapping_mul(fine) >> 8)
        }
    };
    (((freq as u64) * (mult as u64)) >> 32) as u32
}

fn call_midi(bus: &mut SoundBus, cpu: &mut Cpu, addr: u32, key: u32, fine: u32) -> u32 {
    cpu.r[0] = addr;
    cpu.r[1] = key;
    cpu.r[2] = fine;
    cpu.svc_midi_key2_freq(bus);
    cpu.r[0]
}

/// The four Zig reference cases (swi_midi_key2freq_test.zig `refs`).
#[test]
fn midi_key2freq_zig_reference() {
    let fails = on_big_stack(|| {
        let mut bus = SoundBus::new();
        let mut cpu = Cpu::default();
        let refs = [
            (0x80_0000u32, 60u32, 0u32, 0x2000u32), // middle C
            (0x80_0000, 69, 0, 0x35D1),             // A4
            (0x40_0000, 48, 128, 0x83C),            // half-semitone fine interpolation
            (0xFF_FFFF, 127, 255, 0x000C_B248),     // top of range
        ];
        let mut fails = 0;
        for (i, &(fq, key, fine, want)) in refs.iter().enumerate() {
            let addr = EWRAM + 0x100 + 8 * i as u32;
            bus.put_wave(addr, fq);
            let got = call_midi(&mut bus, &mut cpu, addr, key, fine);
            if got != want {
                eprintln!("ref[{i}] fq=0x{fq:X} key={key} fine={fine}: 0x{got:X}, want 0x{want:X}");
                fails += 1;
            }
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} MidiKey2Freq zig-reference deviation(s)");
}

/// Zig `key0`: key 0 -> ratio 1.0, so the high word of freq*2^17 is
/// freq >> 15 (exact for the physical freq range).
#[test]
fn midi_key2freq_key0() {
    let fails = on_big_stack(|| {
        let mut bus = SoundBus::new();
        let mut cpu = Cpu::default();
        let fqs = [0x10_0000u32, 0x80_0000, 0xFF_FFFF, 0x12_3456];
        let mut fails = 0;
        for (i, &fq) in fqs.iter().enumerate() {
            let addr = EWRAM + 0x100 + 8 * i as u32;
            bus.put_wave(addr, fq);
            let got = call_midi(&mut bus, &mut cpu, addr, 0, 0);
            if got != fq >> 15 {
                eprintln!("key0 fq=0x{fq:X}: 0x{got:X}, want 0x{:X}", fq >> 15);
                fails += 1;
            }
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} MidiKey2Freq key0 deviation(s)");
}

/// Zig `monotonic`: frequency rises monotonically with key (0..127).
#[test]
fn midi_key2freq_monotonic() {
    let fails = on_big_stack(|| {
        let mut bus = SoundBus::new();
        let mut cpu = Cpu::default();
        let addr = EWRAM + 0x100;
        bus.put_wave(addr, 0x80_0000);
        let mut prev = 0u32;
        let mut fails = 0;
        for k in 0..128u32 {
            let got = call_midi(&mut bus, &mut cpu, addr, k, 0);
            if got < prev {
                eprintln!("key {k}: 0x{got:X} drops below 0x{prev:X}");
                fails += 1;
            }
            prev = got;
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} MidiKey2Freq monotonic deviation(s)");
}

/// Keys above 178 clamp to (key = 178, fine = 255) -- including the unsigned
/// high-bit-set case (0x8000_0000 > 178).
#[test]
fn midi_key2freq_clamp() {
    let fails = on_big_stack(|| {
        let mut bus = SoundBus::new();
        let mut cpu = Cpu::default();
        let addr = EWRAM + 0x100;
        bus.put_wave(addr, 0x80_0000);
        let clamped = call_midi(&mut bus, &mut cpu, addr, 178, 255);
        let mut fails = 0;
        for &key in &[179u32, 180, 255, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFF] {
            for &fine in &[0u32, 128, 255] {
                let got = call_midi(&mut bus, &mut cpu, addr, key, fine);
                if got != clamped {
                    eprintln!(
                        "clamp key=0x{key:X} fine={fine}: 0x{got:X}, want clamped(178,255) = 0x{clamped:X}"
                    );
                    fails += 1;
                }
            }
        }
        // key 178 itself is NOT clamped (cmp is strictly-greater).
        let not_clamped = call_midi(&mut bus, &mut cpu, addr, 178, 0);
        if not_clamped == clamped && clamped != midi_model(0x80_0000, 178, 0) {
            eprintln!("key 178 fine 0 unexpectedly equals clamped value");
            fails += 1;
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} MidiKey2Freq clamp deviation(s)");
}

/// Full sweep (all keys 0..178 x six fine values x six freqs) against the
/// independent u64 model. Covers both interpolation paths (octave < 11 narrow,
/// octave >= 11 wide) and the octave-14 prescale.
#[test]
fn midi_key2freq_sweep_vs_model() {
    let fails = on_big_stack(|| {
        let mut bus = SoundBus::new();
        let mut cpu = Cpu::default();
        let addr = EWRAM + 0x100;
        let fqs = [0u32, 1, 0x10_0000, 0x12_3456, 0x80_0000, 0xFF_FFFF];
        let fines = [0u32, 1, 63, 128, 200, 255];
        let mut fails = 0;
        for &fq in &fqs {
            bus.put_wave(addr, fq);
            for key in 0..=178u32 {
                for &fine in &fines {
                    let got = call_midi(&mut bus, &mut cpu, addr, key, fine);
                    let want = midi_model(fq, key, fine);
                    if got != want {
                        eprintln!(
                            "sweep fq=0x{fq:X} key={key} fine={fine}: impl 0x{got:X}, model 0x{want:X}"
                        );
                        fails += 1;
                        if fails > 8 {
                            return fails;
                        }
                    }
                }
            }
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} MidiKey2Freq sweep deviations vs model");
}

/// Dispatch through `svc_call` (SWI #0x1F) matches the direct call, and the
/// handler preserves r2/r4+ (only r0 is the result; r1/r3 are scratch).
#[test]
fn midi_key2freq_dispatch_and_registers() {
    let fails = on_big_stack(|| {
        let mut bus = SoundBus::new();
        let mut cpu = Cpu::default();
        let addr = EWRAM + 0x100;
        bus.put_wave(addr, 0x80_0000);
        cpu.r[0] = addr;
        cpu.r[1] = 69;
        cpu.r[2] = 0;
        cpu.r[4] = 0x1111_1111;
        cpu.r[5] = 0x2222_2222;
        cpu.r[6] = 0x3333_3333;
        cpu.r[7] = 0x4444_4444;
        cpu.r[8] = 0x5555_5555;
        cpu.svc_call(0x1F, &mut bus);
        let mut fails = 0;
        if cpu.r[0] != 0x35D1 {
            eprintln!("svc_call 0x1F: r0 = 0x{:X}, want 0x35D1", cpu.r[0]);
            fails += 1;
        }
        if cpu.r[2] != 0 {
            eprintln!("svc_call 0x1F clobbered r2");
            fails += 1;
        }
        for (i, v) in [
            0x1111_1111u32,
            0x2222_2222,
            0x3333_3333,
            0x4444_4444,
            0x5555_5555,
        ]
        .iter()
        .enumerate()
        {
            if cpu.r[4 + i] != *v {
                eprintln!("svc_call 0x1F clobbered r{}", 4 + i);
                fails += 1;
            }
        }
        fails
    });
    assert_eq!(fails, 0, "{fails} MidiKey2Freq dispatch deviation(s)");
}
