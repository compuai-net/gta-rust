//! ppu.rs -- display processor (Rust rewrite of gba-emulator/src/core/
//! ppu.{hpp,cpp}, Steps 06+07). Phase 4.
//!
//! Timing (GBATEK "LCD Dimensions and Timings" / DISPSTAT / VCOUNT):
//!   frame  = 228 lines * 1232 cycles = 280,896 cycles (~59.73 Hz @16.78MHz)
//!   line   = 308 dots * 4 cycles; draw window ends at cycle 1004 (dot 251),
//!            HBlank = cycles 1004..1231.
//!   HBlank flag (DISPSTAT bit 1): set at cycle 1006 in EVERY line (GBATEK:
//!            "H-Blank flag is 0 for a total of 1006 cycles" -> high 226);
//!            the HBlank IRQ (DISPSTAT bit 4 enable -> IF bit 1) fires at
//!            cycle 1004 in visible lines only.
//!   VBlank flag (DISPSTAT bit 0): set in lines 160..226, NOT in 227, cleared
//!            at line 0; VBlank IRQ (bit 3 enable -> IF bit 0) on entry to
//!            line 160.  VCOUNT = current line (0..227).
//!   LYC (DISPSTAT bits 8-15) match -> V-Count flag (bit 2) + IRQ (bit 5
//!   enable -> IF bit 2).
//!
//! Rendered at HBlank start of each visible line -- never a whole-frame
//! VBlank shortcut (dot-accurate from the start, plan Step 06 risk register).
//!
//! Implemented (GBATEK-verified, 1:1 with the C++ reference):
//!   - Mode 0 (text BG0-3), mode 1 (text BG0/BG1; BG2 affine), mode 3
//!     (16-bit bitmap, 480 B/line), mode 4 (8-bit bitmap, 240 B/line stride,
//!     2 frames), mode 5 (160x128 16-bit bitmap, 320 B/line, 2 frames).
//!   - BG: BGCNT (priority/char base/color depth/screen base/size), map entry
//!     (tile 0-9, HFlip bit 10, VFlip bit 11, palette 12-15), 4/8bpp tiles,
//!     HOFS/VOFS scrolling with wraparound, 256x256..512x512 multi-area maps,
//!     backdrop = BG palette 0 color 0.
//!   - OBJ: OAM (attr0 Y/disable/mode/256c/shape, attr1 X/flips/size, attr2
//!     tile/priority/palette), 8x8..64x64 + rect shapes, 4/8bpp, 2D/1D tile
//!     mapping (DISPCNT bit 6), OBJ palette RAM, color 0 transparent,
//!     priority vs BG (OBJ wins ties per GBATEK) and vs OBJ (lower index
//!     wins ties).
//!   - Forced blank (DISPCNT bit 7) -> white line.
//!   - Windows WIN0/WIN1 + outside region (DISPCNT bits 13-14, WIN0H/V,
//!     WIN1H/V, WININ/WINOUT masks; WIN0 > WIN1 > outside priority; a layer
//!     shows only if BOTH its DISPCNT master bit and the region mask bit).
//!   - Color special effects -- brightness increase/decrease (BLDCNT mode
//!     2/3 + BLDY EVY 0..16) and alpha blending (mode 1, BLDCNT target-1
//!     over target-2 with BLDALPHA weights, mGBA `mColorMix5Bit`),
//!     gated by the region effect bit; backdrop (BD 1st-target bit 5)
//!     included.
//!   - Affine BG2/BG3 (modes 1/2): A-D matrices (s16 Q8.8), reference points
//!     (s32, bits 0-27), per-scanline origin = ref + line*(dmx,dmy), 1-byte
//!     map entries, 8bpp tiles, overflow wraparound (BGCNT bit 13) or
//!     transparency.
//!   - OBJ tile fetch wraps WITHIN the OBJ area (the SpongeBob BfBB fix,
//!     verified against the commercial ROM): modes 0-2 -> 0x10000/32K,
//!     modes 3-5 -> 0x14000/16K; `tileBase + (Nr*tileBytes % areaSize)`.
//!
//! NOT implemented (C++ documented deviations, kept): OBJ-window region
//! (DISPCNT bit 15 -- its pixels fall through to the outside region),
//! mosaic, mid-frame reference-point latching (pure
//! per-line model), CPU access windows (DISPCNT bit 5) not enforced, bitmap
//! layers get priority 3, mode-4 "OBJs behind bitmap" nuance not modelled,
//! out-of-range map/char addresses wrap within the flat 96K VRAM.
//!
//! FB words store the GBA BGR555 palette value (R bits 0-4, G 5-9, B
//! 10-14, bit 15 ignored); the front-ends map to RGB888 with R = bits
//! 0-4, B = bits 10-14 (GBATEK BGR555). The 2026-12-21 Crash debug
//! found R/B swapped in the CLI/GUI/golden converters (orange sprites
//! rendered blue); this comment used to state the swapped mapping.
//!
//! # Rust structure (documented divergence)
//!
//! C++ `Ppu` holds a `Bus*` backref (raised IRQs, DMA signals, registry /
//! palette / VRAM / OAM reads). In Rust the Machine owns the Ppu and passes
//! the bus explicitly: `step(&mut self, bus: &mut Bus, cycles)`. The Bus
//! keeps a small SYNC SNAPSHOT (`set_ppu_sync`, refreshed at the end of every
//! `step`) for DISPSTAT-flag/VCOUNT reads, because the C++ Bus reads the PPU
//! live through the same pointer. Observationally identical for every CPU
//! read (the PPU state only changes inside `step`, which runs between CPU
//! steps); the only reachable difference would be a DMA channel whose SOURCE
//! overlaps DISPSTAT/VCOUNT firing during HBlank/VBlank -- no golden ROM
//! does that (verified by the Phase 4 reference dumps).
//!
//! The rendering helpers are free functions over `(bus, arrays)` so the
//! framebuffer row (`&mut self.fb`) stays the only mutable PPU borrow.

use std::io::Write as _;

use crate::bus::Bus;

/// Cycles per scanline (308 dots * 4 master clocks). C++ `kLineCycles`.
pub const K_LINE_CYCLES: i32 = 1232;
/// Scanlines per frame (160 visible + 68 vblank). C++ `kLines`.
pub const K_LINES: i32 = 228;
/// Cycles per frame -- the golden runs are counted in these (280,896).
pub const K_FRAME_CYCLES: u64 = 280_896;
/// Draw window end = HBlank start (dot 251). C++ `kDrawEnd`.
pub const K_DRAW_END: i32 = 1004;
/// HBlank FLAG set cycle (flag high for 226 cycles). C++ `kHBlankFlag`.
pub const K_HBLANK_FLAG: i32 = 1006;
/// First VBlank line. C++ `kVBlankLine`.
pub const K_VBLANK_LINE: i32 = 160;
/// Forced-blank white (RGB555). C++ `kWhite`.
pub const K_WHITE: u32 = 0x7FFF;

/// Framebuffer geometry (C++ `Machine::kFbW/kFbH`).
pub const FB_W: usize = 240;
pub const FB_H: usize = 160;

