"""Test-case definitions for the opcode-test ROM. Each case is a code cell.
Expected values are computed by spec-correct Python oracles (independent of
gta-rust), so the ROM tests gta-rust against ground truth, not itself."""

def m32(v): return v & 0xFFFFFFFF
def s32(v):
    v &= 0xFFFFFFFF
    return v - 0x100000000 if v >= 0x80000000 else v

# Groups (order = report order)
GROUPS = ["ARM-LOGIC","ARM-ARITH","ARM-SHIFT","ARM-MUL","ARM-MEM","ARM-BR",
          "ARM-SYS","TH-DP","TH-MEM","TH-BR","TH-SYS"]
G = {name:i for i,name in enumerate(GROUPS)}

SCRATCH = 0x02000600   # EWRAM scratch for memory tests (away from STATE/stack)

# case = (group, name, state, mode, body, expected_or_flag)
#   mode 'cmp' : body leaves result in r0; generator appends 'ldr r1,=exp' + cmp tail
#   mode 'flag': body sets CPU flags; tail branches on flag==expect  (expect=(flagname,val))
#   mode 'raw' : body leaves r0=0/1 itself; tail = bx r12
CASES = [
# ---- ARM-LOGIC ----
(G["ARM-LOGIC"],"and_imm","ARM","cmp",
 "ldr r2, =0x12345678\nand r0, r2, #0xFF", m32(0x12345678 & 0xFF)),
(G["ARM-LOGIC"],"and_reg","ARM","cmp",
 "ldr r2, =0xF0F0F0F0\nldr r3, =0x0FF00FF0\nand r0, r2, r3", m32(0xF0F0F0F0 & 0x0FF00FF0)),
(G["ARM-LOGIC"],"eor_imm","ARM","cmp",
 "ldr r2, =0xAAAAAAAA\neor r0, r2, #0xFF", m32(0xAAAAAAAA ^ 0xFF)),
(G["ARM-LOGIC"],"orr_imm","ARM","cmp",
 "mov r2, #0x100\norr r0, r2, #0xFF", m32(0x100 | 0xFF)),
(G["ARM-LOGIC"],"bic","ARM","cmp",
 "ldr r2, =0x12345678\nbic r0, r2, #0xFF", m32(0x12345678 & ~0xFF)),
(G["ARM-LOGIC"],"mov_reg","ARM","cmp",
 "ldr r2, =0xABCD1234\nmov r0, r2", m32(0xABCD1234)),
(G["ARM-LOGIC"],"mvn","ARM","cmp",
 "ldr r2, =0x0000FFFF\nmvn r0, r2", m32(~0x0000FFFF)),
# ---- ARM-ARITH ----
(G["ARM-ARITH"],"add_reg","ARM","cmp",
 "ldr r2, =0x123\nldr r3, =0x456\nadd r0, r2, r3", m32(0x123+0x456)),
(G["ARM-ARITH"],"add_imm","ARM","cmp",
 "mov r2, #0x100\nadd r0, r2, #0x200", m32(0x100+0x200)),
(G["ARM-ARITH"],"sub","ARM","cmp",
 "mov r2, #0x500\nldr r3, =0x123\nsub r0, r2, r3", m32(0x500-0x123)),
(G["ARM-ARITH"],"rsb","ARM","cmp",
 "mov r2, #0x100\nmov r3, #0x400\nrsb r0, r2, r3", m32(0x400-0x100)),
(G["ARM-ARITH"],"adc_c1","ARM","cmp",
 "mov r2, #0x100\nmov r3, #0x200\nmov r5, #5\ncmp r5, #3\nadc r0, r2, r3", m32(0x100+0x200+1)),
(G["ARM-ARITH"],"sbc_c1","ARM","cmp",
 "mov r2, #0x400\nmov r3, #0x100\nmov r5, #3\ncmp r5, #1\nsbc r0, r2, r3", m32(0x400-0x100)),
(G["ARM-ARITH"],"cmp_z1","ARM","flag",
 "mov r2, #0x55\nmov r3, #0x55\ncmp r2, r3", ("z",1)),
(G["ARM-ARITH"],"cmp_z0","ARM","flag",
 "mov r2, #5\ncmp r2, #3", ("z",0)),
(G["ARM-ARITH"],"cmp_c1","ARM","flag",
 "mov r2, #5\ncmp r2, #3", ("c",1)),
(G["ARM-ARITH"],"cmp_n1","ARM","flag",
 "ldr r2, =0x80000000\ncmp r2, #0", ("n",1)),
(G["ARM-ARITH"],"teq","ARM","flag",
 "ldr r2, =0xFF00\nldr r3, =0x0FF0\nteq r2, r3", ("z",0)),
(G["ARM-ARITH"],"tst","ARM","flag",
 "mov r2, #0xF0\ntst r2, #0x0F", ("z",1)),
# ---- ARM-SHIFT ----
(G["ARM-SHIFT"],"lsl_imm","ARM","cmp",
 "ldr r2, =0x1234\nmov r0, r2, lsl #4", m32(0x1234<<4)),
(G["ARM-SHIFT"],"lsr_imm","ARM","cmp",
 "ldr r2, =0x1234\nmov r0, r2, lsr #4", m32(0x1234>>4)),
(G["ARM-SHIFT"],"asr_neg","ARM","cmp",
 "ldr r2, =0x80000000\nmov r0, r2, asr #4", m32(s32(0x80000000)>>4)),
(G["ARM-SHIFT"],"asr_pos","ARM","cmp",
 "mov r2, #0x1000\nmov r0, r2, asr #4", m32(0x1000>>4)),
(G["ARM-SHIFT"],"ror_imm","ARM","cmp",
 "ldr r2, =0x12345678\nmov r0, r2, ror #4", m32((0x12345678>>4)|(0x12345678<<28))),
# ---- ARM-MUL ----
(G["ARM-MUL"],"mul","ARM","cmp",
 "mov r2, #7\nmov r3, #8\nmul r0, r2, r3", m32(7*8)),
(G["ARM-MUL"],"mla","ARM","cmp",
 "mov r2, #7\nmov r3, #8\nmov r4, #10\nmla r0, r2, r3, r4", m32(7*8+10)),
(G["ARM-MUL"],"umull_lo","ARM","cmp",
 "mov r2, #0x100\nmov r3, #0x100\nmov r5, #0\numull r0, r5, r2, r3", m32(0x100*0x100)),
(G["ARM-MUL"],"smull_lo","ARM","cmp",
 "ldr r2, =0xFFFFFFFE\nmov r3, #3\nmov r5, #0\nsmull r0, r5, r2, r3", m32(s32(0xFFFFFFFE)*3)),
# ---- ARM-MEM ----
(G["ARM-MEM"],"str_ldr_w","ARM","cmp",
 f"ldr r2, =0xDEADBEEF\nldr r3, ={SCRATCH:#x}\nstr r2, [r3]\nldr r0, [r3]", m32(0xDEADBEEF)),
(G["ARM-MEM"],"strb_ldrb","ARM","cmp",
 f"mov r2, #0xAB\nldr r3, ={SCRATCH+4:#x}\nstrb r2, [r3]\nldrb r0, [r3]", m32(0xAB)),
(G["ARM-MEM"],"strh_ldrh","ARM","cmp",
 f"mov r2, #0x34\nldr r3, ={SCRATCH+8:#x}\nstrh r2, [r3]\nldrh r0, [r3]", m32(0x34)),
(G["ARM-MEM"],"reg_offset","ARM","cmp",
 f"ldr r2, =0x55667788\nldr r3, ={SCRATCH+0x20:#x}\nmov r4, #4\nstr r2, [r3, r4]\nldr r0, [r3, r4]", m32(0x55667788)),
(G["ARM-MEM"],"pre_index","ARM","cmp",
 f"ldr r3, ={SCRATCH+0x40:#x}\nmov r2, #0x77\nstr r2, [r3, #8]!\nldr r0, [r3]", m32(0x77)),
# ---- ARM-BR ----
(G["ARM-BR"],"b_uncond","ARM","raw",
 "b .Lok\nmov r0, #1\nb .Ld\n.Lok: mov r0, #0\n.Ld:", None),
(G["ARM-BR"],"beq_taken","ARM","raw",
 "mov r2, #5\ncmp r2, #5\nbeq .Lok\nmov r0, #1\nb .Ld\n.Lok: mov r0, #0\n.Ld:", None),
(G["ARM-BR"],"bl_call","ARM","raw",
 "bl .Lstub\nb .Ld\n.Lstub: mov r0, #0\nbx lr\n.Ld:", None),
# ---- ARM-SYS ----
(G["ARM-SYS"],"nop","ARM","raw",
 "nop\nmov r0, #0", None),
(G["ARM-SYS"],"mrs_msr","ARM","raw",
 "mrs r0, cpsr\nmsr cpsr, r0\nmrs r1, cpsr\ncmp r0, r1\nmoveq r0, #0\nmovne r0, #1", None),
(G["ARM-SYS"],"swi_div","ARM","raw",
 "mov r0, #100\nmov r1, #7\nswi #0x060000\nmov r2, #14\ncmp r0, r2\nbne .Lf\nmov r2, #2\ncmp r1, r2\nbne .Lf\nmov r0, #0\nb .Ld\n.Lf: mov r0, #1\n.Ld:", None),
# ---- TH-DP ----
(G["TH-DP"],"movs","THUMB","cmp",
 "movs r2, #0x12\nmovs r0, r2", m32(0x12)),
(G["TH-DP"],"adds_imm","THUMB","cmp",
 "movs r2, #0x50\nadds r0, r2, #5", m32(0x50+5)),
(G["TH-DP"],"subs_imm","THUMB","cmp",
 "movs r2, #0x50\nsubs r0, r2, #5", m32(0x50-5)),
(G["TH-DP"],"ands","THUMB","cmp",
 "movs r0, #0xF0\nmovs r3, #0x3C\nands r0, r3", m32(0xF0 & 0x3C)),
(G["TH-DP"],"eors","THUMB","cmp",
 "movs r0, #0xFF\nmovs r3, #0x0F\neors r0, r3", m32(0xFF ^ 0x0F)),
(G["TH-DP"],"orrs","THUMB","cmp",
 "movs r0, #0xF0\nmovs r3, #0x0F\norrs r0, r3", m32(0xF0 | 0x0F)),
(G["TH-DP"],"bics","THUMB","cmp",
 "movs r0, #0xFF\nmovs r3, #0x0F\nbics r0, r3", m32(0xFF & ~0x0F)),
(G["TH-DP"],"mvns","THUMB","cmp",
 "movs r3, #0x34\nmvns r0, r3", m32(~0x34)),
(G["TH-DP"],"lsls_imm","THUMB","cmp",
 "movs r0, #0x12\nlsls r0, #4", m32(0x12<<4)),
(G["TH-DP"],"lsrs_imm","THUMB","cmp",
 "movs r0, #0x12\nlsrs r0, #4", m32(0x12>>4)),
(G["TH-DP"],"asrs_neg","THUMB","cmp",
 "ldr r0, =0x80000000\nasrs r0, #4", m32(s32(0x80000000)>>4)),
(G["TH-DP"],"negs","THUMB","cmp",
 "movs r3, #5\nnegs r0, r3", m32(-5)),
(G["TH-DP"],"tst_flag","THUMB","flag",
 "movs r0, #0xF0\nmovs r3, #0x0F\ntst r0, r3", ("z",1)),
(G["TH-DP"],"cmp_flag","THUMB","flag",
 "movs r0, #5\ncmp r0, #5", ("z",1)),
# ---- TH-MEM ----
(G["TH-MEM"],"str_ldr_w","THUMB","cmp",
 f"ldr r2, =0xCAFEBABE\nldr r3, ={SCRATCH+0x100:#x}\nstr r2, [r3]\nldr r0, [r3]", m32(0xCAFEBABE)),
(G["TH-MEM"],"strb_ldrb","THUMB","cmp",
 f"movs r2, #0x5A\nldr r3, ={SCRATCH+0x104:#x}\nstrb r2, [r3]\nldrb r0, [r3]", m32(0x5A)),
(G["TH-MEM"],"strh_ldrh","THUMB","cmp",
 f"movs r2, #0x77\nldr r3, ={SCRATCH+0x108:#x}\nstrh r2, [r3]\nldrh r0, [r3]", m32(0x77)),
(G["TH-MEM"],"reg_offset","THUMB","cmp",
 f"ldr r2, =0x12345678\nldr r3, ={SCRATCH+0x120:#x}\nmovs r4, #4\nstr r2, [r3, r4]\nldr r0, [r3, r4]", m32(0x12345678)),
# ---- TH-BR ----
(G["TH-BR"],"b_uncond","THUMB","raw",
 "b .Lok\nmovs r0, #1\nb .Ld\n.Lok: movs r0, #0\n.Ld:", None),
(G["TH-BR"],"beq_taken","THUMB","raw",
 "movs r0, #5\ncmp r0, #5\nbeq .Lok\nmovs r0, #1\nb .Ld\n.Lok: movs r0, #0\n.Ld:", None),
(G["TH-BR"],"bl_call","THUMB","raw",
 "bl .Lstub\nb .Ld\n.Lstub: movs r0, #0\nbx lr\n.Ld:", None),
(G["TH-BR"],"push_pop","THUMB","raw",
 "movs r4, #0x42\npush {r4}\nmovs r4, #0\npop {r4}\nmovs r0, #1\ncmp r4, #0x42\nbne .Lf\nmovs r0, #0\n.Lf:", None),
# ---- TH-SYS ----
(G["TH-SYS"],"nop","THUMB","raw",
 "nop\nmovs r0, #0", None),
(G["TH-SYS"],"swi_div","THUMB","raw",
 "movs r0, #100\nmovs r1, #7\nswi #6\nmovs r2, #14\ncmp r0, r2\nbne .Lf\nmovs r2, #2\ncmp r1, r2\nbne .Lf\nmovs r0, #0\nb .Ld\n.Lf: movs r0, #1\n.Ld:", None),
# ---- ARM-ARITH extension (CMN: flags from Rn + operand2) ----
(G["ARM-ARITH"],"cmn_z0","ARM","flag",
 "mov r2, #0x100\nmov r3, #0x100\ncmn r2, r3", ("z",0)),
(G["ARM-ARITH"],"cmn_carry","ARM","flag",
 "ldr r2, =0x80000000\nldr r3, =0x80000000\ncmn r2, r3", ("c",1)),
# ---- ARM-MUL extension (64-bit unsigned/signed accumulate) ----
(G["ARM-MUL"],"umlal","ARM","raw",
 "ldr r2, =0xFFFFFFFF\nldr r3, =0xFFFFFFFF\nmov r4, #0\nmov r5, #0\n"
 "umlal r4, r5, r2, r3\nmov r0, #1\n"
 "ldr r6, =1\ncmp r4, r6\nbne .Lf\n"
 "ldr r6, =0xFFFFFFFE\ncmp r5, r6\nbne .Lf\n"
 "mov r0, #0\n.Lf:", None),
(G["ARM-MUL"],"smlal","ARM","raw",
 "ldr r2, =0xFFFFFFFF\nldr r3, =0xFFFFFFFF\nmov r4, #0\nmov r5, #0\n"
 "smlal r4, r5, r2, r3\nmov r0, #1\n"
 "ldr r6, =1\ncmp r4, r6\nbne .Lf\n"
 "mov r6, #0\ncmp r5, r6\nbne .Lf\n"
 "mov r0, #0\n.Lf:", None),
# ---- ARM-MEM extension (block transfer, swap, signed byte/halfword) ----
(G["ARM-MEM"],"ldm_ia","ARM","cmp",
 f"ldr r3, ={SCRATCH+0x60:#x}\nldr r2, =0xDEADBEEF\nstr r2, [r3]\n"
 f"ldr r2, =0x12345678\nstr r2, [r3, #4]\nldmia r3, {{r4, r5}}\nmov r0, r4",
 m32(0xDEADBEEF)),
(G["ARM-MEM"],"stm_ia","ARM","cmp",
 f"ldr r2, =0xAAAAAAAA\nldr r3, =0x55555555\nldr r4, ={SCRATCH+0x68:#x}\n"
 f"stmia r4!, {{r2, r3}}\nldr r5, ={SCRATCH+0x68:#x}\nldr r0, [r5]",
 m32(0xAAAAAAAA)),
# STMDB/LDMDB gold derived from mGBA src/gba/memory.c (GBAStoreMultiple/GBALoadMultiple,
# hardware-validated): the register list maps ascending reg# -> ascending address
# (LOWEST register at LOWEST address) in EVERY direction; the DB block starts at
# Rn - 4*n and the writeback value is Rn - 4*n.
(G["ARM-MEM"],"stm_db","ARM","cmp",
 f"ldr r3, ={SCRATCH+0x90:#x}\nldr r2, =0xAAAAAAAA\nldr r4, =0x55555555\n"
 f"stmdb r3!, {{r2, r4}}\nldr r0, [r3]",
 m32(0xAAAAAAAA)),
(G["ARM-MEM"],"ldm_db","ARM","cmp",
 f"ldr r3, ={SCRATCH+0x90:#x}\n"
 f"ldr r5, ={SCRATCH+0x8C:#x}\nldr r6, =0xAAAAAAAA\nstr r6, [r5]\n"
 f"ldr r5, ={SCRATCH+0x88:#x}\nldr r6, =0x55555555\nstr r6, [r5]\n"
 f"ldmdb r3, {{r2, r4}}\nmov r0, r2",
 m32(0x55555555)),
(G["ARM-MEM"],"swp","ARM","cmp",
 f"ldr r3, ={SCRATCH+0x70:#x}\nldr r2, =0x11111111\nstr r2, [r3]\n"
 f"ldr r2, =0x22222222\nswp r4, r2, [r3]\nldr r0, [r3]",
 m32(0x22222222)),
(G["ARM-MEM"],"swpb","ARM","cmp",
 f"ldr r3, ={SCRATCH+0x74:#x}\nmov r2, #0xAB\nstrb r2, [r3]\n"
 f"mov r2, #0x77\nswpb r4, r2, [r3]\nldrb r0, [r3]",
 m32(0x77)),
(G["ARM-MEM"],"ldrsb","ARM","cmp",
 f"ldr r3, ={SCRATCH+0x78:#x}\nmov r2, #0x80\nstrb r2, [r3]\nldrsb r0, [r3]",
 m32(0xFFFFFF80)),
(G["ARM-MEM"],"ldrsh","ARM","cmp",
 f"ldr r3, ={SCRATCH+0x7C:#x}\nmov r2, #0x8000\nstrh r2, [r3]\nldrsh r0, [r3]",
 m32(0xFFFF8000)),
# ---- ARM-BR extension (unsigned/signed cond branches, BLX register) ----
(G["ARM-BR"],"bhi_taken","ARM","raw",
 "mov r2, #5\ncmp r2, #3\nbhi .Lok\nmov r0, #1\nb .Ld\n.Lok: mov r0, #0\n.Ld:", None),
(G["ARM-BR"],"blo_taken","ARM","raw",
 "mov r2, #3\ncmp r2, #5\nblo .Lok\nmov r0, #1\nb .Ld\n.Lok: mov r0, #0\n.Ld:", None),
(G["ARM-BR"],"bge_taken","ARM","raw",
 "mov r2, #5\nmov r3, #3\ncmp r2, r3\nbge .Lok\nmov r0, #1\nb .Ld\n.Lok: mov r0, #0\n.Ld:", None),
(G["ARM-BR"],"blx_reg","ARM","raw",
 "mov r0, #1\nadd r5, pc, #4\nblx r5\nb .Ld\n.Lstub: mov r0, #0\nbx lr\n.Ld:", None),
# ---- TH-MEM extension (SP-relative LDR/STR, generic STMIA) ----
(G["TH-MEM"],"sp_rel","THUMB","cmp",
 "movs r2, #0x5A\nstr r2, [sp, #8]\nldr r0, [sp, #8]",
 m32(0x5A)),
(G["TH-MEM"],"stmia_thumb","THUMB","cmp",
 f"ldr r2, =0xAAAAAAAA\nldr r3, =0x55555555\nldr r4, ={SCRATCH+0x130:#x}\n"
 f"stmia r4!, {{r2, r3}}\nldr r5, ={SCRATCH+0x130:#x}\nldr r0, [r5]",
 m32(0xAAAAAAAA)),

]
