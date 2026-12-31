package studio.plinth.scan

import android.opengl.GLSurfaceView
import android.view.View
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.TextView
import androidx.core.widget.doAfterTextChanged
import androidx.lifecycle.lifecycleScope
import com.google.android.material.button.MaterialButton
import com.google.android.material.dialog.MaterialAlertDialogBuilder
import com.google.android.material.textfield.TextInputLayout
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import studio.plinth.R
import java.nio.FloatBuffer
import java.util.Locale
import kotlin.math.roundToInt

/** A saved scan: turn it over, measure it, lock its scale and say what to build from it. */
internal class ReviewScreen(
    private val activity: ScanActivity, private val id: String,
    /** The colored points of the scan just made. A scan from the list is drawn from its saved preview. */
    private var points: Pair<FloatBuffer, Pair<Vec3, Vec3>>?
) : ScanScreen {
    private val colored = points != null
    private var scan: LibraryScan? = null
    private var view: View? = null
    private var surface: GLSurfaceView? = null
    private var renderer: ScanRenderer? = null
    private var resumed = false
    private var loaded = false
    private var goal = BuildGoal.CLONE_MESH
    private var prompt = ""
    private var clearance = "0.3"
    private var caliper: CaliperCalibration? = null
    private var picks: List<Vec3> = emptyList()
    private var calibrating = false
    private var known = ""
    private var confidence = false

    private val loading = activity.lifecycleScope.launch {
        val (found, preview) = withContext(Dispatchers.IO) {
            val found = activity.library.load(id)
            found to (points ?: found?.let { activity.library.points(id) })
        }
        if (found == null) return@launch activity.show(HomeScreen(activity))
        scan = found
        points = preview
        goal = found.goal
        prompt = found.prompt
        caliper = found.caliper
        found.clearanceMm?.let { clearance = it.toString() }
        loaded = true
        fill()
        publish()
        render()
    }

    override fun resume() {
        resumed = true
        surface?.onResume()
    }

    override fun pause() {
        resumed = false
        surface?.onPause()
    }

    override fun close() {
        loading.cancel()
        // The view itself goes with the next stage's layout, which ends its drawing thread.
    }

    override fun back() {
        if (calibrating) stopCalibrating() else activity.show(HomeScreen(activity))
    }

    private fun <T : View> find(id: Int): T = requireNotNull(view).findViewById(id)

    override fun build() {
        val root = activity.stage(R.layout.scan_review)
        view = root
        val model = GLSurfaceView(activity)
        val drawer = ScanRenderer({ selected ->
            model.post {
                if (surface === model) {
                    picks = selected
                    render()
                }
            }
        }, {
            model.post { activity.say(activity.getString(R.string.scan_review_no_preview)) }
        })
        drawer.orbit = true
        drawer.confidenceColors = confidence
        drawer.attach(model)
        model.contentDescription = activity.getString(R.string.scan_review_gestures)
        root.findViewById<FrameLayout>(R.id.reviewModel).addView(model,
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT)
        surface = model
        renderer = drawer
        if (!resumed) model.onPause()

        fun click(id: Int, act: () -> Unit) = root.findViewById<View>(id).setOnClickListener { act() }
        click(R.id.reviewBack) { back() }
        click(R.id.reviewDelete) { delete() }
        click(R.id.viewRgb) { colors(false) }
        click(R.id.viewConfidence) { colors(true) }
        click(R.id.unitMm) { units(false) }
        click(R.id.unitIn) { units(true) }
        click(R.id.calibrateStart) { startCalibrating() }
        click(R.id.calibrateCancel) { stopCalibrating() }
        click(R.id.calibrateApply) { applyCalibration() }
        click(R.id.calibrateClear) {
            caliper = null
            stopCalibrating()
        }
        click(R.id.goalMesh) { goal(BuildGoal.CLONE_MESH) }
        click(R.id.goalCad) { goal(BuildGoal.CLONE_CAD) }
        click(R.id.goalAround) { goal(BuildGoal.BUILD_AROUND) }
        click(R.id.reviewTarget) { activity.chooseTarget() }
        click(R.id.reviewSend) { send() }
        fill()
        root.findViewById<EditText>(R.id.promptInput).doAfterTextChanged {
            prompt = it.toString()
            find<TextInputLayout>(R.id.promptField).error = null
        }
        root.findViewById<EditText>(R.id.clearanceInput).doAfterTextChanged {
            clearance = it.toString()
            find<TextInputLayout>(R.id.clearanceField).error = null
        }
        root.findViewById<EditText>(R.id.calibrateInput).doAfterTextChanged {
            known = it.toString()
            find<TextInputLayout>(R.id.calibrateField).error = null
        }
        publish()
        drawer.select(picks)
        targetChanged()
        render()
    }

    private fun fill() {
        if (view == null) return
        find<EditText>(R.id.promptInput).setText(prompt)
        find<EditText>(R.id.clearanceInput).setText(clearance)
        find<EditText>(R.id.calibrateInput).setText(known)
    }

    private fun publish() {
        val (buffer, extents) = points ?: return
        renderer?.publish(buffer, extents)
    }

    override fun targetChanged() {
        if (view == null) return
        activity.showTarget(find(R.id.targetIcon), find(R.id.targetName))
        find<MaterialButton>(R.id.reviewSend).setText(
            if (activity.target == null) R.string.scan_choose_target else R.string.scan_send)
    }

    private fun colors(on: Boolean) {
        confidence = on
        renderer?.confidenceColors = on
        render()
    }

    private fun units(inches: Boolean) {
        if (activity.inches == inches) return
        activity.inches = inches
        render()
    }

    private fun goal(next: BuildGoal) {
        goal = next
        render()
    }

    private fun clearPicks() {
        picks = emptyList()
        renderer?.select(picks)
    }

    private fun startCalibrating() {
        calibrating = true
        known = ""
        clearPicks()
        find<EditText>(R.id.calibrateInput).setText("")
        render()
    }

    private fun stopCalibrating() {
        calibrating = false
        clearPicks()
        render()
    }

    private fun applyCalibration() {
        if (picks.size != 2) return
        val field = find<TextInputLayout>(R.id.calibrateField)
        val value = known.trim().replace(',', '.').toDoubleOrNull()
        if (value == null || value <= 0) {
            field.error = activity.getString(R.string.scan_calibrate_number)
            return
        }
        val millimetres = if (activity.inches) value * 25.4 else value
        val reference = runCatching { CaliperCalibration(picks[0], picks[1], millimetres) }.getOrNull()
        if (reference == null) {
            field.error = activity.getString(R.string.scan_calibrate_close)
            return
        }
        val lock = Calibration.fit(listOf(reference))
        if (lock.scale !in .25..4.0) {
            field.error = activity.getString(R.string.scan_calibrate_range)
            return
        }
        val accept = {
            caliper = reference
            stopCalibrating()
        }
        if (!lock.needsConfirmation) return accept()
        val shift = ((lock.scale - 1) * 100).roundToInt()
        MaterialAlertDialogBuilder(activity)
            .setTitle(activity.getString(R.string.scan_shift_title, if (shift > 0) "+$shift%" else "$shift%"))
            .setMessage(R.string.scan_shift_text)
            .setNegativeButton(R.string.cancel, null)
            .setPositiveButton(R.string.scan_shift_apply) { _, _ -> accept() }.show()
    }

    private fun delete() {
        MaterialAlertDialogBuilder(activity).setTitle(R.string.scan_delete_title).setMessage(R.string.scan_delete_text)
            .setNegativeButton(R.string.cancel, null)
            .setPositiveButton(R.string.scan_delete_confirm) { _, _ ->
                activity.library.delete(id)
                activity.show(HomeScreen(activity))
            }.show()
    }

    private fun send() {
        val current = scan ?: return
        val target = activity.target ?: return activity.chooseTarget()
        var fit: Fit? = null
        if (goal == BuildGoal.BUILD_AROUND) {
            if (prompt.isBlank()) {
                find<TextInputLayout>(R.id.promptField).error = activity.getString(R.string.scan_prompt_missing)
                return
            }
            val gap = clearance.trim().replace(',', '.').toDoubleOrNull()
            if (gap == null || gap !in 0.0..1000.0) {
                find<TextInputLayout>(R.id.clearanceField).error = activity.getString(R.string.scan_clearance_invalid)
                return
            }
            fit = Fit(listOf(current.bounds), gap, FIT_TOLERANCE_MM)
        }
        val words = if (goal == BuildGoal.CLONE_MESH) "" else prompt.trim()
        val request = SendRequest(id, goal, words, caliper, fit, target)
        activity.show(FinishScreen(activity, ScanSend(activity.library, request)))
    }

    private fun render() {
        if (view == null) return
        val inches = activity.inches
        val scale = caliper?.scale ?: 1.0

        find<TextView>(R.id.reviewStatus).apply {
            say(activity.getString(if (!loaded) R.string.scan_review_loading else R.string.scan_review_no_preview))
            showIf(!loaded || points == null)
        }
        find<View>(R.id.reviewViews).showIf(colored)
        find<View>(R.id.viewRgb).isSelected = !confidence
        find<View>(R.id.viewConfidence).isSelected = confidence
        find<View>(R.id.unitMm).isSelected = !inches
        find<View>(R.id.unitIn).isSelected = inches

        scan?.let {
            val (length, width, height) = ScanLibrary.sides(it.dimensionsMm * scale)
            find<TextView>(R.id.dimLength).say(ScanLibrary.short(length, inches))
            find<TextView>(R.id.dimWidth).say(ScanLibrary.short(width, inches))
            find<TextView>(R.id.dimHeight).say(ScanLibrary.short(height, inches))
        }

        find<TextView>(R.id.scaleStatus).apply {
            say(caliper?.let { activity.getString(R.string.scan_scale_locked, String.format(Locale.US, "%.4f", it.scale)) }
                ?: activity.getString(R.string.scan_scale_none))
            lamp(if (caliper != null) R.color.scan_green else R.color.scan_amber)
        }
        val measured = if (picks.size == 2) Calibration.format((picks[1] - picks[0]).length() * 1000 * scale, inches) else null
        find<View>(R.id.calibrateStart).showIf(!calibrating)
        find<View>(R.id.calibrateCard).showIf(calibrating)
        find<View>(R.id.calibrateClear).showIf(caliper != null)
        find<TextView>(R.id.calibrateMeasured).apply {
            say(measured?.let { activity.getString(R.string.scan_calibrate_measured, it) }.orEmpty())
            showIf(measured != null)
        }
        find<TextInputLayout>(R.id.calibrateField).apply {
            hint = activity.getString(if (inches) R.string.scan_calibrate_in else R.string.scan_calibrate_mm)
            showIf(picks.size == 2)
        }
        find<MaterialButton>(R.id.calibrateApply).apply {
            isEnabled = picks.size == 2
            alpha = if (isEnabled) 1f else .4f
        }
        find<TextView>(R.id.reviewHint).say(when {
            calibrating && picks.isEmpty() -> activity.getString(R.string.scan_review_tap_a)
            calibrating && picks.size == 1 -> activity.getString(R.string.scan_review_tap_b)
            measured != null -> activity.getString(R.string.scan_calibrate_measured, measured)
            else -> activity.getString(R.string.scan_review_gestures)
        })

        find<View>(R.id.goalMesh).isSelected = goal == BuildGoal.CLONE_MESH
        find<View>(R.id.goalCad).isSelected = goal == BuildGoal.CLONE_CAD
        find<View>(R.id.goalAround).isSelected = goal == BuildGoal.BUILD_AROUND
        find<View>(R.id.clearanceField).showIf(goal == BuildGoal.BUILD_AROUND)
        find<TextInputLayout>(R.id.promptField).apply {
            hint = activity.getString(if (goal == BuildGoal.BUILD_AROUND) R.string.scan_prompt_around
                else R.string.scan_prompt_optional)
            showIf(goal != BuildGoal.CLONE_MESH)
        }
        find<View>(R.id.reviewSend).apply {
            isEnabled = loaded
            showIf(!calibrating)
        }
    }

    private companion object {
        /** How closely the mating faces must meet the scanned ones. */
        const val FIT_TOLERANCE_MM = 0.2
    }
}
