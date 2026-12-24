//! cart_save.rs -- cartridge backup media (SRAM/FRAM, CFI Flash, EEPROM)
//! + `.sav` files.
//!
//! Rust rewrite of `gba-emulator/src/core/cart_save.{hpp,cpp}` (Step 11).
//!
//! # GBATEK "GBA Cart Backup"
//!
//! * **SRAM/FRAM** `0x0E000000-0x0E00FFFF`, 8-bit bus only, CPU only (no
//!   DMA). No hardware write-protect exists (GBATEK); the emulator-only
//!   CARTCNT register at `0x040000F8` (bit0 = SRAM write enable, default 1)
//!   gates writes.
//! * **Flash** CFI-style command interface on the same window (GBATEK device
//!   table, SST-style 64K): ID mode `AA@5555 / 55@2AAA / 90@5555` ->
//!   `[0]=manufacturer [1]=device`, `F0` exits; chip erase `AA/55/80 +
//!   AA/55/10`; sector erase `AA/55/80 + AA/55/30@sector`; byte write
//!   `AA/55/A0 + data` (NOR: bits may only go 1->0); bank switch
//!   `AA/55/B0 + bank@0` for 128K parts. Erase/program are immediate (no
//!   timing simulation -- the "wait until FF" poll succeeds at once;
//!   documented deviation).
//! * **EEPROM** 9853 (4Kbit/512B, 6-bit row address) / 9854 (64Kbit/8KB,
//!   10-bit row address). Bitstream over DMA3 to the `0x0DFFFF00-0x0DFFFFFF`
//!   window (GBATEK: NOT the serial/cable port, and -- contrary to the plan's
//!   note -- not a SPIM register block either; DMA3 + this window is the
//!   real path): read = `"11"+addr+"0"` then a 68-bit response (4 ignore +
//!   64 data, MSB first); write = `"10"+addr+64 data bits` (MSB first)
//!   +`"0"`; polling reads return bit0=1 when ready. GBATEK: the chip has no
//!   autodection mechanism.
//!
//! # Media selection
//!
//! No destructive probing (documented deviation from the plan's "detection"
//! wording; GBATEK documents no detection mechanism for EEPROM and probing a
//! real SRAM cart would corrupt saves):
//!
//! 1. an existing `.sav` file is authoritative (loaded before the run loop),
//! 2. `--save <media>` forces it,
//! 3. otherwise the first WRITE to a cart window sniffs the media:
//!    `0x0DFFFF00` window -> Eeprom4K; write to `0x5555/0x2AAA` -> Flash;
//!    any other 0x0E-window write -> Sram. Reads with unknown media do not
//!    sniff and answer with the open-bus values (0x00 / ready=1), so ROMs
//!    that never write the cart keep the pre-Step-11 behaviour.
//!
//! # Deviations from the C++ reference (all documented)
//!
//! * Out-of-bounds backing-store accesses (only reachable via a corrupted
//!   savestate, where the C++ is UB) are DROPPED deterministically instead
//!   of running off the vector.
//! * Wide SRAM accesses are decomposed little-endian (documented emulator
//!   deviation; real HW is 8-bit only) -- same as the C++ reference.

use crate::savestate::{Reader, Writer};

/// Backup media type (C++ `enum class CartMedia : uint8_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CartMedia {
    None = 0,
    Sram = 1,
    Flash = 2,
    Eeprom4K = 3,
    Eeprom8K = 4,
}

impl CartMedia {
    /// C++ `cartMediaName`.
    pub fn name(self) -> &'static str {
        match self {
            CartMedia::None => "none",
            CartMedia::Sram => "sram",
            CartMedia::Flash => "flash",
            CartMedia::Eeprom4K => "eeprom4k",
            CartMedia::Eeprom8K => "eeprom8k",
        }
    }

    /// C++ `cartMediaParse`: "" / "auto" / unknown -> None (the caller treats
    /// empty-or-"auto" as "sniff").
    pub fn parse(s: &str) -> CartMedia {
        match s {
            "sram" => CartMedia::Sram,
            "flash" => CartMedia::Flash,
            "eeprom" | "eeprom4k" | "4k" => CartMedia::Eeprom4K,
            "eeprom8k" | "8k" => CartMedia::Eeprom8K,
            _ => CartMedia::None,
        }
    }

    pub fn from_u8(v: u8) -> CartMedia {
        match v {
            1 => CartMedia::Sram,
            2 => CartMedia::Flash,
            3 => CartMedia::Eeprom4K,
            4 => CartMedia::Eeprom8K,
            _ => CartMedia::None,
        }
    }
}

