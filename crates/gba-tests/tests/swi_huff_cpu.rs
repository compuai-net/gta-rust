//! CPU-level parity gate for the native Huffman decompression bridge
//! (gba-core swi.rs `svc_huff_uncomp`, SWI 0x13).
//!
//! Two independent oracles are combined here:
//!
//! 1. **Vectors ported from the emibios Zig suite**
//!    (`emibios-src/tests/decompression/swi_huff_test.zig` + `codec.zig`
//!    huffman): the Rust port of `codec.huffman` must reproduce the
//!    pre-generated fixture `comp_timing_bytes` byte-exactly, and the
//!    roundtrip/guard/malformed expectations carry over (roundtrip:
//!    decode(compress(data)) == data with a zero GUARD tail; guard:
//!    BIOS-region source leaves the destination untouched; malformed:
//!    size 0 writes nothing). The Zig `cyc` row (32693 cycles) is NOT
//!    reproduced -- cycle counts are deliberately out of scope for the
//!    native bridges (project convention).
//!
//! 2. **The canonical emibios BIOS binary itself**
//!    (`crates/gba-tests/bios/emibios_gba_bios.bin`, sha256 matches
//!    emibios-src/bios.sha256): the HuffUnComp handler (SWI-table entry
//!    0x13) is executed on the native CPU with the fixture streams, and
//!    every register result (r0/r1/r3) plus the whole destination window
//!    must be byte-identical to the native `svc_call` path. This pins
//!    behaviours the Zig vectors never reach (4-bit symbol width,
//!    size % 4 != 0, size-0-in-BIOS-region ordering) against the real
//!    reference code instead of a hand model.
use gba_core::bus::MemBus;
use gba_core::cpu::Cpu;

const EWRAM: u32 = 0x0200_0000;
const SRC: u32 = EWRAM;
const DST: u32 = EWRAM + 0x8000;
const SENT: u8 = 0xAB;
const GUARD: usize = 16;
const SRC_HI: u32 = 0x0100_0000; // "BIOS region" per the decomp guard mask
const BIOS_LAST: u32 = 0x0000_3FFF;
const EWRAM_LAST: u32 = EWRAM + 0x3_FFFF;
const HI_LAST: u32 = SRC_HI + 0xFFFF;
const SP: u32 = EWRAM + 0x3F000; // handler stack
const SENTINEL: u32 = EWRAM + 0x30000; // lr target the handler returns to

/// Rig bus: canonical emibios BIOS at 0x00000000, EWRAM at 0x02000000,
/// scratch at 0x01000000 (the guard test's source region), IE/IF/IME
/// readable as zero so no IRQ can ever fire mid-handler.
struct RigBus {
    bios: Vec<u8>,
    ewram: Vec<u8>,
    hi: Vec<u8>,
}

impl RigBus {
    fn new() -> Self {
        RigBus {
            bios: include_bytes!("../bios/emibios_gba_bios.bin").to_vec(),
            ewram: vec![0u8; 0x40000],
            hi: vec![0u8; 0x10000],
        }
    }
    fn put(&mut self, addr: u32, data: &[u8]) {
        for (i, &v) in data.iter().enumerate() {
            let a = addr + i as u32;
            match a {
                0x0000_0000..=BIOS_LAST => self.bios[(a) as usize] = v,
                EWRAM..=EWRAM_LAST => self.ewram[(a - EWRAM) as usize] = v,
                SRC_HI..=HI_LAST => self.hi[(a - SRC_HI) as usize] = v,
                _ => {}
            }
        }
    }
    fn get(&self, addr: u32, n: usize) -> Vec<u8> {
        (0..n)
            .map(|i| {
                let a = addr + i as u32;
                match a {
                    0x0000_0000..=BIOS_LAST => self.bios[(a) as usize],
                    EWRAM..=EWRAM_LAST => self.ewram[(a - EWRAM) as usize],
                    SRC_HI..=HI_LAST => self.hi[(a - SRC_HI) as usize],
                    _ => 0,
                }
            })
            .collect()
    }
    fn paint(&mut self, addr: u32, n: usize) {
        for i in 0..n {
            self.ewram[(addr + i as u32 - EWRAM) as usize] = SENT;
        }
    }
}

