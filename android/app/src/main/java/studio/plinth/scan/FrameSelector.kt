package studio.plinth.scan

import java.nio.ByteBuffer
import kotlin.math.*

class FrameSelector {
    data class Metrics(val sharpness: Double, val clipped: Double)
    data class Decision(val accepted: Boolean, val hint: String, val blurPx: Double?, val lowLight: Boolean)
    private val recent = ArrayDeque<Double>()
    private var lastTime: Long? = null
    private var lastPosition: Vec3? = null
    private var lastRotation: List<Double>? = null

    companion object {
        const val GLARE_WARNING = .12
        const val SPEED_WARNING = .8
        private const val MAX_SPEED = 1.2
        private val minAngle = Math.toRadians(5.0)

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
                    if (l > 248) clipped++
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
                 exposureSec: Double?, position: Vec3? = null, center: Vec3 = Vec3.ZERO,
                 rotation: List<Double>? = null, hasDepth: Boolean = position != null): Decision {
        recent.addLast(metrics.sharpness)
        if (recent.size > 60) recent.removeFirst()
        val p90 = recent.sorted()[ceil(recent.size * .9).toInt() - 1]
        val speed = motion.angularSpeedRadS
        val blur = if (speed != null && exposureSec != null) focalPx * speed * exposureSec else null
        val low = (motion.lux ?: 150.0) < 150
        val firstTracked = position != null && lastTime == null
        val spaced = lastTime?.let { timeUs - it >= 150_000 } ?: true
        val eligible = (speed == null || speed <= MAX_SPEED) && spaced && novel(position, center, rotation)
        val blurred = blur != null && blur > 6.0
        val soft = metrics.sharpness < max(12.0, .35 * p90)
        // Keep the paired JPEG for depth fusion even when it would be a poor standalone photo.
        val usableRgb = !blurred && !soft
        val accepted = firstTracked || (eligible && (hasDepth || usableRgb))
        val hint = when {
            (speed != null && speed > SPEED_WARNING) || (!hasDepth && blurred) -> "Move more slowly"
            !hasDepth && soft -> "Hold still for focus"
            metrics.clipped > GLARE_WARNING -> "Reduce glare or adjust exposure"
            low -> "Add diffuse light"
            else -> ""
        }
        return Decision(accepted, hint, blur, low)
    }

    private fun novel(position: Vec3?, center: Vec3, rotation: List<Double>?): Boolean {
        val previous = lastPosition ?: return true
        if (position == null || (position - previous).length() >= .018) return true
        val prior = lastRotation
        if (rotation != null && prior != null) {
            // q and -q describe the same pose. Their absolute dot is cos(half the relative angle).
            return abs(rotation.indices.sumOf { rotation[it] * prior[it] }) <= cos(minAngle / 2)
        }
        val a = previous - center
        val b = position - center
        val lengths = a.length() * b.length()
        return lengths > 0 && a.dot(b) <= cos(minAngle) * lengths
    }

    fun accepted(timeUs: Long, position: Vec3?, rotation: List<Double>? = null) {
        lastTime = timeUs
        lastPosition = position
        lastRotation = rotation
    }
}
