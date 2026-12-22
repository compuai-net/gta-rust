//! Diagnostic: render live_line80.bin through the REAL PPU and print
//! fb[100*240 + x] for x in 0..16, plus fb[40..] for comparison with the
//! Python renders (charbase 0 = garbled, charbase 1 = tree trunks).
use gba_core::bus::Bus;
use gba_core::ppu::Ppu;
use std::io::Write;

#[test]
fn diag_line80_fb() {
    let child = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            let d = std::fs::read(r"C:\CompuAI\gta-rust\live_line80.bin").expect("dump");
            assert_eq!(d.len(), 396288);
            let mut b = Bus::new();
            b.vram_mut().copy_from_slice(&d[0x48000..0x60000]);
            // OAM is now 2K (attributes + affine matrices); the dump
            // only contains the 1K attribute half, so copy it in and
            // leave the matrix half zeroed.
            b.oam_mut()[..0x400].copy_from_slice(&d[0x60000..0x60400]);
            for i in 0..512 {
                b.palette_mut()[i] = u16::from_le_bytes([d[0x60400 + i * 2], d[0x60400 + i * 2 + 1]]);
            }
            for off in (0..0x400usize).step_by(2) {
                let v = u16::from_le_bytes([d[0x60800 + off], d[0x60800 + off + 1]]);
                b.mmio_mut().write(0x0400_0000 + off as u32, 2, u32::from(v));
            }
            let bg0cnt = u16::from_le_bytes([b.io_bytes()[8], b.io_bytes()[9]]);
            eprintln!("BG0CNT after restore = 0x{bg0cnt:04x} charbase={}", (bg0cnt >> 2) & 3);
            let mut ppu = Ppu::new();
            for line in 0..160 {
                ppu.render_line_now(&b, line);
            }
            let f = std::fs::File::create(r"C:\CompuAI\gta-rust\diag_fb.bin").unwrap();
            let mut f = std::io::BufWriter::new(f);
            for px in ppu.fb() {
                f.write_all(&(*px).to_le_bytes()).unwrap();
            }
            eprintln!("fb line 100 x=0..15: {:?}", &ppu.fb()[100 * 240..100 * 240 + 16]);
            eprintln!("fb line 40  x=0..15: {:?}", &ppu.fb()[40 * 240..40 * 240 + 16]);
            eprintln!("fb line 56  x=0..15: {:?}", &ppu.fb()[56 * 240..56 * 240 + 16]);
        })
        .expect("spawn");
    assert!(child.join().is_ok());
}
