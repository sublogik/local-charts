package com.sublogik.localcharts.ui

import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.link.NewCharts
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.MarketDay
import com.sublogik.localcharts.model.Series
import java.math.BigDecimal

internal data class ScanFilter(
    val minPrice: Double? = null, val maxPrice: Double? = null,
    val minChange: Double? = null, val maxChange: Double? = null
) {
    val count = listOfNotNull(minPrice, maxPrice, minChange, maxChange).size
    val valid = range(minPrice, maxPrice) && range(minChange, maxChange)
    private fun range(low: Double?, high: Double?) =
        low?.isFinite() != false && high?.isFinite() != false && (low == null || high == null || low <= high)

    fun needsChange() = minChange != null || maxChange != null

    fun matches(last: Double, percent: ScanChange?): Boolean {
        if (minPrice != null && last < minPrice || maxPrice != null && last > maxPrice) return false
        if (percent == null) return !needsChange()
        return (minChange == null || percent >= minChange) && (maxChange == null || percent <= maxChange)
    }
}

/** Keep the decimal move as a fraction. Dividing first can turn 10.00 → 10.10
 * into less than 1%, losing both an inclusive match and a tie with 100 → 101. */
internal class ScanChange(day: MarketDay) {
    private val move: BigDecimal
    private val base: BigDecimal

    init {
        val prior = BigDecimal.valueOf(requireNotNull(day.previous))
        move = (BigDecimal.valueOf(day.last) - prior).movePointRight(2)
        base = prior.abs()
    }

    operator fun compareTo(limit: Double) = move.compareTo(BigDecimal.valueOf(limit) * base)
    operator fun compareTo(other: ScanChange) = (move * other.base).compareTo(other.move * base)
    fun sample() = move.divide(base, java.math.MathContext.DECIMAL128).toDouble()
}

internal enum class ScanSort { SYMBOL, LAST, CHANGE }

/** Main-thread queue retained by the workspace. Each listing gets one answer per run.
 * Only the Activity leases the current batch and schedules timeouts against [batchId]. */
internal class WatchScan {
    var batchId = 0L
        private set
    var total = 0
        private set
    var checked = 0
        private set
    var liveCount = 0
        private set
    var delayedCount = 0
        private set
    var maxDelayMinutes = 0
        private set
    var priorSessionCount = 0
        private set
    private var unavailable = 0
    private var missingChange = 0
    val skipped get() = unavailable + if (filter.needsChange()) missingChange else 0
    val running get() = pending.isNotEmpty()

    private var filter = ScanFilter()
    private val waiting = ArrayDeque<Instrument>()
    private val pending = linkedSetOf<Series>()

    private class Match(val state: QuoteState, val last: Double, val change: ScanChange?) {
        val item = state.series.instrument
    }
    private val observed = mutableListOf<Match>()
    val prices get() = observed.map { it.last }
    val moves get() = observed.mapNotNull { it.change?.sample() }
    val currency get() = observed.map { it.state.history?.currency }.distinct().singleOrNull()

    /** Changing the range never starts new requests or discards the rest of the snapshot. */
    fun refine(criteria: ScanFilter) {
        if (criteria == filter || !criteria.valid) return
        filter = criteria
        matches.clear()
        observed.filterTo(matches) { criteria.matches(it.last, it.change) }
        sorted = null
    }
    private val matches = mutableListOf<Match>()
    private var sorted: List<QuoteState>? = null
    private var column = ScanSort.SYMBOL
    private var reverse = false

    fun run(items: List<Instrument>, filter: ScanFilter) {
        clear()
        if (!filter.valid) return
        this.filter = filter
        val seen = hashSetOf<String>()
        for (item in items) {
            if (!seen.add(item.key)) continue
            total++
            if (item.charted) waiting.addLast(item) else {
                checked++
                unavailable++
            }
        }
        fill()
    }

    fun stop() {
        batchId++
        waiting.clear()
        pending.clear()
    }

    fun clear() {
        stop()
        total = 0
        checked = 0
        liveCount = 0
        delayedCount = 0
        maxDelayMinutes = 0
        priorSessionCount = 0
        unavailable = 0
        missingChange = 0
        observed.clear()
        matches.clear()
        sorted = null
    }

    fun sources(): List<Series> = pending.toList()

