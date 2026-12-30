package studio.plinth.scan

import org.json.JSONArray
import org.json.JSONObject
import java.io.DataInputStream
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import java.time.Instant
import java.util.Locale
import java.util.UUID
import java.util.zip.ZipFile
import kotlin.math.max
import kotlin.math.min

/** A finished scan on this phone, as the list and the review screen need it. */
data class LibraryScan(
    val id: String, val file: File, val capturedAt: Instant, val mode: ScanMode, val goal: BuildGoal,
    val prompt: String, val clearanceMm: Double?, val caliper: CaliperCalibration?,
    /** As captured, before the calibration's scale. Y is up. */
    val dimensionsMm: Vec3, val bounds: Bounds, val keyframes: Int, val percent: Int, val sent: Boolean
)

/** The bundles in [dir], each with a small note beside it about what only this phone needs to know. */
class ScanLibrary(private val dir: File) {
    private fun bundle(id: String) = File(dir, "$id.zip")
    private fun note(id: String) = File(dir, "$id.json")

    private fun readNote(id: String) = runCatching { JSONObject(note(id).readText()) }.getOrDefault(JSONObject())

    private fun writeNote(id: String, value: JSONObject) {
        dir.mkdirs()
        note(id).writeText(value.toString())
    }

    fun list(): List<LibraryScan> = dir.listFiles().orEmpty().filter { it.extension == "zip" }
        .mapNotNull { load(it.nameWithoutExtension) }.sortedByDescending { it.capturedAt }

    fun load(id: String): LibraryScan? = runCatching {
        val manifest = BundleWriter.readManifest(bundle(id))
        val note = readNote(id)
        val box = manifest.getJSONObject("bounds")
        val bounds = Bounds(vector(box.getJSONArray("min")), vector(box.getJSONArray("max")))
        // The writer pads the bounds by one voxel on every side.
        val measured = note.optJSONArray("dimensionsMm")?.let(::vector)
            ?: (bounds.dimensionsMm - Vec3(1.0, 1.0, 1.0) * (VoxelCloud.STEP * 2000))
        val hits = manifest.getJSONObject("coverage").getJSONArray("hits")
        val binned = (0 until hits.length()).count { hits.getInt(it) > 0 }
        val caliper = manifest.optJSONObject("caliper")?.let {
            CaliperCalibration(vector(it.getJSONArray("pointA")), vector(it.getJSONArray("pointB")), it.getDouble("knownMm"),
                if (it.has("uncertaintyMm") && !it.isNull("uncertaintyMm")) it.getDouble("uncertaintyMm") else null)
        }
        LibraryScan(
            id, bundle(id), Instant.parse(manifest.getString("capturedAt")),
            ScanMode.valueOf(manifest.getString("mode").uppercase()),
            BuildGoal.valueOf(manifest.getString("buildGoal").uppercase()), manifest.optString("prompt"),
            manifest.optJSONObject("fit")?.getDouble("clearanceMm"), caliper, measured, bounds,
            manifest.getJSONArray("keyframes").length(),
            note.optInt("percent", binned * 100 / hits.length().coerceAtLeast(1)), note.has("sentSha256")
        )
    }.getOrNull()

    /** Keeps what was on screen while scanning, which the bundle does not record. */
    fun remember(id: String, percent: Int, dimensionsMm: Vec3?) {
        val value = readNote(id).put("percent", percent)
        if (dimensionsMm != null) value.put("dimensionsMm", dimensionsMm.json())
        writeNote(id, value)
    }

    fun sent(scan: SavedScan) = writeNote(scan.captureId, readNote(scan.captureId).put("sentSha256", scan.sha256))

    fun delete(id: String) {
        bundle(id).delete()
        note(id).delete()
    }

    /**
     * Writes the review's choices into the bundle. A scan that went out before and now says something
     * else travels under a new id: the computer would otherwise answer with the old result.
     */
    fun prepare(id: String, goal: BuildGoal, prompt: String, caliper: CaliperCalibration?, fit: Fit?): SavedScan {
        val before = readNote(id).optString("sentSha256")
        val saved = BundleWriter.amend(bundle(id), id, goal, prompt, caliper, fit)
        return if (before.isEmpty() || before == saved.sha256) saved
        else renew(saved.captureId, goal, prompt, caliper, fit)
    }

