# APU Debug-Strategien — gta-rust

Stand: 2026-12-20. Ausgangslage: Crash Bandicoot in der GUI: weißer
Bildschirm + „blockiger Ton, Original kaum erkennbar". Die ersten drei
Verdächtigen sind schon gefixt (SDL-Fensterposition, DMA-IO-Überschreibung,
Pixelformat RGB/B-Swap). Der Rest ist APU. Ziel: keine subjektiven
„klingt falsch"-Reports mehr, sondern reproduzierbare Oracles.

## 1. Warum die alten 4 ROMs (0x51–0x60) nicht reichen

Sie decken die „Happy Paths" ab, aber nicht die Register-Details, an denen
echte Spiele scheitern:

| Fläche | bisher | neu (0x61–0x79) |
|---|---|---|
| Sweep down / Overflow (freq>2047) | ✗ | 0x61, 0x62 |
| Sweep shift=0 (delta=0) | ✗ | 0x63 |
| Envelope one-shot (period=0) | ✗ | 0x64 |
| Envelope decrease (vol 15→0) | ✗ | 0x65 |
| CH1/CH2/CH4 Duty 25%/75% | ✗ | 0x66 (75% CH1), 0x67 (25% CH2) |
| CH3 Bank 1 / Two-Bank-Wechsel | ✗ | 0x68, 0x69 |
| CH3 Volume 50% (sel=2), Mute (sel=0) | ✗ | 0x6A, 0x6B |
| CH3 Length-Flag + Länge ≠ 255 | ✗ | 0x6C |
| CH3 disabled (NR30 bit7=0) | ✗ | 0x6D |
| CH4 15-bit LFSR | ✗ | 0x6E |
| CH4 shift_s=8 (hoher Divisor) | ✗ | 0x6F |
| SOUNDCNT_L Pan/Master-Vol (L-only, Vol 3) | ✗ | 0x70 |
| SOUNDCNT_H PSG-Vol 25% | ✗ | 0x71 |
| FIFO A via DMA0 special, 16-bit | ✗ | 0x72 |
| FIFO A via DMA2 special, 32-bit | ✗ | 0x73 |
| FIFO TM1 statt TM0 | ✗ | 0x74 |
| FIFO Underrun (leer → Stille, dann wieder Ton) | ✗ | 0x75 |
| FIFO 32-bit direct pushes | ✗ | 0x76 |
| FIFO Reset-Puls (SOUNDCNT_H bit 11) | ✗ | 0x77 |
| Register-Readback (CNT-Slots, SOUNDCNT_X ON-Flags) | ✗ | 0x78 |
| CH1+CH2+CH3+CH4 gleichzeitig (Mixing) | ✗ | 0x79 |
| Wave RAM 16-bit Readback | ✗ | 0x78 (Teil) |

## 2. Debug-Strategien (Priorität)

1. **Segment-Oracle statt Live-Hören.** Jede Funktion = ein VBlank-
   synchronisiertes Segment mit Marker in EWRAM; der Host-Checker
   lokalisiert das Fenster exakt aus dem Trace (MEM-Writes auf
   `0x02000008+`). Schwellen aus der GBATEK-Mathematik, nicht aus
   „klingt ok". Siehe `crates/gba-tests/roms/check_apu_full.py`.
2. **Readback-Oracle.** Die ROM schreibt gelesene Register (SOUNDCNT_X
   ON-Flags, CNT-Echos, Wave RAM) nach EWRAM; der Checker vergleicht
   gegen die geschriebenen Werte. Fängt „Write geht durch, Read liefert
   Müll" ab, ohne Audio.
3. **Paritäts-Oracle (C++-Golden).** `psg.gba` + `psg.wav` sind die
   C++-Goldens. Wenn die C++-Referenz wieder verfügbar ist: dieselben
   ROMs durch beide Engines laufen lassen, WAV byteweise diffen.
   Bis dahin: Schwellen aus der APU-Mathematik (z. B. Peak 2730 bei
   Vol 7, PSG 100 %, CH1 Vol 15).
4. **A/B-Worktree.** Fix-Commit vs. `fix~1` bauen, gleiche ROMs, gleiche
   `--frames`, WAVs vergleichen. Nie an alten divergenten Commits
   verifizieren (Lesson 2026-12-14).
5. **Trace-Hooks nur temporär.** `GBA_IRQ_DEBUG`-Stil: Hook in
   `io_write`/`poll_irq` einbauen, Diagnose holen, danach entfernen.
   Kein Debug-Code in `main`.
6. **GUI ≠ CLI.** CLI-WAV ist die Wahrheit für die APU-Logik; die GUI
   prüft nur Pump (48 kHz, kein Stutter) und SDL-Textur. Wenn CLI-WAV
   grün ist, aber GUI falsch klingt → Pump/Output-Device, nicht APU.

## 3. Laufanleitung

```powershell
cd C:\CompuAI\gta-rust
python crates\gba-tests\roms\gen_apu_full_rom.py          # 7 ROMs bauen
python crates\gba-tests\roms\run_apu_full.py              # alle laufen lassen
python crates\gba-tests\roms\check_apu_full.py C:\CompuAI\apu-full-runs
```

`run_apu_full.py` nutzt `target/release/gba_cli.exe` (erst
`cargo build --release -p gba-cli`). Jeder ROM: `--frames 95 --wav ... --trace ...`
(88 Frames Inhalt + 7 Marge; 95 Frames = 76 259 Samples < 96 000-Ring).

## 4. Bekannte Verdächtige für Crash (nicht durch diese ROMs abgedeckt)

- **FIFO-Underrun bei DMA-Repeat**: Spiele füllen FIFOs über
  Special-DMA; wenn `fifo_low()` zu spät feuert, ruckelt der Ton.
  ROM 0x75/0x72/0x73 decken das nur grob ab.
- **SOUNDCNT_X ON-Flags**: Crash liest sie für Channel-Management.
  0x78 deckt das ab.
- **CH3 Wave-RAM-Bank-Wechsel mitten im Spiel**: 0x68/0x69 decken das ab.
- **Weißer Bildschirm** ist kein APU-Problem — PPU/Video. Separat
  behandeln (z. B. mit `texture_test.gba` / Mode-3-ROMs).
