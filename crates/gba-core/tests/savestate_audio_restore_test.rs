//! Savestate load must restore sound production.
//!
//! Regression for the GUI report "bei dem laden eines states wird der sound
//! nicht wiederhergestellt": the Machine audio pump gates production on
//! `ring.produced() < cpu.cycles / 350`. `cpu.cycles` is restored (goes
//! backwards) by a load, but `ring.produced()` is a monotonic counter that
//! was never reset, so after saving, playing on, and loading the earlier
//! state the pump saw `produced() >= audio_target` for a long time and
//! never ticked the (correctly restored) APU again. The ring also kept
//! stale pre-load samples.
//!
//! Scenario mirrors the GUI: run -> save blob -> run on -> load blob ->
//! run again. The post-load run must produce fresh samples (and non-zero
//! audio from the looping demo tune).

use gba_core::machine::{Machine, SavOpts};

const ROM: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../gba-tests/data/apu_demo.gba"
);

fn boot_demo() -> Machine {
    let mut m = Machine::new();
    assert!(m.boot(ROM, &SavOpts::default()), "apu_demo boot failed");
    m
}

#[test]
fn audio_production_resumes_after_load_of_earlier_state() {
    let mut m = boot_demo();

    // Run and consume (like the GUI audio callback does).
    for _ in 0..120 {
        m.run_frame();
    }
    let mut sink = Vec::new();
    m.ring.drain_into(&mut sink);
    assert!(sink.iter().any(|&s| s != 0), "demo must produce audio pre-save");

    // Save, then play on past the saved point (produced() runs ahead).
    let blob = m.save_state_blob();
    for _ in 0..240 {
        m.run_frame();
    }
    m.ring.drain_into(&mut sink);

    // Load the earlier state: cycles go backwards.
    m.load_state_blob(&blob).expect("load_state_blob failed");
    let before = m.ring.produced();
    let cycles_before = m.cpu.cycles;

    // Run again from the restored state, draining per frame like the
    // GUI audio callback (the 2 s backlog cap would otherwise pause the
    // pump with no consumer -- by design, not the load bug).
    let mut post = Vec::new();
    for _ in 0..120 {
        m.run_frame();
        m.ring.drain_into(&mut post);
    }
    let produced_after = m.ring.produced();
    let expected_min = (m.cpu.cycles - cycles_before) / 350 - 4;
    assert!(
        produced_after - before >= expected_min,
        "audio pump stalled after load: produced {before} -> {produced_after}, \
         expected >= +{expected_min} for {} cycles",
        m.cpu.cycles - cycles_before
    );

    // And the freshly produced samples must actually contain the tune,
    // not silence from a dead APU.
    assert!(
        post.iter().filter(|&&s| s != 0).count() * 10 > post.len(),
        "post-load audio is (almost) all zero: {}/{} non-zero",
        post.iter().filter(|&&s| s != 0).count(),
        post.len()
    );
}
