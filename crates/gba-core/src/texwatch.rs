//! texwatch -- Texture-Load Debug-Rig (gated, default OFF = zero cost).
//!
//! WHY: Crash Bandicoot XS (ACQP) streamt LZ77-entpackte Kacheln per DMA3
//! nach VRAM/PALETTE (Intro-Tile-Streaming, z.B. 0x0200C5BC -> 0x06000000,
//! 0x12C0 Woerter). Der Render-Glitch (Kachel-Rauschen statt UNIVERSAL-Logo)
//! tritt genau in diesen Upload-Fenstern auf. Dieses Rig zeichnet ALLE
//! Textur-Relevanten Speicheraktivitaet auf, um zu ueberwachen:
//!
//!   Event kinds
//!     Dma      ein kompletter DMA-Transfer (dma_run_channel), mit
//!              src/dst-Range, Transferlzähler, Unit, Timing, Region der
//!              Ziel-Range + FNV-1a-Hashes VOR/NACH dem Copy (dst) sowie
//!              Hash der Source-Range (verdraengt: war die LZ-Quelle ok?).
//!     Cpu      CPU-Write in VRAM/PALETTE/OAM (pc, adresse, groesse, wert).
//!              DMA-Interne Unit-Writes werden NICHT doppelt geloggt
//!              (abgedeckt durch das Dma-Event; tw_in_dma-Guard).
//!     DispCnt  DISPCNT-Write (Mode-/BG-Enable-Aenderungen) mit neuem Wert.
//!
//! VRAM-Region-Klassifikation (Standard-GBA-Layout, konservativ):
//!   0x6000000..0x600A000  TileData   (Character-Blocks, 4bpp/8bpp)
//!   0x600A000..0x600E000  Tilemap    (Screen-Base-Block 0..3)
//!   0x600E000..0x6018000  VramOther  (Reserved / Mode4-5-Bereiche)
//!
//! Die Hooks hängen in `Bus` (texwatch_enable/texwatch_take/texwatch_reset)
//! und sind per `Option<TexWatch>` gated: ohne Enable ist der Pfad ein
//! simpler `is_some()`-Check -- keine Messbarkeit-Aenderung, keine
//! Savestate-Aenderung (Feld ist nicht serialisiert).

use std::collections::VecDeque;

/// FNV-1a 64-bit (Stable, schnell, reicht fuer Change-Detection).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Speicherregion einer Adresse (Textur-spezifisch).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    TileData,
    Tilemap,
    VramOther,
    Palette,
    Oam,
    Other,
}

impl Region {
    pub fn name(self) -> &'static str {
        match self {
            Region::TileData => "tiledata",
            Region::Tilemap => "tilemap",
            Region::VramOther => "vramother",
            Region::Palette => "palette",
            Region::Oam => "oam",
            Region::Other => "other",
        }
    }

    /// Region einer ABSOLUTEN Adresse (nur Schreib-Seite relevant).
    pub fn of(a: u32) -> Region {
        if (0x0500_0000..0x0500_0400).contains(&a) {
            Region::Palette
        } else if (0x0600_0000..0x0601_8000).contains(&a) {
            let o = a - 0x0600_0000;
            if o < 0x0A000 {
                Region::TileData
            } else if o < 0x0E000 {
                Region::Tilemap
            } else {
                Region::VramOther
            }
        } else if (0x0700_0000..0x0700_0400).contains(&a) {
            Region::Oam
        } else {
            Region::Other
        }
    }

    /// True, wenn die Adresse in einen der ueberwachten Textur-Bereiche zeigt.
    pub fn is_texture(a: u32) -> bool {
        (0x0500_0000..0x0500_0400).contains(&a)
            || (0x0600_0000..0x0601_8000).contains(&a)
            || (0x0700_0000..0x0700_0400).contains(&a)
    }
}

/// EinDMA-Transfer-Event (vollstaendig, aus dma_run_channel).
#[derive(Debug, Clone, Copy)]
pub struct DmaEvent {
    pub ch: u8,
    pub src: u32,
    pub dst: u32,
    /// transfers = CNT_L + 1
    pub transfers: u32,
    /// 2 oder 4 Bytes pro Transfer
    pub unit: u8,
    /// 0=imm 1=vblank 2=hblank 3=spec
    pub timing: u8,
    pub repeat: bool,
    /// Ziel-Range [dst_lo, dst_hi) (nach Step-Richtung, exklusive Haehe).
    pub dst_lo: u32,
    pub dst_hi: u32,
    pub dst_region: Region,
    /// Hash der Ziel-Range VOR dem Copy (0 = Range nicht in ueberwachter Region).
    pub dst_hash_pre: u64,
    /// Hash der Ziel-Range NACH dem Copy.
    pub dst_hash_post: u64,
    /// Hash der Source-Range VOR dem Copy (0 = nicht gemappt/ungehasht).
    pub src_hash: u64,
    pub src_lo: u32,
    pub src_hi: u32,
}

/// Ein CPU-Write in einen Textur-Bereich.
#[derive(Debug, Clone, Copy)]
pub struct CpuEvent {
    pub pc: u32,
    pub addr: u32,
    pub size: u8,
    pub val: u32,
    pub region: Region,
}

/// DISPCNT-Aenderung.
#[derive(Debug, Clone, Copy)]
pub struct DispCntEvent {
    pub val: u16,
}

#[derive(Debug, Clone, Copy)]
pub enum Event {
    Dma(DmaEvent),
    Cpu(CpuEvent),
    DispCnt(DispCntEvent),
}

