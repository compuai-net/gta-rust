//! Phase-1 smoke test: proves the toolchain + workspace + harness wiring works.
//! Real golden-parity tests (PNG byte comparison, WAV checksum, cycle-accurate
//! traces) arrive with each ported module; see MIGRATION.md.
#[test]
fn workspace_skeleton_builds() {
    // Module stubs must exist and link as the core grows module by module.
    let _ = gba_core::apu::ApuPlaceholder;
}
