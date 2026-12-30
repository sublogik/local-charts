package com.sublogik.localcharts.model

import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.log10
import kotlin.math.pow

data class ChartOptions(
    val candles: Boolean = true, val volume: Boolean = true, val grid: Boolean = true,
    val events: Boolean = true, val ema: Int? = null, val sma: Int? = null,
    val mode: PriceScaleMode = PriceScaleMode.REGULAR, val inverted: Boolean = false,
    val scalePriceOnly: Boolean = true, val countdown: Boolean = false
) {
    init {
        require(ema == null || ema in 1..2000)
        require(sma == null || sma in 1..2000)
    }
}

/** Values are computed when data or study parameters change, never during a gesture. */
class Studies {
    private var previous: List<Candle> = emptyList()
    private var emaPeriod: Int? = null
    private var smaPeriod: Int? = null
    var ema = DoubleArray(0)
        private set
    var sma = DoubleArray(0)
        private set
    private var sumBeforeLast = 0.0

    fun update(bars: List<Candle>, options: ChartOptions) {
        if (emaPeriod == options.ema && smaPeriod == options.sma) {
            if (bars === previous) return
            if (History.sameClosedBars(bars, previous)) {
                val i = bars.lastIndex
                options.ema?.let { ema[i] = exponential(bars, i, it) }
                options.sma?.let { if (i >= it - 1) sma[i] = (sumBeforeLast + bars.last().close) / it }
                previous = bars
                return
            }
        }
        previous = bars
        emaPeriod = options.ema
        smaPeriod = options.sma
        ema = DoubleArray(if (options.ema != null) bars.size else 0)
        sma = DoubleArray(if (options.sma != null) bars.size else 0)
        options.ema?.let { period ->
            for (i in bars.indices) ema[i] = exponential(bars, i, period)
        }
        options.sma?.let { period ->
            var sum = 0.0
            for (i in bars.indices) {
                if (i >= period) sum -= bars[i - period].close
                sumBeforeLast = sum
                sum += bars[i].close
                sma[i] = if (i >= period - 1) sum / period else Double.NaN
            }
        }
    }

    private fun exponential(bars: List<Candle>, i: Int, period: Int): Double =
        if (i == 0) bars[i].close else ema[i - 1] + (bars[i].close - ema[i - 1]) * (2.0 / (period + 1))
}

object Scale {
    fun step(range: Double, targetCount: Int): Double {
        if (!range.isFinite() || range <= 0) return 1.0
        val raw = range / targetCount.coerceAtLeast(2)
        val size = 10.0.pow(floor(log10(raw)))
        return size * when {
            raw <= size -> 1.0
            raw <= 2 * size -> 2.0
            raw <= 5 * size -> 5.0
            else -> 10.0
        }
    }

    fun digits(value: Double, step: Double): Int {
        val baseline = when {
            value == 0.0 -> 2
            abs(value) >= 100_000.0 -> 1
            abs(value) >= 1.0 -> 2
            else -> (3 - floor(log10(abs(value))).toInt()).coerceIn(3, 10)
        }
        return maxOf(baseline, ceil(-log10(step)).toInt()).coerceIn(0, 12)
    }

    /** Place a corporate event on the session bar. On weekly and monthly bars
     * there may be no candle starting on the exact distribution date. */
    fun nearestBar(bars: List<Candle>, time: Long, interval: Interval): Int? {
        if (bars.isEmpty()) return null
        val found = bars.binarySearchBy(time) { it.time }
        if (found >= 0) return found
        val next = -found - 1
        val prior = next - 1
        if (interval >= Interval.WEEK) {
            val gap = if (interval == Interval.WEEK) 7L else 31L
            if (prior >= 0 && time - bars[prior].time < gap * 86_400) return prior
        }
        val i = when {
            next == bars.size -> prior
            prior < 0 -> next
            time - bars[prior].time <= bars[next].time - time -> prior
            else -> next
        }
        return i.takeIf { abs(bars[it].time - time) <= 12 * 3600L }
    }
}
