//! gba-tests -- golden-parity harnesses: the Rust core (gba-core) must
//! reproduce the C++ reference outputs (tests/golden in the C++ repo)
//! byte-exactly. Phase 3.1: CPU ARM/Thumb acceptance harnesses with FNV-1a
//! checksums (goldens: cpu_arm.txt, cpu_thumb.txt).

pub mod cpu_cases_data;
pub mod cpu_thumb_cases_data;
pub mod harness;
pub mod testbus;

pub use harness::{fnv1a, run_cpu_arm, run_cpu_thumb};
pub use testbus::{TestBus, EWRAM_BASE};
