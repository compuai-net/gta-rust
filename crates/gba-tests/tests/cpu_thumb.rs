#[test]
fn cpu_thumb_matches_cpp_golden() {
    let out = gba_tests::run_cpu_thumb();
    // EOL-normalised: a checkout with core.autocrlf=true must not flip the
    // golden to CRLF (the Rust harness emits LF); content is compared line-wise.
    let golden = include_str!("../golden/cpu_thumb.txt").replace("\r\n", "\n");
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
        panic!("cpu_thumb golden mismatch -- {msg}\n--- rust output ---\n{out}");
    }
}