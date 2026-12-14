#!/usr/bin/env python3
"""Generate data/opcode_test.gba -- self-checking GBA opcode test ROM (ARMv4T).

Bootable BIOS-less (gta-rust native bridge). Mode-3 (240x160) report rendered
at runtime with an embedded 5x7 font. Each test is a code cell returning
r0=0 (PASS) / r0=1 (FAIL) via `bx r12`; the runner aggregates a traffic-light
status per group + a final verdict.

Build:  python3 gen_opcode_test_rom.py
Run:    gba-cli --rom data/opcode_test.gba --frames 120 --png out.png
"""
import sys, os
sys.path.insert(0, '/workspace/.local/lib/python3.12/site-packages')
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import keystone
from _font import build_font_table
from _cases import CASES, GROUPS

ROM_SIZE = 0x8000
MAIN_OFF = 0x0C0
FONT_OFF = 0x6000
CTAB_OFF = 0x6400
GTAB_OFF = 0x6C00
NAME_OFF = 0x7000
STATE    = 0x02000300
FB       = 0x06000000
DISPCNT  = 0x04000000
def BGR(r,g,b): return ((r&31)<<10)|((g&31)<<5)|(b&31)
WHITE=BGR(31,31,31); GREEN=BGR(0,31,0); RED=BGR(31,0,0)
GRAY=BGR(12,12,12); BLACK=BGR(0,0,0); YELLOW=BGR(31,31,0); CYAN=BGR(0,31,31)
NUM_CASES = len(CASES); NUM_GROUPS = len(GROUPS)
import os as _os
_mc = _os.environ.get('OPCODE_MAXCASES')
if _mc: NUM_CASES = min(NUM_CASES, int(_mc))
KARM = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_ARM)
KTHB = keystone.Ks(keystone.KS_ARCH_ARM, keystone.KS_MODE_THUMB)
def asm(src, state, addr):
    enc,n = (KARM if state=="ARM" else KTHB).asm(src, addr=addr)
    if not enc: raise RuntimeError(f"{state} asm failed @ {addr:#x}:\n{src}")
    return bytes(enc)

FLAGFAIL = {("z",1):"bne",("z",0):"beq",("c",1):"bcc",("c",0):"bcs",
            ("n",1):"bpl",("n",0):"bmi",("v",1):"bvc",("v",0):"bvs"}
def tail(state, mode, idx, flag):
    if mode=="cmp":
        if state=="ARM":
            return "cmp r0, r1\nmoveq r0, #0\nmovne r0, #1\nbx r12"
        return (f"cmp r0, r1\nbne .Lf{idx}\nmovs r0, #0\nb .Ld{idx}\n"
                f".Lf{idx}:\nmovs r0, #1\n.Ld{idx}:\nbx r12")
    if mode=="flag":
        cf=FLAGFAIL[flag]; mv="mov" if state=="ARM" else "movs"
        return (f"{cf} .Lf{idx}\n{mv} r0, #0\nb .Ld{idx}\n"
                f".Lf{idx}:\n{mv} r0, #1\n.Ld{idx}:\nbx r12")
    return "bx r12"

def cell_src(case, idx):
    g,name,state,mode,body,exp = case
    if mode=="cmp":
        body = body + f"\nldr r1, ={exp:#x}"
    return body + "\n" + tail(state, mode, idx, exp if mode=="flag" else None)

