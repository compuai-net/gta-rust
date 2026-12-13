//! Phase 3.1 oracle: the Rust CPU interpreter must reproduce the C++
//! reference golden tests/golden/cpu_arm.txt BYTE-EXACTLY (56 keystone-
//! derived ARM cases, line formats + FNV-1a checksum included).

#[test]
fn cpu_arm_matches_cpp_golden() {
    let out = gba_tests::run_cpu_arm();
    let golden = include_str!("../golden/cpu_arm.txt");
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
        panic!("cpu_arm golden mismatch -- {msg}\n--- rust output ---\n{out}");
    }
}
