package com.sublogik.localcharts.sync

import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/** Shared format with src/sync/transport/portable/key.rs. */
internal class WorkspaceKey private constructor(raw: ByteArray) {
    val vault = digest(raw).take(32)
    private val aes = SecretKeySpec(raw, "AES")

    fun code(): String = "LC1-" + Base64.getUrlEncoder().withoutPadding().encodeToString(aes.encoded) +
        "." + vault.take(8)

    fun seal(plain: ByteArray): ByteArray {
        require(plain.size <= MAX_PACKET - 32)
        val cipher = Cipher.getInstance(TRANSFORM)
        val nonce = random(12)
        cipher.init(Cipher.ENCRYPT_MODE, aes, GCMParameterSpec(128, nonce))
        cipher.updateAAD(MAGIC)
        return MAGIC + nonce + cipher.doFinal(plain)
    }

    fun open(packet: ByteArray): ByteArray {
        require(packet.size in 32..MAX_PACKET && packet.copyOfRange(0, 4).contentEquals(MAGIC))
        val cipher = Cipher.getInstance(TRANSFORM)
        cipher.init(Cipher.DECRYPT_MODE, aes, GCMParameterSpec(128, packet, 4, 12))
        cipher.updateAAD(MAGIC)
        return cipher.doFinal(packet, 16, packet.size - 16)
    }

    companion object {
        private val MAGIC = "LCJ1".toByteArray()
        const val TRANSFORM = "AES/GCM/NoPadding"
        const val MAX_PACKET = 1_500_000
        private val source = SecureRandom()
        private val format = Regex("""LC1-[a-zA-Z0-9_-]{43}\.[a-f0-9]{8}""")

        fun random(size: Int) = ByteArray(size).also(source::nextBytes)
        fun create(): WorkspaceKey = random(32).let { raw ->
            try { WorkspaceKey(raw) } finally { raw.fill(0) }
        }

        fun parse(input: String): WorkspaceKey {
            val code = input.trim()
            require(format.matches(code))
            val raw = Base64.getUrlDecoder().decode(code.substring(4, 47))
            return try {
                require(raw.size == 32)
                WorkspaceKey(raw).also { require(it.code() == code) }
            } finally { raw.fill(0) }
        }

        fun digest(bytes: ByteArray) = hex(MessageDigest.getInstance("SHA-256").digest(bytes))

        fun hex(bytes: ByteArray): String {
            val digits = "0123456789abcdef"
            return buildString(bytes.size * 2) {
                for (byte in bytes) {
                    append(digits[(byte.toInt() ushr 4) and 15])
                    append(digits[byte.toInt() and 15])
                }
            }
        }
    }
}
