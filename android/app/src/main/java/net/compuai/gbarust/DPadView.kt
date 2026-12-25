package net.compuai.gbarust

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.util.AttributeSet
import android.view.MotionEvent
import android.view.View

/**
 * Multi-touch D-pad with diagonal support.
 *
 * Each active pointer contributes a direction vector from the pad
 * centre; the four directions are computed independently against a
 * deadzone, so a thumb dragged diagonally presses two bits at once
 * (exactly like a real D-pad). Releasing one pointer re-evaluates from
 * the remaining pointers instead of clearing everything.
 */
class DPadView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0,
) : View(context, attrs, defStyleAttr) {

    private var input: InputState? = null
    private val activePointers = mutableSetOf<Int>()
    private var up = false
    private var down = false
    private var left = false
    private var right = false

    private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val armPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val centerPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFF1E2938.toInt()
    }

    fun bind(inputState: InputState) {
        input = inputState
    }

    private fun setDir(bit: Int, value: Boolean, current: Boolean): Boolean {
        if (current != value) input?.set(bit, value)
        return value
    }

    private fun recompute(event: MotionEvent) {
        val cx = width / 2f
        val cy = height / 2f
        val dead = minOf(width, height) * 0.16f
        var u = false
        var d = false
        var l = false
        var r = false
        for (i in 0 until event.pointerCount) {
            if (event.getPointerId(i) !in activePointers) continue
            val dx = event.getX(i) - cx
            val dy = event.getY(i) - cy
            if (dy < -dead) u = true
            if (dy > dead) d = true
            if (dx < -dead) l = true
            if (dx > dead) r = true
        }
        up = setDir(Keys.UP, u, up)
        down = setDir(Keys.DOWN, d, down)
        left = setDir(Keys.LEFT, l, left)
        right = setDir(Keys.RIGHT, r, right)
        invalidate()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                activePointers.add(event.getPointerId(event.actionIndex))
                recompute(event)
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                recompute(event)
                return true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                activePointers.remove(event.getPointerId(event.actionIndex))
                if (activePointers.isEmpty()) {
                    up = setDir(Keys.UP, false, up)
                    down = setDir(Keys.DOWN, false, down)
                    left = setDir(Keys.LEFT, false, left)
                    right = setDir(Keys.RIGHT, false, right)
                    invalidate()
                } else {
                    recompute(event)
                }
                return true
            }
            MotionEvent.ACTION_CANCEL -> {
                activePointers.clear()
                up = setDir(Keys.UP, false, up)
                down = setDir(Keys.DOWN, false, down)
                left = setDir(Keys.LEFT, false, left)
                right = setDir(Keys.RIGHT, false, right)
                invalidate()
                return true
            }
        }
        return super.onTouchEvent(event)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        val cx = w / 2f
        val cy = h / 2f
        val arm = minOf(w, h) * 0.34f

        bgPaint.color = 0x2AFFFFFF
        canvas.drawRoundRect(RectF(0f, 0f, w, h), 24f, 24f, bgPaint)

        fun armRect(upDown: Boolean, x0: Float, y0: Float, x1: Float, y1: Float, active: Boolean) {
            armPaint.color = if (active) 0xFF4091FF.toInt() else 0x66FFFFFF
            canvas.drawRoundRect(RectF(x0, y0, x1, y1), 14f, 14f, armPaint)
        }
        // Up / down arms (vertical), left / right arms (horizontal).
        armRect(true, cx - arm / 2f, cy - arm, cx + arm / 2f, cy, up)
        armRect(true, cx - arm / 2f, cy, cx + arm / 2f, cy + arm, down)
        armRect(false, cx - arm, cy - arm / 2f, cx, cy + arm / 2f, left)
        armRect(false, cx, cy - arm / 2f, cx + arm, cy + arm / 2f, right)

        canvas.drawCircle(cx, cy, arm * 0.42f, centerPaint)
    }
}
