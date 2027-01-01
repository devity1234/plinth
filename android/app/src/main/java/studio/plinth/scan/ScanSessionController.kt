package studio.plinth.scan

import android.Manifest
import android.app.ActivityManager
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.opengl.GLSurfaceView
import android.os.Build
import androidx.activity.ComponentActivity
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import com.google.ar.core.Pose
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.FloatBuffer
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.max

data class ScanState(
    val capability: CaptureCapability = CaptureCapability.UNAVAILABLE,
    val needsPermission: Boolean = false, val installing: Boolean = false, val capturing: Boolean = false,
    val inspecting: Boolean = false, val tracking: Boolean = false, val telemetry: SensorTelemetry = SensorTelemetry(),
    val coverage: CoverageTracker.Status = CoverageTracker().status(0.0),
    val keyframes: Int = 0, val voxelCount: Int = 0, val dimensionsMm: Vec3? = null,
    val sharpness: Double? = null, val clippedFraction: Double? = null, val hint: String = "",
    val coach: CoachFeedback? = null, val picks: List<Vec3> = emptyList(),
    val calibration: Calibration.Lock? = null, val pendingCalibration: Calibration.Lock? = null,
    val references: List<File> = emptyList(), val saved: List<SavedScan> = emptyList(),
    val saving: Boolean = false, val finished: SavedScan? = null, val connected: Boolean = false,
    val upload: UploadProgress? = null, val server: ServerProgress? = null, val error: String? = null,
    /** Azimuth and elevation of the camera around the object, in degrees. */
    val heading: Pair<Double, Double>? = null,
    val flipped: Boolean = false, val aligning: Boolean = false
) {
    val measuredMm get() = if (picks.size == 2) (picks[1]-picks[0]).length()*1000*(calibration?.scale ?: 1.0) else null
    val scaledDimensionsMm get() = dimensionsMm?.times(calibration?.scale ?: 1.0)
}

/**
 * One physical scan per controller. Call resume after permission and on foreground entry,
 * pause before leaving the foreground, and close on destruction. Public controls run on main.
 * The UI chooses the visible preview from state.capability and owns the permission dialog.
 */
