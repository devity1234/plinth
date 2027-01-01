package studio.plinth.scan

import java.net.ServerSocket
import java.io.DataInputStream
import java.util.Base64
import kotlin.concurrent.thread
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import studio.plinth.Home
import java.io.File
import java.net.InetSocketAddress
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import java.security.MessageDigest
import java.time.Instant
import java.util.Random
import java.util.zip.ZipFile
import kotlin.math.*

class ScanCoreTest {
    @get:Rule val temp = TemporaryFolder()
    private val identity = FloatArray(16) { if (it % 5 == 0) 1f else 0f }
    private val k = Intrinsics(2,1, 100.0,100.0,0.0,0.0)
    private val depth = byteArrayOf(-24,3,-24,3)
    private val confidence = byteArrayOf(-1,-128)
    private val info = ScanInfo("test", "15", setOf("rgb", "arcore_raw_depth"), ScanMode.OBJECT, BuildGoal.CLONE_MESH)
    private val box = Bounds(Vec3(-.1,-.1,-1.1),Vec3(.1,.1,-.9))

    @Test fun coverageCountsDistinctViewsAndSeparatePasses() {
        val tracker = CoverageTracker()
        assertEquals(0, tracker.status(0.0).percent)
        fun ring(height: Double, flipped: Boolean = false) {
            for (i in 0 until 36) tracker.record(i * 10.0 + 5, height, flipped)
        }
        ring(90.0)
        assertEquals(0, tracker.status(1.0).percent)
        ring(42.0)
        val orbit = tracker.status(.6)
        assertEquals(36, orbit.covered)
        assertEquals(66, orbit.percent)
        assertEquals(62.0, orbit.next!!.elevation, 1e-9)
        ring(44.0)
        assertEquals(orbit.percent, tracker.status(.1).percent)
        assertEquals(.1, tracker.status(.1).confirmed, 0.0)
        ring(63.0)
        assertEquals(100, tracker.status(.4).percent)
        assertNull(tracker.status(.4).next)
        assertTrue(tracker.status(1.0,true).next!!.flipped)
        assertEquals(0, tracker.status(1.0,true).percent)
        assertEquals(50, tracker.status(1.0,true).overallPercent)
        ring(-65.0, true)
        assertTrue(tracker.status(.5,true).next!!.elevation < 65)
        ring(-40.0, true)
        assertEquals(100, tracker.status(.5,true).overallPercent)
        assertEquals(72, tracker.export(null,null).hits.size)
        assertEquals(6 * 36, tracker.export(null,null).hits.sum())
    }

    @Test fun scaleLocksAndWarnings() {
        val span = CaliperCalibration(Vec3.ZERO, Vec3(.03,.04,0.0), 55.0)
        assertEquals(50.0, span.measuredMm, 1e-9)
        assertEquals(1.1, span.scale, 1e-9)
        val lock = Calibration.fit(listOf(span, span.copy(knownMm = 45.0)))
        assertEquals(1.0, lock.manifestReference.scale, 1e-9)
        assertFalse(lock.needsConfirmation)
        assertTrue(Calibration.fit(listOf(span.copy(knownMm = 58.0))).needsConfirmation)
        assertEquals("1.000 in", Calibration.format(25.4,true))
        assertThrows(IllegalArgumentException::class.java) { span.copy(pointB = Vec3.ZERO) }
    }

    @Test fun unprojectionIsAxialAndTableClipIsInWorldSpace() {
        val cloud = VoxelCloud()
        val table = VoxelCloud.Plane(Vec3.ZERO, Vec3(0.0,1.0,0.0))
        val transform = identity.copyOf().apply { this[13] = .003f }
        cloud.integrate(depth,confidence,k,transform,table)
        assertEquals(0,cloud.size)
        transform[13] = .01f
        transform[14] = .2f
        cloud.integrate(depth,confidence,k.copy(cy = 1.0),transform,table)
        val points = cloud.pack(FloatBuffer.allocate(14))
        assertEquals(2, cloud.size)
        assertEquals(.02f, points.get(1), 1e-6f)
        assertEquals(-.8f, points.get(2), 1e-6f)
        assertEquals(10.0, cloud.dimensionsMm!!.x, 1e-7)
        val ignored = VoxelCloud()
        ignored.integrate(depth,byteArrayOf(127,0),k,identity)
        ignored.integrate(byteArrayOf(0,0,-1,-1),confidence,k,identity)
        assertEquals(0, ignored.size)
        assertEquals(-.25,k.resized(1,1).cx,1e-10)
    }

    @Test fun repeatedPixelsNeedParallaxToConfirm() {
        val cloud = VoxelCloud()
        val lens = k.copy(cx = -.1, cy = .1)
        cloud.integrate(depth,confidence,lens,identity)
        cloud.integrate(depth,confidence,lens,identity)
        assertEquals(0.0, cloud.confirmedRatio,0.0)
        cloud.integrate(depth,confidence,lens.copy(cx = 19.9),identity.copyOf().apply { this[12] = .2f })
        assertEquals(1.0, cloud.confirmedRatio,0.0)
    }

    @Test fun binaryStlOmitsSharedFacesAndHasOutwardWinding() {
        val cloud = VoxelCloud()
        cloud.integrate(depth,confidence,k.copy(fx = 300.0),identity)
        val file = temp.newFile()
        cloud.writePreviewStl(file)
        val data = ByteBuffer.wrap(file.readBytes()).order(ByteOrder.LITTLE_ENDIAN)
        assertEquals(84+20*50,data.limit())
        data.position(80)
        assertEquals(20,data.int)
        fun vector() = Vec3(data.float.toDouble(), data.float.toDouble(), data.float.toDouble())
        repeat(20) {
            val normal = vector()
            val p = vector()
            val a = vector()-p
            val b = vector()-p
            val cross = Vec3(a.y*b.z-a.z*b.y, a.z*b.x-a.x*b.z, a.x*b.y-a.y*b.x)
            assertTrue(normal.dot(cross) > 0)
            assertEquals(0, data.short.toInt())
        }
    }

