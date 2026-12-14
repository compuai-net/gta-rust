//! menubar.rs -- persistent top menu bar (Rust-only addition to the GUI).
//!
//! The bar is a 240x12 logical-pixel texture pinned to the TOP of the window;
//! the 240x160 game view is blitted below it (window height = 172*scale).
//! Dropdowns are drawn onto the top rows of the game buffer like a classic
//! desktop menu. All rendering reuses the generated 8x10 bitmap font
//! (font.rs) and the pixel primitives of overlay.rs.
//!
//! Mouse coordinates arrive in WINDOW pixels; main.rs converts them with
//! `logical = window_px / scale` before calling the hit-test helpers here.

use crate::font;
use crate::overlay;

/// Logical height of the bar (one 10px font row + padding + 1px edge).
pub const BAR_H: usize = 12;
/// Logical width -- same as the GBA framebuffer width.
pub const BAR_W: usize = 240;
/// Dropdown row height (logical px).
pub const ROW_H: usize = 12;

/// What a menu item does (mapped to Gui methods in main.rs).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    LoadRom,
    BiosToggle,
    ReloadRom,
    Debugger,
    DumpLog,
    SaveState,
    LoadState,
    Screenshot,
    Pause,
    Fullscreen,
    Fast,
    ScaleUp,
    ScaleDown,
    Help,
    Quit,
}

pub struct Item {
    pub label: String,
    pub action: Action,
}

pub struct Menu {
    pub label: &'static str,
    pub items: Vec<Item>,
}

/// Bar state: which dropdown is open (index into the menu list), the hover
/// highlight, and the selected dropdown row.
pub struct BarState {
    pub open: Option<usize>,
    pub hover: Option<usize>,
    pub sel: usize,
}

