package com.sublogik.localcharts.link

import androidx.test.platform.app.InstrumentationRegistry
import java.io.DataInputStream
import java.io.EOFException
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException

/** The computer that the emulator runs on. */
internal const val HOST = "10.0.2.2"

/** The lab holds one state, and every emulator of a computer reaches it. So a run has to ask for it: two at once would
 * change it under each other. */
internal fun labWanted() = InstrumentationRegistry.getArguments().getString("lab") == "yes"

/** Tells a program of `android/lab` something and gives its answer. The emulator loses a connection now and then, or the
 * end of a long answer, so a question is asked again. Every command can be given twice. */
internal fun ask(port: Int, path: String, tries: Int = 4): String {
    val socket = Socket()
    try {
        socket.connect(InetSocketAddress(HOST, port), 1_500)
    } catch (failure: SocketTimeoutException) {
        socket.close()
        if (tries == 1) throw failure
        return ask(port, path, tries - 1)
    }
    return socket.use {
        it.soTimeout = 60_000
        // In one line: the PC's lab reads no more than that.
        val rest = if (port == 18080) "\r\nHost: lab\r\n\r\n" else "\n"
        it.getOutputStream().write("GET /$path HTTP/1.1$rest".toByteArray())
        try {
            val head = Dialer.head(it.getInputStream())
            val size = Regex("Content-Length: (\\d+)", RegexOption.IGNORE_CASE).find(head)!!.groupValues[1].toInt()
            ByteArray(size).also { body -> DataInputStream(it.getInputStream()).readFully(body) }.decodeToString()
        } catch (failure: EOFException) {
            if (tries == 1) throw failure
            ask(port, path, tries - 1)
        }
    }
}
