//! AudioRing semantics (Rust port of the C++ audio.hpp ring contract the
//! goldens depend on: pending() = min(total, capacity), drain() = oldest-
//! first whole-buffer read, read_some() = consuming streaming read with
//! overrun drop).

use gba_core::audio::AudioRing;

#[test]
fn push_pending_capacity() {
    let mut r = AudioRing::new(8);
    assert_eq!(r.capacity(), 8);
    assert_eq!(r.pending(), 0);
    for i in 0..8 {
        r.push(i as i16);
    }
    assert_eq!(r.pending(), 8, "pending caps at capacity");
    r.push(99); // wraps over the oldest
    assert_eq!(r.pending(), 8);
}

#[test]
fn drain_returns_oldest_first_wrapped_order() {
    // Capacity 8, push 0..11: the buffer keeps the newest 8 (4,5,6,7,8,9,10,11)
    // and drain() must return them oldest-first.
    let mut r = AudioRing::new(8);
    for i in 0..12 {
        r.push(i as i16);
    }
    let mut out = Vec::new();
    r.drain(&mut out);
    assert_eq!(out, vec![4, 5, 6, 7, 8, 9, 10, 11]);
    // drain is non-consuming: pending stays.
    assert_eq!(r.pending(), 8);
    let mut out2 = Vec::new();
    r.drain(&mut out2);
    assert_eq!(out, out2);
}

#[test]
fn drain_below_capacity() {
    let mut r = AudioRing::new(8);
    r.push(1);
    r.push(2);
    r.push(3);
    let mut out = Vec::new();
    r.drain(&mut out);
    assert_eq!(out, vec![1, 2, 3]);
    assert_eq!(r.pending(), 3);
}

#[test]
fn read_some_consumes_and_drops_overrun() {
    let mut r = AudioRing::new(8);
    for i in 0..12 {
        r.push(i as i16);
    }
    let mut buf = [0i16; 16];
    let n = r.read_some(&mut buf);
    assert_eq!(n, 8, "overrun drops everything older than capacity");
    assert_eq!(&buf[..8], &[4, 5, 6, 7, 8, 9, 10, 11]);
    let n2 = r.read_some(&mut buf);
    assert_eq!(n2, 0, "cursor consumed to total");

    // Deeper overrun: keep only the newest 8 samples, last one = 19.
    let mut r2 = AudioRing::new(8);
    for i in 0..20 {
        r2.push(i as i16);
    }
    let n3 = r2.read_some(&mut buf);
    assert_eq!(n3, 8);
    assert_eq!(buf[7], 19, "newest sample must survive the drop");
}

#[test]
fn default_capacity_is_two_seconds() {
    let r = AudioRing::default();
    assert_eq!(r.capacity(), AudioRing::SAMPLE_RATE * 2);
    assert_eq!(r.capacity(), 96_000, "the Step 10 stall-fix cap");
}

#[test]
fn pending_counts_backlog_after_read_some() {
    // Regression: pending() ignored the read cursor, so once the ring held
    // `capacity` samples the Machine audio pump (while pending() < want)
    // never ticked the APU again. pending() must drop as read_some()
    // consumes, and produced() must be the absolute, consumer-agnostic
    // counter the pump compares against cycles/350.
    let mut r = AudioRing::new(8);
    for i in 0..8 { r.push(i as i16); }
    assert_eq!(r.pending(), 8);
    assert_eq!(r.produced(), 8);
    let mut buf = [0i16; 4];
    assert_eq!(r.read_some(&mut buf), 4);
    assert_eq!(r.pending(), 4, "backlog shrinks after consuming");
    assert_eq!(r.produced(), 8, "produced() is absolute");
    r.push(8); r.push(9);
    assert_eq!(r.pending(), 6);
    assert_eq!(r.produced(), 10);
}
