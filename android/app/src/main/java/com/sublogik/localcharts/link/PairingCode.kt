package com.sublogik.localcharts.link

import java.security.MessageDigest
import java.util.Base64
import java.util.Locale

/** What the QR code of the PC says. No automatic toString: it holds the one-time secret. */
internal class PairingCode(val secret: String, val pin: ByteArray, val port: Int, val addresses: List<Address>) {
    sealed interface Read {
        class Good(val code: PairingCode) : Read
        /** Some other QR code or text. */
        data object Foreign : Read
        /** Local Charts' own, with something missing or changed. */
        data object Damaged : Read
        /** Made by a version this one does not know. */
        data object Newer : Read
    }

    companion object {
        private const val PREFIX = "LCP1"
        private const val LONGEST = 512
        private const val MOST_ADDRESSES = 8
        private val version = Regex("LCP[0-9]{1,3}")
        val ports = 1024..65535

        fun read(text: String): Read {
            val code = text.trim()
            val prefix = code.substringBefore('.')
            if (!version.matches(prefix)) return Read.Foreign
            if (prefix != PREFIX) return Read.Newer
            // The addresses come last because they have dots of their own.
            val parts = code.split('.', limit = 5)
            if (code.length > LONGEST || parts.size != 5) return Read.Damaged
            val pin = bytes(parts[2]) ?: return Read.Damaged
            if (bytes(parts[1]) == null) return Read.Damaged
            val port = parts[3].takeIf { it.length <= 5 && it.all { c -> c in '0'..'9' } }?.toInt()
            if (port == null || port !in ports) return Read.Damaged
            val listed = parts[4].split(',')
            if (listed.size > MOST_ADDRESSES) return Read.Damaged
            val addresses = listed.map { Address.read(it) ?: return Read.Damaged }
            return Read.Good(PairingCode(parts[1], pin, port, addresses.distinct()))
        }

        /** 32 bytes as base64url without padding, or null. */
        fun bytes(text: String): ByteArray? {
            if (text.length != 43) return null
            val read = try { Base64.getUrlDecoder().decode(text) } catch (_: IllegalArgumentException) { return null }
            return read.takeIf { it.size == 32 && write(it) == text }
        }

        fun write(bytes: ByteArray): String = Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)

        fun sha256(vararg parts: ByteArray): ByteArray =
            MessageDigest.getInstance("SHA-256").apply { parts.forEach(::update) }.digest()

        /** The number that the PC shows too. It follows from this phone's key and the PC's certificate. */
        fun check(key: ByteArray, pin: ByteArray): String = checkHashed(sha256(key), pin)

        internal fun checkHashed(hashedKey: ByteArray, pin: ByteArray): String {
            val hash = sha256(PREFIX.toByteArray(), hashedKey, pin)
            val first = hash.take(4).fold(0L) { sum, byte -> sum shl 8 or (byte.toLong() and 0xff) }
            val number = (first % 1_000_000).toInt()
            return String.format(Locale.ROOT, "%03d %03d", number / 1000, number % 1000)
        }
    }
}

/** An address of the PC: on the home network or in the user's tailnet. There is no other kind, so
 * a code cannot send the phone's key to the internet. */
internal class Address private constructor(val text: String, val bytes: ByteArray, val tailscale: Boolean) {
    override fun equals(other: Any?) = other is Address && bytes.contentEquals(other.bytes)
    override fun hashCode() = bytes.contentHashCode()

    /** As it is written before a port. */
    val host: String get() = if (bytes.size == 16) "[$text]" else text

    companion object {
        fun read(text: String): Address? {
            val bytes = (if (':' in text) six(text) else four(text)) ?: return null
            fun at(i: Int) = bytes[i].toInt() and 0xff
            val tailscale: Boolean
            val home: Boolean
            if (bytes.size == 4) {
                tailscale = at(0) == 100 && at(1) in 64..127
                home = at(0) == 10 || (at(0) == 172 && at(1) in 16..31) || (at(0) == 192 && at(1) == 168)
            } else {
                tailscale = TAILNET.indices.all { at(it) == TAILNET[it] }
                home = at(0) and 0xfe == 0xfc
            }
            return if (tailscale || home) Address(text, bytes, tailscale) else null
        }

        private val TAILNET = intArrayOf(0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0)

        private fun four(text: String): ByteArray? {
            val parts = text.split('.')
            if (parts.size != 4) return null
            return ByteArray(4) { i ->
                val part = parts[i]
                if (part.isEmpty() || part.length > 3 || part.any { it !in '0'..'9' }) return null
                if (part.length > 1 && part[0] == '0') return null
                part.toInt().takeIf { it <= 255 }?.toByte() ?: return null
            }
        }

        /** Written out here: the platform's parser takes names too, and would look them up. */
        private fun six(text: String): ByteArray? {
            val halves = text.split("::")
            if (text.length > 39 || halves.size > 2) return null
            fun groups(half: String): List<Int>? {
                if (half.isEmpty()) return emptyList()
                return half.split(':').map { group ->
                    if (group.length !in 1..4) return null
                    group.toIntOrNull(16)?.takeIf { it >= 0 && group[0] != '+' } ?: return null
                }
            }
            val head = groups(halves[0]) ?: return null
            val tail = if (halves.size == 2) groups(halves[1]) ?: return null else emptyList()
            val missing = 8 - head.size - tail.size
            if (if (halves.size == 2) missing < 1 else missing != 0) return null
            val all = head + List(missing) { 0 } + tail
            return ByteArray(16) { i -> (all[i / 2] shr (if (i % 2 == 0) 8 else 0)).toByte() }
        }
    }
}
