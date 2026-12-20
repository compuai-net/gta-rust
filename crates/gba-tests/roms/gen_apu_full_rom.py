#!/usr/bin/env python3
"""Generate data/apu_fullN.gba -- FULL APU coverage test ROMs (GBATEK "GBA Sound").

Why: the existing apu_test1..4 (markers 0x51..0x60) only cover the happy
paths.  Crash Bandicoot's "blocky tone" can come from any of the register
details they never touch (sweep overflow, one-shot envelopes, CH3 banks,
DMA0/DMA2 FIFO refill, TM1, pan/volume scaling, readbacks).  This set
tests every APU register behaviour that the Rust APU (crates/gba-core/src/apu.rs)
implements, with a host checker (check_apu_full.py) that localises each
segment in the CLI WAV via the EWRAM marker history and asserts waveform
properties derived from the GBATEK maths -- not from empirical fudging.

Structure: SEVEN ROMs, FOUR segments each (28 total, 25 real + DONE).
Each ROM finishes in 4 * (SEG_FRAMES + GAP_FRAMES) = 88 frames ~ 74 000
samples -- safely below the 96 000-sample audio ring, so drain() sees the
whole run.  Run each ROM with --frames 95 and --wav out.wav --trace out.log.

Segments (markers 0x61..0x79; each ROM re-uses the same marker values):

  0x61 CH1 sweep DOWN (time 2, shift 1, dir=1), freq 0x300 -> falls
  0x62 CH1 sweep up, freq 0x700 (shift 1) -> exceeds 2047, must go silent
  0x63 CH1 sweep shift=0 (delta 0) -> freq must stay constant
  0x64 CH2 envelope ONE-SHOT (period 0), init 15 -> constant volume
  0x65 CH2 envelope DECREASE (init 15, dir decrease, period 2) -> ramps down
  0x66 CH1 duty 75% (3), vol 15, freq 0x200 -> high fraction ~0.75
  0x67 CH2 duty 25% (1), vol 15, freq 0x200 -> high fraction ~0.25
  0x68 CH3 bank 1 (NR30 bit 6 set) wave 0xFF -> constant digit 15
  0x69 CH3 two banks (NR30 bit 5): bank0=0x00, bank1=0xFF -> square at
       half the digit rate (bank switch every 32 digits)
  0x6A CH3 volume 50% (NR32 sel=2) -> ~half of 0x68's peak
  0x6B CH3 volume MUTE (NR32 sel=0) -> silence
  0x6C CH3 length 100, length flag on -> silent after (256-100)/256 = 0.609 s
  0x6D CH3 disabled (NR30 bit 7 = 0) -> silence
  0x6E CH4 noise 15-bit LFSR (width7=0), r=1, shift=1 -> noise, high RMS
  0x6F CH4 noise r=2, shift=8 (high divisor) -> low-rate noise
  0x70 CH1 with SOUNDCNT_L L-only, master vol 3 -> quiet, non-zero
  0x71 CH1 with SOUNDCNT_H PSG volume 25% (bits 0-1 = 0) -> ~1/4 peak
  0x72 FIFO A via DMA0 special, 16-bit: buffer 0x4040 -> plateau +64
  0x73 FIFO B via DMA2 special, 32-bit: buffer 0x80808080 -> plateau -128
  0x74 FIFO A on TM1 (SOUNDCNT_H bit 10 = 1), TM1 reload 0xFF00
  0x75 FIFO A underrun: push 4 bytes then stop -> plateau then silence
  0x76 FIFO A 32-bit direct pushes (0x40404040) -> plateau +64
  0x77 FIFO A reset pulse (SOUNDCNT_H bit 11 rising) -> silence after push
  0x78 READBACKS: SOUNDCNT_X ON-flags, CNT echo, Wave RAM 16-bit read
  0x79 ALL FOUR channels at once (CH1 square + CH2 square + CH3 wave
       + CH4 noise) -> mixed signal, peak above single-channel level
  0x7A DONE (spin)

EWRAM 0x02000000:
  +0x00  current marker (u32)
  +0x04  frame count (u32, VCOUNT transitions)
  +0x08  marker history: one u16 per transition (frame<<8 | marker)
  +0x28  readback results (0x78 only): u16 @+0x28 (SOUNDCNT_X), @+0x2A
         (CNT echo 0x4000062), @+0x2C (wave RAM 16-bit), @+0x2E (SOUNDCNT_L)
  +0x30  DMA source buffer (32 bytes)

Timing: a segment = SEG_FRAMES VCOUNT transitions (PPU-synced, so segment
boundaries land on frame boundaries), then stop_all + GAP_FRAMES silence.

All DP immediates are validated against the ARM 8-bit rotated-even rule.
Note the APU's documented leniency: any CNT_X write restarts the channel
(hardware only restarts on bit 15 = 1), which is why stop_all uses the
master OFF/ON reset and the segments always start with bit 15 set.
"""
import sys, os, re
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import keystone