    @Test fun laplacianMotionClippingAndBaseline() {
        val selector = FrameSelector()
        val buf = ByteBuffer.allocate(640*320)
        for (i in 0 until 320*320) buf.put(2*i, if ((i+i/320)%2 == 0) 32 else 120)
        val edges = FrameSelector.measure(buf,320,320,640,2)
        val flat = FrameSelector.measure(ByteBuffer.wrap(ByteArray(320*320){80}),320,320)
        assertTrue(edges.sharpness > 80)
        assertEquals(0.0,flat.sharpness,0.0)
        val steady = SensorTelemetry(.1, lux=100.0)
        fun clipped(luma: Int) = FrameSelector.measure(ByteBuffer.wrap(ByteArray(100) { luma.toByte() }),10,10).clipped
        assertEquals(0.0, clipped(3), 0.0)
        assertEquals(0.0, clipped(248), 0.0)
        assertEquals(1.0, clipped(249), 0.0)
        val first = Vec3(0.0,0.0,1.0)
        val initial = selector.evaluate(0,flat,steady.copy(angularSpeedRadS = 1.4),1000.0,.02,first)
        assertTrue(initial.accepted)
        assertTrue(initial.lowLight)
        selector.accepted(0,first,OpticalPose.IDENTITY.xyzw)
        fun checkFrame(time: Long = 150_000, x: Double = .018, degrees: Double = 0.0, speed: Double = .5,
                       glare: Double = 0.0): FrameSelector.Decision {
            val half = Math.toRadians(degrees) / 2
            return selector.evaluate(time, edges.copy(clipped = glare), SensorTelemetry(speed), 500.0, .005,
                Vec3(x,0.0,1.0), rotation = listOf(0.0, sin(half), 0.0, cos(half)))
        }
        assertFalse(checkFrame(149_999).accepted)
        assertTrue(checkFrame().accepted)
        assertFalse(checkFrame(x = .017, degrees = 4.9).accepted)
        assertTrue(checkFrame(x = 0.0, degrees = 5.0).accepted)
        assertFalse(checkFrame(x = 0.0, degrees = 360.0).accepted)
        assertTrue(checkFrame(speed = .8, glare = .12).hint.isEmpty())
        assertTrue(checkFrame(glare = .121).hint.contains("glare"))
        assertTrue(checkFrame(glare = .8).accepted)
        assertEquals("Move more slowly", checkFrame(speed = .81).hint)
        assertTrue(checkFrame(speed = 1.2).accepted)
        assertFalse(checkFrame(speed = 1.201).accepted)
    }

    @Test fun rgbQualityUsesRecentContrastAndExposureWithoutBlockingDepth() {
        val selector = FrameSelector()
        selector.accepted(0, Vec3.ZERO)
        fun sample(sharpness: Double, exposure: Double = .012, hasDepth: Boolean = false) =
            selector.evaluate(200_000, FrameSelector.Metrics(sharpness, .0), SensorTelemetry(.5), 1000.0,
                exposure, Vec3(.1, .0, .0), hasDepth = hasDepth)
        repeat(60) { sample(100.0) }
        assertTrue(sample(35.0).accepted)
        assertFalse(sample(34.9).accepted)
        assertFalse(sample(100.0, .0121).accepted)
        assertTrue(sample(0.0, .03, hasDepth = true).accepted)
        repeat(60) { sample(15.0) }
        assertTrue(sample(12.0).accepted)
        assertFalse(sample(11.9).accepted)
        assertFalse(selector.evaluate(300_000, FrameSelector.Metrics(0.0, .0), SensorTelemetry(), .0, null).accepted)
    }

    @Test fun texturedWalk10000Ticks() = walk("textured") { x, y -> 40 + (x * 17 + y * 31) % 180 }

    @Test fun matteBlackWalk10000Ticks() = walk("matte black") { x, y -> 3 + (x / 4 + y / 4) % 2 }

    @Test fun brightDeskWalk10000Ticks() = walk("bright desk") { x, y ->
        if (x in 17..46 && y in 11..36) 32 + (x + y) % 12 else 254
    }

    /** Ten independent walks at 30 Hz, each with two full turns and a gradual change of height. */
    private fun walk(scene: String, luma: (Int, Int) -> Int) {
        val plane = ByteBuffer.wrap(ByteArray(64 * 48) { luma(it % 64, it / 64).toByte() })
        var totalEligible = 0
        var totalAccepted = 0
        repeat(10) { trial ->
            val selector = FrameSelector()
            val tracker = CoverageTracker()
            var progress = tracker.status(0.0).percent
            assertEquals(0, progress)
            var az = trial * .73
            val direction = if (trial % 2 == 0) 1 else -1
            var lastTime = -1_000_000L
            var lastEye = Vec3.ZERO
            var lastRotation = OpticalPose.IDENTITY.xyzw
            var eligible = 0
            var accepted = 0
            repeat(1000) { tick ->
                val t = tick / 30.0
                val timeUs = tick * 1_000_000L / 30
                val speed = .45 + .15 * sin(t * 1.6 + trial)
                az += direction * speed / 30
                val rise = ((tick - 440) / 120.0).coerceIn(.0, 1.0)
                val el = Math.toRadians(29 + 2 * trial + 23 * rise + 1.5 * sin(t * 3))
                val radius = .52 + .012 * sin(t * 7)
                val eye = Vec3(cos(el) * cos(az), sin(el), -cos(el) * sin(az)) * radius
                // Optical +Z points at the part. Compose yaw about world Y and pitch about local X.
                val yaw = (az - PI / 2) / 2
                val pitch = el / 2
                val rotation = listOf(cos(yaw) * sin(pitch), sin(yaw) * cos(pitch),
                    -sin(yaw) * sin(pitch), cos(yaw) * cos(pitch))
                // Count opportunities independently of the selector, including any that it misses.
                val dot = rotation.indices.sumOf { rotation[it] * lastRotation[it] }
                val angle = Math.toDegrees(2 * acos(abs(dot).coerceAtMost(1.0)))
                if (timeUs - lastTime >= 150_000 &&
                    ((eye - lastEye).length() >= .018 || angle >= 5.0)) {
                    eligible++
                    lastTime = timeUs
                    lastEye = eye
                    lastRotation = rotation
                }
                val metrics = FrameSelector.measure(plane, 64, 48)
                val decision = selector.evaluate(timeUs, metrics, SensorTelemetry(speed), 850.0,
                    .014 + .008 * sin(t), eye, rotation = rotation, hasDepth = true)
                if (decision.accepted) {
                    accepted++
                    selector.accepted(timeUs, eye, rotation)
                    tracker.record(eye)
                }
                val confirmed = (tick / 900.0 + .07 * sin(t)).coerceIn(.0, 1.0)
                val status = tracker.status(confirmed)
                assertTrue(status.percent in progress..min(100, progress + 4))
                progress = status.percent
                if (tick == 0) assertTrue(progress > 0)
                if (tick == 440) assertTrue(progress in 60..66)
            }
            assertTrue(eligible > 100)
            assertTrue("$scene walk $trial: $accepted of $eligible", accepted > .85 * eligible && accepted <= eligible)
            assertEquals(100, progress)
            totalAccepted += accepted
            totalEligible += eligible
        }
        println("$scene, 10,000 ticks: $totalAccepted of $totalEligible novel depth views accepted")
    }