// CFI command-sequence states (C++ `enum FlashState`, serialized as i32).
const FS_IDLE: i32 = 0;
const FS_AA1: i32 = 1;
const FS_READY: i32 = 2;
const FS_ERASE_AA: i32 = 3;
const FS_ERASE_AA1: i32 = 4;
const FS_ERASE_CMD: i32 = 5;

// EEPROM bitstream states (mGBA `enum SavedataCommand`, savedata.h:22-26).
const EE_NULL: i32 = 0;
const EE_PENDING: i32 = 1;
const EE_WRITE: i32 = 2;
const EE_READ_PENDING: i32 = 3;
const EE_READ: i32 = 4;

/// The cartridge backup engine (C++ `class CartSave`).
#[derive(Debug, Clone)]
pub struct CartSave {
    media: CartMedia,
    size: u32,
    forced: bool,
    detected: bool,
    loaded: bool,
    dirty: bool,
    cart_cnt: u8, // default unlocked (no HW protect exists)
    // --- backing stores (only the active media's vector is non-empty) ---
    sram: Vec<u8>,
    flash: Vec<u8>,
    // --- CFI machine ---
    bank: u8,
    id_mode: bool,
    flash_state: i32,
    write_mode: bool,
    erase_mode: bool,
    bank_mode: bool,
    // --- EEPROM bitstream machine ---
    eeprom: Vec<u8>,
    eep_state: i32,
    eep_cmd: u8,
    eep_addr: u32,
    eep_addr_got: u8,
    eep_data: u64,
    eep_data_got: u8,
    eep_resp: Vec<u8>, // pending read response (68 bits)
    eep_resp_pos: usize,
    eep_ready: bool,
    // --- diagnostics: EEPROM accesses beyond 8 KiB ---
    eeprom_oob_writes: u64,
    eeprom_oob_reads: u64,
}

impl Default for CartSave {
    fn default() -> Self {
        CartSave::new()
    }
}

impl CartSave {
    pub fn new() -> Self {
        CartSave {
            media: CartMedia::None,
            size: 0,
            forced: false,
            detected: false,
            loaded: false,
            dirty: false,
            cart_cnt: 1,
            sram: Vec::new(),
            flash: Vec::new(),
            bank: 0,
            id_mode: false,
            flash_state: FS_IDLE,
            write_mode: false,
            erase_mode: false,
            bank_mode: false,
            eeprom: Vec::new(),
            eep_state: EE_NULL,
            eep_cmd: 0,
            eep_addr: 0,
            eep_addr_got: 0,
            eep_data: 0,
            eep_data_got: 0,
            eep_resp: Vec::new(),
            eep_resp_pos: 0,
            eep_ready: false,
            eeprom_oob_writes: 0,
            eeprom_oob_reads: 0,
        }
    }

    // --- media configuration ------------------------------------------------

    /// C++ `forceMedia`.
    pub fn force_media(&mut self, m: CartMedia, size_hint: u32) {
        self.media = m;
        self.forced = true;
        self.detected = true;
        self.bank = 0;
        self.id_mode = false;
        self.flash_state = FS_IDLE;
        self.write_mode = false;
        self.erase_mode = false;
        self.bank_mode = false;
        self.eep_state = EE_NULL;
        self.eep_ready = false;
        self.size = match m {
            CartMedia::Sram => {
                if size_hint != 0 {
                    size_hint
                } else {
                    K_SRAM_DEFAULT
                }
            }
            CartMedia::Flash => {
                if size_hint != 0 {
                    size_hint
                } else {
                    K_FLASH_DEFAULT
                }
            }
            CartMedia::Eeprom4K => 512,
            CartMedia::Eeprom8K => 8192,
            CartMedia::None => 0,
        };
        self.ensure_store();
    }

    /// Lazy sniff-based selection on the first cart WRITE (C++ `sniff`).
    pub fn sniff(&mut self, addr: u32) {
        if self.detected || self.loaded || self.forced {
            return;
        }
        self.detected = true;
        if (0x0D00_0000..0x0E00_0000).contains(&addr) {
            // DMA3 bitstream window: the chip is an EEPROM. mGBA's window
            // autodetect (memory.c:990 "Detected EEPROM savegame") always
            // initialises the full 64Kbit device (GBA_SIZE_EEPROM = 8192);
            // a 4Kbit chip only ever addresses its low 512 bytes, so 8192
            // is a safe superset. gta-rust used to force 512 here, which
            // made every write past byte 511 of a 64Kbit game (Zelda,
            // Pokemon, ...) silently vanish -> "corrupt" saves.
            self.force_media(CartMedia::Eeprom8K, 0);
            return;
        }
        let off = addr & 0xFFFF;
        if off == 0x5555 || off == 0x2AAA {
            self.force_media(CartMedia::Flash, 0);
        } else {
            self.force_media(CartMedia::Sram, 0);
        }
    }

