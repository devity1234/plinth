package studio.plinth.scan

import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import studio.plinth.Home
import java.io.IOException
import java.net.URI

/** Where a scan is sent: a computer this phone is paired with, or one that handed out an upload link. */
sealed class ScanTarget {
    abstract val label: String
    abstract fun transport(): ScanTransport

    data class Paired(val home: Home) : ScanTarget() {
        override val label = URI(home.base).host.orEmpty()
        override fun transport() = ScanTransport.paired(home)
    }

    /** Held in memory only: the link is a secret that stops working after a while. */
    class Link private constructor(private val url: String, override val label: String) : ScanTarget() {
        override fun transport() = ScanTransport.share(url)

        companion object {
            /** Null when the text is not an upload link. */
            fun read(text: String): Link? = runCatching {
                ScanTransport.share(text)
                Link(text.trim(), URI(text.trim()).host)
            }.getOrNull()
        }
    }
}

/** What the person chose on the review screen. */
data class SendRequest(
    val scanId: String, val goal: BuildGoal, val prompt: String, val caliper: CaliperCalibration?,
    val fit: Fit?, val target: ScanTarget
)

enum class SendPhase { BUNDLE, UPLOAD, FUSION, CLEANUP, AUDIT }
enum class SendEnd { DONE, REVIEW, FAILED }

data class SendState(
    val percent: Int = 0, val phase: SendPhase = SendPhase.BUNDLE, val detail: String = "",
    val designId: String? = null, val end: SendEnd? = null, val error: String? = null,
    /** The computer has all of the scan; losing the connection no longer loses anything. */
    val delivered: Boolean = false, val running: Boolean = false
) {
    companion object {
        private val words = listOf(
            SendPhase.AUDIT to Regex("audit|metrolog|deviat|model|design|build|print|slic|mesh|angle|\\bai\\b"),
            SendPhase.CLEANUP to Regex("clean|feature|repair|extract|preview"),
            SendPhase.FUSION to Regex("fus|tsdf|reconstruct|normali|calibrat|start"),
            SendPhase.UPLOAD to Regex("upload|transfer|receiv|valid|manifest")
        )

        /** The computer's word for what it is doing wins over the number, which never goes back. */
        fun phaseOf(phase: String, percent: Int): SendPhase {
            val name = phase.lowercase()
            return words.firstOrNull { it.second.containsMatchIn(name) }?.first ?: when {
                percent < 20 -> SendPhase.UPLOAD
                percent < 45 -> SendPhase.FUSION
                percent < 55 -> SendPhase.CLEANUP
                else -> SendPhase.AUDIT
            }
        }
    }
}

/**
 * Takes one saved scan to the computer and follows it there. [retry] continues where the last
 * attempt stopped: the same session, and only the ranges the computer does not have.
 */
class ScanSend(private val library: ScanLibrary, private val request: SendRequest) {
    private val mutable = MutableStateFlow(SendState())
    val state = mutable.asStateFlow()
    private var job: Job? = null
    private var saved: SavedScan? = null
    private var client: ScanTransport? = null
    private var session: ScanTransport.Session? = null

    val target get() = request.target

    fun start(scope: CoroutineScope) {
        if (job?.isActive == true) return
        mutable.update { it.copy(error = null, end = null, running = true) }
        job = scope.launch {
            try {
                run()
            } catch (e: CancellationException) {
                throw e
            } catch (e: ScanTransport.Failure) {
                // A session the computer no longer honours cannot be continued.
                if (e.status in listOf(401, 403, 404, 410)) session = null
                fail(explain(e.status))
            } catch (_: IOException) {
                fail("The computer does not answer. Check that Plinth is open there, then retry.")
            } catch (_: Exception) {
                fail("This scan could not be sent. Check free storage and the link, then retry.")
            } finally {
                mutable.update { it.copy(running = false) }
            }
        }
    }

    fun cancel() {
        job?.cancel()
    }

    private fun fail(message: String) = mutable.update {
        if (it.delivered) it.copy(error = "The computer has your scan. Live progress stopped — follow it there.")
        else it.copy(error = message, end = SendEnd.FAILED)
    }

    private fun explain(status: Int) = when (status) {
        401, 403 -> if (request.target is ScanTarget.Link) "This upload link is used or no longer valid. Ask for a new one."
            else "The computer refused this phone. Pair it again in Plinth."
        404, 410 -> if (request.target is ScanTarget.Link) "This upload link expired. Ask for a new one."
            else "The computer let this upload expire. Retry to start it again."
        409 -> "The computer already has a different version of this scan."
        413 -> "This scan is larger than the computer accepts."
        422 -> "The computer could not read this scan. Capture it again."
        429 -> "Too many scans are waiting on the computer. Finish or remove one there."
        else -> "The computer answered with an error ($status). Retry in a moment."
    }

    private fun step(percent: Int, phase: SendPhase, detail: String) = mutable.update {
        it.copy(percent = maxOf(it.percent, percent.coerceIn(0, 100)), phase = maxOf(it.phase, phase), detail = detail)
    }

    private suspend fun run() {
        val (id, goal, prompt, caliper, fit) = request
        step(1, SendPhase.BUNDLE, "Packing the scan and computing SHA-256")
        var scan = saved ?: withContext(Dispatchers.IO) { library.prepare(id, goal, prompt, caliper, fit) }
        saved = scan
        step(3, SendPhase.UPLOAD, "Connecting to ${request.target.label}")
        val transport = client ?: request.target.transport().also { client = it }
        suspend fun open() = transport.createSession(withContext(Dispatchers.IO) { BundleWriter.readManifest(scan.bundle) })
        val current = session ?: try {
            open()
        } catch (e: ScanTransport.Failure) {
            if (e.status != 409) throw e
            scan = withContext(Dispatchers.IO) { library.renew(scan.captureId, goal, prompt, caliper, fit) }
            saved = scan
            open()
        }
        session = current
        val receipt = transport.uploadBundle(current, scan) { p ->
            step(3 + p.percent * 12 / 100, SendPhase.UPLOAD, "Uploading ${p.received / 1048576} of ${(p.total + 1048575) / 1048576} MB")
        }
        withContext(Dispatchers.IO) { library.sent(scan) }
        mutable.update {
            it.copy(delivered = true, designId = receipt.optString("designId").takeIf { d -> d.isNotBlank() })
        }
        step(16, SendPhase.UPLOAD, "The computer has the scan")
        transport.streamServerProgress(current) { p ->
            val end = when (p.event) {
                "done" -> SendEnd.DONE
                "review" -> SendEnd.REVIEW
                "failed", "cancelled" -> SendEnd.FAILED
                else -> null
            }
            mutable.update { it.copy(designId = p.designId ?: it.designId) }
            if (end == SendEnd.FAILED) mutable.update {
                it.copy(end = end, error = p.detail.ifBlank { "The computer could not finish this scan." })
            } else {
                step(if (end == SendEnd.DONE) 100 else p.percent, SendState.phaseOf(p.phase, p.percent), p.detail)
                if (end != null) mutable.update { it.copy(end = end) }
            }
        }
    }
}
