// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
// SPDX-License-Identifier: GPL-3.0-or-later

package at.pushingpixels.dictate.testrecorder

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.net.InetSocketAddress
import java.net.ServerSocket

/** The upload client against a local test server (com.sun.net.httpserver), plain http on 127.0.0.1. */
class ReceiverClientTest {
    @get:Rule
    val tmp = TemporaryFolder()

    private lateinit var server: HttpServer
    private lateinit var base: String

    private class Seen(
        val method: String,
        val path: String,
        val contentType: String?,
        val contentLength: String?,
        val body: ByteArray,
    )

    private val seen = mutableListOf<Seen>()
    private var answer: (HttpExchange) -> Pair<Int, String> = { 200 to "{}" }

    @Before
    fun start() {
        server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        server.createContext("/") { exchange ->
            val body = exchange.requestBody.readBytes()
            synchronized(seen) {
                seen +=
                    Seen(
                        exchange.requestMethod,
                        exchange.requestURI.rawPath,
                        exchange.requestHeaders.getFirst("Content-Type"),
                        exchange.requestHeaders.getFirst("Content-Length"),
                        body,
                    )
            }
            val (status, text) = answer(exchange)
            val bytes = text.toByteArray()
            exchange.responseHeaders.add("Content-Type", "application/json")
            // -1: no body at all (0 would mean chunked)
            exchange.sendResponseHeaders(status, if (bytes.isEmpty()) -1 else bytes.size.toLong())
            exchange.responseBody.use { it.write(bytes) }
        }
        server.start()
        base = "http://127.0.0.1:${server.address.port}"
    }

    @After
    fun stop() {
        server.stop(0)
    }

    @Test
    fun fetchesSentencesAndRecordedIds() {
        answer = {
            200 to """{"sentences":[{"id":"01","text":"Erster Satz Punkt"},{"id":"02","text":"Zweiter"}],"recorded":["02"]}"""
        }
        val list = ReceiverClient(base).fetchSentences()
        assertEquals(listOf(Sentence("01", "Erster Satz Punkt"), Sentence("02", "Zweiter")), list.sentences)
        assertEquals(setOf("02"), list.recorded)
        assertEquals("GET", seen.single().method)
        assertEquals("/api/sentences", seen.single().path)
    }

    @Test
    fun uploadsTheWavWithTypeAndLength() {
        answer = { 201 to """{"id":"07","bytes":64}""" }
        val wav = tmp.newFile("07.wav")
        WavWriter(wav).use { it.write(ShortArray(10) { i -> i.toShort() }) }
        ReceiverClient("$base/").upload("07", wav)
        val request = seen.single()
        assertEquals("PUT", request.method)
        assertEquals("/api/recording/07", request.path)
        assertEquals("audio/wav", request.contentType)
        assertEquals("64", request.contentLength)
        assertArrayEquals(wav.readBytes(), request.body)
    }

    @Test
    fun refusalsCarryStatusAndTheReceiversReason() {
        answer = { 422 to """{"error":"need a 16 kHz mono 16-bit PCM WAV: not mono"}""" }
        val wav = tmp.newFile("01.wav")
        WavWriter(wav).use { it.write(ShortArray(4)) }
        try {
            ReceiverClient(base).upload("01", wav)
            fail("expected a refusal")
        } catch (e: ReceiverException.Http) {
            assertEquals(422, e.status)
            assertEquals("need a 16 kHz mono 16-bit PCM WAV: not mono", e.detail)
            assertTrue(describe(e).contains("Fehler 422"))
        }
    }

    @Test
    fun onlyA201ThatNamesTheIdAndTheBytesConfirmsAnUpload() {
        val wav = tmp.newFile("07.wav")
        WavWriter(wav).use { it.write(ShortArray(10)) } // 64 bytes
        val notConfirmations =
            listOf(
                200 to """{"id":"07","bytes":64}""", // another service answering 200
                204 to "",
                200 to "{}",
                201 to "{}",
                201 to """{"id":"08","bytes":64}""",
                201 to """{"id":"07","bytes":63}""",
                201 to "<html>ok</html>",
            )
        for ((status, text) in notConfirmations) {
            answer = { status to text }
            try {
                ReceiverClient(base).upload("07", wav)
                fail("$status $text must not count as stored")
            } catch (_: ReceiverException.BadAnswer) {
            }
        }
        answer = { 201 to """{"id":"07","bytes":64}""" }
        ReceiverClient(base).upload("07", wav)
    }

    @Test
    fun sentencesNeedA200() {
        answer = { 204 to "" }
        try {
            ReceiverClient(base).fetchSentences()
            fail("expected an error")
        } catch (_: ReceiverException.BadAnswer) {
        }
    }

    @Test
    fun aMissingHeaderRefusalIsExplained() {
        answer = { 403 to """{"error":"only through tailscale serve"}""" }
        try {
            ReceiverClient(base).fetchSentences()
            fail("expected a refusal")
        } catch (e: ReceiverException.Http) {
            assertEquals(403, e.status)
            assertTrue(describe(e).contains("Tailscale"))
        }
    }

    @Test
    fun aReceiverThatIsDownIsUnreachable() {
        val port = ServerSocket(0, 1, java.net.InetAddress.getByName("127.0.0.1")).use { it.localPort }
        try {
            ReceiverClient("http://127.0.0.1:$port", connectTimeoutMs = 2_000).fetchSentences()
            fail("expected an error")
        } catch (e: ReceiverException.Unreachable) {
            assertTrue(describe(e).contains("nicht erreichbar"))
        }
    }

    @Test
    fun anAnswerThatIsNotTheReceiversJsonIsRefused() {
        answer = { 200 to "<html>login</html>" }
        try {
            ReceiverClient(base).fetchSentences()
            fail("expected an error")
        } catch (_: ReceiverException.BadAnswer) {
        }
        answer = { 200 to """{"sentences":[{"id":"../x","text":"t"}],"recorded":[]}""" }
        try {
            ReceiverClient(base).fetchSentences()
            fail("expected an error")
        } catch (_: ReceiverException.BadAnswer) {
        }
    }

    @Test
    fun badIdsAreNeverSent() {
        val wav = tmp.newFile("x.wav")
        try {
            ReceiverClient(base).upload("../01", wav)
            fail("expected a refusal")
        } catch (_: IllegalArgumentException) {
        }
        assertTrue(seen.isEmpty())
    }

    @Test
    fun receiverUrlsMustBeHttpsWithoutPath() {
        assertEquals("https://host.example.ts.net:8447", normaliseReceiverUrl(" https://host.example.ts.net:8447/ "))
        assertEquals("https://host", normaliseReceiverUrl("https://host"))
        assertNull(normaliseReceiverUrl("http://host:8447"))
        assertNull(normaliseReceiverUrl("https://host:8447/api"))
        assertNull(normaliseReceiverUrl("https://host:8447?x=1"))
        assertNull(normaliseReceiverUrl("https://user@host:8447"))
        assertNull(normaliseReceiverUrl("host:8447"))
        assertNull(normaliseReceiverUrl("https://"))
        assertNull(normaliseReceiverUrl("https://ho st"))
    }
}
