package com.sublogik.localcharts.sync

import android.util.JsonReader
import android.util.JsonToken
import com.sublogik.localcharts.model.ChartLayout
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.LayoutSlot
import com.sublogik.localcharts.data.MobileState
import java.util.Locale

/** Read only the chart picker's fields. A paired layout additionally keeps
 * its grid order and stable slot ids for chart-specific drawings. */
internal object LayoutIndex {
    private val properties = setOf("source", "symbol", "timeframe", "session")
    /** The desktop leaves these out while they are off. */
    private val switches = setOf("extended_days", "dividend_adjusted", "scale_inverted")

    /** Skip unneeded values as they arrive from the inflater. A desktop
     * layout can include megabytes of drawing or script data. */
    fun project(id: String, source: java.io.InputStream, paired: Boolean = false): ChartLayout? {
        val summary = mutableMapOf<String, String>()
        val charts = mutableListOf<Map<String, String>>()
        val order = mutableListOf<String>()
        JsonReader(source.reader(Charsets.UTF_8)).use { input ->
            input.members { name ->
                when {
                    name == "id" && input.peek() == JsonToken.NUMBER -> summary[name] = input.nextString()
                    (name == "name" || name == "timeframe") && input.peek() == JsonToken.STRING ->
                        summary[name] = input.nextString()
                    paired && name == "columns" -> {
                        input.beginArray()
                        while (input.hasNext()) input.members { member ->
                            if (member == "chart_ids") {
                                input.beginArray()
                                while (input.hasNext()) {
                                    require(order.size < ChartLayout.MAX_CHARTS)
                                    order.add(input.nextString())
                                }
                                input.endArray()
                            } else input.skipValue()
                        }
                        input.endArray()
                    }
                    name == "charts" && input.peek() == JsonToken.BEGIN_ARRAY -> {
                        input.beginArray()
                        while (input.hasNext()) {
                            if (charts.size >= 10_000) throw WorkspaceFailure("full")
                            if (input.peek() != JsonToken.BEGIN_OBJECT) {
                                input.skipValue()
                                continue
                            }
                            val chart = mutableMapOf<String, String>()
                            var card = false
                            input.members { prop ->
                                if (paired && prop == "id" && input.peek() == JsonToken.NUMBER) {
                                    chart[prop] = input.nextString()
                                } else if (prop in properties && input.peek() == JsonToken.STRING) {
                                    chart[prop] = input.nextString()
                                } else if (prop in switches && input.peek() == JsonToken.BOOLEAN) {
                                    if (input.nextBoolean()) chart[prop] = ""
                                } else if (paired && prop == "indicators" && input.peek() == JsonToken.BEGIN_OBJECT) {
                                    var showEma = false
                                    var hideEma = false
                                    var emaPeriod = 20
                                    var hasVolume = false
                                    var showVolume = false
                                    var hideVolume = false
                                    input.members { ind ->
                                        when {
                                            ind == "show_ema" && input.peek() == JsonToken.BOOLEAN -> showEma = input.nextBoolean()
                                            ind == "hide_ema" && input.peek() == JsonToken.BOOLEAN -> hideEma = input.nextBoolean()
                                            ind == "ema_period" && input.peek() == JsonToken.NUMBER ->
                                                emaPeriod = input.nextString().toIntOrNull() ?: 20
                                            ind == "show_volume" && input.peek() == JsonToken.BOOLEAN -> {
                                                hasVolume = true
                                                showVolume = input.nextBoolean()
                                            }
                                            ind == "hide_volume" && input.peek() == JsonToken.BOOLEAN -> hideVolume = input.nextBoolean()
                                            else -> input.skipValue()
                                        }
                                    }
                                    if (showEma && !hideEma && emaPeriod in 1..2000) chart["ema"] = emaPeriod.toString()
                                    if (hasVolume) chart["volume"] = if (showVolume && !hideVolume) "1" else "0"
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
        val arranged = if (order.isEmpty()) charts else {
            val byId = charts.associateBy { it["id"] }
            require(byId.size == charts.size && order.size == charts.size && order.toSet() == byId.keys)
            order.map { byId.getValue(it) }
        }
        val slots = arranged.mapNotNull { chart ->
            val provider = chart["source"]?.uppercase(Locale.ROOT) ?: return@mapNotNull null
            val symbol = chart["symbol"] ?: return@mapNotNull null
            val instrument = runCatching { Instrument(provider, symbol) }.getOrNull() ?: return@mapNotNull null
            val period = chart["timeframe"] ?: summary["timeframe"] ?: return@mapNotNull null
            val hours = chart["session"] ?: LayoutSlot.REGULAR
            if (period.length !in 1..32 || hours.length > 32) return@mapNotNull null
            // There are no dividend-adjusted extended hours, so the desktop shows regular days for both.
            LayoutSlot.desktop(instrument, period, hours, "extended_days" in chart && "dividend_adjusted" !in chart)
                .copy(
                    chartId = chart["id"],
                    ema = chart["ema"]?.toIntOrNull(),
                    volume = chart["volume"]?.let { it == "1" },
                    scaleInverted = "scale_inverted" in chart
                )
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
