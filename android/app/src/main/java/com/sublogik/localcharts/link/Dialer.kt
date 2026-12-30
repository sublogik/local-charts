package com.sublogik.localcharts.link

import java.io.IOException
import java.io.InputStream
import java.net.ConnectException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.util.Base64
import java.util.Locale
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

/** Why an address did not lead to the PC. */
internal enum class Fault {
    /** Something at that address said no: the computer is on, and nothing listens there. */
    REFUSED,
    SILENT,
    /** The certificate was not the PC's. Nothing was sent. */
    OTHER,
    /** It was the PC, and it hung up without an answer. */
    DROPPED,
    /** Tailscale is not signed in, or not in this app. */
    NO_TAILNET,
    /** Tailscale is signed in to an account that does not have the PC. */
    ANOTHER_TAILNET,
    /** Tailscale says that the PC is not connected to it. */
    OFFLINE
}

internal class RouteFault(val fault: Fault) : IOException(fault.name)

/** What the app's own Tailscale offers the link. */
internal interface Tailnet {
    /** Signed in, or still finding out. */
    val usable: Boolean
    /** Waits until the node is ready, at most [ms] in all. Throws a [RouteFault]. */
    fun open(address: Address, port: Int, ms: Int): Raw
}

/** One attempt to reach the PC. */
internal class Call(
    /** The best first. */
    val routes: List<Address>, val port: Int, val pin: ByteArray, val key: ByteArray,
    /** Only while pairing. */
    val secret: String? = null, val name: String? = null,
    /** Try the preferred routes together after a network change. */
    val hurry: Boolean = false,
    /** On the loop, when the dial actually needs a tailnet stream. */
    val useTailnet: () -> Unit = {}
)

internal sealed interface Answer {
    class Open(val socket: LinkSocket, val address: Address) : Answer
    /** The PC does not accept this phone. [after] is how long it took to say so. */
    class Refused(val address: Address, val after: Long) : Answer
    class Failed(val faults: Map<Address, Fault>) : Answer
}

internal interface Dialler {
    fun interface Attempt { fun cancel() }
    /** [sent] when the request is on its way, then [done] once. Both on the loop, and neither after a cancel. */
    fun dial(call: Call, sent: () -> Unit, done: (Answer) -> Unit): Attempt
}

/** Tries the addresses beside each other and keeps the first that shows the PC's certificate. Only that one
 * is sent the request: a second would end the first (4003), and none may go to another computer. */
