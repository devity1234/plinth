package studio.plinth

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Bundle
import android.view.View
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.URLUtil
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.addCallback
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.lifecycleScope
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import com.google.android.material.appbar.MaterialToolbar
import com.google.android.material.dialog.MaterialAlertDialogBuilder
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.UUID

/**
 * A browser for model sites. The person signs in there as always; when they press the site's own
 * print or download button, the model goes to Plinth.
 */
class SiteActivity : AppCompatActivity() {
    private lateinit var web: WebView
    private lateinit var bar: MaterialToolbar
    private lateinit var busy: View
    private lateinit var home: Home

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(state: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(state)
        setContentView(R.layout.activity_site)
        home = Home(intent.getStringExtra(BASE).orEmpty(), intent.getStringExtra(TOKEN).orEmpty())
        web = findViewById(R.id.siteWeb)
        bar = findViewById(R.id.siteBar)
        busy = findViewById(R.id.siteBusy)
        ViewCompat.setOnApplyWindowInsetsListener(findViewById(R.id.siteRoot)) { view, insets ->
            val edge = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime())
            view.setPadding(edge.left, edge.top, edge.right, edge.bottom)
            WindowInsetsCompat.CONSUMED
        }
        bar.setNavigationOnClickListener { finish() }
        onBackPressedDispatcher.addCallback(this) { if (web.canGoBack()) web.goBack() else finish() }