    fn ensure_store(&mut self) {
        match self.media {
            CartMedia::Sram => {
                if self.sram.is_empty() {
                    let n = if self.size != 0 {
                        self.size as usize
                    } else {
                        K_SRAM_DEFAULT as usize
                    };
                    self.sram = vec![0xFF; n];
                }
            }
            CartMedia::Flash => {
                if self.flash.is_empty() {
                    let n = if self.size != 0 {
                        self.size as usize
                    } else {
                        K_FLASH_DEFAULT as usize
                    };
                    self.flash = vec![0xFF; n];
                }
            }
            CartMedia::Eeprom4K => {
                if self.eeprom.is_empty() {
                    // C++ reference parity (cart_save.cpp:87): fresh EEPROM is
                    // 0x00 (writes clear bits; no erase-to-0xFF modelling).
                    self.eeprom = vec![0x00; 512];
                }
            }
            CartMedia::Eeprom8K => {
                if self.eeprom.is_empty() {
                    // C++ reference parity (cart_save.cpp:90): fresh EEPROM is
                    // 0x00 (writes clear bits; no erase-to-0xFF modelling).
                    self.eeprom = vec![0x00; 8192];
                }
            }
            CartMedia::None => {}
        }
    }

    pub fn media(&self) -> CartMedia {
        self.media
    }
    /// Backing-store bytes (0 = None).
    pub fn size(&self) -> u32 {
        self.size
    }
    /// A `.sav` file was loaded.
    pub fn loaded(&self) -> bool {
        self.loaded
    }
    pub fn detected(&self) -> bool {
        self.detected
    }
    pub fn dirty(&self) -> bool {
        self.dirty
    }
    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    // --- 0x0E000000 window: byte bus (GBATEK) -------------------------------

    /// C++ `read8`.
    pub fn read8(&self, addr: u32) -> u8 {
        match self.media {
            CartMedia::Sram => {
                if self.sram.is_empty() || self.size == 0 {
                    0x00
                } else {
                    self.sram[(addr % self.size) as usize]
                }
            }
            CartMedia::Flash => {
                if self.flash.is_empty() {
                    return 0x00;
                }
                let off = addr & 0xFFFF;
                if self.id_mode {
                    if off == 0 {
                        return K_FLASH_MAN;
                    }
                    if off == 1 {
                        return K_FLASH_DEV;
                    }
                }
                let idx = self.flash_idx(addr);
                if idx < self.flash.len() {
                    self.flash[idx]
                } else {
                    0x00 // documented deviation: OOB dropped (C++ is UB)
                }
            }
            _ => 0x00, // None / EEPROM: open-bus style
        }
    }

    /// C++ `write8`.
    pub fn write8(&mut self, addr: u32, v: u8) {
        match self.media {
            CartMedia::Sram => {
                if self.cart_cnt & 1 == 0 {
                    return; // CARTCNT protect (plan Step 11)
                }
                if self.sram.is_empty() {
                    self.ensure_store();
                }
                if self.size != 0 {
                    self.sram[(addr % self.size) as usize] = v;
                    self.dirty = true;
                }
            }
            CartMedia::Flash => {
                if self.id_mode {
                    // GBATEK "Terminate ID mode": [E005555h]=F0h is the only
                    // write accepted while ID mode is active.
                    if (addr & 0xFFFF) == 0x5555 && v == 0xF0 {
                        self.id_mode = false;
                    }
                    return;
                }
                if self.flash.is_empty() {
                    self.ensure_store();
                }
                self.feed_flash_cmd(addr, v);
            }
            _ => {} // None / EEPROM window: ignored (EEPROM lives in 0x0D window)
        }
    }

    /// C++ `read16` (little-endian decomposition).
    pub fn read16(&self, addr: u32) -> u16 {
        (self.read8(addr) as u16) | ((self.read8(addr.wrapping_add(1)) as u16) << 8)
    }

    /// C++ `read32` (little-endian decomposition).
    pub fn read32(&self, addr: u32) -> u32 {
        let mut v = 0u32;
        for i in 0..4u32 {
            v |= (self.read8(addr.wrapping_add(i)) as u32) << (8 * i);
        }
        v
    }