    @Test fun flyingPixelFilterRejectsSilhouetteBridgesAndPreservesSlopedSurfaces() {
        assertEquals(25.0, VoxelCloud.flyingPixelThresholdMm(400), 1e-9)
        assertEquals(40.0, VoxelCloud.flyingPixelThresholdMm(1000), 1e-9)
        assertEquals(100.0, VoxelCloud.flyingPixelThresholdMm(2500), 1e-9)

        val w = 12
        val h = 8
        val lens = Intrinsics(w, h, 80.0, 80.0, w / 2.0, h / 2.0)
        val raw = ByteArray(w * h * 2)
        val conf = ByteArray(w * h) { 255.toByte() }
        fun putMm(u: Int, v: Int, mm: Int) {
            val idx = v * w + u
            raw[2 * idx] = (mm and 255).toByte()
            raw[2 * idx + 1] = ((mm ushr 8) and 255).toByte()
        }
        for (v in 0 until h) {
            for (u in 0 until w) {
                val mm = when {
                    u <= 4 -> 500
                    u == 5 -> 1150 // flying silhouette bridge between 500 mm object and 2500 mm wall
                    else -> 2500
                }
                putMm(u, v, mm)
            }
        }
        val cloud = VoxelCloud()
        cloud.integrate(raw, conf, lens, identity)
        assertTrue("Expected silhouette flying pixels to be rejected", cloud.flyingPixelsRejected >= h * 2L)
        val packed = cloud.pack(FloatBuffer.allocate(cloud.size * 7))
        for (i in 0 until packed.limit() step 7) {
            val z = packed.get(i + 2)
            assertFalse("Flying-pixel bridge leaked at z=$z", z in -1.7f..-0.7f)
        }

        // Smooth sloped surface (8 mm/px at ~500 mm << 25 mm threshold) must suffer zero rejections.
        val slopeRaw = ByteArray(w * h * 2)
        for (v in 0 until h) {
            for (u in 0 until w) {
                val mm = 480 + u * 8
                val idx = v * w + u
                slopeRaw[2 * idx] = (mm and 255).toByte()
                slopeRaw[2 * idx + 1] = ((mm ushr 8) and 255).toByte()
            }
        }
        val slopeCloud = VoxelCloud()
        val valid = slopeCloud.integrate(slopeRaw, conf, lens, identity)
        assertEquals(w * h, valid)
        assertEquals(0L, slopeCloud.flyingPixelsRejected)
    }

    @Test fun foregroundRoiIsolatesObjectByMode() {
        assertEquals(0.20, VoxelCloud.defaultRoiRadiusM(ScanMode.MACRO), 1e-9)
        assertEquals(0.35, VoxelCloud.defaultRoiRadiusM(ScanMode.OBJECT), 1e-9)
        assertEquals(0.85, VoxelCloud.defaultRoiRadiusM(ScanMode.AREA), 1e-9)

        val w = 15
        val h = 5
        val lens = Intrinsics(w, h, 40.0, 40.0, 7.0, 2.0)
        val raw = ByteArray(w * h * 2)
        val conf = ByteArray(w * h) { 255.toByte() }
        // Camera at z = +0.50 m looking toward -Z (anchor origin at 0,0,0).
        // Left 5 cols: wall at d = 3.0 m (z = -2.5 m). Center 5 cols: object at d = 0.50 m (z = 0.0 m).
        // Right 5 cols: desk clutter at d = 1.00 m (z = -0.50 m).
        val cameraMatrix = identity.copyOf().apply { this[14] = 0.50f }
        for (v in 0 until h) {
            for (u in 0 until w) {
                val mm = when {
                    u < 5 -> 3000
                    u < 10 -> 500
                    else -> 1000
                }
                val idx = v * w + u
                raw[2 * idx] = (mm and 255).toByte()
                raw[2 * idx + 1] = ((mm ushr 8) and 255).toByte()
            }
        }
        val isolated = VoxelCloud()
        isolated.integrate(raw, conf, lens, cameraMatrix, roiCenter = Vec3.ZERO,
            roiRadiusM = VoxelCloud.defaultRoiRadiusM(ScanMode.OBJECT))
        assertTrue(isolated.size > 0)
        assertTrue(isolated.roiPixelsRejected > 0)
        val (lo, hi) = requireNotNull(isolated.extents())
        assertTrue("ROI must strip 2.5 m wall and 0.5 m clutter: lo=$lo hi=$hi",
            max(abs(lo.z), abs(hi.z)) <= VoxelCloud.OBJECT_ROI_RADIUS_M + 1e-6)
        val dims = requireNotNull(isolated.dimensionsMm)
        assertTrue("Isolated dims must stay well inside ROI: $dims", max(dims.x, max(dims.y, dims.z)) < 150.0)
    }

    private sealed interface SimPrimitive {
        val isTarget: Boolean
        fun intersect(origin: Vec3, dir: Vec3): Double?
    }

    private class SimBox(val min: Vec3, val max: Vec3, override val isTarget: Boolean = false) : SimPrimitive {
        override fun intersect(origin: Vec3, dir: Vec3): Double? {
            var tMin = 1e-4
            var tMax = Double.POSITIVE_INFINITY
            fun slab(o: Double, d: Double, lo: Double, hi: Double): Boolean {
                if (abs(d) < 1e-12) return o in lo..hi
                val inv = 1.0 / d
                var t1 = (lo - o) * inv
                var t2 = (hi - o) * inv
                if (t1 > t2) { val tmp = t1; t1 = t2; t2 = tmp }
                tMin = max(tMin, t1)
                tMax = min(tMax, t2)
                return tMin <= tMax
            }
            if (!slab(origin.x, dir.x, min.x, max.x)) return null
            if (!slab(origin.y, dir.y, min.y, max.y)) return null
            if (!slab(origin.z, dir.z, min.z, max.z)) return null
            return if (tMin > 1e-4) tMin else null
        }
    }

    private class SimCylinder(
        val cx: Double, val cz: Double, val yMin: Double, val yMax: Double, val radius: Double,
        override val isTarget: Boolean = false
    ) : SimPrimitive {
        override fun intersect(origin: Vec3, dir: Vec3): Double? {
            var best = Double.POSITIVE_INFINITY
            val ox = origin.x - cx
            val oz = origin.z - cz
            val a = dir.x * dir.x + dir.z * dir.z
            if (a > 1e-12) {
                val b = 2.0 * (ox * dir.x + oz * dir.z)
                val c = ox * ox + oz * oz - radius * radius
                val disc = b * b - 4.0 * a * c
                if (disc >= 0.0) {
                    val s = sqrt(disc)
                    for (t in doubleArrayOf((-b - s) / (2.0 * a), (-b + s) / (2.0 * a))) {
                        if (t > 1e-4 && t < best) {
                            val y = origin.y + dir.y * t
                            if (y in yMin..yMax) best = t
                        }
                    }
                }
            }
            if (abs(dir.y) > 1e-12) {
                for (capY in doubleArrayOf(yMin, yMax)) {
                    val t = (capY - origin.y) / dir.y
                    if (t > 1e-4 && t < best) {
                        val px = origin.x + dir.x * t - cx
                        val pz = origin.z + dir.z * t - cz
                        if (px * px + pz * pz <= radius * radius) best = t
                    }
                }
            }
            return if (best.isFinite()) best else null
        }
    }

