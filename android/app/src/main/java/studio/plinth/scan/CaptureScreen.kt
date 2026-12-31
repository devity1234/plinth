package studio.plinth.scan

import android.content.Intent
import android.content.res.ColorStateList
import android.net.Uri
import android.opengl.GLSurfaceView
import android.provider.Settings
import android.view.HapticFeedbackConstants
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.TextView
import androidx.camera.view.PreviewView
import androidx.lifecycle.lifecycleScope
import com.google.android.material.button.MaterialButton
import com.google.android.material.dialog.MaterialAlertDialogBuilder
import com.google.android.material.progressindicator.LinearProgressIndicator
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import studio.plinth.R
import java.text.NumberFormat
import kotlin.math.abs

/** The live view: camera, what was scanned so far, and where to look next. */
internal class CaptureScreen(private val activity: ScanActivity, private val mode: ScanMode) : ScanScreen {
    private enum class Look { RGB, CONFIDENCE, CLEAN }

    // A renderer can be set on a surface only once, so every scan gets its own views.
    private val preview = PreviewView(activity).apply {
        implementationMode = PreviewView.ImplementationMode.COMPATIBLE
        visibility = View.GONE
    }
    private val surface = GLSurfaceView(activity).apply {
        preserveEGLContextOnPause = true
        visibility = View.GONE
    }
    private val controller: ScanSessionController
    private var view: View? = null
    private var state = ScanState()
    private var look = Look.CONFIDENCE
    private var clipTable = mode != ScanMode.AREA
    private var under: Underside? = null
    private var coach = false
    private var finishing = false
    private var sawSaving = false
    private var asked = false
    private var refused = false
    private var arReady = false
    private var keyframes = 0
    private var resumed = false

    init {
        activity.cameraHolder.addView(preview, FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT)
        activity.cameraHolder.addView(surface, FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT)
        controller = ScanSessionController(activity, surface, preview, mode)
    }

    // Dispatched rather than immediate: the controller reports its camera before it has set up the surface.
    private val watching = activity.lifecycleScope.launch(Dispatchers.Main) {
        controller.state.collect(::update)
    }

    override fun resume() {
        resumed = true
        controller.resume()
    }

    override fun pause() {
        resumed = false
        controller.pause()
    }