@androidx.annotation.OptIn(androidx.camera.camera2.interop.ExperimentalCamera2Interop::class)
class ScanSessionController(
    private val activity: ComponentActivity, private val surface: GLSurfaceView, private val preview: PreviewView,
    val mode: ScanMode = ScanMode.OBJECT, val goal: BuildGoal = BuildGoal.CLONE_MESH, val prompt: String = "",
    val crop: Bounds? = null,
    val roiRadiusM: Double? = if (crop == null) VoxelCloud.defaultRoiRadiusM(mode) else null
) : AutoCloseable {
    private val mutable = MutableStateFlow(ScanState())
    val state = mutable.asStateFlow()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val processing = Dispatchers.IO.limitedParallelism(1)
    private val sensors = SensorRecorder(activity)
    private val cloud = VoxelCloud()
    private val selector = FrameSelector()
    private val tracker = CoverageTracker()
    private val frames = mutableListOf<Keyframe>()
    private val savedDir = File(activity.filesDir, "scans")
    private lateinit var info: ScanInfo
    private val staging get() = File(activity.filesDir, "scan-capture/" + info.captureId)
    private val observed = AtomicLong()
    private val tracked = AtomicLong()
    private var validDepth = 0L
    private var pixels = 0L
    private var usedBytes = 0L
    private var center = crop?.center ?: Vec3.ZERO
    private var flipped = false
    private var resumed = false
    private var generation = 0
    private var askedInstall = false
    private var attached = false
    private var running = false
    private var originLost = false
    private var ar: ArCaptureSource? = null
    private var photo: PhotoCaptureSource? = null
    private var takingPhoto = false
    private var lastPhotoNs: Long? = null
    private var photoReady = false
    @Volatile private var metered = false
    private var transport: ScanTransport? = null
    private var remote: ScanTransport.Session? = null
    private var remoteId: String? = null
    private var transfer: Job? = null
    private var coaching: Job? = null
    private var lastCoach: Long? = null
    private var closed = false
    private val renderer by lazy {
        ScanRenderer({ picks -> mutable.update { it.copy(picks = picks) } },
            { scope.launch { cameraFailure() } }).apply {
            when {
                crop != null -> setScanZone(crop)
                roiRadiusM != null -> setScanZone(Vec3.ZERO, roiRadiusM)
            }
        }
    }

    init {
        require(prompt.length <= 8192)
        require(roiRadiusM == null || (roiRadiusM.isFinite() && roiRadiusM > 0.0))
        scope.launch(Dispatchers.IO) {
            val saved = savedDir.listFiles().orEmpty().filter { it.extension == "zip" }
                .mapNotNull { runCatching { BundleWriter.inspect(it) }.getOrNull() }
            mutable.update { s -> s.copy(saved = (s.saved + saved).distinctBy { it.captureId }.sortedByDescending { it.capturedAt }) }
        }
    }

    fun resume() {
        if (resumed || originLost) return
        if (ContextCompat.checkSelfPermission(activity, Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            mutable.update { it.copy(needsPermission = true) }
            return
        }
        resumed = true
        val ticket = ++generation
        mutable.update { it.copy(needsPermission = false, installing = false) }
        sensors.start()
        when {
            ar != null -> activateAr()
            photo != null -> Unit // CameraX follows the Activity lifecycle.
            (activity.getSystemService(ActivityManager::class.java)?.deviceConfigurationInfo?.reqGlEsVersion ?: 0) < 0x30000 ->
                fallback()
            else -> try {
                ArCaptureSource.checkAvailability(activity) { availability ->
                    if (!resumed || ticket != generation) return@checkAvailability
                    if (!availability.isSupported) fallback() else try {
                        if (!ArCaptureSource.installed(activity, !askedInstall)) {
                            askedInstall = true
                            mutable.update { it.copy(installing = true) }
                        } else {
                            ar = ArCaptureSource.create(activity, ::tracking, ::receive)
                            activateAr()
                        }
                    } catch (_: Exception) { cameraFailure() }
                }
            } catch (_: Exception) { fallback() }
        }
    }

    private fun configure(capability: CaptureCapability) {
        if (!::info.isInitialized || info.sensors.contains("arcore_raw_depth") != (capability == CaptureCapability.ARCORE_DEPTH)) {
            val tags = sensors.sensors + "rgb" + if (capability == CaptureCapability.ARCORE_DEPTH)
                setOf("arcore_raw_depth") else emptySet()
            info = ScanInfo(Build.MODEL.take(128), Build.VERSION.RELEASE.take(64), tags, mode, goal, prompt)
        }
        mutable.update { it.copy(capability = capability) }
    }

    @Suppress("DEPRECATION")
    fun updateRotation() { renderer.rotation = activity.windowManager.defaultDisplay.rotation }

    private fun activateAr() {
        val source = ar ?: return
        try {
            source.resume()
            running = true
            configure(source.capability)
            renderer.source = source
            updateRotation()
            if (!attached) {
                renderer.attach(surface)
                attached = true
            }
            surface.onResume()
        } catch (_: Exception) { cameraFailure() }
    }

    private fun stopAr() {
        if (attached && running) surface.onPause()
        if (running) ar?.pause()
        running = false
    }

    private fun cameraFailure() {
        stopAr()
        if (attached) renderer.source = null
        ar?.close()
        ar = null
        if (state.value.keyframes > 0) {
            originLost = true
            mutable.update { it.copy(capturing = false, tracking = false,
                error = "Camera tracking stopped. Save this scan before starting another.") }
        } else if (resumed) fallback()
    }

    private fun fallback() {
        if (photo != null) return
        val source = PhotoCaptureSource(activity, activity, preview)
        photo = source
        configure(CaptureCapability.CAMERAX_FALLBACK)
        source.start({ metrics, focal, exposure ->
            val motion = sensors.snapshot()
            val decision = selector.evaluate(System.nanoTime()/1000, metrics, motion, focal ?: 0.0, exposure)
            metered = decision.accepted
            mutable.update { it.copy(telemetry = motion, sharpness = metrics.sharpness, clippedFraction = metrics.clipped,
                hint = decision.hint.ifEmpty { "Ready for a reference photo" }) }
        }) { failure ->
            if (failure != null) {
                source.close()
                photo = null
                mutable.update { it.copy(capability = CaptureCapability.UNAVAILABLE, error = "Rear camera unavailable") }
            } else photoReady = true
        }
    }

    fun pause() {
        resumed = false
        generation++
        stopAr()
        sensors.close()
    }

    fun capture(enabled: Boolean) {
        if (!::info.isInitialized || state.value.saving || state.value.finished != null) return
        if (enabled && state.value.aligning) return
        if (enabled && photo != null) {
            takePhoto()
            return
        }
        val source = ar ?: return
        if (enabled) renderer.orbit = false
        source.capturing = enabled
        mutable.update { it.copy(capturing = enabled, inspecting = renderer.orbit, error = null) }
    }

    private fun takePhoto() {
        val source = photo ?: return
        if (!photoReady || takingPhoto || !metered || !resumed) return
        val now = System.nanoTime()
        if (lastPhotoNs?.let { now - it < 200_000_000L } == true) return
        lastPhotoNs = now
        takingPhoto = true
        staging.mkdirs()
        val target = File(staging, stem(state.value.references.size) + ".jpg")
        source.capture(target) { failure ->
            takingPhoto = false
            if (failure == null) mutable.update { it.copy(references = it.references + target,
                keyframes = it.keyframes+1, hint = "Saved a reference photo") }
            else mutable.update { it.copy(error = "Could not save this photo") }
        }
    }

    fun inspect(enabled: Boolean) {
        if (!attached) return
        if (enabled) capture(false)
        renderer.orbit = enabled
        mutable.update { it.copy(inspecting = enabled) }
    }
    fun confidenceColors(enabled: Boolean) { if (attached) renderer.confidenceColors = enabled }
    fun clipTable(enabled: Boolean) { ar?.clipTable = enabled }

    /** Caller must supply the verified rigid alignment from the original object frame to the new anchor frame. */
    fun beginUnderside(translation: Vec3, xyzw: List<Double>) {
        val source = requireNotNull(ar)
        check(!state.value.capturing && !source.pending && !flipped && state.value.voxelCount > 0)
        val transform = OpticalPose(translation, xyzw)
        source.registeredOrigin = Pose(floatArrayOf(translation.x.toFloat(),translation.y.toFloat(),translation.z.toFloat()),
            transform.xyzw.map { it.toFloat() }.toFloatArray())
        flipped = true
        mutable.update { it.copy(coverage = tracker.status(cloud.confirmedRatio, true), flipped = true, aligning = false) }
    }

    /**
     * Draws what was scanned at a proposed underside alignment, so the person can check that it sits
     * on the flipped part before [beginUnderside] commits it. Pass null to go back.
     */
    fun previewUnderside(alignment: OpticalPose?) {
        val source = ar ?: return
        if (flipped || state.value.capturing) return
        source.registeredOrigin = alignment?.let { a ->
            Pose(floatArrayOf(a.translation.x.toFloat(), a.translation.y.toFloat(), a.translation.z.toFloat()),
                a.xyzw.map { it.toFloat() }.toFloatArray())
        } ?: Pose.IDENTITY
        mutable.update { it.copy(aligning = alignment != null) }
    }

    /** False while the last frame is still being fused. */
    val idle get() = ar?.pending != true

    /** The middle of what was scanned, in the object's frame. */
    val objectCenter get() = center

    val captureId get() = if (::info.isInitialized) info.captureId else null

    fun overlay(enabled: Boolean) { if (attached) renderer.showOverlay = enabled }

    /** A copy of the fused points, seven floats each, with their extents. Null before any depth arrived. */
    suspend fun points(): Pair<FloatBuffer, Pair<Vec3, Vec3>>? = withContext(processing) {
        cloud.extents()?.let { cloud.pack(FloatBuffer.allocate(cloud.size * 7)) to it }
    }

    /** Stops live coaching and gives the session back to the computer. */
    fun endCoaching() {
        val client = transport ?: return
        val session = remote
        transport = null
        remote = null
        remoteId = null
        coaching?.cancel()
        transfer?.cancel()
        mutable.update { it.copy(connected = false, coach = null) }
        // Outlives this controller: it is usually closed right after.
        if (session != null) CoroutineScope(Dispatchers.IO).launch { runCatching { client.cancel(session) } }
    }

    /** Closes and removes the unsaved capture files. A saved bundle stays. */
    fun discard() {
        val files = if (::info.isInitialized) staging else null
        capture(false)
        endCoaching()
        close()
        if (files != null) CoroutineScope(processing).launch { files.deleteRecursively() }
    }

    fun calibrate(references: List<CaliperCalibration>, confirm: Boolean = false) {
        val lock = Calibration.fit(references)
        require(lock.scale in .25..4.0)
        if (lock.needsConfirmation && !confirm) mutable.update { it.copy(pendingCalibration = lock) }
        else mutable.update { it.copy(calibration = lock, pendingCalibration = null) }
    }

    private fun tracking(ok: Boolean, eye: Vec3?) {
        observed.incrementAndGet()
        if (ok) tracked.incrementAndGet()
        val motion = sensors.snapshot()
        val heading = eye?.let { it - center }?.takeIf { it.length() > 0 }?.let(CoverageTracker::angles)
        mutable.update { it.copy(tracking = ok, telemetry = motion, heading = heading ?: it.heading,
            hint = if (!ok) "Reacquire tracking" else it.hint) }
    }

    private fun receive(sample: ArSample) {
        val motion = sensors.snapshot()
        scope.launch(processing) {
            try {
                process(sample, motion)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                ar?.capturing = false
                mutable.update { it.copy(capturing = false, error = "Capture stopped. Check available storage and camera data.") }
            }
        }.invokeOnCompletion { sample.release() }
    }

    private fun stem(index: Int) = "f" + index.toString().padStart(6, '0')
    private fun coverage(grid: CoverageTracker = tracker) = grid.export(
        if (pixels == 0L) null else validDepth.toDouble()/pixels,
        if (observed.get() == 0L) null else (tracked.get().toDouble()/observed.get()).coerceIn(0.0,1.0))

    private fun process(s: ArSample, motion: SensorTelemetry) {
        if (!state.value.capturing) return
        val k = s.rgb
        val metrics = FrameSelector.measure(java.nio.ByteBuffer.wrap(s.nv21), k.width, k.height)
        val eye = s.pose.translation
        val gate = selector.evaluate(s.timeUs, metrics, motion, max(k.fx,k.fy), s.exposureSec, eye, center,
            s.pose.xyzw, hasDepth = s.depth != null)
        mutable.update { it.copy(sharpness = metrics.sharpness, clippedFraction = metrics.clipped, hint = gate.hint) }
        if (!gate.accepted) return
        if (frames.size >= 2048 || usedBytes + s.nv21.size + s.d16.size + s.c8.size > 395L * 1024 * 1024) {
            ar?.capturing = false
            mutable.update { it.copy(capturing = false, hint = "Capture limit reached. Save this scan.") }
            return
        }
        val stem = stem(frames.size)
        staging.mkdirs()
        val jpg = File(staging, "$stem.jpg")
        if (s.depth != null) {
            val valid = cloud.integrate(
                s.d16, s.c8, s.depth, s.transform, s.table, crop, s.nv21, k,
                roiCenter = crop?.center ?: Vec3.ZERO, roiRadiusM = roiRadiusM
            )
            pixels += s.c8.size
            validDepth += valid
            if (valid == 0 || cloud.size == 0) {
                mutable.update { it.copy(hint = "Move closer to the target for depth") }
                return
            }
            File(staging, "$stem.d16").writeBytes(s.d16)
            File(staging, "$stem.c8").writeBytes(s.c8)
        }
        s.saveJpeg(jpg)
        usedBytes += jpg.length() + s.d16.size + s.c8.size
        val frame = Keyframe(stem, s.timeUs, k, s.pose, motion, s.depth, s.depthTimeUs)
        frames.add(frame)
        selector.accepted(s.timeUs, eye, s.pose.xyzw)
        val extent = cloud.extents()
        if (extent != null) {
            center = crop?.center ?: (extent.first + extent.second)*.5
            renderer.publish(cloud, extent)
        }
        tracker.record(eye-center, flipped)
        val status = tracker.status(cloud.confirmedRatio, flipped)
        mutable.update { old -> old.copy(keyframes = frames.size, voxelCount = cloud.size, coverage = status,
            dimensionsMm = extent?.let { (it.second-it.first)*1000.0 },
            references = if (s.depth == null) old.references + jpg else old.references,
            hint = if (cloud.size == VoxelCloud.LIMIT) "Preview voxel limit reached" else gate.hint) }
        val telemetry = JSONObject().put("seq", frames.size).put("timeUs", s.timeUs).put("tracking", "normal")
            .put("coverage", coverage().json()).motion(motion, Vec3.DOWN)
        scope.launch { coach(telemetry, jpg) }
    }

    /** Use includePreview=false for servers that prioritize an imported mesh over depth fusion. */
    fun save(fit: Fit? = null, includePreview: Boolean = true) {
        if (state.value.saving || state.value.finished != null) return
        if (state.value.voxelCount == 0) {
            mutable.update { it.copy(error = "V1 requires tracked depth or a mesh. Reference photos remain on this device.") }
            return
        }
        if ((goal == BuildGoal.BUILD_AROUND) != (fit != null)) {
            mutable.update { it.copy(error = "Supply fit regions and tolerances only for Build Around.") }
            return
        }
        if (state.value.pendingCalibration != null) {
            mutable.update { it.copy(error = "Confirm or replace the scale correction before saving.") }
            return
        }
        capture(false)
        mutable.update { it.copy(saving = true, error = null) }
        scope.launch(processing) {
            try {
                val (lo,hi) = requireNotNull(cloud.extents())
                val margin = Vec3(VoxelCloud.STEP, VoxelCloud.STEP, VoxelCloud.STEP)
                val bounds = crop ?: Bounds(lo-margin, hi+margin)
                val grid = CoverageTracker()
                frames.forEach { f -> f.pose?.let { grid.record(it.translation - bounds.center) } }
                val mesh = if (includePreview) "f999999.stl" else null
                if (mesh != null) cloud.writePreviewStl(File(staging, mesh))
                val manifest = ScanManifest(info, bounds, Vec3.DOWN, coverage(grid), frames.toList(), mesh,
                    state.value.calibration?.manifestReference, fit)
                val result = BundleWriter.write(manifest, staging, File(savedDir, info.captureId + ".zip"))
                mutable.update { it.copy(saving = false, finished = result, saved = listOf(result) + it.saved) }
                // Only remove the redundant private source files after atomic publication.
                staging.listFiles()?.forEach { it.delete() }
                staging.delete()
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) {
                mutable.update { it.copy(saving = false, error = "Could not save. Check storage, scale and fit regions.") }
            }
        }
    }

    /** Call only after the user chooses a destination and explicitly opts in to sharing snapshots. */
    fun connect(client: ScanTransport, allowCoach: Boolean = false, saved: SavedScan? = null) {
        if (transfer?.isActive == true) return
        if (saved == null && !::info.isInitialized) return
        remote = null
        remoteId = null
        transport = client
        mutable.update { it.copy(connected = false, error = null, coach = null, upload = null, server = null) }
        transfer = scope.launch {
            try {
                val json = if (saved == null) info.sessionJson() else withContext(Dispatchers.IO) {
                    BundleWriter.readManifest(saved.bundle)
                }
                remote = client.createSession(json, allowCoach)
                remoteId = json.getString("captureId")
                mutable.update { it.copy(connected = true) }
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) { mutable.update { it.copy(error = "Could not open a scan session") } }
        }
    }

    private fun coach(telemetry: JSONObject, file: File) {
        val client = transport ?: return
        val session = remote ?: return
        if (!session.coach || remoteId != info.captureId || coaching?.isActive == true) return
        val now = System.nanoTime()
        if (lastCoach?.let { now - it < 12_000_000_000L } == true) return
        lastCoach = now
        coaching = scope.launch {
            try {
                val jpeg = withContext(Dispatchers.IO) {
                    val image = requireNotNull(BitmapFactory.decodeFile(file.path))
                    val ratio = minOf(1.0, 768.0 / max(image.width,image.height))
                    val scaled = Bitmap.createScaledBitmap(image, max(1,(image.width*ratio).toInt()),
                        max(1,(image.height*ratio).toInt()), true)
                    val out = ByteArrayOutputStream()
                    try {
                        check(scaled.compress(Bitmap.CompressFormat.JPEG, 85, out))
                        out.toByteArray()
                    } finally {
                        if (scaled !== image) scaled.recycle()
                        image.recycle()
                    }
                }
                val result = client.requestCoach(session, telemetry, jpeg) ?: return@launch
                if (remote === session) mutable.update { it.copy(coach = result.copy(readyToFinish =
                    result.readyToFinish && it.coverage.overallPercent == 100 && it.tracking)) }
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) { /* Local motion, tracking and coverage guidance stays active. */ }
        }
    }

    fun upload(scan: SavedScan) {
        val client = transport ?: return
        val session = remote ?: return
        if (transfer?.isActive == true || scan.captureId != remoteId) return
        mutable.update { it.copy(error = null, upload = UploadProgress(0,scan.bytes)) }
        transfer = scope.launch {
            try {
                client.uploadBundle(session, scan) { p -> mutable.update { it.copy(upload = p) } }
                client.streamServerProgress(session) { p -> mutable.update { it.copy(server = p) } }
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) { mutable.update { it.copy(error = "Transfer interrupted. Retry to resume.") } }
        }
    }

    override fun close() {
        if (closed) return
        closed = true
        pause()
        scope.cancel()
        photo?.close()
        ar?.close()
        remote = null
        transport = null
    }
}
