// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
// SPDX-License-Identifier: GPL-3.0-or-later

package at.pushingpixels.dictate.testrecorder

import java.io.File
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** 16 kHz mono 16-bit PCM, the format dictate and the receiver expect. */
const val SAMPLE_RATE = 16_000
const val BYTES_PER_SAMPLE = 2
const val WAV_HEADER_BYTES = 44

/** The canonical 44-byte RIFF/WAVE header for [dataBytes] bytes of 16 kHz mono 16-bit PCM. */
fun wavHeader(dataBytes: Int): ByteArray {
    require(dataBytes >= 0 && dataBytes % BYTES_PER_SAMPLE == 0) { "data must be whole 16-bit samples" }
    return ByteBuffer.allocate(WAV_HEADER_BYTES).order(ByteOrder.LITTLE_ENDIAN).apply {
        put("RIFF".toByteArray(Charsets.US_ASCII))
        putInt(36 + dataBytes)
        put("WAVE".toByteArray(Charsets.US_ASCII))
        put("fmt ".toByteArray(Charsets.US_ASCII))
        putInt(16) // size of the fmt chunk
        putShort(1) // PCM
        putShort(1) // mono
        putInt(SAMPLE_RATE)
        putInt(SAMPLE_RATE * BYTES_PER_SAMPLE) // byte rate
        putShort(BYTES_PER_SAMPLE.toShort()) // block align
        putShort(16) // bits per sample
        put("data".toByteArray(Charsets.US_ASCII))
        putInt(dataBytes)
    }.array()
}

/**
 * Streams 16-bit samples into a WAV file: a placeholder header first, the sizes are written on [close]. The file is
 * created fresh (an older one is replaced).
 */
class WavWriter(
    private val file: File,
) : AutoCloseable {
    private val out = RandomAccessFile(file, "rw")
    private var dataBytes = 0L
    private var closed = false

    init {
        out.setLength(0)
        out.write(wavHeader(0))
    }

    /** Bytes of PCM written so far. */
    val pcmBytes: Long get() = dataBytes

    /** Writes [count] samples of [samples] in little-endian order; returns the bytes written. */
    fun write(
        samples: ShortArray,
        count: Int = samples.size,
    ): ByteArray {
        check(!closed) { "closed" }
        val bytes = ByteBuffer.allocate(count * BYTES_PER_SAMPLE).order(ByteOrder.LITTLE_ENDIAN)
        for (i in 0 until count) bytes.putShort(samples[i])
        val array = bytes.array()
        out.write(array)
        dataBytes += array.size
        return array
    }

    override fun close() {
        if (closed) return
        closed = true
        out.use {
            it.seek(0)
            it.write(wavHeader(dataBytes.toInt()))
            it.fd.sync()
        }
    }
}
