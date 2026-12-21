//! gba-gui -- SDL2 front-end for the GBA core (Rust rewrite of
//! gba-emulator/src/gui/main.cpp, Step 14).
//!
//! The C++ GUI only includes gba.h; here the crate boundary replaces the C
//! boundary: this binary drives `gba_core::machine::Machine` directly and
//! nothing else of the core. Everything else is a 1:1 port:
//!
//!   video : software renderer, nearest-filtered integer-scaled blit of the
//!           240x160 RGB555 framebuffer (same rgb555->rgb888 formula as the
//!           CLI/goldens -- GBA colour word: B = bits 0-4, G = 5-9,
//!           R = bits 10-14 -- so screenshots are pixel-identical to --png)
//!   audio : SDL callback draining the core ring at 48 kHz; when no device
//!           is available (headless / dummy driver / --audio off) a manual
//!           per-frame pump keeps the ring drained and counts samples
//!           (the 8887b4c headless lesson: audio is an OPTIONAL subsystem,
//!           never fatal -- SDL 2.32's dummy audio driver is demand-only)
//!   keys  : arrows = D-pad, Z=A, X=B, A=L, S=R, Enter=Start, Space=Select
//!   hotkeys: persistent TOP MENU BAR (File/Debug/View/Help, mouse
//!            clickable), F2 menu (load ROM / BIOS toggle / debugger / states),
//!            F1 save state, F3 load state, F4 save+load round-trip check,
//!           P pause, Tab fast-forward, F fullscreen, F8 screenshot (PPM),
//!           -/= window scale, Esc quit
//!
//! # Rust divergences (documented)
//!
//! * The C++ callback shares `Gui* g` with the main thread unsynchronised.
//!   Here the Machine lives behind a `Mutex`; the SDL audio callback locks
//!   it only to drain the ring. Observationally equivalent in every mode we
//!   verify, strictly safer.
//! * Test seam `--inject-key SC,...`: pushes synthetic SDL_KEYDOWN events
//!   through the real SDL event queue, so the FFI event-parse path (which
//!   --press bypasses) is provable headless. Rust-only addition.
//!
//! Usage: gba_gui [rom.gba] [--scale N] [--frames N] [--screenshot PATH.ppm]
//!                [--audio on|off] [--fast] [--throttle]
//!                [--press A,B,UP] [--state PATH] [--inject-key 29,46]
//!        --frames N runs exactly N frames then exits (headless verification
//!        mode; no audio device by default, manual pump instead).
mod sdl;
mod font;
mod overlay;
mod menubar;
mod config;

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Mutex;

use gba_core::machine::{Machine, K_FB_H, K_FB_W};

/// GBA timing (GBATEK: 16.78 MHz master clock, 280,896 cycles/frame).
/// Real-time period of one frame ~= 16.740 ms (~59.73 Hz). C++ `kFrameMs`.
const FRAME_MS: f64 = 1000.0 * 280896.0 / 16780000.0;

/// GBA key bits (gba.h GBA_KEY_*).
const KEY_A: u16 = 1 << 0;
const KEY_B: u16 = 1 << 1;
const KEY_SELECT: u16 = 1 << 2;
const KEY_START: u16 = 1 << 3;
const KEY_RIGHT: u16 = 1 << 4;
const KEY_LEFT: u16 = 1 << 5;
const KEY_UP: u16 = 1 << 6;
const KEY_DOWN: u16 = 1 << 7;
const KEY_R: u16 = 1 << 8;
const KEY_L: u16 = 1 << 9;

/// scancode -> GBA key (C++ kKeys).
const KEY_BINDS: [(u32, u16); 10] = [
    (sdl::SC_RIGHT, KEY_RIGHT),
    (sdl::SC_LEFT, KEY_LEFT),
    (sdl::SC_UP, KEY_UP),
    (sdl::SC_DOWN, KEY_DOWN),
    (sdl::SC_Z, KEY_A),
    (sdl::SC_X, KEY_B),
    (sdl::SC_A, KEY_L),
    (sdl::SC_S, KEY_R),
    (sdl::SC_RETURN, KEY_START),
    (sdl::SC_SPACE, KEY_SELECT),
];

/// --press names (C++ kPresses).
fn press_key(name: &str) -> Option<u16> {
    Some(match name {
        "A" => KEY_A,
        "B" => KEY_B,
        "L" => KEY_L,
        "R" => KEY_R,
        "START" => KEY_START,
        "SELECT" => KEY_SELECT,
        "UP" => KEY_UP,
        "DOWN" => KEY_DOWN,
        "LEFT" => KEY_LEFT,
        "RIGHT" => KEY_RIGHT,
        _ => return None,
    })
}

/// RGB555 -> RGB888 (identical formula to the CLI/goldens). GBA stores
/// B bits 0-4, G bits 5-9, R bits 10-14 (GBATEK BGR555).
fn rgb555_to_rgb888(v: u32) -> [u8; 3] {
    let r5 = v & 0x1F;
    let g5 = (v >> 5) & 0x1F;
    let b5 = (v >> 10) & 0x1F;
    [
        ((r5 << 3) | (r5 >> 2)) as u8,
        ((g5 << 3) | (g5 >> 2)) as u8,
        ((b5 << 3) | (b5 >> 2)) as u8,
    ]
}

/// RGB555 framebuffer -> ARGB8888 staging buffer (same formula as before).
fn fb_to_argb(fb: &[u32]) -> Vec<u32> {
    let mut argb = vec![0u32; fb.len()];
    for (i, &v) in fb.iter().enumerate() {
        let rgb = rgb555_to_rgb888(v);
        argb[i] =
            0xFF00_0000 | ((rgb[0] as u32) << 16) | ((rgb[1] as u32) << 8) | (rgb[2] as u32);
    }
    argb
}

/// Live CPU snapshot for the debugger overlay (call under the machine lock;
/// IE/IF/DMA reads go through the pure MMIO read path).
fn build_dbg_info(m: &mut Machine) -> overlay::DbgInfo {
    let pc = m.cpu.r[15];
    let mut dma = [ (0u32, 0u16); 4 ];
    for (i, slot) in dma.iter_mut().enumerate() {
        let base = 0x0400_00B0u32 + i as u32 * 12;
        let ctl = m.bus.read32(base, pc, false);
        let cnt = m.bus.read16(base + 0xA, pc, false);
        *slot = (ctl, cnt);
    }
    overlay::DbgInfo {
        regs: m.cpu.r,
        cpsr: m.cpu.cpsr,
        thumb: m.cpu.thumb,
        ime: m.cpu.ime,
        halted: m.cpu.halted,
        cycles: m.cpu.cycles,
        ie: m.bus.read16(0x0400_0200, pc, false),
        iff: m.bus.read16(0x0400_0202, pc, false),
        dma,
    }
}

/// Shared state for the SDL audio callback (raw pointer to the callback
/// thread; lives until SDL_CloseAudioDevice). The machine pointer is the
/// one owned by the main-thread Gui -- intentionally shared, serialised by
/// its Mutex.
struct AudioCtx {
    /// Boxed so the (multi-hundred-KB) Machine lives on the heap: the
    /// Windows main thread has a 1 MiB stack and Machine::new() on the
    /// stack overflowed it (PPU framebuffer + bus arrays).
    machine: *const Mutex<Box<Machine>>,
    cb_count: AtomicU64,
    cb_samples: AtomicU64,
    cb_underruns: AtomicU64,
}

