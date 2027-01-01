package com.sublogik.localcharts.link

import com.sublogik.localcharts.sync.WorkspaceWire

import java.io.IOException
import org.junit.Assert.*
import org.junit.Test

class WorkspaceStreamTest {
    @Test fun compactRecordsCanBeStoredWithoutAnotherCompressionPass() {
        val raw = "sample document ".repeat(1024).toByteArray()
        val packed = WorkspaceWire.pack(raw)
        val received = WorkspaceWire.Document.from(packed)
        assertSame(packed, received.packed)
        assertArrayEquals(raw, received.raw)
        val plain = WorkspaceWire.Document.from(raw)
        assertSame(raw, plain.raw)
        assertNull(plain.packed)
        assertThrows(IllegalArgumentException::class.java) {
            WorkspaceWire.Document.from(packed + packed)
        }
        assertThrows(IllegalArgumentException::class.java) {
            WorkspaceWire.Document.from(packed.copyOf(packed.lastIndex))
        }
    }

    @Test fun packedListingIsBoundedAndChecksTheLastByteBeforeAcceptingIt() {
        val raw = "{\"rows\":[${"1,".repeat(20000)}0]}".toByteArray()
        val packed = WorkspaceWire.pack(raw)
        assertTrue(packed.size < raw.size)
        fun unpack(bytes: ByteArray, cap: Int = raw.size) =
            WorkspaceWire.listingSource(bytes.inputStream(), cap).use { it.readBytes() }
        assertArrayEquals(raw, unpack(raw))
        assertArrayEquals(raw, unpack(packed))
        assertThrows(IOException::class.java) { unpack(packed, raw.size - 1) }
        for (end in listOf(0, 2, 4, packed.size / 2, packed.size - 1)) {
            assertThrows(IOException::class.java) { unpack(packed.copyOf(end)) }
        }
        assertThrows(IOException::class.java) { unpack(packed + 0.toByte()) }
        assertThrows(IOException::class.java) { unpack(packed + packed) }
        assertThrows(IOException::class.java) { unpack(packed.clone().also {
            it[it.lastIndex] = (it.last().toInt() xor 1).toByte()
        }) }
    }

    @Test fun boundedStreamingPreservesEveryByteAtChunkBoundaries() {
        val stream = WorkspaceStream()
        for (size in listOf(1, 4091, 4092, 8182, 100_000, WorkspaceStream.MAX_REQUEST)) {
            val content = ByteArray(size) { (it % 251).toByte() }
            val read = stream.begin(content)
            assertThrows(IOException::class.java) { stream.begin(content) }
            val consumer = java.util.concurrent.CompletableFuture.supplyAsync { read.use { it.readBytes() } }
            WorkspaceStream.pieces(content, stream::receive)
            assertArrayEquals(content, consumer.get(5, java.util.concurrent.TimeUnit.SECONDS))
        }
    }

    @Test fun interruptedOrMalformedReplyCannotLookLikeACompletedListing() {
        val stream = WorkspaceStream()
        val single = byteArrayOf(0, 0, 0, 0, 1, 77)
        assertThrows(IOException::class.java) { stream.receive(single) }
        for (bad in listOf(single.copyOf(5), single.copyOf(4097),
            single.clone().also { it[4] = 0 }, single.clone().also { it[4] = 2 },
            single.clone().also { it[3] = 1 })) {
            val reply = stream.begin(single)
            assertThrows(IOException::class.java) { stream.receive(bad) }
            stream.disconnect()
            assertThrows(IOException::class.java) { reply.read() }
        }
        val reply = stream.begin(single)
        stream.receive(ByteArray(4096))
        assertEquals(0, reply.read())
        assertThrows(IOException::class.java) { stream.receive(single) }
        stream.disconnect()
        assertThrows(IOException::class.java) { reply.read() }
        val next = stream.begin(single)
        stream.receive(single)
        assertEquals(77, next.read())
        assertEquals(-1, next.read())
    }

    @Test fun cancellingAConsumerDrainsOnlyItsOwnReply() {
        val stream = WorkspaceStream()
        val single = byteArrayOf(0, 0, 0, 0, 1, 0)
        stream.begin(single).close()
        assertThrows(IOException::class.java) { stream.begin(single) }
        stream.receive(single)
        val fresh = stream.begin(single)
        stream.receive(single)
        assertEquals(0, fresh.read())
        assertEquals(-1, fresh.read())
        assertThrows(IOException::class.java) { stream.begin(ByteArray(WorkspaceStream.MAX_REQUEST + 1)) }
    }
}