    private class SimRoom(val halfW: Double = 2.5, val halfD: Double = 2.5, val floorY: Double = -0.75, val ceilY: Double = 2.0) :
        SimPrimitive {
        override val isTarget = false
        override fun intersect(origin: Vec3, dir: Vec3): Double? {
            var best = Double.POSITIVE_INFINITY
            fun hitPlane(o: Double, d: Double, p: Double) {
                if (abs(d) < 1e-12) return
                val t = (p - o) / d
                if (t > 1e-4 && t < best) best = t
            }
            hitPlane(origin.x, dir.x, -halfW)
            hitPlane(origin.x, dir.x, halfW)
            hitPlane(origin.z, dir.z, -halfD)
            hitPlane(origin.z, dir.z, halfD)
            hitPlane(origin.y, dir.y, floorY)
            hitPlane(origin.y, dir.y, ceilY)
            return if (best.isFinite()) best else null
        }
    }

    private fun rotationToQuaternionXyzw(rx: Vec3, ry: Vec3, rz: Vec3): List<Double> {
        val m00 = rx.x; val m01 = ry.x; val m02 = rz.x
        val m10 = rx.y; val m11 = ry.y; val m12 = rz.y
        val m20 = rx.z; val m21 = ry.z; val m22 = rz.z
        val tr = m00 + m11 + m22
        val qx: Double; val qy: Double; val qz: Double; val qw: Double
        when {
            tr > 0.0 -> {
                val s = sqrt(tr + 1.0) * 2.0
                qw = 0.25 * s; qx = (m21 - m12) / s; qy = (m02 - m20) / s; qz = (m10 - m01) / s
            }
            m00 > m11 && m00 > m22 -> {
                val s = sqrt(1.0 + m00 - m11 - m22) * 2.0
                qw = (m21 - m12) / s; qx = 0.25 * s; qy = (m01 + m10) / s; qz = (m02 + m20) / s
            }
            m11 > m22 -> {
                val s = sqrt(1.0 + m11 - m00 - m22) * 2.0
                qw = (m02 - m20) / s; qx = (m01 + m10) / s; qy = 0.25 * s; qz = (m12 + m21) / s
            }
            else -> {
                val s = sqrt(1.0 + m22 - m00 - m11) * 2.0
                qw = (m10 - m01) / s; qx = (m02 + m20) / s; qy = (m12 + m21) / s; qz = 0.25 * s
            }
        }
        val norm = sqrt(qx * qx + qy * qy + qz * qz + qw * qw)
        return listOf(qx / norm, qy / norm, qz / norm, qw / norm)
    }

    private fun cross(a: Vec3, b: Vec3) = Vec3(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x)