ROM_SIZE = 0x4000
MAIN_OFF = 0xC0
SEG_FRAMES = 20
GAP_FRAMES = 2
FRAMES_TOTAL = 4 * (SEG_FRAMES + GAP_FRAMES) + 8  # +8 safety margin

ROM_GROUPS = [
    [(0x61, "s61"), (0x62, "s62"), (0x63, "s63"), (0x64, "s64")],
    [(0x65, "s65"), (0x66, "s66"), (0x67, "s67"), (0x68, "s68")],
    [(0x69, "s69"), (0x6A, "s6a"), (0x6B, "s6b"), (0x6C, "s6c")],
    [(0x6D, "s6d"), (0x6E, "s6e"), (0x6F, "s6f"), (0x70, "s70")],
    [(0x71, "s71"), (0x72, "s72"), (0x73, "s73"), (0x74, "s74")],
    [(0x75, "s75"), (0x76, "s76"), (0x77, "s77"), (0x78, "s78")],
    [(0x79, "s79"), (0x7A, "s7a")],
]

def imm_encodable(imm):
    for r in range(0, 32, 2):
        v = imm if r == 0 else ((imm << r) | (imm >> (32 - r))) & 0xFFFFFFFF
        if v <= 0xFF:
            return True
    return False

def build_asm(segs):
    L = []
    a = L.append
    a(".org 0x08000000")
    a("    b main")
    a(".org 0x080000C0")
    a("main:")
    # ---- pointers ------------------------------------------------------
    a("    mov r0, #0x04000000        @ IO base")
    a("    add r9, r0, #0xBC          @ DMA1: SAD +0, DAD +4, CNT_L +8, CNT_H +0xA")
    a("    add r10, r0, #0xC8         @ DMA2: SAD +0, DAD +4, CNT_L +8, CNT_H +0xA")
    a("    mov r4, #0x02000000        @ EWRAM: marker @+0, frame @+4, hist @+8")
    a("    add r5, r4, #0x30          @ DMA source buffer (32 bytes)")
    a("    mov r6, #0                  @ frame count (VCOUNT transitions)")
    a("    mov r7, #0                  @ history index")
    a("    str r6, [r4]")
    # ---- init ------------------------------------------------------------
    a("    mov r1, #0x80")
    a("    strh r1, [r0, #0x84]        @ SOUNDCNT_X: master ON")
    a("    ldr r1, =0x7FFF")
    a("    strh r1, [r0, #0x80]        @ SOUNDCNT_L: vol 7/7, all channels L+R")
    a("    mov r1, #0x2")
    a("    strh r1, [r0, #0x82]        @ SOUNDCNT_H: PSG 100%, FIFOs off")
    # TM0: reload 0xFF00, F/64, start (overflow every 16384 cycles
    # = ~47 samples, so a 32-byte FIFO plateau lasts ~1500 samples)
    a("    mov r1, #0xFF00")
    a("    mov r2, #0x81")
    a("    lsl r2, r2, #16")
    a("    orr r1, r1, r2")
    a("    str r1, [r0, #0x100]        @ TM0CNT_L/H")
    # TM1: same reload, F/64, start (for 0x74)
    a("    mov r1, #0xFF00")
    a("    mov r2, #0x81")
    a("    lsl r2, r2, #16")
    a("    orr r1, r1, r2")
    a("    str r1, [r0, #0x108]        @ TM1CNT_L/H")
    # ---- segment helper --------------------------------------------------
    # seg(marker, body): record (frame<<8|marker) in history, play body,
    # wait SEG_FRAMES, stop_all, wait GAP_FRAMES.
    def seg(marker, body):
        a(f"    mov r1, #{marker:#x}          @ marker {marker:#x}")
        a("    str r1, [r4]                 @ current marker")
        a("    mov r1, r6")
        a("    lsl r1, r1, #8")
        a(f"    orr r1, r1, #{marker:#x}     @ history entry: frame<<8 | marker")
        a("    mov r2, r4")
        a("    add r2, r2, #8")
        a("    add r3, r7, r7")
        a("    strh r1, [r2, r3]            @ history[idx++]")
        a("    adds r7, r7, #1")
        body()
        a(f"    mov r2, #{SEG_FRAMES}")
        a("    bl wait_frames")
        a("    bl stop_all")
        a(f"    mov r2, #{GAP_FRAMES}")
        a("    bl wait_frames")
    # ---- segment bodies --------------------------------------------------
    def s61():
        # CH1 sweep DOWN: NR10 time 2, dir=1 (bit 3), shift 1 -> 0x29
        a("    mov r1, #0x29              @ NR10: time 2, down, shift 1")
        a("    strh r1, [r0, #0x60]")
        a("    ldr r1, =0xF0F0            @ duty 2, length 0, env init 15")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x300")
        a("    orr r1, r1, #0x8000        @ NR14: start, freq 0x300")
        a("    strh r1, [r0, #0x64]")
    def s62():
        # CH1 sweep UP: NR10 time 2, shift 1 -> 0x21; freq 0x700
        # (sweep pushes past 2047 -> must clamp / go silent)
        a("    mov r1, #0x21              @ NR10: time 2, up, shift 1")
        a("    strh r1, [r0, #0x60]")
        a("    ldr r1, =0xF0F0")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x700")
        a("    orr r1, r1, #0x8000        @ NR14: start, freq 0x700")
        a("    strh r1, [r0, #0x64]")
    def s63():
        # CH1 sweep shift=0 -> delta 0 -> freq constant
        a("    mov r1, #0x20              @ NR10: time 2, up, shift 0")
        a("    strh r1, [r0, #0x60]")
        a("    ldr r1, =0xF0F0")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000        @ NR14: start, freq 0x200")
        a("    strh r1, [r0, #0x64]")
    def s64():
        # CH2 envelope ONE-SHOT (period 0), init 15 -> constant volume
        a("    ldr r1, =0xF000            @ NR21 duty 2, NR22 init 15 period 0")
        a("    strh r1, [r0, #0x68]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000        @ NR24: start")
        a("    strh r1, [r0, #0x6C]")
    def s65():
        # CH2 envelope DECREASE: init 15, dir=0, period 2 -> ramps down
        a("    ldr r1, =0xF200            @ NR22: init 15, dir 0, period 2")
        a("    strh r1, [r0, #0x68]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000        @ NR24: start")
        a("    strh r1, [r0, #0x6C]")
    def s66():
        # CH1 duty 75% (3), vol 15, freq 0x200
        a("    ldr r1, =0xF0C0            @ duty 3, length 0, init 15")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000        @ NR14: start")
        a("    strh r1, [r0, #0x64]")
    def s67():
        # CH2 duty 25% (1), vol 15, freq 0x200
        a("    ldr r1, =0xF040            @ duty 1, length 0, init 15")
        a("    strh r1, [r0, #0x68]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000        @ NR24: start")
        a("    strh r1, [r0, #0x6C]")
    def ch3_wave_fill(byte_val, bank):
        # NR30 bit 6 = bank SELECT; writes hit the NON-playing bank.
        # To fill the bank that will play, select the OTHER bank as
        # playing first, write, then select the target bank and enable.
        a("    mov r1, #0x00")
        a(f"    orr r1, r1, #{(bank ^ 1) << 6}  @ NR30: playing = other bank, disabled")
        a("    strh r1, [r0, #0x70]")
        a("    add r11, r0, #0x90         @ wave RAM (non-playing bank)")
        a(f"    mov r12, #{byte_val:#x}")
        for i in range(16):
            a(f"    strb r12, [r11, #{i}]       @ wave byte {i} = {byte_val:#x}")
        a("    mov r1, #0x80")
        a(f"    orr r1, r1, #{bank << 6}     @ NR30: playing = bank {bank}, ENABLED")
        a("    strh r1, [r0, #0x70]")
    def ch3_start(vol_word, rate):
        a(f"    ldr r1, ={vol_word:#x}        @ NR31 length 0 + NR32 volume")
        a("    strh r1, [r0, #0x72]")
        a(f"    mov r1, #{rate:#x}")
        a("    orr r1, r1, #0x8000        @ NR34: start, length flag clear")
        a("    strh r1, [r0, #0x74]")
    def s68():
        # CH3 bank 1, wave 0xFF (all digits 15) -> constant level 15
        ch3_wave_fill(0xFF, 1)
        ch3_start(0x2000, 0x100)         # vol_sel 1 = 100%
    def s69():
        # CH3 two banks: bank0 = 0x00, bank1 = 0xFF, alternating every
        # 32 digits -> square at half the digit rate.
        a("    mov r1, #0x40              @ NR30: playing bank 1, disabled")
        a("    strh r1, [r0, #0x70]")
        a("    add r11, r0, #0x90         @ wave RAM -> bank 0 (non-playing)")
        a("    mov r12, #0")
        for i in range(16):
            a(f"    strb r12, [r11, #{i}]       @ bank0 byte {i} = 0x00")
        a("    mov r1, #0x80              @ NR30: playing bank 0, disabled")
        a("    strh r1, [r0, #0x70]")
        a("    mov r12, #0xFF")
        for i in range(16):
            a(f"    strb r12, [r11, #{i}]       @ bank1 byte {i} = 0xFF")
        a("    mov r1, #0xA0              @ NR30: bank 0 playing, two-banks ON")
        a("    strh r1, [r0, #0x70]")
        ch3_start(0x2000, 0x100)         # vol_sel 1 = 100%
    def s6a():
        ch3_wave_fill(0xF0, 0)
        ch3_start(0x4000, 0x100)         # vol_sel 2 = 50%
    def s6b():
        ch3_wave_fill(0xF0, 0)
        ch3_start(0x0000, 0x100)         # vol_sel 0 = mute
    def s6c():
        # CH3 length 100, length flag on -> (256-100)/256 = 0.609 s
        ch3_wave_fill(0xF0, 0)
        a("    ldr r1, =0x2064            @ NR31 length 100 + NR32 vol 100%")
        a("    strh r1, [r0, #0x72]")
        a("    mov r1, #0x100")
        a("    orr r1, r1, #0xC000        @ NR34: start + length flag")
        a("    strh r1, [r0, #0x74]")
    def s6d():
        # CH3 disabled (NR30 bit 7 = 0): write wave, start, but disabled
        a("    mov r1, #0x40              @ NR30: bank 1 playing, DISABLED")
        a("    strh r1, [r0, #0x70]")
        a("    add r11, r0, #0x90         @ wave RAM -> bank 0")
        a("    mov r12, #0xF0")
        for i in range(16):
            a(f"    strb r12, [r11, #{i}]       @ wave byte {i} = 0xF0")
        a("    ldr r1, =0x2000            @ NR31 length 0 + NR32 vol 100%")
        a("    strh r1, [r0, #0x72]")
        a("    mov r1, #0x100")
        a("    orr r1, r1, #0x8000        @ NR34: start (still disabled)")
        a("    strh r1, [r0, #0x74]")
    def s6e():
        # CH4 noise 15-bit LFSR (width7=0), r=1, shift=1
        a("    ldr r1, =0xF000            @ NR41 length 0, NR42 init 15")
        a("    strh r1, [r0, #0x78]")
        a("    mov r1, #0x11              @ NR43: r=1, width 15-bit, shift 1")
        a("    orr r1, r1, #0x8000        @ NR44: start")
        a("    strh r1, [r0, #0x7C]")
    def s6f():
        # CH4 noise r=2, shift=8 (high divisor)
        a("    ldr r1, =0xF000            @ NR41 length 0, NR42 init 15")
        a("    strh r1, [r0, #0x78]")
        a("    mov r1, #0x82              @ NR43: r=2, width 15-bit, shift 8")
        a("    orr r1, r1, #0x8000        @ NR44: start")
        a("    strh r1, [r0, #0x7C]")
    def s70():
        # CH1 with SOUNDCNT_L L-only, master vol 3
        a("    ldr r1, =0x1333            @ vol R=3, vol L=3, CH1 L only (bit 12)")
        a("    strh r1, [r0, #0x80]")
        a("    ldr r1, =0xF0F0")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000        @ NR14: start")
        a("    strh r1, [r0, #0x64]")
    def s71():
        # CH1 with SOUNDCNT_H PSG volume 25% (bits 0-1 = 0)
        a("    mov r1, #0x2")
        a("    strh r1, [r0, #0x82]        @ PSG 100% -> reset first")
        a("    mov r1, #0")
        a("    strh r1, [r0, #0x82]        @ PSG volume 25%")
        a("    ldr r1, =0xF0F0")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000        @ NR14: start")
        a("    strh r1, [r0, #0x64]")
    def s72():
        # FIFO A via DMA0 special, 16-bit: buffer 0x4040 -> +64 plateau
        a("    ldr r2, =0x4040")
        a("    strh r2, [r5]               @ DMA source word 0x4040")
        a("    add r11, r0, #0xB0         @ DMA0: SAD +0, DAD +4, CNT_L +8, CNT_H +0xA")
        a("    str r5, [r11]               @ DMA0 SAD")
        a("    ldr r1, =0x040000A0")
        a("    str r1, [r11, #4]           @ DMA0 DAD = FIFO_A (dest FIXED)")
        a("    mov r1, #4")
        a("    strh r1, [r11, #8]           @ CNT_L0 = 4 x 16-bit")
        a("    ldr r1, =0xB240")
        a("    strh r1, [r11, #0xA]         @ CNT_H0: enable|spec|repeat|16bit|dest-fixed")
        a("    mov r1, #0x300")
        a("    orr r1, r1, #2")
        a("    orr r1, r1, #0x4           @ SOUNDCNT_H: A on TM0, L+R, vol 100%")
        a("    strh r1, [r0, #0x82]")
    def s73():
        # FIFO B via DMA2 special, 32-bit: buffer 0x80808080 -> -128 plateau
        a("    ldr r2, =0x80808080")
        a("    str r2, [r5]               @ DMA source word 0x80808080")
        a("    str r5, [r10]              @ DMA2 SAD")
        a("    ldr r1, =0x040000A4")
        a("    str r1, [r10, #4]           @ DMA2 DAD = FIFO_B (dest FIXED)")
        a("    mov r1, #4")
        a("    strh r1, [r10, #8]           @ CNT_L2 = 4 x 32-bit")
        a("    ldr r1, =0xB640")
        a("    strh r1, [r10, #0xA]         @ CNT_H2: enable|spec|repeat|32bit|dest-fixed")
        a("    ldr r1, =0x3002")
        a("    orr r1, r1, #0x8           @ SOUNDCNT_H: B on TM0, L+R, vol 100%")
        a("    strh r1, [r0, #0x82]")
    def s74():
        # FIFO A on TM1: 16 x 0x40 direct pushes, SOUNDCNT_H bit 10 = 1
        a("    mov r1, #0x300")
        a("    orr r1, r1, #2")
        a("    orr r1, r1, #0x4           @ SOUNDCNT_H: A on TM1 (bit10), L+R, vol 100%")
        a("    strh r1, [r0, #0x82]")
        a("    mov r11, #0x40             @ signed +64")
        for _ in range(16):
            a("    strb r11, [r0, #0xA0]     @ FIFO_A direct push")
    def s75():
        # FIFO A underrun: push only 4 bytes, no refill -> plateau then silence
        a("    mov r1, #0x300")
        a("    orr r1, r1, #2")
        a("    orr r1, r1, #0x4           @ SOUNDCNT_H: A on TM0, L+R, vol 100%")
        a("    strh r1, [r0, #0x82]")
        a("    mov r11, #0x40             @ signed +64")
        for _ in range(4):
            a("    strb r11, [r0, #0xA0]     @ FIFO_A direct push (only 4)")
    def s76():
        # FIFO A 32-bit direct pushes: 0x40404040 x 8 -> plateau +64
        a("    mov r1, #0x300")
        a("    orr r1, r1, #2")
        a("    orr r1, r1, #0x4           @ SOUNDCNT_H: A on TM0, L+R, vol 100%")
        a("    strh r1, [r0, #0x82]")
        a("    ldr r11, =0x40404040")
        for _ in range(8):
            a("    str r11, [r0, #0xA0]      @ FIFO_A 32-bit push")
    def s77():
        # FIFO A reset pulse: push 32 bytes, then pulse SOUNDCNT_H bit 11
        # (rising edge) -> FIFO cleared, silence.
        a("    mov r1, #0x300")
        a("    orr r1, r1, #2")
        a("    orr r1, r1, #0x4           @ SOUNDCNT_H: A on TM0, L+R, vol 100%")
        a("    strh r1, [r0, #0x82]")
        a("    mov r11, #0x40             @ signed +64")
        for _ in range(32):
            a("    strb r11, [r0, #0xA0]     @ FIFO_A direct push")
        a("    ldr r1, =0xB02")
        a("    orr r1, r1, #0x4           @ SOUNDCNT_H + reset pulse (bit 11)")
        a("    strh r1, [r0, #0x82]")
        a("    mov r1, #0x300")
        a("    orr r1, r1, #2")
        a("    orr r1, r1, #0x4           @ SOUNDCNT_H: reset released (PSG 100%)")
        a("    strh r1, [r0, #0x82]")
    def s78():
        # READBACKS: start CH1, then read SOUNDCNT_X (ON flags), CNT echo
        # (0x4000062), Wave RAM 16-bit, SOUNDCNT_L; store to EWRAM +0x28.
        a("    mov r1, #0x40              @ NR30: bank 1 playing, disabled")
        a("    strh r1, [r0, #0x70]")
        a("    add r11, r0, #0x90         @ wave RAM -> bank 0")
        a("    mov r12, #0xAB")
        a("    strb r12, [r11, #0]         @ bank0 byte0 = 0xAB")
        a("    mov r12, #0xCD")
        a("    strb r12, [r11, #1]         @ bank0 byte1 = 0xCD")
        a("    ldr r1, =0xF0F0            @ CH1 duty 2, init 15")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000        @ NR14: start")
        a("    strh r1, [r0, #0x64]")
        a("    ldrh r1, [r0, #0x84]        @ read SOUNDCNT_X")
        a("    add r2, r4, #0x28")
        a("    strh r1, [r2]               @ EWRAM +0x28: SOUNDCNT_X")
        a("    ldrh r1, [r0, #0x62]        @ read CNT echo (NR11/NR12)")
        a("    strh r1, [r2, #2]           @ EWRAM +0x2A: CNT echo")
        a("    ldrh r1, [r0, #0x90]        @ read Wave RAM 16-bit (bank 0)")
        a("    strh r1, [r2, #4]           @ EWRAM +0x2C: wave RAM")
        a("    ldrh r1, [r0, #0x80]        @ read SOUNDCNT_L")
        a("    strh r1, [r2, #6]           @ EWRAM +0x2E: SOUNDCNT_L")
    def s79():
        # ALL FOUR channels at once
        a("    ldr r1, =0xF0F0            @ CH1 duty 2, init 15")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000        @ NR14: start")
        a("    strh r1, [r0, #0x64]")
        a("    ldr r1, =0xF0F0            @ CH2 duty 2, init 15")
        a("    strh r1, [r0, #0x68]")
        a("    mov r1, #0x400")
        a("    orr r1, r1, #0x8000        @ NR24: start, freq 0x400")
        a("    strh r1, [r0, #0x6C]")
        ch3_wave_fill(0xF0, 0)
        ch3_start(0x2000, 0x100)
        a("    ldr r1, =0xF000            @ CH4 length 0, init 15")
        a("    strh r1, [r0, #0x78]")
        a("    mov r1, #0x09              @ NR43: r=1, width 7-bit, shift 0")
        a("    orr r1, r1, #0x8000        @ NR44: start")
        a("    strh r1, [r0, #0x7C]")
    def s7a():
        a("    mov r1, #0x7A")
        a("    str r1, [r4]                 @ marker DONE")
        a("spin:")
        a("    b spin")
    bodies = {"s61": s61, "s62": s62, "s63": s63, "s64": s64, "s65": s65,
              "s66": s66, "s67": s67, "s68": s68, "s69": s69, "s6a": s6a,
              "s6b": s6b, "s6c": s6c, "s6d": s6d, "s6e": s6e, "s6f": s6f,
              "s70": s70, "s71": s71, "s72": s72, "s73": s73, "s74": s74,
              "s75": s75, "s76": s76, "s77": s77, "s78": s78, "s79": s79,
              "s7a": s7a}
    for marker, name in segs:
        if name == "s7a":
            # last segment: no trailing wait/stop -- just record + spin
            a(f"    mov r1, #{marker:#x}")
            a("    str r1, [r4]                 @ current marker")
            a("    mov r1, r6")
            a("    lsl r1, r1, #8")
            a(f"    orr r1, r1, #{marker:#x}")
            a("    mov r2, r4")
            a("    add r2, r2, #8")
            a("    add r3, r7, r7")
            a("    strh r1, [r2, r3]")
            a("    adds r7, r7, #1")
            bodies[name]()
        else:
            seg(marker, bodies[name])
    # ---- wait_frames: wait for r2 VCOUNT transitions -----------------------
    # r0 = IO base, r4 = EWRAM, r6 = frame count; r2 = count (clobbered).
    a("wait_frames:")
    a("    push {r1,r2,r3}")
    a("wait_outer:")
    a("    ldrh r1, [r0, #4]           @ DISPSTAT (16-bit: live PPU flags)")
    a("    tst r1, #0x1                @ VBlank flag (bit 0) set?")
    a("    bne wait_outer")
    a("wait_vblank:")
    a("    ldrh r1, [r0, #4]")
    a("    tst r1, #0x1")
    a("    beq wait_vblank")
    a("    adds r6, r6, #1")
    a("    str r6, [r4, #4]            @ frame count")
    a("    subs r2, r2, #1")
    a("    bne wait_outer")
    a("    pop {r1,r2,r3}")
    a("    bx lr")
    # ---- stop_all: master reset clears PSG state + FIFOs (instant, clean) ---
    # Also disarms all DMA channels and restores SOUNDCNT_L/H defaults.
    a("stop_all:")
    a("    push {r1}")
    a("    mov r1, #0")
    a("    strh r1, [r0, #0x84]        @ SOUNDCNT_X = 0: master OFF (PSG+FIFO reset)")
    a("    ldr r1, =0x7FFF")
    a("    strh r1, [r0, #0x80]        @ SOUNDCNT_L: restore vol 7/7, all L+R")
    a("    mov r1, #0x2")
    a("    strh r1, [r0, #0x82]        @ SOUNDCNT_H: FIFOs off, PSG 100%")
    a("    mov r1, #0")
    a("    strh r1, [r9, #0xA]         @ DMA1 CNT_H = 0: disarm queued special DMA")
    a("    strh r1, [r10, #0xA]        @ DMA2 CNT_H = 0 (r10 = DMA2 base)")
    a("    add r11, r0, #0xB0         @ DMA0 base")
    a("    strh r1, [r11, #0xA]         @ DMA0 CNT_H = 0")
    a("    mov r1, #0x80")
    a("    strh r1, [r0, #0x84]        @ SOUNDCNT_X: master ON again")
    a("    pop {r1}")
    a("    bx lr")
    return "\n".join(L) + "\n"

