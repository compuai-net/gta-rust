package net.compuai.gbarust

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.util.AttributeSet
import android.view.MotionEvent
import android.view.View

/**
 * A pressable game button (A / B / START / SELECT / L / R).
 *
 * Multi-touch safe: tracks the pointer id that pressed it and only
 * releases on that pointer's up/cancel. Drawn as a translucent disc for
 * A/B and a rounded pill for the others, brightening to AI blue while
 * held so the player can see the press state at a glance.
 *
 * Call [bind] once to wire it to a [Keys] bit and the shared
 * [InputState]; [onPress] fires for haptics/toasts if needed.
 */
class TouchButton @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0,
) : View(context, attrs, defStyleAttr) {

    enum class Shape { CIRCLE, PILL }

    var shape: Shape = Shape.CIRCLE
    var label: String = "?"
    var onPress: (() -> Unit)? = null

    private var mask: Int = 0
    private var input: InputState? = null
    private var activePointer: Int = -1
    private var pressed = false

    private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val labelPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFFFFFFFF.toInt()
        textAlign = Paint.Align.CENTER
    }
    private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2f
        color = 0x55FFFFFF
    }

    fun bind(keyMask: Int, inputState: InputState, label: String, shape: Shape) {
        this.mask = keyMask
        this.input = inputState
        this.label = label
        this.shape = shape
        labelPaint.textSize = if (shape == Shape.CIRCLE) 52f else 30f
        invalidate()
    }

    /** Mirror a hardware-key press into the visual state. */
    fun setVisualPressed(pressed: Boolean) {
        if (this.pressed != pressed) {
            this.pressed = pressed
            invalidate()
        }
    }

    private fun updatePressed(value: Boolean) {
        if (pressed == value) return
        pressed = value
        input?.set(mask, value)
        if (value) onPress?.invoke()
        invalidate()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                activePointer = event.getPointerId(0)
                updatePressed(true)
                return true
            }
            MotionEvent.ACTION_MOVE -> return true
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                val idx = event.findPointerIndex(activePointer)
                if (idx >= 0) {
                    activePointer = -1
                    updatePressed(false)
                }
                return true
            }
            MotionEvent.ACTION_POINTER_UP -> {
                val idx = event.findPointerIndex(activePointer)
                if (idx >= 0) {
                    activePointer = -1
                    updatePressed(false)
                }
                return true
            }
        }
        return super.onTouchEvent(event)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val pad = 2f
        val left = pad
        val top = pad
        val right = width - pad
        val bottom = height - pad
        bgPaint.color = if (pressed) 0xFF4091FF.toInt() else 0x33FFFFFF
        if (shape == Shape.CIRCLE) {
            val cx = (left + right) / 2f
            val cy = (top + bottom) / 2f
            val r = minOf(right - left, bottom - top) / 2f
            canvas.drawCircle(cx, cy, r, bgPaint)
            canvas.drawCircle(cx, cy, r, borderPaint)
            val fm = labelPaint.fontMetrics
            val baseline = cy - (fm.ascent + fm.descent) / 2f
            canvas.drawText(label, cx, baseline, labelPaint)
        } else {
            val rect = android.graphics.RectF(left, top, right, bottom)
            val radius = (bottom - top) / 2f
            canvas.drawRoundRect(rect, radius, radius, bgPaint)
            canvas.drawRoundRect(rect, radius, radius, borderPaint)
            val fm = labelPaint.fontMetrics
            val baseline = (top + bottom) / 2f - (fm.ascent + fm.descent) / 2f
            canvas.drawText(label, (left + right) / 2f, baseline, labelPaint)
        }
    }
}
