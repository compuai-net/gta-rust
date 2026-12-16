#[test]
fn cpu_arm_matches_cpp_golden() {
    let out = gba_tests::run_cpu_arm();
    // Git autocrlf (or a checkout on Windows) may hand us CRLF line endings;
    // the goldens' LOGICAL content is compared line-wise, EOL-insensitive.
    let golden = include_str!("../golden/cpu_arm.txt").replace("\r\n", "\n");
    if out != golden {
        let mut msg = String::from("line content differs");
        let (ol, gl) = (out.lines().count(), golden.lines().count());
        for (i, (a, b)) in out.lines().zip(golden.lines()).enumerate() {
            if a != b {
                msg = format!("line {}: rust={:?} cpp={:?}", i + 1, a, b);
                break;
            }
        }
        if ol != gl {
            msg = format!(
                "{}; line count rust={} vs golden={}",
                msg, ol, gl
            );
        }
        panic!("cpu_arm golden mismatch -- {msg}\n--- rust output ---\n{out}");
    }
}