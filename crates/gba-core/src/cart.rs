//! cart.rs -- cartridge header parsing (Rust rewrite of
//! gba-emulator/src/core/cart.hpp). GBATEK "GBA Cartridge Header".
//!
//! Header layout (0x08000000 + offset):
//!   0x00  4   ROM entry point (BIOS-less boot starts at 0x08000008)
//!   0x04  156 Nintendo logo
//!   0xA0  12  Game title
//!   0xAC  4   Game code
//!   0xB0  2   Maker code
//!   0xB2  1   Fixed value 0x96 (required)
//!   0xB3  1   Unit code / 0xB4 device type / 0xBC software version
//!   0xBD  1   Header checksum (two's complement of the 0xA0..0xBC sum)
//!
//! Save-type detection (SRAM/Flash/EEPROM) is a Phase 5 task; only the stub
//! string is kept here (C++ `Cartridge::saveType`).

/// Parsed cartridge header (C++ `struct Cartridge`).
#[derive(Debug, Clone)]
pub struct Cartridge {
    /// 0xA0, 12 chars.
    pub title: [u8; 12],
    /// 0xAC, 4 chars.
    pub game_code: [u8; 4],
    /// 0xB0, 2 chars.
    pub maker_code: [u8; 2],
    /// 0xB2 (must be 0x96).
    pub fixed: u8,
    /// 0xB3.
    pub unit: u8,
    /// 0xB4.
    pub device_type: u8,
    /// 0xBC.
    pub version: u8,
    /// 0xBD.
    pub header_checksum: u8,
    pub checksum_ok: bool,
    /// 0xB2 == 0x96.
    pub fixed_ok: bool,
    /// File has at least the header (0xC0 bytes).
    pub valid: bool,
    /// File size in bytes (the GBA header has NO ROM-size field; size =
    /// file length, verified empirically).
    pub rom_size: usize,
    /// Stub -- Phase 5 detects the real media (C++ `saveType`).
    pub save_type: String,
}

impl Default for Cartridge {
    fn default() -> Self {
        Cartridge {
            title: [0; 12],
            game_code: [0; 4],
            maker_code: [0; 2],
            fixed: 0,
            unit: 0,
            device_type: 0,
            version: 0,
            header_checksum: 0,
            checksum_ok: false,
            fixed_ok: false,
            valid: false,
            rom_size: 0,
            save_type: String::from("none"),
        }
    }
}

impl Cartridge {
    /// C++ `Cartridge::parse`. An empty ROM slice plays the role of the C++
    /// null-pointer guard (boot() returns before parse() when the load
    /// failed, so the null case is unreachable in practice).
    pub fn parse(&mut self, rom: &[u8]) {
        self.rom_size = rom.len();
        if rom.len() < 0xC0 {
            return;
        }
        self.valid = true;
        self.title.copy_from_slice(&rom[0xA0..0xAC]);
        self.game_code.copy_from_slice(&rom[0xAC..0xB0]);
        self.maker_code.copy_from_slice(&rom[0xB0..0xB2]);
        self.fixed = rom[0xB2];
        self.unit = rom[0xB3];
        self.device_type = rom[0xB4];
        self.version = rom[0xBC];
        self.header_checksum = rom[0xBD];
        self.fixed_ok = self.fixed == 0x96;
        let mut sum = 0u32;
        for i in 0xA0..=0xBCu32 {
            sum += rom[i as usize] as u32;
        }
        self.checksum_ok = (((!sum).wrapping_add(1)) & 0xFF) == self.header_checksum as u32;
    }

    /// Lossy title view (C++ NUL-terminated char array; NULs inside the 12
    /// bytes are kept as-is by the raw field, this trims at the first NUL
    /// like the C stdio `%s` output does).
    pub fn title_str(&self) -> String {
        let end = self.title.iter().position(|&b| b == 0).unwrap_or(12);
        String::from_utf8_lossy(&self.title[..end]).into_owned()
    }

    pub fn game_code_str(&self) -> String {
        let end = self.game_code.iter().position(|&b| b == 0).unwrap_or(4);
        String::from_utf8_lossy(&self.game_code[..end]).into_owned()
    }

    pub fn maker_code_str(&self) -> String {
        let end = self.maker_code.iter().position(|&b| b == 0).unwrap_or(2);
        String::from_utf8_lossy(&self.maker_code[..end]).into_owned()
    }
}