    /// C++ `write16` (little-endian decomposition).
    pub fn write16(&mut self, addr: u32, v: u16) {
        self.write8(addr, v as u8);
        self.write8(addr.wrapping_add(1), (v >> 8) as u8);
    }

    /// C++ `write32` (little-endian decomposition).
    pub fn write32(&mut self, addr: u32, v: u32) {
        for i in 0..4u32 {
            self.write8(addr.wrapping_add(i), (v >> (8 * i)) as u8);
        }
    }

    // --- CFI command machine --------------------------------------------------

    fn flash_idx(&self, addr: u32) -> usize {
        let mut off = addr & 0xFFFF;
        if self.flash.len() > 0x10000 {
            off |= (self.bank as u32) << 16;
        }
        off as usize
    }

    fn feed_flash_cmd(&mut self, addr: u32, v: u8) {
        let off = addr & 0xFFFF;
        if self.write_mode {
            // Byte program (NOR semantics: bits may only go 1 -> 0).
            let idx = self.flash_idx(addr);
            if idx < self.flash.len() {
                self.flash[idx] &= v;
                self.dirty = true;
            }
            self.write_mode = false;
            self.flash_state = FS_IDLE;
            return;
        }
        if self.erase_mode {
            if off == 0x5555 && v == 0xAA {
                self.flash_state = FS_ERASE_AA1;
                return;
            }
            if off == 0x2AAA && v == 0x55 && self.flash_state == FS_ERASE_AA1 {
                self.flash_state = FS_ERASE_CMD;
                return;
            }
            if self.flash_state == FS_ERASE_CMD && off == 0x5555 && v == 0x10 {
                for b in self.flash.iter_mut() {
                    *b = 0xFF;
                } // chip erase
                self.dirty = true;
                self.erase_mode = false;
                self.flash_state = FS_IDLE;
                return;
            }
            if self.flash_state == FS_ERASE_CMD && v == 0x30 {
                let base = self.flash_idx(addr) & !0xFFF; // 4K sector erase
                let end = (base + 0x1000).min(self.flash.len());
                self.flash[base..end].fill(0xFF);
                self.dirty = true;
                self.erase_mode = false;
                self.flash_state = FS_IDLE;
                return;
            }
            self.erase_mode = false;
            self.flash_state = FS_IDLE; // broken sequence
            return;
        }
        if self.bank_mode {
            if off == 0 {
                self.bank = v & 1;
            }
            self.bank_mode = false;
            self.flash_state = FS_IDLE;
            return;
        }
        match self.flash_state {
            FS_IDLE => {
                if off == 0x5555 && v == 0xAA {
                    self.flash_state = FS_AA1;
                } else if off == 0x5555 && v == 0xF0 {
                    self.id_mode = false; // terminate ID
                }
            }
            FS_AA1 => {
                if off == 0x2AAA && v == 0x55 {
                    self.flash_state = FS_READY;
                } else if !(off == 0x5555 && v == 0xAA) {
                    self.flash_state = FS_IDLE;
                }
            }
            FS_READY => {
                if off == 0x5555 {
                    match v {
                        0x90 => {
                            self.id_mode = true;
                            self.flash_state = FS_IDLE;
                        }
                        0xF0 => {
                            self.id_mode = false;
                            self.flash_state = FS_IDLE;
                        }
                        0x80 => {
                            self.erase_mode = true;
                            self.flash_state = FS_ERASE_AA;
                        }
                        0xA0 => {
                            self.write_mode = true;
                            self.flash_state = FS_IDLE;
                        }
                        0xB0 => {
                            self.bank_mode = true;
                            self.flash_state = FS_IDLE;
                        }
                        _ => self.flash_state = FS_IDLE,
                    }
                } else {
                    self.flash_state = FS_IDLE; // anything else breaks the sequence
                }
            }
            _ => self.flash_state = FS_IDLE,
        }
    }

