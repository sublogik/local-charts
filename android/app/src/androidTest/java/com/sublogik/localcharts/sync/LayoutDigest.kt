package com.sublogik.localcharts.sync

import java.io.ByteArrayOutputStream
import java.io.FilterInputStream
import java.io.InputStream
import java.security.MessageDigest

/** Hashes a layout while it is read. The desktop writes layouts as compact JSON
 * with sorted keys, so equal content always has equal bytes. */
internal class LayoutDigest {
    private val content = MessageDigest.getInstance("SHA-256")
    private val structure = MessageDigest.getInstance("SHA-256")
    private val member = ByteArrayOutputStream()
    private var depth = 0
    private var quoted = false
    private var escaped = false
    private var naming = false
    private var skipping = false

    fun content() = WorkspaceKey.hex(content.digest())
    fun structure() = WorkspaceKey.hex(structure.digest())

    fun reading(source: InputStream): InputStream = object : FilterInputStream(source) {
        override fun read() = super.read().also { if (it >= 0) update(byteArrayOf(it.toByte()), 0, 1) }
        override fun read(b: ByteArray, off: Int, len: Int) =
            super.read(b, off, len).also { if (it > 0) update(b, off, it) }
    }

    private fun update(bytes: ByteArray, offset: Int, count: Int) {
        content.update(bytes, offset, count)
        for (i in offset until offset + count) {
            val byte = bytes[i]
            val char = byte.toInt().toChar()
            val wasQuoted = quoted
            if (quoted) {
                if (escaped) escaped = false
                else if (char == '\\') escaped = true
                else if (char == '"') quoted = false
            } else when (char) {
                '"' -> quoted = true
                '{', '[' -> depth++
                '}', ']' -> depth--
            }
            // Only the name and bookkeeping of the layout itself are left out.
            if (!wasQuoted && depth == 1 && (char == ',' || char == '{')) {
                naming = true
                skipping = false
                member.reset()
            } else if (naming && !wasQuoted && char == ':') {
                naming = false
                skipping = member.toString("UTF-8") in COSMETIC
                if (!skipping) structure.update(member.toByteArray())
            } else if (naming) member.write(byte.toInt())
            if (depth == 0) skipping = false
            if (!naming && !skipping) structure.update(byte)
        }
    }

    private companion object {
        val COSMETIC = setOf("\"id\"", "\"name\"", "\"created_at_ms\"")
    }
}