unsafe extern "C" fn audio_callback(
    userdata: *mut std::os::raw::c_void,
    stream: *mut u8,
    len: std::os::raw::c_int,
) {
    let ctx = &*(userdata as *const AudioCtx);
    ctx.cb_count.fetch_add(1, SeqCst);
    let max_samples = (len / 2) as usize;
    let n = {
        let machine = &*ctx.machine;
        let mut m = machine.lock().expect("machine mutex poisoned");
        let out: &mut [i16] =
            unsafe { std::slice::from_raw_parts_mut(stream as *mut i16, max_samples) };
        m.ring.read_some(out) as usize
    };
    if n < max_samples {
        // underrun: silence the remainder
        unsafe {
            std::ptr::write_bytes(stream.add(n * 2), 0, (max_samples - n) * 2);
        }
        ctx.cb_underruns.fetch_add(1, SeqCst);
    }
    ctx.cb_samples.fetch_add(n as u64, SeqCst);
}

struct Gui {
    machine: Mutex<Box<Machine>>,
    win: *mut sdl::SDL_Window,
    ren: *mut sdl::SDL_Renderer,
    tex: *mut sdl::SDL_Texture,
    dev: u32,
    /// manual-pump sample counter (C++ pumpSamples)
    pump_samples: u64,
    /// held keys (released wholesale on window-focus loss)
    held: u16,
    /// --press keys, applied after ROM load
    press_queue: Vec<u16>,
    /// --inject-key scancodes (test seam), pushed after window creation
    inject_queue: Vec<u32>,
    /// 0 = interactive until quit (C++ framesTarget)
    frames_target: u32,
    frames_run: u32,
    fast: bool, // Tab / --fast: uncapped
    paused: bool,
    quit: bool,
    fullscreen: bool,
    scale: i32,
    rom_name: String,
    state_path: String,
    screenshot_path: String,
    /// speed reporting (C++ t0 / emuMsEma)
    t0: std::time::Instant,
    emu_ms_ema: f64,
    /// F2 menu / debugger overlay state.
    ov: overlay::Overlay,
    /// ROM being run (for menu reload), its directory (ROM browser)
    /// and the browser's resolved paths, BIOS path + toggle state.
    rom_path: String,
    rom_dir: String,
    rom_paths: Vec<String>,
    bios_path: String,
    /// gba-emu.json persistence: where settings are stored, the loaded
    /// audio setting, and the "nothing booted yet" launcher state.
    cfg_path: String,
    cfg_audio: bool,
    no_rom: bool,
    /// Persistent top menu bar (menubar.rs): its texture + open/hover state.
    bar_tex: *mut sdl::SDL_Texture,
    bar: menubar::BarState,
}

impl Gui {
    fn set_key(&mut self, key: u16, down: bool) {
        let mut m = self.machine.lock().unwrap();
        m.bus.set_key(key, down);
        if down {
            self.held |= key;
        } else {
            self.held &= !key;
        }
    }

    fn release_all(&mut self) {
        if self.held != 0 {
            let mut m = self.machine.lock().unwrap();
            m.bus.set_key(self.held, false);
            self.held = 0;
        }
    }

    /// Compose one frame: (game ARGB 240x160, bar ARGB 240x12). Draws the
    /// F2 overlay and -- while a top-bar dropdown is open -- the dropdown on
    /// the top game rows; the bar itself is a separate texture.
    fn compose(&mut self) -> (Vec<u32>, Vec<u32>) {
        let (fb, dbg): (Vec<u32>, Option<overlay::DbgInfo>) = {
            let mut m = self.machine.lock().unwrap();
            let dbg = if self.ov.screen == overlay::Screen::Debug {
                Some(build_dbg_info(&mut m))
            } else {
                None
            };
            (m.fb().to_vec(), dbg)
        };
        let mut argb = fb_to_argb(&fb);
        if self.ov.is_open() {
            overlay::draw(&mut argb, K_FB_W, K_FB_H, &self.ov, dbg.as_ref());
        }
        let menus = self.build_menus();
        if let Some(mi) = self.bar.open {
            if let Some(menu) = menus.get(mi) {
                let x0 = menubar::bar_rects(&menus)[mi].0;
                menubar::draw_drop(&mut argb, K_FB_W, menu, x0, self.bar.sel);
            }
        }
        let mut bar_buf = vec![0u32; menubar::BAR_W * menubar::BAR_H];
        menubar::draw_bar(&mut bar_buf, &menus, &self.bar);
        (argb, bar_buf)
    }

    fn present_frame(&mut self) {
        let (argb, bar_buf) = self.compose();
        let mut pixels: *mut std::os::raw::c_void = std::ptr::null_mut();
        let mut pitch: std::os::raw::c_int = 0;
        let rc =
            unsafe { sdl::SDL_LockTexture(self.tex, std::ptr::null(), &mut pixels, &mut pitch) };
        if rc == 0 && !pixels.is_null() {
            let pitch = pitch as usize;
            let row_b = K_FB_W * 4;
            for y in 0..K_FB_H {
                let dst = unsafe {
                    std::slice::from_raw_parts_mut(pixels.add(y * pitch) as *mut u32, row_b / 4)
                };
                dst.copy_from_slice(&argb[y * K_FB_W..(y + 1) * K_FB_W]);
            }
        }
        unsafe { sdl::SDL_UnlockTexture(self.tex); }
        // menubar texture (240x12 logical)
        let mut bpixels: *mut std::os::raw::c_void = std::ptr::null_mut();
        let mut bpitch: std::os::raw::c_int = 0;
        let brc = unsafe {
            sdl::SDL_LockTexture(self.bar_tex, std::ptr::null(), &mut bpixels, &mut bpitch)
        };
        if brc == 0 && !bpixels.is_null() {
            let bpitch = bpitch as usize;
            let row_b = menubar::BAR_W * 4;
            for y in 0..menubar::BAR_H {
                let dst = unsafe {
                    std::slice::from_raw_parts_mut(
                        bpixels.add(y * bpitch) as *mut u32,
                        row_b / 4,
                    )
                };
                dst.copy_from_slice(&bar_buf[y * menubar::BAR_W..(y + 1) * menubar::BAR_W]);
            }
        }
        unsafe {
            sdl::SDL_UnlockTexture(self.bar_tex);
            sdl::SDL_RenderClear(self.ren);
            let s = self.scale;
            let bar_win = (menubar::BAR_H as i32) * s;
            let game_dst = sdl::SDL_Rect { x: 0, y: bar_win, w: 240 * s, h: 160 * s };
            let bar_dst = sdl::SDL_Rect { x: 0, y: 0, w: 240 * s, h: bar_win };
            sdl::SDL_RenderCopy(self.ren, self.tex, std::ptr::null(), &game_dst);
            sdl::SDL_RenderCopy(self.ren, self.bar_tex, std::ptr::null(), &bar_dst);
            sdl::SDL_RenderPresent(self.ren);
        }
    }

    /// Manual pump for the no-device case (headless / dummy / --audio off).
    fn pump_audio_manual(&mut self) {
        let mut m = self.machine.lock().unwrap();
        let mut scratch = [0i16; 1024];
        loop {
            let n = m.ring.read_some(&mut scratch);
            self.pump_samples += n as u64;
            if (n as usize) < scratch.len() {
                break;
            }
        }
    }

    fn write_screenshot(&self, path: &str) -> bool {
        if path.is_empty() {
            return false;
        }
        let (fb, dbg): (Vec<u32>, Option<overlay::DbgInfo>) = {
            let mut m = self.machine.lock().unwrap();
            let dbg = if self.ov.screen == overlay::Screen::Debug {
                Some(build_dbg_info(&mut m))
            } else {
                None
            };
            (m.fb().to_vec(), dbg)
        };
        let mut argb = fb_to_argb(&fb);
        if self.ov.is_open() {
            overlay::draw(&mut argb, K_FB_W, K_FB_H, &self.ov, dbg.as_ref());
        }
        let mut rgb = vec![0u8; argb.len() * 3];
        for (i, &v) in argb.iter().enumerate() {
            rgb[i * 3..i * 3 + 3].copy_from_slice(&[(v >> 16) as u8, (v >> 8) as u8, v as u8]);
        }
        use std::io::Write;
        let mut f = match std::fs::File::create(path) {
            Ok(f) => f,
            Err(_) => {
                eprintln!("gui: cannot write screenshot '{}'", path);
                return false;
            }
        };
        let _ = write!(f, "P6\n{} {}\n255\n", K_FB_W, K_FB_H);
        let _ = f.write_all(&rgb);
        eprintln!("gui: screenshot -> {}", path);
        true
    }

