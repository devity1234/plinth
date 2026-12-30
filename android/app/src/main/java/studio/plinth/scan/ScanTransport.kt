package studio.plinth.scan

import kotlinx.coroutines.*
import org.json.JSONObject
import studio.plinth.Home
import java.io.*
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.security.MessageDigest
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.random.Random

class ScanTransport private constructor(private val origin: String, private val bearer: String, private val invite: Boolean) {
    class Session internal constructor(val id: String, internal val token: String, val coach: Boolean,
                                       internal val owner: ScanTransport, internal val captureId: String) {
        internal val busy = AtomicBoolean()
        internal var lastCoach: Long? = null
        init { require(id.matches(Regex("[0-9a-f]{32}"))) }
    }
    class Failure(val status: Int) : IOException("Scan request failed (HTTP $status)")
    companion object {
        const val CHUNK = 8 * 1024 * 1024
        fun paired(home: Home): ScanTransport {
            val u = URI(home.base)
            require(u.scheme in setOf("http", "https") && u.host != null && u.userInfo == null &&
                u.rawQuery == null && u.rawFragment == null && u.path in listOf("", "/"))
            return ScanTransport(home.base.trimEnd('/'), home.token, false)
        }
        fun share(link: String): ScanTransport {
            // Never include an invitation in parse errors, logs, HTTP URLs or pairing preferences.
            val u = runCatching { URI(link.trim()) }.getOrNull() ?: error("Invalid scan link")
            require(u.scheme == "https" && u.host != null && u.userInfo == null && u.rawQuery == null)
            val match = Regex("scan=([A-Za-z0-9_-]{43})").matchEntire(u.rawFragment.orEmpty())
            return ScanTransport("https://" + u.rawAuthority, requireNotNull(match).groupValues[1], true)
        }
    }

    private fun open(path: String, token: String) =
        (URL("$origin/api/scans/$path").openConnection() as HttpURLConnection).apply {
            require(token.isNotEmpty() && token.all { it.code in 33..126 })
            connectTimeout = 10_000
            readTimeout = 40_000
            instanceFollowRedirects = false
            useCaches = false
            setRequestProperty("Authorization", "Bearer $token")
        }

    private fun request(path: String, token: String, body: ByteArray? = null, mime: String = "application/json",
                        headers: Map<String, String> = emptyMap(),
                        answered: (HttpURLConnection) -> Unit = {}): JSONObject {
        val c = open(path, token)
        try {
            headers.forEach { (name, value) -> c.setRequestProperty(name, value) }
            if (body != null) {
                c.requestMethod = "POST"
                c.doOutput = true
                c.setRequestProperty("Content-Type", mime)
                c.setFixedLengthStreamingMode(body.size)
                c.outputStream.use { it.write(body) }
            }
            if (c.responseCode !in 200..202) throw Failure(c.responseCode)
            answered(c)
            val data = ByteArrayOutputStream()
            c.inputStream.use { source ->
                val buf = ByteArray(8192)
                while (true) {
                    val n = source.read(buf)
                    if (n < 0) break
                    require(data.size() + n <= 256 * 1024)
                    data.write(buf, 0, n)
                }
            }
            return JSONObject(data.toString("UTF-8"))
        } finally {
            c.disconnect()
        }
    }

    suspend fun createSession(info: JSONObject, allowCoach: Boolean = false): Session = withContext(Dispatchers.IO) {
        val payload = JSONObject()
        for (key in listOf("schemaVersion", "captureId", "device", "sensors", "mode", "buildGoal", "prompt"))
            payload.put(key, info.get(key))
        if (!invite) payload.put("allowCoach", allowCoach)
        val body = payload.toString().toByteArray()
        require(body.size <= 16384)
        val result = request("session", bearer, body)
        require(result.getInt("chunkBytes") == CHUNK)
        val token = if (invite) result.getString("sessionToken") else result.optString("sessionToken", bearer)
        Session(result.getString("id"), token, allowCoach && result.getJSONObject("capabilities").optBoolean("coach"),
            this@ScanTransport, payload.getString("captureId"))
    }

    /** Gives up a session the computer has not committed, so it does not count against its limit. */
    suspend fun cancel(session: Session) = withContext(Dispatchers.IO) {
        require(session.owner === this@ScanTransport)
        val c = open(session.id, session.token)
        try {
            c.requestMethod = "DELETE"
            if (c.responseCode !in 200..204) throw Failure(c.responseCode)
        } finally {
            c.disconnect()
        }
    }