/// Per-pixel window-region mask (C++ `Ppu::WinMask`; GBATEK "LCD I/O Window
/// Feature"): which BGs / OBJ / color special effects may be drawn here.
#[derive(Debug, Clone, Copy)]
pub struct WinMask {
    /// bit i = BGi allowed in this region.
    pub bg: u8,
    /// OBJ allowed.
    pub obj: bool,
    /// Color special effect allowed.
    pub effect: bool,
}

/// Text-mode BG layer merge state per pixel (C++ `Ppu::BgPixel`).
#[derive(Debug, Clone, Copy)]
pub struct BgPixel {
    pub opaque: bool,
    pub prio: u8,
    pub col: u16,
    /// BLDCNT mode-1 alpha-blending target-1 (bits 0-3) of the winning
    /// layer for this pixel (mGBA `FLAG_TARGET_1`).
    pub t1: bool,
    /// BLDCNT mode-1 alpha-blending target-2 (bits 8-11) of the winning
    /// layer for this pixel (mGBA `FLAG_TARGET_2`).
    pub t2: bool,
    /// Runner-up layer (the layer beneath the winner) -- needed to blend
    /// when the winner is target-1 and the runner-up is target-2
    /// (mGBA keeps both in the row flags). `run_opaque` is false when
    /// nothing was drawn beneath the winner.
    pub run_opaque: bool,
    pub run_prio: u8,
    pub run_col: u16,
    pub run_t2: bool,
}

/// OBJ merge state per pixel (C++ `renderObjs::ObjPx`).
#[derive(Debug, Clone, Copy)]
struct ObjPx {
    drawn: bool,
    prio: u8,
    col: u16,
    /// Alpha-blending target-1 of this OBJ pixel (mGBA `FLAG_TARGET_1`):
    /// BLDCNT bit 4 (target-1 OBJ) in mode 1, or an OBJ with mode 1
    /// (semi-transparent).
    pub t1: bool,
    /// BLDCNT mode-1 alpha-blending target-2 (bit 12) of this OBJ
    /// pixel: needed when the OBJ sits beneath a target-1 BG and the
    /// composite loop must mix the BG over it.
    pub t2: bool,
}

/// Size table (GBATEK): shape 0=square, 1=horizontal, 2=vertical.
/// C++ `kW[4][4]` / `kH[4][4]` (index 3 = prohibited -> w/h 0).
const KW: [[i32; 4]; 4] = [
    [8, 16, 32, 64],
    [16, 32, 32, 64],
    [8, 8, 16, 32],
    [0, 0, 0, 0],
];
const KH: [[i32; 4]; 4] = [
    [8, 16, 32, 64],
    [8, 8, 16, 32],
    [16, 32, 32, 64],
    [0, 0, 0, 0],
];

/// Display processor (C++ `struct Ppu` state half).
#[derive(Debug)]
pub struct Ppu {
    fb: [u32; FB_W * FB_H],
    line: i32,       // 0..227
    cyc: i32,        // 0..1231 within the line
    total: u32,      // cycles since reset (frame-budget drivers)
    flags: u16,      // DISPSTAT bits 0-2 (VBlank | HBlank | VCount)
    irq_done: bool,  // HBlank IRQ fired for the current line
    flag_done: bool, // HBlank flag set for the current line
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}


/// Raw-array state snapshot for the GBA_DUMP_LINE[_POST] hooks (no
/// read32/dma_drain side effects): exactly the state render_line reads.
fn dump_line_snapshot(bus: &Bus, path: &str, line: i32, when: &str) {
    let mut buf: Vec<u8> = Vec::new();
    buf.extend_from_slice(bus.iwram_bytes());
    buf.extend_from_slice(bus.ewram_bytes());
    buf.extend_from_slice(bus.vram_bytes());
    buf.extend_from_slice(bus.oam_bytes());
    for &w in bus.palette_words() {
        buf.extend_from_slice(&w.to_le_bytes());
    }
    buf.extend_from_slice(bus.io_bytes().get(..0x400).unwrap_or(&[]));
    if let Ok(mut f) = std::fs::File::create(path) {
        let _ = f.write_all(&buf);
        eprintln!("dump: wrote {} (line {} {})", path, line, when);
    }
}

impl Ppu {
    pub fn new() -> Self {
        Ppu {
            fb: [0; FB_W * FB_H],
            line: 0,
            cyc: 0,
            total: 0,
            flags: 0,
            irq_done: false,
            flag_done: false,
        }
    }

    /// C++ `Ppu::reset` (also the in-class initializers: everything zero).
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// C++ `Ppu::dispstatFlags` (bits 0-2).
    pub fn dispstat_flags(&self) -> u16 {
        self.flags & 0x0007
    }
    /// C++ `Ppu::line` (VCOUNT).
    pub fn line(&self) -> i32 {
        self.line
    }
    /// C++ `Ppu::fb`.
    pub fn fb(&self) -> &[u32; FB_W * FB_H] {
        &self.fb
    }
    pub fn fb_mut(&mut self) -> &mut [u32; FB_W * FB_H] {
        &mut self.fb
    }
    /// C++ `Ppu::totalCycles`.
    pub fn total_cycles(&self) -> u32 {
        self.total
    }

    /// C++ `Ppu::step(cycles)`: advance the timing state machine by `cycles`
    /// CPU cycles (call once per instruction with the instruction's cycle
    /// cost). Renders each visible line at its HBlank start, updates
    /// flags/VCOUNT and raises IF bits. At the end the DISPSTAT-flag/VCOUNT
    /// snapshot is synced into the Bus (Rust-structure divergence, see the
    /// module docs).
    pub fn step(&mut self, bus: &mut Bus, cycles: u32) {
        let mut cycles = cycles;
        while cycles > 0 {
            let mut take: i32;
            if self.cyc < K_DRAW_END {
                take = K_DRAW_END - self.cyc;
            } else if self.cyc < K_HBLANK_FLAG {
                take = K_HBLANK_FLAG - self.cyc;
            } else {
                take = K_LINE_CYCLES - self.cyc;
            }
            if (take as u32) > cycles {
                take = cycles as i32;
            }
            self.cyc += take;
            self.total = self.total.wrapping_add(take as u32);
            cycles -= take as u32;

            if !self.irq_done && self.cyc >= K_DRAW_END {
                self.irq_done = true;
                self.begin_hblank(bus);
            }
            if !self.flag_done && self.cyc >= K_HBLANK_FLAG {
                self.flag_done = true;
                self.flags |= 0x0002; // HBlank flag (all lines)
            }
            if self.cyc >= K_LINE_CYCLES {
                self.end_line(bus);
            }
        }
        // Rust-structure divergence (module docs): the C++ Bus reads the PPU
        // live; the Rust Bus keeps this snapshot for DISPSTAT/VCOUNT.
        bus.set_ppu_sync(self.dispstat_flags(), self.line);
    }