    fn update_title(&self) {
        let elapsed = self.t0.elapsed().as_secs_f64();
        let fps = if elapsed > 0.0 {
            self.frames_run as f64 / elapsed
        } else {
            0.0
        };
        let speed = if self.emu_ms_ema > 0.0 {
            FRAME_MS / self.emu_ms_ema * 100.0
        } else {
            100.0
        };
        let speed = if speed > 999.0 { 999.0 } else { speed };
        let title = format!(
            "gba_gui -- {} -- {:.0}% ({:.1} fps{}{}{}{})",
            self.rom_name,
            speed,
            fps,
            if self.paused { " [PAUSED]" } else { "" },
            if self.fast { " [FAST]" } else { "" },
            if self.ov.is_open() { " [MENU]" } else { "" },
            if self.ov.bios_on { " [BIOS]" } else { "" }
        );
        unsafe {
            let c = std::ffi::CString::new(title).unwrap();
            sdl::SDL_SetWindowTitle(self.win, c.as_ptr());
        }
    }

    fn resize_window(&self) {
        unsafe {
            sdl::SDL_SetWindowSize(
                self.win,
                240 * self.scale,
                (160 + menubar::BAR_H as i32) * self.scale,
            );
        }
    }

    fn do_save_state(&mut self) -> bool {
        let mut m = self.machine.lock().unwrap();
        match m.save_state_file(&self.state_path) {
            Ok(()) => {
                eprintln!("gui: state saved -> {}", self.state_path);
                true
            }
            Err(err) => {
                eprintln!("gui: save-state FAILED: {}", err);
                false
            }
        }
    }

    fn do_load_state(&mut self) -> bool {
        let mut m = self.machine.lock().unwrap();
        match m.load_state_file(&self.state_path) {
            Ok(()) => {
                let c = m.cpu.cycles;
                eprintln!("gui: state loaded <- {} (cycle {})", self.state_path, c);
                true
            }
            Err(err) => {
                eprintln!("gui: load-state FAILED: {}", err);
                false
            }
        }
    }

    fn handle_event(&mut self, e: &sdl::SDL_Event) {
        if e.ty == sdl::SDL_QUIT {
            self.quit = true;
            return;
        }
        if e.ty == sdl::SDL_WINDOWEVENT {
            let we = e.window_event();
            if we == sdl::SDL_WINDOWEVENT_FOCUS_LOST || we == sdl::SDL_WINDOWEVENT_HIDDEN {
                self.release_all();
            }
            return;
        }
        // Overlay menus consume ALL keys while open (game keys never leak).
        if self.ov.is_open() {
            if e.ty == sdl::SDL_KEYDOWN {
                self.menu_key(e.key_scancode());
            }
            return;
        }
        // Top menu bar: an open dropdown consumes mouse+keys; otherwise only
        // hover/click on the bar strip is handled here (game keys below).
        if self.bar.open.is_some() {
            match e.ty {
                sdl::SDL_MOUSEMOTION => self.bar_motion(e.mouse_x(), e.mouse_y()),
                sdl::SDL_MOUSEBUTTONDOWN if e.mouse_button() == 1 => {
                    self.bar_click(e.mouse_x(), e.mouse_y())
                }
                sdl::SDL_KEYDOWN => self.bar_key(e.key_scancode()),
                _ => {}
            }
            return;
        }
        if e.ty == sdl::SDL_MOUSEMOTION {
            self.bar_motion(e.mouse_x(), e.mouse_y());
            return;
        }
        if e.ty == sdl::SDL_MOUSEBUTTONDOWN && e.mouse_button() == 1 {
            self.bar_click(e.mouse_x(), e.mouse_y());
            return;
        }
        if e.ty != sdl::SDL_KEYDOWN && e.ty != sdl::SDL_KEYUP {
            return;
        }
        let down = e.ty == sdl::SDL_KEYDOWN;
        let sc = e.key_scancode();
        if down {
            match sc {
                sdl::SC_F2 => {
                    self.open_menu();
                    return;
                }
                sdl::SC_ESCAPE => {
                    self.quit = true;
                    return;
                }
                sdl::SC_F => {
                    self.fullscreen = !self.fullscreen;
                    unsafe {
                        sdl::SDL_SetWindowFullscreen(
                            self.win,
                            if self.fullscreen {
                                sdl::SDL_WINDOW_FULLSCREEN
                            } else {
                                0
                            },
                        );
                    }
                    self.save_config();
                    return;
                }
                sdl::SC_F1 => {
                    self.do_save_state();
                    return;
                }
                sdl::SC_F3 => {
                    self.do_load_state();
                    return;
                }
                sdl::SC_F4 => {
                    // save+load round-trip check
                    let ok = self.do_save_state() && self.do_load_state();
                    eprintln!("gui: state round-trip {}", if ok { "OK" } else { "FAILED" });
                    return;
                }
                sdl::SC_P => {
                    self.paused = !self.paused;
                    if self.paused {
                        self.release_all();
                    }
                    return;
                }
                sdl::SC_TAB => {
                    self.fast = !self.fast;
                    self.save_config();
                    return;
                }
                sdl::SC_F8 => {
                    // C++: F8 writes to the configured path or the default
                    // name; the exit-time write only happens when a path was
                    // configured.
                    if self.screenshot_path.is_empty() {
                        self.write_screenshot("gui_screenshot.ppm");
                    } else {
                        let p = self.screenshot_path.clone();
                        self.write_screenshot(&p);
                    }
                    return;
                }
                sdl::SC_EQUALS | sdl::SC_KP_PLUS => {
                    if self.scale < 5 {
                        self.scale += 1;
                        self.resize_window();
                        self.save_config();
                    }
                    return;
                }
                sdl::SC_MINUS => {
                    if self.scale > 1 {
                        self.scale -= 1;
                        self.resize_window();
                        self.save_config();
                    }
                    return;
                }
                _ => {}
            }
        }
        for &(ksc, key) in KEY_BINDS.iter() {
            if sc == ksc {
                self.set_key(key, down);
                return;
            }
        }
    }
    // --- F2 menu / debugger -------------------------------------------------

    fn open_menu(&mut self) {
        self.ov.status.clear();
        self.ov.sel = 0;
        self.ov.scroll = 0;
        self.build_main_menu();
    }

    fn build_main_menu(&mut self) {
        use overlay::Screen;
        self.ov.screen = Screen::Main;
        self.ov.title = format!("GBA MENU -- {}", self.rom_name);
        self.ov.items = vec![
            "Load ROM...".to_string(),
            if self.ov.bios_on {
                "BIOS: ON (Reload to apply)".to_string()
            } else {
                "BIOS: OFF".to_string()
            },
            "Reload ROM".to_string(),
            "Debugger (CPU state, [D] dump)".to_string(),
            "Save state".to_string(),
            "Load state".to_string(),
            "Screenshot".to_string(),
            if self.paused { "Resume".to_string() } else { "Pause".to_string() },
            "Quit".to_string(),
        ];
        self.ov.footer = "UP/DN move  ENTER select  ESC close";
        if self.ov.sel >= self.ov.items.len() {
            self.ov.sel = 0;
        }
    }

    fn close_menu(&mut self) {
        self.ov.screen = overlay::Screen::Off;
        self.ov.status.clear();
    }

