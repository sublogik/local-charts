package com.sublogik.localcharts.link

import java.io.IOException
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.Semaphore

/** An open connection to the PC. */
internal interface LinkSocket {
    interface Listener {
        fun message(text: String)
        /** Once, whoever ended it. [code] is the PC's, or null for a connection that broke. */
        fun closed(code: Int?)
    }

    /** Starts reading. Both calls of [listener] come on the loop. */
    fun listen(listener: Listener)
    /** Sends [texts] together. Ends the connection when the other side has stopped taking anything. */
    fun send(texts: List<String>)
    /** With [code] says goodbye first. [Listener.closed] is not called after it. */
    fun close(code: Int? = null)
}

/** WebSocket over [line], after the upgrade. Two threads wait for the network, so nothing else has to. */
internal class WebSocketLink(private val line: Line, private val loop: Loop) : LinkSocket {
    private val out = LinkedBlockingQueue<ByteArray>(QUEUE)
    /** What the loop has not worked through yet. At its end the reader stops until there is room. */
    private val room = Semaphore(ROOM)
    @Volatile private var writingSince = 0L
    @Volatile private var done = false
    private var listener: LinkSocket.Listener? = null

    override fun listen(listener: LinkSocket.Listener) {
        this.listener = listener
        thread("pc-read", ::read)
        thread("pc-write", ::write)
        watch()
    }

    private fun thread(name: String, work: () -> Unit) = Thread(work, name).apply { isDaemon = true }.start()

    private fun watch() {
        loop.after(WRITE_LIMIT / 2) {
            val since = writingSince
            if (done) return@after
            if (since != 0L && loop.elapsed - since > WRITE_LIMIT) finish(null) else watch()
        }
    }

    private fun read() {
        var code: Int? = null
        try {
            val frames = Frames.Reader(line.input)
            while (!done) {
                val frame = frames.next()
                when (frame.kind) {
                    Frames.TEXT -> {
                        val cost = frame.payload.size.coerceIn(ROOM / MESSAGES, ROOM)
                        val text = frame.payload.toString(Charsets.UTF_8)
                        room.acquire(cost)
                        loop.post {
                            try { if (!done) listener?.message(text) } finally { room.release(cost) }
                        }
                    }
                    // After what came before it has been applied: the PC sends no more than the phone keeps up with.
                    Frames.PING -> {
                        room.acquire(ROOM / MESSAGES)
                        loop.post {
                            if (!done) out.offer(Frames.write(Frames.PONG, frame.payload))
                            room.release(ROOM / MESSAGES)
                        }
                    }
                    Frames.CLOSE -> {
                        code = Frames.code(frame)
                        break
                    }
                    Frames.BINARY -> break
                }
            }
        } catch (_: IOException) {
            // The network went away, or the PC did. The code stays null.
        } catch (_: InterruptedException) {}
        loop.post { finish(code) }
    }

    private fun write() {
        try {
            while (true) {
                val next = out.take()
                if (next.isEmpty()) break
                writingSince = loop.elapsed
                line.write(next)
                writingSince = 0
            }
        } catch (_: IOException) {
            loop.post { finish(null) }
        } catch (_: InterruptedException) {} finally {
            writingSince = 0
            line.close()
        }
    }

    private fun finish(code: Int?) {
        if (done) return
        done = true
        end()
        listener?.closed(code)
        listener = null
    }

    /** Off the loop: closing can wait for the network. */
    private fun end() {
        thread("pc-close") { line.close() }
        out.clear()
        out.offer(ByteArray(0))
        room.release(ROOM)
    }

    override fun send(texts: List<String>) {
        if (done || texts.isEmpty()) return
        val frames = texts.map { Frames.write(Frames.TEXT, it.toByteArray()) }
        val all = ByteArray(frames.sumOf { it.size })
        var at = 0
        for (frame in frames) {
            frame.copyInto(all, at)
            at += frame.size
        }
        if (!out.offer(all)) loop.post { finish(null) }
    }

    override fun close(code: Int?) {
        if (done) return
        done = true
        listener = null
        if (code == null) return end()
        out.offer(Frames.closing(code))
        out.offer(ByteArray(0))
        room.release(ROOM)
        // For a write that hangs. The writer closes the connection itself once this is out.
        loop.after(2000) { thread("pc-close") { line.close() } }
    }

    private companion object {
        const val QUEUE = 32
        const val ROOM = 2 * 1024 * 1024
        const val MESSAGES = 64
        const val WRITE_LIMIT = 10_000L
    }
}
