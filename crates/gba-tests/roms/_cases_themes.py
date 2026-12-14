"""Thematic split of the opcode test cases.

Each theme becomes its own bootable ROM so the report stays readable and
a regression in one instruction class is isolated from the others. Cases
are filtered (and group indices remapped) from the aggregate _cases.py.
"""
from _cases import CASES, GROUPS, G

# (rom_filename, report_title, cart_title(<=12B), [group names in report order])
THEMES = [
    ("opcode_arm_dp.gba",   "ARM DATA PROC",  "OPARM-DP",  ["ARM-LOGIC","ARM-ARITH"]),
    ("opcode_arm_adv.gba",  "ARM ADVANCED",   "OPARM-ADV", ["ARM-SHIFT","ARM-MUL"]),
    ("opcode_arm_mem.gba",  "ARM MEM+SYS",    "OPARM-MEM", ["ARM-MEM","ARM-BR","ARM-SYS"]),
    ("opcode_thumb.gba",    "THUMB ALL",      "OPRTHUMB",  ["TH-DP","TH-MEM","TH-BR","TH-SYS"]),
]

def theme_cases(group_names):
    """Return (cases, local_groups) for a theme: cases filtered by group,
    group indices remapped to the theme-local GROUPS list."""
    local_groups = list(group_names)
    lidx = {g:i for i,g in enumerate(local_groups)}
    out = []
    for c in CASES:
        gname = GROUPS[c[0]]          # c[0] is an index into the global GROUPS
        if gname in lidx:
            out.append((lidx[gname], c[1], c[2], c[3], c[4], c[5]))
    return out, local_groups