    fn menu_move(&mut self, delta: isize) {
        if self.ov.items.is_empty() {
            return;
        }
        let n = self.ov.items.len() as isize;
        let mut sel = self.ov.sel as isize + delta;
        if sel < 0 {
            sel = 0;
        }
        if sel >= n {
            sel = n - 1;
        }
        self.ov.sel = sel as usize;
        // keep the selection inside the 10-row window
        if self.ov.sel < self.ov.scroll {
            self.ov.scroll = self.ov.sel;
        }
        if self.ov.sel >= self.ov.scroll + 10 {
            self.ov.scroll = self.ov.sel - 9;
        }
    }

    /// Build the live CPU snapshot for the debugger view (machine locked).
    fn menu_key(&mut self, sc: u32) {
        use overlay::Screen as S;
        match self.ov.screen {
            S::Off => {}
            S::Main => match sc {
                sdl::SC_F2 | sdl::SC_ESCAPE => {
                    if self.no_rom {
                        self.quit = true;
                    } else {
                        self.close_menu();
                    }
                }
                sdl::SC_UP | sdl::SC_W => self.menu_move(-1),
                sdl::SC_DOWN | sdl::SC_S => self.menu_move(1),
                sdl::SC_RETURN => self.menu_activate(),
                _ => {}
            },
            S::RomList => match sc {
                sdl::SC_F2 => {
                    if self.no_rom {
                        self.quit = true;
                    } else {
                        self.close_menu();
                    }
                }
                sdl::SC_ESCAPE | sdl::SC_BACKSPACE => {
                    if self.no_rom {
                        // launcher: there is no game behind the menu
                        self.quit = true;
                    } else {
                        self.ov.sel = 0;
                        self.ov.scroll = 0;
                        self.build_main_menu();
                    }
                }
                sdl::SC_UP | sdl::SC_W => self.menu_move(-1),
                sdl::SC_DOWN | sdl::SC_S => self.menu_move(1),
                sdl::SC_RETURN => self.load_rom_selected(),
                _ => {}
            },
            S::Debug => match sc {
                sdl::SC_F2 | sdl::SC_ESCAPE | sdl::SC_B | sdl::SC_BACKSPACE => {
                    self.build_main_menu();
                    self.ov.sel = 3; // back on the Debugger item
                }
                sdl::SC_D => self.dump_debug_log(),
                _ => {}
            },
        }
    }

    fn menu_activate(&mut self) {
        use overlay::Screen as S;
        match self.ov.sel {
            0 => self.scan_roms(),
            1 => {
                if self.bios_path.is_empty() {
                    self.ov.status = "No BIOS path -- start with --bios <file>".to_string();
                } else {
                    self.ov.bios_on = !self.ov.bios_on;
                    self.ov.status =
                        if self.ov.bios_on { "BIOS ON -- Reload ROM to apply".to_string() }
                        else { "BIOS OFF -- Reload ROM to apply".to_string() };
                    self.build_main_menu();
                    self.save_config();
                }
            }
            2 => self.reload_rom(),
            3 => {
                self.ov.screen = S::Debug;
                self.ov.status.clear();
            }
            4 => {
                let ok = self.do_save_state();
                self.ov.status = if ok { "state saved".to_string() } else { "save FAILED".to_string() };
            }
            5 => {
                let ok = self.do_load_state();
                self.ov.status = if ok { "state loaded".to_string() } else { "load FAILED".to_string() };
            }
            6 => {
                let p = if self.screenshot_path.is_empty() {
                    "gui_screenshot.ppm".to_string()
                } else {
                    self.screenshot_path.clone()
                };
                let ok = self.write_screenshot(&p);
                self.ov.status = if ok { format!("shot -> {}", p) } else { "screenshot FAILED".to_string() };
            }
            7 => {
                self.paused = !self.paused;
                if self.paused {
                    self.release_all();
                }
                self.ov.status = if self.paused { "paused".to_string() } else { "running".to_string() };
                self.build_main_menu();
            }
            8 => self.quit = true,
            _ => {}
        }
    }

    /// Fill the ROM browser from `rom_dir` (*.gba, sorted).
    fn scan_roms(&mut self) {
        let mut found: Vec<(String, String)> = Vec::new();
        match std::fs::read_dir(&self.rom_dir) {
            Ok(rd) => {
                for ent in rd.flatten() {
                    let path = ent.path();
                    let name = ent.file_name().to_string_lossy().into_owned();
                    if path.is_file()
                        && path.extension().map_or(false, |e| e.to_string_lossy().eq_ignore_ascii_case("gba"))
                    {
                        found.push((name, path.to_string_lossy().into_owned()));
                    }
                }
            }
            Err(_) => {
                self.ov.status = format!("cannot read dir '{}'", self.rom_dir);
                return;
            }
        }
        found.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        if found.is_empty() {
            self.ov.status = format!("no .gba files in '{}'", self.rom_dir);
            return;
        }
        self.ov.screen = overlay::Screen::RomList;
        self.ov.title = format!("LOAD ROM -- {}", self.rom_dir);
        self.ov.items = found.iter().map(|(n, _)| n.clone()).collect();
        self.rom_paths = found.into_iter().map(|(_, p)| p).collect();
        self.ov.sel = 0;
        self.ov.scroll = 0;
        self.ov.footer = "UP/DN move  ENTER load  B/back";
        self.ov.status.clear();
    }

    /// Replace the machine in place (Mutex address stays stable -- the audio
    /// callback pointer keeps working) with an optionally BIOS-booted ROM.
    fn swap_machine(&mut self, rom_path: &str) -> Result<(), String> {
        let mut g = self.machine.lock().unwrap();
        let mut nm = Box::new(Machine::new());
        if self.ov.bios_on && !self.bios_path.is_empty() && !nm.load_bios(&self.bios_path) {
            return Err(format!("BIOS load failed: '{}'", self.bios_path));
        }
        if !nm.boot(rom_path, &gba_core::machine::SavOpts::default()) {
            return Err(format!("cannot load ROM '{}'", rom_path));
        }
        *g = nm;
        Ok(())
    }

    fn apply_loaded(&mut self, rom_path: &str) {
        self.rom_path = rom_path.to_string();
        self.rom_name = base_name(rom_path);
        self.held = 0; // fresh machine has no key state
        self.frames_run = 0;
        self.no_rom = false;
        if self.state_path.is_empty() {
            self.state_path = format!("{}.gstate", self.rom_path);
        }
        self.close_menu();
        self.save_config();
    }

    fn load_rom_selected(&mut self) {
        if self.ov.sel >= self.rom_paths.len() {
            return;
        }
        let path = self.rom_paths[self.ov.sel].clone();
        match self.swap_machine(&path) {
            Ok(()) => {
                self.apply_loaded(&path);
                eprintln!("gui: ROM loaded <- {}", path);
            }
            Err(e) => {
                eprintln!("gui: {}", e);
                self.ov.status = e;
            }
        }
    }

    fn reload_rom(&mut self) {
        let path = self.rom_path.clone();
        match self.swap_machine(&path) {
            Ok(()) => {
                self.apply_loaded(&path);
                eprintln!("gui: ROM reloaded (BIOS {})", if self.ov.bios_on { "on" } else { "off" });
            }
            Err(e) => self.ov.status = e,
        }
    }

    /// Debugger [D]: write a full core dump via the shared debuglog module.
    fn dump_debug_log(&mut self) {
        let path = format!("{}.dbglog", self.rom_name);
        let rom = self.rom_name.clone();
        let mut g = self.machine.lock().unwrap();
        let mut guard = gba_core::debuglog::DebugGuard::new(path.clone(), rom);
        guard.dump(&mut g, "gui debugger manual dump [D]");
        drop(guard);
        drop(g);
        self.ov.status = format!("dump -> {}", path);
    }