impl BarState {
    pub fn new() -> Self {
        BarState { open: None, hover: None, sel: 0 }
    }
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

/// Horizontal span (x, width) of every bar label, laid out left-to-right
/// from x=4 with 4px padding on each side.
pub fn bar_rects(menus: &[Menu]) -> Vec<(usize, usize)> {
    let mut rects = Vec::with_capacity(menus.len());
    let mut x = 4usize;
    for m in menus {
        let w = m.label.len() * font::FONT_W + 8;
        rects.push((x, w));
        x += w;
    }
    rects
}

/// Dropdown geometry for the menu opened at bar slot `x0`. Coordinates are
/// GAME-buffer space (the game view sits directly below the bar), so the
/// panel hangs from y=0 -- touching the bar's bottom edge. The panel is
/// shifted left when it would run past the right window edge (classic menu
/// flip), so it always fits within BAR_W.
pub struct DropGeom {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

pub fn drop_geom(menu: &Menu, x0: usize) -> DropGeom {
    let longest = menu.items.iter().map(|i| i.label.len()).max().unwrap_or(0);
    let w = (longest * font::FONT_W + 16).min(BAR_W);
    let h = menu.items.len() * ROW_H + 4;
    let x = x0.min(BAR_W.saturating_sub(w));
    DropGeom { x, y: 0, w, h }
}

/// Hit-test a logical point against the bar labels (bar region only).
pub fn hit_bar(menus: &[Menu], lx: usize, ly: usize) -> Option<usize> {
    if ly >= BAR_H {
        return None;
    }
    bar_rects(menus)
        .into_iter()
        .position(|(x, w)| lx >= x && lx < x + w)
}

/// Hit-test a logical point (GAME-buffer coordinates, i.e. below the bar)
/// against the dropdown rows. Returns the row index, or None outside.
pub fn hit_drop(menu: &Menu, x0: usize, lx: usize, ly: usize) -> Option<usize> {
    let g = drop_geom(menu, x0);
    if lx < g.x || lx >= g.x + g.w || ly < g.y || ly >= g.y + g.h {
        return None;
    }
    let row = (ly - g.y - 2) / ROW_H;
    if row < menu.items.len() {
        Some(row)
    } else {
        None
    }
}

// --- palette (matches overlay.rs) ------------------------------------------
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    0xFF00_0000 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}
const BAR_BG: u32 = rgb(18, 22, 30);
const PANEL: u32 = rgb(24, 30, 40);
const SEL_BG: u32 = rgb(30, 70, 130);
const ACCENT: u32 = rgb(80, 160, 255);
const TEXT: u32 = rgb(225, 230, 235);
const DIM: u32 = rgb(130, 138, 148);
const EDGE: u32 = rgb(60, 70, 85);

/// Render the bar into a flat BAR_W*BAR_H ARGB buffer.
pub fn draw_bar(buf: &mut [u32], menus: &[Menu], st: &BarState) {
    overlay::rect(buf, BAR_W, 0, 0, BAR_W, BAR_H, BAR_BG);
    overlay::rect(buf, BAR_W, 0, BAR_H - 1, BAR_W, 1, EDGE);
    let rects = bar_rects(menus);
    for (i, m) in menus.iter().enumerate() {
        let (x, w) = rects[i];
        let active = st.open == Some(i) || st.hover == Some(i);
        if active {
            overlay::rect(buf, BAR_W, x, 0, w, BAR_H - 1, SEL_BG);
        }
        overlay::text(buf, BAR_W, x + 4, 1, m.label, if active { ACCENT } else { TEXT });
    }
    // Right-aligned hint: "F2 menu" (7 chars = 56px).
    overlay::text(buf, BAR_W, BAR_W - 7 * font::FONT_W - 4, 1, "F2 menu", DIM);
}

/// Render an open dropdown onto the GAME buffer (top rows, y starts at 0 of
/// the game area which sits directly below the bar).
pub fn draw_drop(buf: &mut [u32], gw: usize, menu: &Menu, x0: usize, sel: usize) {
    let g = drop_geom(menu, x0);
    overlay::rect(buf, gw, g.x, g.y, g.w, g.h, PANEL);
    overlay::outline(buf, gw, g.x, g.y, g.w, g.h, EDGE);
    for (r, it) in menu.items.iter().enumerate() {
        let ry = g.y + 2 + r * ROW_H;
        if r == sel {
            overlay::rect(buf, gw, g.x + 2, ry, g.w.saturating_sub(4), ROW_H - 2, SEL_BG);
        }
        overlay::text(buf, gw, g.x + 8, ry + 1, &it.label, TEXT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menus() -> Vec<Menu> {
        let it = |label: &str, action: Action| Item { label: label.to_string(), action };
        vec![
            Menu { label: "File", items: vec![
                it("Load ROM...", Action::LoadRom),
                it("BIOS: OFF", Action::BiosToggle),
                it("Reload ROM", Action::ReloadRom),
                it("Save state", Action::SaveState),
                it("Load state", Action::LoadState),
                it("Screenshot", Action::Screenshot),
                it("Pause", Action::Pause),
                it("Quit", Action::Quit),
            ]},
            Menu { label: "Debug", items: vec![
                it("Debugger (CPU state)", Action::Debugger),
                it("Write core dump", Action::DumpLog),
            ]},
            Menu { label: "View", items: vec![
                it("Pause", Action::Pause),
                it("Fullscreen", Action::Fullscreen),
                it("Fast-forward", Action::Fast),
                it("Bigger window", Action::ScaleUp),
                it("Smaller window", Action::ScaleDown),
            ]},
            Menu { label: "Help", items: vec![
                it("Full menu (F2)", Action::Help),
            ]},
        ]
    }

    #[test]
    fn bar_labels_fit_and_hint_clears_them() {
        let m = menus();
        let rects = bar_rects(&m);
        let last_end = rects.last().unwrap().0 + rects.last().unwrap().1;
        // hint "F2 menu" occupies the last 60px (56 text + 4 margin)
        assert!(last_end <= BAR_W - 60, "labels run into the hint: {}", last_end);
    }

    #[test]
    fn dropdowns_always_fit_the_window() {
        let m = menus();
        let rects = bar_rects(&m);
        for (i, menu) in m.iter().enumerate() {
            let g = drop_geom(menu, rects[i].0);
            assert!(g.x + g.w <= BAR_W, "dropdown {} overflows right", i);
            assert!(g.h <= 160, "dropdown {} overflows bottom", i);
        }
    }

    #[test]
    fn hit_roundtrip() {
        let m = menus();
        let rects = bar_rects(&m);
        // centre of each label hits it; the gap left of the first does not
        for (i, &(x, w)) in rects.iter().enumerate() {
            assert_eq!(hit_bar(&m, x + w / 2, 5), Some(i));
        }
        assert_eq!(hit_bar(&m, 0, 5), None);
        assert_eq!(hit_bar(&m, 100, BAR_H), None); // below the bar
        // dropdown row hit-test (File menu, row 0 and row 7)
        let g = drop_geom(&m[0], rects[0].0);
        assert_eq!(hit_drop(&m[0], rects[0].0, g.x + 10, g.y + 2), Some(0));
        assert_eq!(hit_drop(&m[0], rects[0].0, g.x + 10, g.y + 2 + 7 * ROW_H), Some(7));
        assert_eq!(hit_drop(&m[0], rects[0].0, g.x + 10, g.y + g.h), None);
    }
}
