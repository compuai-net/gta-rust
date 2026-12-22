//! Debug probe: render line 24 from the real Crash dump and print the
//! pixels at OBJ #3 (y=24, x=210, 32x32, tile 14, pal 1, 4bpp).
use gba_core::bus::Bus;
use gba_core::ppu::Ppu;

#[test]
fn dump_line24_obj3() {
    let child = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            let d = std::fs::read(r"C:\CompuAI\verify-frames\line80_pre.bin").unwrap();
            let mut b = Bus::new();
            b.vram_mut().copy_from_slice(&d[0x48000..0x60000]);
            b.oam_mut()[..0x400].copy_from_slice(&d[0x60000..0x60400]);
            for i in 0..512 {
                b.palette_mut()[i] = u16::from_le_bytes([d[0x60400 + i * 2], d[0x60400 + i * 2 + 1]]);
            }
            eprintln!("pal after load: {:?}", &b.palette_words()[272..288]);
            for off in (0..0x400usize).step_by(2) {
                let v = u16::from_le_bytes([d[0x60800 + off], d[0x60800 + off + 1]]);
                b.write16(0x0400_0000 + off as u32, v, 0);
            }
            eprintln!("pal after IO loop: {:?}", &b.palette_words()[272..288]);
            // Show the VRAM bytes the renderer would read for OBJ #3 row 0.
            let v = b.vram_bytes();
            eprintln!("VRAM 0x101C0..+8 = {:?}", &v[0x101C0..0x101C8]);
            let mut ppu = Ppu::new();
            ppu.render_line_now(&b, 24);
            let fb = ppu.fb();
            eprintln!("fb[24*240+210..+12] = {:?}", &fb[24 * 240 + 210..24 * 240 + 222]);
            eprintln!("fb[24*240+200..+12] = {:?}", &fb[24 * 240 + 200..24 * 240 + 212]);
            eprintln!("palette[256+16..+32] = {:?}", &b.palette_words()[256 + 16..256 + 32]);
        })
        .expect("spawn");
    assert!(child.join().is_ok());
}
