// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
// SPDX-License-Identifier: GPL-3.0-or-later

package at.pushingpixels.dictate.testrecorder

import org.json.JSONException
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.net.ConnectException
import java.net.HttpURLConnection
import java.net.NoRouteToHostException
import java.net.SocketTimeoutException
import java.net.URI
import java.net.URL
import java.net.UnknownHostException
import javax.net.ssl.SSLException

data class Sentence(
    val id: String,
    val text: String,
)

data class SentenceList(
    val sentences: List<Sentence>,
    val recorded: Set<String>,
)

/** Why a call to the receiver failed; [describe] turns it into the German text the screen shows. */
sealed class ReceiverException(
    message: String,
    cause: Throwable? = null,
) : IOException(message, cause) {
    class NotFound(
        cause: Throwable,
    ) : ReceiverException("host not found", cause)

    class Unreachable(
        cause: Throwable,
    ) : ReceiverException("receiver unreachable", cause)

    class Tls(
        cause: Throwable,
    ) : ReceiverException("TLS failed", cause)

    class Http(
        val status: Int,
        val detail: String,
    ) : ReceiverException("HTTP $status")

    class BadAnswer(
        detail: String,
    ) : ReceiverException(detail)
}

private val ID_PATTERN = Regex("^[A-Za-z0-9_-]{1,32}$")

/**
 * Checks a receiver URL typed into the settings: https only, a host, no path beyond `/`, no query. Returns the URL
 * without a trailing slash, or null.
 */
fun normaliseReceiverUrl(text: String): String? {
    val trimmed = text.trim().trimEnd('/')
    val uri =
        try {
            URI(trimmed)
        } catch (_: Exception) {
            return null
        }
    if (uri.scheme != "https" || uri.host.isNullOrEmpty() || uri.userInfo != null) return null
    if (!uri.rawPath.isNullOrEmpty() || uri.rawQuery != null || uri.rawFragment != null) return null
    return trimmed
}

/** The receiver on the development machine (tests/speech/recorder_server.py behind `tailscale serve`). */
class ReceiverClient(
    baseUrl: String,
    private val connectTimeoutMs: Int = 10_000,
    private val readTimeoutMs: Int = 60_000,
) {
    private val base = baseUrl.trimEnd('/')

    fun fetchSentences(): SentenceList {
        val (status, body) = call(URL("$base/api/sentences"), "GET") { }
        if (status != 200) throw ReceiverException.BadAnswer("status $status instead of 200")
        try {
            val json = JSONObject(body)
            val array = json.getJSONArray("sentences")
            val sentences =
                (0 until array.length()).map { i ->
                    val item = array.getJSONObject(i)
                    Sentence(item.getString("id"), item.getString("text"))
                }
            if (sentences.any { !ID_PATTERN.matches(it.id) }) throw ReceiverException.BadAnswer("bad sentence id")
            val recordedArray = json.getJSONArray("recorded")
            val recorded = (0 until recordedArray.length()).map { recordedArray.getString(it) }.toSet()
            return SentenceList(sentences, recorded)
        } catch (e: JSONException) {
            throw ReceiverException.BadAnswer("not the receiver's JSON: ${e.message}")
        }
    }

    /**
     * Sends one WAV; returns normally only when the receiver confirmed it: status 201 and an answer naming this id
     * and exactly the bytes sent. Anything else (another service answering 200, a proxy page) is an error, so the
     * caller keeps the take.
     */
    fun upload(
        id: String,
        wav: File,
    ) {
        require(ID_PATTERN.matches(id)) { "bad sentence id" }
        val length = wav.length()
        val (status, body) =
            call(URL("$base/api/recording/$id"), "PUT") { connection ->
                connection.doOutput = true
                connection.setRequestProperty("Content-Type", "audio/wav")
                connection.setFixedLengthStreamingMode(length)
                connection.outputStream.use { out -> wav.inputStream().use { it.copyTo(out) } }
            }
        if (status != 201) throw ReceiverException.BadAnswer("status $status instead of 201")
        val confirmed =
            try {
                val json = JSONObject(body)
                json.optString("id") == id && json.optLong("bytes", -1) == length
            } catch (_: JSONException) {
                false
            }
        if (!confirmed) throw ReceiverException.BadAnswer("the receiver did not confirm this recording")
    }

    private fun call(
        url: URL,
        method: String,
        send: (HttpURLConnection) -> Unit,
    ): Pair<Int, String> {
        val connection = url.openConnection() as HttpURLConnection
        try {
            connection.requestMethod = method
            connection.connectTimeout = connectTimeoutMs
            connection.readTimeout = readTimeoutMs
            connection.instanceFollowRedirects = false
            connection.useCaches = false
            connection.setRequestProperty("Accept", "application/json")
            send(connection)
            val status = connection.responseCode
            val stream = if (status in 200..299) connection.inputStream else connection.errorStream
            val text = stream?.use { it.readBytes().toString(Charsets.UTF_8) } ?: ""
            if (status !in 200..299) throw ReceiverException.Http(status, errorDetail(text))
            return status to text
        } catch (e: ReceiverException) {
            throw e
        } catch (e: UnknownHostException) {
            throw ReceiverException.NotFound(e)
        } catch (e: SSLException) {
            throw ReceiverException.Tls(e)
        } catch (e: ConnectException) {
            throw ReceiverException.Unreachable(e)
        } catch (e: NoRouteToHostException) {
            throw ReceiverException.Unreachable(e)
        } catch (e: SocketTimeoutException) {
            throw ReceiverException.Unreachable(e)
        } catch (e: IOException) {
            throw ReceiverException.Unreachable(e)
        } finally {
            connection.disconnect()
        }
    }

    private fun errorDetail(text: String): String =
        try {
            JSONObject(text).optString("error", "")
        } catch (_: JSONException) {
            ""
        }.take(200)
}

/** The German text for the screen. */
fun describe(error: Throwable): String =
    when (error) {
        is ReceiverException.NotFound ->
            "Empfänger nicht gefunden. Ist Tailscale auf dem Gerät an?"
        is ReceiverException.Unreachable ->
            "Empfänger nicht erreichbar. Ist Tailscale an und läuft der Empfänger auf dem Rechner?"
        is ReceiverException.Tls ->
            "Sichere Verbindung zum Empfänger fehlgeschlagen. Stimmt die Adresse in den Einstellungen?"
        is ReceiverException.Http ->
            when (error.status) {
                403 -> "Der Empfänger nimmt nur Anfragen über Tailscale vom eingetragenen Konto an (Fehler 403)."
                408 -> "Das Senden hat zu lange gedauert (Fehler 408). Ist die Verbindung langsam?"
                404 -> "Der Empfänger kennt diesen Satz oder diese Adresse nicht (Fehler 404)."
                413 -> "Die Aufnahme ist zu groß für den Empfänger (Fehler 413)."
                503 -> "Der Empfänger ist gerade beschäftigt (Fehler 503). Bitte gleich nochmal senden."
                422 -> "Der Empfänger lehnt das Audioformat ab (Fehler 422): ${error.detail}"
                else -> "Der Empfänger meldet Fehler ${error.status}${if (error.detail.isEmpty()) "" else ": ${error.detail}"}"
            }
        is ReceiverException.BadAnswer -> "Unerwartete Antwort vom Empfänger. Stimmt die Adresse in den Einstellungen?"
        else -> "Unerwarteter Fehler: ${error.javaClass.simpleName}"
    }
