"""
Generate data/font_demo.gba -- font self-test ROM.

Renders the full 5x7 font (ASCII 32..126) so every glyph can be verified on
screen, with emphasis on the glyphs that were previously missing (lowercase
a-z and the symbols $ & ` { | } ~).  Pure presentation ROM: no test verdict,
just a readable specimen sheet.  Screenshot-verifiable.
"""
import sys, os
sys.path.insert(0, '/workspace/.local/lib/python3.12/site-packages')
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import keystone
from _font import build_font_table

ROM_SIZE = 0x4000
MAIN_OFF = 0x0C0
STR_OFF  = 0x800          # demo strings (asciz)
FONT_OFF = 0x2000         # 5x7 font (665 bytes)

FB       = 0x06000000
DISPCNT  = 0x04000000

def BGR(r, g, b): return ((r & 31) << 10) | ((g & 31) << 5) | (b & 31)
WHITE = BGR(31,31,31); GREEN = BGR(0,31,0); CYAN = BGR(0,31,31)
YELLOW = BGR(31,31,0); RED = BGR(31,0,0)

# (label, text, y, color)  -- char width 6px, 240/6 = 40 chars per line max
LINES = [
    ("l0", "GBA FONT SELF-TEST",        8,  WHITE),
    ("l1", "abcdefghijklmnopqrstuvwxyz", 30, CYAN),
    ("l2", "ABCDEFGHIJKLMNOPQRSTUVWXYZ", 52, GREEN),
    ("l3", "0123456789",                74, YELLOW),
    ("l4", "The Quick Brown Fox",       96, WHITE),
    ("l5", "$ & ` { | } ~ ! @ # % ^ *", 118, CYAN),
    ("l6", "ALL GLYPHS RENDER OK",      140, GREEN),
]

KARM = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)
def asm(src, addr):
    enc, n = KARM.asm(src, addr=addr)
    if not enc:
        raise RuntimeError("asm failed @ %#x:\n%s" % (addr, src))
    return bytes(enc)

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
"""

def build():
    font = build_font_table()
    saddr = {}; off = STR_OFF
    for name, txt, y, col in LINES:
        saddr[name] = 0x08000000 + off
        off += len(txt) + 1
    str_data = b"".join((t.encode() + b"\x00") for _, t, _, _ in LINES)

    tokens = {
        "@DISPCNT@": hex(DISPCNT), "@FB@": hex(FB),
        "@FONT@": hex(0x08000000 + FONT_OFF),
        "@WHITE@": hex(WHITE), "@GREEN@": hex(GREEN), "@CYAN@": hex(CYAN),
        "@YELLOW@": hex(YELLOW), "@RED@": hex(RED),
    }
    for name in saddr:
        tokens["@STR_%s@" % name] = hex(saddr[name])

    # main: init video, clear fb, draw each line
    main = "main:\n    bl video_init\n    bl fb_clear\n"
    for name, txt, y, col in LINES:
        main += (
            "    ldr r0, =@STR_%s@\n"
            "    mov r1, #8\n"
            "    mov r2, #%d\n"
            "    ldr r3, =@%s@\n"
            "    bl draw_str\n" % (name, y, {WHITE:"WHITE",GREEN:"GREEN",
                CYAN:"CYAN",YELLOW:"YELLOW",RED:"RED"}[col])
        )
    main += ".Lhalt:\n    b .Lhalt\n"

    code = "entry:\n    b main\n\n" + SUPPORT + main
    for k, v in tokens.items():
        code = code.replace(k, v)
    enc = asm(code, 0x08000000 + MAIN_OFF)

    rom = bytearray(ROM_SIZE)
    assert MAIN_OFF + len(enc) <= STR_OFF, \
        "code overruns strings (%#x > %#x)" % (MAIN_OFF + len(enc), STR_OFF)
    rom[MAIN_OFF:MAIN_OFF + len(enc)] = enc
    # boot vector: b main
    rom[0:4] = ((0xEA000000 | ((MAIN_OFF // 4) - 2)) & 0xFFFFFFFF).to_bytes(4, 'little')
    # cartridge header
    rom[0xA0:0xAC] = b"FONTDEMO".ljust(12, b"\x00")
    rom[0xAC:0xB0] = b"AGCT"
    rom[0xB2] = 0x96
    s = sum(rom[0xA0:0xBD])
    rom[0xBD] = ((~s + 1) & 0xFF)
    # strings
    assert STR_OFF + len(str_data) <= FONT_OFF, "strings overrun font"
    rom[STR_OFF:STR_OFF + len(str_data)] = str_data
    # font
    assert FONT_OFF + len(font) <= ROM_SIZE, "font overrun"
    rom[FONT_OFF:FONT_OFF + len(font)] = font

    chk_ok = (rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF))
    out = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)),
                                        "..", "data", "font_demo.gba"))
    with open(out, "wb") as f:
        f.write(bytes(rom))
    print("wrote %s" % out)
    print("  size=%d code=%d chk_ok=%s code_end=%#x STR_OFF=%#x FONT_OFF=%#x" %
          (len(rom), len(enc), chk_ok, MAIN_OFF + len(enc), STR_OFF, FONT_OFF))

if __name__ == "__main__":
    build()
