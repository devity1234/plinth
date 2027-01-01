package studio.plinth.scan

import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import kotlin.math.*

class VoxelCloud {
    data class Plane(val origin: Vec3, val normal: Vec3) {
        val up = normal.unit()
        internal val tangentU: Vec3 = run {
            val ref = if (abs(up.y) < 0.9) Vec3(0.0, 1.0, 0.0) else Vec3(1.0, 0.0, 0.0)
            Vec3(
                ref.y * up.z - ref.z * up.y,
                ref.z * up.x - ref.x * up.z,
                ref.x * up.y - ref.y * up.x
            ).unit()
        }
        internal val tangentV: Vec3 = Vec3(
            up.y * tangentU.z - up.z * tangentU.y,
            up.z * tangentU.x - up.x * tangentU.z,
            up.x * tangentU.y - up.y * tangentU.x
        )
        fun distance(x: Double, y: Double, z: Double): Double =
            up.x * (x - origin.x) + up.y * (y - origin.y) + up.z * (z - origin.z)
    }
    private class Cell(val firstEye: Vec3, val tableColumn: Long = NO_COLUMN, val nearTable: Boolean = false) {
        var x = 0.0
        var y = 0.0
        var z = 0.0
        var r = 0f
        var g = 0f
        var b = 0f
        var weight = 0.0
        var confirmed = false
    }
    private class ColumnVotes {
        var tableHits = 0
        var aboveHits = 0
    }
    private val cells = HashMap<Long, Cell>()
    private val columnVotes = HashMap<Long, ColumnVotes>()
    private var confirmedCount = 0
    var flyingPixelsRejected = 0L
        private set
    var roiPixelsRejected = 0L
        private set
    var tablePixelsRejected = 0L
        private set
    val size get() = cells.size
    val confirmedRatio get() = confirmedCount.toDouble() / max(1, size)
    companion object {
        const val STEP = .003
        const val LIMIT = 180_000
        const val FLYING_PIXEL_MIN_MM = 25.0
        const val FLYING_PIXEL_REL_TOLERANCE = 0.04
        const val OBJECT_ROI_RADIUS_M = 0.35
        const val AREA_ROI_RADIUS_M = 0.85
        const val MACRO_ROI_RADIUS_M = 0.20
        private const val TABLE_CLIP_M = 0.004
        private const val TABLE_BAND_M = 0.015
        private const val TABLE_COLUMN_STEP = 0.006
        private const val NO_COLUMN = Long.MIN_VALUE
        private const val MASK = 0x1fffffL
        private val cosine = cos(Math.toRadians(6.0))
        private fun key(x: Int, y: Int, z: Int) = ((x.toLong() and MASK) shl 42) or
            ((y.toLong() and MASK) shl 21) or (z.toLong() and MASK)
        private fun axis(key: Long, i: Int) = (key shr (42 - i * 21)).toInt() shl 11 shr 11
        private fun depthMm(depth: ByteArray, index: Int): Int =
            (depth[2 * index].toInt() and 255) or ((depth[2 * index + 1].toInt() and 255) shl 8)
        private fun columnKey(table: Plane, x: Double, y: Double, z: Double): Long {
            val dx = x - table.origin.x
            val dy = y - table.origin.y
            val dz = z - table.origin.z
            val cu = floor((table.tangentU.x * dx + table.tangentU.y * dy + table.tangentU.z * dz) / TABLE_COLUMN_STEP).toInt()
            val cv = floor((table.tangentV.x * dx + table.tangentV.y * dy + table.tangentV.z * dz) / TABLE_COLUMN_STEP).toInt()
            return (cu.toLong() shl 32) or (cv.toLong() and 0xffffffffL)
        }

        fun defaultRoiRadiusM(mode: ScanMode): Double = when (mode) {
            ScanMode.MACRO -> MACRO_ROI_RADIUS_M
            ScanMode.OBJECT -> OBJECT_ROI_RADIUS_M
            ScanMode.AREA -> AREA_ROI_RADIUS_M
        }

        fun roiBounds(center: Vec3, radiusM: Double): Bounds {
            require(radiusM.isFinite() && radiusM > 0.0)
            val half = Vec3(radiusM, radiusM, radiusM)
            return Bounds(center - half, center + half)
        }

        fun flyingPixelThresholdMm(depthMm: Int): Double =
            max(FLYING_PIXEL_MIN_MM, FLYING_PIXEL_REL_TOLERANCE * depthMm)

        internal fun isFlyingPixel(
            depth: ByteArray, confidence: ByteArray, width: Int, height: Int, u: Int, v: Int, mm: Int
        ): Boolean {
            val limit = flyingPixelThresholdMm(mm)
            fun differs(nu: Int, nv: Int): Boolean {
                val ni = nv * width + nu
                if ((confidence[ni].toInt() and 255) < 128) return false
                val nmm = depthMm(depth, ni)
                if (nmm == 0 || nmm == 65535) return false
                return abs(nmm - mm) > limit
            }
            return (u > 0 && differs(u - 1, v)) ||
                (u + 1 < width && differs(u + 1, v)) ||
                (v > 0 && differs(u, v - 1)) ||
                (v + 1 < height && differs(u, v + 1))
        }
    }

