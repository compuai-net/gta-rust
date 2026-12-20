//! Link the SDL2 library. Override the directory with SDL2_LIB_DIR.
//!
//! Windows (MSVC): link the SDL2 import library (SDL2.lib) from
//! SDL2_LIB_DIR (defaults to <workspace>/vendor/sdl2/SDL2-*/lib/x64).
//! SDL2.dll must sit next to the built executable (the run script copies it).
//!
//! Linux (static libSDL2.a build, same library the C++ release links
//! against):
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
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target == "windows" {
        let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let mut candidates: Vec<String> = vec![
            format!(r"{manifest}\..\..\vendor\sdl2\SDL2-2.32.8\lib\x64"),
        ];
        if let Ok(home) = std::env::var("USERPROFILE") {
            // Sibling clone of the C++ gba-emulator that ships the same
            // SDL2-2.32.8 prebuilt (used by the Rust gba-emulator).
            candidates.push(format!(r"{home}\work\gba-emulator\deps\SDL2-2.32.8\lib\x64"));
            // The same SDL2 extracted into the gta-rust work clone.
            candidates.push(format!(r"{home}\work\gta-rust\vendor\sdl2\SDL2-2.32.8\lib\x64"));
        }
        let dir = std::env::var("SDL2_LIB_DIR")
            .unwrap_or_else(|_| candidates
                .into_iter()
                .find(|d| std::path::Path::new(d).join("SDL2.lib").exists())
                .unwrap_or_else(|| format!(r"{manifest}\..\..\vendor\sdl2\SDL2-2.32.8\lib\x64")));
        println!("cargo:rustc-link-search=native={dir}");
        println!("cargo:rustc-link-lib=dylib=SDL2");
        println!("cargo:rerun-if-env-changed=SDL2_LIB_DIR");
        return;
    }

    let dir = std::env::var("SDL2_LIB_DIR").unwrap_or_else(|_| "/workspace/sdl2-build".to_string());
    println!("cargo:rustc-link-search=native={dir}");
    println!("cargo:rustc-link-arg=-Wl,--start-group");
    println!("cargo:rustc-link-arg=-l:libSDL2.a");
    println!("cargo:rustc-link-arg=-lc");
    println!("cargo:rustc-link-arg=-Wl,--end-group");
    println!("cargo:rerun-if-env-changed=SDL2_LIB_DIR");
}