    /// C++ `Ppu::beginHBlank` (dot 251).
    fn begin_hblank(&mut self, bus: &mut Bus) {
        // Step 06: HBlank-timed DMA (all lines -- HBlank exists on every line).
        bus.dma_signal_hblank();
        // Render the visible line, then raise the HBlank IRQ (visible lines
        // only; the flag itself is set two cycles later, in all lines).
        if self.line < K_VBLANK_LINE {
            let line = self.line;
            // Env-gated per-line state snapshot (GBA_DUMP_LINE=<path>:<line>):
            // dump VRAM/OAM/palette/IO exactly as this line is about to render.
            // GBA_DUMP_LINE_POST=<path>:<line> takes the same snapshot AFTER
            // render_line (and after the HBlank IRQ), so a diff against the
            // pre-render dump reveals mid-line IO/VRAM writes (HBlank DMA,
            // IRQ handlers) that change what the next line sees.
            if let Ok(spec) = std::env::var("GBA_DUMP_LINE") {
                if let Some((path, want)) = spec.rsplit_once(':') {
                    if want.parse::<i32>().map_or(false, |w| w == line) {
                        dump_line_snapshot(bus, path, line, "pre");
                    }
                }
            }
            self.render_line(bus, line);
            // HBlank IRQ (enable = DISPSTAT bit 4) in visible lines only.
            if io16(bus, 0x04) & 0x0010 != 0 {
                bus.raise_irq(0x0002);
            }
            if let Ok(spec) = std::env::var("GBA_DUMP_LINE_POST") {
                if let Some((path, want)) = spec.rsplit_once(':') {
                    if want.parse::<i32>().map_or(false, |w| w == line) {
                        dump_line_snapshot(bus, path, line, "post");
                    }
                }
            }
        }
    }

    /// C++ `Ppu::endLine`.
    fn end_line(&mut self, bus: &mut Bus) {
        self.cyc -= K_LINE_CYCLES;
        self.irq_done = false;
        self.flag_done = false;
        let prev = self.line;
        self.line = (self.line + 1) % K_LINES;

        // HBlank flag: cleared at the start of every line (set again at 1006).
        self.flags &= !0x0002u16;

        // VBlank flag: set for lines 160..227 (GBATEK: 68 VBlank lines),
        // cleared for lines 0..159.
        if self.line >= K_VBLANK_LINE {
            self.flags |= 0x0001;
        } else {
            self.flags &= !0x0001u16;
        }

        // VBlank IRQ on entry into the VBlank period.
        if prev < K_VBLANK_LINE && self.line == K_VBLANK_LINE {
            if io16(bus, 0x04) & 0x0008 != 0 {
                bus.raise_irq(0x0001);
            }
            // Step 06: VBlank-timed DMA runs once per frame, here.
            bus.dma_signal_vblank();
        }

        // LYC match -> V-Count flag + IRQ (rising edge).
        let st = io16(bus, 0x04);
        let lyc = ((st >> 8) & 0xFF) as u32;
        let match_ = (self.line as u32) == lyc;
        let was_match = (self.flags & 0x0004) != 0;
        if match_ {
            self.flags |= 0x0004;
        } else {
            self.flags &= !0x0004u16;
        }
        if match_ && !was_match && (st & 0x0020) != 0 {
            bus.raise_irq(0x0004);
        }
    }

    /// C++ `Ppu::renderLine`.
    fn render_line(&mut self, bus: &Bus, line: i32) {
        let dc = io16(bus, 0x00);
        let row = &mut self.fb[line as usize * FB_W..][..FB_W];

        if dc & 0x0080 != 0 {
            // forced blank: white line
            for x in row.iter_mut() {
                *x = K_WHITE;
            }
            return;
        }
        let mode = (dc & 0x0007) as i32;
        let backdrop = pal16(bus, 0); // BG palette 0, color 0

        // Per-pixel window-region masks (all-allow when windowing off).
        let mut wm = [WinMask {
            bg: 0,
            obj: false,
            effect: false,
        }; FB_W];
        compute_win_masks(bus, line, dc, &mut wm);

        for x in row.iter_mut() {
            *x = backdrop as u32;
        }

        let mut px = [BgPixel {
            opaque: false,
            prio: 3,
            col: 0,
            t1: false,
            t2: false,
            run_opaque: false,
            run_prio: 3,
            run_col: 0,
            run_t2: false,
        }; FB_W];

        if mode == 0 {
            // Text mode: BG0-3 (DISPCNT bits 8-11 master enables).
            let bg_mask = ((dc >> 8) & 0x0F) as i32;
            for bg in 0..4 {
                if (bg_mask >> bg) & 1 != 0 {
                    render_text_bg(bus, bg, line, &wm, &mut px);
                }
            }
        } else if mode == 1 {
            // Mixed: BG0/BG1 text + BG2 affine (GBATEK BG-mode table).
            let bg_mask = ((dc >> 8) & 0x03) as i32;
            for bg in 0..2 {
                if (bg_mask >> bg) & 1 != 0 {
                    render_text_bg(bus, bg, line, &wm, &mut px);
                }
            }
            render_affine_bg(bus, 2, line, &wm, &mut px); // self-gates on bit 10
        } else if mode == 2 {
            // Affine mode: BG2 + BG3.
            render_affine_bg(bus, 2, line, &wm, &mut px);
            render_affine_bg(bus, 3, line, &wm, &mut px);
        } else if mode == 3 {
            // 16-bit bitmap at 0x06000000, 480 bytes/line, no transparency.
            for (x, slot) in px.iter_mut().enumerate() {
                let c = vram16(bus, line as u32 * 480 + x as u32 * 2);
                slot.opaque = true;
                slot.prio = 3;
                slot.col = c;
            }
        } else if mode == 4 {
            // Mode 4 (GBATEK "Bitmap based Modes"): 240x160, 8bpp (256
            // colours), 2 frames selected by DISPCNT bit 4 (Frame 0 @ VRAM
            // 0x0000, Frame 1 @ 0xA000). Line stride is 240 bytes (was
            // wrongly 160 = mode-5 width -> diagonal smear on real games).
            let frame = if (dc >> 4) & 1 != 0 { 0xA000u32 } else { 0 };
            for (x, slot) in px.iter_mut().enumerate() {
                let idx = vram8(bus, frame + line as u32 * 240 + x as u32);
                if idx == 0 {
                    continue; // transparent -> backdrop
                }
                slot.opaque = true;
                slot.prio = 3;
                slot.col = pal16(bus, idx as u32 * 2);
            }
        } else {
            // Mode 5: 160x128 16-bit bitmap, 2 frames; right 80 px = backdrop.
            let frame = if (dc >> 4) & 1 != 0 { 0xA000u32 } else { 0 };
            for (x, slot) in px.iter_mut().take(160).enumerate() {
                let c = vram16(bus, frame + line as u32 * 320 + x as u32 * 2);
                slot.opaque = true;
                slot.prio = 3;
                slot.col = c;
            }
        }

        render_objs(bus, line, mode, &wm, backdrop, &px, row);
    }

    /// Test hook: render one line immediately, ignoring timing.
    /// C++ `Ppu::renderLineNow`.
    pub fn render_line_now(&mut self, bus: &Bus, line: i32) {
        self.render_line(bus, line);
    }
}

// ------------------------------------------------------------ raw reads
// C++ `Ppu::io16/pal16/vram16/vram8` -- raw registry/memory reads (no trace
// spam -- PPU-internal). Free functions over the Bus raw accessors because
// the Bus cannot hand out `&self` while rendering holds a framebuffer row.

/// C++ `Ppu::io16(off)` -- MMIO registry bytes (off = addr - 0x04000000).
fn io16(bus: &Bus, off: u32) -> u16 {
    let io = bus.io_bytes();
    u16::from(io[off as usize]) | (u16::from(io[off as usize + 1]) << 8)
}

