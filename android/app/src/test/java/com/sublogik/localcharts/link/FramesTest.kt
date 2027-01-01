package com.sublogik.localcharts.link

import org.junit.Assert.*
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.IOException

class FramesTest {
    private fun reader(vararg parts: ByteArray) = Frames.Reader(ByteArrayInputStream(parts.fold(ByteArray(0), ByteArray::plus)))

    /** A frame as the server writes it. */
    private fun server(head: Int, payload: ByteArray) = byteArrayOf(head.toByte()) + when {
        payload.size < 126 -> byteArrayOf(payload.size.toByte())
        payload.size < 65536 -> byteArrayOf(126, (payload.size shr 8).toByte(), payload.size.toByte())
        else -> byteArrayOf(127, 0, 0, 0, 0, 0, (payload.size shr 16).toByte(), (payload.size shr 8).toByte(), payload.size.toByte())
    } + payload

    @Test fun masksWhatThePhoneSends() {
        // The example of RFC 6455, 5.7.
        val mask = byteArrayOf(0x37, 0xfa.toByte(), 0x21, 0x3d)
        val wire = Frames.write(Frames.TEXT, "Hello".toByteArray(), mask)
        assertEquals("818537fa213d7f9f4d5158", wire.joinToString("") { "%02x".format(it) })
        assertEquals(4 + 4 + 300, Frames.write(Frames.TEXT, ByteArray(300)).size)
        assertEquals(10 + 4 + 70_000, Frames.write(Frames.TEXT, ByteArray(70_000)).size)
        assertEquals(1000, Frames.code(Frames.Frame(Frames.CLOSE, byteArrayOf(3, 0xe8.toByte()))))
        assertNull(Frames.code(Frames.Frame(Frames.CLOSE, ByteArray(0))))
    }

    @Test fun joinsPartsAndPassesAPingBetweenThem() {
        val big = ByteArray(200_000) { (it % 90 + 32).toByte() }
        val frames = reader(server(0x01, big.copyOf(100_000)), server(0x89, byteArrayOf(5)), server(0x80, big.copyOfRange(100_000, 200_000)), server(0x81, "x".toByteArray()))
        frames.next().let { assertEquals(Frames.PING, it.kind); assertArrayEquals(byteArrayOf(5), it.payload) }
        frames.next().let { assertEquals(Frames.TEXT, it.kind); assertArrayEquals(big, it.payload) }
        assertEquals("x", String(frames.next().payload))
        assertThrows(IOException::class.java) { frames.next() }
    }

    @Test fun refusesWhatTheServerMayNotSend() {
        val whole = Frames.LARGEST
        assertEquals(whole, reader(server(0x81, ByteArray(whole))).next().payload.size)
        for (bad in listOf(
            server(0x81, ByteArray(whole + 1)), server(0x01, ByteArray(whole)) + server(0x80, ByteArray(1)),
            server(0xc1, ByteArray(1)), server(0x80, ByteArray(1)), server(0x01, ByteArray(1)) + server(0x81, ByteArray(1)),
            server(0x89, ByteArray(126)), server(0x09, ByteArray(1)), server(0x83, ByteArray(1)),
            byteArrayOf(0x81.toByte(), 0x81.toByte(), 1, 2, 3, 4, 5), byteArrayOf(0x81.toByte(), 127, -1, 0, 0, 0, 0, 0, 0, 0)
        )) assertThrows(IOException::class.java) { reader(bad).next() }
    }

    @Test fun checksTheUpgrade() {
        val nonce = "dGhlIHNhbXBsZSBub25jZQ=="
        val head = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"
        assertTrue(Dialer.accepts("$head\r\n", nonce))
        assertFalse(Dialer.accepts("$head\r\n", "another"))
        assertFalse(Dialer.accepts("${head}Sec-WebSocket-Extensions: permessage-deflate\r\n\r\n", nonce))
    }

    /** The PC sends no updates while four of its pings are not answered. That is a brake only if an answer means that
     * the phone has worked through what came before. */
    @Test fun answersAPingOnceWhatCameBeforeItIsApplied() {
        val waiting = java.util.concurrent.LinkedBlockingQueue<() -> Unit>()
        val loop = object : Loop {
            override val elapsed = 0L
            override val wall = 0L
            override fun post(work: () -> Unit) { waiting.add(work) }
            override fun after(ms: Long, work: () -> Unit) = Loop.Later {}
        }
        val written = java.util.concurrent.LinkedBlockingQueue<ByteArray>()
        val from = java.io.PipedOutputStream()
        val line = object : Line {
            override val input = java.io.PipedInputStream(from)
            override fun write(bytes: ByteArray) { written.add(bytes) }
            override fun close() {}
        }
        val heard = mutableListOf<String>()
        val socket = WebSocketLink(line, loop)
        socket.listen(object : LinkSocket.Listener {
            override fun message(text: String) { heard.add(text) }
            override fun closed(code: Int?) {}
        })
        from.write(server(0x81, "a".toByteArray()) + server(0x89, byteArrayOf(7)))
        from.flush()
        val seconds = java.util.concurrent.TimeUnit.SECONDS
        val message = waiting.poll(5, seconds)!!
        assertNull("nothing is applied yet", written.poll(300, java.util.concurrent.TimeUnit.MILLISECONDS))
        message()
        assertEquals(listOf("a"), heard)
        waiting.poll(5, seconds)!!()
        val pong = written.poll(5, seconds)!!
        assertEquals(0x8a, pong[0].toInt() and 0xff)
        assertEquals(7, pong.last().toInt() xor pong[2].toInt())
        // A workspace transfer shares this very socket and preserves chart messages.
        val reply = socket.workspace(byteArrayOf(42))
        val frame = written.poll(5, seconds)!!
        assertEquals(0x82, frame[0].toInt() and 0xff)
        assertEquals(0x86, frame[1].toInt() and 0xff)
        val raw = ByteArray(6) { (frame[6 + it].toInt() xor frame[2 + it % 4].toInt()).toByte() }
        assertArrayEquals(byteArrayOf(0, 0, 0, 0, 1, 42), raw)
        from.write(server(0x82, ByteArray(4096)) + server(0x81, "b".toByteArray()))
        from.flush()
        waiting.poll(5, seconds)!!()
        assertEquals(listOf("a", "b"), heard)
        from.write(server(0x82, byteArrayOf(0, 0, 15, -5, 1, 99)))
        from.flush()
        assertArrayEquals(ByteArray(4091) + 99.toByte(), reply.use { it.readBytes() })
        val interrupted = socket.workspace(byteArrayOf(43))
        socket.close()
        assertThrows(IOException::class.java) { interrupted.read() }
        from.close()
    }
}
