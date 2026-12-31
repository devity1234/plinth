package studio.plinth.scan

import kotlin.math.*

class CoverageTracker {
    data class Target(val azimuth: Double, val elevation: Double, val flipped: Boolean, val ring: Int)
    /** Percent is the active pass's viewpoint coverage. Confirmation is the live fraction of reobserved voxels. */
    data class Status(val percent: Int, val covered: Int, val required: Int, val confirmed: Double, val next: Target?,
                      val bins: List<Boolean>, val overallPercent: Int)
    companion object {
        // A second view at a different height covers a wider sector of the top of the part.
        private const val ORBIT = 36
        private const val SECOND = 18
        private const val HEIGHT_CHANGE = 15.0
        private const val MAX_ELEVATION = 80.0
        val BANDS = listOf(ORBIT, SECOND)
        const val VIEWS = ORBIT + SECOND

        /** Azimuth and elevation in degrees of a viewing direction. Gravity alignment maps (X,Y,Z) to (X,-Z,Y). */
        fun angles(direction: Vec3): Pair<Double, Double> =
            ((Math.toDegrees(atan2(-direction.z, direction.x)) % 360 + 360) % 360) to
                Math.toDegrees(atan2(direction.y, hypot(direction.x, direction.z)))
    }
    private class Pass {
        val views = BooleanArray(VIEWS)
        val lowest = DoubleArray(SECOND) { 90.0 }
        val highest = DoubleArray(SECOND) { -90.0 }
        var azimuth = 0.0
        var elevation = 35.0

        fun record(az: Double, el: Double) {
            azimuth = az
            elevation = el
            // A near-vertical view has no reliable azimuth. Do not fill an orbit by turning in place.
            if (el !in 0.0..MAX_ELEVATION) return
            views[(az * ORBIT / 360).toInt()] = true
            val sector = (az * SECOND / 360).toInt()
            lowest[sector] = min(lowest[sector], el)
            highest[sector] = max(highest[sector], el)
            if (highest[sector] - lowest[sector] >= HEIGHT_CHANGE) views[ORBIT + sector] = true
        }

        fun next(flipped: Boolean): Target? {
            // Finish the current orbit before asking the user to change height.
            val ring = if ((0 until ORBIT).any { !views[it] }) 0 else 1
            val start = if (ring == 0) 0 else ORBIT
            val width = 360.0 / BANDS[ring]
            val i = (0 until BANDS[ring]).filter { !views[start + it] }.minByOrNull {
                abs(((it + .5) * width - azimuth + 540) % 360 - 180)
            } ?: return null
            val el = when {
                ring == 0 -> elevation.coerceIn(0.0, 60.0)
                lowest[i] + 20 <= MAX_ELEVATION -> lowest[i] + 20
                else -> highest[i] - 20
            }
            return Target((i + .5) * width, el, flipped, ring)
        }
    }
    private val passes = Array(2) { Pass() }
    private val hits = IntArray(72)

    fun record(az: Double, el: Double, flipped: Boolean = false) {
        require(az.isFinite() && el in -90.0..90.0)
        val azimuth = ((az % 360) + 360) % 360
        passes[if (flipped) 1 else 0].record(azimuth, if (flipped) abs(el) else el)
        // The bundle and coach use a fixed 24 x 3 grid, independent of the live radar.
        val e = if (flipped) -abs(el) else el
        val index = min(2, ((e + 90) / 60).toInt()) * 24 + (azimuth / 15).toInt()
        hits[index] = min(65535, hits[index] + 1)
    }

    fun record(direction: Vec3, flipped: Boolean = false) {
        if (direction.length() == 0.0) return
        val (az, el) = angles(direction)
        record(az, el, flipped)
    }

    fun status(confirmed: Double, requireFlipped: Boolean = false): Status {
        require(confirmed in 0.0..1.0)
        val active = passes[if (requireFlipped) 1 else 0]
        // Each bit is latched for this pass. Adding new, as-yet unconfirmed points cannot erase a view.
        val covered = active.views.count { it }
        val percent = covered * 100 / VIEWS
        val bins = passes[0].views.toList() + passes[1].views.toList()
        val overall = if (requireFlipped) bins.count { it } * 100 / (2 * VIEWS) else percent
        return Status(percent, covered, VIEWS, confirmed, active.next(requireFlipped), bins, overall)
    }

    fun export(depthFraction: Double?, trackingFraction: Double?) = Coverage(hits.toList(), depthFraction, trackingFraction)
}