    override fun close() {
        watching.cancel()
        controller.close()
        activity.cameraHolder.removeView(surface)
        activity.cameraHolder.removeView(preview)
        activity.window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    fun permission(granted: Boolean) {
        refused = !granted
        if (granted && resumed) controller.resume()
        render()
    }

    override fun back() {
        when {
            under != null -> cancelAlignment()
            state.voxelCount == 0 && state.keyframes == 0 -> discard { activity.show(HomeScreen(activity)) }
            // Reference photos stay on the phone, so there is nothing to warn about.
            photosOnly() -> activity.show(HomeScreen(activity))
            else -> confirmDiscard { activity.show(HomeScreen(activity)) }
        }
    }

    private fun confirmDiscard(after: () -> Unit) {
        MaterialAlertDialogBuilder(activity).setTitle(R.string.scan_discard_title).setMessage(R.string.scan_discard_text)
            .setNegativeButton(R.string.scan_keep, null)
            .setPositiveButton(R.string.scan_discard) { _, _ -> discard(after) }.show()
    }

    private fun discard(after: () -> Unit) {
        watching.cancel()
        controller.discard()
        after()
    }

    private fun photosOnly() = state.capability == CaptureCapability.CAMERAX_FALLBACK ||
        state.capability == CaptureCapability.ARCORE_RGB_ONLY

    private fun <T : View> find(id: Int): T = requireNotNull(view).findViewById(id)

    override fun build() {
        val root = activity.stage(R.layout.scan_capture)
        view = root
        activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        controller.updateRotation()
        fun click(id: Int, act: () -> Unit) = root.findViewById<View>(id).setOnClickListener { act() }
        click(R.id.hudClose) { back() }
        click(R.id.viewRgb) { look(Look.RGB) }
        click(R.id.viewConfidence) { look(Look.CONFIDENCE) }
        click(R.id.viewClean) { look(Look.CLEAN) }
        click(R.id.hudShutter) { controller.capture(!state.capturing) }
        click(R.id.hudFinish) { finishTapped() }
        click(R.id.toolReset) {
            val again = { activity.show(CaptureScreen(activity, mode)) }
            if (state.voxelCount == 0 && state.keyframes == 0) discard(again) else confirmDiscard(again)
        }
        click(R.id.toolFlip) { startAlignment() }
        click(R.id.toolTable) {
            clipTable = !clipTable
            controller.clipTable(clipTable)
            activity.say(activity.getString(if (clipTable) R.string.scan_table_on else R.string.scan_table_off))
            render()
        }
        click(R.id.toolCoach) { toggleCoach() }
        click(R.id.hudAllow) { askOrOpenSettings() }

        click(R.id.alignToward) { align { it.copy(sideways = false) } }
        click(R.id.alignSideways) { align { it.copy(sideways = true) } }
        click(R.id.alignLeft) { align { it.nudge(rightMm = -2.0) } }
        click(R.id.alignRight) { align { it.nudge(rightMm = 2.0) } }
        click(R.id.alignNear) { align { it.nudge(awayMm = -2.0) } }
        click(R.id.alignFar) { align { it.nudge(awayMm = 2.0) } }
        click(R.id.alignUp) { align { it.nudge(upMm = 2.0) } }
        click(R.id.alignDown) { align { it.nudge(upMm = -2.0) } }
        click(R.id.alignCcw) { align { it.turn(3.0) } }
        click(R.id.alignCw) { align { it.turn(-3.0) } }
        click(R.id.alignCancel) { cancelAlignment() }
        click(R.id.alignLock) { lockAlignment() }
        render()
    }

    /** After two refusals Android no longer shows the question, so only the settings are left. */
    private fun blocked() = refused && !activity.shouldShowRequestPermissionRationale(android.Manifest.permission.CAMERA)

    private fun askOrOpenSettings() {
        if (blocked()) {
            activity.openOutside(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", activity.packageName, null)))
        } else {
            asked = true
            activity.askForCamera()
        }
    }

    private fun look(next: Look) {
        look = next
        controller.overlay(next != Look.CLEAN)
        controller.confidenceColors(next == Look.CONFIDENCE)
        render()
    }

    private fun update(next: ScanState) {
        state = next
        val ar = next.capability == CaptureCapability.ARCORE_DEPTH || next.capability == CaptureCapability.ARCORE_RGB_ONLY
        surface.showIf(ar)
        preview.showIf(next.capability == CaptureCapability.CAMERAX_FALLBACK)
        if (ar && !arReady) {
            arReady = true
            controller.clipTable(clipTable)
            look(look)
        }
        if (next.needsPermission && !asked) {
            asked = true
            activity.askForCamera()
        }
        if (next.keyframes > keyframes) surface.rootView.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
        keyframes = next.keyframes
        if (coach && !next.connected && next.error != null) coach = false
        render()

        if (!finishing) return
        sawSaving = sawSaving || next.saving
        if (next.finished != null) {
            finishing = false
            review(next)
        } else if (!next.saving && (sawSaving || next.error != null)) {
            finishing = false
            activity.say(next.error ?: activity.getString(R.string.scan_save_failed))
        }
    }

    private fun review(done: ScanState) {
        val id = requireNotNull(done.finished).captureId
        controller.endCoaching()
        activity.lifecycleScope.launch {
            val points = controller.points()
            withContext(Dispatchers.IO) { activity.library.remember(id, done.coverage.overallPercent, done.dimensionsMm) }
            // Not when the person left this scan in the meantime.
            if (watching.isActive) activity.show(ReviewScreen(activity, id, points))
        }
    }

    private fun finishTapped() {
        if (photosOnly()) return activity.show(HomeScreen(activity))
        if (state.coverage.overallPercent >= 60) return finishNow()
        val resumeCapture = state.capturing
        controller.capture(false)
        MaterialAlertDialogBuilder(activity)
            .setTitle(activity.getString(R.string.scan_low_title, state.coverage.overallPercent))
            .setMessage(R.string.scan_low_text)
            .setNegativeButton(R.string.scan_keep) { _, _ -> if (resumeCapture) controller.capture(true) }
            .setOnCancelListener { if (resumeCapture) controller.capture(true) }
            .setPositiveButton(R.string.scan_finish_anyway) { _, _ -> finishNow() }.show()
    }

    private fun finishNow() {
        finishing = true
        sawSaving = false
        controller.capture(false)
        controller.save()
    }

    private fun toggleCoach() {
        if (coach) {
            coach = false
            controller.endCoaching()
            activity.say(activity.getString(R.string.scan_coach_off))
            return render()
        }
        val target = activity.target as? ScanTarget.Paired
            ?: return activity.say(activity.getString(R.string.scan_coach_needs_computer))
        MaterialAlertDialogBuilder(activity).setTitle(R.string.scan_coach_title)
            .setMessage(activity.getString(R.string.scan_coach_text, target.label))
            .setNegativeButton(R.string.cancel, null)
            .setPositiveButton(R.string.scan_coach_allow) { _, _ ->
                coach = true
                controller.connect(target.transport(), allowCoach = true)
                activity.say(activity.getString(R.string.scan_coach_on))
                render()
            }.show()
    }

    // ---- underside

    private fun startAlignment() {
        controller.capture(false)
        if (!controller.idle) return activity.say(activity.getString(R.string.scan_busy))
        val proposal = Underside(controller.objectCenter, state.heading?.first ?: 0.0)
        under = proposal
        // The outline is what gets lined up, so it shows even from Clean View.
        controller.overlay(true)
        controller.previewUnderside(proposal.pose())
        render()
    }

    private fun align(change: (Underside) -> Underside) {
        val proposal = change(under ?: return)
        under = proposal
        controller.previewUnderside(proposal.pose())
        render()
    }

    private fun cancelAlignment() {
        under = null
        controller.previewUnderside(null)
        look(look)
    }

    private fun lockAlignment() {
        val pose = under?.pose() ?: return
        if (!controller.idle) return activity.say(activity.getString(R.string.scan_busy))
        under = null
        // The camera can have failed while the part was being lined up.
        if (runCatching { controller.beginUnderside(pose.translation, pose.xyzw) }.isFailure) controller.previewUnderside(null)
        look(look)
    }

    // ---- what is on screen

    private fun render() {
        if (view == null) return
        val s = state
        val depth = s.capability == CaptureCapability.ARCORE_DEPTH
        val photos = photosOnly()
        val count = NumberFormat.getIntegerInstance()
        val aligning = under != null

        find<TextView>(R.id.hudTitle).say(
            if (photos) activity.getString(R.string.scan_count_photos, count.format(s.references.size))
            else activity.getString(HomeScreen.modeName(mode)))
        for ((id, value) in listOf(R.id.viewRgb to Look.RGB, R.id.viewConfidence to Look.CONFIDENCE, R.id.viewClean to Look.CLEAN)) {
            find<View>(id).isSelected = look == value
        }
        find<View>(R.id.hudViews).showIf(depth)

        val percent = if (photos) 0 else s.coverage.percent
        find<TextView>(R.id.hudPercent).say(activity.getString(R.string.scan_percent, percent))
        find<TextView>(R.id.hudPercent).setTextColor(activity.getColor(if (percent == 100) R.color.scan_green else R.color.scan_text))
        find<LinearProgressIndicator>(R.id.hudProgress).apply {
            if (progress != percent) setProgressCompat(percent, true)
            setIndicatorColor(activity.getColor(if (percent == 100) R.color.scan_green else R.color.scan_red))
        }
        find<TextView>(R.id.hudCounts).say(activity.getString(R.string.scan_counts, count.format(s.voxelCount),
            (s.coverage.confirmed * 100).toInt()))
        find<TextView>(R.id.hudDims).say(s.dimensionsMm?.let {
            activity.getString(R.string.scan_dims_live, ScanLibrary.line(it, activity.inches))
        } ?: activity.getString(R.string.scan_dims_waiting))

        val banner = when {
            s.error != null -> s.error
            s.installing -> activity.getString(R.string.scan_installing)
            s.capability == CaptureCapability.CAMERAX_FALLBACK -> activity.getString(R.string.scan_fallback_banner)
            s.capability == CaptureCapability.ARCORE_RGB_ONLY -> activity.getString(R.string.scan_rgb_only_banner)
            else -> null
        }
        find<TextView>(R.id.hudBanner).apply {
            say(banner.orEmpty())
            showIf(banner != null && !aligning)
        }
        find<View>(R.id.hudProgressCard).showIf(depth && !aligning)
        find<View>(R.id.hudPermission).showIf(s.needsPermission)
        find<MaterialButton>(R.id.hudAllow).text =
            activity.getString(if (blocked()) R.string.scan_permission_settings else R.string.scan_permission_allow)
        find<View>(R.id.hudReticle).showIf(depth && s.voxelCount == 0 && !s.needsPermission)

        val guide = guidance(s)
        find<View>(R.id.hudRadarBox).showIf(depth && !aligning && s.voxelCount > 0)
        find<CoverageRadarView>(R.id.hudRadar).apply {
            show(s.coverage.bins, s.flipped, s.heading, s.coverage.next)
            contentDescription = activity.getString(R.string.scan_radar, guide)
        }
        find<TextView>(R.id.hudGuide).say(guide)

        telemetry(s, depth)
        coachLine(s)
        find<View>(R.id.hudCoach).showIf(!aligning && !s.needsPermission)
        find<View>(R.id.chipDepth).let { (it.parent.parent as View).showIf(!aligning && !s.needsPermission) }
        find<View>(R.id.chipPass).showIf(depth)

        find<View>(R.id.hudControls).showIf(!aligning && !s.needsPermission)
        find<View>(R.id.hudAlign).showIf(aligning)
        find<View>(R.id.alignToward).isSelected = under?.sideways == false
        find<View>(R.id.alignSideways).isSelected = under?.sideways == true
        for ((id, on) in listOf(R.id.alignToward to (under?.sideways == false), R.id.alignSideways to (under?.sideways == true))) {
            find<MaterialButton>(id).strokeColor =
                ColorStateList.valueOf(activity.getColor(if (on) R.color.scan_red else R.color.scan_line))
        }

        find<ImageButton>(R.id.hudShutter).apply {
            val photo = s.capability == CaptureCapability.CAMERAX_FALLBACK
            setImageResource(when {
                photo -> R.drawable.ic_scan_camera
                s.capturing -> R.drawable.ic_scan_pause
                else -> R.drawable.ic_scan_play
            })
            contentDescription = activity.getString(when {
                photo -> R.string.scan_photo
                s.capturing -> R.string.scan_pause
                else -> R.string.scan_start
            })
            enable(this, s.capability != CaptureCapability.UNAVAILABLE && !s.saving && !s.needsPermission)
        }
        find<MaterialButton>(R.id.hudFinish).apply {
            text = activity.getString(when {
                s.saving -> R.string.scan_saving
                photos -> R.string.scan_finish_photos
                else -> R.string.scan_finish
            })
            val ready = !s.saving && (if (photos) true else s.voxelCount > 0)
            isEnabled = ready
            alpha = if (ready) 1f else .4f
            backgroundTintList = ColorStateList.valueOf(activity.getColor(when {
                !ready -> R.color.scan_card_raised
                percent == 100 -> R.color.scan_green
                else -> R.color.scan_red
            }))
        }
        enable(find(R.id.toolReset), !s.saving)
        enable(find(R.id.toolFlip), depth && s.voxelCount > 0 && !s.flipped && !s.saving)
        enable(find(R.id.toolTable), depth)
        tint(find(R.id.toolTable), depth && clipTable)
        enable(find(R.id.toolCoach), depth)
        tint(find(R.id.toolCoach), coach)
    }

    private fun enable(button: ImageButton, on: Boolean) {
        button.isEnabled = on
        button.alpha = if (on) 1f else .35f
    }

    private fun tint(button: ImageButton, on: Boolean) {
        button.isSelected = on
        button.imageTintList = if (on) ColorStateList.valueOf(activity.getColor(R.color.scan_green)) else null
    }

    private fun telemetry(s: ScanState, depth: Boolean) {
        fun chip(id: Int, text: Int, color: Int) = find<TextView>(id).apply {
            say(activity.getString(text))
            lamp(color)
        }
        val lost = depth && !s.tracking && s.voxelCount > 0
        when (s.capability) {
            CaptureCapability.ARCORE_DEPTH ->
                if (lost) chip(R.id.chipDepth, R.string.scan_tracking_lost, R.color.scan_amber)
                else chip(R.id.chipDepth, R.string.scan_depth_ready, R.color.scan_green)
            CaptureCapability.ARCORE_RGB_ONLY -> chip(R.id.chipDepth, R.string.scan_depth_none, R.color.scan_amber)
            CaptureCapability.CAMERAX_FALLBACK -> chip(R.id.chipDepth, R.string.scan_depth_photos, R.color.scan_amber)
            CaptureCapability.UNAVAILABLE -> chip(R.id.chipDepth, R.string.scan_depth_starting, R.color.scan_muted)
        }
        when {
            s.telemetry.angularSpeedRadS == null -> chip(R.id.chipImu, R.string.scan_imu_waiting, R.color.scan_muted)
            s.telemetry.stable -> chip(R.id.chipImu, R.string.scan_imu_steady, R.color.scan_green)
            else -> chip(R.id.chipImu, R.string.scan_imu_fast, R.color.scan_amber)
        }
        val glare = (s.clippedFraction ?: 0.0) > FrameSelector.GLARE_WARNING
        val dark = s.telemetry.lux?.let { it < 150 } == true
        chip(R.id.chipLight, if (glare) R.string.scan_light_glare else if (dark) R.string.scan_light_low
            else R.string.scan_light_good, if (glare || dark) R.color.scan_amber else R.color.scan_green)
        chip(R.id.chipPass, if (s.flipped) R.string.scan_pass_two else R.string.scan_pass_one,
            if (s.flipped) R.color.scan_green else R.color.scan_red)
    }

    private fun coachLine(s: ScanState) {
        if (s.coverage.percent == 100 && !photosOnly()) {
            find<View>(R.id.hudCoachSource).showIf(false)
            find<TextView>(R.id.hudCoachTip).say(activity.getString(R.string.scan_coach_done))
            return
        }
        val advice = s.coach
        val urgent = s.hint.takeIf { s.capturing && it.isNotEmpty() }
        find<TextView>(R.id.hudCoachSource).apply {
            showIf(coach)
            val ai = advice?.source == "hybrid" && urgent == null
            say(activity.getString(if (ai) R.string.scan_coach_ai else R.string.scan_coach_local))
            lamp(if (ai) R.color.scan_red else R.color.scan_muted)
        }
        find<TextView>(R.id.hudCoachTip).say(urgent ?: advice?.coachingTip ?: when {
            s.capability == CaptureCapability.CAMERAX_FALLBACK ->
                s.hint.ifEmpty { activity.getString(R.string.scan_coach_photo) }
            s.capturing -> activity.getString(R.string.scan_coach_scanning)
            s.voxelCount == 0 -> activity.getString(R.string.scan_coach_aim)
            else -> activity.getString(R.string.scan_coach_paused)
        })
    }

    /** One short instruction toward the nearest view nobody has seen. */
    private fun guidance(s: ScanState): String {
        val next = s.coverage.next
        val here = s.heading
        val text = when {
            next == null -> R.string.scan_guide_done
            s.voxelCount == 0 || here == null -> R.string.scan_guide_start
            else -> {
                var turn = (next.azimuth - here.first + 540) % 360 - 180
                // Underneath, a step to the right goes the other way round the part's own axis.
                if (s.flipped) turn = -turn
                val rise = next.elevation - abs(here.second)
                when {
                    rise > 7 -> R.string.scan_guide_up
                    rise < -7 -> R.string.scan_guide_down
                    turn > 4 -> R.string.scan_guide_right
                    turn < -4 -> R.string.scan_guide_left
                    else -> R.string.scan_guide_start
                }
            }
        }
        return activity.getString(text)
    }
}