/// Per-Frame-Zusammenfassung ( fuer CSV/Chart ).
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameStats {
    pub dma_tiledata_bytes: u64,
    pub dma_tilemap_bytes: u64,
    pub dma_vramother_bytes: u64,
    pub dma_palette_bytes: u64,
    pub dma_oam_bytes: u64,
    pub dma_count: u64,
    pub cpu_writes: u64,
    pub dispcnt_writes: u64,
    pub last_dispcnt: u16,
}

impl FrameStats {
    pub fn absorb(&mut self, e: &Event) {
        match e {
            Event::Dma(d) => {
                let bytes = u64::from(d.transfers) * u64::from(d.unit);
                self.dma_count += 1;
                match d.dst_region {
                    Region::TileData => self.dma_tiledata_bytes += bytes,
                    Region::Tilemap => self.dma_tilemap_bytes += bytes,
                    Region::VramOther => self.dma_vramother_bytes += bytes,
                    Region::Palette => self.dma_palette_bytes += bytes,
                    Region::Oam => self.dma_oam_bytes += bytes,
                    Region::Other => {}
                }
            }
            Event::Cpu(_) => self.cpu_writes += 1,
            Event::DispCnt(d) => {
                self.dispcnt_writes += 1;
                self.last_dispcnt = d.val;
            }
        }
    }
}

/// Der Rig. Lebt im Bus, wird pro Frame vom Example geleert (drain).
pub struct TexWatch {
    events: VecDeque<Event>,
    /// Hard-Cap gegen Riesenschleifen (Prozess stirbt sonst im OOM).
    pub capacity: usize,
    pub dropped: u64,
    /// Guard: DMA-interne Unit-Writes nicht doppelt loggen.
    pub tw_in_dma: bool,
}

impl TexWatch {
    pub fn new() -> Self {
        TexWatch {
            events: VecDeque::new(),
            capacity: 1_000_000,
            dropped: 0,
            tw_in_dma: false,
        }
    }

    pub fn push(&mut self, e: Event) {
        if self.events.len() >= self.capacity {
            self.dropped += 1;
            return;
        }
        self.events.push_back(e);
    }

    pub fn push_cpu(&mut self, pc: u32, addr: u32, size: u8, val: u32) {
        if self.tw_in_dma {
            return; // DMA-Unit-Write: durch das Dma-Event abgedeckt
        }
        self.push(Event::Cpu(CpuEvent {
            pc,
            addr,
            size,
            val,
            region: Region::of(addr),
        }));
    }

    pub fn push_dispcnt(&mut self, val: u16) {
        self.push(Event::DispCnt(DispCntEvent { val }));
    }

    /// Alle Events seit dem letzten Drain entfernen und zurueckgeben.
    pub fn take(&mut self) -> Vec<Event> {
        let mut v = Vec::with_capacity(self.events.len());
        while let Some(e) = self.events.pop_front() {
            v.push(e);
        }
        v
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }
}

impl Default for TexWatch {
    fn default() -> Self {
        TexWatch::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_classification() {
        assert_eq!(Region::of(0x0600_0000), Region::TileData);
        assert_eq!(Region::of(0x0600_9FFF), Region::TileData);
        assert_eq!(Region::of(0x0600_A000), Region::Tilemap);
        assert_eq!(Region::of(0x0600_DFFF), Region::Tilemap);
        assert_eq!(Region::of(0x0600_E000), Region::VramOther);
        assert_eq!(Region::of(0x0601_7FFF), Region::VramOther);
        assert_eq!(Region::of(0x0500_0000), Region::Palette);
        assert_eq!(Region::of(0x0500_03FF), Region::Palette);
        assert_eq!(Region::of(0x0500_0400), Region::Other);
        assert_eq!(Region::of(0x0700_0000), Region::Oam);
        assert_eq!(Region::of(0x0200_0000), Region::Other);
        assert!(Region::is_texture(0x0600_1234));
        assert!(!Region::is_texture(0x0200_1234));
    }

    #[test]
    fn fnv_is_stable_and_sensitive() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_ne!(fnv1a64(b"abc"), fnv1a64(b"abd"));
        assert_eq!(fnv1a64(b"abc"), fnv1a64(b"abc"));
    }

    #[test]
    fn push_cpu_suppressed_inside_dma() {
        let mut tw = TexWatch::new();
        tw.push_cpu(0x0800_0000, 0x0600_0000, 4, 42);
        assert_eq!(tw.len(), 1);
        tw.tw_in_dma = true;
        tw.push_cpu(0, 0x0600_0004, 4, 42); // DMA-Unit-Write: unterdrueckt
        assert_eq!(tw.len(), 1);
        tw.tw_in_dma = false;
        tw.push_cpu(0x0800_0004, 0x0500_0000, 2, 7);
        assert_eq!(tw.len(), 2);
        let evs = tw.take();
        assert_eq!(evs.len(), 2);
        assert_eq!(tw.len(), 0);
    }

    #[test]
    fn frame_stats_absorb() {
        let mut st = FrameStats::default();
        st.absorb(&Event::Dma(DmaEvent {
            ch: 3, src: 0x0200_c5bc, dst: 0x0600_0000, transfers: 4801, unit: 4,
            timing: 0, repeat: false, dst_lo: 0x0600_0000, dst_hi: 0x0600_4B04,
            dst_region: Region::TileData, dst_hash_pre: 1, dst_hash_post: 2,
            src_hash: 3, src_lo: 0x0200_c5bc, src_hi: 0x0201_10c0,
        }));
        st.absorb(&Event::DispCnt(DispCntEvent { val: 0x0541 }));
        assert_eq!(st.dma_tiledata_bytes, 4801 * 4);
        assert_eq!(st.dma_count, 1);
        assert_eq!(st.dispcnt_writes, 1);
        assert_eq!(st.last_dispcnt, 0x0541);
    }
}