        web.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            allowFileAccess = false
            useWideViewPort = true
            loadWithOverviewMode = true
            builtInZoomControls = true
            displayZoomControls = false
            // The phone versions of these sites offer their own apps instead of the file.
            val version = Regex("Chrome/\\S+").find(userAgentString)?.value ?: "Chrome/130.0.0.0"
            userAgentString = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) $version Safari/537.36"
        }
        CookieManager.getInstance().setAcceptThirdPartyCookies(web, true)
        // The same script as in the browser extension: it turns "open in slicer" links into plinth:// ones.
        val script = assets.open("catch.js").bufferedReader().use { it.readText() }
        val early = WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)
        if (early) WebViewCompat.addDocumentStartJavaScript(web, script, setOf("*"))
        web.webViewClient = object : WebViewClient() {
            override fun onPageStarted(view: WebView, url: String?, icon: Bitmap?) {
                bar.title = url?.let { Uri.parse(it).host }
                if (!early) view.evaluateJavascript(script, null)
            }

            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean =
                take(request.url) || request.url.scheme !in setOf("http", "https", "about", "blob", "data")

            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                finish()
                return true
            }
        }
        web.setDownloadListener { url, agent, disposition, type, _ -> bring(url, agent, disposition, type) }
        web.loadUrl(intent.getStringExtra(START).orEmpty())
    }

    override fun onDestroy() {
        web.destroy()
        super.onDestroy()
    }

    /** The page script turns most slicer links into plinth://open?file=...&page=... */
    private fun take(url: Uri): Boolean {
        val scheme = url.scheme.orEmpty().lowercase()
        val file = when (scheme) {
            // The script could not catch this one. The computer can read it as it is.
            in SLICERS -> url.toString()
            "plinth" -> url.getQueryParameter("file") ?: return true
            else -> return false
        }
        val page = (if (scheme == "plinth") url.getQueryParameter("page") else null) ?: web.url
        setResult(RESULT_OK, Intent().putExtra(FILE, file).putExtra(PAGE, page))
        finish()
        return true
    }

    /** Gets the file the way the site's own page would, and hands it to the computer. */
    private fun bring(url: String, agent: String?, disposition: String?, type: String?) {
        if (busy.visibility == View.VISIBLE) return
        if (!url.startsWith("https://") && !url.startsWith("http://")) return tell(getString(R.string.site_other_button))
        val page = web.url.orEmpty()
        // Names with accents or other scripts come in the form filename*=UTF-8''name.
        val wide = Regex("filename\\*=(?:UTF-8|utf-8)''([^;]+)").find(disposition.orEmpty())?.groupValues?.get(1)?.let(Uri::decode)
        val given = wide ?: Regex("filename=\"?([^\";]+)\"?").find(disposition.orEmpty())?.groupValues?.get(1)
        val name = (given ?: URLUtil.guessFileName(url, disposition, type)).replace(Regex("[\"\\r\\n/\\\\]"), "_")
        busy.visibility = View.VISIBLE
        lifecycleScope.launch {
            val answer = runCatching {
                withContext(Dispatchers.IO) {
                    val file = File.createTempFile("model", null, cacheDir)
                    try {
                        fetch(url, agent, page, file)
                        send(file, name, page)
                    } finally {
                        file.delete()
                    }
                }
            }
            busy.visibility = View.GONE
            val ids = answer.getOrNull()?.optJSONArray("ids")
            if (ids != null && ids.length() > 0) {
                setResult(RESULT_OK, Intent().putExtra(IDS, Array(ids.length()) { ids.getString(it) }))
                finish()
            } else {
                val why = answer.getOrNull()?.optString("error")?.takeIf { it.isNotEmpty() }
                tell(why ?: getString(R.string.site_failed, answer.exceptionOrNull()?.localizedMessage.orEmpty()))
            }
        }
    }

    private fun fetch(url: String, agent: String?, page: String, into: File) {
        var at = URL(url)
        // Followed by hand: Java stops where http turns into https and does not know 308, and every
        // address on the way has to get its own cookies and never those of the site before it.
        repeat(8) {
            val c = at.openConnection() as HttpURLConnection
            c.instanceFollowRedirects = false
            c.connectTimeout = 20_000
            c.readTimeout = 60_000
            CookieManager.getInstance().getCookie(at.toString())?.let { c.setRequestProperty("Cookie", it) }
            agent?.let { c.setRequestProperty("User-Agent", it) }
            c.setRequestProperty("Referer", page)
            try {
                val to = c.getHeaderField("Location")
                if (c.responseCode in setOf(301, 302, 303, 307, 308) && to != null) {
                    at = URL(at, to)
                    check(at.protocol == "https" || at.protocol == "http") { "The site sent something else." }
                    return@repeat
                }
                check(c.responseCode == 200) { "The site answered ${c.responseCode}." }
                c.inputStream.use { from -> into.outputStream().use { from.copyTo(it) } }
                return
            } finally {
                c.disconnect()
            }
        }
        error("The site sent the download around in circles.")
    }

    private fun send(file: File, name: String, page: String): JSONObject {
        val edge = "plinth-${UUID.randomUUID()}"
        val head = ("--$edge\r\nContent-Disposition: form-data; name=\"page\"\r\n\r\n$page\r\n" +
            "--$edge\r\nContent-Disposition: form-data; name=\"file\"; filename=\"$name\"\r\n\r\n").toByteArray()
        val tail = "\r\n--$edge--\r\n".toByteArray()
        val c = URL("${home.base}/api/import").openConnection() as HttpURLConnection
        c.requestMethod = "POST"
        c.doOutput = true
        c.connectTimeout = 10_000
        c.readTimeout = 120_000
        c.setRequestProperty("Authorization", "Bearer ${home.token}")
        c.setRequestProperty("Content-Type", "multipart/form-data; boundary=$edge")
        c.setFixedLengthStreamingMode(head.size + file.length() + tail.size)
        try {
            c.outputStream.use { to ->
                to.write(head)
                file.inputStream().use { it.copyTo(to) }
                to.write(tail)
            }
            val body = if (c.responseCode < 400) c.inputStream else c.errorStream
            return JSONObject(body?.bufferedReader()?.use { it.readText() }.orEmpty().ifEmpty { "{}" })
        } finally {
            c.disconnect()
        }
    }

    private fun tell(text: String) {
        if (!isFinishing) MaterialAlertDialogBuilder(this).setTitle(R.string.site_problem).setMessage(text).setPositiveButton(android.R.string.ok, null).show()
    }

    companion object {
        const val FILE = "file"
        const val PAGE = "page"
        const val IDS = "ids"
        private const val START = "start"
        private const val BASE = "base"
        private const val TOKEN = "token"
        private val SLICERS = setOf("bambustudio", "bambustudioopen", "orcaslicer", "snapmaker-orca", "snapmakerorca", "prusaslicer", "crealityprintlink", "cura", "elegooslicer")

        fun open(from: Context, url: String, home: Home): Intent =
            Intent(from, SiteActivity::class.java).putExtra(START, url).putExtra(BASE, home.base).putExtra(TOKEN, home.token)
    }
}
