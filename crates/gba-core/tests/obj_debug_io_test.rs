//! Debug probe: does build_bus restore WININ/WINOUT/DISPCNT from the dump?
use gba_core::bus::Bus;

fn io16(b: &Bus, off: usize) -> u16 {
    let io = b.io_bytes();
    u16::from(io[off]) | (u16::from(io[off + 1]) << 8)
}

#[test]
fn build_bus_restores_io() {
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
            for off in (0..0x400usize).step_by(2) {
                let v = u16::from_le_bytes([d[0x60800 + off], d[0x60800 + off + 1]]);
                b.write16(0x0400_0000 + off as u32, v, 0);
            }
            eprintln!(
                "restored: DISPCNT=0x{:04x} WIN0H=0x{:04x} WIN0V=0x{:04x} WIN1H=0x{:04x} WIN1V=0x{:04x} WININ=0x{:04x} WINOUT=0x{:04x}",
                io16(&b, 0x00), io16(&b, 0x40), io16(&b, 0x42), io16(&b, 0x44), io16(&b, 0x46),
                io16(&b, 0x48), io16(&b, 0x4A)
            );
            assert_eq!(io16(&b, 0x00), 0x1f40, "DISPCNT restored");
            assert_eq!(io16(&b, 0x48), 0x0000, "WININ restored");
            assert_eq!(io16(&b, 0x4A), 0x0000, "WINOUT restored");
        })
        .expect("spawn");
    assert!(child.join().is_ok());
}
