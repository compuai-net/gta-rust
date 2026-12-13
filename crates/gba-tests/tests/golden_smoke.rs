//! Phase-1 smoke test: proves the toolchain + workspace + harness wiring works.
//! Real golden-parity tests arrive with each ported module (see apu_parity.rs
//! in gba-core and MIGRATION.md).
#[test]
fn workspace_skeleton_builds() {
    let mut apu = gba_core::apu::Apu::new();
    assert!(!apu.master_enabled(), "APU default: master off");
    assert_eq!(apu.sample_tick(), 0, "APU default: silent");
}
