//! Offline reproduction: render the captured `line80_pre.bin` dump (a real
//! Crash gameplay state) through the Rust PPU and dump the resulting
//! framebuffer as raw RGB555 words, for comparison against the live CLI
//! PNG in Python. If the two disagree for the same raw state, rendering
//! is timing-dependent; if they agree, the dump state itself is the
//! render state and the garble is in the renderer logic.
use gba_core::bus::Bus;
use gba_core::ppu::Ppu;
use std::io::Write;

fn build_bus(d: &[u8]) -> Bus {
    let mut b = Bus::new();
    b.vram_mut().copy_from_slice(&d[0x48000..0x60000]);
    b.oam_mut()[..0x400].copy_from_slice(&d[0x60000..0x60400]);
    for i in 0..512 { // full palette: entries 256..511 are the OBJ half
        b.palette_mut()[i] = u16::from_le_bytes([d[0x60400 + i * 2], d[0x60400 + i * 2 + 1]]);
    }
    // Restore IO through the raw MMIO registry, NOT write16: the dump's
    // DMA control registers would fire immediate DMAs and clobber the
    // palette (observed: palette[272..288] zeroed by the write16 loop).
    for off in (0..0x400usize).step_by(2) {
        let v = u16::from_le_bytes([d[0x60800 + off], d[0x60800 + off + 1]]);
        b.mmio_mut().write(0x0400_0000 + off as u32, 2, u32::from(v));
    }
    b
}

#[test]
fn offline_dump_render_writes_fb() {
    // Bus is ~427 KiB; run on a big-stack thread like the CLI/GUI do.
    let child = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            let Some(d) = std::fs::read(r"C:\CompuAI\gta-rust\live_line80.bin")
                .ok()
                .filter(|d| d.len() == 396288)
            else {
                eprintln!("skip: line80_pre.bin dump not present");
                return;
            };
            let mut b = build_bus(&d);
            let mut ppu = Ppu::new();
            for line in 0..160 {
                ppu.render_line_now(&b, line);
            }
            let mut f = std::fs::File::create(r"C:\CompuAI\gta-rust\offline_live_fb.bin").unwrap();
            for px in ppu.fb() {
                f.write_all(&(*px).to_le_bytes()).unwrap();
            }
            eprintln!(
                "offline render written; fb[80*240..+8] = {:?}",
                &ppu.fb()[80 * 240..80 * 240 + 8]
            );
        })
        .expect("spawn big-stack test thread");
    assert!(child.join().is_ok(), "big-stack test thread panicked");
}
