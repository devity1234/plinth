package studio.plinth.scan

import kotlin.math.cos
import kotlin.math.sin
import kotlin.math.sqrt

/**
 * Where the scanned data belongs after the part was turned over in place. The person turns it, the
 * app proposes the matching rigid transform, and they nudge it until the drawn points sit on the part.
 */
data class Underside(
    /** The middle of the part, in the object's frame. It stays where it was. */
    val center: Vec3,
    /** Azimuth of the camera when the part was turned, so directions mean what the person sees. */
    val viewerDeg: Double,
    val sideways: Boolean = false,
    val shift: Vec3 = Vec3.ZERO,
    val yawDeg: Double = 0.0
) {
    private val theta get() = Math.toRadians(viewerDeg)
    /** The person's right, level with the table. */
    val right get() = Vec3(-sin(theta), 0.0, -cos(theta))
    /** Away from the person, level with the table. */
    val away get() = Vec3(-cos(theta), 0.0, sin(theta))

    fun nudge(rightMm: Double = 0.0, awayMm: Double = 0.0, upMm: Double = 0.0) =
        copy(shift = shift + right * (rightMm / 1000) + away * (awayMm / 1000) + Vec3(0.0, upMm / 1000, 0.0))

    fun turn(degrees: Double) = copy(yawDeg = yawDeg + degrees)

    fun pose(): OpticalPose {
        // Half a turn about the level axis the part was tipped over. A further turn about up is again a
        // half turn, about that axis rotated by half the angle.
        val axis = if (sideways) away else right
        val half = Math.toRadians(yawDeg) / 2
        val x = cos(half) * axis.x + sin(half) * axis.z
        val z = cos(half) * axis.z - sin(half) * axis.x
        val n = sqrt(x * x + z * z)
        val xyzw = listOf((x / n).coerceIn(-1.0, 1.0), 0.0, (z / n).coerceIn(-1.0, 1.0), 0.0)
        return OpticalPose(center + shift - rotate(xyzw, center), xyzw)
    }

    companion object {
        fun rotate(q: List<Double>, v: Vec3): Vec3 {
            val (x, y, z, w) = q
            fun cross(a: Vec3, b: Vec3) = Vec3(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x)
            val u = Vec3(x, y, z)
            val t = cross(u, v) * 2.0
            return v + t * w + cross(u, t)
        }
    }
}
