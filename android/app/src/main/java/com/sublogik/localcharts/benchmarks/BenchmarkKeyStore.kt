package com.sublogik.localcharts.benchmarks

import android.content.Context
import com.sublogik.localcharts.link.SealedFile
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.IOException

/** Low-level encrypted blob backend (backed by Android Keystore [SealedFile] in production). */
internal interface KeyBlobStorage {
    @Throws(IOException::class)
    fun read(): ByteArray?

    @Throws(IOException::class)
    fun write(plain: ByteArray)

    @Throws(IOException::class)
    fun wipe()
}

/**
 * Local Android-Keystore-encrypted store for optional Tier B BYO API keys
 * (`MemoryIndex`, `FRED`, `EIA`, `Ornn`).
 *
 * Security invariants:
 * - Encrypted at rest with AES-256-GCM + AAD via Android Keystore (`SealedFile`), stored in
 *   `noBackupFilesDir` (never included in Android cloud backup, device transfer, or Desktop Sync).
 * - Fails closed on missing/unreadable/corrupted keystore: returns `null` / unconfigured.
 * - Zeroes plaintext byte arrays in `finally` blocks immediately after read/write.
 * - Never includes key material in `toString()` or error messages.
 */
internal class BenchmarkKeyStore(private val blob: KeyBlobStorage) {
    private val lock = Any()

    constructor(context: Context, alias: String = DEFAULT_ALIAS) : this(
        SealedBlobStorage(
            SealedFile(File(context.noBackupFilesDir, "benchmarks/keys.bin"), alias)
        )
    )

    private class SealedBlobStorage(private val file: SealedFile) : KeyBlobStorage {
        override fun read(): ByteArray? = file.read()
        override fun write(plain: ByteArray) = file.write(plain)
        override fun wipe() = file.wipe()
    }

    /** Returns the trimmed API key for [provider], or `null` if unconfigured or keystore unavailable. */
    fun apiKey(provider: OptionalProvider): String? = synchronized(lock) {
        val map = loadMapOrNull() ?: return null
        map[provider]?.trim()?.takeIf { it.isNotEmpty() }
    }

    fun isConfigured(provider: OptionalProvider): Boolean = apiKey(provider) != null

    fun status(): KeyStatus = synchronized(lock) {
        val map = loadMapOrNull() ?: emptyMap()
        KeyStatus(
            memoryIndex = !map[OptionalProvider.MEMORY_INDEX].isNullOrBlank(),
            fred = !map[OptionalProvider.FRED].isNullOrBlank(),
            eia = !map[OptionalProvider.EIA].isNullOrBlank(),
            ornn = !map[OptionalProvider.ORNN].isNullOrBlank()
        )
    }

    private class ZeroingByteArrayOutputStream : ByteArrayOutputStream() {
        fun zeroBuffer() {
            buf.fill(0)
        }
    }

    /**
     * Saves or removes the optional key for [provider].
     * Blank/empty input removes the key; removing the last key wipes the sealed file & keystore alias.
     * Fails closed by throwing [IOException] if existing sibling keys cannot be read.
     * Returns `true` if a key is now configured, `false` if removed.
     */
    @Throws(IOException::class)
    fun save(provider: OptionalProvider, raw: String): Boolean = synchronized(lock) {
        val trimmed = raw.trim()
        val current = loadMapThrowing().toMutableMap()
        if (trimmed.isEmpty()) {
            current.remove(provider)
        } else {
            current[provider] = trimmed
        }
        if (current.isEmpty()) {
            blob.wipe()
            return false
        }
        val bytes = ZeroingByteArrayOutputStream()
        var plain: ByteArray? = null
        try {
            DataOutputStream(bytes).use { out ->
                out.writeInt(VERSION)
                out.writeInt(current.size)
                for ((p, v) in current) {
                    out.writeUTF(p.key)
                    out.writeUTF(v)
                }
            }
            plain = bytes.toByteArray()
            blob.write(plain)
        } finally {
            plain?.fill(0)
            bytes.zeroBuffer()
        }
        trimmed.isNotEmpty()
    }

    @Throws(IOException::class)
    fun wipeAll() = synchronized(lock) { blob.wipe() }

    private fun loadMapOrNull(): Map<OptionalProvider, String>? = try {
        loadMapThrowing()
    } catch (_: IOException) {
        null
    }

    @Throws(IOException::class)
    private fun loadMapThrowing(): Map<OptionalProvider, String> {
        val plain = blob.read() ?: return emptyMap()
        return try {
            DataInputStream(ByteArrayInputStream(plain)).use { input ->
                if (input.readInt() != VERSION) throw IOException("corrupt keystore version")
                val count = input.readInt()
                if (count !in 0..OptionalProvider.entries.size) throw IOException("corrupt keystore count")
                val out = LinkedHashMap<OptionalProvider, String>(count)
                repeat(count) {
                    val key = input.readUTF()
                    val value = input.readUTF()
                    val provider = OptionalProvider.fromKey(key)
                    if (provider != null && value.isNotBlank()) out[provider] = value
                }
                out
            }
        } finally {
            plain.fill(0)
        }
    }

    override fun toString(): String = "BenchmarkKeyStore(<sealed>)"

    companion object {
        private const val VERSION = 1
        private const val DEFAULT_ALIAS = "lc.benchmarks.keys.v1"

        private val bearerRegex = Regex("""(?i)\bBearer\s+[A-Za-z0-9._~+/=-]+""")

        /**
         * Redacts raw secrets, percent-encoded secrets, `api_key=...` query parameters, and
         * `Bearer ...` tokens from error strings before they can ever be stored or displayed.
         */
        fun redactSecretText(text: String, secret: String): String {
            var out = text
            if (secret.isNotEmpty()) {
                out = out.replace(secret, "<redacted>")
                val encoded = BenchmarkParsers.percentEncode(secret)
                if (encoded != secret) {
                    out = out.replace(encoded, "<redacted>")
                }
            }
            out = redactApiKeyParam(out)
            out = bearerRegex.replace(out, "Bearer <redacted>")
            return out
        }

        private fun redactApiKeyParam(input: String): String {
            val out = StringBuilder(input.length)
            var idx = 0
            while (true) {
                val found = input.indexOf("api_key=", startIndex = idx, ignoreCase = true)
                if (found < 0) {
                    out.append(input, idx, input.length)
                    break
                }
                out.append(input, idx, found)
                out.append("api_key=<redacted>")
                var end = found + "api_key=".length
                while (end < input.length) {
                    val c = input[end]
                    if (c == '&' || c.isWhitespace() || c == '"' || c == '\'' || c == ')' || c == ']') break
                    end++
                }
                idx = end
            }
            return out.toString()
        }

        fun redactError(err: FetchError, secret: String): FetchError = when (err) {
            is FetchError.Network -> FetchError.Network(redactSecretText(err.message, secret))
            is FetchError.Parse -> FetchError.Parse(redactSecretText(err.message, secret))
            else -> err
        }
    }
}
