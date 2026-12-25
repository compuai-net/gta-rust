package net.compuai.gbarust

import android.graphics.Bitmap
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.os.Handler
import android.os.Looper
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/**
 * Emulation core wrapper around the JNI bridge.
 *
 * One engine thread runs the core at 59.7275 fps (GBA frame rate),
 * converts each framebuffer into a Bitmap and posts it to the main
 * thread, and drains the audio ring into an [AudioTrack] (48 kHz mono
 * s16, matching `Machine.ring`). All native calls are serialised
 * behind a single [coreLock], as required by the Rust side.
 *
 * Cart saves persist automatically: the core writes `<rom>.sav` next
 * to the ROM file, so ROMs are imported into app-private storage.
 */
class EmulatorEngine(
    private val input: InputState,
    private val onFrame: (Bitmap) -> Unit,
    private val onFps: (Float) -> Unit,
) {
    companion object {
        const val FB_W = 240
        const val FB_H = 160
        const val SAMPLE_RATE = 48_000
        private const val FRAME_NS = 1_000_000_000L / 59.7275
        private const val AUDIO_CHUNK = 2048
    }

    private val mainHandler = Handler(Looper.getMainLooper())
    private val coreLock = ReentrantLock()
    private var handle: Long = 0
    private var thread: Thread? = null
    @Volatile var paused: Boolean = true
    @Volatile var speed: Float = 1f
    @Volatile var muted: Boolean = false

    private var romPath: String? = null
    private var biosPath: String? = null
    private var frameBuffer: ByteBuffer? = null
    private var bitmapA: Bitmap? = null
    private var bitmapB: Bitmap? = null
    private var writeBitmapB: Boolean = false
    private var audioTrack: AudioTrack? = null
    private val audioChunk = ShortArray(AUDIO_CHUNK)

    /** Current ROM title as reported by the core header, or "" . */
    val title: String
        get() = coreLock.withLock {
            if (handle == 0L) "" else runCatching { NativeLib.nativeTitle(handle) }.getOrDefault("")
        }

    /**
     * (Re)boot [romPath] with [biosPath] if set. Stops any running
     * thread first. Returns true on success.
     */
    fun start(romPath: String, biosPath: String?): Boolean {
        stopThread()
        input.clearAll()
        coreLock.withLock {
            if (handle != 0L) NativeLib.nativeFree(handle)
            handle = NativeLib.nativeCreate()
            if (handle == 0L) return false
            if (biosPath != null && File(biosPath).exists()) {
                val rc = NativeLib.nativeLoadBios(handle, biosPath)
                if (rc != 0) {
                    // BIOS-less fallback: the core boots via the shim.
                    android.util.Log.w("EmulatorEngine", "nativeLoadBios failed ($rc), BIOS-less boot")
                }
            }
            if (NativeLib.nativeLoadRom(handle, romPath) != 0) {
                NativeLib.nativeFree(handle)
                handle = 0L
                return false
            }
        }
        this.romPath = romPath
        this.biosPath = biosPath
        frameBuffer = ByteBuffer.allocateDirect(FB_W * FB_H * 4)
            .order(ByteOrder.nativeOrder())
        bitmapA = Bitmap.createBitmap(FB_W, FB_H, Bitmap.Config.ARGB_8888)
        bitmapB = Bitmap.createBitmap(FB_W, FB_H, Bitmap.Config.ARGB_8888)
        writeBitmapB = false
        initAudio()
        paused = false
        thread = Thread(::runLoop, "gba-engine").apply { isDaemon = true; start() }
        return true
    }

    fun pause() {
        paused = true
        coreLock.withLock { if (handle != 0L) NativeLib.nativeFlushSave(handle) }
    }

    fun resume() {
        paused = false
    }

    /** Re-boot the current ROM from scratch. */
    fun reset(): Boolean {
        val rp = romPath ?: return false
        return start(rp, biosPath)
    }

    /** Savestate slots live in filesDir/states/<rom-base>-slot<n>.gstate. */
    fun stateFile(dir: File, slot: Int): File? {
        val rp = romPath ?: return null
        val base = File(rp).nameWithoutExtension
        return File(File(dir, "states").apply { mkdirs() }, "$base-slot$slot.gstate")
    }

    fun saveState(dir: File, slot: Int): Boolean {
        val file = stateFile(dir, slot) ?: return false
        return coreLock.withLock {
            handle != 0L && NativeLib.nativeSaveState(handle, file.absolutePath) == 0
        }
    }

    fun loadState(dir: File, slot: Int): Boolean {
        val file = stateFile(dir, slot) ?: return false
        if (!file.exists()) return false
        val ok = coreLock.withLock {
            handle != 0L && NativeLib.nativeLoadState(handle, file.absolutePath) == 0
        }
        if (ok) {
            // The core resyncs its audio ring on load; drop stale keys so
            // the next diff re-applies the currently held buttons.
            appliedMask = -1
        }
        return ok
    }

    fun flushSave() {
        coreLock.withLock { if (handle != 0L) NativeLib.nativeFlushSave(handle) }
    }

    fun release() {
        stopThread()
        coreLock.withLock {
            if (handle != 0L) {
                NativeLib.nativeFlushSave(handle)
                NativeLib.nativeFree(handle)
                handle = 0L
            }
        }
    }

    // ------------------------------------------------------------------

    private var appliedMask: Int = -1

    private fun stopThread() {
        thread?.let { t ->
            t.interrupt()
            try {
                t.join(300)
            } catch (_: InterruptedException) {
            }
        }
        thread = null
        audioTrack?.let { runCatching { it.stop() }; runCatching { it.release() } }
        audioTrack = null
    }

    private fun initAudio() {
        val minBuffer = AudioTrack.getMinBufferSize(
            SAMPLE_RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT,
        )
        val bufferSize = maxOf(minBuffer, SAMPLE_RATE / 4)
        audioTrack = AudioTrack(
            AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_GAME)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build(),
            AudioFormat.Builder()
                .setSampleRate(SAMPLE_RATE)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                .build(),
            bufferSize, AudioTrack.MODE_STREAM, 0,
        ).apply { play() }
    }

    private fun applyInputDiffs() {
        val want = input.current()
        if (want == appliedMask) return
        for (bit in 0 until 10) {
            val mask = 1 shl bit
            if ((want and mask != 0) != (appliedMask and mask != 0)) {
                NativeLib.nativeSetKey(handle, mask, want and mask != 0)
            }
        }
        appliedMask = want
    }

    private fun runLoop() {
        var frames = 0L
        var fpsWindowStart = System.nanoTime()
        while (!Thread.currentThread().isInterrupted) {
            if (paused || handle == 0L) {
                try {
                    Thread.sleep(30)
                } catch (_: InterruptedException) {
                    return
                }
                continue
            }
            val t0 = System.nanoTime()
            try { coreLock.withLock {
                if (handle == 0L) return@withLock
                applyInputDiffs()
                NativeLib.nativeRunFrame(handle)
                val buf = frameBuffer
                // Ping-pong: write into the bitmap the UI thread is NOT
                // drawing, so copyPixelsFromBuffer never races onDraw.
                val bmp = if (writeBitmapB) bitmapB else bitmapA
                writeBitmapB = !writeBitmapB
                if (buf != null && bmp != null) {
                    // Native writes through the raw buffer address and does
                    // not advance the position -- set the window explicitly.
                    buf.position(0)
                    buf.limit(FB_W * FB_H * 4)
                    NativeLib.nativeConvertFrame(handle, buf)
                    bmp.copyPixelsFromBuffer(buf)
                    mainHandler.post { onFrame(bmp) }
                }
                if (!muted) {
                    val got = NativeLib.nativePollAudio(handle, audioChunk)
                    if (got > 0) {
                        audioTrack?.write(audioChunk, 0, got, AudioTrack.WRITE_NON_BLOCKING)
                    }
                }
            } } catch (e: Exception) {
                android.util.Log.e("EmulatorEngine", "frame loop error", e)
            }
            val now = System.nanoTime()
            frames++
            if (now - fpsWindowStart >= 1_000_000_000L) {
                val fps = frames * 1_000_000_000f / (now - fpsWindowStart)
                mainHandler.post { onFps(fps) }
                frames = 0
                fpsWindowStart = now
            }
            val target = (FRAME_NS / speed).toLong()
            val elapsed = System.nanoTime() - t0
            if (elapsed < target) {
                try {
                    val rem = target - elapsed
                    Thread.sleep(rem / 1_000_000, (rem % 1_000_000).toInt())
                } catch (_: InterruptedException) {
                    return
                }
            }
        }
    }
}