    private fun runClutteredRoomSimulation(
        name: String,
        targetPrimitives: List<SimPrimitive>,
        expectedMm: Vec3,
        seed: Long
    ) {
        val rng = Random(seed)
        val desk = SimBox(Vec3(-0.90, -0.04, -0.60), Vec3(0.90, 0.0, 0.60))
        val clutter = listOf(
            SimCylinder(0.48, 0.18, 0.0, 0.11, 0.042),                        // coffee mug (0.51 m away)
            SimBox(Vec3(-0.62, 0.0, -0.32), Vec3(-0.42, 0.16, -0.10)),         // stacked books (0.56 m away)
            SimBox(Vec3(-0.18, 0.0, -0.54), Vec3(0.22, 0.28, -0.42)),          // monitor riser (0.48 m away)
            SimBox(Vec3(-0.50, 0.0, 0.24), Vec3(-0.36, 0.22, 0.38))            // desk lamp base (0.52 m away)
        )
        val room = SimRoom(halfW = 2.5, halfD = 2.5, floorY = -0.75, ceilY = 2.0)
        val scene = targetPrimitives + desk + clutter + room
        val deskPlane = VoxelCloud.Plane(Vec3.ZERO, Vec3(0.0, 1.0, 0.0))

        val dw = 120
        val dh = 90
        // Realistic ARCore rear wide camera (~67° x 53° FOV) so desk, clutter, and 2.5 m room walls are all visible.
        val depthK = Intrinsics(dw, dh, 90.0, 90.0, (dw - 1) * 0.5, (dh - 1) * 0.5)
        val rgbK = Intrinsics(64, 48, 64.0, 64.0, 31.5, 23.5)
        val lumaPlane = ByteBuffer.wrap(ByteArray(64 * 48) { (50 + ((it % 64) * 19 + (it / 64) * 29) % 160).toByte() })
        val sampleJpeg = Base64.getDecoder().decode(
            "/9j/4AAQSkZJRgABAQEAYABgAAD/2wBDAAMCAgMCAgMDAwMEAwMEBQgFBQQEBQoHBwYIDAoMDAsKCwsNDhIQDQ4RDg" +
            "sLEBYQERMUFRUVDA8XGBYUGBIUFRT/2wBDAQMEBAUEBQkFBQkUDQsNFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQU" +
            "FBQUFBQUFBQUFBQUFBQUFBQUFBQUFBT/wAARCAABAAIDASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAw" +
            "QFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkK" +
            "FhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmq" +
            "KjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEB" +
            "AQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRob" +
            "HBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOE" +
            "hYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+P" +
            "n6/9oADAMBAAIRAxEAPwD8qqKKKAP/2Q=="
        )

        val roiRadiusM = VoxelCloud.defaultRoiRadiusM(ScanMode.OBJECT)
        val cloud = VoxelCloud()
        val controlCloud = VoxelCloud()
        val selector = FrameSelector()
        val tracker = CoverageTracker()
        val stage = temp.newFolder("sim-$name-$seed")
        val keyframes = mutableListOf<Keyframe>()

        val targetMidY = expectedMm.y * 0.0005
        var lastEligibleTime = -1_000_000L
        var lastEligibleEye = Vec3.ZERO
        var lastEligibleRot = OpticalPose.IDENTITY.xyzw
        var prevTickRot: List<Double>? = null
        var eligible = 0
        var accepted = 0
        var progress = tracker.status(0.0).percent
        assertEquals(0, progress)
        var injectedFlyingPixels = 0L
        var totalDepthPixels = 0L
        var validDepthPixels = 0L
        var controlFrames = 0

        val trueDepthMm = IntArray(dw * dh)
        val isTargetHit = BooleanArray(dw * dh)
        val totalTicks = 840

        for (tick in 0 until totalTicks) {
            val t = tick / 30.0
            val timeUs = tick * 1_000_000L / 30
            val az = 0.56 * t + 0.015 * sin(t * 2.3)
            val rise = ((tick - 380) / 80.0).coerceIn(0.0, 1.0)
            val elDeg = 24.0 + 28.0 * rise + 1.8 * sin(t * 2.9) + rng.nextGaussian() * 0.35
            val el = Math.toRadians(elDeg)
            val dist = 0.43 + 0.012 * sin(t * 3.7) + rng.nextGaussian() * 0.003
            val jitter = Vec3(rng.nextGaussian() * 0.002, rng.nextGaussian() * 0.002, rng.nextGaussian() * 0.002)
            val eye = Vec3(cos(el) * cos(az), sin(el), -cos(el) * sin(az)) * dist + Vec3(0.0, targetMidY, 0.0) + jitter
            val lookTarget = Vec3(
                0.004 * sin(t * 4.1) + rng.nextGaussian() * 0.0015,
                targetMidY + 0.003 * cos(t * 3.3),
                0.004 * cos(t * 3.9) + rng.nextGaussian() * 0.0015
            )
            val forward = (lookTarget - eye).unit()
            val roll = Math.toRadians(2.2 * sin(t * 2.1) + rng.nextGaussian() * 0.4)
            val worldUp = Vec3(sin(roll), cos(roll), 0.0)
            val right = cross(forward, worldUp).unit()
            val up = cross(right, forward).unit()

            // Optical camera frame: +X = right, +Y = -up (down), +Z = forward.
            val opticalQuat = rotationToQuaternionXyzw(right, up * -1.0, forward)
            val angularSpeed = prevTickRot?.let { prev ->
                val d = abs(opticalQuat.indices.sumOf { opticalQuat[it] * prev[it] }).coerceAtMost(1.0)
                2.0 * acos(d) * 30.0
            } ?: 0.45
            prevTickRot = opticalQuat

            val dotElig = abs(opticalQuat.indices.sumOf { opticalQuat[it] * lastEligibleRot[it] }).coerceAtMost(1.0)
            val angleElig = Math.toDegrees(2.0 * acos(dotElig))
            if (timeUs - lastEligibleTime >= 150_000 &&
                ((eye - lastEligibleEye).length() >= 0.018 || angleElig >= 5.0)
            ) {
                eligible++
                lastEligibleTime = timeUs
                lastEligibleEye = eye
                lastEligibleRot = opticalQuat
            }

            val metrics = FrameSelector.measure(lumaPlane, 64, 48)
            val motion = SensorTelemetry(angularSpeedRadS = angularSpeed, lux = 420.0, pressurePa = 101325.0)
            val decision = selector.evaluate(
                timeUs, metrics, motion, rgbK.fx, 0.010, eye, Vec3.ZERO, opticalQuat, hasDepth = true
            )
            if (!decision.accepted) continue
            accepted++
            selector.accepted(timeUs, eye, opticalQuat)

            // ARCore column-major anchorFromCamera: col0=right, col1=up, col2=-forward, col3=eye.
            val arMatrix = floatArrayOf(
                right.x.toFloat(), right.y.toFloat(), right.z.toFloat(), 0f,
                up.x.toFloat(), up.y.toFloat(), up.z.toFloat(), 0f,
                (-forward.x).toFloat(), (-forward.y).toFloat(), (-forward.z).toFloat(), 0f,
                eye.x.toFloat(), eye.y.toFloat(), eye.z.toFloat(), 1f
            )

            // 1) Ray-trace true 3D scene depth.
            for (v in 0 until dh) {
                val py = -(v - depthK.cy) / depthK.fy
                for (u in 0 until dw) {
                    val px = (u - depthK.cx) / depthK.fx
                    val unnorm = right * px + up * py + forward
                    val dir = unnorm.unit()
                    val cosForward = dir.dot(forward)
                    var bestT = Double.POSITIVE_INFINITY
                    var hitTarget = false
                    for (prim in scene) {
                        val hit = prim.intersect(eye, dir)
                        if (hit != null && hit < bestT) {
                            bestT = hit
                            hitTarget = prim.isTarget
                        }
                    }
                    val idx = v * dw + u
                    isTargetHit[idx] = hitTarget
                    trueDepthMm[idx] = if (bestT.isFinite()) (bestT * cosForward * 1000.0).roundToInt().coerceIn(1, 65534) else 0
                }
            }

            // 2) Apply realistic sensor imperfections: silhouette flying pixels, ±2.5 mm Gaussian noise, 4% dropouts.
            val d16 = ByteArray(dw * dh * 2)
            val c8 = ByteArray(dw * dh)
            for (v in 0 until dh) {
                for (u in 0 until dw) {
                    val idx = v * dw + u
                    val baseMm = trueDepthMm[idx]
                    if (baseMm == 0 || rng.nextDouble() < 0.04) {
                        // 4% sensor dropout
                        c8[idx] = 0
                        continue
                    }
                    var farNeighborMm = -1
                    if (u > 0 && abs(trueDepthMm[idx - 1] - baseMm) > 150) farNeighborMm = trueDepthMm[idx - 1]
                    else if (u + 1 < dw && abs(trueDepthMm[idx + 1] - baseMm) > 150) farNeighborMm = trueDepthMm[idx + 1]
                    else if (v > 0 && abs(trueDepthMm[idx - dw] - baseMm) > 150) farNeighborMm = trueDepthMm[idx - dw]
                    else if (v + 1 < dh && abs(trueDepthMm[idx + dw] - baseMm) > 150) farNeighborMm = trueDepthMm[idx + dw]

                    val noisyMm = if (farNeighborMm > 0 && rng.nextDouble() < 0.55) {
                        injectedFlyingPixels++
                        val mix = 0.25 + rng.nextDouble() * 0.50
                        (baseMm * mix + farNeighborMm * (1.0 - mix)).roundToInt().coerceIn(1, 65534)
                    } else {
                        (baseMm + rng.nextGaussian() * 2.5).roundToInt().coerceIn(1, 65534)
                    }
                    d16[2 * idx] = (noisyMm and 255).toByte()
                    d16[2 * idx + 1] = ((noisyMm ushr 8) and 255).toByte()
                    c8[idx] = (192 + rng.nextInt(64)).toByte()
                }
            }

            val valid = cloud.integrate(
                d16, c8, depthK, arMatrix, table = deskPlane,
                roiCenter = Vec3.ZERO, roiRadiusM = roiRadiusM
            )
            totalDepthPixels += c8.size
            validDepthPixels += valid
            if (accepted % 3 == 1) {
                controlCloud.integrate(d16, c8, depthK, arMatrix, table = deskPlane, roiRadiusM = null)
                controlFrames++
            }

            val stem = "f" + keyframes.size.toString().padStart(6, '0')
            File(stage, "$stem.jpg").writeBytes(sampleJpeg)
            File(stage, "$stem.d16").writeBytes(d16)
            File(stage, "$stem.c8").writeBytes(c8)
            keyframes.add(Keyframe(stem, timeUs, rgbK, OpticalPose(eye, opticalQuat), motion, depthK, timeUs))

            val objCenter = cloud.extents()?.let { (it.first + it.second) * 0.5 } ?: Vec3.ZERO
            tracker.record(eye - objCenter)
            val status = tracker.status(cloud.confirmedRatio)
            assertTrue("$name progress must be monotonic: was $progress, now ${status.percent}", status.percent >= progress)
            progress = status.percent
        }

        val acceptRate = accepted.toDouble() / eligible
        assertTrue("$name expected >90% novel views accepted, got ${(acceptRate * 100)} ($accepted/$eligible)",
            acceptRate > 0.90)
        assertEquals("$name must reach 100% monotonic coverage", 100, progress)
        assertTrue("$name must inject and reject flying silhouette pixels",
            injectedFlyingPixels > 500 && cloud.flyingPixelsRejected > injectedFlyingPixels / 2)
        assertTrue("$name must reject 2.5 m room wall and desk clutter pixels via ROI",
            cloud.roiPixelsRejected > 100_000)

        // Prove the uncropped control cloud truly captures the 2.5 m room walls (> 2,500 mm span).
        val controlPacked = controlCloud.pack(FloatBuffer.allocate(controlCloud.size * 7))
        var cMinX = Float.POSITIVE_INFINITY; var cMaxX = Float.NEGATIVE_INFINITY
        var cMinY = Float.POSITIVE_INFINITY; var cMaxY = Float.NEGATIVE_INFINITY
        var cMinZ = Float.POSITIVE_INFINITY; var cMaxZ = Float.NEGATIVE_INFINITY
        for (i in 0 until controlPacked.limit() step 7) {
            val px = controlPacked.get(i); val py = controlPacked.get(i + 1); val pz = controlPacked.get(i + 2)
            cMinX = min(cMinX, px); cMaxX = max(cMaxX, px)
            cMinY = min(cMinY, py); cMaxY = max(cMaxY, py)
            cMinZ = min(cMinZ, pz); cMaxZ = max(cMaxZ, pz)
        }
        val controlRawSpanMm = Vec3((cMaxX - cMinX) * 1000.0, (cMaxY - cMinY) * 1000.0, (cMaxZ - cMinZ) * 1000.0)
        val controlDims = requireNotNull(controlCloud.dimensionsMm)
        assertTrue("$name control cloud without ROI must span room walls (>2500 mm), got raw=$controlRawSpanMm robust=$controlDims",
            max(controlRawSpanMm.x, max(controlRawSpanMm.y, controlRawSpanMm.z)) > 2500.0)

        // Assert reconstructed foreground object bounds tightly match ground truth (NEVER 2,500 mm!).
        val (lo, hi) = requireNotNull(cloud.extents())
        val dims = requireNotNull(cloud.dimensionsMm)
        val heightAboveDeskMm = hi.y * 1000.0
        assertTrue("$name max dimension must never inflate to room walls: $dims",
            max(dims.x, max(dims.y, dims.z)) < max(expectedMm.x, max(expectedMm.y, expectedMm.z)) + 30.0)
        assertEquals("$name X width mm ($dims vs $expectedMm)", expectedMm.x, dims.x, 12.0)
        assertEquals("$name Z length mm ($dims vs $expectedMm)", expectedMm.z, dims.z, 12.0)
        assertEquals("$name top height above desk mm ($heightAboveDeskMm vs ${expectedMm.y})",
            expectedMm.y, heightAboveDeskMm, 5.0)
        assertTrue("$name reconstructed Y span ($dims) must be realistic (<= ${expectedMm.y + 8.0} mm)",
            dims.y in 1.0..(expectedMm.y + 8.0))

        // Verify binary STL preview: valid format, outward winding, all vertices inside ROI.
        val stlName = "f999999.stl"
        val stlFile = File(stage, stlName)
        cloud.writePreviewStl(stlFile)
        val stlBytes = stlFile.readBytes()
        val stlBuf = ByteBuffer.wrap(stlBytes).order(ByteOrder.LITTLE_ENDIAN)
        stlBuf.position(80)
        val triCount = stlBuf.int
        assertTrue("$name STL must have >100 triangles, got $triCount", triCount > 100)
        assertEquals(84 + triCount * 50, stlBytes.size)
        fun readVec() = Vec3(stlBuf.float.toDouble(), stlBuf.float.toDouble(), stlBuf.float.toDouble())
        repeat(triCount) {
            val n = readVec()
            val v0 = readVec()
            val v1 = readVec()
            val v2 = readVec()
            assertEquals(0, stlBuf.short.toInt())
            assertTrue(n.dot(cross(v1 - v0, v2 - v0)) > 0.0)
            for (v in listOf(v0, v1, v2)) {
                assertTrue("STL vertex $v must stay inside ROI", v.length() <= roiRadiusM + VoxelCloud.STEP * 2.0)
            }
        }

        // Write and strictly validate scan-v1.schema.json ZIP bundle + SHA-256.
        val margin = Vec3(VoxelCloud.STEP, VoxelCloud.STEP, VoxelCloud.STEP)
        val bounds = Bounds(lo - margin, hi + margin)
        val simInfo = ScanInfo(
            "Pixel 9 Pro Sim", "15", setOf("rgb", "arcore_raw_depth", "imu", "barometer"),
            ScanMode.OBJECT, BuildGoal.CLONE_MESH, "Cluttered-room simulation: $name"
        )
        val cov = tracker.export(validDepthPixels.toDouble() / totalDepthPixels, 1.0)
        val manifest = ScanManifest(simInfo, bounds, Vec3.DOWN, cov, keyframes, stlName)
        val zipFile = File(temp.root, "${simInfo.captureId}.zip")
        val saved = BundleWriter.write(manifest, stage, zipFile)
        assertEquals(saved, BundleWriter.inspect(zipFile))
        assertEquals(sha(zipFile.readBytes()), saved.sha256)

        ZipFile(zipFile).use { zip ->
            val json = BundleWriter.readManifest(zipFile)
            val expectedTopKeys = setOf(
                "schemaVersion", "captureId", "capturedAt", "device", "sensors", "mode", "buildGoal",
                "prompt", "world", "gravity", "bounds", "caliper", "coverage", "keyframes", "meshes", "files"
            )
            assertEquals(expectedTopKeys, json.keys().asSequence().toSet())
            assertEquals(1, json.getInt("schemaVersion"))
            assertTrue(json.getString("captureId").matches(Regex("^[a-f0-9]{32}$")))
            assertEquals("right_handed_m", json.getString("world"))
            assertEquals("object", json.getString("mode"))
            assertEquals("clone_mesh", json.getString("buildGoal"))
            assertTrue(json.isNull("caliper"))
            val bJson = json.getJSONObject("bounds")
            val bMin = bJson.getJSONArray("min")
            val bMax = bJson.getJSONArray("max")
            for (axis in 0..2) {
                val spanMm = (bMax.getDouble(axis) - bMin.getDouble(axis)) * 1000.0
                assertTrue("Exported scan.json bounds span on axis $axis must be tight: $spanMm mm",
                    spanMm in 5.0..250.0)
            }
            val kfJson = json.getJSONArray("keyframes")
            assertEquals(keyframes.size, kfJson.length())
            val meshesJson = json.getJSONArray("meshes")
            assertEquals(1, meshesJson.length())
            assertEquals(stlName, meshesJson.getJSONObject(0).getString("path"))
            assertEquals(1.0, meshesJson.getJSONObject(0).getDouble("metersPerUnit"), 0.0)
            val filesJson = json.getJSONArray("files")
            assertEquals(keyframes.size * 3 + 1, filesJson.length())
            assertEquals(filesJson.length() + 1, zip.size())
            for (i in 0 until filesJson.length()) {
                val entryObj = filesJson.getJSONObject(i)
                val path = entryObj.getString("path")
                val entryBytes = zip.getInputStream(zip.getEntry(path)).use { it.readBytes() }
                assertEquals(entryBytes.size, entryObj.getInt("bytes"))
                assertEquals(sha(entryBytes), entryObj.getString("sha256"))
            }
        }

        println(
            "SIM[$name]: dims=${"%.2f".format(dims.x)}x${"%.2f".format(dims.z)}x${"%.2f".format(dims.y)}mm " +
            "(topY=${"%.2f".format(heightAboveDeskMm)}mm vs truth ${"%.2f".format(expectedMm.x)}x${"%.2f".format(expectedMm.z)}x${"%.2f".format(expectedMm.y)}mm), " +
            "controlNoRoiRawMax=${"%.1f".format(max(controlRawSpanMm.x, max(controlRawSpanMm.y, controlRawSpanMm.z)))}mm " +
            "(robust=${"%.1f".format(max(controlDims.x, max(controlDims.y, controlDims.z)))}mm), " +
            "voxels=${cloud.size}, confirmed=${"%.1f".format(cloud.confirmedRatio * 100)}%, " +
            "flyingInjected=$injectedFlyingPixels, flyingRejected=${cloud.flyingPixelsRejected}, " +
            "roiRejected=${cloud.roiPixelsRejected}, tableRejected=${cloud.tablePixelsRejected}, " +
            "views=$accepted/$eligible (${"%.1f".format(acceptRate * 100)}%), " +
            "stlTris=$triCount, zipBytes=${saved.bytes}, zipSha256=${saved.sha256}"
        )
    }

