package net.compuai.gbarust

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.util.AttributeSet
import android.view.View

/**
 * Renders the 240x160 framebuffer letterboxed, preserving the 3:2 aspect
 * and crisp (non-filtered) pixels. The bitmap is produced on the engine
 * thread and handed over via [setFrame]; drawing happens on the UI thread.
 */
class GameScreenView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0,
) : View(context, attrs, defStyleAttr) {

    private var frame: Bitmap? = null
    private val paint = Paint().apply {
        isFilterBitmap = false
        isAntiAlias = false
    }

    /** Called from the main thread only (engine posts via Handler). */
    fun setFrame(bitmap: Bitmap) {
        frame = bitmap
        invalidate()
    }

    fun clear() {
        frame = null
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val bmp = frame ?: return
        val w = width.toFloat()
        val h = height.toFloat()
        // Letterbox: fit 3:2 into the available rect, centred.
        val scale = minOf(w / bmp.width, h / bmp.height)
        val dw = bmp.width * scale
        val dh = bmp.height * scale
        val left = (w - dw) / 2f
        val top = (h - dh) / 2f
        canvas.drawBitmap(bmp, null, RectF(left, top, left + dw, top + dh), paint)
    }
}
