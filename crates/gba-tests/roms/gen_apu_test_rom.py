#!/usr/bin/env python3
"""Generate data/apu_testN.gba -- APU coverage test ROMs (GBATEK "GBA Sound").

Why: the Crash Bandicoot "blocky tone / barely recognizable" report needs a
testable oracle for the APU, not live listening.  These ROMs play DISTINCT
signature sounds in short, VCOUNT-synchronised segments; the host checker
(check_apu_test.py) locates each segment in the CLI WAV via the EWRAM
marker history and asserts waveform properties.

Structure: FOUR ROMs, FOUR segments each.  Each ROM finishes in
4 * (SEG_FRAMES + GAP_FRAMES) = 88 frames ~ 74 000 samples -- safely below
the 96 000-sample audio ring, so drain() sees the whole run.  Run each ROM
with --frames 95 and --wav out.wav --trace out.log.

Segments (markers 0x51..0x60; each ROM re-uses the same marker values):

  0x51 CH1 duty 50%, vol 15, freq idx 0x200, no env/len/sweep
       -> clean square at 131072/(2048-0x200) = 80 Hz
  0x52 CH2 duty 12.5%, vol 15, freq idx 0x100
       -> 131072/(2048-0x100) = 69.4 Hz, narrow pulses (duty 1/8)
  0x53 CH1 sweep up (time 2, shift 1), freq 0x100 -> frequency rises
  0x54 CH2 envelope init 15, dir increase, period 1 -> volume ramps up
  0x55 CH1 length value 0 (max), length flag on, freq 0x200
       -> must go silent after (64-0)/256 s = 0.25 s
  0x56 CH3 wave RAM bytes 0xF0 (digits 15,0 alternating), vol 100%,
       rate 0x100 -> digit rate 2097152/(2048-0x100) = 1170 Hz, so the
       FUNDAMENTAL (15/0 alternation, period 2 digits) is ~585 Hz
  0x57 CH3 volume 25% (NR32 sel=3) -> same tone, ~1/4 amplitude
  0x58 CH3 force 75% (NR32 bit 15) -> same tone, 75% amplitude
  0x59 CH4 noise div_r=1, width7=1 (7-bit), shift=0, vol 15
       -> LFSR noise (high RMS, no DC)
  0x5A CH4 length value 0, length flag on -> silent after 0.25 s
  0x5B FIFO A: TM0, L+R, vol 100%; 16 x 0x40 direct pushes (+64)
       -> flat plateau while the FIFO drains
  0x5C FIFO B via DMA1 special: buffer of 0x80 (-128), 32-bit dest FIXED,
       repeat -> flat negative plateau, refilled on half-empty
  0x5D master OFF (SOUNDCNT_X=0) -> digital silence
  0x5E master ON again, CH1 vol 15 freq 0x200 -> tone back
  0x5F all channels off, FIFOs off -> silence
  0x60 DONE (spin)

Timing: a segment = SEG_FRAMES VCOUNT transitions (PPU-synced, so segment
boundaries land on frame boundaries), then stop_all + GAP_FRAMES silence.

EWRAM 0x02000000:
  +0x00  current marker (u32)
  +0x04  frame count (u32, VCOUNT transitions)
  +0x08  marker history: one u16 per transition (frame<<8 | marker)
  +0x30  DMA source buffer (16 bytes)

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
    [(0x51, "s51"), (0x52, "s52"), (0x53, "s53"), (0x54, "s54")],
    [(0x55, "s55"), (0x56, "s56"), (0x57, "s57"), (0x58, "s58")],
    [(0x59, "s59"), (0x5A, "s5a"), (0x5B, "s5b"), (0x5C, "s5c")],
    [(0x5D, "s5d"), (0x5E, "s5e"), (0x5F, "s5f"), (0x60, "s60")],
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
    a("    mov r4, #0x02000000        @ EWRAM: marker @+0, frame @+4, hist @+8")
    a("    add r5, r4, #0x30          @ DMA source buffer (16 bytes)")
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
    def s51():
        a("    ldr r1, =0xF0F0            @ NR11 duty 2, NR12 init 15")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000        @ NR14: start, length flag clear")
        a("    strh r1, [r0, #0x64]")
    def s52():
        a("    ldr r1, =0xF000            @ NR21 duty 0, NR22 init 15")
        a("    strh r1, [r0, #0x68]")
        a("    mov r1, #0x100")
        a("    orr r1, r1, #0x8000")
        a("    strh r1, [r0, #0x6C]")
    def s53():
        a("    mov r1, #0x21              @ NR10: sweep time 2, shift 1, up")
        a("    strh r1, [r0, #0x60]")
        a("    ldr r1, =0xF0F0")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x100")
        a("    orr r1, r1, #0x8000")
        a("    strh r1, [r0, #0x64]")
    def s54():
        a("    ldr r1, =0x0A80            @ NR21 duty 2; NR22 init 0, dir inc, period 2")
        a("    strh r1, [r0, #0x68]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000")
        a("    strh r1, [r0, #0x6C]")
    def s55():
        a("    ldr r1, =0xF000            @ duty 2, length value 0 (max)")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0xC000        @ start + length flag set")
        a("    strh r1, [r0, #0x64]")
    def ch3_wave():
        a("    mov r1, #0x40              @ NR30: bank 1, not playing")
        a("    strh r1, [r0, #0x70]")
        a("    add r10, r0, #0x90         @ wave RAM (writes hit non-playing bank)")
        for i in range(16):
            a(f"    mov r11, #0xF0")
            a(f"    strb r11, [r10, #{i}]       @ wave byte {i}: digits 15, 0")
        a("    mov r1, #0x80              @ NR30: bank 0, PLAYING")
        a("    strh r1, [r0, #0x70]")
    def ch3_start(vol_word, rate):
        a(f"    ldr r1, ={vol_word:#x}        @ NR31 length 0 + NR32 volume")
        a("    strh r1, [r0, #0x72]")
        a(f"    mov r1, #{rate:#x}")
        a("    orr r1, r1, #0x8000        @ NR34: start, length flag clear")
        a("    strh r1, [r0, #0x74]")
    def s56():
        ch3_wave()
        ch3_start(0x2000, 0x100)         # vol_sel 1 = 100%
    def s57():
        ch3_wave()                       # stop_all wiped wave_ram
        ch3_start(0x6000, 0x100)         # vol_sel 3 = 25%
    def s58():
        ch3_wave()                       # stop_all wiped wave_ram
        ch3_start(0x8000, 0x100)         # force 75%, sel 0
    def s59():
        a("    ldr r1, =0xF000            @ NR41 length 0, NR42 init 15")
        a("    strh r1, [r0, #0x78]")
        a("    mov r1, #0x09              @ NR43: r=1, width 7-bit, shift 0")
        a("    orr r1, r1, #0x8000        @ NR44: start, length flag clear")
        a("    strh r1, [r0, #0x7C]")
    def s5a():
        a("    ldr r1, =0xF000")
        a("    strh r1, [r0, #0x78]")
        a("    mov r1, #0x09")
        a("    orr r1, r1, #0xC000        @ start + length flag set")
        a("    strh r1, [r0, #0x7C]")
    def s5b():
        a("    mov r1, #0x300")
        a("    orr r1, r1, #0x4           @ SOUNDCNT_H: A on TM0, L+R, vol 100%")
        a("    strh r1, [r0, #0x82]")
        a("    mov r11, #0x40             @ signed +64")
        for _ in range(32):
            a("    strb r11, [r0, #0xA0]     @ FIFO_A direct push")
    def s5c():
        a("    mov r2, #0x80             @ signed -128")
        for i in range(16):
            a(f"    strb r2, [r5, #{i}]       @ DMA source buffer byte {i}")
        a("    str r5, [r9]               @ DMA1 SAD")
        a("    ldr r1, =0x040000A4")
        a("    str r1, [r9, #4]           @ DMA1 DAD = FIFO_B (dest FIXED)")
        a("    mov r1, #4")
        a("    strh r1, [r9, #8]           @ CNT_L1 = 4 x 32-bit")
        a("    mov r1, #0xB400")
        a("    orr r1, r1, #0x240         @ 0xB640: enable|spec|repeat|32bit|dest-fixed")
        a("    strh r1, [r9, #0xA]         @ CNT_H1: 0->1 edge, queued")
        a("    mov r1, #0x3000")
        a("    orr r1, r1, #0x8           @ SOUNDCNT_H: B on TM0, L+R, vol 100%")
        a("    strh r1, [r0, #0x82]")
    def s5d():
        a("    mov r1, #0")
        a("    strh r1, [r0, #0x84]        @ SOUNDCNT_X = 0 (master OFF)")
    def s5e():
        a("    mov r1, #0x80")
        a("    strh r1, [r0, #0x84]        @ master ON again")
        a("    ldr r1, =0xF0F0")
        a("    strh r1, [r0, #0x62]")
        a("    mov r1, #0x200")
        a("    orr r1, r1, #0x8000")
        a("    strh r1, [r0, #0x64]")
    def s5f():
        a("    mov r1, #0x200")
        a("    strh r1, [r0, #0x64]        @ CH1 CNT_X bit 15 clear -> off")
        a("    mov r1, #0x200")
        a("    strh r1, [r0, #0x6C]        @ CH2 off")
        a("    mov r1, #0x40")
        a("    strh r1, [r0, #0x70]        @ CH3 disabled")
        a("    mov r1, #0x09")
        a("    strh r1, [r0, #0x7C]        @ CH4 off")
        a("    mov r1, #0x2")
        a("    strh r1, [r0, #0x82]        @ FIFOs off, PSG 100%")
    def s60():
        a("    mov r1, #0x60")
        a("    str r1, [r4]                 @ marker DONE")
        a("spin:")
        a("    b spin")
    bodies = {"s51": s51, "s52": s52, "s53": s53, "s54": s54, "s55": s55,
              "s56": s56, "s57": s57, "s58": s58, "s59": s59, "s5a": s5a,
              "s5b": s5b, "s5c": s5c, "s5d": s5d, "s5e": s5e, "s5f": s5f,
              "s60": s60}
    for marker, name in segs:
        if name == "s60":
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
    a("stop_all:")
    a("    push {r1}")
    a("    mov r1, #0")
    a("    strh r1, [r0, #0x84]        @ SOUNDCNT_X = 0: master OFF (PSG+FIFO reset)")
    a("    mov r1, #0x2")
    a("    strh r1, [r0, #0x82]        @ SOUNDCNT_H: FIFOs off, PSG 100%")
    a("    mov r1, #0")
    a("    strh r1, [r9, #0xA]         @ DMA1 CNT_H = 0: disarm queued special DMA")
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
        title = (f"GBAAPUT{gi}" + "\x00" * 4).encode()
        assert len(title) == 12
        rom[0xA0:0xAC] = title
        rom[0xAC:0xB0] = b"AGAT"
        rom[0xB2] = 0x96
        rom[0xBD] = ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)
        out = os.path.join(here, "..", "data", f"apu_test{gi}.gba")
        with open(out, "wb") as f:
            f.write(rom)
        print(f"gen_apu_test: wrote {out} (segs {[hex(m) for m, _ in segs]}, "
              f"{count} instr, {n_imm} imms verified, "
              f"checksum_ok={rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)})")

if __name__ == "__main__":
    main()