def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ks = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)
    probe, _ = ks.asm("    mov r0, #0x04000000", addr=0x080000C0)
    for gi, segs in enumerate(ROM_GROUPS, 1):
        asm = build_asm(segs)
        dp = re.compile(r"\b(mov|movw|orr|and|bic|eor|add|sub|cmp|cmn|tst|teq|mvn)\s+\w+\s*(?:,\s*\w+\s*)?,?\s*#(0x[0-9A-Fa-f]+|\d+)")
        n_imm = 0
        for m in dp.finditer(asm):
            assert imm_encodable(int(m.group(2), 0)), f"DP immediate {m.group(0)} not encodable"
            n_imm += 1
        enc, count = ks.asm(asm, addr=0x08000000)
        assert enc is not None and count > 0, f"keystone assembly failed (ROM {gi})"
        rom = bytearray(ROM_SIZE)
        assert len(enc) <= MAIN_OFF + 0x2000, f"code overruns ROM {gi} ({len(enc)} bytes)"
        rom[0:len(enc)] = enc
        rom[0x00:0x04] = enc[0:4]
        assert bytes(rom[MAIN_OFF:MAIN_OFF+4]) == bytes(probe[0:4]), f"main not at 0xC0 (ROM {gi})"
        title = (f"GBAAPUF{gi}" + "\x00" * 4).encode()
        assert len(title) == 12
        rom[0xA0:0xAC] = title
        rom[0xAC:0xB0] = b"AGAT"
        rom[0xB2] = 0x96
        rom[0xBD] = ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)
        out = os.path.join(here, "..", "data", f"apu_full{gi}.gba")
        with open(out, "wb") as f:
            f.write(rom)
        print(f"gen_apu_full: wrote {out} (segs {[hex(m) for m, _ in segs]}, "
              f"{count} instr, {n_imm} imms verified, "
              f"checksum_ok={rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)})")

if __name__ == "__main__":
    main()
