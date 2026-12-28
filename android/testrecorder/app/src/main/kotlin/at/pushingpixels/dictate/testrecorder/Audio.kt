// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
// SPDX-License-Identifier: GPL-3.0-or-later

package at.pushingpixels.dictate.testrecorder

import android.Manifest
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import androidx.annotation.RequiresPermission
import java.io.ByteArrayOutputStream
import java.io.File
import kotlin.math.abs
import kotlin.math.log10
import kotlin.math.max

/** Peak level of [count] samples on a 0..1 scale over the range -60 dBFS .. 0 dBFS, for the level meter. */
fun peakLevel(
    samples: ShortArray,
    count: Int,
): Float {
    var peak = 0
    for (i in 0 until count) peak = max(peak, abs(samples[i].toInt()))
    if (peak == 0) return 0f
    val db = 20 * log10(peak / 32768.0)
    return ((db + 60) / 60).toFloat().coerceIn(0f, 1f)
}

/**
 * Records 16 kHz mono 16-bit PCM from the VOICE_RECOGNITION source (no voice-call processing) into a WAV file and,
 * for playback, into memory. Reading runs on its own thread; [onProgress] and [onLimit] are called from it.
 */
class Recorder(
    private val file: File,
    private val maxMs: Long,
    private val onProgress: (level: Float, elapsedMs: Long) -> Unit,
    private val onLimit: () -> Unit,
) {
    class Take(
        val pcm: ByteArray,
        val durationMs: Long,
        val failed: Boolean,
        /** Not a single non-zero sample: since Android 10 a microphone held by another app delivers silence. */
        val silent: Boolean,
    )

    @Volatile private var running = false

    @Volatile private var failed = false

    @Volatile private var anySound = false
    private var thread: Thread? = null
    private val pcm = ByteArrayOutputStream()
    private var elapsedMs = 0L

    @RequiresPermission(Manifest.permission.RECORD_AUDIO)
    fun start() {
        val minimum =
            AudioRecord.getMinBufferSize(SAMPLE_RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        check(minimum > 0) { "16 kHz mono 16-bit is not supported here" }
        val record =
            AudioRecord(
                MediaRecorder.AudioSource.VOICE_RECOGNITION,
                SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                max(minimum, SAMPLE_RATE * BYTES_PER_SAMPLE / 2),
            )
        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            error("microphone not available")
        }
        val writer =
            try {
                WavWriter(file)
            } catch (e: Exception) {
                record.release() // never leave the microphone open, for example when the storage is full
                throw e
            }
        val started =
            try {
                record.startRecording()
                record.recordingState == AudioRecord.RECORDSTATE_RECORDING
            } catch (_: Exception) {
                false
            }
        if (!started) {
            record.release()
            runCatching { writer.close() }
            error("microphone did not start")
        }
        running = true
        thread =
            Thread({ loop(record, writer) }, "recorder").apply { start() }
    }

    private fun loop(
        record: AudioRecord,
        writer: WavWriter,
    ) {
        val buffer = ShortArray(SAMPLE_RATE / 10) // 100 ms
        var limitReached = false
        try {
            while (running) {
                val n = record.read(buffer, 0, buffer.size)
                if (n < 0) {
                    failed = true
                    break
                }
                if (n == 0) continue
                pcm.write(writer.write(buffer, n))
                if (!anySound) anySound = (0 until n).any { buffer[it].toInt() != 0 }
                elapsedMs = writer.pcmBytes * 1000 / (SAMPLE_RATE * BYTES_PER_SAMPLE)
                onProgress(peakLevel(buffer, n), elapsedMs)
                if (elapsedMs >= maxMs) {
                    limitReached = true
                    break
                }
            }
        } catch (_: Exception) {
            failed = true
        } finally {
            runCatching { record.stop() }
            record.release()
            runCatching { writer.close() }.onFailure { failed = true }
        }
        if (limitReached) onLimit()
    }

    /** Stops recording and returns the take; the WAV file is complete when this returns. */
    fun stop(): Take {
        running = false
        thread?.join()
        thread = null
        return Take(pcm.toByteArray(), elapsedMs, failed, silent = !anySound)
    }
}

/** Plays a take from memory; the WAV file may already be gone after the upload. */
class Player {
    @Volatile private var playing = false
    private var thread: Thread? = null

    fun play(
        pcm: ByteArray,
        onDone: () -> Unit,
    ) {
        stop()
        val minimum =
            AudioTrack.getMinBufferSize(SAMPLE_RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val track =
            AudioTrack
                .Builder()
                .setAudioAttributes(
                    AudioAttributes
                        .Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build(),
                ).setAudioFormat(
                    AudioFormat
                        .Builder()
                        .setSampleRate(SAMPLE_RATE)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .build(),
                ).setBufferSizeInBytes(max(minimum, 8192) * 2)
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build()
        playing = true
        thread =
            Thread({
                try {
                    track.play()
                    var offset = 0
                    while (playing && offset < pcm.size) {
                        val n = track.write(pcm, offset, minOf(8192, pcm.size - offset))
                        if (n < 0) break
                        offset += n
                    }
                    // Wait until the buffered rest has been heard.
                    val frames = pcm.size / BYTES_PER_SAMPLE
                    val deadline = System.currentTimeMillis() + 2_000
                    while (playing && track.playbackHeadPosition < frames && System.currentTimeMillis() < deadline) {
                        Thread.sleep(20)
                    }
                } catch (_: Exception) {
                    // Playback is a convenience; a failure just ends it.
                } finally {
                    runCatching { track.stop() }
                    track.release()
                    playing = false
                    onDone()
                }
            }, "player").apply { start() }
    }

    fun stop() {
        playing = false
        thread?.join()
        thread = null
    }
}