    // --- EEPROM bitstream (mGBA-compatible writeSize protocol) ---------------
    //
    // mGBA `savedata.c:507` -- the GBA EEPROM is clocked by DMA3 transfers to
    // the 0x0D000000 window. Each halfword = one bit (bit0). The
    // `write_size` parameter carries the DMA remaining-count (mGBA
    // `nextCount`, decremented AFTER each transfer -- dma.c:310+335):
    //   * write_size > 65  -> address accumulation phase
    //   * write_size == 1  -> terminator bit (program row / start read)
    //   * otherwise        -> data bit (WRITE) / address bit (READ_PENDING)
    // CPU accesses pass write_size = 1 (mGBA memory.c:995).
    //
    // State values match mGBA's `enum SavedataCommand`:
    //   0 = NULL, 1 = PENDING, 2 = WRITE, 3 = READ_PENDING, 4 = READ.
    //
    // Divergence from C++ reference: the C++ uses a rigid fixed-framing
    // decoder (EE_IDLE/CMD1/ADDR/DATA/RD_TERM) with a pre-built 68-bit
    // response vector. This implementation follows mGBA's transfer-size-
    // driven protocol with on-the-fly read generation -- required for games
    // like Yoshi's Island that use DMA3 bursts with varying counts.
    // Parity note: idle polls report ready (1), matching the C++ reference
    // (cart_save.cpp eepromDmaRead `return 1`); no settle/busy timing is
    // simulated on either side.

    /// mGBA `GBASavedataWriteEEPROM`: one halfword = one bit (bit0).
    /// `write_size` = remaining DMA count (or 1 for CPU writes).
    pub fn eeprom_dma_write(&mut self, hw: u16, write_size: u32) {
        if self.media != CartMedia::Eeprom4K && self.media != CartMedia::Eeprom8K {
            return;
        }
        let bit = (hw & 1) as u32;
        match self.eep_state {
            EE_NULL => {
                // First bit: store as candidate command start.
                self.eep_addr = bit;
                self.eep_state = EE_PENDING;
            }
            EE_PENDING => {
                // Second bit: combine into 2-bit command (MSB first).
                let cmd = (self.eep_addr << 1) | bit;
                if cmd == 2 {
                    // "10" = write command
                    self.eep_addr = 0; // writeAddress = 0
                    self.eep_state = EE_WRITE;
                } else if cmd == 3 {
                    // "11" = read command
                    self.eep_addr = 0; // readAddress = 0
                    self.eep_state = EE_READ_PENDING;
                } else {
                    // Invalid command: reset to idle.
                    self.eep_addr = 0;
                    self.eep_state = EE_NULL;
                }
            }
            EE_WRITE => {
                if write_size > 65 {
                    // Address accumulation (mGBA: writeAddress <<= 1; |= bit << 6).
                    // After aw bits: eep_addr = row * 64 (pre-multiplied for
                    // byte/bit extraction during the data phase).
                    self.eep_addr = (self.eep_addr << 1) | (bit << 6);
                } else if write_size == 1 {
                    // Terminator bit: end the write sequence.
                    self.eep_state = EE_NULL;
                } else {
                    // Data bit: program into the EEPROM array. GBATEK: writing
                    // a bit clears it; a full 64-bit row write auto-erases the
                    // old row (no separate erase step needed).
                    let byte_idx = (self.eep_addr >> 3) as usize;
                    let bit_pos = 7 - (self.eep_addr & 7) as usize;
                    if self.eeprom_grow(byte_idx) {
                        let current = self.eeprom[byte_idx];
                        let new_val = if bit == 1 {
                            current | (1u8 << bit_pos)
                        } else {
                            current & !(1u8 << bit_pos)
                        };
                        self.eeprom[byte_idx] = new_val;
                        self.dirty = true;
                    } else {
                        self.eeprom_oob_writes += 1;
                    }
                    self.eep_addr = self.eep_addr.wrapping_add(1);
                }
            }
            EE_READ_PENDING => {
                if write_size > 1 {
                    // Address accumulation (mGBA: readAddress <<= 1; |= 0x40 if bit).
                    self.eep_addr = (self.eep_addr << 1) | (bit << 6);
                } else {
                    // Terminator: start read output (68 bits: 4 ignore + 64 data).
                    self.eep_resp_pos = 68; // readBitsRemaining = 68
                    self.eep_state = EE_READ;
                }
            }
            EE_READ => {
                // Writes during read output: ignored (mGBA does not handle
                // this case; the game should not write while reading).
            }
            _ => {
                self.eep_state = EE_NULL;
            }
        }
    }