    /** Column-major anchorFromCamera in native ARCore axes. Packed NV21 is in physical sensor orientation. */
    fun integrate(
        depth: ByteArray, confidence: ByteArray, k: Intrinsics, matrix: FloatArray,
        table: Plane? = null, crop: Bounds? = null, nv21: ByteArray? = null, rgb: Intrinsics = k,
        roiCenter: Vec3 = Vec3.ZERO, roiRadiusM: Double? = null
    ): Int {
        require(depth.size == k.width * k.height * 2 && confidence.size == depth.size / 2)
        require(matrix.size == 16 && matrix.all { it.isFinite() })
        require(roiRadiusM == null || (roiRadiusM.isFinite() && roiRadiusM > 0.0))
        val roiRadiusSq = roiRadiusM?.let { it * it }
        val eye = Vec3(matrix[12].toDouble(), matrix[13].toDouble(), matrix[14].toDouble())
        var valid = 0
        for (i in confidence.indices) {
            val c = confidence[i].toInt() and 255
            if (c < 128) continue
            val mm = depthMm(depth, i)
            if (mm == 0 || mm == 65535) continue
            val u = i % k.width
            val v = i / k.width
            if (isFlyingPixel(depth, confidence, k.width, k.height, u, v, mm)) {
                flyingPixelsRejected++
                continue
            }
            valid++
            val d = mm * .001
            val a = (u - k.cx) * d / k.fx
            val b = -(v - k.cy) * d / k.fy
            val x = matrix[0]*a + matrix[4]*b - matrix[8]*d + eye.x
            val y = matrix[1]*a + matrix[5]*b - matrix[9]*d + eye.y
            val z = matrix[2]*a + matrix[6]*b - matrix[10]*d + eye.z
            if (max(abs(x), max(abs(y), abs(z))) > 3100) continue
            if (crop != null && (x !in crop.min.x..crop.max.x || y !in crop.min.y..crop.max.y || z !in crop.min.z..crop.max.z)) {
                roiPixelsRejected++
                continue
            }
            if (roiRadiusSq != null) {
                val dx = x - roiCenter.x
                val dy = y - roiCenter.y
                val dz = z - roiCenter.z
                if (dx * dx + dy * dy + dz * dz > roiRadiusSq) {
                    roiPixelsRejected++
                    continue
                }
            }
            var colKey = NO_COLUMN
            var nearTable = false
            if (table != null) {
                val h = table.distance(x, y, z)
                if (h <= TABLE_CLIP_M) {
                    if (h >= -TABLE_BAND_M) {
                        val ck = columnKey(table, x, y, z)
                        columnVotes.getOrPut(ck) { ColumnVotes() }.tableHits++
                    }
                    tablePixelsRejected++
                    continue
                }
                if (h <= TABLE_BAND_M) {
                    colKey = columnKey(table, x, y, z)
                    columnVotes.getOrPut(colKey) { ColumnVotes() }.aboveHits++
                    nearTable = true
                }
            }
            val id = key(floor(x/STEP).toInt(), floor(y/STEP).toInt(), floor(z/STEP).toInt())
            val cell = cells[id] ?: if (size < LIMIT) Cell(eye, colKey, nearTable).also { cells[id] = it } else continue
            if (!cell.confirmed && cell.firstEye != eye) {
                val point = Vec3(x, y, z)
                val from = cell.firstEye - point
                val to = eye - point
                if (from.dot(to) <= cosine * from.length() * to.length() && from.length() > 0) {
                    cell.confirmed = true
                    confirmedCount++
                }
            }
            val weight = c * c / 65025.0
            cell.weight += weight
            val alpha = weight / cell.weight
            cell.x += (x - cell.x) * alpha
            cell.y += (y - cell.y) * alpha
            cell.z += (z - cell.z) * alpha
            if (nv21 != null) {
                val col = (a * rgb.fx / d + rgb.cx).roundToInt()
                val row = (-b * rgb.fy / d + rgb.cy).roundToInt()
                if (col !in 0 until rgb.width || row !in 0 until rgb.height) continue
                val uv = (rgb.height + row/2)*rgb.width + (col and -2)
                val luma = ((nv21[row*rgb.width+col].toInt() and 255) - 16) * 1.164f
                val cr = (nv21[uv].toInt() and 255) - 128
                val cb = (nv21[uv+1].toInt() and 255) - 128
                cell.r += ((luma + 1.596f*cr).coerceIn(0f,255f)/255 - cell.r) * alpha.toFloat()
                cell.g += ((luma - .813f*cr - .391f*cb).coerceIn(0f,255f)/255 - cell.g) * alpha.toFloat()
                cell.b += ((luma + 2.018f*cb).coerceIn(0f,255f)/255 - cell.b) * alpha.toFloat()
            }
        }
        if (table != null && columnVotes.isNotEmpty()) {
            val iter = cells.entries.iterator()
            while (iter.hasNext()) {
                val cell = iter.next().value
                if (!cell.nearTable) continue
                val votes = columnVotes[cell.tableColumn] ?: continue
                if (votes.tableHits >= 4 && votes.tableHits > votes.aboveHits * 3) {
                    if (cell.confirmed) confirmedCount--
                    iter.remove()
                }
            }
        }
        return valid
    }

