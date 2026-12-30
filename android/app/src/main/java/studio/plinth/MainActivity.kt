package studio.plinth

import android.Manifest
import android.annotation.SuppressLint
import android.app.DownloadManager
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.webkit.JavascriptInterface
import android.webkit.RenderProcessGoneDetail
import android.webkit.URLUtil
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.TextView
import android.widget.Toast
import androidx.activity.addCallback
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.lifecycleScope
import studio.plinth.scan.ScanActivity
import com.google.android.material.dialog.MaterialAlertDialogBuilder
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/** Plinth on a phone. The computer at home does the work; this is the window to it. */
class MainActivity : AppCompatActivity() {
    private lateinit var computers: Computers
    private lateinit var root: FrameLayout
    private lateinit var holder: FrameLayout
    private lateinit var pairing: View
    private var web: WebView? = null

    private var home: Home? = null
    private var finding: Job? = null
    /** The person wants to pair one more, so the form shows although others are known. */
    private var adding = false
    private var wasDark = false
    private var problem: String? = null
    private var pageFailed = false
    /** The page before this one belongs to an address that may be gone, so Back must not return to it. */
    private var forgetPages = false
    /** A model page another app sent, until Plinth's page took it. */
    private var shared: String? = null
    private var chosen: ValueCallback<Array<Uri>>? = null
    /** A download that waits for the permission old Android versions want, with the name of its file. */
    private var waiting: Pair<DownloadManager.Request, String>? = null

