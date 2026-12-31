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
