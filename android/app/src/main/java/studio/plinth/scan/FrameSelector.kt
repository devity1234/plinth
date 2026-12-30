package studio.plinth.scan

import java.nio.ByteBuffer
import kotlin.math.*

class FrameSelector {
    data class Metrics(val sharpness: Double, val clipped: Double)
    data class Decision(val accepted: Boolean, val hint: String, val blurPx: Double?, val lowLight: Boolean)
    private val recent = ArrayDeque<Double>()
    private var lastTime: Long? = null
    private var lastPosition: Vec3? = null

    companion object {
        /** Sample the central 80% of the image, preserving aspect ratio and the actual plane strides. */
        fun measure(y: ByteBuffer, width: Int, height: Int, rowStride: Int = width, pixelStride: Int = 1): Metrics {
            val origin = y.position()
            val w = width * 4 / 5
            val h = height * 4 / 5
            val scale = min(1.0, 320.0 / max(w, h))
            val cols = (w * scale).roundToInt()
            val rows = (h * scale).roundToInt()
            require(cols >= 3 && rows >= 3)
            val lines = IntArray(cols * 3)
            var total = 0.0
            var squared = 0.0
            var clipped = 0
            for (r in 0 until rows) {
                val offset = origin + ((height - h) / 2 + r * h / rows) * rowStride
                val cur = r % 3 * cols
                for (c in 0 until cols) {
                    val l = y.get(offset + ((width - w) / 2 + c * w / cols) * pixelStride).toInt() and 255
                    lines[cur + c] = l
                    if (l < 8 || l > 247) clipped++
                }
                if (r < 2) continue
                val prev = (r - 1) % 3 * cols
                val top = (r - 2) % 3 * cols
                for (c in 1 until cols - 1) {
                    val lap = lines[prev+c-1] + lines[prev+c+1] + lines[top+c] + lines[cur+c] - 4 * lines[prev+c]
                    total += lap
                    squared += lap * lap
                }
            }
            val n = (rows - 2.0) * (cols - 2)
            return Metrics(max(0.0, squared / n - (total / n).pow(2)), clipped.toDouble() / (rows * cols))
        }
    }

    fun evaluate(timeUs: Long, metrics: Metrics, motion: SensorTelemetry, focalPx: Double,
                 exposureSec: Double?, position: Vec3? = null, center: Vec3 = Vec3.ZERO): Decision {
        recent.addLast(metrics.sharpness)
        if (recent.size > 60) recent.removeFirst()
        val p90 = recent.sorted()[ceil(recent.size * .9).toInt() - 1]
        val speed = motion.angularSpeedRadS
        val blur = if (speed != null && exposureSec != null) focalPx * speed * exposureSec else null
        val low = (motion.lux ?: 150.0) < 150
        val previous = lastPosition
        val hint = when {
            metrics.clipped > .10 -> "Reduce glare or adjust exposure"
            speed != null && speed >= .20 || blur != null && blur > 1.5 -> "Move more slowly"
            metrics.sharpness < max(80.0, .55 * p90) -> "Hold still for focus"
            lastTime?.let { timeUs - it < 200_000 } == true -> "Hold steady"
            position != null && previous != null -> {
                val a = previous - center
                val b = position - center
                if ((position - previous).length() < max(.015, .06 * b.length()) ||
                    a.dot(b) > cos(Math.toRadians(6.0)) * a.length() * b.length()) "Move farther around the subject" else ""
            }
            else -> ""
        }
        return Decision(hint.isEmpty(), hint.ifEmpty { if (low) "Add diffuse light" else "" }, blur, low)
    }

    fun accepted(timeUs: Long, position: Vec3?) {
        lastTime = timeUs
        lastPosition = position
    }
}
