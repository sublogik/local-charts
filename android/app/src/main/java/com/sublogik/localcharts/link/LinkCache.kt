package com.sublogik.localcharts.link

import android.util.AtomicFile
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Series
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.IOException

/** Candles to show before the PC answers. */
internal interface Shelf {
    fun read(series: Series): Book?
    fun write(book: Book)
    fun wipe()
}

/** One small file for each chart, in the cache folder, which Android may clear. The file's name says nothing.
 * A book is saved whole: without its revision and zone the PC could not send only what changed. */
internal class LinkCache(private val root: File, private val now: () -> Long = System::currentTimeMillis) : Shelf {
    private fun file(series: Series): File {
        val digest = PairingCode.sha256(series.key.toByteArray())
        return File(root, digest.joinToString("") { "%02x".format(it) } + ".link")
    }

    override fun read(series: Series): Book? {
        val file = file(series)
        if (!file.isFile || now() - file.lastModified() > KEPT) return null
        return try {
            DataInputStream(AtomicFile(file).openRead().buffered()).use { read(it, series) }
        } catch (_: IOException) { null } catch (_: IllegalArgumentException) { null }
    }

    internal fun read(input: DataInputStream, series: Series): Book? {
        val version = input.readInt()
        if (version !in OLDEST..VERSION || input.readUTF() != series.key) return null
        val epoch = input.readUTF()
        val rev = input.readLong()
        val older = input.readBoolean()
        val hours = Hours.wire(input.readUTF()) ?: return null
        val asOf = input.readLong()
        val zone = input.readUTF()
        val decimals = input.readInt().takeIf { it >= 0 }
        val currency = input.readUTF()
        val venue = input.readUTF()
        val count = input.readInt()
        if (count !in 1..DEPTH) return null
        val bars = List(count) {
            Candle(input.readLong(), input.readDouble(), input.readDouble(), input.readDouble(), input.readDouble(),
                input.readDouble().takeUnless(Double::isNaN))
        }
        val day = if (version < 3) null else input.readLong().takeIf { it != Long.MIN_VALUE }
        val history = History(series, bars, asOf, currency = currency, venue = venue, zone = zone, decimals = decimals,
            dayStart = day)
        return Book(epoch, rev, history, older, hours)
    }

    internal fun write(out: DataOutputStream, book: Book) {
        val history = book.history
        out.writeInt(VERSION)
        out.writeUTF(history.series.key)
        out.writeUTF(book.epoch)
        out.writeLong(book.rev)
        val bars = history.bars.takeLast(DEPTH)
        out.writeBoolean(book.older || bars.size < history.bars.size)
        out.writeUTF(book.hours.wire)
        out.writeLong(history.asOf)
        out.writeUTF(history.zone)
        out.writeInt(history.decimals ?: -1)
        out.writeUTF(history.currency)
        out.writeUTF(history.venue)
        out.writeInt(bars.size)
        for (bar in bars) {
            out.writeLong(bar.time)
            out.writeDouble(bar.open)
            out.writeDouble(bar.high)
            out.writeDouble(bar.low)
            out.writeDouble(bar.close)
            out.writeDouble(bar.volume ?: Double.NaN)
        }
        out.writeLong(history.dayStart ?: Long.MIN_VALUE)
    }

    override fun write(book: Book) {
        val history = book.history
        val store = AtomicFile(file(history.series))
        try {
            root.mkdirs()
            val stream = store.startWrite()
            try {
                val out = DataOutputStream(stream.buffered())
                write(out, book)
                out.flush()
                store.finishWrite(stream)
            } catch (e: IOException) {
                store.failWrite(stream)
                throw e
            }
            val files = root.listFiles { f -> f.extension == "link" }.orEmpty().sortedByDescending(File::lastModified)
            files.forEachIndexed { i, old -> if (i >= CAPACITY || now() - old.lastModified() > KEPT) old.delete() }
        } catch (_: IOException) {
            // A full phone still shows the chart. It only has nothing to show first next time.
        }
    }

    override fun wipe() { root.deleteRecursively() }

    private companion object {
        const val VERSION = 3
        /** Without the opening of the day. */
        const val OLDEST = 2
        const val DEPTH = 1000
        const val CAPACITY = 64
        const val KEPT = 14L * 86_400_000
    }
}