    @Test fun clutteredRoomSimulationIphone16ProMax() {
        val iphone = listOf(
            SimBox(Vec3(-0.03879, 0.0, -0.081515), Vec3(0.03879, 0.00825, 0.081515), isTarget = true)
        )
        runClutteredRoomSimulation("iPhone-16-Pro-Max", iphone, Vec3(77.58, 8.25, 163.03), seed = 20260416L)
    }

    @Test fun clutteredRoomSimulationFlangedIntakeDuct() {
        val duct = listOf(
            SimBox(Vec3(-0.070, 0.0, -0.045), Vec3(0.070, 0.014, 0.045), isTarget = true),
            SimBox(Vec3(-0.044, 0.014, -0.032), Vec3(0.044, 0.052, 0.032), isTarget = true),
            SimCylinder(0.0, 0.0, 0.052, 0.075, 0.028, isTarget = true)
        )
        runClutteredRoomSimulation("Flanged-Intake-Duct", duct, Vec3(140.0, 75.0, 90.0), seed = 20260417L)
    }

    @Test fun v1ZipHasExactlyItsDeclaredAssets() {
        val stage = temp.newFolder()
        val cloud = VoxelCloud()
        cloud.integrate(depth,confidence,k,identity)
        cloud.writePreviewStl(File(stage,"f000000.stl"))
        // A real 2x1 JPEG, independent of Android graphics and desktop AWT.
        File(stage,"f000001.jpg").writeBytes(Base64.getDecoder().decode(
            "/9j/4AAQSkZJRgABAQEAYABgAAD/2wBDAAMCAgMCAgMDAwMEAwMEBQgFBQQEBQoHBwYIDAoMDAsKCwsNDhIQDQ4RDg" +
            "sLEBYQERMUFRUVDA8XGBYUGBIUFRT/2wBDAQMEBAUEBQkFBQkUDQsNFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQU" +
            "FBQUFBQUFBQUFBQUFBQUFBQUFBQUFBT/wAARCAABAAIDASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAw" +
            "QFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkK" +
            "FhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmq" +
            "KjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEB" +
            "AQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRob" +
            "HBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOE" +
            "hYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+P" +
            "n6/9oADAMBAAIRAxEAPwD8qqKKKAP/2Q=="))
        File(stage,"f000001.d16").writeBytes(depth)
        File(stage,"f000001.c8").writeBytes(confidence)
        val frame = Keyframe("f000001",10,k,OpticalPose.IDENTITY,SensorTelemetry(.1,pressurePa=101325.0),k,5)
        val manifest = ScanManifest(info,box,Vec3.DOWN,CoverageTracker().export(.5,1.0),listOf(frame),"f000000.stl")
        val file = File(temp.root,info.captureId + ".zip")
        val saved = BundleWriter.write(manifest,stage,file)
        assertEquals(saved, BundleWriter.inspect(file))
        assertEquals(sha(file.readBytes()),saved.sha256)
        ZipFile(file).use { zip ->
            val json = BundleWriter.readManifest(file)
            assertEquals(1,json.getInt("schemaVersion"))
            assertEquals("right_handed_m",json.getString("world"))
            assertTrue(json.isNull("caliper"))
            assertFalse(json.has("fit"))
            assertEquals(72,json.getJSONObject("coverage").getJSONArray("hits").length())
            val d = json.getJSONArray("keyframes").getJSONObject(0).getJSONObject("depth")
            assertEquals("u16le_z",d.getString("encoding"))
            assertEquals("u8_255",d.getJSONObject("confidence").getString("encoding"))
            val files = json.getJSONArray("files")
            assertEquals(4,files.length())
            assertEquals(5,zip.size())
            for (i in 0 until files.length()) {
                val asset = files.getJSONObject(i)
                val bytes = zip.getInputStream(zip.getEntry(asset.getString("path"))).use { it.readBytes() }
                assertEquals(bytes.size,asset.getInt("bytes"))
                assertEquals(sha(bytes),asset.getString("sha256"))
            }
        }
        val around = manifest.copy(info=info.copy(buildGoal=BuildGoal.BUILD_AROUND),
            fit=Fit(listOf(box),.3,.2),caliper=CaliperCalibration(Vec3.ZERO,Vec3(.05,0.0,0.0),50.0))
        val second = BundleWriter.write(around,stage,File(temp.root,"around.zip"))
        assertTrue(BundleWriter.readManifest(second.bundle).has("fit"))
        System.getenv("PLINTH_SCAN_TEST_EXPORT")?.let {
            file.copyTo(File(it,"android-test.zip"),overwrite=true)
            second.bundle.copyTo(File(it,"around-test.zip"),overwrite=true)
        }
        assertThrows(IllegalArgumentException::class.java) { manifest.copy(preview=null,keyframes=listOf(frame.copy(depth=null))) }
        assertThrows(IllegalArgumentException::class.java) { manifest.copy(info=around.info) }
        File(stage,"f000001.d16").writeBytes(depth.copyOf(2))
        val invalid = File(temp.root,"invalid.zip")
        assertThrows(IllegalArgumentException::class.java) { BundleWriter.write(manifest,stage,invalid) }
        assertFalse(invalid.exists())
    }

