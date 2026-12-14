//! overlay.rs -- in-window menu / debugger overlay (Rust-only addition to
//! the otherwise 1:1 C++ port). The F2 menu, the ROM browser and the live
//! CPU debugger are drawn straight onto the 240x160 pixel buffer with the
//! generated 8x10 bitmap font (font.rs), so they scale with the window and
//! need no extra SDL calls.

use crate::font;

/// Which overlay screen is active.
#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Screen {
    Off,
    Main,
    RomList,
    Debug,
}

/// Live CPU snapshot for the debugger view (built under the machine lock;
/// MMIO reads via Bus::read16/read32 are pure for these registers).
pub struct DbgInfo {
    pub regs: [u32; 16],
    pub cpsr: u32,
    pub thumb: bool,
    pub ime: bool,
    pub halted: bool,
    pub cycles: u64,
    pub ie: u16,
    pub iff: u16,
    /// Per channel (CTL, CNT_H); DMA base 0x0400_00B0, channels 12 B apart.
    pub dma: [(u32, u16); 4],
}

/// Menu state: title, list items, selection, footer and a status line.
pub struct Overlay {
    pub screen: Screen,
    pub title: String,
    pub items: Vec<String>,
    pub sel: usize,
    pub scroll: usize,
    pub footer: &'static str,
    pub bios_on: bool,
    pub status: String,
}

impl Overlay {
    pub fn new() -> Self {
        Overlay {
            screen: Screen::Off,
            title: String::new(),
            items: Vec::new(),
            sel: 0,
            scroll: 0,
            footer: "",
            bios_on: false,
            status: String::new(),
        }
    }
    pub fn is_open(&self) -> bool {
        self.screen != Screen::Off
    }
}

// --- palette (0xAARRGGBB) --------------------------------------------------
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    0xFF00_0000 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}
const BG: u32 = rgb(12, 14, 20);
const PANEL: u32 = rgb(24, 30, 40);
const SEL_BG: u32 = rgb(30, 70, 130);
const ACCENT: u32 = rgb(80, 160, 255);
const TEXT: u32 = rgb(225, 230, 235);
const DIM: u32 = rgb(130, 138, 148);
const OK: u32 = rgb(120, 220, 140);
const WARN: u32 = rgb(255, 140, 100);

// --- pixel primitives -------------------------------------------------------
fn set(px: &mut [u32], w: usize, x: usize, y: usize, c: u32) {
    if x < w && y < px.len() / w {
        px[y * w + x] = c;
    }
}

pub(crate) fn rect(px: &mut [u32], w: usize, x: usize, y: usize, rw: usize, rh: usize, c: u32) {
    let h = px.len() / w;
    for yy in y..y.saturating_add(rh).min(h) {
        for xx in x..x.saturating_add(rw).min(w) {
            px[yy * w + xx] = c;
        }
    }
}

pub(crate) fn outline(px: &mut [u32], w: usize, x: usize, y: usize, rw: usize, rh: usize, c: u32) {
    let h = px.len() / w;
    for xx in x..x.saturating_add(rw).min(w) {
        set(px, w, xx, y, c);
        set(px, w, xx, y + rh - 1, c);
    }
    for yy in y..y.saturating_add(rh).min(h) {
        set(px, w, x, yy, c);
        set(px, w, x + rw - 1, yy, c);
    }
}

/// Draw one ASCII string (each glyph is an 8x10 cell; missing glyphs blank).
pub(crate) fn text(px: &mut [u32], w: usize, x: usize, y: usize, s: &str, c: u32) {
    for (i, b) in s.bytes().enumerate() {
        if let Some(g) = font::font_glyph(b) {
            for (row, &bits) in g.iter().enumerate() {
                for col in 0..font::FONT_W {
                    if bits & (0x80 >> col) != 0 {
                        set(px, w, x + i * font::FONT_W + col, y + row, c);
                    }
                }
            }
        }
    }
}

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n.saturating_sub(2)).collect();
        format!("{}..", t)
    }
}

// --- screens ----------------------------------------------------------------

