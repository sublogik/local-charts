package com.sublogik.localcharts.link.tailnet

import com.sublogik.localcharts.link.Raw
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream

/** One connection inside the tailnet. */
internal class TailnetStream(private val id: Long) : Raw {
    override val input = object : InputStream() {
        private val one = ByteArray(1)
        override fun read(): Int = if (read(one, 0, 1) < 0) -1 else one[0].toInt() and 0xff
        override fun read(into: ByteArray, at: Int, size: Int): Int = if (size == 0) 0 else Native.read(id, into, at, size)
    }
    override val output = object : OutputStream() {
        override fun write(byte: Int) = write(byteArrayOf(byte.toByte()), 0, 1)
        override fun write(bytes: ByteArray, at: Int, size: Int) {
            if (!Native.write(id, bytes, at, size)) throw IOException("closed")
        }
    }
    override fun close() = Native.close(id)
}
