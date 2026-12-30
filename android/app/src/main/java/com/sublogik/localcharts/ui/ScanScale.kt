package com.sublogik.localcharts.ui

import java.math.BigDecimal
import java.math.RoundingMode
import kotlin.math.abs

/** A linear slider over observed values and any bounds already typed into the form. */
internal class ScanScale(samples: List<Double>, percent: Boolean, lower: Double?, upper: Double?) {
    val low: Double
    val high: Double
    private val start: BigDecimal
    private val span: BigDecimal
    private val step: BigDecimal

    init {
        var first = Double.POSITIVE_INFINITY
        var last = Double.NEGATIVE_INFINITY
        fun include(value: Double?) {
            if (value == null || !value.isFinite()) return
            first = minOf(first, value)
            last = maxOf(last, value)
        }
        samples.forEach(::include)
        if (!first.isFinite()) {
            first = if (percent) -10.0 else 0.0
            last = if (percent) 10.0 else 100.0
        }
        include(lower)
        include(upper)
        if (first == last) {
            val radius = if (first == 0.0) 1.0 else maxOf(abs(first) * .05, Math.ulp(first) * 10)
            first = (first - radius).coerceAtLeast(-Double.MAX_VALUE)
            last = (last + radius).coerceAtMost(Double.MAX_VALUE)
        }

        // A 1, 2 or 5 times a power of ten gives 10–25 major intervals. Each
        // edge grows by less than one interval, including across negative values.
        val min = BigDecimal.valueOf(first)
        val max = BigDecimal.valueOf(last)
        val width = max - min
        val unit = BigDecimal.ONE.scaleByPowerOfTen(width.precision() - width.scale() - 2)
        val major = unit * when (width.divideToIntegralValue(unit).toInt()) {
            in 10..19 -> BigDecimal.ONE
            in 20..49 -> BigDecimal.valueOf(2L)
            else -> BigDecimal.valueOf(5L)
        }
        low = (min.divide(major, 0, RoundingMode.FLOOR) * major).toDouble().coerceAtLeast(-Double.MAX_VALUE)
        high = (max.divide(major, 0, RoundingMode.CEILING) * major).toDouble().coerceAtMost(Double.MAX_VALUE)
        start = BigDecimal.valueOf(low)
        span = BigDecimal.valueOf(high) - start
        step = major.divide(if (percent) BigDecimal.valueOf(20L) else BigDecimal.TEN)
    }

    fun fraction(value: Double): Float {
        if (value.isNaN() || value <= low) return 0f
        if (value >= high) return 1f
        val width = high - low
        return if (width.isFinite()) ((value - low) / width).toFloat()
        else ((value / 2 - low / 2) / (high / 2 - low / 2)).toFloat()
    }

    /** Snap only on input. Decimal stops such as 0.3 remain exact inclusive filter bounds. */
    fun value(fraction: Float): Double {
        if (fraction.isNaN() || fraction <= 0f) return low
        if (fraction >= 1f) return high
        val position = start + span * fraction.toBigDecimal()
        val snapped = position.divide(step, 0, RoundingMode.HALF_UP) * step
        return snapped.toDouble().coerceIn(low, high)
    }
}

/** Keep both counts when a boundary cuts through a bin. Its midpoint may
 * have a different sign from the values it represents, especially at zero. */
internal class ScanDistribution(scale: ScanScale, private val values: List<Double>, count: Int) {
    class Bin {
        var total = 0
        var selected = 0
        var sign = 0
    }
    val bins = Array(count) { Bin() }
    private val indices = IntArray(values.size) {
        val bin = (scale.fraction(values[it]) * count).toInt().coerceIn(0, count - 1)
        bins[bin].total++
        bin
    }
    val peak = bins.maxOf { it.total }.coerceAtLeast(1)

    fun select(low: Double?, high: Double?) {
        for (bin in bins) {
            bin.selected = 0
            bin.sign = 0
        }
        for (i in values.indices) {
            val n = values[i]
            if (low != null && n < low || high != null && n > high) continue
            val bin = bins[indices[i]]
            val direction = n.compareTo(0.0)
            if (bin.selected == 0) bin.sign = direction
            else if (direction != bin.sign) bin.sign = 0
            bin.selected++
        }
    }
}