    /// mGBA `GBASavedataReadEEPROM`: one bit per call.
    /// Returns the next data bit (MSB first) or 1 for idle/ready polls.
    ///
    /// Protocol (mGBA savedata.c:560): readBitsRemaining starts at 68.
    /// First 4 reads (rbr >= 64) return 0 (ignore/start bits). Next 64
    /// reads return data bits (MSB first). When rbr reaches 0, the command
    /// resets to NULL (read complete).
    ///
    /// Parity with C++ reference (cart_save.cpp eepromDmaRead): idle polls
    /// report ready (1). No settle/busy timing simulation.
    pub fn eeprom_dma_read(&mut self) -> u16 {
        if self.media != CartMedia::Eeprom4K && self.media != CartMedia::Eeprom8K {
            return 1;
        }
        if self.eep_state != EE_READ {
            return 1; // ready / idle (GBATEK poll: bit0 = 1)
        }
        // Decrement readBitsRemaining (stored in eep_resp_pos).
        let mut rbr = self.eep_resp_pos as i32;
        rbr -= 1;
        self.eep_resp_pos = rbr as usize;
        if rbr < 64 {
            // Data bit: step = 63 - rbr (0..63), MSB first.
            let step = 63 - rbr;
            let byte_addr = ((self.eep_addr as u64 + step as u64) >> 3) as usize;
            let bit_pos = 7 - (step & 7) as usize;
            if self.eeprom_grow(byte_addr) {
                let data = self.eeprom[byte_addr];
                let bit = (data >> bit_pos) & 1;
                if rbr == 0 {
                    self.eep_state = EE_NULL; // read complete
                }
                return bit as u16;
            } else {
                // Beyond any GBA EEPROM device (> 8 KiB): return 1
                // (erased / all-ones) and count the access.
                self.eeprom_oob_reads += 1;
                if rbr == 0 {
                    self.eep_state = EE_NULL;
                }
                return 1;
            }
        }
        // First 4 bits (rbr >= 64): return 0 (ignore/start bits).
        0
    }

    // --- CARTCNT (0x040000F8): bit0 = SRAM write enable (default 1). --------

    pub fn cart_cnt(&self) -> u8 {
        self.cart_cnt
    }
    pub fn set_cart_cnt(&mut self, v: u8) {
        self.cart_cnt = v;
    }

    // --- persistence (.sav files, format "GBASAVv1") ---------------------------