# ------------------------------------------------------------------ support code
SUPPORT_T = r"""
entry:
    b main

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

@ put_pixel r0=x r1=y r2=color (clobbers r0-r3)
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

@ render_report
render_report:
    push {r4,r5,r6,r7,r8,r9,r10,r11,lr}
    bl fb_clear
    ldr r0, =rpt_hdr
    mov r1, #4
    mov r2, #2
    ldr r3, =@WHITE@
    bl draw_str
    ldr r10, =@STATE@
    ldr r9, [r10, #0x40]
    mov r4, #0
.Lrg:
    cmp r4, r9
    bge .Lrg_done
    mov r8, r4
    lsl r8, r8, #3
    add r8, r8, r4
    add r8, r8, #14
    ldr r7, =@GTAB@
    ldr r0, [r7, r4, lsl #2]
    mov r1, #4
    mov r2, r8
    ldr r3, =@WHITE@
    bl draw_str
    ldr r10, =@STATE@
    add r10, r10, #0x30
    ldrb r5, [r10, r4]
    cmp r5, #2
    bne .Lrg_nf
    ldr r0, =rpt_fail
    ldr r3, =@RED@
    b .Lrg_ds
.Lrg_nf:
    cmp r5, #1
    bne .Lrg_dh
    ldr r0, =rpt_ok
    ldr r3, =@GREEN@
    b .Lrg_ds
.Lrg_dh:
    ldr r0, =rpt_dash
    ldr r3, =@GRAY@
.Lrg_ds:
    mov r1, #150
    mov r2, r8
    bl draw_str
    adds r4, r4, #1
    b .Lrg
.Lrg_done:
    ldr r10, =@STATE@
    ldr r6, [r10, #0x14]
    ldr r9, [r10, #0x40]
    mov r8, r9
    lsl r8, r8, #3
    add r8, r8, r9
    add r8, r8, #20
    cmp r6, #0
    bne .Lrv_fail
    ldr r0, =rpt_pass
    ldr r3, =@GREEN@
    mov r1, #4
    mov r2, r8
    bl draw_str
    b .Lrv_done
.Lrv_fail:
    ldr r0, =rpt_failv
    ldr r3, =@RED@
    mov r1, #4
    mov r2, r8
    bl draw_str
.Lrv_done:
    @ ---- per-case strip (y=155): green=pass red=fail gray=not-run ----
    ldr r10, =@STATE@
    ldr r5, [r10]
    add r10, r10, #0x100
    mov r4, #0
.Lps:
    cmp r4, r5
    bge .Lps_done
    ldrb r6, [r10, r4]
    cmp r6, #0
    bne .Lps_np
    ldr r2, =@GREEN@
    b .Lps_dr
.Lps_np:
    cmp r6, #1
    bne .Lps_gr
    ldr r2, =@RED@
    b .Lps_dr
.Lps_gr:
    ldr r2, =@GRAY@
.Lps_dr:
    mov r0, r4
    lsl r0, r0, #1
    add r0, r0, r4
    add r0, r0, #4
    mov r1, #155
    bl put_pixel
    adds r4, r4, #1
    b .Lps
.Lps_done:
    pop {r4,r5,r6,r7,r8,r9,r10,r11,pc}

main:
    bl video_init
    bl fb_clear
    ldr r0, =@STATE@
    ldr r1, =@NCASES@
    str r1, [r0]
    ldr r1, =@CTAB@
    str r1, [r0, #4]
    mov r1, #0
    str r1, [r0, #8]
    str r1, [r0, #0x14]
    ldr r1, =@NGROUPS@
    str r1, [r0, #0x40]
    ldr r2, =@STATE@
    add r2, r2, #0x30
    mov r3, #0
    mov r4, #16
.Lmclr:
    strb r3, [r2], #1
    subs r4, r4, #1
    bne .Lmclr
    @ clear per-case results (STATE+0x100, 64B) to 0xFF
    ldr r2, =@STATE@
    add r2, r2, #0x100
    mov r3, #0xFF
    mov r4, #64
.Lmclr2:
    strb r3, [r2], #1
    subs r4, r4, #1
    bne .Lmclr2
.Lmloop:
    ldr r1, =@STATE@
    ldr r2, [r1, #8]
    ldr r3, [r1]
    cmp r2, r3
    bge .Lmdone
    ldr r4, [r1, #4]
    mov r5, r2
    lsl r5, r5, #4
    add r4, r4, r5
    ldr r6, [r4]
    ldr r7, [r4, #4]
    ldr r9, [r4, #12]
    ldr r10, =@STATE@
    str r7, [r10, #0x0C]
    ldr r12, =.Lret
    cmp r9, #0
    bne .Lmthumb
    bx r6
.Lmthumb:
    orrs r6, r6, #1
    bx r6
.Lret:
    ldr r10, =@STATE@
    ldr r7, [r10, #0x0C]
    ldr r3, [r10, #8]
    add r11, r10, #0x100
    strb r0, [r11, r3]
    cmp r0, #0
    beq .Lmpass
    ldr r3, [r10, #0x14]
    adds r3, r3, #1
    str r3, [r10, #0x14]
.Lmpass:
    ldr r1, =@STATE@
    add r1, r1, #0x30
    ldrb r2, [r1, r7]
    cmp r2, #2
    beq .Lmstat
    cmp r0, #1
    bne .LMmayb
    mov r3, #2
    strb r3, [r1, r7]
    b .Lmstat
.LMmayb:
    cmp r2, #0
    bne .Lmstat
    mov r3, #1
    strb r3, [r1, r7]
.Lmstat:
    ldr r10, =@STATE@
    ldr r3, [r10, #8]
    adds r3, r3, #1
    str r3, [r10, #8]
    b .Lmloop
.Lmdone:
    bl render_report
.Lmspin:
    b .Lmspin

rpt_hdr:   .asciz "GBA OPCODE TEST"
rpt_ok:    .asciz "OK"
rpt_fail:  .asciz "FAIL"
rpt_dash:  .asciz "--"
rpt_pass:  .asciz "ALL PASS"
rpt_failv: .asciz "FAILED"
"""