/// C++ `Ppu::pal16` -- palette RAM offset 0..0x3FF.
fn pal16(bus: &Bus, pal_off: u32) -> u16 {
    bus.palette_words()[((pal_off & 0x3FF) >> 1) as usize]
}

/// C++ `Ppu::vram16` -- flat 96K VRAM offset (wraps within the area).
/// NOTE: the C++ reads `v[o+1]` unguarded; every caller passes an EVEN
/// offset, so `o+1 <= 0x17FFF` always -- the `get` fallback below only
/// covers the (unreachable) odd-end-of-VRAM UB case without panicking.
fn vram16(bus: &Bus, vram_off: u32) -> u16 {
    let v = bus.vram_bytes();
    let o = (vram_off % 0x18000) as usize;
    let lo = u16::from(v[o]);
    let hi = u16::from(v.get(o + 1).copied().unwrap_or(0));
    lo | (hi << 8)
}

/// C++ `Ppu::vram8` -- flat 96K VRAM offset (wraps within the area).
fn vram8(bus: &Bus, vram_off: u32) -> u8 {
    bus.vram_bytes()[(vram_off % 0x18000) as usize]
}

// ------------------------------------------------------------- rendering

/// Window feature + color special effects (GBATEK "LCD I/O Window Feature").
/// C++ `Ppu::computeWinMasks`.
fn compute_win_masks(bus: &Bus, line: i32, dc: u16, out: &mut [WinMask; FB_W]) {
    if (dc & 0xE000) == 0 {
        // windowing disabled: allow all
        for x in out.iter_mut() {
            x.bg = 0xF;
            x.obj = true;
            x.effect = true;
        }
        return;
    }
    let w0h = io16(bus, 0x40);
    let w1h = io16(bus, 0x42);
    let w0v = io16(bus, 0x44);
    let w1v = io16(bus, 0x46);
    let winin = io16(bus, 0x48);
    let winout = io16(bus, 0x4A);
    // WINxH: bits 8-15 = X1 (left), bits 0-7 = X2 (rightmost + 1). Garbage
    // X2>240 or X1>X2 -> X2=240 (GBATEK).  WINxV: Y1 (top) / Y2 (bottom+1).
    let x10 = ((w0h >> 8) & 0xFF) as i32;
    let mut x20 = (w0h & 0xFF) as i32;
    if x20 > 240 || x10 > x20 {
        x20 = 240;
    }
    let y10 = ((w0v >> 8) & 0xFF) as i32;
    let mut y20 = (w0v & 0xFF) as i32;
    if y20 > 160 || y10 > y20 {
        y20 = 160;
    }
    let x11 = ((w1h >> 8) & 0xFF) as i32;
    let mut x21 = (w1h & 0xFF) as i32;
    if x21 > 240 || x11 > x21 {
        x21 = 240;
    }
    let y11 = ((w1v >> 8) & 0xFF) as i32;
    let mut y21 = (w1v & 0xFF) as i32;
    if y21 > 160 || y11 > y21 {
        y21 = 160;
    }
    let w0en = (dc >> 13) & 1 != 0;
    let w1en = (dc >> 14) & 1 != 0;
    for (x, slot) in out.iter_mut().enumerate() {
        let x = x as i32;
        // 0=WIN0, 1=WIN1, 2=outside
        let region = if w0en && x >= x10 && x < x20 && line >= y10 && line < y20 {
            0
        } else if w1en && x >= x11 && x < x21 && line >= y11 && line < y21 {
            1
        } else {
            2
        };
        if region == 0 {
            slot.bg = (winin & 0xF) as u8;
            slot.obj = (winin >> 4) & 1 != 0;
            slot.effect = (winin >> 5) & 1 != 0;
        } else if region == 1 {
            slot.bg = ((winin >> 8) & 0xF) as u8;
            slot.obj = (winin >> 12) & 1 != 0;
            slot.effect = (winin >> 13) & 1 != 0;
        } else {
            slot.bg = (winout & 0xF) as u8;
            slot.obj = (winout >> 4) & 1 != 0;
            slot.effect = (winout >> 5) & 1 != 0;
        }
    }
}

/// Brightness color special effect (modes 2/3). C++ `Ppu::applyFade`.
/// col is RGB555 (R 0-4, G 5-9, B 10-14); each channel is moved toward
/// white (mode 2) / black (mode 3) by EVY/16 and clamped to 0..31.
fn apply_fade(col: u16, mode: i32, evy: i32) -> u16 {
    let mut r = (col & 0x1F) as i32;
    let mut g = ((col >> 5) & 0x1F) as i32;
    let mut b = ((col >> 10) & 0x1F) as i32;
    if mode == 2 {
        // brightness increase
        r += ((31 - r) * evy) >> 4;
        g += ((31 - g) * evy) >> 4;
        b += ((31 - b) * evy) >> 4;
    } else {
        // mode 3: brightness decrease
        r -= (r * evy) >> 4;
        g -= (g * evy) >> 4;
        b -= (b * evy) >> 4;
    }
    r = r.clamp(0, 31);
    g = g.clamp(0, 31);
    b = b.clamp(0, 31);
    ((b << 10) | (g << 5) | r) as u16
}

/// mGBA `mColorMix5Bit` (include/mgba-util/image.h, COLOR_16_BIT /
/// 5-5-5 build): per-channel weighted average, weights clamped by the
/// caller, integer division by 16, channels saturated at 31. The
/// overflow-clamp branches in the C code can only fire when the weights
/// sum to more than 16 (GBATEK alpha weights can sum to 32), so they are
/// kept as exact saturations here.
fn mix5bit(wa: i32, a: u16, wb: i32, b: u16) -> u16 {
    let mix = |x: u16, y: u16, shift: u32| -> u16 {
        let mut v = ((((x >> shift) & 0x1F) as i32 * wa + ((y >> shift) & 0x1F) as i32 * wb) / 16)
            .clamp(0, 31);
        v = v & 0x1F;
        (v << shift) as u16
    };
    mix(a, b, 0) | mix(a, b, 5) | mix(a, b, 10)
}

/// Read the BLDCNT / BLDALPHA registers and derive the alpha-blend
/// parameters for this line (mGBA `WriteBLDCNT` / `GBA_REG_BLDALPHA`):
/// weights are clamped to 16. `t1`/`t2` are the 6-bit target masks
/// (bits 0-5: BG0-3, OBJ, backdrop) of the 1st / 2nd target groups.
/// `alpha` is true only for BLDCNT mode 1; modes 2/3 (brightness) are
/// handled separately by `apply_fade`.
struct Blend {
    alpha: bool,
    blda: i32,
    bldb: i32,
    t1: u16,
    t2: u16,
}
fn blend_state(bus: &Bus) -> Blend {
    let bldcnt = io16(bus, 0x50);
    let bld = io16(bus, 0x52);
    let mut blda = (bld & 0x1F) as i32;
    let mut bldb = ((bld >> 8) & 0x1F) as i32;
    if blda > 16 { blda = 16; }
    if bldb > 16 { bldb = 16; }
    Blend {
        alpha: ((bldcnt >> 6) & 3) == 1,
        blda,
        bldb,
        t1: bldcnt & 0x3F,
        t2: (bldcnt >> 8) & 0x3F,
    }
}
/// Target-1 membership of BG `bg` (bits 0-3) / OBJ (bit 4) / backdrop (bit 5).
fn blend_t1(bl: &Blend, layer: u32) -> bool {
    bl.alpha && (bl.t1 >> layer) & 1 != 0
}
fn blend_t2(bl: &Blend, layer: u32) -> bool {
    bl.alpha && (bl.t2 >> layer) & 1 != 0
}