impl MemBus for RigBus {
    fn read32(&mut self, addr: u32, _pc: u32, _trace: bool) -> u32 {
        let b = self.get(addr, 4);
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }
    fn read16(&mut self, addr: u32, _pc: u32, _trace: bool) -> u16 {
        let b = self.get(addr, 2);
        u16::from_le_bytes([b[0], b[1]])
    }
    fn read8(&mut self, addr: u32, _pc: u32, _trace: bool) -> u8 {
        self.get(addr, 1)[0]
    }
    fn write32(&mut self, addr: u32, val: u32, _pc: u32) {
        self.put(addr, &val.to_le_bytes());
    }
    fn write16(&mut self, addr: u32, val: u16, _pc: u32) {
        self.put(addr, &val.to_le_bytes());
    }
    fn write8(&mut self, addr: u32, val: u8, _pc: u32) {
        self.put(addr, &[val]);
    }
    fn raise_irq(&mut self, _mask: u16) {}
    fn consume_halt(&mut self) -> bool {
        false
    }
}

/// Locate the SWI 0x13 handler in the BIOS image: vector 0x08 branches to
/// `exception_swi`, `swi_table = exception_swi + 0x78` (dispatcher.s
/// SWI_TBL_OFF), entries are halfwords (bit0 = Thumb).
fn swi13_handler(bios: &[u8]) -> u32 {
    let w = u32::from_le_bytes([bios[8], bios[9], bios[10], bios[11]]);
    assert_eq!(w >> 24, 0xEA, "vector 0x08 is not a branch");
    let imm = (w & 0xFF_FFFF) as i32;
    let exc_swi = (0x08u32 + 8).wrapping_add((imm << 2) as u32);
    let tbl = exc_swi + 0x78;
    let hw = u16::from_le_bytes([
        bios[tbl as usize + 0x13 * 2],
        bios[tbl as usize + 0x13 * 2 + 1],
    ]);
    assert_eq!(hw & 1, 0, "SWI 0x13 handler must be ARM");
    hw as u32 & 0x7FFF
}

/// Run the BIOS HuffUnComp handler on `comp` (placed at `src_addr`), with a
/// sentinel-painted destination window. Returns (dst window, r0, r1, r3).
fn run_bios_huff(comp: &[u8], src_addr: u32, dst_len: usize) -> (Vec<u8>, u32, u32, u32) {
    let mut bus = RigBus::new();
    bus.put(src_addr, comp);
    bus.paint(DST, dst_len + GUARD);
    let handler = swi13_handler(&bus.bios);
    let mut cpu = Cpu::new();
    cpu.r[0] = src_addr;
    cpu.r[1] = DST;
    cpu.r[13] = SP;
    cpu.r[14] = SENTINEL;
    cpu.thumb = false;
    cpu.r[15] = handler + 8; // step_arm fetches at r15 - 8
    let mut reached = false;
    for _ in 0..2_000_000 {
        // After `bx lr` this CPU keeps r15 = target + 8 (fetch+8 convention),
        // so the sentinel lands at SENTINEL + 8, not SENTINEL.
        if cpu.r[15] == SENTINEL.wrapping_add(8) {
            reached = true;
            break;
        }
        let fetch = cpu.r[15].wrapping_sub(8);
        assert!(
            fetch < 0x4000,
            "handler left the BIOS window (fetch={fetch:#x}, r15={:#x})",
            cpu.r[15]
        );
        cpu.step(&mut bus);
    }
    assert!(
        reached,
        "BIOS HuffUnComp handler did not return (pc={:#x})",
        cpu.r[15]
    );
    (bus.get(DST, dst_len + GUARD), cpu.r[0], cpu.r[1], cpu.r[3])
}

/// Run the native `svc_call(0x13)` on `comp` (placed at `src_addr`).
fn run_native_huff(comp: &[u8], src_addr: u32, dst_len: usize) -> (Vec<u8>, u32, u32, u32) {
    let mut bus = RigBus::new();
    bus.put(src_addr, comp);
    bus.paint(DST, dst_len + GUARD);
    let mut cpu = Cpu::new();
    cpu.r[0] = src_addr;
    cpu.r[1] = DST;
    cpu.svc_call(0x13, &mut bus);
    (bus.get(DST, dst_len + GUARD), cpu.r[0], cpu.r[1], cpu.r[3])
}