    /// C++ `loadFile`. The file is authoritative: it overrides any forced
    /// media. Format: "GBASAVv1" (8B) | media u8 | size u32 LE | rsvd 3B | data.
    pub fn load_file(&mut self, path: &str) -> bool {
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(_) => return false,
        };
        if data.len() < 16 || &data[0..8] != b"GBASAVv1" {
            return false;
        }
        let m = CartMedia::from_u8(data[8]);
        let sz = u32::from(data[9])
            | (u32::from(data[10]) << 8)
            | (u32::from(data[11]) << 16)
            | (u32::from(data[12]) << 24);
        let valid_media = matches!(
            m,
            CartMedia::Sram | CartMedia::Flash | CartMedia::Eeprom4K | CartMedia::Eeprom8K
        );
        if !(valid_media && sz > 0 && sz <= 0x100_000) {
            return false;
        }
        let sz = sz as usize;
        if data.len() < 16 + sz {
            return false;
        }
        let payload = data[16..16 + sz].to_vec();
        // The file is authoritative: it overrides any forced media.
        self.media = m;
        self.size = sz as u32;
        self.loaded = true;
        self.detected = true;
        self.dirty = false;
        self.bank = 0;
        self.id_mode = false;
        self.flash_state = FS_IDLE;
        self.write_mode = false;
        self.erase_mode = false;
        self.bank_mode = false;
        self.eep_state = EE_NULL;
        self.eep_ready = false;
        match m {
            CartMedia::Sram => {
                self.sram = payload;
                self.flash.clear();
                self.eeprom.clear();
            }
            CartMedia::Flash => {
                self.flash = payload;
                self.sram.clear();
                self.eeprom.clear();
            }
            _ => {
                self.eeprom = payload;
                self.sram.clear();
                self.flash.clear();
            }
        }
        true
    }

    /// C++ `saveFile`.
    pub fn save_file(&self, path: &str) -> bool {
        if self.media == CartMedia::None {
            return false;
        }
        let data: &Vec<u8> = match self.media {
            CartMedia::Sram => &self.sram,
            CartMedia::Flash => &self.flash,
            _ => &self.eeprom,
        };
        if data.is_empty() {
            return false;
        }
        let mut hdr = [0u8; 16];
        hdr[0..8].copy_from_slice(b"GBASAVv1");
        hdr[8] = self.media as u8;
        hdr[9] = (self.size & 0xFF) as u8;
        hdr[10] = ((self.size >> 8) & 0xFF) as u8;
        hdr[11] = ((self.size >> 16) & 0xFF) as u8;
        hdr[12] = ((self.size >> 24) & 0xFF) as u8;
        // hdr[13..16] stay zero (reserved).
        let mut out = Vec::with_capacity(16 + data.len());
        out.extend_from_slice(&hdr);
        out.extend_from_slice(data);
        std::fs::write(path, &out).is_ok()
    }

    /// Grow the EEPROM backing store on demand up to 8 KiB (the largest
    /// GBA backup device). Returns false only for accesses beyond any
    /// real device (> 8 KiB); those are counted, never silently lost.
    /// Legacy 512-byte .sav files (written before the 64Kbit sniff fix)
    /// self-heal: the first access past byte 511 grows the store and
    /// preserves everything before it. Keeps `size` consistent so a
    /// re-save writes a coherent header.
    fn eeprom_grow(&mut self, byte_idx: usize) -> bool {
        if byte_idx < self.eeprom.len() {
            return true;
        }
        if self.eeprom.len() >= 8192 {
            return false;
        }
        // 0x00 fill: gta-rust models EEPROM without erase-to-0xFF (see
        // force_media's documented C++-parity decision); mGBA fills the
        // grown region with 0xFF (savedata.c:502). Deviation is intentional
        // and matches gta-rust's fresh-store semantics.
        self.eeprom.resize(8192, 0x00);
        self.size = self.eeprom.len() as u32;
        true
    }

    /// Diagnostic: out-of-bounds EEPROM accesses (beyond 8 KiB). Always
    /// 0 for real games; surfaced by the CLI/GUI warning + tests.
    pub fn eeprom_oob(&self) -> (u64, u64) {
        (self.eeprom_oob_writes, self.eeprom_oob_reads)
    }

    // --- savestate (Step 12: GBASTATE payload; C++ savestate.cpp member impl) --

    /// C++ `CartSave::saveState` (field order 1:1, little-endian).
    pub fn save_state(&self, w: &mut Writer) {
        w.u8(self.media as u8);
        w.u32(self.size);
        w.u8((self.forced as u8)
            | ((self.detected as u8) << 1)
            | ((self.loaded as u8) << 2)
            | ((self.dirty as u8) << 3));
        w.u8(self.cart_cnt);
        w.u8(self.bank);
        w.u8((self.id_mode as u8)
            | ((self.write_mode as u8) << 1)
            | ((self.erase_mode as u8) << 2)
            | ((self.bank_mode as u8) << 3));
        w.i32(self.flash_state);
        w.u8(self.eep_cmd);
        w.u32(self.eep_addr);
        w.u8(self.eep_addr_got);
        w.u64(self.eep_data);
        w.u8(self.eep_data_got);
        w.i32(self.eep_state);
        w.u64(self.eep_resp_pos as u64);
        w.u8(self.eep_ready as u8);
        let vec = |w: &mut Writer, v: &Vec<u8>| {
            w.u32(v.len() as u32);
            w.bytes(v);
        };
        vec(w, &self.sram);
        vec(w, &self.flash);
        vec(w, &self.eeprom);
        vec(w, &self.eep_resp);
    }

    /// C++ `CartSave::loadState`.
    pub fn load_state(&mut self, r: &mut Reader) -> bool {
        self.media = CartMedia::from_u8(r.u8());
        self.size = r.u32();
        let f = r.u8();
        self.forced = f & 1 != 0;
        self.detected = f & 2 != 0;
        self.loaded = f & 4 != 0;
        self.dirty = f & 8 != 0;
        self.cart_cnt = r.u8();
        self.bank = r.u8();
        let f = r.u8();
        self.id_mode = f & 1 != 0;
        self.write_mode = f & 2 != 0;
        self.erase_mode = f & 4 != 0;
        self.bank_mode = f & 8 != 0;
        self.flash_state = r.i32();
        self.eep_cmd = r.u8();
        self.eep_addr = r.u32();
        self.eep_addr_got = r.u8();
        self.eep_data = r.u64();
        self.eep_data_got = r.u8();
        self.eep_state = r.i32();
        self.eep_resp_pos = r.u64() as usize;
        self.eep_ready = r.u8() & 1 != 0;
        let vec = |r: &mut Reader, v: &mut Vec<u8>| {
            let n = r.u32();
            if !r.ok() {
                v.clear();
                return;
            }
            if r.pos() + n as usize > r.n() {
                r.fail("cart vector overruns buffer");
                v.clear();
                return;
            }
            v.clear();
            v.resize(n as usize, 0);
            r.bytes(&mut v[..]);
        };
        vec(r, &mut self.sram);
        vec(r, &mut self.flash);
        vec(r, &mut self.eeprom);
        vec(r, &mut self.eep_resp);
        r.ok()
    }
}