/// C++ `Ppu::renderTextBg`.
fn render_text_bg(bus: &Bus, bg: i32, line: i32, wm: &[WinMask; FB_W], px: &mut [BgPixel; FB_W]) {
    let dc = io16(bus, 0x00);
    if (dc >> (8 + bg)) & 1 == 0 {
        return; // BG disabled (DISPCNT master)
    }
    let cnt = io16(bus, 8 + 2 * bg as u32); // BGCNT
    let prio = (cnt & 0x3) as i32;
    let char_base = ((cnt >> 2) & 0x3) as u32; // 16K blocks
    let c256 = (cnt >> 7) & 1 != 0;
    let screen_base = ((cnt >> 8) & 0x1F) as u32; // 2K units
    let size = ((cnt >> 14) & 0x3) as i32;
    let hofs = u32::from(io16(bus, 0x10 + 4 * bg as u32)) & 0x1FF;
    let vofs = u32::from(io16(bus, 0x12 + 4 * bg as u32)) & 0x1FF;

    let area_w = if size == 1 || size == 3 { 512 } else { 256 };
    let area_h = if size == 2 || size == 3 { 512 } else { 256 };
    let map_base = screen_base * 0x800; // VRAM offset
    let char_addr = char_base * 0x4000; // VRAM offset

    // Brightness color special effect for this BG (1st-target bits 0-3;
    // mode 2 = brighten, 3 = darken), gated per-pixel by the region effect.
    let bldcnt = io16(bus, 0x50);
    let fmode = ((bldcnt >> 6) & 3) as i32;
    let is_tgt = (bldcnt >> bg) & 1 != 0;
    let mut evy = (io16(bus, 0x54) & 0x1F) as i32;
    if evy > 16 {
        evy = 16;
    }
    let do_fade = is_tgt && (fmode == 2 || fmode == 3);
    // Alpha blending (BLDCNT mode 1) target flags of this layer.
    let bl = blend_state(bus);
    let bg_t1 = blend_t1(&bl, bg as u32);
    let bg_t2 = blend_t2(&bl, bg as u32);

    for (sx, slot_wm) in wm.iter().enumerate() {
        // The pixel's window region must allow this BG.
        if (slot_wm.bg >> bg) & 1 == 0 {
            continue;
        }
        let ax = (sx as i32 + hofs as i32) % area_w;
        let ay = (line + vofs as i32) % area_h;
        // Multi-area maps: SC0 at base, SC1 at +800h, SC2 +1000h, SC3 +1800h.
        let aoff: u32 = if size == 1 {
            if ax >= 256 {
                0x800
            } else {
                0
            }
        } else if size == 2 {
            if ay >= 256 {
                0x800
            } else {
                0
            }
        } else if size == 3 {
            (if ay >= 256 { 0x1000 } else { 0 }) + (if ax >= 256 { 0x800 } else { 0 })
        } else {
            0
        };
        let tx = (ax % 256) / 8;
        let ty = (ay % 256) / 8;
        let entry = vram16(bus, map_base + aoff + (ty * 32 + tx) as u32 * 2);
        // GBATEK "Screen Entry": tile number is 10 bits (0-9) for text BGs in BOTH depths; only affine BGs use 8-bit entries. The old c256 branch masked with 0xFF and fetched tile (n & 0xFF) instead of n -- Crash BG0 tree trunks (tiles 256..511) rendered as random blocks.
        let tile_no = entry & 0x3FF;
        let hflip = (entry >> 10) & 1 != 0;
        let vflip = (entry >> 11) & 1 != 0;
        let pal_no = ((entry >> 12) & 0xF) as i32;
        let mut lx = ax % 8;
        let mut ly = ay % 8;
        if hflip {
            lx = 7 - lx;
        }
        if vflip {
            ly = 7 - ly;
        }
        let ta = char_addr + tile_no as u32 * if c256 { 64 } else { 32 };
        let idx = if c256 {
            vram8(bus, ta + ly as u32 * 8 + lx as u32) as i32
        } else {
            let b = vram8(bus, ta + ly as u32 * 4 + (lx / 2) as u32);
            if lx & 1 != 0 {
                (b >> 4) as i32
            } else {
                (b & 0xF) as i32
            }
        };
        if idx == 0 {
            continue; // transparent
        }
        let mut col = pal16(
            bus,
            (if c256 { 0 } else { pal_no * 32 }) as u32 + idx as u32 * 2,
        );
        if do_fade && slot_wm.effect {
            col = apply_fade(col, fmode, evy);
        }
        // Merge: strictly higher priority wins; equal -> lower BG number
        // (scanned first) wins (GBATEK: BG0 highest ... BG3 lowest).
        // The displaced layer is kept as the runner-up so alpha blending
        // can mix the winner over it (mGBA keeps both flags in the row).
        let p = &mut px[sx];
        if !p.opaque || prio < p.prio as i32 {
            if p.opaque {
                p.run_opaque = true;
                p.run_prio = p.prio;
                p.run_col = p.col;
                p.run_t2 = p.t2;
            }
            p.opaque = true;
            p.prio = prio as u8;
            p.col = col;
            p.t1 = bg_t1;
            p.t2 = bg_t2;
        }
    }
}

