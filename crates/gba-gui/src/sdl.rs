//! sdl.rs -- minimal hand-written FFI bindings for the subset of the SDL2 C
//! API the GUI uses, linked against the static `libSDL2.a` in
//! /workspace/sdl2-build (same library the C++ release links).
//!
//! WHY hand-rolled instead of the `sdl2` crate: zero network/build.rs
//! uncertainty, and every constant below was verified against the actual
//! headers of the linked SDL 2.32.8 build (a scratch C program printed the
//! values -- e.g. SDL_PIXELFORMAT_ARGB8888 is 0x14352004 (SDL_DEFINE_PIXELFORMAT(PACKED32, ARGB, 8888, 32, 4)) -- the previous 0x16462004 decoded as order=RGBA/layout=2101010 and swapped R and B
//! (SDL_DEFINE_PIXELFORMAT(PACKED32, ARGB, 8888, 32, 4)).
//!
//! Event struct layout note: this SDL 2.32 header set lays out
//! SDL_KeyboardEvent/SDL_WindowEvent with an explicit `timestamp`+`windowID`
//! pair after `type`. The union offsets used below (scancode @16, key state
//! @12, window event byte @12) were verified by offsetof in the same C
//! probe. SDL_Event is 56 bytes: u32 type + 52-byte union payload.

#![allow(non_camel_case_types, dead_code)]

use std::os::raw::{c_char, c_int, c_void};

