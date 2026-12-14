#!/usr/bin/env python3
"""Generate data/save_load_test.gba -- self-checking SRAM save/load test ROM.

Tests the cartridge SRAM backup path (0x0E000000) end-to-end:

  FRESH run (SRAM empty = 0xFF): the ROM unlocks SRAM (CARTCNT bit0), writes a
    magic header "SLDT" + a 256-byte pattern + an XOR checksum, reads it all
    back and verifies byte-by-byte.  Paints a Mode-3 report.
  RELOAD run (emulator loaded a .sav into SRAM): the ROM detects the magic,
    reads the saved pattern back and verifies it against the embedded expected
    pattern + checksum.  Paints a Mode-3 report.

Drive it with the CLI to prove save -> disk -> load persistence:
  gba-cli --rom data/save_load_test.gba --frames 60 --sav sl.sav --png fresh.png
  gba-cli --rom data/save_load_test.gba --frames 60 --sav sl.sav --png reload.png
The reload run must paint RESULT: PASS (the save survived the .sav round-trip).

Build:  python3 gen_save_load_test_rom.py
Run:    gba-cli --rom data/save_load_test.gba --frames 60 [--sav sl.sav] --png out.png
"""
import sys, os
sys.path.insert(0, '/workspace/.local/lib/python3.12/site-packages')
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import keystone
from _font import build_font_table

ROM_SIZE = 0x4000
MAIN_OFF = 0x0C0
PAT_OFF  = 0x600          # 256-byte expected pattern
CHK_OFF  = 0x700          # expected checksum byte (XOR of pattern)
STR_OFF  = 0x780          # report strings (asciz)
FONT_OFF = 0x2000         # 5x7 font (665 bytes)

FB       = 0x06000000
DISPCNT  = 0x04000000
SRAM     = 0x0E000000
CARTCNT  = 0x040000F8
STATUS   = 0x02000300     # EWRAM scratch: [0]=result(0=pass,1=fail) [1]=mode(0=fresh,1=reload)

def BGR(r, g, b): return ((r & 31) << 10) | ((g & 31) << 5) | (b & 31)
WHITE = BGR(31,31,31); GREEN = BGR(0,31,0); RED = BGR(31,0,0)
GRAY  = BGR(12,12,12); BLACK = BGR(0,0,0);  YELLOW = BGR(31,31,0); CYAN = BGR(0,31,31)

# 256-byte pattern: pseudo-random but deterministic, broad value coverage.
PATTERN = bytes((i * 131 + 17) & 0xFF for i in range(256))
CHECKSUM = sum(PATTERN) & 0xFF   # additive checksum mod 256 (=0x80, meaningful)

STRINGS = [
    ("TITLE",  "SRAM SAVE/LOAD TEST"),
    ("FRESH",  "MODE: FRESH WRITE+VERIFY"),
    ("RELOAD", "MODE: RELOAD READ+VERIFY"),
    ("MEDIA",  "MEDIA: SRAM 0E000000"),
    ("PAT",    "256-BYTE PATTERN + CHECKSUM"),
    ("PASS",   "RESULT: PASS"),
    ("FAIL",   "RESULT: FAIL"),
]

KARM = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)
def asm(src, addr):
    enc, n = KARM.asm(src, addr=addr)
    if not enc:
        raise RuntimeError("asm failed @ %#x:\n%s" % (addr, src))
    return bytes(enc)

# ------------------------------------------------------------------ support
SUPPORT = r"""
video_init:
    ldr r0, =@DISPCNT@
    mov r1, #3
    strh r1, [r0]
    bx lr

fb_clear:
    ldr r1, =@FB@
    mov r2, #0
    mov r4, #38400
.Lfc:
    strh r2, [r1], #2
    subs r4, r4, #1
    bne .Lfc
    bx lr

@ put_pixel r0=x r1=y r2=color
put_pixel:
    mov r3, #480
    mul r1, r3, r1
    add r0, r0, r0
    add r0, r0, r1
    ldr r3, =@FB@
    add r0, r3, r0
    strh r2, [r0]
    bx lr

@ draw_char r0=char r1=x r2=y r3=color
draw_char:
    push {r4,r5,r6,r7,r8,r9,r10,r11,lr}
    sub r0, r0, #32
    mov r5, r1
    mov r6, r2
    mov r7, r3
    ldr r4, =@FONT@
    mov r8, r0
    mov r0, r8
    mov r9, #7
    mul r0, r9, r0
    add r4, r4, r0
    mov r10, #0
.Ldc_row:
    ldrb r11, [r4, r10]
    mov r9, #0
    mov r8, #0x10
.Ldc_col:
    mov r0, r5
    add r0, r0, r9
    mov r1, r6
    add r1, r1, r10
    mov r2, r7
    tst r11, r8
    beq .Ldc_skip
    bl put_pixel
.Ldc_skip:
    lsrs r8, r8, #1
    adds r9, r9, #1
    cmp r9, #5
    blt .Ldc_col
    adds r10, r10, #1
    cmp r10, #7
    blt .Ldc_row
    pop {r4,r5,r6,r7,r8,r9,r10,r11,pc}

@ draw_str r0=str r1=x r2=y r3=color
draw_str:
    push {r4,r5,r6,r7,lr}
    mov r4, r0
    mov r5, r1
    mov r6, r2
    mov r7, r3
.Lds:
    ldrb r0, [r4], #1
    cmp r0, #0
    beq .Lds_done
    mov r1, r5
    mov r2, r6
    mov r3, r7
    bl draw_char
    adds r5, r5, #6
    b .Lds
.Lds_done:
    pop {r4,r5,r6,r7,pc}

@ fill_box r0=x r1=y r2=color  (224 wide x 14 tall)
fill_box:
    push {r4,r5,r6,r7,r8,lr}
    mov r4, r0
    mov r5, r1
    mov r6, r2
    mov r7, #0
.Lfb_y:
    mov r8, #0
.Lfb_x:
    mov r0, r4
    add r0, r0, r8
    mov r1, r5
    add r1, r1, r7
    mov r2, r6
    bl put_pixel
    adds r8, r8, #1
    cmp r8, #224
    blt .Lfb_x
    adds r7, r7, #1
    cmp r7, #14
    blt .Lfb_y
    pop {r4,r5,r6,r7,r8,pc}
"""

