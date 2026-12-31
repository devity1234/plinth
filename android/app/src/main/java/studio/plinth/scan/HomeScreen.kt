package studio.plinth.scan

import android.content.pm.PackageManager
import android.hardware.Sensor
import android.hardware.SensorManager
import android.text.format.DateUtils
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.lifecycle.lifecycleScope
import com.google.ar.core.ArCoreApk
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import studio.plinth.R

/** New scan, what this phone can measure, where scans go, and what was scanned before. */
internal class HomeScreen(private val activity: ScanActivity) : ScanScreen {
    private var view: View? = null
    private var saved: List<LibraryScan> = emptyList()
    private var loading: Job? = null
    private var availability: ArCoreApk.Availability? = null
    private var closed = false

    override fun build() {
        val root = activity.stage(R.layout.scan_home)
        view = root
        root.findViewById<View>(R.id.homeClose).setOnClickListener { activity.finish() }
        root.findViewById<View>(R.id.homeTips).setOnClickListener { activity.tips() }
        root.findViewById<View>(R.id.homeNew).setOnClickListener { activity.show(CaptureScreen(activity, ScanMode.OBJECT)) }
        root.findViewById<View>(R.id.homeModes).setOnClickListener { pickMode() }
        root.findViewById<View>(R.id.homeTarget).setOnClickListener { activity.chooseTarget() }
        root.findViewById<View>(R.id.homePrivacy).setOnClickListener {
            activity.openWeb(activity.getString(R.string.scan_privacy_url))
        }
        capabilities()
        targetChanged()
        showSaved()
    }

    override fun resume() {
        loading?.cancel()
        loading = activity.lifecycleScope.launch {
            saved = withContext(Dispatchers.IO) { activity.library.list() }
            showSaved()
        }
    }

    override fun back() = activity.finish()

    override fun close() {
        closed = true
        loading?.cancel()
    }

    override fun targetChanged() {
        val root = view ?: return
        activity.showTarget(root.findViewById(R.id.targetIcon), root.findViewById(R.id.targetName))
    }

    /** Only asks the system what exists; neither the camera nor ARCore is started. */
    private fun capabilities() {
        val root = view ?: return
        val gyroscope = activity.getSystemService(SensorManager::class.java)?.getDefaultSensor(Sensor.TYPE_GYROSCOPE) != null
        root.findViewById<TextView>(R.id.capImu).apply {
            setText(if (gyroscope) R.string.scan_cap_imu else R.string.scan_cap_imu_missing)
            lamp(if (gyroscope) R.color.scan_green else R.color.scan_amber)
        }
        val camera = activity.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)
        root.findViewById<TextView>(R.id.capCamera).apply {
            setText(if (camera) R.string.scan_cap_camera else R.string.scan_cap_camera_missing)
            lamp(if (camera) R.color.scan_green else R.color.scan_amber)
        }
        showDepth()
        if (availability != null) return
        val answered = runCatching {
            ArCaptureSource.checkAvailability(activity) {
                availability = it
                if (!closed) showDepth()
            }
        }
        if (answered.isFailure) {
            availability = ArCoreApk.Availability.UNKNOWN_ERROR
            showDepth()
        }
    }

    private fun showDepth() {
        val chip = view?.findViewById<TextView>(R.id.capDepth) ?: return
        val known = availability
        chip.setText(when {
            known == null || known.isTransient -> R.string.scan_cap_depth_checking
            known.isSupported -> R.string.scan_cap_depth
            else -> R.string.scan_cap_depth_missing
        })
        chip.lamp(if (known?.isSupported == true) R.color.scan_green else R.color.scan_amber)
    }

    private fun showSaved() {
        val root = view ?: return
        val list = root.findViewById<LinearLayout>(R.id.savedList)
        list.removeAllViews()
        root.findViewById<View>(R.id.savedEmpty).showIf(saved.isEmpty())
        for (scan in saved) {
            val row = activity.layoutInflater.inflate(R.layout.scan_item, list, false)
            val dims = scan.dimensionsMm * (scan.caliper?.scale ?: 1.0)
            row.findViewById<TextView>(R.id.itemDims).text = ScanLibrary.line(dims, activity.inches)
            row.findViewById<TextView>(R.id.itemDetail).text = activity.getString(R.string.scan_saved_detail,
                activity.resources.getQuantityString(R.plurals.scan_keyframes, scan.keyframes, scan.keyframes),
                scan.percent, activity.getString(modeName(scan.mode)),
                DateUtils.getRelativeTimeSpanString(scan.capturedAt.toEpochMilli(), System.currentTimeMillis(),
                    DateUtils.MINUTE_IN_MILLIS))
            row.findViewById<View>(R.id.itemSent).showIf(scan.sent)
            row.setOnClickListener { activity.show(ReviewScreen(activity, scan.id, null)) }
            list.addView(row)
        }
    }

    private fun pickMode() {
        val (dialog, sheet) = activity.sheet(R.layout.scan_sheet_mode)
        for ((id, mode) in listOf(R.id.modeObject to ScanMode.OBJECT, R.id.modeArea to ScanMode.AREA,
            R.id.modeMacro to ScanMode.MACRO)) {
            sheet.findViewById<View>(id).setOnClickListener {
                dialog.dismiss()
                activity.show(CaptureScreen(activity, mode))
            }
        }
        sheet.findViewById<View>(R.id.modeTips).setOnClickListener { activity.tips() }
        dialog.show()
    }

    companion object {
        fun modeName(mode: ScanMode) = when (mode) {
            ScanMode.OBJECT -> R.string.scan_mode_object_short
            ScanMode.AREA -> R.string.scan_mode_area_short
            ScanMode.MACRO -> R.string.scan_mode_macro_short
        }
    }
}
