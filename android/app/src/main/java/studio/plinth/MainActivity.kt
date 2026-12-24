package studio.plinth

import android.annotation.SuppressLint
import android.app.DownloadManager
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Bundle
import android.os.Environment
import android.view.View
import android.view.inputmethod.EditorInfo
import android.webkit.JavascriptInterface
import android.webkit.URLUtil
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewFeature
import com.google.android.material.button.MaterialButton
import com.google.android.material.textfield.TextInputEditText
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL

class MainActivity : AppCompatActivity() {

    private data class Pairing(val addresses: List<String>, val token: String)
    private data class Home(val base: String, val token: String)

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var findJob: Job? = null

    private lateinit var webView: WebView
    private lateinit var pairContainer: ScrollView
    private lateinit var pairTitle: TextView
    private lateinit var pairSubtitle: TextView
    private lateinit var pairError: TextView
    private lateinit var pairProgress: ProgressBar
    private lateinit var reconnectActions: View
    private lateinit var pairForm: View
    private lateinit var pairUrlInput: TextInputEditText
    private lateinit var pairHostInput: TextInputEditText
    private lateinit var pairTokenInput: TextInputEditText
    private lateinit var connectButton: MaterialButton
    private lateinit var retryButton: MaterialButton
    private lateinit var forgetButton: MaterialButton

    /** Every computer this phone was paired with. Any of them that is on does the work with its own subscriptions. */
    private var pairings: List<Pairing> = emptyList()
    /** The person wants to pair one more, so the form shows although others are known. */
    private var adding = false
    private var activeHome: Home? = null
    private var pendingSharedUrl: String? = null
    private var filePathCallback: ValueCallback<Array<Uri>>? = null

