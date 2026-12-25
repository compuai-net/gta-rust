package net.compuai.gbarust

import java.util.concurrent.atomic.AtomicInteger

/** GBA button bits (GBATEK KEYINPUT order; set bit = pressed). */
object Keys {
    const val A = 0x001
    const val B = 0x002
    const val SELECT = 0x004
    const val START = 0x008
    const val RIGHT = 0x010
    const val LEFT = 0x020
    const val UP = 0x040
    const val DOWN = 0x080
    const val R = 0x100
    const val L = 0x200
    const val ALL = 0x3FF
}

/**
 * Single source of truth for held buttons. Touch controls, the D-pad and
 * hardware gamepads all write here; the engine thread diffs the mask
 * against what the core already knows and issues nativeSetKey calls.
 * Thread-safe via CAS so views and key events never race.
 */
class InputState {
    private val mask = AtomicInteger(0)

    fun set(bit: Int, pressed: Boolean) {
        while (true) {
            val cur = mask.get()
            val next = if (pressed) cur or bit else cur and bit.inv()
            if (next == cur) return
            if (mask.compareAndSet(cur, next)) return
        }
    }

    fun clearAll() {
        mask.set(0)
    }

    fun current(): Int = mask.get()
}