# ------------------------------------------------------------------ test logic
TEST = r"""
main:
    bl video_init
    bl fb_clear
    ldr r4, =@PATTERN@
    ldr r9, =@SRAM@
    @ magic check: SRAM[0..4] == 'S','L','D','T' ?
    ldrb r0, [r9]
    cmp r0, #0x53
    bne fresh
    ldrb r0, [r9, #1]
    cmp r0, #0x4C
    bne fresh
    ldrb r0, [r9, #2]
    cmp r0, #0x44
    bne fresh
    ldrb r0, [r9, #3]
    cmp r0, #0x54
    bne fresh
    mov r8, #1
    b reload_verify

fresh:
    mov r8, #0
    @ unlock SRAM (CARTCNT bit0 = 1)
    ldr r0, =@CARTCNT@
    mov r1, #1
    strb r1, [r0]
    @ write magic "SLDT"
    mov r0, #0x53
    strb r0, [r9]
    mov r0, #0x4C
    strb r0, [r9, #1]
    mov r0, #0x44
    strb r0, [r9, #2]
    mov r0, #0x54
    strb r0, [r9, #3]
    @ write pattern: SRAM[4+i] = pattern[i]
    mov r10, #0
.Lfw:
    ldrb r0, [r4, r10]
    add r1, r9, r10
    add r1, r1, #4
    strb r0, [r1]
    adds r10, r10, #1
    cmp r10, #256
    blt .Lfw
    @ checksum = sum(pattern) mod 256 -> SRAM[260]
    mov r11, #0
    mov r10, #0
.Lfc2:
    ldrb r0, [r4, r10]
    add r11, r11, r0
    adds r10, r10, #1
    cmp r10, #256
    blt .Lfc2
    and r11, r11, #0xFF
    add r0, r9, #260
    strb r11, [r0]
    @ ---- in-run readback verify ----
    ldrb r0, [r9]
    cmp r0, #0x53
    bne fail
    ldrb r0, [r9, #1]
    cmp r0, #0x4C
    bne fail
    ldrb r0, [r9, #2]
    cmp r0, #0x44
    bne fail
    ldrb r0, [r9, #3]
    cmp r0, #0x54
    bne fail
    mov r10, #0
.Lfv:
    ldrb r0, [r4, r10]
    add r1, r9, r10
    add r1, r1, #4
    ldrb r2, [r1]
    cmp r0, r2
    bne fail
    adds r10, r10, #1
    cmp r10, #256
    blt .Lfv
    mov r11, #0
    mov r10, #0
.Lfv2:
    add r0, r9, r10
    add r0, r0, #4
    ldrb r1, [r0]
    add r11, r11, r1
    adds r10, r10, #1
    cmp r10, #256
    blt .Lfv2
    and r11, r11, #0xFF
    ldrb r2, [r9, #260]
    cmp r11, r2
    bne fail
    mov r7, #0
    b report

reload_verify:
    mov r10, #0
.Lrv:
    ldrb r0, [r4, r10]
    add r1, r9, r10
    add r1, r1, #4
    ldrb r2, [r1]
    cmp r0, r2
    bne fail
    adds r10, r10, #1
    cmp r10, #256
    blt .Lrv
    mov r11, #0
    mov r10, #0
.Lrv2:
    add r0, r9, r10
    add r0, r0, #4
    ldrb r1, [r0]
    add r11, r11, r1
    adds r10, r10, #1
    cmp r10, #256
    blt .Lrv2
    and r11, r11, #0xFF
    ldrb r2, [r9, #260]
    cmp r11, r2
    bne fail
    mov r7, #0
    b report

fail:
    mov r7, #1

report:
    ldr r0, =@STATUS@
    strb r7, [r0]
    strb r8, [r0, #1]
    bl draw_report
spin:
    b spin

@ draw_report
draw_report:
    push {r4,r5,r6,r7,r8,r9,r10,r11,lr}
    ldr r10, =@STATUS@
    ldrb r4, [r10]
    ldrb r5, [r10, #1]
    ldr r0, =@STR_TITLE@
    mov r1, #4
    mov r2, #2
    ldr r3, =@WHITE@
    bl draw_str
    cmp r5, #0
    bne .Ldr_reload
    ldr r0, =@STR_FRESH@
    b .Ldr_mode
.Ldr_reload:
    ldr r0, =@STR_RELOAD@
.Ldr_mode:
    mov r1, #4
    mov r2, #14
    ldr r3, =@YELLOW@
    bl draw_str
    ldr r0, =@STR_MEDIA@
    mov r1, #4
    mov r2, #26
    ldr r3, =@GRAY@
    bl draw_str
    ldr r0, =@STR_PAT@
    mov r1, #4
    mov r2, #38
    ldr r3, =@GRAY@
    bl draw_str
    cmp r4, #0
    bne .Ldr_fail
    mov r0, #4
    mov r1, #52
    ldr r2, =@GREEN@
    bl fill_box
    ldr r0, =@STR_PASS@
    mov r1, #10
    mov r2, #56
    ldr r3, =@BLACK@
    bl draw_str
    b .Ldr_done
.Ldr_fail:
    mov r0, #4
    mov r1, #52
    ldr r2, =@RED@
    bl fill_box
    ldr r0, =@STR_FAIL@
    mov r1, #10
    mov r2, #56
    ldr r3, =@WHITE@
    bl draw_str
.Ldr_done:
    pop {r4,r5,r6,r7,r8,r9,r10,r11,pc}
"""

