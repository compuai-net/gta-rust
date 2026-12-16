import sys, os, json
sys.path.insert(0, os.getcwd())
from _cases import CASES, GROUPS, SCRATCH

SCR = hex(SCRATCH)
# group_idx: ARM-LOGIC=0, ARM-ARITH=1, ARM-SHIFT=2, ARM-SYS=6
ADD = [
 (0,"bic_reg","ARM","cmp",
  f"ldr r2, =0x12345678\nldr r3, =0x0000FFFF\nbic r0, r2, r3", 0x12340000),
 (1,"rsb_imm","ARM","cmp",
  "mov r2, #0x100\nrsb r0, r2, #0x50", (0-0x100+0x50)&0xFFFFFFFF),
 (1,"cmn_n1","ARM","flag",
  "ldr r2, =0x40000000\nmov r3, #0x40000000\ncmn r2, r3", ("n",1)),
 (2,"ror_reg","ARM","cmp",
  "ldr r2, =0x0000000F\nldr r3, =0x00000004\nror r0, r2, r3", 0xF0000000),
 (6,"mrs","ARM","cmp",
  "mrs r0, CPSR\nand r0, r0, #0x1F", 0x10),
]
existing = {c[1] for c in CASES}
add = [c for c in ADD if c[1] not in existing]
CASES.extend(add)
print('added', len(add), '->', [c[1] for c in add], 'total', len(CASES))

# Erweitertes ROM bauen (alle Gruppen, wie opcode_arm_* aber komplett)
from _lib import build_rom
from _cases_themes import THEMES
# nimm alle Gruppennamen
all_groups = GROUPS
rom, slen, cend = build_rom(CASES, all_groups, "ARM+THUMB ALL", "OPALL", )
out = os.path.join("..","data","opcode_all.gba")
open(out,"wb").write(rom)
chk = rom[0xBD] == ((~sum(rom[0xA0:0xBD]) + 1) & 0xFF)
print(f"opcode_all.gba: {len(CASES)} cases, {len(all_groups)} groups, support={slen}B cells_end={cend:#x} checksum_ok={chk}")
