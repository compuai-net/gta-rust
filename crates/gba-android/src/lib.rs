//! gba-android -- JNI bridge over `gba-core` for the Android app.
//!
//! Mirrors the C++ `gba_jni.cpp` surface (NativeLib.java), but backed by
//! the Rust `Machine` directly:
//!   * handle = `Box<Machine>` as a raw pointer (jlong), owned by the caller
//!   * boot() is BIOS-less (SavOpts::default) unless nativeLoadBios() was
//!     called first -- then boot() enters at the real BIOS reset vector
//!   * frame conversion uses the GUI/CLI rgb555->rgb888 formula
//!     (R = bits 10-14, G = bits 5-9, B = bits 0-4, GBATEK BGR555)
//!   * audio is drained from `Machine.ring` (48 kHz mono s16)
//!
//! Threading contract (identical to the old app): the Java side serialises
//! EVERY native call behind one coreLock; `Machine` is not thread-safe.

use gba_core::machine::{Machine, SavOpts, K_FB_H, K_FB_W};
use jni::objects::{JByteBuffer, JClass, JShortArray, JString};
use jni::sys::{jboolean, jint, jlong, jstring};
use jni::JNIEnv;
use std::ptr;

type MachinePtr = *mut Machine;

fn machine_from(handle: jlong) -> Option<MachinePtr> {
    if handle == 0 {
        None
    } else {
        Some(handle as MachinePtr)
    }
}

unsafe fn with_machine<R>(handle: jlong, f: impl FnOnce(&mut Machine) -> R) -> Option<R> {
    let ptr = machine_from(handle)?;
    Some(f(&mut *ptr))
}

/// jstring -> owned String (empty on any failure, never panics).
fn jstring_to_string(env: &mut JNIEnv, s: &JString) -> String {
    match env.get_string(s) {
        Ok(java_str) => java_str.to_string_lossy().into_owned(),
        Err(_) => String::new(),
    }
}

/// RGB555 -> RGB888 channel expansion (identical formula to gba-gui / CLI).
#[inline]
fn expand5(v: u32) -> u8 {
    ((v << 3) | (v >> 2)) as u8
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeCreate(
    _env: JNIEnv,
    _class: JClass,
) -> jlong {
    Box::into_raw(Box::new(Machine::new())) as jlong
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeFree(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if let Some(ptr) = machine_from(handle) {
        unsafe {
            drop(Box::from_raw(ptr));
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeLoadRom(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    path: JString,
) -> jint {
    let path = jstring_to_string(&mut env, &path);
    if path.is_empty() {
        return -1;
    }
    match unsafe { with_machine(handle, |m| m.boot(&path, &SavOpts::default())) } {
        Some(true) => 0,
        _ => -1,
    }
}

/// Load a real GBA BIOS image (16 KB) before the next boot(). boot() then
/// enters at the BIOS reset vector 0x00000000 instead of the BIOS-less
/// hand-off at 0x08000000. Returns 0 on success, 1 on failure (missing
/// file, empty, or > 0x4000 bytes -- Bus::load_bios contract).
#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeLoadBios(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    path: JString,
) -> jint {
    let path = jstring_to_string(&mut env, &path);
    if path.is_empty() {
        return 1;
    }
    match unsafe { with_machine(handle, |m| m.load_bios(&path)) } {
        Some(true) => 0,
        _ => 1,
    }
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeTitle(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    let title = unsafe { with_machine(handle, |m| m.cart.title_str()).unwrap_or_default() };
    match env.new_string(title) {
        Ok(s) => s.into_raw(),
        Err(_) => ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeRunFrame(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jlong {
    match unsafe { with_machine(handle, |m| m.run_frame()) } {
        Some(cycles) => cycles as jlong,
        None => 0,
    }
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeConvertFrame(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    dst: JByteBuffer,
) {
    let Some(ptr) = machine_from(handle) else { return };
    let Ok(base) = env.get_direct_buffer_address(&dst) else { return };
    let base = base as *mut u8;
    unsafe {
        let m = &mut *ptr;
        let fb = m.fb();
        let n = K_FB_W * K_FB_H;
        debug_assert_eq!(fb.len(), n);
        for (i, &v) in fb.iter().take(n).enumerate() {
            let r5 = (v >> 10) & 0x1F;
            let g5 = (v >> 5) & 0x1F;
            let b5 = v & 0x1F;
            *base.add(4 * i + 0) = expand5(r5);
            *base.add(4 * i + 1) = expand5(g5);
            *base.add(4 * i + 2) = expand5(b5);
            *base.add(4 * i + 3) = 0xFF;
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativePollAudio(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    out: JShortArray,
) -> jint {
    let len = env.get_array_length(&out).unwrap_or(0) as usize;
    if len == 0 {
        return 0;
    }
    let mut buf = vec![0i16; len];
    let got = match unsafe { with_machine(handle, |m| m.ring.read_some(&mut buf)) } {
        Some(n) => n as usize,
        None => return 0,
    };
    if got == 0 {
        return 0;
    }
    if env.set_short_array_region(&out, 0, &buf[..got]).is_ok() {
        got as jint
    } else {
        0
    }
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeSetKey(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    mask: jint,
    pressed: jboolean,
) {
    unsafe {
        with_machine(handle, |m| m.bus.set_key(mask as u16, pressed != 0));
    }
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeSaveState(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    path: JString,
) -> jint {
    let path = jstring_to_string(&mut env, &path);
    if path.is_empty() {
        return 1;
    }
    match unsafe { with_machine(handle, |m| m.save_state_file(&path)) } {
        Some(Ok(())) => 0,
        _ => 1,
    }
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeLoadState(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    path: JString,
) -> jint {
    let path = jstring_to_string(&mut env, &path);
    if path.is_empty() {
        return 1;
    }
    match unsafe { with_machine(handle, |m| m.load_state_file(&path)) } {
        Some(Ok(())) => 0,
        _ => 1,
    }
}

#[no_mangle]
pub extern "system" fn Java_net_compuai_gbarust_NativeLib_nativeFlushSave(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jint {
    // Machine::flush_sav() returns true only when a write happened; a
    // clean/no-op flush is also success for the Java side.
    match unsafe { with_machine(handle, |m| m.flush_sav()) } {
        Some(_) => 0,
        None => 1,
    }
}
