//! Flash ID mode must report an ID the Nintendo SDK's flash-driver table
//! recognises. FireRed's `InitSave` probe (ROM `0x081e2fb8`) reads the ID
//! as `(byte@1 << 8) | byte@0` and walks its driver table at `0x086fa548`,
//! whose only non-terminator entries are `0x09c2` and `0x1362`. The old
//! virtual ID (SST `0xbf`/`0xd4` -> `0xd4bf`) matched nothing, so the
//! probe returned "not found", `[0x03004f54]` stayed 0, boot init cleared
//! the first task, and the game sat on a white screen forever.
//! Returning `0xc2` at offset 0 / `0x09` at offset 1 makes the probe
//! match the first driver entry and boot proceeds ("DRUECKE START").

use gba_core::cart_save::{CartMedia, CartSave};

const FLASH: u32 = 0x0E00_0000;

fn enter_id_mode(cs: &mut CartSave) {
    cs.write8(FLASH + 0x5555, 0xAA);
    cs.write8(FLASH + 0x2AAA, 0x55);
    cs.write8(FLASH + 0x5555, 0x90);
}

#[test]
fn flash_id_matches_sdk_driver_table() {
    let mut cs = CartSave::new();
    cs.force_media(CartMedia::Flash, 0);
    enter_id_mode(&mut cs);
    // (byte@1 << 8) | byte@0 == 0x09c2, the first SDK driver-table entry.
    assert_eq!(cs.read8(FLASH), 0xC2, "manufacturer byte at offset 0");
    assert_eq!(cs.read8(FLASH + 1), 0x09, "device byte at offset 1");
}

#[test]
fn flash_id_mode_exits_on_f0() {
    let mut cs = CartSave::new();
    cs.force_media(CartMedia::Flash, 0);
    enter_id_mode(&mut cs);
    assert_eq!(cs.read8(FLASH), 0xC2);
    cs.write8(FLASH + 0x5555, 0xF0);
    // Back in array mode: fresh flash reads back erased (0xFF), not the ID.
    assert_eq!(cs.read8(FLASH), 0xFF);
    assert_eq!(cs.read8(FLASH + 1), 0xFF);
}

#[test]
fn flash_reads_outside_id_mode_return_array_data() {
    let mut cs = CartSave::new();
    cs.force_media(CartMedia::Flash, 0);
    assert_eq!(cs.read8(FLASH), 0xFF);
    assert_eq!(cs.read8(FLASH + 0x1234), 0xFF);
}
