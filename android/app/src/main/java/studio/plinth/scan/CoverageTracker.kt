package studio.plinth.scan

import kotlin.math.*

class CoverageTracker {
    data class Target(val azimuth: Double, val elevation: Double, val flipped: Boolean)
    /** [bins] holds 73 views per pass, first the upright pass and then the underside, in the order of [BANDS]. */
    data class Status(val percent: Int, val covered: Int, val required: Int, val confirmed: Double, val next: Target?,
                      val bins: List<Boolean> = emptyList())
    companion object {
        /** Views around each elevation ring, from eye level up to straight above. */
        val BANDS = listOf(36, 24, 12, 1)
        const val VIEWS = 73

        /** Azimuth and elevation in degrees of a viewing direction. Gravity alignment maps (X,Y,Z) to (X,-Z,Y). */
        fun angles(direction: Vec3): Pair<Double, Double> =
            ((Math.toDegrees(atan2(-direction.z, direction.x)) % 360 + 360) % 360) to
                Math.toDegrees(atan2(direction.y, hypot(direction.x, direction.z)))
    }
    private val bands = BANDS.toIntArray()
    private val starts = intArrayOf(0, 36, 60, 72)
    private val views = Array(2) { BooleanArray(73) }
    private val hits = IntArray(72)
    private var azimuth = 0.0
    private var elevation = 0.0
    private var underside = false

    fun record(az: Double, el: Double, flipped: Boolean = false) {
        require(az.isFinite() && el in -90.0..90.0)
        azimuth = ((az % 360) + 360) % 360
        elevation = abs(el)
        underside = flipped
        val band = min(3, (elevation / 25).toInt())
        val pass = if (flipped) 1 else 0
        if (flipped || el >= 0) views[pass][starts[band] + (azimuth * bands[band] / 360).toInt()] = true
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
        val passes = if (requireFlipped) 2 else 1
        var best = Double.POSITIVE_INFINITY
        var next: Target? = null
        var covered = 0
        for (pass in 0 until passes) for (b in bands.indices) for (i in 0 until bands[b]) {
            if (views[pass][starts[b] + i]) {
                covered++
                continue
            }
            val az = (i + .5) * 360 / bands[b]
            val el = if (b == 3) 82.5 else 12.5 + 25 * b
            val distance = hypot(if (b == 3) 0.0 else abs((az - azimuth + 540) % 360 - 180), el - elevation) +
                if ((pass == 1) == underside) 0 else 360
            if (distance < best) {
                next = Target(az, el, pass == 1)
                best = distance
            }
        }
        val n = passes * 73
        val progress = floor(100 * (.75 * covered / n + .25 * confirmed)).toInt()
        return Status(if (covered == n && confirmed >= .90) 100 else min(99, progress), covered, n, confirmed, next,
            views[0].toList() + views[1].toList())
    }

    fun export(depthFraction: Double?, trackingFraction: Double?) = Coverage(hits.toList(), depthFraction, trackingFraction)
}