    private fun sha(bytes: ByteArray) = java.util.HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(bytes))

    @Test fun inviteRequiresHttpsAndFragmentOnly() {
        val secret = "x".repeat(43)
        ScanTransport.share("https://scan.example/upload#scan=$secret")
        for (link in listOf("http://scan.example/#scan=$secret", "https://scan.example/?scan=$secret",
            "https://user@scan.example/#scan=$secret", "https://scan.example/#scan=short")) {
            assertThrows(IllegalArgumentException::class.java) { ScanTransport.share(link) }
        }
    }

    @Test fun resumeAfterAmbiguousCommitAndReplaySse() = runBlocking {
        val file = temp.newFile()
        file.writeBytes(ByteArray(ScanTransport.CHUNK+19) { it.toByte() })
        val scan = SavedScan(info.captureId,file,Instant.now(),file.length(),BundleWriter.digest(file))
        val id = "a".repeat(32)
        var offset = 0L
        var uploads = 0
        var streams = 0
        var analyses = 0
        val server = ServerSocket().apply { bind(InetSocketAddress("127.0.0.1",0)) }
        val worker = thread(isDaemon = true) {
            while (streams < 2 && !server.isClosed) server.accept().use { e ->
                val input = DataInputStream(e.getInputStream().buffered())
                fun line(): String = buildString {
                    while (true) {
                        val c = input.readUnsignedByte().toChar()
                        if (c == '\n') break
                        if (c != '\r') append(c)
                    }
                }
                val path = line().substringAfter("/api/scans/").substringBefore(' ')
                val headers = mutableMapOf<String,String>()
                while (true) {
                    val line = line()
                    if (line.isEmpty()) break
                    headers[line.substringBefore(':').lowercase()] = line.substringAfter(':').trim()
                }
                val bytes = ByteArray(headers["content-length"]?.toInt() ?: 0)
                input.readFully(bytes)
                fun reply(code: Int, s: String) {
                    val response = s.toByteArray()
                    val header = "HTTP/1.1 $code Test\r\nContent-Length: ${response.size}\r\nConnection: close\r\n\r\n"
                    e.getOutputStream().write(header.toByteArray() + response)
                }
                val auth = if (path == "session") "Bearer paired" else "Bearer scoped"
                if (headers["authorization"] != auth) reply(403,"{}")
                else when (path) {
                    "session" -> reply(201,"""{"id":"$id","chunkBytes":8388608,"sessionToken":"scoped","capabilities":{"coach":true}}""")
                    id -> reply(200,"""{"nextOffset":$offset}""")
                    "$id/analyze" -> {
                        analyses++
                        val body = bytes.toString(Charsets.ISO_8859_1)
                        if ("name=\"telemetry\"" !in body || "name=\"snapshot\"" !in body ||
                            headers["content-type"]?.startsWith("multipart/form-data; boundary=") != true) reply(400,"{}")
                        else reply(200, """{"quality":85,"completeness":24,"missingAngles":[],"warnings":["glare"],"coachingTip":"Slow down","readyToFinish":false}""")
                    }
                    "$id/upload" -> {
                        val range = "bytes $offset-${offset+bytes.size-1}/${scan.bytes}"
                        if (headers["content-range"] != range ||
                            headers["x-chunk-sha256"] != sha(bytes) ||
                            headers["x-bundle-sha256"] != scan.sha256) reply(400,"{}")
                        else {
                            uploads++
                            offset += bytes.size
                            if (uploads == 1) reply(503,"{}") else reply(202,"""{"designId":"ok"}""")
                        }
                    }
                    "$id/events" -> {
                        streams++
                        val event = if (streams == 1) "audit" else "done"
                        val data = """{"seq":$streams,"phase":"$event","runId":"run","percent":${streams*50}}"""
                        if (streams > 1 && headers["last-event-id"] != "1") reply(400,"{}")
                        else reply(200,": heartbeat\r\n\r\nid: $streams\r\nevent: $event\r\ndata: $data\r\n\r\n")
                    }
                    else -> reply(404,"{}")
                }
            }
        }
        try {
            val client = ScanTransport.paired(Home("http://127.0.0.1:${server.localPort}","paired"))
            val session = client.createSession(info.sessionJson(),allowCoach=true)
            val data = JSONObject().put("seq",1)
            val photo = byteArrayOf(-1,-40,-1,-39)
            assertEquals("Slow down",client.requestCoach(session,data,photo)?.coachingTip)
            assertNull(client.requestCoach(session,data,photo))
            assertEquals(1,analyses)
            val progress = mutableListOf<Int>()
            val receipt = client.uploadBundle(session,scan) { progress.add(it.percent) }
            assertEquals("ok",receipt.getString("designId"))
            assertEquals(2,uploads)
            assertEquals(scan.bytes,offset)
            assertEquals(listOf(0,99,100),progress)
            val events = mutableListOf<String>()
            client.streamServerProgress(session) { events.add(it.event) }
            assertEquals(listOf("audit","done"),events)
        } finally {
            server.close()
            worker.join(2000)
        }
    }
}
