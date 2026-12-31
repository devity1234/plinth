package studio.plinth.scan

import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.time.Instant
import java.util.UUID
import kotlin.math.*

enum class ScanMode { OBJECT, AREA, MACRO }
enum class BuildGoal { CLONE_MESH, CLONE_CAD, BUILD_AROUND }
enum class CaptureCapability { ARCORE_DEPTH, ARCORE_RGB_ONLY, CAMERAX_FALLBACK, UNAVAILABLE }

data class Vec3(val x: Double, val y: Double, val z: Double) {
    operator fun plus(p: Vec3) = Vec3(x + p.x, y + p.y, z + p.z)
    operator fun minus(p: Vec3) = Vec3(x - p.x, y - p.y, z - p.z)
    operator fun times(s: Double) = Vec3(x * s, y * s, z * s)
    fun dot(p: Vec3) = x * p.x + y * p.y + z * p.z
    fun length() = sqrt(dot(this))
    fun unit(): Vec3 {
        val n = length()
        require(n.isFinite() && n > 0)
        return this * (1.0 / n)
    }
    fun json(): JSONArray {
        require(listOf(x, y, z).all { abs(it) <= 1e6 })
        return JSONArray().put(x).put(y).put(z)
    }
    companion object {
        val ZERO = Vec3(0.0, 0.0, 0.0)
        val DOWN = Vec3(0.0, -1.0, 0.0)
        fun of(a: FloatArray) = Vec3(a[0].toDouble(), a[1].toDouble(), a[2].toDouble())
    }
}

data class Bounds(val min: Vec3, val max: Vec3) {
    init { require(min.x < max.x && min.y < max.y && min.z < max.z) }
    val center get() = (min + max) * 0.5
    val dimensionsMm get() = (max - min) * 1000.0
    fun json() = JSONObject().put("min", min.json()).put("max", max.json())
}

data class OpticalPose(val translation: Vec3, val xyzw: List<Double>) {
    init { require(xyzw.size == 4 && xyzw.all { abs(it) <= 1 } && abs(xyzw.sumOf { it * it } - 1) < 0.0001) }
    fun json() = JSONObject().put("translationM", translation.json()).put("quaternionXyzw", JSONArray(xyzw))
    companion object {
        val IDENTITY = OpticalPose(Vec3.ZERO, listOf(0.0, 0.0, 0.0, 1.0))
    }
}

data class Intrinsics(val width: Int, val height: Int, val fx: Double, val fy: Double, val cx: Double, val cy: Double) {
    init {
        require(width in 1..8192 && height in 1..8192 && fx > 0 && fy > 0 && max(fx, fy) <= 1e6)
        require(cx in -8192.0..16384.0 && cy in -8192.0..16384.0)
    }
    fun resized(w: Int, h: Int): Intrinsics {
        val sx = w.toDouble() / width
        val sy = h.toDouble() / height
        return Intrinsics(w, h, fx * sx, fy * sy, (cx + .5) * sx - .5, (cy + .5) * sy - .5)
    }
    fun json() = JSONObject().put("width", width).put("height", height).put("fx", fx).put("fy", fy)
        .put("cx", cx).put("cy", cy)
}

data class SensorTelemetry(
    val angularSpeedRadS: Double? = null, val gravity: Vec3? = null, val lux: Double? = null,
    val pressurePa: Double? = null, val acceleration: Vec3? = null, val magneticField: Vec3? = null,
    val rotationXyzw: List<Float>? = null, val gameRotationXyzw: List<Float>? = null
) {
    val stable get() = angularSpeedRadS?.let { it <= FrameSelector.SPEED_WARNING } == true
}

data class CoachFeedback(
    val completeness: Int, val quality: Int, val missingAngles: List<String>, val warnings: List<String>,
    val coachingTip: String, val readyToFinish: Boolean,
    /** "hybrid" when the computer's AI answered, "local" for its measurements alone. */
    val source: String = "local"
)

data class CaliperCalibration(
    val pointA: Vec3, val pointB: Vec3, val knownMm: Double, val uncertaintyMm: Double? = null
) {
    val measuredMm = (pointB - pointA).length() * 1000
    init {
        require(measuredMm.isFinite() && measuredMm >= .1 && knownMm > 0 && knownMm <= 1e6)
        require(uncertaintyMm == null || uncertaintyMm > 0 && uncertaintyMm <= 1e6)
    }
    val scale get() = knownMm / measuredMm
    fun json() = JSONObject().put("pointA", pointA.json()).put("pointB", pointB.json())
        .put("knownMm", knownMm).put("uncertaintyMm", uncertaintyMm)
}

data class SavedScan(val captureId: String, val bundle: File, val capturedAt: Instant, val bytes: Long, val sha256: String)
data class UploadProgress(val received: Long, val total: Long) {
    val percent get() = (received * 100 / total.coerceAtLeast(1)).toInt().coerceIn(0, 100)
}
data class ServerProgress(
    val event: String, val phase: String, val percent: Int, val detail: String,
    val designId: String?, val runId: String, val seq: Long, val attempt: Int
) {
    val terminal get() = event in setOf("done", "review", "failed", "cancelled")
}

data class ScanInfo(
    val model: String, val osVersion: String, val sensors: Set<String>,
    val mode: ScanMode, val buildGoal: BuildGoal, val prompt: String = "",
    val captureId: String = UUID.randomUUID().toString().replace("-", ""),
    val capturedAt: Instant = Instant.now()
) {
    init {
        require(captureId.matches(Regex("[0-9a-f]{32}")) && capturedAt.toString().matches(Regex("[0-9]{4}-.*Z")))
        require(model.length in 1..128 && osVersion.length in 1..64 && prompt.length <= 8192)
        require(sensors.all { it in setOf("arcore_raw_depth", "imu", "barometer", "rgb") })
    }
    fun sessionJson() = JSONObject().put("schemaVersion", 1).put("captureId", captureId)
        .put("device", JSONObject().put("platform", "android").put("model", model).put("osVersion", osVersion))
        .put("sensors", JSONArray(sensors.sorted())).put("mode", mode.name.lowercase())
        .put("buildGoal", buildGoal.name.lowercase()).put("prompt", prompt)
}

