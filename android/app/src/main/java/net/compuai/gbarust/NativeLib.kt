package net.compuai.gbarust

import java.nio.ByteBuffer

/**
 * JNI bridge to `crates/gba-android` (cdylib `libgbarust.so`).
 *
 * Threading contract (mirrors the Rust side): EVERY native call must be
 * serialised behind one lock -- `Machine` is not thread-safe. The
 * [EmulatorEngine] owns the single `coreLock` and funnels all calls
 * through it; UI code must never call these directly.
 */
object NativeLib {
    init {
        System.loadLibrary("gbarust")
    }

    /** Create a Machine. Returns an opaque handle (0 = failure). */
    @JvmStatic external fun nativeCreate(): Long

    @JvmStatic external fun nativeFree(handle: Long)

    /** Boot a ROM from a filesystem path. 0 = ok, -1 = failure. */
    @JvmStatic external fun nativeLoadRom(handle: Long, path: String): Int

    /** Load a real 16 KiB BIOS before the next boot. 0 = ok, 1 = failure. */
    @JvmStatic external fun nativeLoadBios(handle: Long, path: String): Int

    @JvmStatic external fun nativeTitle(handle: Long): String

    /** Run one frame; returns total CPU cycles. */
    @JvmStatic external fun nativeRunFrame(handle: Long): Long

    /** Convert the current framebuffer into [dst] (240*160*4 bytes, RGBA). */
    @JvmStatic external fun nativeConvertFrame(handle: Long, dst: ByteBuffer)

    /** Drain up to out.size samples from the audio ring; returns count. */
    @JvmStatic external fun nativePollAudio(handle: Long, out: ShortArray): Int

    /** Set one GBA button bit (Keys.*) pressed/released. */
    @JvmStatic external fun nativeSetKey(handle: Long, mask: Int, pressed: Boolean)

    /** 0 = ok, 1 = failure. */
    @JvmStatic external fun nativeSaveState(handle: Long, path: String): Int

    /** 0 = ok, 1 = failure. */
    @JvmStatic external fun nativeLoadState(handle: Long, path: String): Int

    /** Flush pending cartridge-save writes. 0 = ok. */
    @JvmStatic external fun nativeFlushSave(handle: Long): Int
}