    suspend fun requestCoach(session: Session, telemetry: JSONObject, jpeg: ByteArray): CoachFeedback? =
        withContext(Dispatchers.IO) {
            require(session.owner === this@ScanTransport)
            if (!session.coach || !session.busy.compareAndSet(false, true)) return@withContext null
            try {
                val now = System.nanoTime()
                if (session.lastCoach?.let { now - it < 12_000_000_000L } == true) return@withContext null
                session.lastCoach = now
                val boundary = UUID.randomUUID().toString()
                val json = telemetry.toString().toByteArray()
                require(json.size <= 65536 && jpeg.size < 4 * 1024 * 1024)
                val output = ByteArrayOutputStream()
                fun line(s: String) = output.write((s + "\r\n").toByteArray())
                line("--$boundary")
                line("Content-Disposition: form-data; name=\"telemetry\"")
                line("Content-Type: application/json\r\n")
                output.write(json)
                line("\r\n--$boundary")
                line("Content-Disposition: form-data; name=\"snapshot\"; filename=\"snapshot.jpg\"")
                line("Content-Type: image/jpeg\r\n")
                output.write(jpeg)
                line("\r\n--$boundary--")
                require(output.size() <= 4194304)
                var source = "local"
                val j = request(session.id + "/analyze", session.token, output.toByteArray(),
                    "multipart/form-data; boundary=$boundary") { source = it.getHeaderField("x-coach-source") ?: source }
                fun strings(name: String): List<String> {
                    val values = j.getJSONArray(name)
                    require(values.length() <= 32)
                    return List(values.length()) { values.getString(it).also { s -> require(s.length <= 160) } }
                }
                fun percent(name: String) = j.getInt(name).also { require(it in 0..100) }
                CoachFeedback(percent("completeness"), percent("quality"), strings("missingAngles"), strings("warnings"),
                    j.getString("coachingTip").also { require(it.length <= 320) }, j.getBoolean("readyToFinish"),
                    source.take(16))
            } finally {
                session.busy.set(false)
            }
        }

    private suspend fun retry(failure: IOException, attempts: Int) {
        if (attempts >= 5 || failure is Failure && failure.status !in listOf(408, 409, 429) && failure.status < 500)
            throw failure
        delay((350L shl attempts) + Random.nextLong(200))
    }

    suspend fun uploadBundle(session: Session, scan: SavedScan, progress: (UploadProgress) -> Unit): JSONObject =
        withContext(Dispatchers.IO) {
            require(session.owner === this@ScanTransport && scan.captureId == session.captureId)
            val total = scan.bundle.length()
            require(total == scan.bytes && total in 1..BundleWriter.MAX_BYTES && BundleWriter.digest(scan.bundle) == scan.sha256)
            var failures = 0
            var offset: Long? = null
            var receipt: JSONObject? = null
            RandomAccessFile(scan.bundle, "r").use { file ->
                while (receipt == null) {
                    ensureActive()
                    try {
                        if (offset == null) {
                            val status = request(session.id, session.token)
                            receipt = status.optJSONObject("receipt")
                            if (receipt != null) {
                                progress(UploadProgress(total, total))
                                break
                            }
                            offset = status.getLong("nextOffset")
                        }
                        val start = requireNotNull(offset)
                        require(start in 0 until total && start % CHUNK == 0L)
                        progress(UploadProgress(start, total))
                        val chunk = ByteArray(minOf(CHUNK.toLong(), total - start).toInt())
                        file.seek(start)
                        file.readFully(chunk)
                        val end = start + chunk.size
                        val reply = request(session.id + "/upload", session.token, chunk, "application/octet-stream",
                            mapOf("Content-Range" to "bytes $start-${end-1}/$total", "X-Bundle-SHA256" to scan.sha256,
                                "X-Chunk-SHA256" to MessageDigest.getInstance("SHA-256").digest(chunk).hex()))
                        if (reply.has("designId")) {
                            receipt = reply
                            progress(UploadProgress(total, total))
                        } else {
                            require(reply.getLong("nextOffset") == end && end < total)
                            offset = end
                        }
                        failures = 0
                    } catch (e: IOException) {
                        retry(e, failures++)
                        offset = null // A lost response may already have committed the range.
                    }
                }
            }
            requireNotNull(receipt)
        }

    suspend fun streamServerProgress(session: Session, onProgress: (ServerProgress) -> Unit) = withContext(Dispatchers.IO) {
        require(session.owner === this@ScanTransport)
        var lastId = -1L
        var failures = 0
        while (isActive) {
            val c = open(session.id + "/events", session.token)
            try {
                c.setRequestProperty("Accept", "text/event-stream")
                if (lastId >= 0) c.setRequestProperty("Last-Event-ID", lastId.toString())
                if (c.responseCode != 200) throw Failure(c.responseCode)
                c.inputStream.bufferedReader().use { reader ->
                    var event = "progress"
                    var id: Long? = null
                    val data = StringBuilder()
                    while (isActive) {
                        val line = reader.readLine() ?: throw EOFException()
                        require(line.length <= 65536 && data.length <= 65536)
                        if (line.isNotEmpty()) {
                            val value = line.substringAfter(':', "").removePrefix(" ")
                            when (line.substringBefore(':')) {
                                "id" -> id = value.toLongOrNull()
                                "event" -> event = value
                                "data" -> data.appendLine(value)
                            }
                            continue
                        }
                        if (data.isNotEmpty()) {
                            val j = JSONObject(data.toString())
                            val seq = j.getLong("seq")
                            val current = id ?: seq
                            if (current > lastId || event == "reset") {
                                val p = ServerProgress(event, j.getString("phase"), j.getInt("percent").coerceIn(0,100),
                                    j.optString("detail"), j.optString("designId").takeIf { it.isNotBlank() },
                                    j.getString("runId"), seq, j.optInt("attempt"))
                                onProgress(p)
                                if (p.terminal) return@withContext
                                lastId = current
                                failures = 0
                            }
                        }
                        data.clear()
                        event = "progress"
                        id = null
                    }
                }
            } catch (e: IOException) {
                retry(e, failures++)
            } finally {
                c.disconnect()
            }
        }
    }
}