    private val choose = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val data = result.data
        // Several files arrive in the clip, a single one as the data.
        val clip = data?.clipData?.let { c -> (0 until c.itemCount).map { c.getItemAt(it).uri } }
        val files = if (result.resultCode == RESULT_OK) clip ?: listOfNotNull(data?.data) else emptyList()
        chosen?.onReceiveValue(files.toTypedArray())
        chosen = null
    }
    private val scan = registerForActivityResult(ScanContract()) { result -> result.contents?.let { pair(it) } }
    private val mayWrite = registerForActivityResult(ActivityResultContracts.RequestPermission()) { yes ->
        val (request, name) = waiting ?: return@registerForActivityResult
        waiting = null
        if (yes) start(request, name) else say(getString(R.string.download_failed))
    }
    private val scanner = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val design = result.data?.getStringExtra(ScanActivity.EXTRA_DESIGN_ID) ?: return@registerForActivityResult
        if (result.resultCode == RESULT_OK) run("plinthLanded(${JSONArray(arrayOf(design))})")
    }
    private val site = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val data = result.data ?: return@registerForActivityResult
        data.getStringExtra(SiteActivity.FILE)?.let { run("plinthCaught(${quote(it)}, ${quote(data.getStringExtra(SiteActivity.PAGE).orEmpty())})") }
        data.getStringArrayExtra(SiteActivity.IDS)?.let { run("plinthLanded(${JSONArray(it)})") }
    }

    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        setContentView(R.layout.activity_main)
        root = findViewById(R.id.rootContainer)
        holder = findViewById(R.id.webHolder)
        ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
            val edge = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime())
            view.setPadding(edge.left, edge.top, edge.right, edge.bottom)
            WindowInsetsCompat.CONSUMED
        }
        onBackPressedDispatcher.addCallback(this) { back() }

        wasDark = systemDark()
        computers = Computers(this)
        adding = state?.getBoolean("adding") ?: false
        // Android hands out the first intent again when it reopens the app; that link was already taken.
        if (state == null && intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) shared = linkIn(intent)
        makePairing()
        makeWeb()
        if (computers.list.isNotEmpty() && !adding) find() else showPairing()
    }

    override fun onSaveInstanceState(state: Bundle) {
        super.onSaveInstanceState(state)
        state.putBoolean("adding", adding)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        linkIn(intent)?.let {
            shared = it
            deliver()
        }
    }

    override fun onResume() {
        super.onResume()
        web?.onResume()
        // At home and on the road the computer has different addresses, and another one may be on now.
        if (computers.list.isNotEmpty() && !adding && finding?.isActive != true) find()
    }

    override fun onPause() {
        // Nothing has to be drawn while nobody looks.
        web?.onPause()
        super.onPause()
    }

    override fun onDestroy() {
        web?.destroy()
        super.onDestroy()
    }

    override fun onConfigurationChanged(now: Configuration) {
        super.onConfigurationChanged(now)
        if (systemDark() == wasDark) return
        // Light and dark. The page follows by itself; starting over would throw away what is being typed.
        wasDark = systemDark()
        val link = pairing.findViewById<EditText>(R.id.pairUrlInput).text.toString()
        root.removeView(pairing)
        makePairing()
        pairing.findViewById<EditText>(R.id.pairUrlInput).setText(link)
        if (holder.visibility == View.VISIBLE) pairing.visibility = View.GONE else showPairing(looking = finding?.isActive == true)
        paint(wasDark)
    }

    // ---- pairing

    private fun makePairing() {
        pairing = layoutInflater.inflate(R.layout.pairing, root, false)
        root.addView(pairing)
        pairing.findViewById<View>(R.id.scanButton).setOnClickListener {
            val how = ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE).setPrompt(getString(R.string.scan_prompt)).setBeepEnabled(false).setOrientationLocked(false)
            scan.launch(how)
        }
        val input = pairing.findViewById<EditText>(R.id.pairUrlInput)
        pairing.findViewById<View>(R.id.connectButton).setOnClickListener { pair(input.text.toString()) }
        // The Go key on the screen, or Enter on a real keyboard.
        input.setOnEditorActionListener { _, action, key -> (action == EditorInfo.IME_ACTION_GO || key?.action == KeyEvent.ACTION_DOWN).also { if (it) pair(input.text.toString()) } }
        pairing.findViewById<View>(R.id.retryButton).setOnClickListener { find() }
        pairing.findViewById<View>(R.id.addButton).setOnClickListener { addComputer() }
        pairing.findViewById<View>(R.id.cancelButton).setOnClickListener { stopAdding() }
        // Works without a computer: scans stay on the phone until there is somewhere to send them.
        pairing.findViewById<View>(R.id.openScannerButton).setOnClickListener { scanner.launch(ScanActivity.open(this, home)) }
        pairing.findViewById<View>(R.id.forgetButton).setOnClickListener {
            MaterialAlertDialogBuilder(this).setTitle(R.string.forget_title).setMessage(R.string.forget_text)
                .setNegativeButton(R.string.cancel, null)
                .setPositiveButton(R.string.forget) { _, _ ->
                    finding?.cancel()
                    computers.forget()
                    home = null
                    problem = null
                    showPairing()
                }.show()
        }
    }

    private fun showPairing(looking: Boolean = false) {
        holder.visibility = View.GONE
        pairing.visibility = View.VISIBLE
        paint(systemDark())
        val known = computers.list.isNotEmpty() && !adding
        fun show(id: Int, yes: Boolean) { pairing.findViewById<View>(id).visibility = if (yes) View.VISIBLE else View.GONE }
        fun write(id: Int, text: String) { pairing.findViewById<TextView>(id).text = text }
        write(R.id.pairTitle, getString(if (known) R.string.pair_looking_title else if (adding) R.string.pair_add else R.string.pair_title))
        write(R.id.pairSubtitle, getString(if (known) R.string.pair_looking_subtitle else R.string.pair_subtitle))
        write(R.id.pairError, problem.orEmpty())
        show(R.id.pairSubtitle, !known || looking)
        show(R.id.pairError, problem != null && !looking)
        show(R.id.pairProgress, looking)
        show(R.id.reconnectActions, known && !looking)
        show(R.id.pairForm, !known && !looking)
        show(R.id.cancelButton, adding)
    }

    private fun pair(link: String) {
        getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(root.windowToken, 0)
        val made = Computers.read(link)
        if (made == null) {
            problem = getString(R.string.pair_error_invalid)
            return showPairing()
        }
        finding?.cancel()
        finding = lifecycleScope.launch {
            showPairing(looking = true)
            // Only a computer that answered is kept, so a typo leaves nothing behind.
            val answer = computers.ask(listOf(made))
            val now = answer.home
            if (now == null) {
                problem = getString(if (answer.refused) R.string.pair_error_key else R.string.pair_error_unreachable)
                showPairing()
            } else {
                computers.add(made)
                adding = false
                enter(now, again = true)
            }
        }
    }

    private fun addComputer() {
        finding?.cancel()
        adding = true
        problem = null
        pairing.findViewById<EditText>(R.id.pairUrlInput).text = null
        showPairing()
    }

    private fun stopAdding() {
        adding = false
        problem = null
        if (home != null && !pageFailed) showPage() else find()
    }

    // ---- the computer in use

    private fun find() {
        finding?.cancel()
        finding = lifecycleScope.launch {
            if (home == null || pageFailed) showPairing(looking = true)
            // A page that fails again at once must not turn into a race.
            if (pageFailed) delay(1000)
            var answer = Found(null, false)
            for (attempt in 0 until if (home == null) 4 else 1) {
                if (attempt > 0) delay(2000)
                answer = computers.find(home?.token)
                // A wrong key stays wrong.
                if (answer.home != null || answer.refused) break
            }
            val now = answer.home
            when {
                now != null -> enter(now)
                home == null || pageFailed || answer.refused -> {
                    home = null
                    problem = getString(if (answer.refused) R.string.pair_error_refused else R.string.pair_error_unreachable)
                    showPairing()
                }
                // Otherwise the page itself says that it lost its computer, and keeps what is on it.
            }
        }
    }

    private fun enter(now: Home, again: Boolean = false) {
        val changed = home != now
        home = now
        problem = null
        if (changed || pageFailed || again) {
            pageFailed = false
            forgetPages = true
            // The key travels behind the address. The time makes it a new page, also when only the key changed.
            web?.loadUrl("${now.base}/?t=${System.currentTimeMillis()}#pair=${now.token}")
        }
        showPage()
    }

    private fun showPage() {
        pairing.visibility = View.GONE
        holder.visibility = View.VISIBLE
        deliver()
    }

    private fun back() {
        val page = web
        when {
            adding -> stopAdding()
            page != null && holder.visibility == View.VISIBLE ->
                // The page closes what is open or returns to the start. When there is nothing left to go back to, the app goes away.
                page.evaluateJavascript("typeof plinthBack === 'function' && plinthBack()") { if (it != "true") moveTaskToBack(true) }
            else -> moveTaskToBack(true)
        }
    }

    // ---- the page

    @SuppressLint("SetJavaScriptEnabled")
    private fun makeWeb() {
        val page = WebView(this)
        web = page
        holder.removeAllViews()
        holder.addView(page, FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT)
        page.setBackgroundColor(getColor(R.color.plinth_bg))
        page.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            allowFileAccess = false
        }
        page.addJavascriptInterface(FromPage(), "PlinthAndroid")
        page.webViewClient = object : WebViewClient() {
            override fun onPageFinished(view: WebView, url: String?) {
                if (forgetPages) view.clearHistory()
                forgetPages = false
            }

            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                val url = request.url
                if (home?.owns(url) == true || url.scheme == "blob") return false
                // Only Plinth itself opens in here. A link the person pressed goes to the browser, anything else nowhere.
                if (request.isForMainFrame && request.hasGesture()) openOutside(url)
                return true
            }

            override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
                if (!request.isForMainFrame) return
                pageFailed = true
                if (!adding) find()
            }

            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                // Android closes the page's process when memory runs short. Without this the whole app would close.
                holder.removeView(view)
                view.destroy()
                makeWeb()
                home?.let { enter(it, again = true) }
                return true
            }
        }
        page.webChromeClient = object : WebChromeClient() {
            override fun onShowFileChooser(view: WebView, files: ValueCallback<Array<Uri>>, asked: FileChooserParams): Boolean {
                chosen?.onReceiveValue(null)
                chosen = files
                // Android knows no type for .stl, .obj and .3mf and would grey them out, so then everything can be picked.
                val types = asked.acceptTypes.flatMap { it.split(",") }.map { it.trim() }.filter { it.isNotEmpty() }
                val type = types.singleOrNull()?.takeIf { "/" in it } ?: "*/*"
                val intent = Intent(Intent.ACTION_GET_CONTENT).addCategory(Intent.CATEGORY_OPENABLE).setType(type)
                    .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, asked.mode == FileChooserParams.MODE_OPEN_MULTIPLE)
                return try {
                    choose.launch(intent)
                    true
                } catch (_: ActivityNotFoundException) {
                    chosen = null
                    false
                }
            }
        }
        page.setDownloadListener { url, _, disposition, type, _ -> save(Uri.parse(url), disposition, type) }
    }

    /** What the page can ask of the phone. Called from another thread, and only listened to when Plinth's own page is open. */
    inner class FromPage {
        private fun own(act: () -> Unit) = runOnUiThread { if (home?.owns(web?.url?.let(Uri::parse)) == true) act() }

        @JavascriptInterface
        fun add() = own { addComputer() }

        /** The page lost its computer; another one may be on. */
        @JavascriptInterface
        fun lost() = own { if (!adding && finding?.isActive != true) find() }

        /** Opens a model site where its print and download buttons are caught. */
        @JavascriptInterface
        fun browse(url: String) = own {
            val now = home
            if (now != null && url.startsWith("https://")) site.launch(SiteActivity.open(this@MainActivity, url, now))
        }

        /** The 3D scanner, sending to the computer this page came from. */
        @JavascriptInterface
        fun scan() = own { home?.let { scanner.launch(ScanActivity.open(this@MainActivity, it)) } }

        /** Plinth can be dark while the phone is light, and the other way round. */
        @JavascriptInterface
        fun theme(dark: Boolean) = own { if (holder.visibility == View.VISIBLE) paint(dark) }
    }

    /** Runs a call in the page as soon as the page is there. */
    private fun run(call: String, tries: Int = 40) {
        val name = call.substringBefore("(")
        web?.evaluateJavascript("typeof $name === 'function' ? ($call, true) : false") {
            if (it != "true" && tries > 0) lifecycleScope.launch {
                delay(500)
                run(call, tries - 1)
            }
        }
    }

    private fun deliver() {
        val link = shared ?: return
        if (home == null || adding) return
        shared = null
        // Without a second value: Plinth then reads the page itself and shows what it found.
        run("plinthCaught(${quote(link)})")
    }

    // ---- files and links

    private fun save(url: Uri, disposition: String?, type: String?) {
        // Only Plinth's own files, whose address already holds the key.
        if (home?.owns(url) != true) return say(getString(R.string.download_failed))
        // Android would add .bin to a .gcode file it has never heard of.
        val given = Regex("filename=\"([^\"]+)\"").find(disposition.orEmpty())?.groupValues?.get(1)?.replace(Regex("[/\\\\:]"), "_")
        val name = given ?: URLUtil.guessFileName(url.toString(), disposition, type)
        val request = DownloadManager.Request(url).setTitle(name).setMimeType(type)
            .setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
        if (Build.VERSION.SDK_INT < 29 && checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) != PackageManager.PERMISSION_GRANTED) {
            waiting = request to name
            mayWrite.launch(Manifest.permission.WRITE_EXTERNAL_STORAGE)
        } else {
            start(request, name)
        }
    }

    private fun start(request: DownloadManager.Request, name: String) {
        try {
            request.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, name)
            getSystemService(DownloadManager::class.java).enqueue(request)
            say(getString(R.string.download_started, name))
        } catch (_: Exception) {
            say(getString(R.string.download_failed))
        }
    }

    private fun openOutside(url: Uri) {
        if (url.scheme != "https" && url.scheme != "http") return
        // Asks for a browser by name of its job: Plinth itself can open MakerWorld links, and they would come straight back.
        val browser = Intent.makeMainSelectorActivity(Intent.ACTION_MAIN, Intent.CATEGORY_APP_BROWSER).setData(url)
        try {
            startActivity(browser)
        } catch (_: ActivityNotFoundException) {
            try {
                startActivity(Intent(Intent.ACTION_VIEW, url))
            } catch (_: ActivityNotFoundException) {
                say(getString(R.string.no_browser))
            }
        }
    }

    /** Shops and sites often share "Name of the model https://...", so the link is taken out of the text. */
    private fun linkIn(intent: Intent): String? {
        val text = when (intent.action) {
            Intent.ACTION_SEND -> intent.getStringExtra(Intent.EXTRA_TEXT)
            Intent.ACTION_VIEW -> intent.dataString
            else -> null
        }
        return Regex("https?://\\S+").find(text.orEmpty())?.value
    }

    // ---- looks

    private fun systemDark() = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES

    private fun paint(dark: Boolean) {
        root.setBackgroundColor(if (dark) 0xFF181D21.toInt() else 0xFFF4F6F7.toInt())
        WindowCompat.getInsetsController(window, root).apply {
            isAppearanceLightStatusBars = !dark
            isAppearanceLightNavigationBars = !dark
        }
    }

    private fun say(text: String) = Toast.makeText(this, text, Toast.LENGTH_LONG).show()

    private fun quote(text: String): String = JSONObject.quote(text)
}
