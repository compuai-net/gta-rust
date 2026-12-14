//! SWITESTS suite-counter reader.
//!
//! Boots the SWITESTS ROM (emibios rom/main.zig) and — once runAll() has
//! finished and the ROM has latched the summary magic — parses the in-EWRAM
//! `State` struct to print per-suite pass/n exactly (no screenshot OCR).
//!
//! Layout (rom/layout.zig + rom/main.zig, Zig struct layout on 32-bit):
//!   State @ 0x02000000
//!     cases:  [2048]Case @ +0x0000   Case = 20 B {ptr,len,exp,meas,pass,pad}
//!     n_cases: u32       @ +0xA000
//!     tests:  [128]Test  @ +0xA004   Test = 16 B {ptr,len,typ,pad,first,n,pass,pad}
//!     n_tests: u32       @ +0xA804
//!   summary @ 0x02026800  {0}=UI_MAGIC("UIOK" LE), {1}=pass, {2}=total
//!
//! Usage: swisuite <rom.gba> [--bios <bios.bin>]
use gba_core::machine::{Machine, SavOpts};

const STATE_BASE: u32 = 0x0200_0000;
const N_CASES: u32 = STATE_BASE + 0xA000;
const TESTS_BASE: u32 = STATE_BASE + 0xA004;
const N_TESTS: u32 = STATE_BASE + 0xA804;
const SUMMARY: u32 = 0x0202_6800;
const UI_MAGIC: u32 = 0x4B4F_4955; // "UIOK" little-endian
const FRAME: u64 = 280_896;
const TYPE_NAMES: [&str; 7] = [
    "MATH",
    "MEMORY",
    "REGIONS",
    "DECOMPRESS",
    "SYSTEM",
    "AUDIO",
    "HANDOFF",
];

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut rom = String::new();
    let mut bios: Option<String> = None;
    let mut i = 1;
    while i < a.len() {
        let f = a[i].as_str();
        if f == "--bios" && i + 1 < a.len() {
            bios = Some(a[i + 1].clone());
            i += 2;
        } else if f == "--dump" {
            i += 3;
        } else if f == "--scan" || f == "--single" || f == "--allcases" {
            i += 1;
        } else if f == "--watch" || f == "--dumpmem" || f == "--cases" || f == "--casewatch" {
            i += 2;
        } else {
            rom = a[i].clone();
            i += 1;
        }
    }
    assert!(
        !rom.is_empty(),
        "usage: swisuite <rom.gba> [--bios <bios.bin>]"
    );

    let mut m = Machine::new();
    if let Some(b) = &bios {
        assert!(m.load_bios(b), "load_bios failed: {b}");
    }
    let sav = SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    };
    assert!(m.boot(&rom, &sav), "boot failed: {rom}");

    // --watch <max_frames>: run N frames, printing summary/n_cases whenever
    // they change — reveals second-pass / late re-run behaviour.
    if let Some(pos) = a.iter().position(|x| x == "--watch") {
        if pos + 1 < a.len() {
            let max_frames: u64 = a[pos + 1].parse().unwrap_or(600);
            let mut last = (0u32, 0u32, 0u32, 0u32);
            for f in 1..=max_frames {
                m.run_to_cycle(f * FRAME, 0);
                let magic = m.bus.read32(SUMMARY, 0x0800_0000, false);
                let sp = m.bus.read32(SUMMARY + 4, 0x0800_0000, false);
                let st_ = m.bus.read32(SUMMARY + 8, 0x0800_0000, false);
                let nc = m.bus.read32(N_CASES, 0x0800_0000, false);
                let cur = (magic, sp, st_, nc);
                if cur != last {
                    println!("frame {f}: magic={magic:08x} summary={sp}/{st_} n_cases={nc}");
                    last = cur;
                }
            }
        }
        return;
    }

    // --casewatch <max_frames>: per-frame len+pass of case records 0..19 --
    // shows whether a record is complete when written or wiped later.
    if let Some(pos) = a.iter().position(|x| x == "--casewatch") {
        if pos + 1 < a.len() {
            let max_frames: u64 = a[pos + 1].parse().unwrap_or(60);
            for f in 1..=max_frames {
                m.run_to_cycle(f * FRAME, 0);
                let nc = m.bus.read32(N_CASES, 0x0800_0000, false);
                let mut lens = String::new();
                for i in 0..20 {
                    let ln = m.bus.read32(STATE_BASE + i * 20 + 4, 0x0800_0000, false);
                    let pw = m.bus.read8(STATE_BASE + i * 20 + 16, 0x0800_0000, false);
                    lens.push_str(&format!(" {}({})", ln, pw));
                }
                println!("f={} n_cases={}{}", f, nc, lens);
            }
        }
        return;
    }

    // Run until the ROM latches the summary magic (runAll done), absolute budget.
    let mut frames = 0u64;
    let single = a.iter().any(|x| x == "--single");
    let magic = if single {
        // gba-cli-identical: ONE run_to_cycle call for the whole budget,
        // no interleaved bus reads.
        m.run_to_cycle(600 * FRAME, 0);
        frames = 600;
        m.bus.read32(SUMMARY, 0x0800_0000, false)
    } else {
        loop {
            let v = m.bus.read32(SUMMARY, 0x0800_0000, false);
            if v == UI_MAGIC {
                break v;
            }
            if frames >= 30_000 {
                break v;
            }
            frames += 1;
            m.run_to_cycle(frames * FRAME, 0);
        }
    };

    println!(
        "mode={} frames={} summary_magic={magic:08x}{}",
        if bios.is_some() { "--bios" } else { "native" },
        frames,
        if magic != UI_MAGIC {
            "  (TIMEOUT: runAll never finished)"
        } else {
            ""
        }
    );

    // --dumpmem <path>: byte-identical layout to driver.rs GBA_DUMP_MEM
    // (IWRAM 32K, EWRAM 256K, VRAM 96K, OAM 1K, palette 1K) for cross-tool
    // memory comparison.
    if let Some(pos) = a.iter().position(|x| x == "--dumpmem") {
        if pos + 1 < a.len() {
            let ranges: [(u32, u32); 5] = [
                (0x0300_0000, 0x0000_8000),
                (0x0200_0000, 0x0004_0000),
                (0x0600_0000, 0x0001_8000),
                (0x0700_0000, 0x0000_0400),
                (0x0500_0000, 0x0000_0400),
            ];
            let mut buf: Vec<u8> = Vec::new();
            for &(base, len) in &ranges {
                for off in (0..len).step_by(4) {
                    let w = m.bus.read32(base + off, 0, false);
                    buf.extend_from_slice(&w.to_le_bytes());
                }
            }
            if let Err(e) = std::fs::write(&a[pos + 1], &buf) {
                eprintln!("dumpmem: {e}");
            } else {
                eprintln!("dumpmem: wrote {} bytes", buf.len());
            }
        }
    }

    let n_cases = m.bus.read32(N_CASES, 0x0800_0000, false);
    let n_tests = m.bus.read32(N_TESTS, 0x0800_0000, false);
    let sum_pass = m.bus.read32(SUMMARY + 4, 0x0800_0000, false);
    let sum_total = m.bus.read32(SUMMARY + 8, 0x0800_0000, false);
    println!("n_cases={n_cases} n_tests={n_tests} summary={sum_pass}/{sum_total}");
    if n_tests > 128 {
        println!("(n_tests implausible — State layout mismatch?)");
        return;
    }

    // Test entry layout (Zig sorts struct fields by alignment — verified
    // empirically 2026-12-13 against the summary totals):
    //   ptr u32@0, len u32@4, first u16@8, n u16@10, pass u16@12, typ u8@14
    println!(
        "{:<16} {:<10} {:>6} {:>6} {:>7}",
        "SUITE", "TYPE", "PASS", "N", "FIRST"
    );
    let mut gp = 0u32;
    let mut gt = 0u32;
    for t in 0..n_tests {
        let base = TESTS_BASE + t * 16;
        let name_ptr = m.bus.read32(base, 0x0800_0000, false);
        let name_len = m.bus.read32(base + 4, 0x0800_0000, false);
        let first = m.bus.read16(base + 8, 0x0800_0000, false);
        let n = m.bus.read16(base + 10, 0x0800_0000, false);
        let pass = m.bus.read16(base + 12, 0x0800_0000, false);
        let typ = m.bus.read8(base + 14, 0x0800_0000, false);
        let mut name = String::new();
        for k in 0..name_len.min(32) {
            let c = m.bus.read8(name_ptr + k, 0x0800_0000, false);
            if c == 0 {
                break;
            }
            name.push(c as char);
        }
        gp += pass as u32;
        gt += n as u32;
        let ty = if (typ as usize) < TYPE_NAMES.len() {
            TYPE_NAMES[typ as usize]
        } else {
            "?"
        };
        println!("{:<16} {:<10} {:>6} {:>6} {:>7}", name, ty, pass, n, first);
    }
    println!("TOTAL {gp}/{gt}");

    // --cases <suite_idx>: dump the case records (name, exp, meas, pass) that
    // belong to the given suite (by index into the sorted tests array). Case
    // layout (rom/main.zig, Zig 32-bit field order): ptr@0 len@4 exp@8 meas@12
    // pass@16(u8), 20 B/record, cases[] @ STATE_BASE.
    if let Some(pos) = a.iter().position(|x| x == "--cases") {
        if pos + 1 < a.len() {
            let idx: u32 = a[pos + 1].parse().unwrap();
            let base = TESTS_BASE + idx * 16;
            let name_ptr = m.bus.read32(base, 0x0800_0000, false);
            let name_len = m.bus.read32(base + 4, 0x0800_0000, false);
            let first = m.bus.read16(base + 8, 0x0800_0000, false);
            let n = m.bus.read16(base + 10, 0x0800_0000, false);
            let mut sname = String::new();
            for k in 0..name_len.min(32) {
                let c = m.bus.read8(name_ptr + k, 0x0800_0000, false);
                if c == 0 {
                    break;
                }
                sname.push(c as char);
            }
            println!("suite[{idx}] name={sname:?} first={first} n={n}");
            for ci in 0..n {
                let cb = STATE_BASE + (first as u32 + ci as u32) * 20;
                let cp = m.bus.read32(cb, 0x0800_0000, false);
                let cl = m.bus.read32(cb + 4, 0x0800_0000, false);
                let exp = m.bus.read32(cb + 8, 0x0800_0000, false);
                let meas = m.bus.read32(cb + 12, 0x0800_0000, false);
                let cpass = m.bus.read8(cb + 16, 0x0800_0000, false);
                let mut cname = String::new();
                for k in 0..cl.min(48) {
                    let c = m.bus.read8(cp + k, 0x0800_0000, false);
                    if c == 0 {
                        break;
                    }
                    cname.push(c as char);
                }
                println!(
                    "  case[{ci:>2}] {:<28} exp={exp:>10} meas={meas:>10} pass={}",
                    cname,
                    if cpass != 0 { "Y" } else { "n" }
                );
            }
        }
        return;
    }

    // --allcases: dump every case record (idx|name|exp|meas|pass) for
    // native-vs-BIOS diffing. Case = 20 B {ptr@0,len@4,exp@8,meas@12,pass@16}.
    if a.iter().any(|x| x == "--allcases") {
        for ci in 0..n_cases {
            let cb = STATE_BASE + ci * 20;
            let cp = m.bus.read32(cb, 0x0800_0000, false);
            let cl = m.bus.read32(cb + 4, 0x0800_0000, false);
            let exp = m.bus.read32(cb + 8, 0x0800_0000, false);
            let meas = m.bus.read32(cb + 12, 0x0800_0000, false);
            let cpass = m.bus.read8(cb + 16, 0x0800_0000, false);
            let mut cname = String::new();
            for k in 0..cl.min(64) {
                let c = m.bus.read8(cp + k, 0x0800_0000, false);
                if c == 0 {
                    break;
                }
                cname.push(c as char);
            }
            println!(
                "{ci}|{cname}|{exp}|{meas}|{}",
                if cpass != 0 { 1 } else { 0 }
            );
        }
        return;
    }

    // --dump <abs_start_hex> <len_bytes>: raw word dump (EWRAM diagnostics)
    if let Some(pos) = a.iter().position(|x| x == "--dump") {
        if pos + 2 < a.len() {
            let start = u32::from_str_radix(a[pos + 1].trim_start_matches("0x"), 16).unwrap();
            let len: u32 = u32::from_str_radix(a[pos + 2].trim_start_matches("0x"), 16).unwrap();
            for off in (0..len).step_by(4) {
                let w = m.bus.read32(start + off, 0x0800_0000, false);
                println!("{:08x}: {:08x}", start + off, w);
            }
        }
        return;
    }
    // --scan mode: locate the tests array by scanning EWRAM for ROM name
    // pointers of known suite names. Usage: swisuite <rom> --scan
    if std::env::args().any(|x| x == "--scan") {
        let names: [(&str, u32); 6] = [
            ("Div", 0x0801_444f),
            ("DivArm", 0x0801_4973),
            ("Sqrt", 0x0801_4c86),
            ("ArcTan2", 0x0801_4b99),
            ("BgAffineSet", 0x0801_4cb4),
            ("Handoff", 0x0801_4902),
        ];
        println!("scanning 0x02000000..0x02014000 for name pointers:");
        for (nm, vma) in names {
            let mut found = Vec::new();
            for off in (0..0x14000).step_by(4) {
                let w = m.bus.read32(STATE_BASE + off as u32, 0x0800_0000, false);
                if w == vma {
                    found.push(off);
                }
            }
            println!("  {nm:<10} vma={vma:08x} found at state offsets: {found:02x?}");
        }
    }
}
