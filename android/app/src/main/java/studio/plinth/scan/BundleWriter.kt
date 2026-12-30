package studio.plinth.scan

import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.DigestOutputStream
import java.security.MessageDigest
import java.time.Instant
import java.util.zip.*

internal fun ByteArray.hex() = joinToString("") { (it.toInt() and 255).toString(16).padStart(2, '0') }

object BundleWriter {
    const val MAX_BYTES = 536870912L

    fun digest(file: File): String {
        val hash = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buf = ByteArray(65536)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                hash.update(buf, 0, n)
            }
        }
        return hash.digest().hex()
    }

    fun write(manifest: ScanManifest, source: File, destination: File): SavedScan {
        val assets = linkedMapOf<String, Long?>()
        manifest.preview?.let { assets[it] = null }
        for (frame in manifest.keyframes) {
            require(frame.rgb.width * frame.rgb.height <= 24_000_000)
            assets[frame.stem + ".jpg"] = null
            frame.depth?.let {
                val pixels = it.width.toLong() * it.height
                require(pixels <= 4_000_000)
                assets[frame.stem + ".d16"] = 2 * pixels
                assets[frame.stem + ".c8"] = pixels
            }
        }
        val files = JSONArray()
        val archiveHash = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(65536)
        destination.parentFile?.mkdirs()
        require(!destination.exists())
        val temp = File.createTempFile("scan", ".part", destination.absoluteFile.parentFile)
        try {
            ZipOutputStream(DigestOutputStream(temp.outputStream().buffered(65536), archiveHash)).use { zip ->
                var total = 0L
                for ((path, expected) in assets) {
                    val file = File(source, path)
                    val length = file.length()
                    total += length
                    require(length > 0 && total <= MAX_BYTES && (expected == null || length == expected))
                    val hash = MessageDigest.getInstance("SHA-256")
                    val crc = CRC32()
                    file.inputStream().use { stream ->
                        while (true) {
                            val n = stream.read(buffer)
                            if (n < 0) break
                            hash.update(buffer, 0, n)
                            crc.update(buffer, 0, n)
                        }
                    }
                    // STORE avoids pathological compression ratios on sparse depth maps.
                    zip.putNextEntry(ZipEntry(path).apply {
                        method = ZipEntry.STORED
                        size = length
                        this.crc = crc.value
                    })
                    file.inputStream().use { require(it.copyTo(zip, 65536) == length) }
                    zip.closeEntry()
                    files.put(JSONObject().put("path", path).put("bytes", length).put("sha256", hash.digest().hex()))
                }
                val json = manifest.json(files).toString().toByteArray()
                require(json.size <= 4 * 1024 * 1024)
                zip.putNextEntry(ZipEntry("scan.json"))
                zip.write(json)
                zip.closeEntry()
            }
            require(temp.length() <= MAX_BYTES)
            Files.move(temp.toPath(), destination.toPath(), StandardCopyOption.ATOMIC_MOVE)
            return SavedScan(manifest.info.captureId, destination, manifest.info.capturedAt,
                destination.length(), archiveHash.digest().hex())
        } finally {
            temp.delete()
        }
    }

    /**
     * Writes the choices made after capture into a saved bundle: the measured scale, what to build,
     * and the id it travels under. The captured files are copied unchanged.
     */
    fun amend(file: File, captureId: String, goal: BuildGoal, prompt: String,
              caliper: CaliperCalibration?, fit: Fit?): SavedScan {
        require(captureId.matches(Regex("[0-9a-f]{32}")) && prompt.length <= 8192)
        require((goal == BuildGoal.BUILD_AROUND) == (fit != null))
        require(caliper == null || caliper.scale in .25..4.0)
        val manifest = readManifest(file).put("captureId", captureId).put("buildGoal", goal.name.lowercase())
            .put("prompt", prompt).put("caliper", caliper?.json() ?: JSONObject.NULL)
        if (fit != null) manifest.put("fit", fit.json()) else manifest.remove("fit")
        val json = manifest.toString().toByteArray()
        require(json.size <= 4 * 1024 * 1024)
        val destination = File(file.absoluteFile.parentFile, "$captureId.zip")
        require(destination == file.absoluteFile || !destination.exists())
        val temp = File.createTempFile("scan", ".part", destination.parentFile)
        try {
            ZipFile(file).use { source ->
                ZipOutputStream(temp.outputStream().buffered(65536)).use { zip ->
                    for (entry in source.entries()) {
                        if (entry.name == "scan.json") continue
                        zip.putNextEntry(ZipEntry(entry.name).apply {
                            method = ZipEntry.STORED
                            size = entry.size
                            crc = entry.crc
                        })
                        source.getInputStream(entry).use { it.copyTo(zip, 65536) }
                        zip.closeEntry()
                    }
                    zip.putNextEntry(ZipEntry("scan.json"))
                    zip.write(json)
                    zip.closeEntry()
                }
            }
            require(temp.length() <= MAX_BYTES)
            Files.move(temp.toPath(), destination.toPath(), StandardCopyOption.ATOMIC_MOVE)
        } finally {
            temp.delete()
        }
        if (destination != file.absoluteFile) file.delete()
        return inspect(destination)
    }

    fun readManifest(file: File): JSONObject = ZipFile(file).use { zip ->
        val entry = requireNotNull(zip.getEntry("scan.json"))
        require(entry.size in 1..4194304)
        zip.getInputStream(entry).bufferedReader().use { JSONObject(it.readText()) }
    }

    fun inspect(file: File): SavedScan {
        val json = readManifest(file)
        val id = json.getString("captureId")
        require(id.matches(Regex("[0-9a-f]{32}")) && file.name == "$id.zip")
        return SavedScan(id, file, Instant.parse(json.getString("capturedAt")), file.length(), digest(file))
    }
}
