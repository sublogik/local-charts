package com.sublogik.localcharts.data

import android.content.Context
import androidx.core.content.edit
import com.sublogik.localcharts.model.ChartOptions
import com.sublogik.localcharts.model.HandPreference
import com.sublogik.localcharts.model.IntervalScrub
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.model.PriceScaleMode
import com.sublogik.localcharts.ui.ThemeMode
import org.json.JSONArray
import org.json.JSONException

internal data class WatchAppearance(
    val logos: Boolean = true, val names: Boolean = true, val sparks: Boolean = true,
    val last: Boolean = true, val change: Boolean = true
)

internal data class LayoutChartRef(val layoutId: String, val chartId: String?)

/** Display preferences are device local. Pairing and transport secrets never go here. */
class MobileState(context: Context, name: String = "display") {
    private val prefs = context.getSharedPreferences(name, Context.MODE_PRIVATE)

    internal var watchAppearance: WatchAppearance
        get() = WatchAppearance(
            prefs.getBoolean("watch.logos", true), prefs.getBoolean("watch.names", true),
            prefs.getBoolean("watch.sparks", true), prefs.getBoolean("watch.last", true),
            prefs.getBoolean("watch.change", true)
        )
        set(value) = prefs.edit {
            putBoolean("watch.logos", value.logos)
            putBoolean("watch.names", value.names)
            putBoolean("watch.sparks", value.sparks)
            putBoolean("watch.last", value.last)
            putBoolean("watch.change", value.change)
        }

    internal var themeMode: ThemeMode
        get() = ThemeMode.entries.find { it.name == prefs.getString("themeMode", null) } ?: ThemeMode.DARK
        set(value) = prefs.edit { putString("themeMode", value.name) }

    internal var syncedThemeTag: String?
        get() = prefs.getString("syncedThemeTag", null)
        set(value) = prefs.edit {
            if (value == null) remove("syncedThemeTag") else putString("syncedThemeTag", value)
        }

    var colorBlindSafe: Boolean
        get() = prefs.getBoolean("colorBlindSafe", false)
        set(value) = prefs.edit { putBoolean("colorBlindSafe", value) }

    internal var handPreference: HandPreference
        get() = if (prefs.getString("hand", null) == "LEFT") HandPreference.LEFT else HandPreference.RIGHT
        set(value) = prefs.edit { putString("hand", value.name) }

    internal var favoriteIntervals: List<Interval>
        get() = prefs.getString("favoriteIntervals", null)?.split(',')?.mapNotNull(Interval::parse)
            ?.distinct()?.sorted()?.take(8)?.takeIf { it.isNotEmpty() } ?: IntervalScrub.defaults
        set(value) = prefs.edit { putString("favoriteIntervals", value.joinToString(",") { it.label }) }

    internal var magnetMode: com.sublogik.localcharts.drawing.MagnetMode
        get() = com.sublogik.localcharts.drawing.MagnetMode.parse(prefs.getString("magnetMode", null))
        set(value) = prefs.edit { putString("magnetMode", value.wire) }

    internal var keepDrawing: Boolean
        get() = prefs.getBoolean("keepDrawing", false)
        set(value) = prefs.edit { putBoolean("keepDrawing", value) }

    internal var favoriteTools: List<com.sublogik.localcharts.drawing.DrawingTool>
        get() {
            val raw = prefs.getString("favoriteTools", null)
                ?: return com.sublogik.localcharts.drawing.DrawingTool.DEFAULT_FAVORITES
            if (raw.isEmpty()) return emptyList()
            return raw.split(',').mapNotNull(com.sublogik.localcharts.drawing.DrawingTool::fromDesktopId)
                .filter { !it.isTemporary }.distinct()
        }
        set(value) = prefs.edit {
            putString("favoriteTools", value.filter { !it.isTemporary }.distinct().joinToString(",") { it.desktopId })
        }

    var preferred: String
        get() = prefs.getString("provider", null)?.takeIf { it == Instrument.BINANCE } ?: Instrument.YAHOO
        set(value) = prefs.edit { putString("provider", value) }

    var knownFallback: Boolean
        get() = prefs.getBoolean("knownFallback", true)
        set(value) = prefs.edit { putBoolean("knownFallback", value) }

    /** Strictly opt-in (default OFF). Never checks for updates automatically while false. */
    var updateChecksEnabled: Boolean
        get() = prefs.getBoolean("updateChecksEnabled", false)
        set(value) = prefs.edit { putBoolean("updateChecksEnabled", value) }

    var lastUpdateCheckAt: Long
        get() = prefs.getLong("lastUpdateCheckAt", 0L)
        set(value) = prefs.edit { putLong("lastUpdateCheckAt", value) }

    var current: Series?
        get() {
            val instrument = parseKey(prefs.getString("symbol", null) ?: return null) ?: return null
            val interval = Interval.parse(prefs.getString("interval", null)) ?: Interval.DAY
            val hours = prefs.getString("hours", null)?.let(Hours::wire)
                ?: if (prefs.getBoolean("extended", false)) Hours.EXTENDED else Hours.REGULAR
            return Series(instrument, interval.nearest(instrument), hours)
        }
        set(value) {
            prefs.edit {
                putString("symbol", value?.instrument?.key)
                putString("interval", value?.interval?.label)
                putString("hours", value?.hours?.wire)
                remove("extended")
            }
        }

