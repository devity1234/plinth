package studio.plinth.scan

import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import kotlin.math.*

class VoxelCloud {
    data class Plane(val origin: Vec3, val normal: Vec3) {
        val up = normal.unit()
    }
    private class Cell(val firstEye: Vec3) {
        var x = 0.0
        var y = 0.0
        var z = 0.0
        var r = 0f
        var g = 0f
        var b = 0f
        var weight = 0.0
        var confirmed = false
    }
    private val cells = HashMap<Long, Cell>()
    private var confirmedCount = 0
    val size get() = cells.size
    val confirmedRatio get() = confirmedCount.toDouble() / max(1, size)
    companion object {
        const val STEP = .003
        const val LIMIT = 180_000
        private const val MASK = 0x1fffffL
        private val cosine = cos(Math.toRadians(6.0))
        private fun key(x: Int, y: Int, z: Int) = ((x.toLong() and MASK) shl 42) or
            ((y.toLong() and MASK) shl 21) or (z.toLong() and MASK)
        private fun axis(key: Long, i: Int) = (key shr (42 - i * 21)).toInt() shl 11 shr 11
    }

    /** Column-major anchorFromCamera in native ARCore axes. Packed NV21 is in physical sensor orientation. */
    fun integrate(depth: ByteArray, confidence: ByteArray, k: Intrinsics, matrix: FloatArray,
                  table: Plane? = null, crop: Bounds? = null, nv21: ByteArray? = null, rgb: Intrinsics = k): Int {
        require(depth.size == k.width * k.height * 2 && confidence.size == depth.size / 2)
        require(matrix.size == 16 && matrix.all { it.isFinite() })
        val eye = Vec3(matrix[12].toDouble(), matrix[13].toDouble(), matrix[14].toDouble())
        var valid = 0
        for (i in confidence.indices) {
            val c = confidence[i].toInt() and 255
            if (c < 128) continue
            val mm = (depth[2*i].toInt() and 255) or ((depth[2*i+1].toInt() and 255) shl 8)
            if (mm == 0 || mm == 65535) continue
            valid++
            val u = i % k.width
            val v = i / k.width
            val d = mm * .001
            val a = (u - k.cx) * d / k.fx
            val b = -(v - k.cy) * d / k.fy
            val x = matrix[0]*a + matrix[4]*b - matrix[8]*d + eye.x
            val y = matrix[1]*a + matrix[5]*b - matrix[9]*d + eye.y
            val z = matrix[2]*a + matrix[6]*b - matrix[10]*d + eye.z
            if (max(abs(x), max(abs(y), abs(z))) > 3100) continue
            if (crop != null && (x !in crop.min.x..crop.max.x || y !in crop.min.y..crop.max.y || z !in crop.min.z..crop.max.z)) continue
            if (table != null && table.up.x*(x-table.origin.x) + table.up.y*(y-table.origin.y) +
                table.up.z*(z-table.origin.z) <= .004) continue
            val id = key(floor(x/STEP).toInt(), floor(y/STEP).toInt(), floor(z/STEP).toInt())
            val cell = cells[id] ?: if (size < LIMIT) Cell(eye).also { cells[id] = it } else continue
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
        return valid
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
        for (p in cells.values) {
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
        val face = ByteBuffer.allocate(100).order(ByteOrder.LITTLE_ENDIAN)
        val xyz = IntArray(3)
        val order = intArrayOf(0, 1, 3, 0, 3, 2)
        var count = 0
        file.outputStream().buffered(65536).use { out ->
            out.write(ByteArray(84))
            for (id in cells.keys) {
                for (j in 0..2) xyz[j] = axis(id, j)
                for (side in 0..5) {
                    val n = side / 2
                    val sign = if (side % 2 == 0) -1 else 1
                    xyz[n] += sign
                    val occupied = cells.containsKey(key(xyz[0], xyz[1], xyz[2]))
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