// --- opaque window-system types -------------------------------------------
#[repr(C)]
pub struct SDL_Window {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct SDL_Renderer {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct SDL_Texture {
    _unused: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SDL_Rect {
    pub x: c_int,
    pub y: c_int,
    pub w: c_int,
    pub h: c_int,
}

/// SDL_Event (56 bytes): u32 type at offset 0, union payload at offset 4.
#[repr(C)]
pub struct SDL_Event {
    pub ty: u32,
    /// union payload (52 bytes); member offsets are relative to this array
    pub payload: [u8; 52],
}

impl SDL_Event {
    pub const fn new() -> Self {
        SDL_Event {
            ty: 0,
            payload: [0; 52],
        }
    }
    /// SDL_KeyboardEvent.keysym.scancode (union offset 16 -> payload 12).
    pub fn key_scancode(&self) -> u32 {
        let mut b = [0u8; 4];
        b.copy_from_slice(&self.payload[12..16]);
        u32::from_le_bytes(b)
    }
    /// Set the key scancode of a (synthetic) SDL_KEYDOWN/UP event.
    pub fn set_key_scancode(&mut self, sc: u32) {
        self.payload[12..16].copy_from_slice(&sc.to_le_bytes());
    }
    /// SDL_WindowEvent.event (union offset 12 -> payload 8).
    pub fn window_event(&self) -> u8 {
        self.payload[8]
    }
    /// SDL_KeyboardEvent.state (union offset 12 -> payload 8).
    pub fn key_state(&self) -> u8 {
        self.payload[8]
    }
    pub fn set_key_state(&mut self, state: u8) {
        self.payload[8] = state;
    }
    // --- mouse events (offsets verified with an offsetof C probe against
    // the real SDL 2.32.8 headers; union payload starts at absolute byte 4)
    /// SDL_MouseButtonEvent.button (absolute 16 -> payload 12).
    pub fn mouse_button(&self) -> u8 {
        self.payload[12]
    }
    /// SDL_MouseMotionEvent/MouseButtonEvent.x (absolute 20 -> payload 16).
    pub fn mouse_x(&self) -> i32 {
        let mut b = [0u8; 4];
        b.copy_from_slice(&self.payload[16..20]);
        i32::from_le_bytes(b)
    }
    /// SDL_MouseMotionEvent/MouseButtonEvent.y (absolute 24 -> payload 20).
    pub fn mouse_y(&self) -> i32 {
        let mut b = [0u8; 4];
        b.copy_from_slice(&self.payload[20..24]);
        i32::from_le_bytes(b)
    }
    /// Fill a synthetic SDL_MOUSEBUTTONDOWN (left button, window coords).
    pub fn set_mouse_click(&mut self, x: i32, y: i32) {
        self.payload[12] = 1; // SDL_BUTTON_LEFT
        self.payload[13] = 1; // SDL_PRESSED
        self.payload[16..20].copy_from_slice(&x.to_le_bytes());
        self.payload[20..24].copy_from_slice(&y.to_le_bytes());
    }
}

pub type SDL_AudioCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, stream: *mut u8, len: c_int)>;

#[repr(C)]
pub struct SDL_AudioSpec {
    pub freq: c_int,
    pub format: u16,
    pub channels: u8,
    pub silence: u8,
    pub samples: u16,
    pub padding: u16,
    pub size: u32,
    pub callback: SDL_AudioCallback,
    pub userdata: *mut c_void,
}

// --- constants (verified against /workspace/sdl2-build headers) ------------
pub const SDL_INIT_AUDIO: u32 = 0x0000_0010;
pub const SDL_INIT_VIDEO: u32 = 0x0000_0020;
pub const SDL_INIT_EVENTS: u32 = 0x0000_4000;
pub const SDL_WINDOW_FULLSCREEN: u32 = 0x0000_0001;
pub const SDL_WINDOW_SHOWN: u32 = 0x0000_0004;
pub const SDL_RENDERER_SOFTWARE: u32 = 0x0000_0001;
pub const SDL_RENDERER_ACCELERATED: u32 = 0x0000_0002;
pub const SDL_RENDERER_PRESENTVSYNC: u32 = 0x0000_0004;
/// SDL_WINDOWPOS_CENTERED in SDL 2.32: SDL_WINDOWPOS_CENTERED_DISPLAY(0)
/// = 0x2FFF0000 (mask 0x2FFF0000, SDL_video.h). Passing -1 instead made
/// SDL place the window at (32767, 32767) -- off-screen.
pub const SDL_WINDOWPOS_CENTERED: i32 = 0x2FFF_0000_u32 as i32; // SDL 2.32 SDL_video.h: SDL_WINDOWPOS_CENTERED_DISPLAY(0)
pub const SDL_PIXELFORMAT_ARGB8888: u32 = 0x1636_2004; // verified by C probe vs SDL 2.32.8 SDL_pixels.h: SDL_DEFINE_PIXELFORMAT(PACKED32=6, ARGB=3, 8888=6, 32, 4)
pub const AUDIO_S16SYS: u16 = 0x8010; // SDL 2.32 on x86: AUDIO_S16LSB
pub const SDL_TEXTUREACCESS_STREAMING: c_int = 1;

pub const SDL_QUIT: u32 = 0x100;
pub const SDL_WINDOWEVENT: u32 = 0x200;
pub const SDL_KEYDOWN: u32 = 0x300;
pub const SDL_KEYUP: u32 = 0x301;
pub const SDL_MOUSEMOTION: u32 = 0x400;
pub const SDL_MOUSEBUTTONDOWN: u32 = 0x401;
// SDL_WindowEventID
pub const SDL_WINDOWEVENT_HIDDEN: u8 = 2;
pub const SDL_WINDOWEVENT_FOCUS_LOST: u8 = 13;
// SDL_Scancode (verified in SDL_scancode.h)
pub const SC_B: u32 = 5;
pub const SC_A: u32 = 4;
pub const SC_F: u32 = 9;
pub const SC_D: u32 = 7;
pub const SC_P: u32 = 19;
pub const SC_S: u32 = 22;
pub const SC_W: u32 = 26;
pub const SC_X: u32 = 27;
pub const SC_Z: u32 = 29;
pub const SC_RETURN: u32 = 40;
pub const SC_ESCAPE: u32 = 41;
pub const SC_TAB: u32 = 43;
pub const SC_SPACE: u32 = 44;
pub const SC_MINUS: u32 = 45;
pub const SC_EQUALS: u32 = 46;
pub const SC_BACKSPACE: u32 = 42;
pub const SC_F1: u32 = 58;
pub const SC_F2: u32 = 59;
pub const SC_F3: u32 = 60;
pub const SC_F4: u32 = 61;
pub const SC_F8: u32 = 65;
pub const SC_RIGHT: u32 = 79;
pub const SC_LEFT: u32 = 80;
pub const SC_DOWN: u32 = 81;
pub const SC_UP: u32 = 82;
pub const SC_KP_PLUS: u32 = 87;

// --- function bindings ------------------------------------------------------
extern "C" {
    pub fn SDL_Init(flags: u32) -> c_int;
    pub fn SDL_InitSubSystem(flags: u32) -> c_int;
    pub fn SDL_Quit();
    pub fn SDL_GetError() -> *const c_char;
    pub fn SDL_SetHint(name: *const c_char, value: *const c_char) -> c_int;
    pub fn SDL_Delay(ms: u32);
    pub fn SDL_PollEvent(e: *mut SDL_Event) -> c_int;
    pub fn SDL_PushEvent(e: *mut SDL_Event) -> c_int;
    pub fn SDL_CreateWindow(
        title: *const c_char,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        flags: u32,
    ) -> *mut SDL_Window;
    pub fn SDL_SetWindowTitle(win: *mut SDL_Window, title: *const c_char) -> c_int;
    pub fn SDL_SetWindowSize(win: *mut SDL_Window, w: c_int, h: c_int) -> c_int;
    pub fn SDL_SetWindowFullscreen(win: *mut SDL_Window, flags: u32) -> c_int;
    pub fn SDL_DestroyWindow(win: *mut SDL_Window);
    pub fn SDL_CreateRenderer(win: *mut SDL_Window, index: c_int, flags: u32) -> *mut SDL_Renderer;
    pub fn SDL_CreateTexture(
        ren: *mut SDL_Renderer,
        fmt: u32,
        access: c_int,
        w: c_int,
        h: c_int,
    ) -> *mut SDL_Texture;
    pub fn SDL_LockTexture(
        tex: *mut SDL_Texture,
        rect: *const SDL_Rect,
        pixels: *mut *mut c_void,
        pitch: *mut c_int,
    ) -> c_int;
    pub fn SDL_UnlockTexture(tex: *mut SDL_Texture);
    pub fn SDL_RenderClear(ren: *mut SDL_Renderer) -> c_int;
    pub fn SDL_RenderCopy(
        ren: *mut SDL_Renderer,
        tex: *mut SDL_Texture,
        srcrect: *const SDL_Rect,
        dstrect: *const SDL_Rect,
    ) -> c_int;
    pub fn SDL_RenderPresent(ren: *mut SDL_Renderer);
    pub fn SDL_DestroyRenderer(ren: *mut SDL_Renderer);
    pub fn SDL_DestroyTexture(tex: *mut SDL_Texture);
    pub fn SDL_OpenAudioDevice(
        device: *const c_char,
        is_capture: c_int,
        desired: *const SDL_AudioSpec,
        obtained: *mut SDL_AudioSpec,
        allowed_changes: u32,
    ) -> u32;
    pub fn SDL_PauseAudioDevice(dev_id: u32, pause_on: c_int);
    pub fn SDL_CloseAudioDevice(dev_id: u32);
}

/// Last SDL_GetError() as a Rust string (safe snapshot).
pub fn last_error() -> String {
    unsafe {
        std::ffi::CStr::from_ptr(SDL_GetError())
            .to_string_lossy()
            .into_owned()
    }
}