// ---------------------------------------------------------------------------
// Port of emibios-src/tests/decompression/codec.zig `huffman` (test-only
// encoder; must reproduce the pre-generated Zig fixture byte-exactly).
// ---------------------------------------------------------------------------
struct HNode {
    leaf: bool,
    sym: u8,
    c0: u16,
    c1: u16,
}

fn h_build(nodes: &mut Vec<HNode>, syms: &[u8]) -> u16 {
    if syms.len() == 1 {
        nodes.push(HNode {
            leaf: true,
            sym: syms[0],
            c0: 0,
            c1: 0,
        });
        return (nodes.len() - 1) as u16;
    }
    let mid = syms.len() / 2;
    let c0 = h_build(nodes, &syms[..mid]);
    let c1 = h_build(nodes, &syms[mid..]);
    nodes.push(HNode {
        leaf: false,
        sym: 0,
        c0,
        c1,
    });
    (nodes.len() - 1) as u16
}

fn h_codes(
    nodes: &[HNode],
    node: u16,
    bits: u32,
    len: u32,
    code: &mut [u32; 256],
    clen: &mut [u32; 256],
) {
    let n = &nodes[node as usize];
    if n.leaf {
        code[n.sym as usize] = bits;
        clen[n.sym as usize] = len;
    } else {
        h_codes(nodes, n.c0, bits << 1, len + 1, code, clen);
        h_codes(nodes, n.c1, (bits << 1) | 1, len + 1, code, clen);
    }
}

fn huff_compress(data: &[u8]) -> Vec<u8> {
    let mut present = [false; 256];
    for &b in data {
        present[b as usize] = true;
    }
    let syms: Vec<u8> = (0..=255u8).filter(|&s| present[s as usize]).collect();
    let mut nodes: Vec<HNode> = Vec::new();
    let root = h_build(&mut nodes, &syms);

    let mut table: Vec<u8> = vec![0];
    let mut queue: Vec<(u16, usize)> = vec![(root, 5)];
    let mut next_pair: usize = 6;
    let mut head = 0usize;
    while head < queue.len() {
        let (node, addr) = queue[head];
        head += 1;
        let n = &nodes[node as usize];
        let pair = next_pair;
        next_pair += 2;
        let off = (pair - (addr & !1) - 2) >> 1;
        assert!(off <= 63, "child offset exceeds the 6-bit field");
        while table.len() < pair - 5 + 2 {
            table.push(0);
        }
        let mut b = off as u8;
        if nodes[n.c0 as usize].leaf {
            b |= 0x80;
        }
        if nodes[n.c1 as usize].leaf {
            b |= 0x40;
        }
        table[addr - 5] = b;
        for (i, &kid) in [n.c0, n.c1].iter().enumerate() {
            if nodes[kid as usize].leaf {
                table[pair + i - 5] = nodes[kid as usize].sym;
            } else {
                queue.push((kid, pair + i));
            }
        }
    }
    while !(5 + table.len()).is_multiple_of(4) {
        table.push(0);
    }

    let mut code = [0u32; 256];
    let mut clen = [0u32; 256];
    h_codes(&nodes, root, 0, 0, &mut code, &mut clen);

    let mut out: Vec<u8> = Vec::new();
    let h = ((data.len() as u32) << 8) | 0x28;
    out.extend_from_slice(&h.to_le_bytes());
    out.push(((table.len() - 1) >> 1) as u8);
    out.extend_from_slice(&table);
    let mut acc: u32 = 0;
    let mut nbits: u32 = 0;
    for &sym in data {
        let cl = clen[sym as usize];
        let cd = code[sym as usize];
        for i in (0..cl).rev() {
            acc = (acc << 1) | ((cd >> i) & 1);
            nbits += 1;
            if nbits == 32 {
                out.extend_from_slice(&acc.to_le_bytes());
                acc = 0;
                nbits = 0;
            }
        }
    }
    if nbits > 0 {
        out.extend_from_slice(&acc.wrapping_shl(32 - nbits).to_le_bytes());
    }
    out.extend_from_slice(&[0u8; 8]); // decoder may consume padding bits
    out
}

