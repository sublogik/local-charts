package com.sublogik.localcharts.sync

import android.util.JsonReader
import android.util.JsonToken
import com.sublogik.localcharts.model.ChartLayout
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.LayoutSlot
import com.sublogik.localcharts.data.MobileState
import java.io.ByteArrayOutputStream
import java.io.FilterInputStream
import java.io.InputStream
import java.security.MessageDigest
import java.util.Locale

/** The desktop is the owner of these layouts. Only the market, timeframe and
 * session reach the chart picker. No replay state, scripts, cards or images. */
internal object LayoutIndex {
    private val properties = setOf("source", "symbol", "timeframe", "session")
    /** The desktop leaves these out while they are off. */
    private val switches = setOf("extended_days", "dividend_adjusted")

    /** Skip unneeded values as they arrive from the inflater. A desktop
     * layout can include megabytes of drawing or script data. */
    fun project(id: String, source: java.io.InputStream): ChartLayout? {
        val summary = mutableMapOf<String, String>()
        val charts = mutableListOf<Map<String, String>>()
        JsonReader(source.reader(Charsets.UTF_8)).use { input ->
            input.members { name ->
                when {
                    name == "id" && input.peek() == JsonToken.NUMBER -> summary[name] = input.nextString()
                    (name == "name" || name == "timeframe") && input.peek() == JsonToken.STRING ->
                        summary[name] = input.nextString()
                    name == "charts" && input.peek() == JsonToken.BEGIN_ARRAY -> {
                        input.beginArray()
                        while (input.hasNext()) {
                            if (charts.size >= 10_000) throw SyncFailure(Problem.FULL)
                            if (input.peek() != JsonToken.BEGIN_OBJECT) {
                                input.skipValue()
                                continue
                            }
                            val chart = mutableMapOf<String, String>()
                            var card = false
                            input.members { prop ->
                                if (prop in properties && input.peek() == JsonToken.STRING) {
                                    chart[prop] = input.nextString()
                                } else if (prop in switches && input.peek() == JsonToken.BOOLEAN) {
                                    if (input.nextBoolean()) chart[prop] = ""
                                } else {
                                    if (prop == "card" && input.peek() != JsonToken.NULL) card = true
                                    input.skipValue()
                                }
                            }
                            if (!card) charts.add(chart)
                        }
                        input.endArray()
                    }
                    else -> input.skipValue()
                }
            }
            require(input.peek() == JsonToken.END_DOCUMENT)
        }
        if (summary["id"] != id.substringAfter('.').substringBefore('/')) return null
        val title = summary["name"]?.trim()?.takeIf { it.length in 1..400 } ?: return null
        val slots = charts.mapNotNull { chart ->
            val provider = chart["source"]?.uppercase(Locale.ROOT) ?: return@mapNotNull null
            val symbol = chart["symbol"] ?: return@mapNotNull null
            val instrument = runCatching { Instrument(provider, symbol) }.getOrNull() ?: return@mapNotNull null
            val period = chart["timeframe"] ?: summary["timeframe"] ?: return@mapNotNull null
            val hours = chart["session"] ?: LayoutSlot.REGULAR
            if (period.length !in 1..32 || hours.length > 32) return@mapNotNull null
            // There are no dividend-adjusted extended hours, so the desktop shows regular days for both.
            LayoutSlot.desktop(instrument, period, hours, "extended_days" in chart && "dividend_adjusted" !in chart)
        }
        return slots.takeIf { it.isNotEmpty() }?.let { ChartLayout(id, title, it) }
    }

    private inline fun JsonReader.members(read: (String) -> Unit) {
        val names = mutableSetOf<String>()
        beginObject()
        while (hasNext()) {
            val field = nextName()
            require(names.size < 8192 && names.add(field))
            read(field)
        }
        endObject()
    }

    fun store(layouts: List<ChartLayout>) = layouts.map { layout ->
        mapOf("id" to layout.id, "title" to layout.title, "slots" to layout.slots.map {
            listOf(it.instrument.key, it.period, it.session, it.extendedDays)
        })
    }

    fun restore(items: Any?): List<ChartLayout> = (items as? List<*>).orEmpty().map { raw ->
        val doc = ExactJson.obj(raw)
        ChartLayout(doc["id"] as String, doc["title"] as String, (doc["slots"] as List<*>).map {
            val row = it as List<*>
            LayoutSlot(requireNotNull(MobileState.parseKey(row[0] as String)), row[1] as String, row[2] as String,
                row.getOrNull(3) == true)
        })
    }
}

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
