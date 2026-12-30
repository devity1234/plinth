package studio.plinth.scan

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.net.Uri
import android.os.Bundle
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.activity.SystemBarStyle
import androidx.activity.addCallback
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import com.google.android.material.button.MaterialButton
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import studio.plinth.Computers
import studio.plinth.Home
import studio.plinth.Pairing
import studio.plinth.R
import java.io.File

/**
 * The 3D scanner. Four stages share this window: home, live capture, inspection and sending.
 * No camera or sensor starts before the person asks for a new scan.
 */
class ScanActivity : AppCompatActivity() {
    internal lateinit var cameraHolder: FrameLayout
    internal lateinit var stageHolder: FrameLayout
    internal lateinit var library: ScanLibrary
    private lateinit var computers: Computers
    private var screen: ScanScreen? = null

    /** Where the next scan goes. An upload link is kept in memory only. */
    internal var target: ScanTarget? = null
        private set
    private var looking: Job? = null
    /** The computer Plinth's own window was showing when it opened the scanner. */
    private var launched: Home? = null

    internal var inches: Boolean
        get() = getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean("inches", false)
        set(value) = getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean("inches", value).apply()

    private val cameraPermission = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        (screen as? CaptureScreen)?.permission(granted)
    }
    private val code = registerForActivityResult(ScanContract()) { result -> result.contents?.let(::useLink) }

    override fun onCreate(state: Bundle?) {
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        super.onCreate(state)
        setContentView(R.layout.scan_activity)
        cameraHolder = findViewById(R.id.scanCamera)
        stageHolder = findViewById(R.id.scanStage)
        // The camera fills the whole screen; only what can be read or pressed keeps clear of the bars.
        ViewCompat.setOnApplyWindowInsetsListener(stageHolder) { view, insets ->
            val edge = insets.getInsets(WindowInsetsCompat.Type.systemBars() or
                WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime())
            view.setPadding(edge.left, edge.top, edge.right, edge.bottom)
            WindowInsetsCompat.CONSUMED
        }
        onBackPressedDispatcher.addCallback(this) { screen?.back() ?: finish() }

        library = ScanLibrary(File(filesDir, "scans"))
        computers = Computers(this)
        val base = intent.getStringExtra(EXTRA_BASE)
        val token = intent.getStringExtra(EXTRA_TOKEN)
        if (base != null && token != null) {
            launched = Home(base, token)
            target = runCatching { ScanTarget.Paired(Home(base, token)) }.getOrNull()
        }
        if (target == null) findComputer()
        show(HomeScreen(this))
    }

    override fun onResume() {
        super.onResume()
        screen?.resume()
    }

    override fun onPause() {
        screen?.pause()
        super.onPause()
    }

    override fun onDestroy() {
        screen?.close()
        screen = null
        super.onDestroy()
    }

    override fun onConfigurationChanged(now: Configuration) {
        super.onConfigurationChanged(now)
        screen?.build()
    }

    internal fun show(next: ScanScreen) {
        screen?.close()
        screen = next
        next.build()
        if (lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) next.resume()
    }

    /** Replaces the stage's views with a fresh layout. */
    internal fun stage(layout: Int): View {
        val view = layoutInflater.inflate(layout, stageHolder, false)
        stageHolder.removeAllViews()
        stageHolder.addView(view)
        return view
    }

    internal fun askForCamera() = cameraPermission.launch(android.Manifest.permission.CAMERA)

    internal fun say(text: String) = Toast.makeText(this, text, Toast.LENGTH_LONG).show()

    internal fun openOutside(intent: Intent) {
        try {
            startActivity(intent)
        } catch (_: ActivityNotFoundException) {
            say(getString(R.string.scan_no_browser))
        }
    }

    internal fun openWeb(url: String) = openOutside(Intent(Intent.ACTION_VIEW, Uri.parse(url)))

    /** A design lives on the computer that made it, so only that one's window can open it. */
    internal fun canOpen(target: ScanTarget) =
        target is ScanTarget.Paired && launched.let { it == null || it.token == target.home.token }

    internal fun openInPlinth(designId: String) {
        setResult(RESULT_OK, Intent().putExtra(EXTRA_DESIGN_ID, designId))
        finish()
    }

    // ---- where scans go

    private fun findComputer() {
        if (computers.list.isEmpty()) return
        looking = lifecycleScope.launch {
            val found = computers.find(null).home
            if (target == null && found != null) target = runCatching { ScanTarget.Paired(found) }.getOrNull()
            looking = null
            screen?.targetChanged()
        }
    }

    internal fun showTarget(icon: ImageView, name: TextView) {
        val now = target
        icon.setImageResource(if (now is ScanTarget.Link) R.drawable.ic_scan_link else R.drawable.ic_scan_computer)
        name.text = when {
            now is ScanTarget.Paired -> getString(R.string.scan_target_paired, now.label)
            now is ScanTarget.Link -> getString(R.string.scan_target_link, now.label)
            looking?.isActive == true -> getString(R.string.scan_target_looking)
            computers.list.isNotEmpty() -> getString(R.string.scan_target_offline)
            else -> getString(R.string.scan_target_none)
        }
    }

    private var targetSheet: com.google.android.material.bottomsheet.BottomSheetDialog? = null

    internal fun chooseTarget() {
        val (dialog, view) = sheet(R.layout.scan_sheet_target)
        targetSheet = dialog
        val list = view.findViewById<LinearLayout>(R.id.computers)
        view.findViewById<View>(R.id.computersNone).showIf(computers.list.isEmpty())
        computers.list.forEach { list.addView(computerRow(it)) }
        val input = view.findViewById<EditText>(R.id.linkInput)
        fun use() {
            getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(input.windowToken, 0)
            useLink(input.text.toString())
        }
        view.findViewById<View>(R.id.linkUse).setOnClickListener { use() }
        input.setOnEditorActionListener { _, action, _ -> (action == EditorInfo.IME_ACTION_DONE).also { if (it) use() } }
        view.findViewById<View>(R.id.linkQr).setOnClickListener {
            code.launch(ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                .setPrompt(getString(R.string.scan_target_qr_prompt)).setBeepEnabled(false).setOrientationLocked(false))
        }
        dialog.show()
    }

    private fun computerRow(pairing: Pairing): View {
        val row = MaterialButton(targetSheet?.context ?: this, null,
            com.google.android.material.R.attr.materialButtonOutlinedStyle)
        val host = pairing.addresses.firstOrNull()?.let { Uri.parse(it).host }.orEmpty()
        row.text = host
        row.isAllCaps = false
        row.setTextColor(getColor(R.color.scan_text))
        row.setOnClickListener {
            row.isEnabled = false
            lifecycleScope.launch {
                val home = computers.ask(listOf(pairing)).home
                row.isEnabled = true
                if (home == null) say(getString(R.string.scan_target_unreachable, host))
                else choose(ScanTarget.Paired(home))
            }
        }
        return row
    }

    private fun useLink(text: String) {
        val link = ScanTarget.Link.read(text)
        if (link == null) say(getString(R.string.scan_target_invalid)) else choose(link)
    }

    private fun choose(next: ScanTarget) {
        looking?.cancel()
        looking = null
        target = next
        targetSheet?.dismiss()
        targetSheet = null
        screen?.targetChanged()
    }

    internal fun tips() {
        val (dialog, view) = sheet(R.layout.scan_sheet_tips)
        view.findViewById<View>(R.id.tipsDone).setOnClickListener { dialog.dismiss() }
        dialog.show()
    }

    companion object {
        private const val PREFS = "plinth_scan"
        const val EXTRA_BASE = "studio.plinth.scan.BASE"
        const val EXTRA_TOKEN = "studio.plinth.scan.TOKEN"
        /** In the result: the design the computer made from the scan the person chose to open. */
        const val EXTRA_DESIGN_ID = "studio.plinth.scan.DESIGN_ID"

        fun open(context: Context, home: Home?): Intent = Intent(context, ScanActivity::class.java).apply {
            if (home != null) putExtra(EXTRA_BASE, home.base).putExtra(EXTRA_TOKEN, home.token)
        }
    }
}