// ---------------------------------------------------------------------------
// Fixtures (mirrors of the Zig suite)
// ---------------------------------------------------------------------------
fn timing_data() -> Vec<u8> {
    (0..256u32).map(|i| b'A' + (i % 8) as u8).collect()
}

fn skew_data() -> Vec<u8> {
    (0..256u32)
        .map(|i| {
            if i % 7 == 0 {
                b'a' + (i % 12) as u8
            } else {
                b'a'
            }
        })
        .collect()
}

/// Pre-generated by the Zig suite (comp_timing_bytes) -- pins the encoder.
const COMP_TIMING: &[u8] = &[
    40, 0, 1, 0, 7, 0, 0, 1, 193, 194, 194, 195, 65, 66, 67, 68, 69, 70, 71, 72, 5, 119, 57, 5, 57,
    5, 119, 57, 119, 57, 5, 119, 5, 119, 57, 5, 57, 5, 119, 57, 119, 57, 5, 119, 5, 119, 57, 5, 57,
    5, 119, 57, 119, 57, 5, 119, 5, 119, 57, 5, 57, 5, 119, 57, 119, 57, 5, 119, 5, 119, 57, 5, 57,
    5, 119, 57, 119, 57, 5, 119, 5, 119, 57, 5, 57, 5, 119, 57, 119, 57, 5, 119, 5, 119, 57, 5, 57,
    5, 119, 57, 119, 57, 5, 119, 5, 119, 57, 5, 57, 5, 119, 57, 119, 57, 5, 119, 0, 0, 0, 0, 0, 0,
    0, 0,
];

fn cases() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("timing256", timing_data()),
        ("abcd16", b"ABCDABCDABCDABCD".to_vec()),
        ("huffman24", b"HuffManHuffManHuffMan!!!".to_vec()),
        ("skew256", skew_data()),
    ]
}

// ---------------------------------------------------------------------------
// Gates
// ---------------------------------------------------------------------------

/// The Rust encoder port must reproduce the Zig pre-generated fixture
/// byte-exactly (otherwise every vector below would be self-referential).
#[test]
fn encoder_matches_zig_fixture() {
    let comp = huff_compress(&timing_data());
    assert_eq!(
        comp, COMP_TIMING,
        "huff_compress diverges from comp_timing_bytes"
    );
}

/// Zig `roundtrips`: decode(compress(data)) == data, GUARD tail untouched.
#[test]
fn roundtrip_native() {
    for (name, data) in cases() {
        let comp = huff_compress(&data);
        let (dst, _, r1, _) = run_native_huff(&comp, SRC, data.len());
        assert_eq!(&dst[..data.len()], &data[..], "roundtrip[{name}]");
        // The Zig suite zero-initialises `dest` and requires the guard region
        // untouched; this rig paints SENT instead, so "untouched" == SENT.
        // (All vectors have data.len % 4 == 0, so the SWI writes exactly
        // data.len bytes and never reaches the guard.)
        assert!(
            dst[data.len()..].iter().all(|&b| b == SENT),
            "roundtrip[{name}] guard tail"
        );
        assert_eq!(r1, DST + data.len() as u32, "roundtrip[{name}] r1");
    }
}

/// Zig `malformed` (size0): nothing written, r0 = src, r3 = header word.
#[test]
fn size0_native() {
    let size0 = [0x28u8, 0, 0, 0, 0, 0, 0, 0];
    let (dst, r0, _, r3) = run_native_huff(&size0, SRC, 8);
    assert!(dst.iter().all(|&b| b == SENT), "size0 must not write");
    assert_eq!(r0, SRC, "size0 r0 = src");
    assert_eq!(r3, 0x28, "size0 r3 = header word");
}

/// Zig `guard`: source in the BIOS region -> destination untouched, r0 = src.
#[test]
fn guard_native() {
    let comp = huff_compress(b"ABCDABCDABCDABCD");
    let (dst, r0, _, _) = run_native_huff(&comp, SRC_HI, 16);
    assert!(dst.iter().all(|&b| b == SENT), "guard must not write");
    assert_eq!(r0, SRC_HI, "guard r0 = original src");
}

