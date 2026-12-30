package studio.plinth.scan

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.Shader
import android.util.AttributeSet
import android.view.View
import android.view.animation.LinearInterpolator
import androidx.core.content.ContextCompat
import studio.plinth.R
import kotlin.math.*

/** A turning cube inside comparator crosshairs, with a measuring plane passing through it. */
class PrecisionCubeView @JvmOverloads constructor(context: Context, attrs: AttributeSet? = null) :
    View(context, attrs) {

    private val density = resources.displayMetrics.density
    private val red = ContextCompat.getColor(context, R.color.scan_red)
    private val green = ContextCompat.getColor(context, R.color.scan_green)
    private val line = ContextCompat.getColor(context, R.color.scan_line)
    private val ink = ContextCompat.getColor(context, R.color.scan_text)
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { strokeCap = Paint.Cap.ROUND }
    private val glow = Paint(Paint.ANTI_ALIAS_FLAG)
    private var turn = 0f
    private val animator = ValueAnimator.ofFloat(0f, 1f).apply {
        duration = 9000
        repeatCount = ValueAnimator.INFINITE
        interpolator = LinearInterpolator()
        addUpdateListener {
            turn = it.animatedValue as Float
            invalidate()
        }
    }

    /** Null while working. Then the cube stops, green when it worked. */
    var outcome: SendEnd? = null
        set(value) {
            if (field == value) return
            field = value
            if (value != null) animator.cancel() else if (isAttachedToWindow && !animator.isStarted) animator.start()
            invalidate()
        }
    private val amber = ContextCompat.getColor(context, R.color.scan_amber)

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        if (outcome == null) animator.start()
    }

    override fun onDetachedFromWindow() {
        animator.cancel()
        super.onDetachedFromWindow()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        glow.shader = RadialGradient(w / 2f, h / 2f, max(1f, min(w, h) / 2f),
            intArrayOf((red and 0x00ffffff) or 0x38000000, red and 0x00ffffff), null, Shader.TileMode.CLAMP)
    }

    override fun onDraw(canvas: Canvas) {
        val cx = width / 2f
        val cy = height / 2f
        val r = min(cx, cy)
        canvas.drawCircle(cx, cy, r, glow)

        paint.style = Paint.Style.STROKE
        paint.color = line
        paint.strokeWidth = density
        canvas.drawCircle(cx, cy, r * .84f, paint)
        canvas.drawLine(cx - r, cy, cx - r * .66f, cy, paint)
        canvas.drawLine(cx + r * .66f, cy, cx + r, cy, paint)
        canvas.drawLine(cx, cy - r, cx, cy - r * .66f, paint)
        canvas.drawLine(cx, cy + r * .66f, cx, cy + r, paint)
        // Degree ticks, every tenth one longer.
        for (i in 0 until 72) {
            val a = Math.toRadians(i * 5.0)
            val from = r * if (i % 9 == 0) .77f else .805f
            canvas.drawLine(cx + from * cos(a).toFloat(), cy + from * sin(a).toFloat(),
                cx + r * .84f * cos(a).toFloat(), cy + r * .84f * sin(a).toFloat(), paint)
        }

        val still = outcome != null
        val settled = if (outcome == SendEnd.DONE) green else amber
        val spin = if (still) PI / 4 else turn * 2 * PI + PI / 4
        val tilt = .55
        val size = r * .34f
        fun project(x: Int, y: Double, z: Int): Pair<Float, Float> {
            val rx = x * cos(spin) - z * sin(spin)
            val rz = x * sin(spin) + z * cos(spin)
            val ry = y * cos(tilt) - rz * sin(tilt)
            return (cx + rx * size).toFloat() to (cy - ry * size).toFloat()
        }
        fun edge(a: Pair<Float, Float>, b: Pair<Float, Float>) = canvas.drawLine(a.first, a.second, b.first, b.second, paint)

        paint.color = if (still) settled else ink
        paint.strokeWidth = 2 * density
        val corners = listOf(-1 to -1, 1 to -1, 1 to 1, -1 to 1)
        for (i in 0..3) {
            val (x, z) = corners[i]
            val (x2, z2) = corners[(i + 1) % 4]
            edge(project(x, -1.0, z), project(x2, -1.0, z2))
            edge(project(x, 1.0, z), project(x2, 1.0, z2))
            edge(project(x, -1.0, z), project(x, 1.0, z))
        }

        if (!still) {
            // Four passes of the measuring plane per turn of the cube.
            val level = sin(turn * 8 * PI)
            paint.color = red
            paint.strokeWidth = 2.5f * density
            for (i in 0..3) {
                val (x, z) = corners[i]
                val (x2, z2) = corners[(i + 1) % 4]
                edge(project(x, level, z), project(x2, level, z2))
            }
        }
        paint.style = Paint.Style.FILL
        paint.color = if (still) settled else red
        for ((x, z) in corners) for (y in listOf(-1.0, 1.0)) {
            val (px, py) = project(x, y, z)
            canvas.drawCircle(px, py, 3 * density, paint)
        }
    }
}