data class Fit(
    val regions: List<Bounds>, val clearanceMm: Double, val toleranceMm: Double, val insertionDirection: Vec3? = null
) {
    fun json(): JSONObject {
        require(regions.size in 1..16 && clearanceMm in 0.0..1000.0 && toleranceMm > 0 && toleranceMm <= 1e6)
        return JSONObject().put("regions", JSONArray(regions.map { it.json() })).put("clearanceMm", clearanceMm)
            .put("toleranceMm", toleranceMm).put("insertionDirection", insertionDirection?.unit()?.json() ?: JSONObject.NULL)
    }
}

data class Coverage(val hits: List<Int>, val validDepthFraction: Double?, val trackingFraction: Double?) {
    fun json(): JSONObject {
        require(hits.size == 72 && hits.all { it in 0..65535 })
        require(listOfNotNull(validDepthFraction, trackingFraction).all { it in 0.0..1.0 })
        return JSONObject().put("azimuthBins", 24).put("elevationBins", 3).put("hits", JSONArray(hits))
            .put("validDepthFraction", validDepthFraction ?: JSONObject.NULL)
            .put("trackingFraction", trackingFraction ?: JSONObject.NULL)
    }
}

internal fun JSONObject.motion(motion: SensorTelemetry, worldGravity: Vec3?) = apply {
    motion.angularSpeedRadS?.takeIf { it in 0.0..1000.0 }?.let { put("angularSpeedRadS", it) }
    motion.pressurePa?.takeIf { it > 0 && it <= 200000 }?.let { put("pressurePa", it) }
    worldGravity?.let { put("gravity", it.unit().json()) }
}

data class Keyframe(
    val stem: String, val timeUs: Long, val rgb: Intrinsics, val pose: OpticalPose?,
    val motion: SensorTelemetry, val depth: Intrinsics? = null, val depthTimeUs: Long? = null,
    val depthPose: OpticalPose? = pose
) {
    init {
        require(stem.matches(Regex("f[0-9]{6}")) && timeUs in 0..86400000000L)
        require(depth == null || depthPose != null && depthTimeUs != null && depthTimeUs in 0..86400000000L)
    }
    fun json(gravity: Vec3?) = JSONObject().apply {
        put("timeUs", timeUs)
        put("tracking", if (pose == null && depth == null) "unposed" else "normal")
        motion(motion, gravity)
        put("rgb", JSONObject().put("path", "$stem.jpg").put("timeUs", timeUs).apply {
            if (pose != null) put("intrinsics", rgb.json()).put("rgbToWorld", pose.json())
        })
        if (depth != null) {
            put("cameraToWorld", requireNotNull(depthPose).json())
            put("depth", JSONObject().put("path", "$stem.d16").put("timeUs", depthTimeUs)
                .put("source", "arcore_raw_depth").put("intrinsics", depth.json())
                .put("encoding", "u16le_z").put("unitMm", 1.0)
                .put("confidence", JSONObject().put("path", "$stem.c8").put("encoding", "u8_255")))
        }
    }
}

data class ScanManifest(
    val info: ScanInfo, val bounds: Bounds, val gravity: Vec3?, val coverage: Coverage,
    val keyframes: List<Keyframe>, val preview: String? = null, val caliper: CaliperCalibration? = null,
    val fit: Fit? = null
) {
    init {
        require((info.buildGoal == BuildGoal.BUILD_AROUND) == (fit != null))
        require(preview == null || preview.matches(Regex("f[0-9]{6}\\.stl")))
        require(preview != null || keyframes.any { it.depth != null }) { "A mesh or tracked depth is required" }
        require(keyframes.size <= 2048 && keyframes.zipWithNext().all { it.first.timeUs < it.second.timeUs })
        require(caliper == null || caliper.scale in .25..4.0)
        fit?.regions?.forEach {
            require(it.max.x >= bounds.min.x && it.max.y >= bounds.min.y && it.max.z >= bounds.min.z &&
                it.min.x <= bounds.max.x && it.min.y <= bounds.max.y && it.min.z <= bounds.max.z)
        }
        require(keyframes.map { it.stem }.distinct().size == keyframes.size)
        require(keyframes.isEmpty() || "rgb" in info.sensors)
        require(keyframes.none { it.depth != null } || "arcore_raw_depth" in info.sensors)
        val depthTimes = keyframes.mapNotNull { it.depthTimeUs }
        require(depthTimes.zipWithNext().all { it.first < it.second })
    }
    fun json(files: JSONArray) = info.sessionJson().put("capturedAt", info.capturedAt.toString())
        .put("world", "right_handed_m").put("gravity", gravity?.unit()?.json() ?: JSONObject.NULL)
        .put("bounds", bounds.json()).put("caliper", caliper?.json() ?: JSONObject.NULL)
        .put("coverage", coverage.json()).put("keyframes", JSONArray(keyframes.map { it.json(gravity) }))
        .put("meshes", JSONArray().apply {
            if (preview != null) put(JSONObject().put("path", preview)
                .put("meshToWorld", OpticalPose.IDENTITY.json()).put("metersPerUnit", 1.0))
        }).put("files", files).apply { if (fit != null) put("fit", fit.json()) }
}
