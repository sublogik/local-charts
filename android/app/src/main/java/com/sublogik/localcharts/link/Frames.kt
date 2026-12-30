package com.sublogik.localcharts.link

import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.security.SecureRandom

/** WebSocket frames of a client (RFC 6455), as much of it as the PC speaks: text, close, ping and pong. */
internal object Frames {
    const val TEXT = 1
    const val BINARY = 2
    const val CLOSE = 8
    const val PING = 9
    const val PONG = 10
    /** The largest message the PC sends. */
    const val LARGEST = 262_144
    private val random = SecureRandom()

    class Frame(val kind: Int, val payload: ByteArray)

    fun write(kind: Int, payload: ByteArray, mask: ByteArray = ByteArray(4).also(random::nextBytes)): ByteArray {
        val out = ByteArrayOutputStream(payload.size + 14)
        out.write(0x80 or kind)
        when {
            payload.size < 126 -> out.write(0x80 or payload.size)
            payload.size < 65_536 -> {
                out.write(0x80 or 126)
                out.write(payload.size shr 8)
                out.write(payload.size)
            }
            else -> {
                out.write(0x80 or 127)
                for (shift in 56 downTo 0 step 8) out.write((payload.size.toLong() shr shift).toInt())
            }
        }
        out.write(mask)
        out.write(ByteArray(payload.size) { i -> (payload[i].toInt() xor mask[i and 3].toInt()).toByte() })
        return out.toByteArray()
    }

    fun closing(code: Int) = write(CLOSE, byteArrayOf((code shr 8).toByte(), code.toByte()))

    /** The code of a close frame, or null when it has none. */
    fun code(close: Frame): Int? = close.payload.takeIf { it.size >= 2 }
        ?.let { (it[0].toInt() and 0xff shl 8) or (it[1].toInt() and 0xff) }

    /** Reads whole messages. Control frames may come between the parts of one and are returned at once. */
    class Reader(private val input: InputStream) {
        private var kind = 0
        private var parts: ByteArrayOutputStream? = null

        private fun byte(): Int = input.read().also { if (it < 0) throw EOFException() }
        private fun bytes(size: Int): ByteArray {
            val result = ByteArray(size)
            var at = 0
            while (at < size) {
                val read = input.read(result, at, size - at)
                if (read < 0) throw EOFException()
                at += read
            }
            return result
        }

        fun next(): Frame {
            while (true) {
                val head = byte()
                val second = byte()
                val opcode = head and 0x0f
                val last = head and 0x80 != 0
                // No extension was asked for, and a server never masks.
                if (head and 0x70 != 0 || second and 0x80 != 0) throw IOException("frame")
                var size = (second and 0x7f).toLong()
                if (opcode >= CLOSE && (size > 125 || !last)) throw IOException("control")
                if (size >= 126) {
                    val digits = bytes(if (size == 126L) 2 else 8)
                    size = digits.fold(0L) { sum, byte -> sum shl 8 or (byte.toLong() and 0xff) }
                }
                if (size < 0 || size + (parts?.size() ?: 0) > LARGEST) throw IOException("size")
                val payload = bytes(size.toInt())
                when (opcode) {
                    CLOSE, PING, PONG -> return Frame(opcode, payload)
                    TEXT, BINARY -> {
                        if (parts != null) throw IOException("order")
                        if (last) return Frame(opcode, payload)
                        kind = opcode
                        parts = ByteArrayOutputStream().apply { write(payload) }
                    }
                    0 -> {
                        val held = parts ?: throw IOException("order")
                        held.write(payload)
                        if (last) {
                            parts = null
                            return Frame(kind, held.toByteArray())
                        }
                    }
                    else -> throw IOException("opcode")
                }
            }
        }
    }
}