/// The core gate: native registers + destination window byte-identical to
/// the canonical BIOS handler for every Zig vector, guard and size0 case.
#[test]
fn bios_parity_vectors() {
    for (name, data) in cases() {
        let comp = huff_compress(&data);
        let (dst_b, r0_b, r1_b, r3_b) = run_bios_huff(&comp, SRC, data.len());
        let (dst_n, r0_n, r1_n, r3_n) = run_native_huff(&comp, SRC, data.len());
        assert_eq!(dst_b, dst_n, "bios parity dst[{name}]");
        assert_eq!(r0_b, r0_n, "bios parity r0[{name}]");
        assert_eq!(r1_b, r1_n, "bios parity r1[{name}]");
        assert_eq!(r3_b, r3_n, "bios parity r3[{name}]");
        // ... and both must equal the Zig expectation.
        assert_eq!(&dst_b[..data.len()], &data[..], "bios roundtrip[{name}]");
    }
}

#[test]
fn bios_parity_guard_and_size0() {
    // guard: BIOS-region source (Zig `guard` vector)
    let comp = huff_compress(b"ABCDABCDABCDABCD");
    let (dst_b, r0_b, _, _) = run_bios_huff(&comp, SRC_HI, 16);
    let (dst_n, r0_n, _, _) = run_native_huff(&comp, SRC_HI, 16);
    assert!(
        dst_b.iter().all(|&b| b == SENT),
        "bios guard must not write"
    );
    assert_eq!((dst_b, r0_b), (dst_n, r0_n), "bios parity guard");

    // size0
    let size0 = [0x28u8, 0, 0, 0, 0, 0, 0, 0];
    let (dst_b, r0_b, _, r3_b) = run_bios_huff(&size0, SRC, 8);
    let (dst_n, r0_n, _, r3_n) = run_native_huff(&size0, SRC, 8);
    assert!(
        dst_b.iter().all(|&b| b == SENT),
        "bios size0 must not write"
    );
    assert_eq!(
        (dst_b, r0_b, r3_b),
        (dst_n, r0_n, r3_n),
        "bios parity size0"
    );

    // size0 in the BIOS region: huff.s checks size BEFORE the guard, so this
    // is the done0 path (r0 = src, r3 = header), not badsrc.
    let (dst_b, r0_b, _, r3_b) = run_bios_huff(&size0, SRC_HI, 8);
    let (dst_n, r0_n, _, r3_n) = run_native_huff(&size0, SRC_HI, 8);
    assert!(
        dst_b.iter().all(|&b| b == SENT),
        "bios size0-hi must not write"
    );
    assert_eq!(r0_b, SRC_HI);
    assert_eq!(r3_b, 0x28);
    assert_eq!(
        (dst_b, r0_b, r3_b),
        (dst_n, r0_n, r3_n),
        "bios parity size0-hi"
    );
}

/// Synthetic 4-bit-width stream (never exercised by the Zig suite, which
/// only emits 8-bit): two 1-bit codes (sym 0x01 = "0", sym 0x02 = "1"),
/// size 4 -> 8 nibble symbols -> one word of packed nibbles 0x21 x4.
#[test]
fn bios_parity_width4() {
    // header: type 0x24 | size 4 << 8; tsz = 1; table = [0xC0, 0x01, 0x02];
    // bitstream: bits 01010101 + 24 zeros = 0x55000000 (LE).
    let comp: Vec<u8> = vec![
        0x24, 0x04, 0x00, 0x00, // header (size = 4, width = 4)
        0x01, // tree size byte
        0xC0, 0x01, 0x02, // tree: root off=0, both children leaves, syms 0x01/0x02
        0x00, 0x00, 0x00, 0x55, // bitstream word
    ];
    let (dst_b, r0_b, r1_b, r3_b) = run_bios_huff(&comp, SRC, 4);
    let (dst_n, r0_n, r1_n, r3_n) = run_native_huff(&comp, SRC, 4);
    // Independent model: symbols 1,2,1,2,1,2,1,2 -> nibble pairs 0x21 x4.
    assert_eq!(&dst_b[..4], &[0x21, 0x21, 0x21, 0x21], "width4 bios output");
    assert_eq!(r1_b, DST + 4, "width4 bios r1");
    assert_eq!(
        (dst_b, r0_b, r1_b, r3_b),
        (dst_n, r0_n, r1_n, r3_n),
        "bios parity width4"
    );
}

