package com.sublogik.localcharts.link

import java.io.IOException
import java.io.InputStream
import java.io.InterruptedIOException
import java.nio.ByteBuffer
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/** One request at a time, on a socket that already matched this PC. The first
 * four bytes of each binary message are its position in the JSON document. */
internal class WorkspaceStream {
    private val active = AtomicReference<Reply?>()

    /** Called on the link loop. The worker that requested it consumes the stream. */
    fun begin(bytes: ByteArray): Reply {
        if (bytes.isEmpty() || bytes.size > MAX_REQUEST) throw IOException("Workspace request size")
        val reply = Reply()
        if (!active.compareAndSet(null, reply)) throw IOException("Workspace busy")
        return reply
    }

    /** Only the socket reader calls this. An incomplete document never signals EOF. */
    fun receive(bytes: ByteArray) {
        val reply = active.get() ?: throw IOException("Unexpected workspace reply")
        if (bytes.size !in (HEADER + 1)..MESSAGE ||
            ByteBuffer.wrap(bytes).int != reply.received ||
            reply.received > MAX_REPLY - (bytes.size - HEADER)
        ) throw IOException("Invalid workspace offset")
        when (bytes[4].toInt()) {
            0 -> if (bytes.size != MESSAGE) throw IOException("Short workspace frame")
            1 -> if (!active.compareAndSet(reply, null)) throw IOException("Workspace disconnected")
            else -> throw IOException("Invalid final bit")
        }
        reply.received += bytes.size - HEADER
        reply.accept(bytes)
    }

    fun disconnect() {
        active.getAndSet(null)?.interrupt()
    }

    /** Bounded handoff from the socket reader to the database worker. No
     * response file, giant String, or unbounded queue of decoded records. */
    class Reply : InputStream() {
        internal var received = 0
        private val chunks = ArrayBlockingQueue<ByteArray>(32)
        @Volatile private var cancelled = false
        private var piece: ByteArray? = null
        private var offset = 0

        internal fun accept(bytes: ByteArray) {
            if (cancelled) return
            if (!chunks.offer(bytes, 10, TimeUnit.SECONDS)) {
                interrupt()
                throw IOException("Workspace reader stalled")
            }
        }

        internal fun interrupt() {
            cancelled = true
            chunks.clear()
            chunks.offer(ByteArray(0))
        }

        private fun current(): ByteArray? {
            if (cancelled) throw IOException("Workspace stream interrupted")
            val last = piece
            if (last != null) {
                if (offset < last.size) return last
                if (last[4].toInt() == 1) return null
            }
            val next = try {
                chunks.poll(30, TimeUnit.SECONDS)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
                throw InterruptedIOException()
            }
            if (next == null || next.isEmpty() || cancelled) throw IOException("Incomplete workspace reply")
            offset = HEADER
            piece = next
            return next
        }

        override fun read(): Int {
            val bytes = current() ?: return -1
            return bytes[offset++].toInt() and 255
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (off < 0 || len < 0 || off > b.size - len) throw IndexOutOfBoundsException()
            if (len == 0) return 0
            val bytes = current() ?: return -1
            val count = minOf(len, bytes.size - offset)
            bytes.copyInto(b, off, offset, offset + count)
            offset += count
            return count
        }

        override fun close() = interrupt()
    }

    companion object {
        private const val HEADER = 5
        private const val MESSAGE = 4096
        private const val DATA = MESSAGE - HEADER
        const val MAX_REQUEST = 2 * 1024 * 1024
        // Includes the base64 and JSON envelopes. Only 32 pieces are buffered.
        private const val MAX_REPLY = 384 * 1024 * 1024

        /** Write and release one frame at a time on the writer thread. */
        fun pieces(request: ByteArray, write: (ByteArray) -> Unit) {
            require(request.size in 1..MAX_REQUEST)
            var offset = 0
            while (offset < request.size) {
                val length = minOf(DATA, request.size - offset)
                val piece = ByteBuffer.allocate(HEADER + length)
                piece.putInt(offset)
                piece.put(if (offset + length == request.size) 1.toByte() else 0.toByte())
                piece.put(request, offset, length)
                write(piece.array())
                offset += length
            }
        }
    }
}
