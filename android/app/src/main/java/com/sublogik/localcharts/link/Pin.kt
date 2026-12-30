package com.sublogik.localcharts.link

import android.annotation.SuppressLint
import android.os.Build
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.Socket
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLEngine
import javax.net.ssl.SSLEngineResult.HandshakeStatus
import javax.net.ssl.SSLEngineResult.Status
import javax.net.ssl.TrustManager
import javax.net.ssl.X509ExtendedTrustManager

/** Bytes to and from the PC, over the home network or the tailnet. Closing it from another thread ends
 * a read or write that waits. */
internal interface Raw {
    val input: InputStream
    val output: OutputStream
    fun close()
}

/** The same once it is encrypted. Every [write] is sent at once. */
internal interface Line {
    val input: InputStream
    fun write(bytes: ByteArray)
    fun close()
}

internal class OtherCertificate : CertificateException("another certificate")

/** Accepts the one certificate the pairing code named. Names, issuer and dates say nothing: the PC made it
 * itself. That the other end has the key to it is proven by TLS, not here. */
@SuppressLint("CustomX509TrustManager")
internal class Pin(private val fingerprint: ByteArray) : X509ExtendedTrustManager() {
    override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
        val leaf = chain?.firstOrNull()?.encoded ?: throw OtherCertificate()
        if (!MessageDigest.isEqual(PairingCode.sha256(leaf), fingerprint)) throw OtherCertificate()
    }

    override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?, socket: Socket?) =
        checkServerTrusted(chain, authType)
    override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?, engine: SSLEngine?) =
        checkServerTrusted(chain, authType)
    override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?): Unit = throw OtherCertificate()
    override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?, socket: Socket?): Unit =
        throw OtherCertificate()
    override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?, engine: SSLEngine?): Unit =
        throw OtherCertificate()
    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
}

/** TLS over [raw]. An engine rather than a socket: the tailnet's stream has no file descriptor, which
 * the sockets of Android 8 and 9 need, and so both routes run the same code. */
internal class Tls(private val raw: Raw, private val fingerprint: ByteArray) : Line {
    private val engine: SSLEngine = SSLContext.getInstance("TLS").run {
        init(null, arrayOf<TrustManager>(Pin(fingerprint)), SecureRandom())
        createSSLEngine()
    }.apply {
        useClientMode = true
        enabledProtocols = supportedProtocols.filter { it == "TLSv1.3" || it == "TLSv1.2" }.toTypedArray()
        if (Build.VERSION.SDK_INT >= 29) {
            sslParameters = sslParameters.apply { applicationProtocols = arrayOf("http/1.1") }
        }
    }
    private val writing = Any()
    private val plainSize = engine.session.applicationBufferSize
    private val received = ByteBuffer.allocate(engine.session.packetBufferSize * 2).apply { flip() }
    private val plain = ByteBuffer.allocate(plainSize * 2).apply { flip() }
    private val sealed = ByteBuffer.allocate(engine.session.packetBufferSize * 2)
    private val nothing = ByteBuffer.allocate(0)

    fun handshake() {
        engine.beginHandshake()
        while (true) {
            when (engine.handshakeStatus) {
                HandshakeStatus.NEED_WRAP -> seal(nothing)
                HandshakeStatus.NEED_TASK -> engine.delegatedTask?.run()
                HandshakeStatus.FINISHED, HandshakeStatus.NOT_HANDSHAKING -> break
                else -> if (!unwrap()) throw EOFException()
            }
        }
        // Said by the trust manager already, unless some platform resumed a session without asking it.
        val leaf = engine.session.peerCertificates.firstOrNull()?.encoded
        if (leaf == null || !MessageDigest.isEqual(PairingCode.sha256(leaf), fingerprint)) throw OtherCertificate()
    }

    private fun seal(source: ByteBuffer) = synchronized(writing) {
        do {
            sealed.clear()
            val result = engine.wrap(source, sealed)
            if (result.status == Status.CLOSED && sealed.position() == 0) throw EOFException()
            raw.output.write(sealed.array(), 0, sealed.position())
        } while (source.hasRemaining())
        raw.output.flush()
    }

    /** Opens one more record into [plain]. False at the end of the stream. */
    private fun unwrap(): Boolean {
        plain.compact()
        try {
            while (true) {
                val result = engine.unwrap(received, plain)
                when (result.status) {
                    Status.CLOSED -> return false
                    Status.BUFFER_OVERFLOW -> throw IOException("record")
                    Status.BUFFER_UNDERFLOW -> {
                        received.compact()
                        val read = try {
                            raw.input.read(received.array(), received.position(), received.remaining())
                        } finally { received.flip() }
                        if (read < 0) return false
                        received.limit(received.limit() + read)
                    }
                    else -> {
                        // A key update of TLS 1.3 wants an answer.
                        if (result.handshakeStatus == HandshakeStatus.NEED_WRAP) seal(nothing)
                        return true
                    }
                }
            }
        } finally { plain.flip() }
    }

    override val input = object : InputStream() {
        private val one = ByteArray(1)
        override fun read(): Int = if (read(one, 0, 1) < 0) -1 else one[0].toInt() and 0xff
        override fun read(target: ByteArray, offset: Int, length: Int): Int {
            if (length == 0) return 0
            while (!plain.hasRemaining()) if (!unwrap()) return -1
            val size = minOf(length, plain.remaining())
            plain.get(target, offset, size)
            return size
        }
    }

    override fun write(bytes: ByteArray) = seal(ByteBuffer.wrap(bytes))

    /** Ends it at once. TLS's own goodbye is left out: the PC takes the end of the connection as one. */
    override fun close() = raw.close()
}
