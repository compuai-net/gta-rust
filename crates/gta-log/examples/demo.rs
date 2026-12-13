//! Demo: GTA_LOG=trace cargo run -p gta-log --example demo
//! (or GTA_LOG=info / GTA_LOG_FILE=/tmp/gta.log / GTA_LOG_MODULE=apu)
use gta_log::{gdebug, gerror, ginfo, gtrace, gwarn, init_from_env, set_cycle_source};

fn main() {
    let lvl = init_from_env();
    eprintln!("effective level: {lvl:?}");
    set_cycle_source(Some(|| 168_736_375));
    gtrace!("trace: cpu fetch pc=0x08000000");
    gdebug!("debug: apu fifo push samples=2");
    ginfo!("info: frame 600 rendered");
    gwarn!("warn: dma busy-bit polled 4096 times");
    gerror!("error: boot() failed");
}
