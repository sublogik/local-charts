package com.sublogik.localcharts.model

import kotlin.math.max
import kotlin.math.min

data class Candle(
    val time: Long, val open: Double, val high: Double,
    val low: Double, val close: Double, val volume: Double?
) {
    fun valid(): Boolean =
        time in -2208988800L..253402300799L && open.isFinite() && high.isFinite() &&
            low.isFinite() && close.isFinite() && low <= min(open, close) &&
            high >= max(open, close) && (volume == null || (volume.isFinite() && volume >= 0))
}

data class MarketEvent(val time: Long, val kind: Kind, val value: String) {
    enum class Kind { DIVIDEND, SPLIT, EARNINGS }
}

/** Sorted snapshots are immutable after publication. Time is Unix seconds. */
data class History(
    val series: Series, val bars: List<Candle>, val asOf: Long,
    val currency: String = "", val venue: String = "", val zone: String = "UTC",
    val events: List<MarketEvent> = emptyList(),
    /** Places the prices are written with, where the feed or the market says it. */
    val decimals: Int? = null,
    /** Session and identity from this answer only. Never inferred from a ticker or a saved preview. */
    val tradingDay: TradingDay? = null,
    val name: String? = null,
    /** When the trading day of the newest candle opened, as the PC says it. */
    val dayStart: Long? = null
) {
    // A new timestamp freezes the completed bars once. Revisions of the
    // current candle share the same immutable prefix, never a previous tail.
    private class LiveBars(val prefix: List<Candle>, private val current: Candle) :
        AbstractList<Candle>(), RandomAccess {
        override val size = prefix.size + 1
        override fun get(index: Int) = if (index == prefix.size) current else prefix[index]
    }

    init {
        if (bars !is LiveBars) {
            require(bars.size in 1..MAX_BARS && bars.all(Candle::valid))
            require((1 until bars.size).all { bars[it - 1].time < bars[it].time })
        }
        require(events.size <= MAX_EVENTS)
    }

    fun tick(bar: Candle, now: Long): History {
        if (!bar.valid() || bar.time < bars.last().time || bar == bars.last()) return this
        val same = bar.time == bars.last().time
        val prefix = when {
            same && bars is LiveBars -> bars.prefix
            same -> bars.dropLast(1)
            bars.size == MAX_BARS -> bars.drop(1)
            else -> bars.toList()
        }
        return copy(bars = LiveBars(prefix, bar), asOf = now)
    }

    companion object {
        const val MAX_BARS = 30_000
        const val MAX_EVENTS = 1500

        internal fun sameClosedBars(left: List<Candle>, right: List<Candle>) =
            left is LiveBars && right is LiveBars && left.prefix === right.prefix

        fun normalize(input: Sequence<Candle>): List<Candle> {
            val byTime = sortedMapOf<Long, Candle>()
            for (bar in input) {
                if (bar.valid()) byTime[bar.time] = bar
            }
            return byTime.values.toList().takeLast(MAX_BARS)
        }
    }
}
