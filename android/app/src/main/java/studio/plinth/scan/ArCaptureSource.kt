package studio.plinth.scan

import android.app.Activity
import android.graphics.ImageFormat
import android.graphics.Rect
import android.graphics.YuvImage
import android.media.Image
import com.google.ar.core.*
import com.google.ar.core.exceptions.MetadataNotFoundException
import com.google.ar.core.exceptions.NotYetAvailableException
import java.io.File
import java.util.EnumSet
import java.util.concurrent.atomic.AtomicBoolean

/** The worker owns all three planes until it calls release. ARCore Image objects never leave the GL thread. */
internal class ArSample(
    val timeUs: Long, val pose: OpticalPose, val transform: FloatArray, val rgb: Intrinsics,
    val nv21: ByteArray, val exposureSec: Double?, val depth: Intrinsics?, val depthTimeUs: Long?,
    val d16: ByteArray, val c8: ByteArray, val table: VoxelCloud.Plane?, val release: () -> Unit
) {
    fun saveJpeg(file: File) {
        file.outputStream().buffered().use {
            check(YuvImage(nv21, ImageFormat.NV21, rgb.width, rgb.height, null)
                .compressToJpeg(Rect(0, 0, rgb.width, rgb.height), 94, it))
        }
    }
}

class ArCaptureSource internal constructor(
    private val session: Session, val capability: CaptureCapability,
    private val tracking: (Boolean, Vec3?) -> Unit, private val receive: (ArSample) -> Unit
) : AutoCloseable {
    companion object {
        private fun CameraIntrinsics.calibration(): Intrinsics {
            val size = imageDimensions
            val focal = focalLength
            val principal = principalPoint
            return Intrinsics(size[0], size[1], focal[0].toDouble(), focal[1].toDouble(),
                principal[0].toDouble(), principal[1].toDouble())
        }

        fun checkAvailability(activity: Activity, result: (ArCoreApk.Availability) -> Unit) {
            ArCoreApk.getInstance().checkAvailabilityAsync(activity) { availability ->
                activity.runOnUiThread { result(availability) }
            }
        }

        /** False means that the installation UI owns the foreground. Retry on resume with prompt=false. */
        fun installed(activity: Activity, prompt: Boolean) = ArCoreApk.getInstance().requestInstall(activity, prompt) ==
            ArCoreApk.InstallStatus.INSTALLED

        internal fun create(activity: Activity, tracking: (Boolean, Vec3?) -> Unit, receive: (ArSample) -> Unit): ArCaptureSource {
            val session = Session(activity)
            try {
                val filter = CameraConfigFilter(session).setFacingDirection(CameraConfig.FacingDirection.BACK)
                    .setDepthSensorUsage(EnumSet.of(CameraConfig.DepthSensorUsage.REQUIRE_AND_USE))
                session.getSupportedCameraConfigs(filter).firstOrNull()?.let { session.cameraConfig = it }
                val mode = listOf(Config.DepthMode.AUTOMATIC, Config.DepthMode.RAW_DEPTH_ONLY)
                    .firstOrNull { session.isDepthModeSupported(it) } ?: Config.DepthMode.DISABLED
                session.configure(Config(session).apply {
                    depthMode = mode
                    planeFindingMode = Config.PlaneFindingMode.HORIZONTAL
                    lightEstimationMode = Config.LightEstimationMode.AMBIENT_INTENSITY
                    focusMode = Config.FocusMode.AUTO
                    updateMode = Config.UpdateMode.LATEST_CAMERA_IMAGE
                })
                return ArCaptureSource(session, if (mode == Config.DepthMode.DISABLED)
                    CaptureCapability.ARCORE_RGB_ONLY else CaptureCapability.ARCORE_DEPTH, tracking, receive)
            } catch (e: Exception) {
                session.close()
                throw e
            }
        }

        private fun copy(plane: Image.Plane, width: Int, height: Int, out: ByteArray,
                         bytes: Int = 1, offset: Int = 0, step: Int = bytes) {
            val buf = plane.buffer.duplicate()
            val base = buf.position()
            for (row in 0 until height) {
                val src = base + row * plane.rowStride
                val dst = offset + row * width * step
                if (step == bytes && plane.pixelStride == bytes) {
                    buf.position(src)
                    buf.get(out, dst, width * bytes)
                } else for (col in 0 until width) for (b in 0 until bytes)
                    out[dst + col * step + b] = buf.get(src + col * plane.pixelStride + b)
            }
        }
    }

    private var anchor: Anchor? = null
    private var originNs = -1L
    private var lastDepth = -1L
    private var lastFrame = -1L
    private val busy = AtomicBoolean()
    private var nv21 = ByteArray(0)
    private var depth = ByteArray(0)
    private var confidence = ByteArray(0)
    @Volatile var capturing = false
    @Volatile var clipTable = false
    @Volatile internal var registeredOrigin: Pose = Pose.IDENTITY
    val anchorPose get() = anchor?.pose?.compose(registeredOrigin)
    internal val pending get() = busy.get()
    fun resume() = session.resume()
    fun pause() = session.pause()
    fun texture(name: Int) = session.setCameraTextureName(name)
    fun geometry(rotation: Int, w: Int, h: Int) = session.setDisplayGeometry(rotation, w, h)

    fun update(width: Int, height: Int): Frame {
        val frame = session.update()
        if (frame.timestamp <= 0 || frame.timestamp == lastFrame) return frame
        lastFrame = frame.timestamp
        val camera = frame.camera
        val tracked = camera.trackingState == TrackingState.TRACKING &&
            (anchor == null || anchor?.trackingState == TrackingState.TRACKING)
        // Where the camera is in the object's frame, for live guidance between keyframes.
        val eye = anchorPose?.takeIf { tracked }?.let { Vec3.of(it.inverse().compose(camera.pose).translation) }
        tracking(tracked, eye)
        if (!tracked || !capturing || !busy.compareAndSet(false, true)) return frame
        var delivered = false
        try {
            val k = camera.imageIntrinsics.calibration()
            var dk: Intrinsics? = null
            var timestamp: Long? = null
            if (capability == CaptureCapability.ARCORE_DEPTH) {
                frame.acquireRawDepthImage16Bits().use { image ->
                    if (image.timestamp <= lastDepth) return frame
                    timestamp = image.timestamp
                    // Raw depth covers the texture crop, which can differ from the CPU YUV crop.
                    dk = camera.textureIntrinsics.calibration().resized(image.width, image.height)
                    val n = image.width * image.height
                    if (depth.size != n * 2) depth = ByteArray(n * 2)
                    copy(image.planes[0], image.width, image.height, depth, 2)
                }
                frame.acquireRawDepthConfidenceImage().use { image ->
                    if (image.width != dk?.width || image.height != dk?.height) return frame
                    if (confidence.size != depth.size / 2) confidence = ByteArray(depth.size / 2)
                    copy(image.planes[0], image.width, image.height, confidence)
                }
            }
            val colorTime = frame.acquireCameraImage().use { image ->
                val w = image.width
                val h = image.height
                if (w != k.width || h != k.height || w % 2 != 0 || h % 2 != 0) return frame
                if (nv21.size != w*h*3/2) nv21 = ByteArray(w*h*3/2)
                val planes = image.planes
                copy(planes[0], w, h, nv21)
                copy(planes[2], w/2, h/2, nv21, offset = w*h, step = 2)
                copy(planes[1], w/2, h/2, nv21, offset = w*h+1, step = 2)
                image.timestamp
            }
            if (colorTime <= 0L) return frame
            val exposure = try {
                frame.imageMetadata.getLong(ImageMetadata.SENSOR_EXPOSURE_TIME) * 1e-9
            } catch (_: MetadataNotFoundException) { null } catch (_: NotYetAvailableException) { null }
            val hit = if (anchor == null) frame.hitTest(width*.5f, height*.5f)
                .firstOrNull { it.trackable is DepthPoint || it.trackable is Point || it.trackable is Plane } else null
            if (anchor == null) {
                val center = hit?.hitPose?.extractTranslation()
                    ?: camera.pose.compose(Pose.makeTranslation(0f, 0f, -.45f)).extractTranslation()
                anchor = session.createAnchor(center)
            }
            val inv = requireNotNull(anchorPose).inverse()
            val relative = inv.compose(camera.pose)
            val optical = relative.compose(Pose.makeRotation(1f, 0f, 0f, 0f))
            val pose = OpticalPose(Vec3.of(optical.translation), optical.rotationQuaternion.map { it.toDouble() })
            val table = if (clipTable) session.getAllTrackables(Plane::class.java)
                .filter { it.type == Plane.Type.HORIZONTAL_UPWARD_FACING && it.trackingState == TrackingState.TRACKING &&
                    it.subsumedBy == null && it.isPoseInPolygon(requireNotNull(anchor).pose) }
                .minByOrNull { kotlin.math.abs(inv.compose(it.centerPose).ty()) }?.let {
                    val plane = inv.compose(it.centerPose)
                    VoxelCloud.Plane(Vec3.of(plane.translation), Vec3.of(plane.yAxis))
                } else null
            if (originNs < 0) originNs = minOf(colorTime, timestamp ?: colorTime)
            if (colorTime < originNs || (timestamp ?: colorTime) < originNs) return frame
            timestamp?.let { lastDepth = it }
            // Raw depth pixels are reprojected by ARCore into this physical camera's view.
            receive(ArSample((colorTime-originNs)/1000, pose, FloatArray(16).also { relative.toMatrix(it,0) },
                k, nv21, exposure, dk, timestamp?.let { (it-originNs)/1000 }, depth, confidence, table) { busy.set(false) })
            delivered = true
        } catch (_: NotYetAvailableException) {
            // Camera, metadata and raw depth warm up independently.
        } finally {
            if (!delivered) busy.set(false)
        }
        return frame
    }

    override fun close() {
        anchor?.detach()
        session.close()
    }
}
