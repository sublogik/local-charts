package com.sublogik.localcharts.model

/** Coalesce only revisions to a live candle. A status change, backfill
 * or a new series must replace any queued revision immediately. */
internal class ChartClock {
    private var last = -250L

    fun delay(now: Long, revision: Boolean): Long {
        val wait = if (revision) (last + 250 - now).coerceIn(0, 250) else 0L
        if (wait == 0L) last = now
        return wait
    }

    fun remaining(history: History, now: Long, live: Boolean): Long? {
        val interval = history.series.interval
        if (!live || !interval.intraday) return null
        val seconds = history.bars.last().time + interval.seconds - now
        return seconds.takeIf { it in 1..interval.seconds }
    }
}