/// C++ `Ppu::renderAffineBg` -- 8bpp tiles, 1-byte map entries (GBATEK:
/// rot/scal is always 256 colours / 1 palette).
fn render_affine_bg(bus: &Bus, bg: i32, line: i32, wm: &[WinMask; FB_W], px: &mut [BgPixel; FB_W]) {
    let dc = io16(bus, 0x00);
    if (dc >> (8 + bg)) & 1 == 0 {
        return; // BG disabled (DISPCNT master)
    }
    let cnt = io16(bus, 8 + 2 * bg as u32); // BGCNT
    let prio = (cnt & 0x3) as i32;
    let char_base = ((cnt >> 2) & 0x3) as u32; // 16K blocks
    let wrap = (cnt >> 13) & 1 != 0; // BG2/3: overflow wraparound
    let size = ((cnt >> 14) & 0x3) as i32;
    let map_px = 128i32 << size; // 128..1024 pixels
    let tiles = (map_px >> 3) as u32; // 16..128 tiles per row
    let map_base = ((cnt >> 8) & 0x1F) as u32 * 0x800; // VRAM offset
    let char_addr = char_base * 0x4000; // VRAM offset

    // Affine parameters (GBATEK 0x20-0x36): s16, 8-bit fractional portion.
    let pbase = if bg == 2 { 0x20u32 } else { 0x30 };
    let pa = io16(bus, pbase) as i16 as i32;
    let pb = io16(bus, pbase + 2) as i16 as i32;
    let pc = io16(bus, pbase + 4) as i16 as i32;
    let pd = io16(bus, pbase + 6) as i16 as i32;
    // Reference points (GBATEK 0x28-0x3E): s32, bits 0-27 used (8 fractional,
    // 19 integer, 1 sign); source position of the pixel at the display's
    // upper left. Internal-register model: line y origin = ref + y*(dmx,dmy).
    let bx = (io16(bus, pbase + 8) as u32 | ((io16(bus, pbase + 10) as u32) << 16)) as i32;
    let by = (io16(bus, pbase + 12) as u32 | ((io16(bus, pbase + 14) as u32) << 16)) as i32;
    // C++ computes these in int32 (UB on overflow); wrapping keeps the Rust
    // debug build panic-free with identical results for every sane input.
    let base_x = bx.wrapping_add(pb.wrapping_mul(line));
    let base_y = by.wrapping_add(pd.wrapping_mul(line));

    // Brightness color special effect (same gating as renderTextBg).
    let bldcnt = io16(bus, 0x50);
    let fmode = ((bldcnt >> 6) & 3) as i32;
    let is_tgt = (bldcnt >> bg) & 1 != 0;
    let mut evy = (io16(bus, 0x54) & 0x1F) as i32;
    if evy > 16 {
        evy = 16;
    }
    let do_fade = is_tgt && (fmode == 2 || fmode == 3);
    // Alpha blending (BLDCNT mode 1) target flags of this layer.
    let bl = blend_state(bus);
    let bg_t1 = blend_t1(&bl, bg as u32);
    let bg_t2 = blend_t2(&bl, bg as u32);

    for (sx, slot_wm) in wm.iter().enumerate() {
        // The pixel's window region must allow this BG.
        if (slot_wm.bg >> bg) & 1 == 0 {
            continue;
        }
        let sxf = base_x.wrapping_add(pa.wrapping_mul(sx as i32));
        let syf = base_y.wrapping_add(pc.wrapping_mul(sx as i32));
        let mut src_x = sxf >> 8; // arithmetic shift = floor
        let mut src_y = syf >> 8;
        if wrap {
            let m = map_px - 1;
            src_x &= m; // power-of-two modulo
            src_y &= m;
        } else if (src_x as u32) >= (map_px as u32) || (src_y as u32) >= (map_px as u32) {
            continue; // transparent -> backdrop
        }
        let tx = (src_x >> 3) as u32;
        let ty = (src_y >> 3) as u32;
        let tile_no = vram8(bus, map_base + ty * tiles + tx) as i32;
        let ta = char_addr + tile_no as u32 * 64; // 8bpp: 64 B/tile
        let idx = vram8(bus, ta + (src_y & 7) as u32 * 8 + (src_x & 7) as u32) as i32;
        if idx == 0 {
            continue; // transparent
        }
        let mut col = pal16(bus, idx as u32 * 2); // 256 colours / 1 palette
        if do_fade && slot_wm.effect {
            col = apply_fade(col, fmode, evy);
        }
        // Merge: strictly higher priority wins; equal -> lower BG number wins.
        // The displaced layer is kept as the runner-up for alpha blending.
        let p = &mut px[sx];
        if !p.opaque || prio < p.prio as i32 {
            if p.opaque {
                p.run_opaque = true;
                p.run_prio = p.prio;
                p.run_col = p.col;
                p.run_t2 = p.t2;
            }
            p.opaque = true;
            p.prio = prio as u8;
            p.col = col;
            p.t1 = bg_t1;
            p.t2 = bg_t2;
        }
    }
}

