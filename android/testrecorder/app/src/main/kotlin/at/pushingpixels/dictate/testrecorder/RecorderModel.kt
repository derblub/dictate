// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
// SPDX-License-Identifier: GPL-3.0-or-later

package at.pushingpixels.dictate.testrecorder

import android.Manifest
import android.app.Application
import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.annotation.RequiresPermission
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

/** Where the current sentence stands. */
sealed interface Phase {
    data object Idle : Phase

    data object Recording : Phase

    data object Uploading : Phase

    data object Uploaded : Phase

    data class Failed(
        val message: String,
    ) : Phase
}

/** At 32 kB/s this stays far below the receiver's 15 MB limit (about 7.8 minutes). */
const val MAX_RECORDING_MS = 5 * 60 * 1000L
private const val MIN_RECORDING_MS = 300L
private const val PREFS = "settings"
private const val KEY_URL = "receiver_url"

class RecorderModel(
    app: Application,
) : AndroidViewModel(app) {
    private val prefs = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private val main = Handler(Looper.getMainLooper())
    private val player = Player()

    /** Unsent takes of an earlier run are dropped: nothing stays on the phone longer than needed. */
    private val dir =
        File(app.filesDir, "recordings").apply {
            mkdirs()
            listFiles()?.forEach { it.delete() }
        }

    var receiverUrl by mutableStateOf(prefs.getString(KEY_URL, null) ?: BuildConfig.DEFAULT_RECEIVER_URL)
        private set
    var showSettings by mutableStateOf(receiverUrl.isEmpty())
    var sentences by mutableStateOf<List<Sentence>>(emptyList())
        private set
    var recorded by mutableStateOf<Set<String>>(emptySet())
        private set
    var loading by mutableStateOf(false)
        private set
    var loadError by mutableStateOf<String?>(null)
        private set
    var index by mutableIntStateOf(0)
        private set
    var phase by mutableStateOf<Phase>(Phase.Idle)
        private set
    var elapsedMs by mutableLongStateOf(0L)
        private set
    var level by mutableFloatStateOf(0f)
        private set
    var hasTake by mutableStateOf(false)
        private set
    var playing by mutableStateOf(false)
        private set
    var notice by mutableStateOf<String?>(null)

    private var recorder: Recorder? = null
    private var take: ByteArray? = null
    private var takeFile: File? = null

    val current: Sentence? get() = sentences.getOrNull(index)
    val busy: Boolean get() = phase == Phase.Recording || phase == Phase.Uploading

    init {
        if (receiverUrl.isNotEmpty()) load()
    }

    fun load() {
        if (receiverUrl.isEmpty()) {
            showSettings = true
            return
        }
        loading = true
        val url = receiverUrl
        viewModelScope.launch {
            try {
                val list = withContext(Dispatchers.IO) { ReceiverClient(url).fetchSentences() }
                val first = sentences.isEmpty()
                sentences = list.sentences
                recorded = list.recorded
                loadError = null
                if (first) {
                    index = list.sentences.indexOfFirst { it.id !in list.recorded }.takeIf { it >= 0 } ?: 0
                } else {
                    index = index.coerceIn(0, (list.sentences.size - 1).coerceAtLeast(0))
                }
            } catch (e: Exception) {
                loadError = describe(e)
            } finally {
                loading = false
            }
        }
    }

    /** Returns an error text, or null when the URL was saved. */
    fun saveReceiverUrl(text: String): String? {
        val url = normaliseReceiverUrl(text) ?: return "Bitte eine https-Adresse ohne Pfad eingeben, etwa https://rechner.tailnet.ts.net:8447"
        prefs.edit { putString(KEY_URL, url) }
        val changed = url != receiverUrl
        receiverUrl = url
        showSettings = false
        if (changed) {
            sentences = emptyList()
            recorded = emptySet()
        }
        if (changed || sentences.isEmpty()) load()
        return null
    }

    @RequiresPermission(Manifest.permission.RECORD_AUDIO)
    fun startRecording() {
        val sentence = current ?: return
        if (phase != Phase.Idle) return
        notice = null
        discardTake()
        val file = File(dir, "${sentence.id}.wav")
        val next =
            Recorder(
                file = file,
                maxMs = MAX_RECORDING_MS,
                onProgress = { lvl, ms ->
                    main.post {
                        level = lvl
                        elapsedMs = ms
                    }
                },
                onLimit = {
                    main.post {
                        if (phase == Phase.Recording) {
                            notice = "Die Aufnahme wurde nach ${MAX_RECORDING_MS / 60_000} Minuten beendet."
                            stopRecording()
                        }
                    }
                },
            )
        try {
            next.start()
        } catch (e: Exception) {
            file.delete()
            notice = "Das Mikrofon lässt sich nicht öffnen (${e.message})."
            return
        }
        recorder = next
        takeFile = file
        elapsedMs = 0
        level = 0f
        phase = Phase.Recording
    }

    fun stopRecording() {
        val active = recorder ?: return
        recorder = null
        val result = active.stop()
        level = 0f
        elapsedMs = result.durationMs
        when {
            result.failed -> {
                discardTake()
                phase = Phase.Idle
                notice = "Die Aufnahme ist fehlgeschlagen. Bitte nochmal versuchen."
            }
            result.durationMs < MIN_RECORDING_MS -> {
                discardTake()
                phase = Phase.Idle
                notice = "Die Aufnahme war zu kurz."
            }
            result.silent -> {
                discardTake()
                phase = Phase.Idle
                notice = "Die Aufnahme ist völlig still. Benutzt gerade eine andere App das Mikrofon? Bitte nochmal versuchen."
            }
            else -> {
                take = result.pcm
                hasTake = true
                upload()
            }
        }
    }

    /** Sends the take of the current sentence; the local file is deleted once the receiver confirmed it. */
    fun upload() {
        val sentence = current ?: return
        val file = takeFile ?: return
        phase = Phase.Uploading
        val url = receiverUrl
        viewModelScope.launch {
            try {
                withContext(Dispatchers.IO) { ReceiverClient(url).upload(sentence.id, file) }
                file.delete()
                if (takeFile == file) takeFile = null
                recorded = recorded + sentence.id
                if (current?.id == sentence.id) phase = Phase.Uploaded
            } catch (e: Exception) {
                if (current?.id == sentence.id) phase = Phase.Failed(describe(e))
            }
        }
    }

    fun togglePlayback() {
        if (playing) {
            player.stop()
            playing = false
            return
        }
        val pcm = take ?: return
        playing = true
        player.play(pcm) { main.post { playing = false } }
    }

    /** Nochmal: drop the take and wait for a new recording. */
    fun again() {
        if (busy) return
        discardTake()
        notice = null
        phase = Phase.Idle
    }

    fun next() = goTo(index + 1)

    fun previous() = goTo(index - 1)

    fun goTo(target: Int) {
        if (busy || target !in sentences.indices) return
        discardTake()
        notice = null
        phase = Phase.Idle
        index = target
    }

    /** The activity went to the background: never keep the microphone open there. */
    fun onBackground() {
        if (phase == Phase.Recording) stopRecording()
        if (playing) togglePlayback()
    }

    private fun discardTake() {
        player.stop()
        playing = false
        takeFile?.delete()
        takeFile = null
        take = null
        hasTake = false
        elapsedMs = 0
    }

    override fun onCleared() {
        recorder?.stop()
        recorder = null
        discardTake()
    }
}
