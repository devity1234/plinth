package studio.plinth.scan

import android.view.View
import android.view.WindowManager
import android.widget.TextView
import androidx.lifecycle.lifecycleScope
import com.google.android.material.dialog.MaterialAlertDialogBuilder
import com.google.android.material.progressindicator.LinearProgressIndicator
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import studio.plinth.R

/** From the saved bundle to a finished design, in five measured steps. */
internal class FinishScreen(private val activity: ScanActivity, private val send: ScanSend) : ScanScreen {
    private var view: View? = null
    private var state = SendState()

    init {
        activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        send.start(activity.lifecycleScope)
    }

    private val watching = activity.lifecycleScope.launch(Dispatchers.Main) {
        send.state.collect {
            state = it
            render()
        }
    }

    override fun build() {
        val root = activity.stage(R.layout.scan_finish)
        view = root
        root.findViewById<View>(R.id.finishOpen).setOnClickListener { state.designId?.let(activity::openInPlinth) }
        root.findViewById<View>(R.id.finishRetry).setOnClickListener { send.start(activity.lifecycleScope) }
        root.findViewById<View>(R.id.finishDone).setOnClickListener { back() }
        render()
    }

    override fun back() {
        val leave = { activity.show(HomeScreen(activity)) }
        if (!state.running || state.delivered) return leave()
        MaterialAlertDialogBuilder(activity).setTitle(R.string.scan_leave_title).setMessage(R.string.scan_leave_text)
            .setNegativeButton(R.string.scan_stay, null)
            .setPositiveButton(R.string.scan_leave) { _, _ -> leave() }.show()
    }

    override fun close() {
        watching.cancel()
        send.cancel()
        activity.window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    private fun render() {
        val root = view ?: return
        val s = state
        fun text(id: Int) = root.findViewById<TextView>(id)

        root.findViewById<PrecisionCubeView>(R.id.finishCube).outcome = s.end
        text(R.id.finishTitle).say(activity.getString(when {
            s.end == SendEnd.DONE -> R.string.scan_finished
            s.end == SendEnd.REVIEW -> R.string.scan_needs_review
            s.end == SendEnd.FAILED -> R.string.scan_send_failed
            s.delivered -> R.string.scan_reconstructing
            else -> R.string.scan_finishing
        }))
        text(R.id.finishPercent).say(activity.getString(R.string.scan_percent, s.percent))
        text(R.id.finishPercent).setTextColor(
            activity.getColor(if (s.end == SendEnd.DONE) R.color.scan_green else R.color.scan_text))
        root.findViewById<LinearProgressIndicator>(R.id.finishProgress).apply {
            if (progress != s.percent) setProgressCompat(s.percent, true)
            setIndicatorColor(activity.getColor(if (s.end == SendEnd.DONE) R.color.scan_green else R.color.scan_red))
        }
        val elsewhere = s.delivered && send.target is ScanTarget.Link
        text(R.id.finishDetail).say(if (elsewhere && s.end != null) activity.getString(R.string.scan_link_done) else s.detail)

        val rows = listOf(R.id.phaseBundle, R.id.phaseUpload, R.id.phaseFusion, R.id.phaseCleanup, R.id.phaseAudit)
        rows.forEachIndexed { index, id ->
            val at = s.phase.ordinal
            val done = s.end == SendEnd.DONE || index < at
            val failed = index == at && (s.end == SendEnd.FAILED)
            val active = index == at && !done && !failed
            text(id).apply {
                setCompoundDrawablesRelativeWithIntrinsicBounds(when {
                    done -> R.drawable.ic_scan_done
                    failed -> R.drawable.ic_scan_failed
                    active -> R.drawable.ic_scan_active
                    else -> R.drawable.ic_scan_pending
                }, 0, 0, 0)
                setTextColor(activity.getColor(if (done || active || failed) R.color.scan_text else R.color.scan_muted))
                isSelected = active
            }
        }

        text(R.id.finishError).apply {
            say(s.error.orEmpty())
            showIf(s.error != null)
        }
        root.findViewById<View>(R.id.finishOpen).showIf(s.designId != null && activity.canOpen(send.target))
        root.findViewById<View>(R.id.finishRetry)
            .showIf(!s.running && s.error != null && !(s.delivered && s.end == SendEnd.FAILED))
    }
}