/// C++ `Ppu::renderObjs`. The row-composite loop at the end runs ALWAYS (BG/
/// bitmap pixels must reach the framebuffer even with OBJs disabled); only
/// the OBJ scan is gated by DISPCNT bit 12.
fn render_objs(
    bus: &Bus,
    line: i32,
    mode: i32,
    wm: &[WinMask; FB_W],
    backdrop: u16,
    bg_px: &[BgPixel; FB_W],
    row: &mut [u32],
) {
    let dc = io16(bus, 0x00);
    let obj_enabled = (dc >> 12) & 1 != 0;
    let mapping_1d = (dc >> 6) & 1 != 0;

    // Brightness color special effect for OBJ (1st-target bit 4) and backdrop
    // (bit 5), gated per-pixel by the region effect bit.
    let bldcnt = io16(bus, 0x50);
    let fmode = ((bldcnt >> 6) & 3) as i32;
    let obj_tgt = (bldcnt >> 4) & 1 != 0;
    let bd_tgt = (bldcnt >> 5) & 1 != 0;
    let mut evy = (io16(bus, 0x54) & 0x1F) as i32;
    if evy > 16 {
        evy = 16;
    }
    let obj_fade = obj_tgt && (fmode == 2 || fmode == 3);
    let bd_fade = bd_tgt && (fmode == 2 || fmode == 3);
    // Alpha blending (BLDCNT mode 1): OBJ target flags. A semi-transparent
    // OBJ (attr0 bits 10-11 == 1) is always target-1 (mGBA
    // `GBAObjAttributesAGetMode == OBJ_MODE_SEMITRANSPARENT`); any OBJ is
    // target-1 when BLDCNT bit 4 is set. The final composite loop blends
    // when the upper layer is target-1 and the layer beneath is target-2.
    let bl = blend_state(bus);
    let obj_t1_flag = blend_t1(&bl, 4);
    let obj_t2_flag = blend_t2(&bl, 4);
    let bd_t2_flag = blend_t2(&bl, 5);

    let mut opx = [ObjPx {
        drawn: false,
        prio: 3,
        col: 0,
        t1: false,
        t2: false,
    }; FB_W];

    // OBJ tile area (GBATEK): modes 0-2 -> 0x10000-0x17FFF (32K), modes 3-5
    // -> 0x14000-0x17FFF (16K, the rest is the bitmap frame). Tile fetches
    // wrap WITHIN the area (the SpongeBob BfBB fix, 2026-12-13: a linear
    // 0x14000+num*32 walked off the end of VRAM for num>=512 and wrapped
    // into the BG bitmap -> striped garbage text).
    let (tile_base, tile_area) = if mode <= 2 {
        (0x10000u32, 0x8000u32)
    } else {
        (0x14000u32, 0x4000u32)
    };

    let oam = bus.oam_bytes();
    if obj_enabled {
        for n in 0..128 {
            let o = &oam[n * 8..n * 8 + 6];
            let a0 = u16::from(o[0]) | (u16::from(o[1]) << 8);
            let a1 = u16::from(o[2]) | (u16::from(o[3]) << 8);
            let a2 = u16::from(o[4]) | (u16::from(o[5]) << 8);
            if a0 & 0x0100 == 0 && a0 & 0x0200 != 0 {
                continue; // bit 9: OBJ disabled (only when not transformed)
            }
            // When bit 8 is set, bit 9 is DoubleSize, not Disable.
            // Transformed (rotation/scaling) sprites are drawn by the
            // affine branch below; the normal branch handles the rest.
            let shape = ((a0 >> 14) & 3) as usize;
            let sc = ((a1 >> 14) & 3) as usize;
            let w = KW[shape][sc];
            let h = KH[shape][sc];
            if w == 0 {
                continue; // shape 3 = prohibited
            }
            let x = ((a1 & 0x1FF) as i32) << 23 >> 23; // 9-bit signed
            // Y gate (mGBA GBAVideoRendererCleanOAM +
            // GBAVideoSoftwareRendererPreprocessSpriteLayer): the height
            // is DOUBLED for transformed sprites, y wraps at 256, and
            // the gate `line < y || line >= y + height` applies to ALL
            // sprites. The affine branch re-derives in_y from the raw Y.
            let transformed = a0 & 0x0100 != 0;
            let total_h = if transformed {
                h << ((a0 >> 9) & 1)
            } else {
                h
            };
            let mut y = (a0 & 0xFF) as i32;
            if y + total_h > 256 {
                y -= 256;
            }
            if line < y || line >= y + total_h {
                continue;
            }
            let tile = (a2 & 0x3FF) as u32;
            let prio = ((a2 >> 10) & 3) as i32;
            let pal = ((a2 >> 12) & 0xF) as u32;
            let c256 = (a0 >> 13) & 1 != 0;
            let pbase = 0x200u32 + (if c256 { 0 } else { pal * 32 }); // palette RAM

            if transformed {
                // Rotation/scaling (GBATEK "Objects"): the sprite is
                // drawn with the affine matrix of its attr1 bits 9-13,
                // doubled in size
                // when attr0 bit 9 is set. Ported 1:1 from mGBA
                // `GBAVideoSoftwareRendererPreprocessSprite`
                // (transformed branch).
                let total_w = w << ((a0 >> 9) & 1);
                let total_h = h << ((a0 >> 9) & 1);
                let mat_idx = ((a1 >> 9) & 0x1F) as usize;
                // OAM is a SINGLE 1 KiB array (mGBA `GBAOAM` union:
                // `obj[128]` overlays `mat[32]`). Matrix k is interleaved
                // in entries k*4..k*4+3: pa at k*32+6, pb at +14,
                // pc at +22, pd at +30. Reading OAM+0x400 instead always
                // returned zero (that half does not exist), which made
                // every transformed sprite sample one centre texel on
                // every line -- the vertical colour bars in the
                // Vicarious-Visions intro.
                let mb0 = mat_idx * 32;
                let ma = i16::from_le_bytes([oam[mb0 + 6], oam[mb0 + 7]]) as i32;
                let mb = i16::from_le_bytes([oam[mb0 + 14], oam[mb0 + 15]]) as i32;
                let mc = i16::from_le_bytes([oam[mb0 + 22], oam[mb0 + 23]]) as i32;
                let md = i16::from_le_bytes([oam[mb0 + 30], oam[mb0 + 31]]) as i32;
                let mut in_y = line - (a0 & 0xFF) as i32;
                if in_y < 0 {
                    in_y += 256;
                }
                let mut out_x = if x > 0 { x } else { 0 };
                let mut condition = if x + total_w < FB_W as i32 { x + total_w } else { FB_W as i32 };
                let mut in_x = out_x - x;
                let mut x_accum = ma * (in_x - 1 - (total_w >> 1)) + mb * (in_y - (total_h >> 1)) + (w << 7);
                let mut y_accum = mc * (in_x - 1 - (total_w >> 1)) + md * (in_y - (total_h >> 1)) + (h << 7);
                // Clip off early pixels (mGBA verbatim).
                if ma != 0 {
                    if (x_accum >> 8) < 0 {
                        let diff = -x_accum - 1;
                        let dx = diff / ma;
                        x_accum += ma * dx;
                        y_accum += mc * dx;
                        out_x += dx;
                        in_x += dx;
                    } else if (x_accum >> 8) >= w {
                        let diff = (w << 8) - x_accum;
                        let dx = diff / ma;
                        x_accum += ma * dx;
                        y_accum += mc * dx;
                        out_x += dx;
                        in_x += dx;
                    }
                }
                if mc != 0 {
                    if (y_accum >> 8) < 0 {
                        let diff = -y_accum - 1;
                        let dy = diff / mc;
                        x_accum += ma * dy;
                        y_accum += mc * dy;
                        out_x += dy;
                        in_x += dy;
                    } else if (y_accum >> 8) >= h {
                        let diff = (h << 8) - y_accum;
                        let dy = diff / mc;
                        x_accum += ma * dy;
                        y_accum += mc * dy;
                        out_x += dy;
                        in_x += dy;
                    }
                }
                if out_x < 0 || out_x >= condition {
                    continue;
                }
                // Tile addressing (mGBA SPRITE_*BASE macros): 1D/2D
                // mapping via charBase/maskLo/maskHi, stride 0x80 for
                // 2D, (width >> !c256) for 1D.
                let align = if c256 && !mapping_1d { 1 } else { 0 };
                let char_base = (tile & !align) * 0x20;
                let stride = if mapping_1d { (w >> !c256 as usize) as u32 } else { 0x80 };
                let mask_lo: u32 = if mapping_1d { 0x7FFE } else { 0x3FE };
                let mask_hi: u32 = if mapping_1d { 0 } else { char_base & 0x7C00 };
                while out_x < condition {
                    x_accum += ma;
                    y_accum += mc;
                    let local_x = x_accum >> 8;
                    let local_y = y_accum >> 8;
                    if local_x < 0 || local_x >= w || local_y < 0 || local_y >= h {
                        break;
                    }
                    if wm[out_x as usize].obj {
                        let y_base = if c256 {
                            ((local_y as u32) & !7) * stride + ((local_y as u32) & 7) * 8 + mask_hi
                        } else {
                            ((local_y as u32) & !7) * stride + ((local_y as u32) & 7) * 4 + mask_hi
                        };
                        let x_base = if c256 {
                            ((local_x as u32) & !7) * 8 + ((local_x as u32) & 6)
                        } else {
                            ((local_x as u32) & !7) * 4 + (((local_x as u32) >> 1) & 2)
                        };
                        let addr = (y_base + ((x_base + char_base) & mask_lo)) & 0x7FFE;
                        let idx = if c256 {
                            vram8(bus, tile_base + addr + ((local_x as u32) & 1)) as i32
                        } else {
                            let td = vram16(bus, tile_base + addr);
                            ((td >> (((local_x as u32) & 3) << 2)) & 0xF) as i32
                        };
                        if idx != 0 {
                            let mut col = pal16(bus, pbase + idx as u32 * 2);
                            if obj_fade && wm[out_x as usize].effect {
                                col = apply_fade(col, fmode, evy);
                            }
                            let o = &mut opx[out_x as usize];
                            // OBJ-vs-OBJ only: keep the best OBJ even
                            // when a higher-priority BG covers it -- the
                            // composite loop may still need it as the
                            // target-2 layer beneath a target-1 BG
                            // (mGBA `_compositeBlendNoObjwin`).
                            if !o.drawn || prio < o.prio as i32 {
                                o.drawn = true;
                                o.prio = prio as u8;
                                o.col = col;
                                o.t1 = obj_t1_flag || ((a0 >> 10) & 3) == 1;
                                o.t2 = obj_t2_flag;
                            }
                        }
                    }
                    out_x += 1;
                }
                continue;
            }

            let py = line - y;
            let wt = (w / 8) as u32;

            for pxl in 0..w {
                let sx = x + pxl;
                if sx < 0 || sx >= FB_W as i32 {
                    continue;
                }
                let sxu = sx as usize;
                // The pixel's window region must allow OBJs.
                if !wm[sxu].obj {
                    continue;
                }
                // GBATEK: HFlip/VFlip mirror the WHOLE sprite, so the
                // tile index must be mirrored too (not just lx/ly inside
                // the 8x8 tile). Previously each tile was mirrored in
                // place but tile order stayed L->R, so a flipped sprite
                // rendered as two halves both facing the wrong way.
                let hflip = a1 & 0x1000 != 0;
                let vflip = a1 & 0x2000 != 0;
                let wt_i = (w / 8) as i32;
                let ht_i = (h / 8) as i32;
                let tx = if hflip { wt_i - 1 - (pxl / 8) } else { pxl / 8 };
                let ty = if vflip { ht_i - 1 - (py / 8) } else { py / 8 };
                let mut lx = pxl % 8;
                let mut ly = py % 8;
                if hflip {
                    lx = 7 - lx; // bit 12: horizontal flip
                }
                if vflip {
                    ly = 7 - ly; // bit 13: vertical flip
                }
                let idx = if c256 {
                    // 256-color addressing (mGBA SPRITE_*_256 macros):
                    // the tile number counts 32-byte units, and the
                    // byte address is built from charBase/maskLo/
                    // maskHi/stride. The previous `tn*64` (with the
                    // tile number already doubled by step_h=2) read
                    // every tile 2x too far, so 256-color sprites
                    // showed neighbouring tiles as flat garbled
                    // blocks (Crash level-select crystals).
                    let char_base = (tile & !(if mapping_1d { 0 } else { 1 })) * 0x20;
                    let stride = if mapping_1d { w as u32 } else { 0x80 };
                    let mask_lo: u32 = if mapping_1d { 0x7FFE } else { 0x3FE };
                    let mask_hi: u32 = if mapping_1d { 0 } else { char_base & 0x7C00 };
                    let local_x = tx as u32 * 8 + lx as u32;
                    let local_y = ty as u32 * 8 + ly as u32;
                    let y_base = (local_y & !7) * stride + (local_y & 7) * 8 + mask_hi;
                    let x_base = (local_x & !7) * 8 + (local_x & 6);
                    let addr = (y_base + ((x_base + char_base) & mask_lo)) & 0x7FFE;
                    vram8(bus, tile_base + addr + (local_x & 1)) as i32
                } else {
                    let tn = if !mapping_1d {
                        tile + tx as u32 + ty as u32 * 32
                    } else {
                        tile + ty as u32 * wt + tx as u32
                    };
                    let ta = tile_base + (((tn & 0x3FF) * 32) % tile_area);
                    let b = vram8(bus, ta + ly as u32 * 4 + (lx / 2) as u32);
                    if lx & 1 != 0 {
                        (b >> 4) as i32
                    } else {
                        (b & 0xF) as i32
                    }
                };
                if idx == 0 {
                    continue; // transparent
                }
                let mut col = pal16(bus, pbase + idx as u32 * 2);
                if obj_fade && wm[sxu].effect {
                    col = apply_fade(col, fmode, evy);
                }
                // OBJ-vs-OBJ only: strictly higher priority replaces;
                // equal -> lower OAM index (scanned first) wins. The OBJ
                // is kept even under a higher-priority BG -- the
                // composite loop picks top vs beneath by priority and
                // may blend a target-1 BG over this target-2 OBJ.
                let o = &mut opx[sxu];
                if !o.drawn || prio < o.prio as i32 {
                    o.drawn = true;
                    o.prio = prio as u8;
                    o.col = col;
                    o.t1 = obj_t1_flag || ((a0 >> 10) & 3) == 1;
                    o.t2 = obj_t2_flag;
                }
            }
        }
    }

    for sx in 0..FB_W {
        // Alpha blending (mGBA `_compositeBlendNoObjwin`): layers are
        // merged pairwise by priority -- the top layer (OBJ wins ties)
        // is target-1 and the layer beneath it is target-2 -- so the
        // two colors are mixed with BLDA/BLDB instead of the top one
        // winning outright. The layer beneath an OBJ is the best BG
        // (or the backdrop); beneath a BG it is whichever of the best
        // OBJ and the BG runner-up has the better priority (OBJ wins
        // ties again), or the backdrop when neither exists. The
        // backdrop beneath a BG is target-2 via BLDCNT bit 13.
        let obj_top = opx[sx].drawn && (!bg_px[sx].opaque || opx[sx].prio <= bg_px[sx].prio);
        let upper: Option<(u16, bool)> = if obj_top {
            Some((opx[sx].col, opx[sx].t1))
        } else if bg_px[sx].opaque {
            Some((bg_px[sx].col, bg_px[sx].t1))
        } else {
            None
        };
        let lower: Option<(u16, bool)> = if obj_top {
            if bg_px[sx].opaque {
                Some((bg_px[sx].col, bg_px[sx].t2))
            } else {
                Some((backdrop, bd_t2_flag))
            }
        } else if bg_px[sx].opaque {
            match (opx[sx].drawn, bg_px[sx].run_opaque) {
                (true, true) => {
                    if opx[sx].prio <= bg_px[sx].run_prio {
                        Some((opx[sx].col, opx[sx].t2))
                    } else {
                        Some((bg_px[sx].run_col, bg_px[sx].run_t2))
                    }
                }
                (true, false) => Some((opx[sx].col, opx[sx].t2)),
                (false, true) => Some((bg_px[sx].run_col, bg_px[sx].run_t2)),
                (false, false) => Some((backdrop, bd_t2_flag)),
            }
        } else {
            None
        };
        if let (Some((ucol, ut1)), Some((lcol, lt2))) = (upper, lower) {
            if ut1 && lt2 && wm[sx].effect {
                // Upper layer is target-1 (weight BLDA), lower is
                // target-2 (weight BLDB) -- mGBA `_compositeBlend*`
                // argument order.
                row[sx] = u32::from(mix5bit(bl.blda, ucol, bl.bldb, lcol));
                continue;
            }
        }
        if let Some((ucol, _)) = upper {
            row[sx] = u32::from(ucol);
        } else {
            // backdrop (optionally faded)
            let mut c = backdrop;
            if bd_fade && wm[sx].effect {
                c = apply_fade(c, fmode, evy);
            }
            row[sx] = u32::from(c);
        }
    }
}

// ---------------------------------------------------------------------------
// Savestate (Step 12 / Phase 5): GBASTATE payload -- field order 1:1 the C++
// `Ppu::saveState`/`loadState` member implementations. NOTE: the Bus PPU sync
// snapshot is NOT part of this payload (Rust divergence -- Machine rebuilds it
// after load; the C++ reads the PPU live through a pointer).
// ---------------------------------------------------------------------------
impl Ppu {
    pub fn save_state(&self, w: &mut crate::savestate::Writer) {
        for &px in self.fb.iter() {
            w.u32(px);
        }
        w.i32(self.line);
        w.i32(self.cyc);
        w.u32(self.total);
        w.u16(self.flags);
        w.u8((self.irq_done as u8) | ((self.flag_done as u8) << 1));
    }
    pub fn load_state(&mut self, r: &mut crate::savestate::Reader) -> bool {
        for slot in self.fb.iter_mut() {
            *slot = r.u32();
        }
        self.line = r.i32();
        self.cyc = r.i32();
        self.total = r.u32();
        self.flags = r.u16();
        let f = r.u8();
        self.irq_done = f & 1 != 0;
        self.flag_done = f & 2 != 0;
        r.ok()
    }
}