    private val fileChooserLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult()
    ) { result ->
        val uris = WebChromeClient.FileChooserParams.parseResult(result.resultCode, result.data)
        filePathCallback?.onReceiveValue(uris)
        filePathCallback = null
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        bindViews()
        applyWindowInsets()
        setupWebView()
        setupBackNavigation()

        pendingSharedUrl = extractSharedUrl(intent)
        pairings = loadPairings()

        if (pairings.isNotEmpty()) {
            showPairingUi(looking = true, error = null)
            findComputer(leaveOnFail = false)
        } else {
            showPairingUi(looking = false, error = null)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        val shared = extractSharedUrl(intent)
        if (!shared.isNullOrBlank()) {
            pendingSharedUrl = shared
            if (activeHome != null) {
                deliverPendingSharedUrl()
            }
        }
    }

    override fun onResume() {
        super.onResume()
        if (pairings.isNotEmpty() && activeHome != null && !adding) {
            findComputer(leaveOnFail = false)
        }
    }

    override fun onDestroy() {
        findJob?.cancel()
        scope.cancel()
        webView.destroy()
        super.onDestroy()
    }

    private fun bindViews() {
        webView = findViewById(R.id.webView)
        pairContainer = findViewById(R.id.pairContainer)
        pairTitle = findViewById(R.id.pairTitle)
        pairSubtitle = findViewById(R.id.pairSubtitle)
        pairError = findViewById(R.id.pairError)
        pairProgress = findViewById(R.id.pairProgress)
        reconnectActions = findViewById(R.id.reconnectActions)
        pairForm = findViewById(R.id.pairForm)
        pairUrlInput = findViewById(R.id.pairUrlInput)
        pairHostInput = findViewById(R.id.pairHostInput)
        pairTokenInput = findViewById(R.id.pairTokenInput)
        connectButton = findViewById(R.id.connectButton)
        retryButton = findViewById(R.id.retryButton)
        forgetButton = findViewById(R.id.forgetButton)

        connectButton.setOnClickListener { submitPairing() }
        pairUrlInput.setOnEditorActionListener { _, actionId, _ ->
            if (actionId == EditorInfo.IME_ACTION_GO) {
                submitPairing()
                true
            } else false
        }
        pairTokenInput.setOnEditorActionListener { _, actionId, _ ->
            if (actionId == EditorInfo.IME_ACTION_GO) {
                submitPairing()
                true
            } else false
        }
        retryButton.setOnClickListener { findComputer(leaveOnFail = false) }
        forgetButton.setOnClickListener { addComputer() }
    }

    private fun applyWindowInsets() {
        val root = findViewById<View>(R.id.rootContainer)
        ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.ime())
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            insets
        }
    }

    private fun setupBackNavigation() {
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                if (adding) {
                    // Changed their mind about pairing another computer.
                    adding = false
                    if (activeHome != null) showWebView() else findComputer(leaveOnFail = false)
                } else if (webView.visibility == View.VISIBLE && webView.canGoBack()) {
                    webView.goBack()
                } else {
                    isEnabled = false
                    onBackPressedDispatcher.onBackPressed()
                }
            }
        })
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun setupWebView() {
        webView.setBackgroundColor(getColor(R.color.plinth_bg))
        webView.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            databaseEnabled = true
            allowFileAccess = true
            allowContentAccess = true
            mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
            useWideViewPort = true
            loadWithOverviewMode = true
            setSupportMultipleWindows(false)
        }
        if (WebViewFeature.isFeatureSupported(WebViewFeature.ALGORITHMIC_DARKENING)) {
            WebSettingsCompat.setAlgorithmicDarkeningAllowed(webView.settings, true)
        }

        webView.addJavascriptInterface(PlinthJsBridge(), "PlinthAndroid")

        webView.webViewClient = object : WebViewClient() {
            override fun onPageStarted(view: WebView, url: String?, favicon: Bitmap?) {
                super.onPageStarted(view, url, favicon)
                injectPlinthGlobal(view)
            }

            override fun onPageFinished(view: WebView, url: String?) {
                super.onPageFinished(view, url)
                injectPlinthGlobal(view)
                deliverPendingSharedUrl()
            }

            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                val url = request.url ?: return false
                val home = activeHome ?: return false
                val homeUri = Uri.parse(home.base)
                val isOwn = url.host == homeUri.host && url.port == homeUri.port
                if (isOwn || url.scheme == "about" || url.scheme == "blob") {
                    return false
                }
                startActivity(Intent(Intent.ACTION_VIEW, url))
                return true
            }

            override fun onReceivedError(
                view: WebView,
                request: WebResourceRequest,
                error: WebResourceError
            ) {
                super.onReceivedError(view, request, error)
                if (request.isForMainFrame) {
                    scope.launch {
                        delay(1000)
                        findComputer(leaveOnFail = true)
                    }
                }
            }
        }

        webView.webChromeClient = object : WebChromeClient() {
            override fun onShowFileChooser(
                webView: WebView?,
                filePathCallback: ValueCallback<Array<Uri>>?,
                fileChooserParams: FileChooserParams?
            ): Boolean {
                this@MainActivity.filePathCallback?.onReceiveValue(null)
                this@MainActivity.filePathCallback = filePathCallback
                val intent = fileChooserParams?.createIntent() ?: Intent(Intent.ACTION_GET_CONTENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = "*/*"
                }
                return try {
                    fileChooserLauncher.launch(intent)
                    true
                } catch (_: Exception) {
                    this@MainActivity.filePathCallback = null
                    false
                }
            }
        }

        webView.setDownloadListener { url, userAgent, contentDisposition, mimeType, _ ->
            val fileName = URLUtil.guessFileName(url, contentDisposition, mimeType)
            val request = DownloadManager.Request(Uri.parse(url)).apply {
                setMimeType(mimeType)
                addRequestHeader("User-Agent", userAgent)
                activeHome?.token?.let { addRequestHeader("Authorization", "Bearer $it") }
                setTitle(fileName)
                setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
                setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, fileName)
            }
            val dm = getSystemService(DOWNLOAD_SERVICE) as DownloadManager
            dm.enqueue(request)
            Toast.makeText(this, getString(R.string.download_started, fileName), Toast.LENGTH_SHORT).show()
        }
    }

    private fun injectPlinthGlobal(view: WebView) {
        val home = activeHome ?: return
        val payload = JSONObject().apply {
            put("base", home.base)
            put("token", home.token)
            put("shell", "android")
        }
        view.evaluateJavascript("window.__PLINTH__ = $payload;", null)
    }

    private fun deliverPendingSharedUrl() {
        val shared = pendingSharedUrl ?: return
        if (activeHome == null || webView.visibility != View.VISIBLE) return
        pendingSharedUrl = null
        val escaped = JSONObject.quote(shared)
        webView.evaluateJavascript(
            "if (typeof plinthCaught === 'function') { plinthCaught($escaped, $escaped); }",
            null
        )
    }

    private fun submitPairing() {
        val rawUrl = pairUrlInput.text?.toString()?.trim().orEmpty()
        val parsed = if (rawUrl.isNotEmpty()) {
            parsePairingLink(rawUrl)
        } else {
            val host = pairHostInput.text?.toString()?.trim().orEmpty()
            val token = pairTokenInput.text?.toString()?.trim().orEmpty()
            parseManualPairing(host, token)
        }

        if (parsed == null) {
            showPairingUi(looking = false, error = getString(R.string.pair_error_invalid))
            return
        }

        // The key is the computer: pairing the same one again only updates its addresses.
        pairings = listOf(parsed) + pairings.filter { it.token != parsed.token }
        savePairings()
        adding = false
        activeHome = null
        findComputer(leaveOnFail = false, first = parsed)
    }

    private fun parsePairingLink(link: String): Pairing? {
        return try {
            val uri = URI(link)
            val host = uri.host ?: return null
            val fragment = uri.rawFragment ?: return null
            val params = fragment.split("&").mapNotNull { part ->
                val idx = part.indexOf('=')
                if (idx <= 0) null else part.substring(0, idx) to Uri.decode(part.substring(idx + 1))
            }.toMap()
            val token = params["pair"]?.takeIf { it.isNotBlank() } ?: return null
            val scheme = uri.scheme?.takeIf { it == "http" || it == "https" } ?: "http"
            val port = if (uri.port > 0) uri.port else DEFAULT_PORT
            val extras = params["also"]
                ?.split(",")
                ?.map { it.trim() }
                ?.filter { it.isNotEmpty() }
                .orEmpty()
            val addresses = (listOf(host) + extras).distinct().map { "$scheme://$it:$port" }
            Pairing(addresses, token)
        } catch (_: Exception) {
            null
        }
    }

    private fun parseManualPairing(hostInput: String, token: String): Pairing? {
        if (hostInput.isBlank() || token.isBlank()) return null
        val normalized = if (hostInput.startsWith("http://") || hostInput.startsWith("https://")) {
            hostInput.trimEnd('/')
        } else {
            val hasPort = hostInput.contains(":")
            if (hasPort) "http://$hostInput" else "http://$hostInput:$DEFAULT_PORT"
        }
        return Pairing(listOf(normalized), token)
    }

    /** The computer in use, or the one just paired, is asked before the others. */
    private fun findComputer(leaveOnFail: Boolean, first: Pairing? = null) {
        if (pairings.isEmpty()) return
        val favourite = first ?: pairings.firstOrNull { it.token == activeHome?.token }
        findJob?.cancel()
        findJob = scope.launch {
            if (activeHome == null) {
                showPairingUi(looking = true, error = null)
            }
            val attempts = if (activeHome == null) 4 else 1
            var lastRefused = false
            var matched: Home? = null

            for (attempt in 0 until attempts) {
                if (attempt > 0) delay(2000)
                val results = withContext(Dispatchers.IO) {
                    pairings.flatMap { p -> p.addresses.map { p to it } }
                        .map { (p, addr) -> async { knock(addr, p.token) } }
                        .awaitAll()
                }
                val on = results.mapNotNull { it.first }
                matched = on.firstOrNull { it.token == favourite?.token } ?: on.firstOrNull()
                if (matched != null) break
                lastRefused = results.any { it.second }
                if (lastRefused && pairings.size == 1) break
            }

            val nextHome = matched
            if (nextHome != null) {
                val changed = activeHome != nextHome
                activeHome = nextHome
                showWebView()
                if (changed) {
                    // The key travels in the address: a script set from outside can arrive after the page has looked for it.
                    webView.loadUrl("${nextHome.base}/#pair=${nextHome.token}")
                }
            } else {
                if (leaveOnFail) {
                    activeHome = null
                }
                val errMsg = if (lastRefused) {
                    getString(R.string.pair_error_refused)
                } else {
                    getString(R.string.pair_error_unreachable)
                }
                if (activeHome == null) {
                    showPairingUi(looking = false, error = errMsg)
                }
            }
        }
    }

    private fun knock(address: String, token: String): Pair<Home?, Boolean> {
        return try {
            val conn = (URL("$address/api/pairing").openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                // A computer that is off must not hold up one that is on.
                connectTimeout = 2500
                readTimeout = 5000
                setRequestProperty("Authorization", "Bearer $token")
            }
            val code = conn.responseCode
            conn.disconnect()
            when (code) {
                200 -> Home(address, token) to false
                401 -> null to true
                else -> null to false
            }
        } catch (_: Exception) {
            null to false
        }
    }

    private fun forgetPairing() {
        findJob?.cancel()
        getSharedPreferences(PREFS_NAME, MODE_PRIVATE).edit().clear().apply()
        pairings = emptyList()
        adding = false
        activeHome = null
        webView.loadUrl("about:blank")
        showPairingUi(looking = false, error = null)
    }

    private fun addComputer() {
        findJob?.cancel()
        adding = true
        pairUrlInput.text = null
        showPairingUi(looking = false, error = null)
    }

    private fun showWebView() {
        pairContainer.visibility = View.GONE
        webView.visibility = View.VISIBLE
    }

    private fun showPairingUi(looking: Boolean, error: String?) {
        webView.visibility = View.GONE
        pairContainer.visibility = View.VISIBLE

        val isPaired = pairings.isNotEmpty() && !adding
        pairTitle.text = getString(if (isPaired) R.string.pair_looking_title else if (adding) R.string.pair_forget else R.string.pair_title)
        pairSubtitle.text = getString(if (isPaired) R.string.pair_looking_subtitle else R.string.pair_subtitle)

        if (!error.isNullOrBlank()) {
            pairError.text = error
            pairError.visibility = View.VISIBLE
        } else {
            pairError.visibility = View.GONE
        }

        pairProgress.visibility = if (looking) View.VISIBLE else View.GONE
        reconnectActions.visibility = if (!looking && isPaired) View.VISIBLE else View.GONE
        pairForm.visibility = if (!looking && !isPaired) View.VISIBLE else View.GONE
    }

    private fun savePairings() {
        val list = JSONArray(pairings.map { p ->
            JSONObject().apply {
                put("addresses", JSONArray(p.addresses))
                put("token", p.token)
            }
        })
        getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
            .edit()
            .putString(KEY_PAIRING, list.toString())
            .apply()
    }

    private fun loadPairings(): List<Pairing> {
        val raw = getSharedPreferences(PREFS_NAME, MODE_PRIVATE).getString(KEY_PAIRING, null) ?: return emptyList()
        return try {
            // Earlier versions kept a single computer.
            val list = if (raw.startsWith("[")) JSONArray(raw) else JSONArray().put(JSONObject(raw))
            (0 until list.length()).mapNotNull { i ->
                val obj = list.getJSONObject(i)
                val arr = obj.getJSONArray("addresses")
                val addresses = (0 until arr.length()).map { arr.getString(it) }
                val token = obj.getString("token")
                if (addresses.isNotEmpty() && token.isNotBlank()) Pairing(addresses, token) else null
            }
        } catch (_: Exception) {
            emptyList()
        }
    }

    private fun extractSharedUrl(intent: Intent?): String? {
        if (intent == null) return null
        return when (intent.action) {
            Intent.ACTION_SEND -> intent.getStringExtra(Intent.EXTRA_TEXT)?.trim()
            Intent.ACTION_VIEW -> intent.dataString?.trim()
            else -> null
        }?.takeIf { it.startsWith("http://") || it.startsWith("https://") }
    }

    inner class PlinthJsBridge {
        @JavascriptInterface
        fun unpair() {
            runOnUiThread { forgetPairing() }
        }

        @JavascriptInterface
        fun add() {
            runOnUiThread { addComputer() }
        }

        /** The page lost its computer; another one may be on. */
        @JavascriptInterface
        fun lost() {
            runOnUiThread { if (!adding) findComputer(leaveOnFail = false) }
        }

        @JavascriptInterface
        fun openExternal(url: String) {
            runOnUiThread {
                if (url.startsWith("http://") || url.startsWith("https://")) {
                    startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                }
            }
        }
    }

    companion object {
        private const val PREFS_NAME = "plinth_pairing"
        private const val KEY_PAIRING = "computer"
        private const val DEFAULT_PORT = 7337
    }
}