    /// Persist the current settings to gba-emu.json. Headless --frames
    /// verification runs never write (they must not touch user state).
    fn save_config(&self) {
        if self.frames_target > 0 {
            return;
        }
        let c = config::Config {
            rom: self.rom_path.clone(),
            rom_dir: self.rom_dir.clone(),
            bios: self.bios_path.clone(),
            bios_on: self.ov.bios_on,
            scale: self.scale,
            fullscreen: self.fullscreen,
            fast: self.fast,
            audio: self.cfg_audio,
        };
        if let Err(e) = c.save(&self.cfg_path) {
            eprintln!("gui: cannot write config '{}': {}", self.cfg_path, e);
        }
    }

    /// First run without a ROM: open the ROM browser directly (falling
    /// back to the main menu when the directory holds no *.gba).
    fn open_launcher(&mut self) {
        self.ov.sel = 0;
        self.ov.scroll = 0;
        self.ov.status.clear();
        self.scan_roms();
        if !matches!(self.ov.screen, overlay::Screen::RomList) {
            self.build_main_menu();
            if self.ov.status.is_empty() {
                self.ov.status = "No ROM configured -- Load ROM...".to_string();
            }
        }
    }

    // --- persistent top menu bar -------------------------------------------

    /// Build the bar menus fresh (labels depend on BIOS/pause/fast state).
    fn build_menus(&self) -> Vec<menubar::Menu> {
        use menubar::{Action, Item, Menu};
        let it = |label: &str, action: Action| Item { label: label.to_string(), action };
        vec![
            Menu {
                label: "File",
                items: vec![
                    it("Load ROM...", Action::LoadRom),
                    it(
                        if self.ov.bios_on { "BIOS: ON" } else { "BIOS: OFF" },
                        Action::BiosToggle,
                    ),
                    it("Reload ROM", Action::ReloadRom),
                    it("Save state", Action::SaveState),
                    it("Load state", Action::LoadState),
                    it("Screenshot", Action::Screenshot),
                    it(if self.paused { "Resume" } else { "Pause" }, Action::Pause),
                    it("Quit", Action::Quit),
                ],
            },
            Menu {
                label: "Debug",
                items: vec![
                    it("Debugger (CPU state)", Action::Debugger),
                    it("Write core dump", Action::DumpLog),
                ],
            },
            Menu {
                label: "View",
                items: vec![
                    it(if self.paused { "Resume" } else { "Pause" }, Action::Pause),
                    it("Fullscreen", Action::Fullscreen),
                    it(
                        if self.fast { "Normal speed" } else { "Fast-forward" },
                        Action::Fast,
                    ),
                    it("Bigger window", Action::ScaleUp),
                    it("Smaller window", Action::ScaleDown),
                ],
            },
            Menu {
                label: "Help",
                items: vec![it("Full menu (F2)", Action::Help)],
            },
        ]
    }

    /// Window pixels -> logical bar/game-buffer pixels.
    fn to_logical(&self, wx: i32, wy: i32) -> (usize, usize) {
        let s = self.scale.max(1);
        let lx = if wx > 0 { (wx / s) as usize } else { 0 };
        let ly = if wy > 0 { (wy / s) as usize } else { 0 };
        (lx, ly)
    }

    fn bar_open_menu(&mut self, mi: usize) {
        self.bar.open = Some(mi);
        self.bar.sel = 0;
    }

    fn bar_close(&mut self) {
        self.bar.open = None;
        self.bar.hover = None;
    }

    /// Mouse moved: hover-highlight bar labels; switch the dropdown when the
    /// cursor crosses another label while one is open (classic behaviour).
    fn bar_motion(&mut self, wx: i32, wy: i32) {
        let (lx, ly) = self.to_logical(wx, wy);
        let menus = self.build_menus();
        let hit = menubar::hit_bar(&menus, lx, ly);
        if self.bar.open.is_some() {
            if let Some(mi) = hit {
                if Some(mi) != self.bar.open {
                    self.bar_open_menu(mi);
                }
            }
        } else {
            self.bar.hover = hit;
        }
    }

    /// Left click: open/switch/close dropdowns, activate rows.
    fn bar_click(&mut self, wx: i32, wy: i32) {
        let (lx, ly) = self.to_logical(wx, wy);
        let menus = self.build_menus();
        if let Some(mi) = self.bar.open {
            if ly < menubar::BAR_H {
                // click on a bar label: switch (or close the same one)
                match menubar::hit_bar(&menus, lx, ly) {
                    Some(j) if j != mi => self.bar_open_menu(j),
                    _ => self.bar_close(),
                }
                return;
            }
            let gye = ly - menubar::BAR_H;
            let x0 = menubar::bar_rects(&menus)[mi].0;
            match menubar::hit_drop(&menus[mi], x0, lx, gye) {
                Some(row) => {
                    let action = menus[mi].items[row].action;
                    self.bar_close();
                    self.bar_action(action);
                }
                None => self.bar_close(),
            }
            return;
        }
        if let Some(mi) = menubar::hit_bar(&menus, lx, ly) {
            self.bar_open_menu(mi);
        }
    }

    /// Keys while a dropdown is open (the bar consumes everything).
    fn bar_key(&mut self, sc: u32) {
        if sc == sdl::SC_ESCAPE || sc == sdl::SC_F2 {
            self.bar_close();
            return;
        }
        let Some(mi) = self.bar.open else { return };
        let menus = self.build_menus();
        let n = menus.len();
        match sc {
            sdl::SC_UP | sdl::SC_W => {
                if self.bar.sel > 0 {
                    self.bar.sel -= 1;
                }
            }
            sdl::SC_DOWN | sdl::SC_S => {
                if self.bar.sel + 1 < menus[mi].items.len() {
                    self.bar.sel += 1;
                }
            }
            sdl::SC_LEFT | sdl::SC_A => {
                self.bar_open_menu((mi + n - 1) % n);
            }
            sdl::SC_RIGHT | sdl::SC_D => {
                self.bar_open_menu((mi + 1) % n);
            }
            sdl::SC_RETURN => {
                let last = menus[mi].items.len() - 1;
                let action = menus[mi].items[self.bar.sel.min(last)].action;
                self.bar_close();
                self.bar_action(action);
            }
            _ => {}
        }
    }

    fn bar_action(&mut self, a: menubar::Action) {
        use menubar::Action as A;
        match a {
            A::LoadRom => self.scan_roms(),
            A::BiosToggle => {
                if self.bios_path.is_empty() {
                    eprintln!("gui: no BIOS path -- start with --bios <file>");
                } else {
                    self.ov.bios_on = !self.ov.bios_on;
                    self.reload_rom();
                    self.save_config();
                    eprintln!(
                        "gui: BIOS {} -- ROM reloaded",
                        if self.ov.bios_on { "ON" } else { "OFF" }
                    );
                }
            }
            A::ReloadRom => self.reload_rom(),
            A::Debugger => {
                self.ov.screen = overlay::Screen::Debug;
                self.ov.status.clear();
            }
            A::DumpLog => self.dump_debug_log(),
            A::SaveState => {
                self.do_save_state();
            }
            A::LoadState => {
                self.do_load_state();
            }
            A::Screenshot => {
                let p = if self.screenshot_path.is_empty() {
                    "gui_screenshot.ppm".to_string()
                } else {
                    self.screenshot_path.clone()
                };
                self.write_screenshot(&p);
            }
            A::Pause => {
                self.paused = !self.paused;
                if self.paused {
                    self.release_all();
                }
            }
            A::Fullscreen => {
                self.fullscreen = !self.fullscreen;
                unsafe {
                    sdl::SDL_SetWindowFullscreen(
                        self.win,
                        if self.fullscreen { sdl::SDL_WINDOW_FULLSCREEN } else { 0 },
                    );
                }
                self.save_config();
            }
            A::Fast => {
                self.fast = !self.fast;
                self.save_config();
            }
            A::ScaleUp => {
                if self.scale < 5 {
                    self.scale += 1;
                    self.resize_window();
                    self.save_config();
                }
            }
            A::ScaleDown => {
                if self.scale > 1 {
                    self.scale -= 1;
                    self.resize_window();
                    self.save_config();
                }
            }
            A::Help => self.open_menu(),
            A::Quit => self.quit = true,
        }
    }