internal class Dialer(
    private val loop: Loop, private val tailnet: Tailnet?,
    private val threads: ExecutorService = Executors.newCachedThreadPool { Thread(it, "pc-dial").apply { isDaemon = true } },
    private val lan: (Address, Int, Int) -> Raw = ::Lan,
    private val handshake: (Raw, ByteArray) -> Line = { raw, pin -> Tls(raw, pin).apply { handshake() } }
) : Dialler, AutoCloseable {
    private val timer = Executors.newSingleThreadScheduledExecutor { Thread(it, "pc-dial-timer").apply { isDaemon = true } }

    override fun dial(call: Call, sent: () -> Unit, done: (Answer) -> Unit): Dialler.Attempt {
        val race = Race(call, sent, done)
        race.start()
        return Dialler.Attempt { race.cancel() }
    }

    override fun close() {
        threads.shutdownNow()
        timer.shutdownNow()
    }

    private inner class Race(val call: Call, val sent: () -> Unit, val done: (Answer) -> Unit) {
        private val waiting = ArrayDeque(call.routes)
        private val open = mutableSetOf<Raw>()
        private val faults = linkedMapOf<Address, Fault>()
        private var running = 0
        private var over = false
        private var won = false

        fun start() {
            if (call.routes.isEmpty()) return finish(Answer.Failed(emptyMap()))
            next()
        }

        private fun finish(answer: Answer) {
            synchronized(this) {
                if (over) {
                    if (answer is Answer.Open) answer.socket.close()
                    return
                }
                over = true
            }
            loop.post { if (!cancelled) done(answer) else if (answer is Answer.Open) answer.socket.close() }
        }

        @Volatile private var cancelled = false
        fun cancel() {
            cancelled = true
            val left = synchronized(this) {
                over = true
                waiting.clear()
                open.toList().also { open.clear() }
            }
            if (left.isNotEmpty()) run { left.forEach { it.close() } }
        }

        private fun run(work: () -> Unit) {
            try { threads.execute(work) } catch (_: java.util.concurrent.RejectedExecutionException) {}
        }

        private fun next() {
            val (address, hurry) = synchronized(this) {
                if (over || won || running >= AT_ONCE) return
                val address = waiting.removeFirstOrNull() ?: return
                running++
                // Give the LAN a head start even on wake. A failure still advances at once.
                val fallback = !address.tailscale && waiting.firstOrNull()?.tailscale == true
                address to (call.hurry && !fallback)
            }
            if (address.tailscale) loop.post {
                if (synchronized(this) { over || won }) return@post
                call.useTailnet()
                run { attempt(address) }
            } else run { attempt(address) }
            if (hurry) next() else loop.after(HEAD_START, ::next)
        }

        private fun lost(address: Address, fault: Fault) {
            val ended = synchronized(this) {
                if (over || won) return
                running--
                faults[address] = fault
                running == 0 && waiting.isEmpty()
            }
            if (ended) finish(Answer.Failed(faults.toMap())) else next()
        }

        private fun <T> within(raw: Raw, ms: Long, work: () -> T): T {
            // Closing it ends whatever waits, on the home network and in the tailnet alike.
            val late = timer.schedule({ run { raw.close() } }, ms, TimeUnit.MILLISECONDS)
            try { return work() } finally { late.cancel(false) }
        }

        private fun attempt(address: Address) {
            // Another worker can finish while this one is still queued.
            synchronized(this) { if (over || won) return }
            var raw: Raw? = null
            var winner = false
            try {
                raw = if (address.tailscale) {
                    val net = tailnet?.takeIf { it.usable } ?: throw RouteFault(Fault.NO_TAILNET)
                    net.open(address, call.port, TAILNET_CONNECT)
                } else lan(address, call.port, CONNECT)
                synchronized(this) { if (over || won) throw RouteFault(Fault.SILENT) else open.add(raw) }
                val tls = within(raw, if (address.tailscale) TAILNET_TLS else TLS) { handshake(raw, call.pin) }
                val others = synchronized(this) {
                    // The winner or cancel() already took responsibility for closing this stream.
                    if (over || won) return
                    won = true
                    winner = true
                    waiting.clear()
                    open.filter { it !== raw }.also { open.removeAll(it.toSet()) }
                }
                others.forEach { it.close() }
                ask(address, raw, tls)
            } catch (e: Exception) {
                raw?.close()
                synchronized(this) { open.remove(raw) }
                val fault = when {
                    winner -> Fault.DROPPED
                    e is RouteFault -> e.fault
                    generateSequence<Throwable>(e) { it.cause }.take(8).any { it is CertificateException } -> Fault.OTHER
                    e is ConnectException && e.message.orEmpty().contains("ECONNREFUSED") -> Fault.REFUSED
                    else -> Fault.SILENT
                }
                if (winner) {
                    finish(Answer.Failed(faults + (address to fault)))
                } else lost(address, fault)
            }
        }

        private fun ask(address: Address, raw: Raw, tls: Line) {
            val nonce = Base64.getEncoder().encodeToString(ByteArray(16).also(SecureRandom()::nextBytes))
            val request = buildString {
                append("GET /link HTTP/1.1\r\nHost: ${address.host}:${call.port}\r\n")
                append("Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n")
                append("Sec-WebSocket-Key: $nonce\r\nAuthorization: Bearer ${PairingCode.write(call.key)}\r\n")
                if (call.secret != null) {
                    append("Link-Code: ${call.secret}\r\nLink-Name: ${PairingCode.write(call.name.orEmpty().toByteArray())}\r\n")
                }
                append("\r\n")
            }
            // Closing the other streams can take a while. A cancellation owns this stream too.
            if (cancelled) return
            val asked = loop.elapsed
            val head = within(raw, if (call.secret != null) PAIRING else ANSWER) {
                tls.write(request.toByteArray(Charsets.US_ASCII))
                // Only now may the phone show the check number, while the PC awaits approval.
                loop.post { if (!cancelled) sent() }
                head(tls.input)
            }
            val status = head.lineSequence().first().split(' ')
            when {
                status.getOrNull(0) != "HTTP/1.1" -> throw IOException("answer")
                status.getOrNull(1) == "404" -> {
                    raw.close()
                    finish(Answer.Refused(address, loop.elapsed - asked))
                }
                status.getOrNull(1) == "101" && accepts(head, nonce) -> {
                    synchronized(this) { open.remove(raw) }
                    finish(Answer.Open(WebSocketLink(tls, loop), address))
                }
                else -> throw IOException("answer")
            }
        }
    }

    /** A stream on the home network. Not bound to a network or kept out of a VPN: whatever the phone uses,
     * this uses. */
    private class Lan(address: Address, port: Int, ms: Int) : Raw {
        private val socket = Socket()
        init {
            try {
                socket.tcpNoDelay = true
                socket.connect(InetSocketAddress(InetAddress.getByAddress(address.bytes), port), ms)
            } catch (e: IOException) {
                socket.close()
                throw if (e is SocketTimeoutException) RouteFault(Fault.SILENT) else e
            }
        }
        override val input: InputStream = socket.getInputStream()
        override val output = socket.getOutputStream()
        override fun close() { try { socket.close() } catch (_: IOException) {} }
    }

    internal companion object {
        /** The PC closes the fifth connection of an address that has not signed in. */
        const val AT_ONCE = 3
        const val HEAD_START = 250L
        const val CONNECT = 3_000
        const val TLS = 4_000L
        const val TAILNET_CONNECT = 25_000
        const val TAILNET_TLS = 10_000L
        const val ANSWER = 10_000L
        const val PAIRING = 310_000L

        fun head(input: InputStream): String {
            val head = StringBuilder()
            while (!head.endsWith("\r\n\r\n")) {
                val byte = input.read()
                if (byte < 0 || head.length >= 8192) throw IOException("answer")
                head.append(byte.toChar())
            }
            return head.toString()
        }

        fun accepts(head: String, nonce: String): Boolean {
            val fields = head.lineSequence().drop(1).filter { ':' in it }.associate {
                it.substringBefore(':').trim().lowercase(Locale.ROOT) to it.substringAfter(':').trim()
            }
            val digest = java.security.MessageDigest.getInstance("SHA-1")
                .digest((nonce + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").toByteArray(Charsets.US_ASCII))
            return fields["sec-websocket-accept"] == Base64.getEncoder().encodeToString(digest) &&
                fields["upgrade"].equals("websocket", true) && "sec-websocket-extensions" !in fields
        }
    }
}
