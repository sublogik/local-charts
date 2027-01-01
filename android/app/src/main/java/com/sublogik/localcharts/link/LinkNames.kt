package com.sublogik.localcharts.link

import android.util.AtomicFile
import org.json.JSONArray
import org.json.JSONException
import java.io.File
import java.io.IOException

/** What the PC called the markets the user picked or opened, so that a list can say more than the ticker.
 * The name of a favorite goes into the encrypted device sync with it, as the PC writes it. Nothing else leaves the phone. */
internal class LinkNames(private val file: File, private val disk: (() -> Unit) -> Unit) {
    @Volatile private var known: Map<String, Found> = emptyMap()

    init {
        disk {
            val rows = try { JSONArray(AtomicFile(file).readFully().toString(Charsets.UTF_8)) }
                catch (_: IOException) { return@disk } catch (_: JSONException) { return@disk }
            val read = (0 until rows.length()).mapNotNull { i ->
                val row = rows.optJSONArray(i) ?: return@mapNotNull null
                fun text(at: Int) = row.optString(at).ifEmpty { null }
                val symbol = text(0) ?: return@mapNotNull null
                Found(symbol, text(1) ?: symbol, text(2).orEmpty(), text(3).orEmpty(), text(4), text(5), text(6))
            }
            synchronized(this) { known = read.associateBy { it.symbol } + known }
        }
    }

    operator fun get(symbol: String): Found? = known[symbol]

    fun all(): Collection<Found> = known.values

    fun keep(item: Found) {
        val now = synchronized(this) {
            if (known[item.symbol] == item) return
            known = ((known - item.symbol).entries.toList().takeLast(CAPACITY - 1).associate { it.toPair() }) +
                (item.symbol to item)
            known
        }
        disk {
            val rows = JSONArray(now.values.map {
                JSONArray(listOf(it.symbol, it.ticker, it.name, it.kind, it.exchange.orEmpty(), it.currency.orEmpty(),
                    it.expiry.orEmpty()))
            })
            try {
                file.parentFile?.mkdirs()
                val store = AtomicFile(file)
                val stream = store.startWrite()
                try {
                    stream.write(rows.toString().toByteArray())
                    store.finishWrite(stream)
                } catch (e: IOException) {
                    store.failWrite(stream)
                    throw e
                }
            } catch (_: IOException) {
                // The ticker is shown without its name.
            }
        }
    }

    /** Takes what came with the candles of a market. What it leaves out stays as it was. */
    fun learn(symbol: String, about: About) {
        val held = known[symbol]
        val name = about.name ?: held?.name ?: return
        keep(Found(symbol, about.ticker ?: held?.ticker ?: symbol, name, held?.kind.orEmpty(),
            about.exchange ?: held?.exchange, about.currency ?: held?.currency, held?.expiry))
    }

    fun wipe() {
        synchronized(this) { known = emptyMap() }
        disk { AtomicFile(file).delete() }
    }

    private companion object { const val CAPACITY = 500 }
}
