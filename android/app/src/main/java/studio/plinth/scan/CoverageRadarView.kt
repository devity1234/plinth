package studio.plinth.scan

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.util.AttributeSet
import android.view.View
import androidx.core.content.ContextCompat
import studio.plinth.R
import kotlin.math.*

/**
 * The hemisphere around the part, seen from above. Rings are elevation (rim: table height, middle:
 * straight above), sectors are azimuth. It turns with the person, who is always at the bottom, so a
 * gap on the right of the radar is a step to the right.
 */
class CoverageRadarView @JvmOverloads constructor(context: Context, attrs: AttributeSet? = null) :
    View(context, attrs) {

    private var bins: List<Boolean> = emptyList()
    private var flipped = false
    private var heading: Pair<Double, Double>? = null
    private var next: CoverageTracker.Target? = null

    private val density = resources.displayMetrics.density
    private val green = ContextCompat.getColor(context, R.color.scan_green)
    private val amber = ContextCompat.getColor(context, R.color.scan_amber)
    private val missing = ContextCompat.getColor(context, R.color.scan_line)
    private val glass = ContextCompat.getColor(context, R.color.scan_glass)
    private val ink = ContextCompat.getColor(context, R.color.scan_text)
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG)
    private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val path = Path()
    private val outer = RectF()
    private val inner = RectF()
    /** Ring edges as fractions of the radius, from the rim to the cap. */
    private val rings = floatArrayOf(1f, .76f, .52f, .28f)

    fun show(bins: List<Boolean>, flipped: Boolean, heading: Pair<Double, Double>?, next: CoverageTracker.Target?) {
        if (bins == this.bins && flipped == this.flipped && heading == this.heading && next == this.next) return
        this.bins = bins
        this.flipped = flipped
        this.heading = heading
        this.next = next
        invalidate()
    }

    /** Canvas angle of an azimuth. Underneath, the same step goes the other way round the part's axis. */
    private fun angle(azimuth: Double) = (90 - (azimuth - (heading?.first ?: 0.0)) * if (flipped) -1 else 1).toFloat()

    private fun radius(elevation: Double, r: Float): Float {
        val e = abs(elevation).coerceAtMost(90.0)
        val cap = r * rings[3]
        return if (e < 75) (r - (r - cap) * e / 75).toFloat() else (cap * (90 - e) / 15).toFloat()
    }

    override fun onDraw(canvas: Canvas) {
        val cx = width / 2f
        val cy = height / 2f
        val r = min(cx, cy) - 7 * density
        fill.color = glass
        canvas.drawCircle(cx, cy, r + 6 * density, fill)

        val pass = if (flipped) CoverageTracker.VIEWS else 0
        var index = pass
        val gap = density * .9f
        for ((band, count) in CoverageTracker.BANDS.withIndex()) {
            val big = r * rings[band]
            if (count == 1) {
                fill.color = if (bins.getOrNull(index) == true) green else missing
                canvas.drawCircle(cx, cy, big - gap, fill)
                index++
                continue
            }
            val small = r * rings[band + 1]
            outer.set(cx - big + gap, cy - big + gap, cx + big - gap, cy + big - gap)
            inner.set(cx - small, cy - small, cx + small, cy + small)
            val sweep = 360f / count
            val space = 1.6f
            for (i in 0 until count) {
                val a = angle(i * 360.0 / count)
                val b = angle((i + 1) * 360.0 / count)
                val start = (if (flipped) a else b) + space / 2
                path.rewind()
                path.arcTo(outer, start, sweep - space, true)
                path.arcTo(inner, start + sweep - space, -(sweep - space))
                path.close()
                fill.color = if (bins.getOrNull(index) == true) green else missing
                canvas.drawPath(path, fill)
                index++
            }
        }

        val here = heading
        val py = cy + radius(here?.second ?: 0.0, r - 3 * density)
        val target = next?.takeIf { it.flipped == flipped }
        if (target != null) {
            val band = min(3, (target.elevation / 25).toInt())
            val middle = if (band == 3) 0f else r * (rings[band] + rings[band + 1]) / 2
            val a = Math.toRadians(angle(target.azimuth).toDouble())
            val tx = cx + (middle * cos(a)).toFloat()
            val ty = cy + (middle * sin(a)).toFloat()
            stroke.color = amber
            stroke.strokeWidth = 2.5f * density
            canvas.drawCircle(tx, ty, 5 * density, stroke)
            val dx = tx - cx
            val dy = ty - py
            val length = hypot(dx, dy)
            if (here != null && length > 14 * density) {
                val ux = dx / length
                val uy = dy / length
                val ex = tx - ux * 8 * density
                val ey = ty - uy * 8 * density
                canvas.drawLine(cx, py, ex, ey, stroke)
                val head = 6 * density
                canvas.drawLine(ex, ey, ex - (ux * .87f - uy * .5f) * head, ey - (uy * .87f + ux * .5f) * head, stroke)
                canvas.drawLine(ex, ey, ex - (ux * .87f + uy * .5f) * head, ey - (uy * .87f - ux * .5f) * head, stroke)
            }
        }
        if (here != null) {
            fill.color = ink
            canvas.drawCircle(cx, py, 4.5f * density, fill)
            stroke.color = glass
            stroke.strokeWidth = 1.5f * density
            canvas.drawCircle(cx, py, 4.5f * density, stroke)
        }
    }
}
