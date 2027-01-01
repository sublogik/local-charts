package com.sublogik.localcharts.model

import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min

enum class PriceScaleMode { REGULAR, PERCENT, INDEXED_100, LOGARITHMIC }

/** Coordinates use the distance in bars back from the newest candle.
 * Resizing keeps the focus point fixed. Auto pans horizontally until the axis is adjusted.
 */
class Viewport {
    companion object { const val MAX_SPAN = 2500 }
    var mode = PriceScaleMode.REGULAR
    var inverted = false
    var scalePriceOnly = true
    var referencePrice = Double.NaN
        private set
    var logarithmic = false
        private set
    val effectiveMode get() = when (mode) {
        PriceScaleMode.LOGARITHMIC -> if (logarithmic) mode else PriceScaleMode.REGULAR
        PriceScaleMode.PERCENT, PriceScaleMode.INDEXED_100 ->
            if (referencePrice.isFinite() && referencePrice != 0.0) mode else PriceScaleMode.REGULAR
        else -> mode
    }
    val away get() = back > .5 || back < -8.0

    var span = 72.0
        private set
    var back = -4.0
        private set
    var auto = true
        private set
    var bottom = 0.0
        private set
    var top = 1.0
        private set
    var start = 0
        private set
    var end = -1
        private set
    var peakVolume = 0.0
        private set
    private var size = 0
    private var newest: Long? = null
    val range: Double get() = top - bottom
    private val left: Double get() = size - 1.0 - back - span

    fun reset() {
        resetTime()
        auto = true
        size = 0
        newest = null
        end = -1
    }

    fun setAuto(enabled: Boolean) { auto = enabled }

    fun zoomTimeAxis(scale: Double) = zoom(scale, 1.0)

    fun resetTime() {
        span = 72.0
        back = -4.0
    }

    fun doubleTapPlot() {
        if (away) back = -4.0 else resetTime()
        auto = true
    }

    fun fit(bars: List<Candle>, studies: Studies? = null, legendFraction: Double = 0.0) {
        if (bars.isEmpty()) {
            size = 0
            newest = null
            end = -1
            referencePrice = Double.NaN
            logarithmic = false
            return
        }
        // Prepending history doesn't move the right edge. Only count bars newer
        // than the previous latest candle while browsing away from the live edge.
        val time = newest
        if (time != null && time < bars.last().time && back > 0.5) {
            val index = bars.binarySearchBy(time) { it.time }
            if (index >= 0) back += bars.lastIndex - index
        }
        newest = bars.last().time
        size = bars.size
        clamp()
        start = floor(left).toInt().coerceIn(0, size - 1)
        end = ceil(left + span).toInt().coerceIn(start, size - 1)
        referencePrice = bars[start].close
        var lo = bars[start].low
        var hi = bars[start].high
        peakVolume = 0.0
        for (i in start..end) {
            val bar = bars[i]
            lo = min(lo, bar.low)
            hi = max(hi, bar.high)
            if (!scalePriceOnly && studies != null) {
                val ema = if (i < studies.ema.size) studies.ema[i] else Double.NaN
                val sma = if (i < studies.sma.size) studies.sma[i] else Double.NaN
                if (ema.isFinite()) { lo = min(lo, ema); hi = max(hi, ema) }
                if (sma.isFinite()) { lo = min(lo, sma); hi = max(hi, sma) }
            }
            peakVolume = max(peakVolume, bar.volume ?: 0.0)
        }
        logarithmic = mode == PriceScaleMode.LOGARITHMIC && lo > 0
        if (logarithmic && bottom <= 0) auto = true
        if (auto) {
            val low = project(lo)
            val high = project(hi)
            val pad = if (high > low) (high - low) * .08 else if (logarithmic) .01 else max(abs(hi) * .01, 1e-8)
            // Keep the candle range clear of the visible legend. Use the same
            // projection as gestures and leave a manually set scale untouched.
            val fraction = legendFraction.coerceIn(0.0, .4)
            val headroom = max(pad, (high - low + pad) * fraction / (1 - fraction))
            bottom = unproject(low - if (inverted) headroom else pad)
            top = unproject(high + if (inverted) pad else headroom)
            if (logarithmic && (bottom <= 0 || !top.isFinite() || top <= bottom)) {
                logarithmic = false
                bottom = lo
                top = hi
            }
        }
        mappedTop = project(top)
        mappedRange = mappedTop - project(bottom)
    }

    fun zoom(scale: Double, focus: Double) {
        if (size == 0 || !scale.isFinite() || scale <= 0.0 || !focus.isFinite()) return
        val old = span
        span = (span / scale).coerceIn(10.0, maxSpan())
        back += (old - span) * (1 - focus.coerceIn(0.0, 1.0))
        clamp()
    }

    fun scalePrice(scale: Double, focus: Double) {
        if (size == 0 || !scale.isFinite() || scale <= 0.0 || !focus.isFinite()) return
        val at = orient(focus.coerceIn(0.0, 1.0))
        setManual(mappedTop + mappedRange * (scale - 1) * at, mappedRange * scale)
    }

    fun pan(dx: Double, dy: Double) {
        if (size == 0 || !dx.isFinite() || !dy.isFinite()) return
        back += dx * span
        if (!auto) {
            val change = (if (inverted) -dy else dy) * mappedRange
            setManual(mappedTop + change, mappedRange)
        }
        clamp()
    }

    fun x(index: Int) = (index - left) / span
    fun x(index: Double) = (index - left) / span
    fun indexAt(fraction: Double): Int =
        if (end < 0) -1 else floor(left + fraction * span + .5).toInt().coerceIn(start, end)
    fun indexAtExact(fraction: Double): Double = left + fraction * span
    // Store real prices across mode changes. Pan, stretch and padding operate
    // in projected space. Percent and indexed affect labels only.
    private var mappedTop = 1.0
    private var mappedRange = 1.0
    private fun project(price: Double) = if (logarithmic) ln(price) else price
    private fun unproject(value: Double) = if (logarithmic) exp(value) else value
    private fun orient(y: Double) = if (inverted) 1.0 - y else y

    private fun setManual(high: Double, span: Double) {
        if (span !in 1e-12..1e24) return
        val upper = unproject(high)
        val lower = unproject(high - span)
        if (!upper.isFinite() || !lower.isFinite() || lower >= upper || logarithmic && lower <= 0) return
        top = upper
        bottom = lower
        mappedTop = high
        mappedRange = span
        auto = false
    }

    fun y(price: Double) = orient((mappedTop - project(price)) / mappedRange)
    fun priceAt(fraction: Double) = unproject(mappedTop - orient(fraction) * mappedRange)

    fun axisValue(price: Double): Double = when (effectiveMode) {
        PriceScaleMode.PERCENT -> (price - referencePrice) / abs(referencePrice) * 100
        PriceScaleMode.INDEXED_100 -> 100 + (price - referencePrice) / abs(referencePrice) * 100
        else -> price
    }

    fun axisPrice(value: Double): Double = when (effectiveMode) {
        PriceScaleMode.PERCENT -> referencePrice + value / 100 * abs(referencePrice)
        PriceScaleMode.INDEXED_100 -> referencePrice + (value - 100) / 100 * abs(referencePrice)
        else -> value
    }

    private fun maxSpan() = max(10.0, min(size * 1.2, MAX_SPAN.toDouble()))
    private fun clamp() {
        span = span.coerceIn(10.0, maxSpan())
        back = back.coerceIn(-span * .65, max(-span * .65, size - 1 - span * .35))
    }
}
