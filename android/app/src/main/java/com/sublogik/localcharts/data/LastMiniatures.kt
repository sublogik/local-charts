package com.sublogik.localcharts.data

import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Series

/** The last answer for each miniature. A row that scrolls out and back, or a tab that is left and opened again,
 * shows it and asks its provider only when it would have been asked anyway. Used on the miniatures' one worker
 * alone. Times are Unix seconds. */
internal class LastMiniatures {
    private class Kept(val history: History, val at: Long)
    private val kept = object : LinkedHashMap<String, Kept>(16, .75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Kept>?) = size > CAPACITY
    }

    /** [at] is when the provider last answered. */
    fun keep(history: History, at: Long) { kept[history.series.key] = Kept(history, at) }

    /** The candles and how many seconds they still stand for the newest, or null when they no longer do. */
    fun of(series: Series, now: Long): Pair<History, Long>? {
        val held = kept[series.key]?.takeIf { it.history.series == series } ?: return null
        val left = NORMAL - (now - held.at)
        // A clock that was set back says nothing of their age.
        return if (left in 1..NORMAL) held.history to left else null
    }

    companion object {
        /** As long as an open intraday chart waits, see [Refresh]. */
        const val NORMAL = 30L
        private const val CAPACITY = 48
    }
}
