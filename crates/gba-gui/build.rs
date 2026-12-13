//! Link the static SDL2 build (same library the C++ release links against).
//! Override the directory with SDL2_LIB_DIR.
//!
//! TWO linker-order quirks (both verified the hard way):
//! 1. The file is `libSDL2.a` (uppercase), so plain `-lsdl2` (which looks
//!    for `libsdl2.a`) FAILS -- use the exact-name form `-l:libSDL2.a`.
//! 2. rustc/musl puts its own `-lc` BEFORE user link-args and uses
//!    -nodefaultlibs, while the C++ build lets g++ append libc AFTER the
//!    user archives. SDL2's objects reference libc symbols (__stack_chk_fail,
//!    dlsym, ...) that were already "seen" by the earlier -lc pass. Fix:
//!    re-offer SDL2 + libc inside a --start-group at the very end so ld
//!    rescans and resolves them.
fn main() {
    let dir = std::env::var("SDL2_LIB_DIR").unwrap_or_else(|_| "/workspace/sdl2-build".to_string());
    println!("cargo:rustc-link-search=native={dir}");
    println!("cargo:rustc-link-arg=-Wl,--start-group");
    println!("cargo:rustc-link-arg=-l:libSDL2.a");
    println!("cargo:rustc-link-arg=-lc");
    println!("cargo:rustc-link-arg=-Wl,--end-group");
    println!("cargo:rerun-if-env-changed=SDL2_LIB_DIR");
}
