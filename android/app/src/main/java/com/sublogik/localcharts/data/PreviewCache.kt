package com.sublogik.localcharts.data

import android.util.AtomicFile
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.MarketEvent
import com.sublogik.localcharts.model.Series
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.IOException
import java.security.MessageDigest

/** All calls run on the chart worker. These are disposable previews, never synced. */
class PreviewCache(private val root: File) {
    private fun file(series: Series): File {
        val digest = MessageDigest.getInstance("SHA-256").digest(series.key.toByteArray())
        return File(root, digest.joinToString("") { "%02x".format(it) } + ".bars")
    }

    fun read(series: Series): History? = synchronized(disk) {
        readFile(series)
    }

    private fun readFile(series: Series): History? {
        val file = file(series)
        return try {
            DataInputStream(AtomicFile(file).openRead().buffered()).use { input ->
                if (input.readInt() != VERSION || input.readUTF() != series.key) return null
                val stamp = input.readLong()
                val currency = input.readUTF()
                val venue = input.readUTF()
                val zone = input.readUTF()
                val count = input.readInt()
                if (count !in 1..DEPTH) return null
                val bars = List(count) {
                    Candle(input.readLong(), input.readDouble(), input.readDouble(), input.readDouble(),
                        input.readDouble(), input.readDouble().takeUnless { it.isNaN() })
                }
                val changes = input.readInt()
                if (changes !in 0..History.MAX_EVENTS) return null
                val events = List(changes) {
                    MarketEvent(input.readLong(), MarketEvent.Kind.valueOf(input.readUTF()), input.readUTF())
                }
                History(series, bars, stamp, currency, venue, zone, events)
            }
        } catch (_: IOException) {
            null
        } catch (_: IllegalArgumentException) {
            null
        }
    }

    fun write(history: History) = synchronized(disk) {
        val file = file(history.series)
        // Different sessions may be closing and opening concurrently. Old data
        // must not replace a newer preview, even when both arrived in one second.
        val stamp = try {
            DataInputStream(AtomicFile(file).openRead().buffered()).use { input ->
                if (input.readInt() == VERSION && input.readUTF() == history.series.key)
                    input.readLong() else Long.MIN_VALUE
            }
        } catch (_: IOException) { Long.MIN_VALUE }
        if (stamp > history.asOf) return@synchronized
        if (stamp == history.asOf) {
            val latest = readFile(history.series)?.bars?.last()
            if (latest != null && latest.time > history.bars.last().time) return@synchronized
        }
        writeFile(file, history)
    }

    private fun writeFile(file: File, history: History) {
        val store = AtomicFile(file)
        try {
            val stream = store.startWrite()
            try {
                val output = DataOutputStream(stream.buffered())
                output.writeInt(VERSION)
                output.writeUTF(history.series.key)
                output.writeLong(history.asOf)
                output.writeUTF(history.currency)
                output.writeUTF(history.venue)
                output.writeUTF(history.zone)
                val bars = history.bars.takeLast(DEPTH)
                output.writeInt(bars.size)
                for (bar in bars) {
                    output.writeLong(bar.time)
                    output.writeDouble(bar.open)
                    output.writeDouble(bar.high)
                    output.writeDouble(bar.low)
                    output.writeDouble(bar.close)
                    output.writeDouble(bar.volume ?: Double.NaN)
                }
                val events = history.events.filter { it.time >= bars.first().time }
                output.writeInt(events.size)
                for (event in events) {
                    output.writeLong(event.time)
                    output.writeUTF(event.kind.name)
                    output.writeUTF(event.value)
                }
                output.flush()
                store.finishWrite(stream)
            } catch (e: IOException) {
                store.failWrite(stream)
                return
            }
            root.listFiles { f -> f.isFile && f.extension == "bars" }
                ?.sortedByDescending(File::lastModified)?.drop(CAPACITY)?.forEach { it.delete() }
        } catch (_: IOException) {
            // Storage pressure must never interrupt a live subscription.
        }
    }

    companion object {
        private val disk = Any()
        private const val VERSION = 1
        private const val DEPTH = 1000
        private const val CAPACITY = 64
    }
}