    /// Composite PPM (bar rows above the game rows) for headless menubar
    /// verification: 240 x (BAR_H+160).
    fn write_menubar_shot(&mut self, path: &str) -> bool {
        let (argb, bar) = self.compose();
        let total_rows = menubar::BAR_H + K_FB_H as usize;
        let mut rgb = vec![0u8; menubar::BAR_W * total_rows * 3];
        let mut i = 0usize;
        for row in bar.iter().chain(argb.iter()) {
            rgb[i * 3..i * 3 + 3]
                .copy_from_slice(&[(row >> 16) as u8, (row >> 8) as u8, *row as u8]);
            i += 1;
        }
        use std::io::Write;
        let mut f = match std::fs::File::create(path) {
            Ok(f) => f,
            Err(_) => {
                eprintln!("gui: cannot write menubar shot '{}'", path);
                return false;
            }
        };
        let _ = write!(f, "P6\n{} {}\n255\n", menubar::BAR_W, total_rows);
        let _ = f.write_all(&rgb);
        eprintln!("gui: menubar shot -> {}", path);
        true
    }
}

fn base_name(p: &str) -> String {
    match p.rfind('/') {
        Some(i) => p[i + 1..].to_string(),
        None => p.to_string(),
    }
}

fn usage() {
    eprintln!(
        "usage: gba_gui [rom.gba] [options]\n\
         \x20 --scale N          integer window scale 1..5 (default 3)\n\
         \x20 --frames N         run exactly N frames then exit (headless mode)\n\
         \x20 --screenshot PATH  write a 240x160 PPM screenshot at exit (and F8)\n\
         \x20 --audio on|off     force the SDL audio device on/off\n\
         \x20 --fast             start uncapped (Tab toggles)\n\
         \x20 --throttle         throttle to ~59.73 fps in --frames mode\n\
         \x20 --press A,B,UP     hold keys during the run (verification helper)\n\
         \x20 --state PATH       savestate file (default <rom>.gstate)\n\
         \x20 --inject-key SC,.. push synthetic key events (FFI-path test seam)\n\
         \x20 --inject-click X,Y  push a synthetic mouse click (test seam)\n\
         \x20 --menubar-shot PATH  write a 240x172 PPM (bar+game) at exit\n\
         \x20 --bios PATH        real GBA BIOS (emibios); menu can toggle+reload\n\
         \x20 --romdir PATH      ROM-browser directory (default: the ROM\'s dir)\n\
         \x20 --config PATH      settings file (default: gba-emu.json next to the exe)\n\
         \x20 NO ARGUMENTS: the GUI opens from gba-emu.json (last ROM, BIOS toggle,\n\
         \x20 window scale, fullscreen, speed, audio). With no ROM configured a ROM\n\
         \x20 browser opens. Every change (ROM, BIOS, scale, fullscreen, speed) and\n\
         \x20 the clean exit are saved back to the config file.\n\
         \x20 A persistent TOP MENU BAR (File/Debug/View/Help) sits above the\n         \x20 game view: mouse-clickable, arrows/Enter navigate, Esc closes.\n         \x20 F2 also opens the full in-window menu (ROM, BIOS, debugger).\n"
    );
}

fn main() {
    // Machine (PPU framebuffer ~153 KB, bus/ROM arrays) plus its stack
    // temporaries blow past the 1 MiB Windows main-thread stack, so the
    // whole GUI runs on a thread with a 16 MiB stack.
    let child = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(run)
        .expect("gui: cannot spawn main thread");
    match child.join() {
        Ok(()) => {}
        Err(_) => std::process::exit(3), // thread panicked
    }
}

fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut rom_path = String::new();
    let mut frames_target = 0u32;
    let mut scale = 3i32;
    let mut screenshot_path = String::new();
    let mut state_path = String::new();
    let mut audio_force = false;
    let mut audio_on = true;
    let mut fast = false;
    let mut throttle = false;
    let mut press_queue: Vec<u16> = Vec::new();
    let mut inject_queue: Vec<u32> = Vec::new();
    let mut bios_path = String::new();
    let mut rom_dir = String::new();
    let mut menubar_shot = String::new();
    let mut inject_clicks: Vec<(i32, i32)> = Vec::new();
    let mut config_arg = String::new();

    let mut i = 0;
    while i < args.len() {
        let a = args[i].clone();
        macro_rules! next {
            ($what:expr) => {{
                i += 1;
                if i >= args.len() {
                    eprintln!("gui: {} needs a value", $what);
                    std::process::exit(2);
                }
                args[i].clone()
            }};
        }
        if a == "--help" || a == "-h" {
            usage();
            return;
        } else if a == "--scale" {
            let v: i32 = next!("--scale").parse().unwrap_or(3);
            scale = v.clamp(1, 5);
        } else if a == "--frames" {
            frames_target = next!("--frames").parse().unwrap_or(0);
        } else if a == "--screenshot" {
            screenshot_path = next!("--screenshot");
        } else if a == "--audio" {
            let v = next!("--audio");
            audio_force = true;
            audio_on = v == "on" || v == "1" || v == "true";
        } else if a == "--fast" {
            fast = true;
        } else if a == "--throttle" {
            throttle = true;
        } else if a == "--press" {
            let list = next!("--press");
            for name in list.split(',') {
                match press_key(name) {
                    Some(key) => press_queue.push(key),
                    None => {
                        if !name.is_empty() {
                            eprintln!("gui: unknown --press key '{}'", name);
                        }
                    }
                }
            }
        } else if a == "--inject-key" {
            let list = next!("--inject-key");
            for s in list.split(',') {
                if let Ok(sc) = s.trim().parse::<u32>() {
                    inject_queue.push(sc);
                }
            }
        } else if a == "--menubar-shot" {
            menubar_shot = next!("--menubar-shot");
        } else if a == "--inject-click" {
            let v = next!("--inject-click");
            let parts: Vec<&str> = v.split(',').collect();
            if parts.len() == 2 {
                match (parts[0].trim().parse::<i32>(), parts[1].trim().parse::<i32>()) {
                    (Ok(x), Ok(y)) => inject_clicks.push((x, y)),
                    _ => eprintln!("gui: --inject-click needs X,Y (window pixels)"),
                }
            }
        } else if a == "--bios" {
            bios_path = next!("--bios");
        } else if a == "--romdir" {
            rom_dir = next!("--romdir");
        } else if a == "--state" {
            state_path = next!("--state");
        } else if a == "--config" {
            config_arg = next!("--config");
        } else if !a.is_empty() && !a.starts_with('-') {
            rom_path = a;
        } else {
            eprintln!("gui: unknown option '{}'", a);
            usage();
            std::process::exit(2);
        }
        i += 1;
    }
    // --- gba-emu.json: settings persistence ---------------------------------
    // No arguments -> open from the config (last ROM, BIOS, window scale,
    // fullscreen, speed, audio). Command line always wins over the config.
    let config_path = if !config_arg.is_empty() {
        config_arg
    } else {
        config::Config::default_path()
    };
    let (cfg, cfg_existed) = config::Config::load(&config_path);
    if cfg_existed {
        eprintln!("gui: config loaded <- {}", config_path);
    }
    let bios_cli = !bios_path.is_empty();
    if bios_path.is_empty() && !cfg.bios.is_empty() {
        if std::path::Path::new(&cfg.bios).is_file() {
            bios_path = cfg.bios.clone();
        } else {
            eprintln!("gui: config BIOS '{}' missing -- ignoring", cfg.bios);
        }
    }
    if rom_path.is_empty() && !cfg.rom.is_empty() {
        if std::path::Path::new(&cfg.rom).is_file() {
            rom_path = cfg.rom.clone();
            eprintln!("gui: ROM from config <- {}", rom_path);
        } else {
            eprintln!(
                "gui: config ROM '{}' missing -- opening the ROM browser",
                cfg.rom
            );
        }
    }
    let scale_cli = args.iter().any(|a| a == "--scale");
    if !scale_cli {
        scale = cfg.scale.clamp(1, 5);
    }
    fast = fast || cfg.fast;
    let cfg_audio = cfg.audio;
    let launcher = rom_path.is_empty();

    let t0 = std::time::Instant::now();
    // Boot the machine first (C++: gba_new + gba_load_rom before SDL).
    // The Gui OWNS the machine (like C++ Gui owns Gba*) -- it is never
    // moved after creation, which the audio-callback raw pointer relies on.
    // Heap-allocate: Machine (PPU fb 153 KB + bus arrays) overflows the
    // 1 MiB Windows main-thread stack when constructed on the stack.
    let machine_mutex = Mutex::new(Box::new(Machine::new()));
    if !launcher {
        let mut m = machine_mutex.lock().unwrap();
        if !bios_path.is_empty() && !m.load_bios(&bios_path) {
            eprintln!("gui: cannot load BIOS '{}'", bios_path);
            std::process::exit(1);
        }
        if !m.boot(&rom_path, &gba_core::machine::SavOpts::default()) {
            eprintln!("gui: cannot load ROM '{}'", rom_path);
            std::process::exit(1);
        }
    }
    let rom_name = if launcher { String::new() } else { base_name(&rom_path) };
    if state_path.is_empty() && !launcher {
        state_path = format!("{}.gstate", rom_path);
    }

    // --- SDL init ----------------------------------------------------------
    // Video + events are mandatory. Audio is best-effort (8887b4c lesson).
    let rc = unsafe { sdl::SDL_Init(sdl::SDL_INIT_VIDEO | sdl::SDL_INIT_EVENTS) };
    if rc != 0 {
        eprintln!("gui: SDL_Init failed: {}", sdl::last_error());
        std::process::exit(2);
    }
    let audio_available = unsafe { sdl::SDL_InitSubSystem(sdl::SDL_INIT_AUDIO) } == 0;
    if !audio_available {
        eprintln!(
            "gui: audio subsystem unavailable ({}) -- continuing with manual pump",
            sdl::last_error()
        );
    }
    unsafe {
        let name = std::ffi::CString::new("SDL_HINT_RENDER_SCALE_QUALITY").unwrap();
        let val = std::ffi::CString::new("0").unwrap(); // nearest filter
        sdl::SDL_SetHint(name.as_ptr(), val.as_ptr());
    }
    let title = if rom_name.is_empty() {
        "gba_gui".to_string()
    } else {
        format!("gba_gui -- {}", rom_name)
    };
    let win = unsafe {
        let c = std::ffi::CString::new(title).unwrap();
        sdl::SDL_CreateWindow(
            c.as_ptr(),
            sdl::SDL_WINDOWPOS_CENTERED,
            sdl::SDL_WINDOWPOS_CENTERED,
            240 * scale,
            (160 + menubar::BAR_H as i32) * scale,
            sdl::SDL_WINDOW_SHOWN,
        )
    };
    if win.is_null() {
        eprintln!(
            "gui: cannot create window: {} (set SDL_VIDEODRIVER=dummy for headless)",
            sdl::last_error()
        );
        unsafe { sdl::SDL_Quit() };
        std::process::exit(2);
    }
    if cfg.fullscreen {
        unsafe { sdl::SDL_SetWindowFullscreen(win, sdl::SDL_WINDOW_FULLSCREEN) };
    }
    // Accelerated (D3D/GDI on Windows) first: SDL's software renderer is
    // invisible to Win32 window capture in this environment; the D3D
    // renderer is what the user actually sees. Software is the fallback.
    let ren = unsafe {
        let r = sdl::SDL_CreateRenderer(
            win,
            -1,
            sdl::SDL_RENDERER_ACCELERATED | sdl::SDL_RENDERER_PRESENTVSYNC,
        );
        if r.is_null() {
            sdl::SDL_CreateRenderer(win, -1, sdl::SDL_RENDERER_SOFTWARE)
        } else {
            r
        }
    };
    if ren.is_null() {
        eprintln!("gui: cannot create renderer: {}", sdl::last_error());
        unsafe {
            sdl::SDL_DestroyWindow(win);
            sdl::SDL_Quit()
        };
        std::process::exit(2);
    }
    let tex = unsafe {
        sdl::SDL_CreateTexture(
            ren,
            sdl::SDL_PIXELFORMAT_ARGB8888,
            sdl::SDL_TEXTUREACCESS_STREAMING,
            240,
            160,
        )
    };
    if tex.is_null() {
        eprintln!("gui: cannot create texture: {}", sdl::last_error());
        unsafe {
            sdl::SDL_DestroyRenderer(ren);
            sdl::SDL_DestroyWindow(win);
            sdl::SDL_Quit()
        };
        std::process::exit(2);
    }
    let bar_tex = unsafe {
        sdl::SDL_CreateTexture(
            ren,
            sdl::SDL_PIXELFORMAT_ARGB8888,
            sdl::SDL_TEXTUREACCESS_STREAMING,
            menubar::BAR_W as i32,
            menubar::BAR_H as i32,
        )
    };
    if bar_tex.is_null() {
        eprintln!("gui: cannot create menubar texture: {}", sdl::last_error());
        unsafe {
            sdl::SDL_DestroyRenderer(ren);
            sdl::SDL_DestroyWindow(win);
            sdl::SDL_Quit()
        };
        std::process::exit(2);
    }

    let rom_dir = if !rom_dir.is_empty() {
        rom_dir
    } else if !cfg.rom_dir.is_empty() && std::path::Path::new(&cfg.rom_dir).is_dir() {
        cfg.rom_dir.clone()
    } else if !launcher {
        match rom_path.rfind('/') {
            Some(i) if i > 0 => rom_path[..i].to_string(),
            _ => ".".to_string(),
        }
    } else {
        ".".to_string()
    };
    let bios_on = !bios_path.is_empty() && (bios_cli || cfg.bios_on);
    let mut gui = Gui {
        machine: machine_mutex,
        ov: {
            let mut o = overlay::Overlay::new();
            o.bios_on = bios_on;
            o
        },
        rom_path: rom_path.clone(),
        rom_dir,
        rom_paths: Vec::new(),
        bios_path: bios_path.clone(),
        cfg_path: config_path.clone(),
        cfg_audio,
        no_rom: launcher,
        bar_tex,
        bar: menubar::BarState::new(),
        win,
        ren,
        tex,
        dev: 0,
        pump_samples: 0,
        held: 0,
        press_queue,
        inject_queue,
        frames_target,
        frames_run: 0,
        fast,
        paused: false,
        quit: false,
        fullscreen: cfg.fullscreen,
        scale,
        rom_name,
        state_path,
        screenshot_path: screenshot_path.clone(),
        t0,
        emu_ms_ema: 0.0,
    };

    // Held keys from --press (applied after the ROM exists).
    let presses = gui.press_queue.clone();
    for &key in presses.iter() {
        gui.set_key(key, true);
    }
    // Test seam: synthetic keydowns through the real event queue.
    // Test seams: synthetic events through the real queue. Clicks are pushed
    // BEFORE keys so a --inject-click + --inject-key sequence models
    // "open the menu with the mouse, then navigate with the keys".
    for &(cx, cy) in inject_clicks.iter() {
        let mut ev = sdl::SDL_Event::new();
        ev.ty = sdl::SDL_MOUSEBUTTONDOWN;
        ev.set_mouse_click(cx, cy);
        unsafe { sdl::SDL_PushEvent(&mut ev) };
    }
    let injects = gui.inject_queue.clone();
    for &sc in injects.iter() {
        let mut ev = sdl::SDL_Event::new();
        ev.ty = sdl::SDL_KEYDOWN;
        ev.set_key_scancode(sc);
        ev.set_key_state(1); // SDL_PRESSED
        unsafe { sdl::SDL_PushEvent(&mut ev) };
    }

    // No ROM (first run / config without ROM): open straight into the ROM
    // browser; the machine stays un-booted until a ROM is picked.
    if gui.no_rom {
        gui.open_launcher();
    }

    // Audio device: interactive defaults ON; --frames mode defaults OFF
    // (the dummy audio driver never calls back -- the manual pump proves
    // the drain path instead). --audio on|off forces either way.
    let frames_mode = frames_target > 0;
    let want_device = audio_available
        && (if audio_force {
            audio_on
        } else if frames_mode {
            false
        } else {
            cfg_audio
        });
    // Pointer to the Gui-owned machine mutex, for the audio callback. The
    // Gui is never moved after this point (only mutated through &mut).
    let machine_ptr: *const Mutex<Box<Machine>> = &gui.machine;
    let mut audio_ctx: Option<Box<AudioCtx>> = None;
    if want_device {
        // Box::leak transfers ownership ONCE (the old `Box::new` +
        // `&mut *ctx` + later `Box::from_raw` pattern created a SECOND
        // owner and double-freed the ctx -- use-after-free, caught by the
        // SDL_AUDIODRIVER=dummy test showing garbage counters).
        let ctx: &mut AudioCtx = Box::leak(Box::new(AudioCtx {
            machine: machine_ptr,
            cb_count: AtomicU64::new(0),
            cb_samples: AtomicU64::new(0),
            cb_underruns: AtomicU64::new(0),
        }));
        let ctx_ptr: *mut AudioCtx = ctx;
        let spec = sdl::SDL_AudioSpec {
            freq: 48000,
            format: sdl::AUDIO_S16SYS,
            channels: 1,
            silence: 0,
            samples: 512,
            padding: 0,
            size: 0,
            callback: Some(audio_callback),
            userdata: ctx_ptr as *mut std::os::raw::c_void,
        };
        let mut have = sdl::SDL_AudioSpec {
            freq: 0,
            format: 0,
            channels: 0,
            silence: 0,
            samples: 0,
            padding: 0,
            size: 0,
            callback: None,
            userdata: std::ptr::null_mut(),
        };
        let dev = unsafe { sdl::SDL_OpenAudioDevice(std::ptr::null(), 0, &spec, &mut have, 0) };
        if dev == 0 {
            eprintln!(
                "gui: audio device unavailable ({}) -- manual pump",
                sdl::last_error()
            );
        } else {
            gui.dev = dev;
            unsafe { sdl::SDL_PauseAudioDevice(dev, 0) }; // resume = unpause(0)
                                                          // Keep the ctx alive for the device lifetime; reclaimed at
                                                          // shutdown (after SDL_CloseAudioDevice).
            audio_ctx = Some(unsafe { Box::from_raw(ctx_ptr) });
        }
        // If the device failed, ctx is dropped here -- the callback can
        // never run (device never opened).
    }

    // --- main loop ------------------------------------------------------------
    let do_throttle = throttle || !frames_mode; // interactive = throttled
    let mut next_frame = std::time::Instant::now();
    let frame_period = std::time::Duration::from_secs_f64(FRAME_MS / 1000.0);

    while !gui.quit {
        let mut ev = sdl::SDL_Event::new();
        while unsafe { sdl::SDL_PollEvent(&mut ev) } != 0 {
            gui.handle_event(&ev);
            if gui.quit {
                break;
            }
        }
        if gui.quit {
            break;
        }
        if frames_mode && gui.frames_run >= gui.frames_target {
            break;
        }
        if gui.no_rom && !gui.ov.is_open() {
            // nothing to emulate: keep the browser in front of the user
            gui.open_launcher();
            gui.present_frame();
            if frames_mode {
                break;
            }
            unsafe { sdl::SDL_Delay(5); }
            continue;
        }
        if gui.ov.is_open() || gui.bar.is_open() {
            // Menu open: freeze emulation, draw the overlay / bar dropdown.
            // In headless --frames mode the menu itself IS the verified
            // frame, so stop.
            gui.present_frame();
            if frames_mode {
                break;
            }
            unsafe { sdl::SDL_Delay(10) };
            continue;
        }
        if gui.paused {
            unsafe { sdl::SDL_Delay(10) };
            continue;
        }

        let t_f = std::time::Instant::now();
        {
            let mut m = gui.machine.lock().unwrap();
            m.run_frame();
        }
        gui.frames_run += 1;
        let emu_ms = t_f.elapsed().as_secs_f64() * 1000.0;
        gui.emu_ms_ema = if gui.emu_ms_ema == 0.0 {
            emu_ms
        } else {
            gui.emu_ms_ema * 0.9 + emu_ms * 0.1
        };

        if gui.dev == 0 {
            gui.pump_audio_manual();
        }
        gui.present_frame();
        if gui.frames_run.is_multiple_of(60) {
            gui.update_title();
        }

        if do_throttle && !gui.fast {
            next_frame += frame_period;
            let now = std::time::Instant::now();
            if next_frame > now {
                std::thread::sleep(next_frame - now);
            } else {
                next_frame = now; // behind: resync, no catch-up burst
            }
        }
    }

    // --- shutdown -------------------------------------------------------------
    gui.update_title();
    let exit_shot: String = gui.screenshot_path.clone();
    gui.write_screenshot(&exit_shot);
    if !menubar_shot.is_empty() {
        gui.write_menubar_shot(&menubar_shot);
    }
    gui.save_config();
    // Step 11 parity: the CLI writes the cart .sav on clean exit (driver.rs).
    // The GUI must flush the cart media too, or every in-game save is
    // silently lost when the window closes -- the "corrupt/empty save"
    // symptom users hit when playing through the GUI.
    {
        let mut m = gui.machine.lock().unwrap();
        if m.flush_sav() {
            eprintln!(
                "gui: wrote cart save -> {} ({})",
                m.sav_path,
                m.bus.cart_save().media().name()
            );
        }
        let (oob_w, oob_r) = m.bus.cart_save().eeprom_oob();
        if oob_w + oob_r > 0 {
            eprintln!(
                "gui: warn: {} EEPROM write(s) / {} read(s) beyond 8 KiB",
                oob_w, oob_r
            );
        }
    }
    // Order matters: pause + close the device FIRST (guarantees the
    // callback never runs again), only then read and free the ctx.
    if gui.dev != 0 {
        unsafe {
            sdl::SDL_PauseAudioDevice(gui.dev, 1);
            sdl::SDL_CloseAudioDevice(gui.dev);
        }
    }
    let (cb, samples, underruns) = match audio_ctx.take() {
        Some(ctx) => {
            let (c, s, u) = (
                ctx.cb_count.load(SeqCst),
                ctx.cb_samples.load(SeqCst),
                ctx.cb_underruns.load(SeqCst),
            );
            drop(ctx);
            (c, s, u)
        }
        None => (0, 0, 0),
    };
    let cycles = gui.machine.lock().unwrap().cpu.cycles;
    println!(
        "gui: frames={} cycles={} audio{{callbacks={} samples={} underruns={} pumped={}}} emuMs/frame~{:.2}",
        gui.frames_run, cycles, cb, samples, underruns, gui.pump_samples, gui.emu_ms_ema
    );
    unsafe {
        sdl::SDL_DestroyTexture(gui.tex);
        sdl::SDL_DestroyTexture(gui.bar_tex);
        sdl::SDL_DestroyRenderer(gui.ren);
        sdl::SDL_DestroyWindow(gui.win);
        sdl::SDL_Quit();
    }
}