def build_support():
    s = SUPPORT_T
    for k,v in {"@DISPCNT@":f"{DISPCNT:#x}","@FB@":f"{FB:#x}","@FONT@":f"{0x08000000+FONT_OFF:#x}",
                "@CTAB@":f"{0x08000000+CTAB_OFF:#x}","@GTAB@":f"{0x08000000+GTAB_OFF:#x}",
                "@STATE@":f"{STATE:#x}","@NCASES@":f"{NUM_CASES}","@NGROUPS@":f"{NUM_GROUPS}",
                "@WHITE@":f"{WHITE:#x}","@GREEN@":f"{GREEN:#x}","@RED@":f"{RED:#x}",
                "@GRAY@":f"{GRAY:#x}","@CYAN@":f"{CYAN:#x}","@YELLOW@":f"{YELLOW:#x}"}.items():
        s = s.replace(k, v)
    return asm(s, "ARM", 0x08000000 + MAIN_OFF)

def align4(n): return (n + 3) & ~3

def build():
    font = build_font_table()
    sup  = build_support()
    # assemble cells at dummy base (relocatable: PC-rel refs preserved)
    cell_bytes = []
    for i,c in enumerate(CASES):
        cell_bytes.append(asm(cell_src(c, i), c[2], 0x08000000))
    # layout
    cell_start = align4(MAIN_OFF + len(sup))
    cell_addr = []
    off = cell_start
    for b in cell_bytes:
        cell_addr.append(0x08000000 + off)
        off = align4(off + len(b))
    cells_end = off
    assert cells_end <= FONT_OFF, f"cells overrun font ({cells_end:#x} > {FONT_OFF:#x})"
    # name strings (group + case) in NAME region
    name_addrs = {}
    noff = NAME_OFF
    group_name_addr = {}
    for gname in GROUPS:
        group_name_addr[gname] = 0x08000000 + noff
        noff += len(gname) + 1
    case_name_addr = []
    for c in CASES:
        case_name_addr.append(0x08000000 + noff)
        noff += len(c[1]) + 1
    assert noff <= ROM_SIZE, "name strings overrun ROM"
    # build ROM
    rom = bytearray(ROM_SIZE)
    rom[MAIN_OFF:MAIN_OFF+len(sup)] = sup
    for i,b in enumerate(cell_bytes):
        a = cell_addr[i] - 0x08000000
        rom[a:a+len(b)] = b
    rom[FONT_OFF:FONT_OFF+len(font)] = font
    # CTAB: [code, group_idx, name_addr, mode]
    # CTAB 4th field = is_thumb (0=ARM,1=Thumb) for the bx-dispatch; the
    # cmp/flag/raw verdict logic is baked into each cell tail, so the
    # runner never needs the mode itself.
    gidx = {g:i for i,g in enumerate(GROUPS)}
    for i,c in enumerate(CASES):
        e = CTAB_OFF + i*16
        rom[e:e+4]       = cell_addr[i].to_bytes(4,'little')
        rom[e+4:e+8]     = c[0].to_bytes(4,'little')
        rom[e+8:e+12]    = case_name_addr[i].to_bytes(4,'little')
        rom[e+12:e+16]   = (1 if c[2]=="THUMB" else 0).to_bytes(4,'little')
    # GTAB: group name addresses
    for gi,gname in enumerate(GROUPS):
        e = GTAB_OFF + gi*4
        rom[e:e+4] = group_name_addr[gname].to_bytes(4,'little')
    # name strings
    noff = NAME_OFF
    for gname in GROUPS:
        rom[noff:noff+len(gname)] = gname.encode(); noff += len(gname)+1
    for c in CASES:
        nm = c[1].encode(); rom[noff:noff+len(nm)] = nm; noff += len(nm)+1
    # boot branch + header
    rom[0x00:0x04] = (0xEA000000 | ((MAIN_OFF//4)-2)).to_bytes(4,'little')
    rom[0xA0:0xAC] = b"GBAOPCODE".ljust(12, b"\x00")
    rom[0xAC:0xB0] = b"AGBT"
    rom[0xB2] = 0x96
    rom[0xBD] = ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)
    return bytes(rom), len(sup), cells_end

if __name__ == "__main__":
    out = "/workspace/gta-rust/crates/gba-tests/data/opcode_test.gba"
    rom, slen, cend = build()
    with open(out, "wb") as f: f.write(rom)
    chk = rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)
    print(f"gen_opcode: wrote {out} size={len(rom)} support={slen}B cells_end={cend:#x} checksum_ok={chk}")