    /** Gives the bundle an id the computer has never seen. */
    fun renew(id: String, goal: BuildGoal, prompt: String, caliper: CaliperCalibration?, fit: Fit?): SavedScan {
        val next = UUID.randomUUID().toString().replace("-", "")
        val saved = BundleWriter.amend(bundle(id), next, goal, prompt, caliper, fit)
        val value = readNote(id)
        value.remove("sentSha256")
        writeNote(next, value)
        note(id).delete()
        return saved
    }

    /**
     * The surface preview of a saved scan as points for [ScanRenderer], one for each voxel face, shaded
     * by the direction it looks. Large previews are thinned to what the renderer can hold.
     */
    fun points(id: String): Pair<FloatBuffer, Pair<Vec3, Vec3>>? = runCatching {
        ZipFile(bundle(id)).use { zip ->
            val entry = zip.entries().asSequence().firstOrNull { it.name.endsWith(".stl") } ?: return null
            DataInputStream(zip.getInputStream(entry).buffered(65536)).use { input ->
                val head = ByteArray(84).also(input::readFully)
                val triangles = ByteBuffer.wrap(head, 80, 4).order(ByteOrder.LITTLE_ENDIAN).int
                require(triangles > 0 && entry.size == 84L + triangles * 50L)
                val faces = triangles / 2
                val step = max(1, (faces + VoxelCloud.LIMIT - 1) / VoxelCloud.LIMIT)
                val out = FloatBuffer.allocate((faces / step + 1) * 7)
                val bytes = ByteArray(100)
                val face = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
                val lo = floatArrayOf(Float.MAX_VALUE, Float.MAX_VALUE, Float.MAX_VALUE)
                val hi = floatArrayOf(-Float.MAX_VALUE, -Float.MAX_VALUE, -Float.MAX_VALUE)
                for (index in 0 until faces) {
                    input.readFully(bytes)
                    val min3 = floatArrayOf(Float.MAX_VALUE, Float.MAX_VALUE, Float.MAX_VALUE)
                    val max3 = floatArrayOf(-Float.MAX_VALUE, -Float.MAX_VALUE, -Float.MAX_VALUE)
                    for (t in 0..1) for (corner in 0..2) for (axis in 0..2) {
                        val v = face.getFloat(t * 50 + 12 + corner * 12 + axis * 4)
                        min3[axis] = min(min3[axis], v)
                        max3[axis] = max(max3[axis], v)
                    }
                    for (axis in 0..2) {
                        lo[axis] = min(lo[axis], min3[axis])
                        hi[axis] = max(hi[axis], max3[axis])
                    }
                    if (index % step != 0) continue
                    val light = 0.34f + 0.66f * max(0f,
                        face.getFloat(0) * 0.42f + face.getFloat(4) * 0.80f + face.getFloat(8) * 0.43f)
                    for (axis in 0..2) out.put((min3[axis] + max3[axis]) / 2)
                    out.put(0.76f * light).put(0.80f * light).put(0.86f * light).put(1f)
                }
                out.flip()
                out to (Vec3.of(lo) to Vec3.of(hi))
            }
        }
    }.getOrNull()

    private fun vector(a: JSONArray) = Vec3(a.getDouble(0), a.getDouble(1), a.getDouble(2))

    companion object {
        /** Length and width are the longer and shorter side on the table, height is up. */
        fun sides(dimensionsMm: Vec3) = Triple(max(dimensionsMm.x, dimensionsMm.z),
            min(dimensionsMm.x, dimensionsMm.z), dimensionsMm.y)

        /** For a list: one decimal in millimetres, two in inches. */
        fun short(mm: Double, inches: Boolean) =
            if (inches) String.format(Locale.US, "%.2f", mm / 25.4) else String.format(Locale.US, "%.1f", mm)

        fun line(dimensionsMm: Vec3, inches: Boolean): String {
            val (l, w, h) = sides(dimensionsMm)
            return "${short(l, inches)} × ${short(w, inches)} × ${short(h, inches)} ${if (inches) "in" else "mm"}"
        }
    }
}