def build():
    font = build_font_table()
    saddr = {}; off = STR_OFF
    for name, txt in STRINGS:
        saddr[name] = 0x08000000 + off
        off += len(txt) + 1
    str_data = b"".join(t.encode() + b"\x00" for _, t in STRINGS)

    tokens = {
        "@DISPCNT@": hex(DISPCNT), "@FB@": hex(FB), "@SRAM@": hex(SRAM),
        "@CARTCNT@": hex(CARTCNT), "@STATUS@": hex(STATUS),
        "@FONT@": hex(0x08000000 + FONT_OFF), "@PATTERN@": hex(0x08000000 + PAT_OFF),
        "@WHITE@": hex(WHITE), "@GREEN@": hex(GREEN), "@RED@": hex(RED),
        "@GRAY@": hex(GRAY), "@BLACK@": hex(BLACK), "@YELLOW@": hex(YELLOW),
        "@CYAN@": hex(CYAN),
    }
    for name in saddr:
        tokens["@STR_%s@" % name] = hex(saddr[name])

    code = "entry:\n    b main\n\n" + SUPPORT + TEST
    for k, v in tokens.items():
        code = code.replace(k, v)
    enc = asm(code, 0x08000000 + MAIN_OFF)

    rom = bytearray(ROM_SIZE)
    assert MAIN_OFF + len(enc) <= PAT_OFF, \
        "code overruns pattern (%#x > %#x)" % (MAIN_OFF + len(enc), PAT_OFF)
    rom[MAIN_OFF:MAIN_OFF + len(enc)] = enc
    # boot vector: b main  (main at MAIN_OFF)
    rom[0:4] = ((0xEA000000 | ((MAIN_OFF // 4) - 2)) & 0xFFFFFFFF).to_bytes(4, 'little')
    # cartridge header
    t = b"SAVELOADTEST"[:12]
    rom[0xA0:0xAC] = t
    rom[0xAC:0xB0] = b"AGCT"
    rom[0xB2] = 0x96
    s = sum(rom[0xA0:0xBD])
    rom[0xBD] = ((~s + 1) & 0xFF)
    # pattern + checksum
    rom[PAT_OFF:PAT_OFF + 256] = PATTERN
    rom[CHK_OFF] = CHECKSUM
    # strings
    assert STR_OFF + len(str_data) <= FONT_OFF, "strings overrun font"
    rom[STR_OFF:STR_OFF + len(str_data)] = str_data
    # font
    assert FONT_OFF + len(font) <= ROM_SIZE, "font overrun"
    rom[FONT_OFF:FONT_OFF + len(font)] = font

    chk_ok = (rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF))
    out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "data", "save_load_test.gba")
    out = os.path.normpath(out)
    with open(out, "wb") as f:
        f.write(bytes(rom))
    print("wrote %s" % out)
    print("  size=%d code=%d chk_ok=%s" % (len(rom), len(enc), chk_ok))
    print("  pattern[:8]=%s checksum=0x%02X" % (list(PATTERN[:8]), CHECKSUM))
    print("  code_end=%#x PAT_OFF=%#x STR_OFF=%#x FONT_OFF=%#x" %
          (MAIN_OFF + len(enc), PAT_OFF, STR_OFF, FONT_OFF))

if __name__ == "__main__":
    build()