/// Generic list menu (main menu + ROM browser share this).
fn draw_list(px: &mut [u32], w: usize, h: usize, ov: &Overlay) {
    rect(px, w, 0, 0, w, h, BG);
    let title = trunc(&ov.title, (w - 12) / font::FONT_W);
    rect(px, w, 0, 0, w, 14, PANEL);
    text(px, w, 6, 2, &title, ACCENT);

    // List area: rows of 12 px between y=18 and y=138 (10 rows visible).
    const ROW: usize = 12;
    const TOP: usize = 18;
    let vis = 10;
    // keep selection visible
    // (main.rs clamps `scroll`; here we just render the window)
    for row in 0..vis.min(ov.items.len().saturating_sub(ov.scroll)) {
        let idx = ov.scroll + row;
        if idx >= ov.items.len() {
            break;
        }
        let y = TOP + row * ROW;
        if idx == ov.sel {
            rect(px, w, 4, y, w - 8, ROW - 2, SEL_BG);
            outline(px, w, 4, y, w - 8, ROW - 2, ACCENT);
            text(px, w, 10, y + 1, &trunc(&ov.items[idx], 27), TEXT);
        } else {
            text(px, w, 10, y + 1, &trunc(&ov.items[idx], 27), DIM);
        }
    }
    if ov.items.len() > vis {
        let arrow = if ov.scroll > 0 { "^" } else { " " };
        text(px, w, w - 14, TOP, arrow, DIM);
        let arrow2 = if ov.scroll + vis < ov.items.len() { "v" } else { " " };
        text(px, w, w - 14, TOP + (vis - 1) * ROW, arrow2, DIM);
    }

    // Status + footer lines.
    if !ov.status.is_empty() {
        text(px, w, 6, 140, &trunc(&ov.status, 29), OK);
    }
    let f = trunc(ov.footer, 29);
    text(px, w, 6, 150, &f, DIM);
}

/// Live CPU debugger view.
fn draw_debug(px: &mut [u32], w: usize, h: usize, ov: &Overlay, dbg: &DbgInfo) {
    rect(px, w, 0, 0, w, h, BG);
    rect(px, w, 0, 0, w, 14, PANEL);
    text(px, w, 6, 2, "-- DEBUG [D]=dump [B]=back --", ACCENT);

    let r = &dbg.regs;
    text(px, w, 6, 17, &format!("PC {:08X}  CPSR {:08X}", r[15], dbg.cpsr), TEXT);
    text(
        px,
        w,
        6,
        28,
        &format!(
            "SP {:08X}  LR {:08X}",
            r[13], r[14]
        ),
        TEXT,
    );
    text(
        px,
        w,
        6,
        39,
        &format!(
            "T:{} I:{} IME:{} HLT:{}",
            dbg.thumb as u8,
            (dbg.cpsr >> 7) & 1,
            dbg.ime as u8,
            dbg.halted as u8
        ),
        TEXT,
        );
    text(
        px,
        w,
        6,
        50,
        &format!("CYC {:010X}  IE {:04X}  IF {:04X}", dbg.cycles, dbg.ie, dbg.iff),
        TEXT,
    );

    // Registers: two columns (r0-r7 | r8-r15), 8 rows.
    for i in 0..8 {
        let y = 61 + i * 10;
        text(px, w, 6, y, &format!("r{:<2} {:08X}", i, r[i]), DIM);
        text(px, w, 124, y, &format!("r{:<2} {:08X}", i + 8, r[i + 8]), DIM);
    }

    // Bottom line: transient status (green) replaces the DMA line while set.
    if !ov.status.is_empty() {
        text(px, w, 6, 143, &trunc(&ov.status, 29), OK);
    } else {
        // DMA channel CTLs (enable = CTL bit 15) + per-channel CNT_H.
        let f = format!(
            "DMA {:04X}/{:04X} {:04X} {:04X} {:04X}",
            dbg.dma[0].0 & 0xFFFF,
            dbg.dma[0].1,
            dbg.dma[1].0 & 0xFFFF,
            dbg.dma[2].0 & 0xFFFF,
            dbg.dma[3].0 & 0xFFFF
        );
        text(px, w, 6, 143, &trunc(&f, 29), WARN);
    }
    outline(px, w, 0, 0, w, h, ACCENT);
}

/// Entry point: draw the active overlay onto the ARGB pixel buffer.
pub fn draw(px: &mut [u32], w: usize, h: usize, ov: &Overlay, dbg: Option<&DbgInfo>) {
    match ov.screen {
        Screen::Off => {}
        Screen::Main | Screen::RomList => draw_list(px, w, h, ov),
        Screen::Debug => {
            if let Some(d) = dbg {
                draw_debug(px, w, h, ov, d);
            }
        }
    }
}
