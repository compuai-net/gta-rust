#!/usr/bin/env python3
"""Generate data/apu_demo.gba -- a HEARABLE APU demo ROM.

Unlike apu_selftest.gba (register readbacks, mostly silent), this ROM
actually plays a tune so the --wav output sounds like music:

  * CH1 (square, duty 2, envelope vol 15) -- lead melody
  * CH2 (square, duty 2, envelope vol 12) -- harmony a 4th below
  * CH3 (wave RAM, volume 100%, square wave) -- bass line
  * CH4 (noise, 15-bit LFSR, shift 2) -- hat-like ticks
  * FIFO A (DMA0 + TM0 replay) -- a sine-ish wave looped through the
    FIFO channel, so the FIFO/DMA path is audible too

Notes are driven by a VCOUNT-synced frame loop (16.67 ms per frame).
A note entry is (freq_timer, frames). freq_timer = 131072 // freq - 1
(the GBA formula: period = 131072 / (2048 - timer)).

The ROM loops forever, so --frames 1800 (~30 s) gives a full WAV.
EWRAM STATE (0x02000300): +0 = loop count, +4 = notes played.
"""

import sys, os, re

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import keystone

ROM_SIZE = 0x4000
MAIN_OFF = 0xC0
STATE = 0x02000300


def timer_for_freq(freq):
    """GBA PSG frequency timer for the given Hz."""
    return max(0, min(0x7FF, int(131072 // freq) - 1))


def imm_encodable(imm):
    for r in range(0, 32, 2):
        v = imm if r == 0 else ((imm << r) | (imm >> (32 - r))) & 0xFFFFFFFF
        if v <= 0xFF:
            return True
    return False


# ---- note data -------------------------------------------------------------
# Lead melody: C E G E | A G E C | D F A F | G E C . (Hz, frames)
LEAD = [
    (261.63, 12), (329.63, 12), (392.00, 12), (329.63, 12),
    (440.00, 12), (392.00, 12), (329.63, 12), (261.63, 18),
    (293.66, 12), (349.23, 12), (440.00, 12), (349.23, 12),
    (392.00, 18), (329.63, 12), (261.63, 24),
]
# Harmony: a perfect 4th below the lead, same rhythm
HARM = [(f * 0.75, fr) for f, fr in LEAD]
# Bass: root notes, one per bar
BASS = [
    (130.81, 36), (110.00, 36), (98.00, 36), (130.81, 36),
]
# CH4 hats: 2-frame ticks on every 4th frame of the whole tune
HAT_FRAMES = 4

# FIFO A wave: 32 signed 8-bit samples, a sine-ish ramp 0 -> +127 -> 0 -> -127.
# write_fifo pushes the LOW byte of each 16-bit DMA word first, so pack two
# samples per word: low = first sample, high = second sample.
FIFO_SAMPLES = [0, 16, 32, 48, 64, 80, 96, 112, 127, 112, 96, 80, 64, 48, 32, 16,
                0, -16, -32, -48, -64, -80, -96, -112, -127, -112, -96, -80,
                -64, -48, -32, -16]
FIFO_WAVE = [(FIFO_SAMPLES[2 * i] & 0xFF) | ((FIFO_SAMPLES[2 * i + 1] & 0xFF) << 8)
             for i in range(16)]
# FIFO replay: DMA0 copies FIFO_WAVE to 0x040000A0 every TM0 period.
FIFO_PERIOD = 0x00FF  # TM0 reload, F/64


def build_asm():
    L = []
    a = L.append

    a(".org 0x08000000")
    a("    b main")
    a(".org 0x080000C0")
    a("main:")
    a("    mov r0, #0x04000000        @ IO base")
    a("    ldr r4, =0x02000300        @ STATE (EWRAM counters)")
    a("    mov r1, #0")
    a("    str r1, [r4]                 @ loops played")
    a("    str r1, [r4, #4]            @ notes played")

    # ---- master ON, full volume, PSG 100%, FIFOs ON -----------------------
    a("    mov r1, #0x80")
    a("    strh r1, [r0, #0x84]        @ SOUNDCNT_X: master ON")
    a("    ldr r1, =0x7FFF")
    a("    strh r1, [r0, #0x80]        @ SOUNDCNT_L: vol 7/7, all L+R")
    a("    ldr r1, =0x186             @ SOUNDCNT_H: PSG 100%, FIFO A on TM0,")
    a("    strh r1, [r0, #0x82]        @   timer-enable + vol 100% (TM0 select)")

    # ---- CH1: duty 2, init 15, one-shot envelope -------------------------
    a("    ldr r1, =0xF0F0")
    a("    strh r1, [r0, #0x62]        @ CH1 CNT")
    # ---- CH2: duty 2, init 12, one-shot envelope -------------------------
    a("    ldr r1, =0xC0F0")
    a("    strh r1, [r0, #0x68]        @ CH2 CNT")

    # ---- CH3: wave RAM bank 0 = square (0xF0 x16), enabled ---------------
    a("    mov r1, #0x40")
    a("    strh r1, [r0, #0x70]        @ NR30: bank 1 playing, disabled")
    a("    add r11, r0, #0x90         @ wave RAM -> bank 0")
    a("    mov r12, #0xF0")
    for i in range(16):
        a(f"    strb r12, [r11, #{i}]       @ bank0 byte {i} = 0xF0")
    a("    mov r1, #0x80")
    a("    strh r1, [r0, #0x70]        @ NR30: bank 0 playing, ENABLED")
    a("    ldr r1, =0x2000")
    a("    strh r1, [r0, #0x72]        @ NR31 length 0 + NR32 vol 100%")

    # ---- FIFO wave table in EWRAM at STATE+0x100 -------------------------
    a("    add r11, r4, #0x100")
    for i, v in enumerate(FIFO_WAVE):
        a(f"    ldr r1, ={v:#x}")
        a(f"    strh r1, [r11, #{2 * i}]    @ FIFO wave sample {i}")

    # ---- DMA0: FIFO A special replay (src table -> FIFO_A, dest FIXED) --
    a("    mov r1, #0                  @ DMA0CNT_L: stop")
    a("    strh r1, [r0, #0xB8]        @ DMA0 CNT_L")
    a("    add r1, r4, #0x100          @ source = FIFO wave table")
    a("    str r1, [r0, #0xB0]         @ DMA0 SAD")
    a("    ldr r1, =0x040000A0         @ dest = FIFO A")
    a("    str r1, [r0, #0xB4]         @ DMA0 DAD (dest FIXED)")
    a("    mov r1, #16")
    a("    strh r1, [r0, #0xB8]        @ DMA0 CNT_L: 16 x 16-bit (32 bytes)")
    a("    ldr r1, =0xB240             @ enable|special|repeat|16-bit|dest-fixed")
    a("    strh r1, [r0, #0xBA]        @ DMA0 CNT_H")

    # ---- TM0: reload 0x00FF, F/64, start (replays FIFO via DMA0) ---------
    a("    mov r1, #0x00FF")
    a("    mov r2, #0x81")
    a("    lsl r2, r2, #16")
    a("    orr r1, r1, r2")
    a("    str r1, [r0, #0x100]        @ TM0CNT_L/H")

    # ---- main loop: play the tune, then loop ------------------------------
    a(".Lloop:")
    # Re-init channel volumes: the silence section at the end of the loop
    # zeroes CH1/CH2 CNT and disables CH3 -- without this restore, loop 2+
    # would start with init=0 and stay silent.
    a("    ldr r1, =0xF0F0")
    a("    strh r1, [r0, #0x62]        @ CH1 CNT (duty 2, init 15)")
    a("    ldr r1, =0xC0F0")
    a("    strh r1, [r0, #0x68]        @ CH2 CNT (duty 2, init 12)")
    a("    mov r1, #0x80")
    a("    strh r1, [r0, #0x70]        @ CH3 enabled, bank 0 playing")
    a("    ldr r1, =0x2000")
    a("    strh r1, [r0, #0x72]        @ CH3 length 0 + vol 100%")
    # lead + harmony together, note by note
    for i, ((lf, lfr), (hf, hfr)) in enumerate(zip(LEAD, HARM)):
        a(f"    @ note {i}: lead {lf} Hz / harm {hf} Hz")
        a(f"    ldr r1, ={timer_for_freq(lf):#x}   @ CH1 timer")
        a("    orr r1, r1, #0x8000        @ NR14: start")
        a("    strh r1, [r0, #0x64]        @ CH1 start")
        a(f"    ldr r1, ={timer_for_freq(hf):#x}   @ CH2 timer")
        a("    orr r1, r1, #0x8000        @ NR14: start")
        a("    strh r1, [r0, #0x6C]        @ CH2 start")
        a(f"    mov r2, #{lfr}")
        a("    bl wait_frames")
        a(f"    @ note {i}: CH1/CH2 rest (length flag off, keep sounding)")
        a("    ldr r1, [r4, #4]            @ notes played")
        a("    adds r1, r1, #1")
        a("    str r1, [r4, #4]")
    # bass: one root per bar, CH4 hats on the beat
    for i, (bf, bfr) in enumerate(BASS):
        a(f"    @ bass {i}: {bf} Hz")
        a(f"    ldr r1, ={timer_for_freq(bf):#x}   @ CH3 timer")
        a("    orr r1, r1, #0x8000        @ NR34: start")
        a("    strh r1, [r0, #0x74]        @ CH3 start")
        # hat tick: CH4 length 0, shift 2, 15-bit, init 8, start
        a("    ldr r1, =0x8000")
        a("    orr r1, r1, #0x12            @ NR43 r=1 shift 2 + NR44 start")
        a("    strh r1, [r0, #0x7C]        @ CH4 hat tick")
        a(f"    mov r2, #{bfr}")
        a("    bl wait_frames")
    # silence all PSG channels between loops (FIFO keeps playing)
    a("    mov r1, #0")
    a("    strh r1, [r0, #0x62]        @ CH1 CNT: volume 0")
    a("    strh r1, [r0, #0x68]        @ CH2 CNT: volume 0")
    a("    mov r1, #0x40")
    a("    strh r1, [r0, #0x70]        @ CH3 disabled")
    a("    ldr r1, [r4]                 @ loops played")
    a("    adds r1, r1, #1")
    a("    str r1, [r4]")
    a("    b .Lloop")

    # ---- wait_frames: wait for r2 VCOUNT transitions -------------------
    a("wait_frames:")
    a("    push {r1,r2,r3}")
    a("wait_outer:")
    a("    ldrh r1, [r0, #4]           @ DISPSTAT")
    a("    tst r1, #0x1                @ VBlank flag set?")
    a("    bne wait_outer")
    a("wait_vblank:")
    a("    ldrh r1, [r0, #4]")
    a("    tst r1, #0x1")
    a("    beq wait_vblank")
    a("    subs r2, r2, #1")
    a("    bne wait_outer")
    a("    pop {r1,r2,r3}")
    a("    bx lr")

    return "\n".join(L) + "\n"


def main():
    here = os.path.dirname(os.path.abspath(__file__))

    ks = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)

    probe, _ = ks.asm("    mov r0, #0x04000000", addr=0x080000C0)

    asm = build_asm()

    dp = re.compile(r"\b(mov|movw|orr|and|bic|eor|add|sub|cmp|cmn|tst|teq|mvn)\s+\w+\s*(?:,\s*\w+\s*)?,?\s*#(0x[0-9A-Fa-f]+|\d+)")
    n_imm = 0
    for m in dp.finditer(asm):
        assert imm_encodable(int(m.group(2), 0)), f"DP immediate {m.group(0)} not encodable"
        n_imm += 1

    enc, count = ks.asm(asm, addr=0x08000000)
    assert enc is not None and count > 0, "keystone assembly failed"

    rom = bytearray(ROM_SIZE)
    assert len(enc) <= MAIN_OFF + 0x2000, f"code overruns ROM ({len(enc)} bytes)"
    rom[0:len(enc)] = enc
    rom[0x00:0x04] = enc[0:4]
    assert bytes(rom[MAIN_OFF:MAIN_OFF + 4]) == bytes(probe[0:4]), "main not at 0xC0"

    title = ("GBADEMOS" + " " * 4).encode()
    assert len(title) == 12
    rom[0xA0:0xAC] = title
    rom[0xAC:0xB0] = b"AGAT"
    rom[0xB2] = 0x96
    rom[0xBD] = ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)

    out = os.path.join(here, "..", "data", "apu_demo.gba")
    with open(out, "wb") as f:
        f.write(rom)
    print(f"gen_apu_demo: wrote {out} ({count} instr, {n_imm} imms verified, "
          f"{len(LEAD)} lead notes, {len(BASS)} bass notes, "
          f"{len(FIFO_WAVE)} FIFO samples, checksum_ok={rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)})\n")
    print("Play it:  gba-cli --rom crates/gba-tests/data/apu_demo.gba --frames 1800 --wav demo.wav")


if __name__ == "__main__":
    main()