/// Synthetic size % 4 != 0 (8-bit): size 6 -> round_up = 8 symbols -> the
/// last word is filled from zero padding bits ("size rounds up to a word"),
/// so 8 bytes are written although only 6 were declared.
#[test]
fn bios_parity_size_not_multiple_of_4() {
    // Tree: syms 0x58 ('X' = code 0) / 0x59 ('Y' = code 1); bitstream: six
    // zero bits (X x6) then zeros -> the two padding symbols are X.
    let comp: Vec<u8> = vec![
        0x28, 0x06, 0x00, 0x00, // header (size = 6, width = 8)
        0x01, // tree size byte
        0xC0, 0x58, 0x59, // tree
        0x00, 0x00, 0x00, 0x00, // bitstream word (bits: 000000 + zeros)
        0x00, 0x00, 0x00, 0x00, // padding the decoder may consume
    ];
    let (dst_b, r0_b, r1_b, r3_b) = run_bios_huff(&comp, SRC, 8);
    let (dst_n, r0_n, r1_n, r3_n) = run_native_huff(&comp, SRC, 8);
    assert_eq!(&dst_b[..8], &vec![0x58u8; 8], "size%4 bios output");
    assert_eq!(r1_b, DST + 8, "size%4 bios r1 = dst + round_up(size,4)");
    assert_eq!(
        (dst_b, r0_b, r1_b, r3_b),
        (dst_n, r0_n, r1_n, r3_n),
        "bios parity size%4"
    );
}

/// Debug aid: trace the BIOS handler until it leaves the BIOS window.
#[test]
fn debug_trace_runaway() {
    use std::cell::RefCell;
    use std::rc::Rc;
    type InstrLog = Rc<RefCell<Vec<(u64, u32, u32, [u32; 16])>>>;
    let comp = huff_compress(b"ABCDABCDABCDABCD");
    let mut bus = RigBus::new();
    bus.put(SRC, &comp);
    bus.paint(DST, 16 + GUARD);
    let handler = swi13_handler(&bus.bios);
    let mut cpu = Cpu::new();
    cpu.r[0] = SRC;
    cpu.r[1] = DST;
    cpu.r[13] = SP;
    cpu.r[14] = SENTINEL;
    cpu.thumb = false;
    cpu.r[15] = handler + 8;
    let log: InstrLog = Rc::new(RefCell::new(Vec::new()));
    let counter: Rc<RefCell<u64>> = Rc::new(RefCell::new(0u64));
    let (log_c, counter_c) = (log.clone(), counter.clone());
    cpu.trace_instr = Some(Box::new(move |pc, raw, regs, _cpsr| {
        let mut c = counter_c.borrow_mut();
        *c += 1;
        let n = *c;
        if pc < 0x4000 {
            let mut l = log_c.borrow_mut();
            l.push((n, pc, raw, *regs));
            if l.len() > 8 {
                l.remove(0);
            }
        }
    }));
    let mut runaway_pc = 0u32;
    for _ in 0..100_000 {
        if cpu.r[15] == SENTINEL.wrapping_add(8) {
            eprintln!("returned after {} instrs", counter.borrow());
            return;
        }
        cpu.step(&mut bus);
        let fetch = cpu.r[15].wrapping_sub(8);
        if fetch >= 0x4000 && fetch != SENTINEL {
            runaway_pc = cpu.r[15];
            break;
        }
    }
    cpu.trace_instr = None;
    eprintln!(
        "handler={handler:#x} runaway_pc={runaway_pc:#x} instrs={}",
        counter.borrow()
    );
    for &(i, pc, raw, regs) in log.borrow().iter() {
        eprintln!("  #{i}: pc={pc:#08x} raw={raw:08x} r0={r0:08x} r1={r1:08x} r2={r2:08x} r12={r12:08x} r13={r13:08x} r14={r14:08x} r15={r15:08x}",
            r0=regs[0], r1=regs[1], r2=regs[2], r12=regs[12], r13=regs[13], r14=regs[14], r15=regs[15]);
    }
    panic!("runaway or no-return");
}
