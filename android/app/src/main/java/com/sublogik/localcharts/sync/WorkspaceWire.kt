package com.sublogik.localcharts.sync

import android.util.JsonReader
import android.util.JsonToken
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.io.IOException
import java.io.PushbackInputStream
import java.security.SecureRandom
import java.util.Base64
import java.util.zip.Deflater
import java.util.zip.DeflaterOutputStream
import java.util.zip.Inflater
import java.util.zip.InflaterInputStream

/** A workspace response comes from the existing paired socket. The final cursor
 * only counts after the reader sees the end of that response. */
internal fun interface WorkspaceChannel {
    fun request(bytes: ByteArray): InputStream
}

internal class WorkspaceFailure(val reason: String) : Exception(reason)

internal object WorkspaceWire {
    private const val MAX_DOCUMENT = 1024 * 1024
    private val marker = "DVZ1".toByteArray()
    private val random = SecureRandom()

    fun newId() = ByteArray(16).also(random::nextBytes).map { it.toInt() and 255 }

    fun validateId(value: Any?) {
        val bytes = value as? List<*> ?: error("Missing id")
        require(bytes.size == 16 && bytes.all { it is Long && it in 0..255 })
    }

    fun tag(value: Any?): Fields {
        val tag = ExactJson.obj(value)
        require(tag.keys == setOf("seq", "nonce") && (tag["seq"] as Long) >= 0)
        validateId(tag["nonce"])
        return tag
    }

    fun pack(raw: ByteArray): ByteArray {
        if (raw.size <= 256) return raw
        val bytes = ByteArrayOutputStream()
        bytes.write(marker)
        val deflater = Deflater(Deflater.BEST_SPEED)
        try {
            DeflaterOutputStream(bytes, deflater).use { it.write(raw) }
        } finally {
            deflater.end()
        }
        return if (bytes.size() < raw.size) bytes.toByteArray() else raw
    }

    fun unpack(bytes: ByteArray, limit: Int = MAX_DOCUMENT): ByteArray {
        require(bytes.size in 1..limit)
        if (bytes.size < marker.size || !marker.indices.all { bytes[it] == marker[it] }) return bytes
        val decoded = ByteArrayOutputStream()
        val inflater = Inflater()
        try {
            inflater.setInput(bytes, marker.size, bytes.size - marker.size)
            val buf = ByteArray(8192)
            while (!inflater.finished()) {
                val n = inflater.inflate(buf)
                require((n > 0 || inflater.finished()) && decoded.size() <= limit - n)
                decoded.write(buf, 0, n)
            }
            require(inflater.remaining == 0 && decoded.size() > 0)
        } finally {
            inflater.end()
        }
        return decoded.toByteArray()
    }

    /** A PC record is often already in the phone's disk format. Keep the
     * verified compact bytes until the row is saved, then release both. */
    class Document private constructor(val raw: ByteArray, val packed: ByteArray?) {
        companion object {
            fun from(bytes: ByteArray): Document {
                val raw = unpack(bytes)
                return Document(raw, bytes.takeIf { it.size < raw.size })
            }
        }
    }

    fun document(record: Fields): Document {
        if (record["schema"] != 1L) throw WorkspaceFailure("newer")
        val encoded = record["payload"] as String
        require(encoded.length <= (MAX_DOCUMENT + 2) / 3 * 4)
        return Document.from(Base64.getDecoder().decode(encoded))
    }

    fun payload(record: Fields): ByteArray = document(record).raw

    fun envelope(payload: Fields, modified: Long): Fields = envelope(ExactJson.write(payload), modified)

    fun envelope(raw: ByteArray, modified: Long): Fields {
        require(raw.size in 1..MAX_DOCUMENT)
        return mapOf(
            "schema" to 1L, "revision" to 1L, "origin" to "phone", "modified" to modified,
            "payload" to Base64.getEncoder().encodeToString(pack(raw))
        )
    }

    fun response(stream: InputStream, kind: String): Fields {
        val root = ExactJson.read(stream)
        require(root.size == 1)
        failure(root)
        return ExactJson.obj(root[kind])
    }

    private fun failure(root: Fields) {
        if ("error" in root) throw WorkspaceFailure(root["error"] as String)
    }

    /** The caller wraps this whole invocation in one transaction. No JSON array
     * of documents, entire workspace String, or staging file on Android. */
    fun listing(stream: InputStream, row: (Fields) -> Unit): Fields {
        JsonReader(listingSource(stream).reader(Charsets.UTF_8)).use { input ->
            input.beginObject()
            val kind = input.nextName()
            if (kind == "error") throw WorkspaceFailure(input.nextString())
            require(kind == "listing")
            val meta = linkedMapOf<String, Any?>()
            var rows = false
            var last = 0L
            input.beginObject()
            while (input.hasNext()) {
                val name = input.nextName()
                require("cursor" !in meta)
                if (name == "rows") {
                    require(!rows && "full" in meta && "sharing" in meta && "workspace" in meta)
                    input.beginArray()
                    while (input.hasNext()) {
                        val record = ExactJson.obj(ExactJson.element(input))
                        val seq = tag(record["tag"])["seq"] as Long
                        require(seq > last && record.containsKey("value"))
                        last = seq
                        row(record)
                    }
                    input.endArray()
                    rows = true
                } else {
                    require(name in header && !meta.containsKey(name))
                    meta[name] = ExactJson.element(input)
                }
            }
            input.endObject()
            input.endObject()
            require(input.peek() == JsonToken.END_DOCUMENT)
            require(rows && meta.keys == header)
            if (meta["format"] != "workspace") throw WorkspaceFailure("newer")
            require((tag(meta["cursor"])["seq"] as Long) >= last)
            require(meta["full"] is Boolean && meta["review"] is Boolean)
            require((meta["workspace"] as String).matches(Regex("[a-f0-9]{32}")))
            val sharing = meta["sharing"] as List<*>
            require(sharing.all { it is String } && sharing.toSet().size == sharing.size)
            validateId(meta["turn"])
            return meta
        }
    }

    /** A packed listing shares one compression window across rows. Decode it
     * directly into the JSON reader, with the same byte limit as the raw link.
     * The last JSON brace is insufficient proof of a complete zlib stream. */
    fun listingSource(source: InputStream, limit: Int = 384 * 1024 * 1024): InputStream {
        val raw = PushbackInputStream(source)
        val first = raw.read()
        if (first < 0) throw IOException("Empty workspace response")
        if (first != marker[0].toInt()) {
            raw.unread(first)
            return raw
        }
        for (i in 1 until marker.size) {
            if (raw.read() != marker[i].toInt()) throw IOException("Incomplete workspace header")
        }
        val decoder = Inflater()
        return object : InflaterInputStream(raw, decoder, 8192) {
            private var left = limit
            private var complete = false

            override fun read(bytes: ByteArray, off: Int, len: Int): Int {
                if (len == 0) return 0
                if (complete) return -1
                val count = super.read(bytes, off, len)
                if (count > left) throw IOException("Workspace listing too large")
                if (count < 0) {
                    if (!decoder.finished() || decoder.remaining != 0 || raw.read() != -1) {
                        throw IOException("Unexpected workspace footer")
                    }
                    complete = true
                } else left -= count
                return count
            }

            override fun close() {
                try { super.close() } finally { decoder.end() }
            }
        }
    }

    private val header = setOf("workspace", "format", "turn", "sharing", "full", "review", "used", "cursor")
}
