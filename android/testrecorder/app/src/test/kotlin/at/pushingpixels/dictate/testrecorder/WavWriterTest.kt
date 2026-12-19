// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
// SPDX-License-Identifier: GPL-3.0-or-later

package at.pushingpixels.dictate.testrecorder

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.nio.ByteBuffer
import java.nio.ByteOrder

class WavWriterTest {
    @get:Rule
    val tmp = TemporaryFolder()

    private fun le(bytes: ByteArray) = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)

    @Test
    fun headerDescribes16kHzMono16BitPcm() {
        val header = le(wavHeader(3200))
        val ascii = { from: Int -> String(wavHeader(3200), from, 4, Charsets.US_ASCII) }
        assertEquals("RIFF", ascii(0))
        assertEquals(36 + 3200, header.getInt(4))
        assertEquals("WAVE", ascii(8))
        assertEquals("fmt ", ascii(12))
        assertEquals(16, header.getInt(16))
        assertEquals(1, header.getShort(20).toInt()) // PCM
        assertEquals(1, header.getShort(22).toInt()) // mono
        assertEquals(16_000, header.getInt(24))
        assertEquals(32_000, header.getInt(28))
        assertEquals(2, header.getShort(32).toInt())
        assertEquals(16, header.getShort(34).toInt())
        assertEquals("data", ascii(36))
        assertEquals(3200, header.getInt(40))
    }

    @Test
    fun writerPatchesSizesAndKeepsSamplesInOrder() {
        val file = tmp.newFile("take.wav")
        val first = ShortArray(1000) { (it * 7).toShort() }
        val second = shortArrayOf(-1, Short.MIN_VALUE, Short.MAX_VALUE)
        WavWriter(file).use { writer ->
            writer.write(first)
            writer.write(second, 2)
            assertEquals(2004L, writer.pcmBytes)
        }
        val bytes = file.readBytes()
        assertEquals(44 + 2004, bytes.size)
        assertArrayEquals(wavHeader(2004), bytes.copyOfRange(0, 44))
        val data = le(bytes)
        assertEquals(7, data.getShort(44 + 2).toInt())
        assertEquals(-1, data.getShort(44 + 2000).toInt())
        assertEquals(Short.MIN_VALUE, data.getShort(44 + 2002))
    }

    @Test
    fun writeReturnsTheLittleEndianBytes() {
        val file = tmp.newFile("bytes.wav")
        WavWriter(file).use { writer ->
            assertArrayEquals(byteArrayOf(0x34, 0x12, 0xFF.toByte(), 0xFF.toByte()), writer.write(shortArrayOf(0x1234, -1)))
        }
    }

    @Test
    fun emptyTakeIsAHeaderOnly() {
        val file = tmp.newFile("empty.wav")
        WavWriter(file).close()
        assertArrayEquals(wavHeader(0), file.readBytes())
    }

    @Test
    fun anOlderFileIsReplaced() {
        val file = tmp.newFile("old.wav")
        file.writeBytes(ByteArray(10_000) { 1 })
        WavWriter(file).use { it.write(ShortArray(10)) }
        assertEquals(44 + 20L, file.length())
    }

    @Test
    fun peakLevelSpansMinus60To0Dbfs() {
        assertEquals(0f, peakLevel(ShortArray(100), 100), 0f)
        assertEquals(1f, peakLevel(shortArrayOf(Short.MIN_VALUE), 1), 0.001f)
        // -30 dBFS: 32768 × 10^(-30/20) ≈ 1036 is half way up the meter.
        assertEquals(0.5f, peakLevel(shortArrayOf(0, -1036, 5), 3), 0.01f)
        // The count limits the samples looked at.
        assertEquals(0f, peakLevel(shortArrayOf(0, Short.MAX_VALUE), 1), 0f)
    }
}
