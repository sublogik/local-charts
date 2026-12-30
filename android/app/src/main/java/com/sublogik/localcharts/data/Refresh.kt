package com.sublogik.localcharts.data

import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.MarketEvent
import com.sublogik.localcharts.model.Series
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZoneOffset
import kotlin.math.max
import kotlin.math.min

/** What the next Yahoo refresh of an open chart asks for, and when. Only the last
 * candles change from one refresh to the next, so it asks for those and checks
 * that the ones already closed are still the same. All times are Unix seconds.
 *
 * The complete page is loaded when a chart opens, after a gap, once an exchange
 * day, every hour, and when a closed candle, dividend or split differs. */
internal class Refresh(private val series: Series) {
    private val normal = if (series.interval.intraday) 30L else 90L
    private var shut: Long? = null
    private var answered = 0L
    private var completeAt: Long? = null
    private var day: LocalDate? = null
    // A short answer has agreed with the last complete page.
    private var proven = false
    private var doubtedAt: Long? = null
    private var extra = false

    /** Where a short request starts, or null for the complete page. The candle it
     * starts at is asked for but not used: Yahoo cuts its volume. */
    fun start(history: History?, now: Long): Long? {
        val complete = completeAt ?: return null
        if (now - complete !in 0 until HOUR || now - answered !in 0..(shut ?: normal) + GAP) return null
        if (doubtedAt?.let { now - it in 0 until HOUR } == true) return null
        val first = history?.bars?.getOrNull(history.bars.size - TAIL - 1)?.time ?: return null
        return first.takeIf { !series.interval.intraday || it > now - series.interval.yahooDays * DAY }
    }

    fun complete(page: Quotes.Page, now: Long) {
        completeAt = now
        proven = false
        day = page.day()
        settle(page, now)
    }

    /** The chart with the short answer in it, or null when that needs the complete page now. */
    fun merge(history: History, page: Quotes.Page, start: Long, now: Long): History? {
        val latest = page.history.bars.takeLastWhile { it.time > start }
        val closed = history.bars.takeLastWhile { it.time > start }.filter { it.closed(history.bars.last()) }
        val events = page.history.events.after(start)
        if (closed.isEmpty() || latest.take(closed.size) != closed || events != history.events.after(start)) {
            unusable(now)
            extra = true
            return null
        }
        proven = true
        // Old prices are adjusted between sessions. The next refresh looks at all of them.
        if (page.day() != day) completeAt = null
        settle(page, now)
        return Quotes.merge(history, page.history.copy(bars = latest), false)
    }

    /** The answer was empty or did not fit. A short answer that never fitted the
     * complete page is not tried again for an hour, so the two cannot alternate. */
    fun unusable(now: Long) {
        if (!proven) doubtedAt = now
        completeAt = null
        answered = now
    }

    /** A failure says nothing about the candles that were missed. */
    fun failed() { completeAt = null }

    /** Seconds until the next refresh. */
    fun pause(): Long {
        // An extra request takes the place of the next one.
        val next = shut ?: if (extra) 2 * normal else normal
        extra = false
        return next
    }

    private fun settle(page: Quotes.Page, now: Long) {
        answered = now
        shut = page.hours?.untilOpen(max(page.traded, page.history.bars.last().time), now)
            ?.let { min(it, CLOSED) }
    }

    private fun Quotes.Page.day() = Instant.ofEpochSecond(max(traded, history.bars.last().time))
        .atZone(zone(history.zone)).toLocalDate()

    private fun List<MarketEvent>.after(start: Long) = filter { it.time > start }

    /** Judged by the quote's own time, as prices can be delayed. The latest row can
     * carry the time of the quote and follow the candle it belongs to. A provider
     * may still count late trades just after the close. The refresh takes those. */
    private fun Candle.closed(latest: Candle) = time +
        (if (series.interval == Interval.MONTH) 28 * DAY else series.interval.seconds) +
        (if (series.interval.intraday) LATE else 0) <= latest.time

    /** The trading day in a Yahoo answer, for the session that the chart shows. */
    data class Hours(val open: Long, val close: Long, val zone: String) {
        /** Seconds until this market can open, or null unless it is surely shut. */
        fun untilOpen(traded: Long, now: Long): Long? {
            // Futures and currencies are open around the clock, except at weekends.
            // Their answer does not say when the weekend ends.
            if (close <= open || close - open > 16 * 3600) return null
            if (now in open..close + QUIET || now - traded < QUIET) return null
            if (now < open) return open - now
            // Any later day may have a session, at the same local time.
            val first = Instant.ofEpochSecond(open).atZone(zone(zone))
            val today = Instant.ofEpochSecond(now).atZone(first.zone).toLocalDate()
            val opens = (0L..1L).map { first.with(today.plusDays(it)).toEpochSecond() }
            if (now - opens[0] in 0..QUIET) return null
            return opens.first { it > now } - now
        }
    }

    companion object {
        const val TAIL = 9
        const val CLOSED = 300L
        private const val HOUR = 3600L
        private const val DAY = 86_400L
        private const val GAP = 300L
        private const val LATE = 120L
        private const val QUIET = 1800L

        fun zone(name: String): ZoneId = runCatching { ZoneId.of(name) }.getOrDefault(ZoneOffset.UTC)
    }
}
