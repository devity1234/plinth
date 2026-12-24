package studio.plinth

import android.content.Context
import android.net.Uri
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

/** A computer this phone was paired with. It can have an address at home and one on a private network such as Tailscale. */
data class Pairing(val addresses: List<String>, val token: String)

/** Where Plinth answers right now, and the key to it. */
data class Home(val base: String, val token: String) {
    fun owns(url: Uri?): Boolean = url != null && Uri.parse(base).let { it.scheme == url.scheme && it.host == url.host && it.port == url.port }
}

class Found(val home: Home?, val refused: Boolean)

/** The paired computers. Any of them that is on does the work with its own subscriptions. */
class Computers(context: Context) {
    private val saved = context.getSharedPreferences("plinth_pairing", Context.MODE_PRIVATE)
    var list: List<Pairing> = load()
        private set

    // A question to a computer that is off can't be called back, so it runs out here without holding up anything.
    private val asking = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    /** The key is the computer: pairing the same one again only updates its addresses. */
    fun add(pairing: Pairing) {
        list = listOf(pairing) + list.filter { it.token != pairing.token }
        val all = JSONArray(list.map { JSONObject().put("addresses", JSONArray(it.addresses)).put("token", it.token) })
        saved.edit().putString("computer", all.toString()).apply()
    }

    fun forget() {
        list = emptyList()
        saved.edit().clear().apply()
    }

    private fun load(): List<Pairing> {
        val raw = saved.getString("computer", null) ?: return emptyList()
        return try {
            // Earlier versions kept a single computer.
            val all = if (raw.startsWith("[")) JSONArray(raw) else JSONArray().put(JSONObject(raw))
            (0 until all.length()).map { all.getJSONObject(it) }.map { one ->
                val addresses = one.getJSONArray("addresses")
                Pairing((0 until addresses.length()).map { addresses.getString(it) }, one.getString("token"))
            }
        } catch (_: Exception) {
            emptyList()
        }
    }

    /** The computer in use is asked first; if it stays silent, all of them at once. */
    suspend fun find(favourite: String?): Found {
        val first = list.firstOrNull { it.token == favourite }
        if (first != null && list.size > 1) {
            withTimeoutOrNull(2000) { ask(listOf(first)) }?.takeIf { it.home != null }?.let { return it }
        }
        return ask(list)
    }

    /** Asks every address at the same time and takes the first that knows its key. */
    suspend fun ask(pairings: List<Pairing>): Found {
        val answers = Channel<Found>(Channel.UNLIMITED)
        val doors = pairings.flatMap { p -> p.addresses.map { Home(it, p.token) } }
        doors.forEach { door -> asking.launch { answers.send(knock(door)) } }
        var refused = false
        repeat(doors.size) {
            val answer = answers.receive()
            if (answer.home != null) return answer
            refused = refused || answer.refused
        }
        return Found(null, refused)
    }

    private fun knock(door: Home): Found {
        return try {
            val c = URL("${door.base}/api/pairing").openConnection() as HttpURLConnection
            // The sign-in page of a hotel network answers for everyone. It must not pass for Plinth.
            c.instanceFollowRedirects = false
            c.connectTimeout = 4000
            c.readTimeout = 5000
            c.setRequestProperty("Authorization", "Bearer ${door.token}")
            try {
                when (c.responseCode) {
                    200 -> Found(door.takeIf { JSONObject(c.inputStream.bufferedReader().readText()).has("on") }, false)
                    401 -> Found(null, true)
                    else -> Found(null, false)
                }
            } finally {
                c.disconnect()
            }
        } catch (_: Exception) {
            Found(null, false)
        }
    }

    companion object {
        /** Reads the link behind the code on the computer: http://192.168.1.20:7337/#pair=KEY&also=100.64.0.3 */
        fun read(link: String): Pairing? {
            val url = Uri.parse(link.trim())
            val scheme = url.scheme?.lowercase()?.takeIf { it == "http" || it == "https" } ?: return null
            val host = url.host?.takeIf { it.isNotBlank() } ?: return null
            val given = (url.fragment ?: return null).split("&").associate { it.substringBefore("=") to it.substringAfter("=", "") }
            val token = given["pair"]?.takeIf { Regex("[\\w-]+").matches(it) } ?: return null
            val port = if (url.port > 0) ":${url.port}" else if (scheme == "http") ":7337" else ""
            val hosts = listOf(host) + given["also"].orEmpty().split(",").map { it.trim() }.filter { Regex("[\\w.-]+").matches(it) }
            return Pairing(hosts.distinct().map { "$scheme://$it$port" }, token)
        }
    }
}