    /** Allow a full row refill even if a previous page spent all the PC's
     * credits. This does not consume or bypass the allowance held for charts. */
    fun deadlineMillis(): Long {
        val linked = pending.count { it.instrument.linked }
        val refill = if (linked == 0) 0L else (NewCharts.KEEP + linked) * 60_000L / NewCharts.PER_MINUTE
        return 18_000L + refill
    }

    private fun fill() {
        while (pending.size < 8 && waiting.isNotEmpty()) pending.add(waiting.removeFirst().intraday())
    }

    private fun advance() {
        batchId++
        fill()
    }

    fun timeout() {
        if (!running) return
        checked += pending.size
        unavailable += pending.size
        pending.clear()
        advance()
    }

    /** A loading or saved snapshot is provisional. PC previews can show the last
     * saved candle while waiting for their turn, even with a connection in progress. */
    fun accept(state: QuoteState): Boolean {
        if (state.series !in pending) return false
        if (state.problem == null) {
            when (state.status) {
                QuoteState.Status.LOADING, QuoteState.Status.SAVED, QuoteState.Status.REFRESHING -> return false
                else -> Unit
            }
            when (state.note?.say) {
                Say.CONNECTING, Say.UPDATING, Say.LAST -> return false
                else -> Unit
            }
        }
        pending.remove(state.series)
        checked++
        // day() also supports explicitly dated quiet PC rows. Scans only use
        // live or delayed answers, retaining the session date when it was earlier.
        val history = state.previewHistory()
        val day = if (history != null) state.day() else null
        val change = if (day?.percent != null) ScanChange(day) else null
        if (history == null || day == null) {
            unavailable++
        } else {
            if (state.status == QuoteState.Status.STREAMING) liveCount++ else {
                delayedCount++
                val delay = state.note?.takeIf { it.say == Say.DELAYED }?.minutes ?: 0
                if (delay > maxDelayMinutes) maxDelayMinutes = delay
            }
            if (day.earlier) priorSessionCount++
            if (change == null) missingChange++
            val kept = state.copy(history = snapshot(history, day))
            val observation = Match(kept, day.last, change)
            observed.add(observation)
            if (filter.matches(day.last, change)) {
                matches.add(observation)
                sorted = null
            }
        }
        if (pending.isEmpty()) advance()
        return true
    }

    fun results(sort: ScanSort, descending: Boolean): List<QuoteState> {
        if (column == sort && reverse == descending) sorted?.let { return it }
        column = sort
        reverse = descending
        matches.sortWith { a, b ->
            val bySymbol = a.item.ticker.compareTo(b.item.ticker, ignoreCase = true)
            val primary = when (sort) {
                ScanSort.SYMBOL -> bySymbol
                ScanSort.LAST -> a.last.compareTo(b.last)
                ScanSort.CHANGE -> when {
                    a.change == null && b.change == null -> 0
                    a.change == null -> return@sortWith 1
                    b.change == null -> return@sortWith -1
                    else -> a.change.compareTo(b.change)
                }
            }
            when {
                primary != 0 -> if (descending) -primary else primary
                bySymbol != 0 -> bySymbol
                else -> a.item.key.compareTo(b.item.key)
            }
        }
        return matches.map { it.state }.also { sorted = it }
    }
}

/** MarketDay.bars is a view into the entire source history. Copy only points
 * needed by the small price trace. Never reconstruct a disallowed reference
 * (such as a close before a split) by dropping the event but keeping the bar. */
private fun snapshot(history: History, day: MarketDay): History {
    val bars = day.bars
    val buckets = 40
    val keep = ArrayList<Candle>(minOf(bars.size, 2 + 2 * buckets) + 1)
    if (day.previous != null) keep.add(history.bars[history.bars.lastIndex - bars.size])
    if (bars.size <= 2 + 2 * buckets) {
        keep.addAll(bars)
    } else {
        // Longer sessions keep their exact endpoints and each slice's high
        // and low closing prices in time order. No interpolated candles.
        keep.add(bars.first())
        for (part in 0 until buckets) {
            val start = 1 + (bars.size - 2) * part / buckets
            val end = 1 + (bars.size - 2) * (part + 1) / buckets
            var low = start
            var high = start
            for (i in start + 1 until end) {
                if (bars[i].close < bars[low].close) low = i
                if (bars[i].close > bars[high].close) high = i
            }
            keep.add(bars[minOf(low, high)])
            if (low != high) keep.add(bars[maxOf(low, high)])
        }
        keep.add(bars.last())
    }
    return history.copy(bars = keep, events = emptyList())
}