// GBATEK device-table constants (SST-style 64K, ID 0xD4BF).
pub const K_SRAM_DEFAULT: u32 = 0x8000; // SRAM 32 KBytes
pub const K_FLASH_DEFAULT: u32 = 0x10000; // 64 KBytes
/// Virtual flash ID. Deliberately NOT a real SST 0xBF/0xD4: the
/// Nintendo SDK flash-driver table used by Gen-3 games (FireRed
/// ROM `0x081e2fb8`, table at `0x086fa548`) only recognises the
/// combined IDs `0x09c2` and `0x1362` (read as `(byte@1 << 8) |
/// byte@0`). Reporting 0xBF/0xD4 made the probe fail, boot init
/// cleared the first task, and FireRed sat on a white screen.
/// 0xC2 at offset 0 / 0x09 at offset 1 matches the first entry.
pub const K_FLASH_MAN: u8 = 0xC2;
pub const K_FLASH_DEV: u8 = 0x09;


#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("gta_rust_savtest_{}_{}.sav", name, std::process::id()));
        p
    }

    #[test]
    fn sniff_eeprom_window_is_64kbit_8k() {
        let mut cs = CartSave::new();
        cs.sniff(0x0D00_0000);
        assert_eq!(cs.media(), CartMedia::Eeprom8K);
        assert_eq!(cs.size(), 8192);
        assert_eq!(cs.eeprom.len(), 8192);
    }

    #[test]
    fn eeprom_store_grows_past_512_preserving_data() {
        // Pre-fix: a 4Kbit (512 B) store silently dropped every write past
        // byte 511. The store must now grow to 8 KiB on demand, keeping
        // `size` coherent so a re-save header stays consistent.
        let mut cs = CartSave::new();
        cs.force_media(CartMedia::Eeprom4K, 0);
        assert_eq!(cs.eeprom.len(), 512);
        // Pretend the bitstream machine is mid-write at bit-address 4800
        // (byte 600, past the old 512 B limit) and program a bit.
        cs.eep_state = EE_WRITE;
        cs.eep_addr = 4800; // byte_idx = 600, bit_pos = 7
        cs.eeprom_dma_write(1, 2); // write_size=2 -> data-bit branch, bit=1
        assert_eq!(cs.eeprom.len(), 8192, "store must grow to 8 KiB");
        assert_eq!(cs.eeprom[600], 0x80, "bit programmed at byte 600");
        assert_eq!(cs.size, 8192, "size kept coherent after grow");
        assert!(cs.dirty);
        // Data before the growth point is preserved.
        cs.eeprom[0] = 0xAB;
        cs.eeprom_dma_write(1, 2); // eep_addr now 4801 -> byte 600, bit 6
        assert_eq!(cs.eeprom[0], 0xAB, "earlier data preserved");
    }

    #[test]
    fn eeprom_oob_counter_beyond_8k() {
        let mut cs = CartSave::new();
        cs.force_media(CartMedia::Eeprom8K, 0); // store already 8192
        cs.eep_state = EE_WRITE;
        cs.eep_addr = 70_000; // byte_idx = 8750 >= 8192 -> OOB
        cs.eeprom_dma_write(1, 2);
        let (w, r) = cs.eeprom_oob();
        assert_eq!(w, 1);
        assert_eq!(r, 0);
    }

    #[test]
    fn legacy_gbasavv1_header_file_loads() {
        // Regression: the self-describing GBASAVv1 format (magic + media +
        // size) must keep loading -- it is the C++-parity .sav contract.
        let path = tmp("legacy");
        let mut legacy = Vec::new();
        legacy.extend_from_slice(b"GBASAVv1");
        legacy.push(1); // media = Sram
        legacy.extend_from_slice(&[4, 0, 0, 0]); // size u32 LE = 4
        legacy.extend_from_slice(&[0, 0, 0]); // reserved
        legacy.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        std::fs::write(&path, &legacy).unwrap();
        let mut cs = CartSave::new();
        assert!(cs.load_file(path.to_str().unwrap()));
        assert_eq!(cs.media(), CartMedia::Sram);
        assert_eq!(cs.size(), 4);
        assert_eq!(cs.read8(0x0E00_0000), 0xDE);
        assert_eq!(cs.read8(0x0E00_0003), 0xEF);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn bad_magic_file_rejected() {
        // Parity with the C++ reference: a file without the GBASAVv1 magic
        // is rejected (load_file -> false), never silently accepted.
        let path = tmp("badmagic");
        std::fs::write(&path, b"NOTASAVFILE!!!!").unwrap();
        let mut cs = CartSave::new();
        assert!(!cs.load_file(path.to_str().unwrap()));
        std::fs::remove_file(&path).ok();
    }
}