    internal var activeLayout: LayoutChartRef?
        get() {
            val layoutId = prefs.getString("activeLayoutId", null)?.takeIf { it.isNotBlank() } ?: return null
            val chartId = prefs.getString("activeChartId", null)?.takeIf { it.isNotBlank() }
            return LayoutChartRef(layoutId, chartId)
        }
        set(value) {
            prefs.edit {
                if (value == null) {
                    remove("activeLayoutId")
                    remove("activeChartId")
                } else {
                    putString("activeLayoutId", value.layoutId)
                    putString("activeChartId", value.chartId)
                }
            }
        }

    var options: ChartOptions
        get() = ChartOptions(
            prefs.getBoolean("candles", true),
            prefs.getBoolean("volume", true),
            prefs.getBoolean("grid", true),
            prefs.getBoolean("events", true),
            prefs.getInt("ema", 0).takeIf { it in 1..2000 },
            prefs.getInt("sma", 0).takeIf { it in 1..2000 },
            PriceScaleMode.entries.find { it.name == prefs.getString("scaleMode", null) } ?: PriceScaleMode.REGULAR,
            prefs.getBoolean("inverted", false),
            prefs.getBoolean("scalePriceOnly", true),
            prefs.getBoolean("countdown", false)
        )
        set(value) {
            prefs.edit {
                putBoolean("candles", value.candles)
                putBoolean("volume", value.volume)
                putBoolean("grid", value.grid)
                putBoolean("events", value.events)
                putInt("ema", value.ema ?: 0)
                putInt("sma", value.sma ?: 0)
                putString("scaleMode", value.mode.name)
                putBoolean("inverted", value.inverted)
                putBoolean("scalePriceOnly", value.scalePriceOnly)
                putBoolean("countdown", value.countdown)
            }
        }

    private val history = SavedSymbols("recent")
    private val stars = SavedSymbols("stars")

    val recent get() = history.read()
    fun remember(instrument: Instrument) {
        if (recent.firstOrNull() == instrument) return
        history.save((listOf(instrument) + recent).distinct().take(25))
    }

    fun clearRecent() = history.save(emptyList())

    internal var onFavoritesChanged: (() -> Unit)? = null
    internal val workspace get() = prefs.getString("workspace", null)
    internal val delivery get() = prefs.getString("workspaceDelivery", null)
    internal var paused: Boolean
        get() = prefs.getBoolean("syncPaused", false)
        set(value) = prefs.edit { putBoolean("syncPaused", value) }

    /** Called on the UI thread. Merge edits made during the network round
     * trip before committing the list and its new base together. */
    internal fun install(
        reference: String?, before: List<Instrument>?, after: List<Instrument>?, delivered: String? = null
    ) {
        val merged = if (before == null || after == null) null else {
            val current = favorites
            if (current == before) after else {
                val now = current.toHashSet()
                val initial = before.toHashSet()
                (after.filter { it !in initial || it in now } + current.filterNot { it in initial }).distinct()
            }
        }
        prefs.edit {
            putString("workspace", reference)
            putString("workspaceDelivery", delivered)
            if (merged != null) putString("stars", stars.encode(merged))
        }
    }

    /** On the I/O worker, wait for earlier preference writes. Change the
     * generation even on a retry, since a failed Android commit can change
     * the in-memory copy without reaching disk. */
    internal fun checkpoint(reference: String?): Boolean {
        if (workspace != reference) return false
        val next = prefs.getLong("syncGeneration", 0L) + 1
        return prefs.edit().putLong("syncGeneration", next).commit() && workspace == reference
    }

    internal fun addFavorites(items: List<Instrument>): Boolean {
        val result = (favorites + items).distinct()
        if (result.size > com.sublogik.localcharts.sync.WorkspaceList.MAX_ENTRIES) return false
        favorites = result
        return true
    }

    var favorites: List<Instrument>
        get() = stars.read()
        set(value) {
            stars.save(value.distinct())
            onFavoritesChanged?.invoke()
        }

    /** Keep one immutable parse per list. Other screens and sync can write
     * the preference, so check the actual stored value on every read. */
    private inner class SavedSymbols(private val key: String) {
        @Volatile private var cached: Symbols? = null

        fun encode(items: List<Instrument>): String {
            val raw = JSONArray(items.map { it.key }).toString()
            cached = Symbols(raw, items.toList())
            return raw
        }

        fun save(items: List<Instrument>) {
            prefs.edit { putString(key, encode(items)) }
        }

        fun read(): List<Instrument> {
            val raw = prefs.getString(key, "[]") ?: "[]"
            cached?.let { if (it.source == raw) return it }
            val items = try {
                val array = JSONArray(raw)
                (0 until array.length()).mapNotNull { parseKey(array.optString(it)) }
            } catch (_: JSONException) { emptyList() }
            return Symbols(raw, items).also { cached = it }
        }
    }

    private class Symbols(val source: String, private val items: List<Instrument>) :
        AbstractList<Instrument>(), RandomAccess {
        override val size get() = items.size
        override fun get(index: Int) = items[index]
        private val members by lazy { items.toHashSet() }
        override fun contains(element: Instrument) = if (size <= 32) element in items else element in members
    }

    companion object {
        fun parseKey(value: String): Instrument? {
            if (':' !in value) return null
            return runCatching { Instrument(value.substringBefore(':'), value.substringAfter(':')) }.getOrNull()
        }
    }
}
