//! Phase 3.1 oracle: the Rust CPU interpreter must reproduce the C++
//! reference golden tests/golden/cpu_thumb.txt BYTE-EXACTLY (39 Thumb table
//! cases + 7 hand-coded BX/SWI/IRQ/EI-delay/Div flows, FNV-1a checksum
//! included).

#[test]
fn cpu_thumb_matches_cpp_golden() {
    let out = gba_tests::run_cpu_thumb();
    let golden = include_str!("../golden/cpu_thumb.txt");
    if out != golden {
        let mut msg = String::from("byte length differs");
        for (i, (a, b)) in out.lines().zip(golden.lines()).enumerate() {
            if a != b {
                msg = format!("line {}: rust={:?} cpp={:?}", i + 1, a, b);
                break;
            }
        }
        if out.lines().count() != golden.lines().count() {
            msg = format!(
                "{}; line count rust={} vs golden={}",
                msg,
                out.lines().count(),
                golden.lines().count()
            );
        }
        panic!("cpu_thumb golden mismatch -- {msg}\n--- rust output ---\n{out}");
    }
}