    private fun robustWeightThreshold(): Double {
        val weights = DoubleArray(confirmedCount)
        var n = 0
        for (cell in cells.values) {
            if (cell.confirmed && n < weights.size) weights[n++] = cell.weight
        }
        if (n < 16) return 2.0
        weights.sort(0, n)
        // Use the 90th percentile (true surface core) so sparse Gaussian-noise halo voxels don't drag the threshold down.
        val p90 = weights[(n * 9) / 10]
        return max(2.0, p90 * 0.25)
    }

    private fun robustCells(): Collection<Cell> {
        if (confirmedCount < 16) return cells.values
        val minWeight = robustWeightThreshold()
        val strong = cells.values.filter { it.confirmed && it.weight >= minWeight }
        if (strong.size >= 16) return strong
        return cells.values.filter { it.confirmed }
    }

    private fun stlKeys(): Set<Long> {
        if (confirmedCount < 16) return cells.keys
        val minWeight = robustWeightThreshold()
        val strong = HashSet<Long>()
        for ((id, cell) in cells) {
            if (cell.confirmed && cell.weight >= minWeight) strong.add(id)
        }
        if (strong.size >= 16) return strong
        val confirmed = HashSet<Long>()
        for ((id, cell) in cells) {
            if (cell.confirmed) confirmed.add(id)
        }
        return confirmed
    }

    /** Extrema of the weighted observations, independent of the display voxel thickness. */
    fun extents(): Pair<Vec3, Vec3>? {
        if (cells.isEmpty()) return null
        var x = Double.POSITIVE_INFINITY
        var y = x
        var z = x
        var X = -x
        var Y = -x
        var Z = -x
        for (p in robustCells()) {
            x = min(x,p.x)
            y = min(y,p.y)
            z = min(z,p.z)
            X = max(X,p.x)
            Y = max(Y,p.y)
            Z = max(Z,p.z)
        }
        return Vec3(x,y,z) to Vec3(X,Y,Z)
    }
    val dimensionsMm get() = extents()?.let { (it.second - it.first) * 1000.0 }

    fun pack(buffer: FloatBuffer): FloatBuffer {
        buffer.clear()
        for (p in cells.values) {
            buffer.put(p.x.toFloat()).put(p.y.toFloat()).put(p.z.toFloat())
                .put(p.r).put(p.g).put(p.b).put(if (p.confirmed) 1f else min(.99f, p.weight.toFloat()))
        }
        buffer.flip()
        return buffer
    }

    /** Only exposed voxel faces, wound outwards. This preview is in metres, never a certified solid. */
    fun writePreviewStl(file: File) {
        require(size > 0)
        val active = stlKeys()
        val face = ByteBuffer.allocate(100).order(ByteOrder.LITTLE_ENDIAN)
        val xyz = IntArray(3)
        val order = intArrayOf(0, 1, 3, 0, 3, 2)
        var count = 0
        file.outputStream().buffered(65536).use { out ->
            out.write(ByteArray(84))
            for (id in active) {
                for (j in 0..2) xyz[j] = axis(id, j)
                for (side in 0..5) {
                    val n = side / 2
                    val sign = if (side % 2 == 0) -1 else 1
                    xyz[n] += sign
                    val occupied = active.contains(key(xyz[0], xyz[1], xyz[2]))
                    xyz[n] -= sign
                    if (occupied) continue
                    val u = (n + 1) % 3
                    val v = (n + 2) % 3
                    face.clear()
                    for (t in 0..1) {
                        for (j in 0..2) face.putFloat(if (j == n) sign.toFloat() else 0f)
                        for (i in 0..2) {
                            val bits = order[t*3 + if (sign > 0) i else 2-i]
                            for (j in 0..2) {
                                val delta = when (j) {
                                    u -> bits and 1
                                    v -> bits shr 1
                                    else -> side % 2
                                }
                                face.putFloat(((xyz[j]+delta)*STEP).toFloat())
                            }
                        }
                        face.putShort(0)
                    }
                    out.write(face.array())
                    count += 2
                }
            }
        }
        java.io.RandomAccessFile(file, "rw").use {
            it.seek(80)
            it.writeInt(Integer.reverseBytes(count))
        }
    }
}
