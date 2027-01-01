package com.sublogik.localcharts.model

import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToLong

/**
 * Pure geometry and coordinate helpers for the free-roaming 2D crosshair and its
 * price-axis `[+]` quick-action button. Kept framework-free so every edge case
 * (historical snap, future whitespace glide, log/inverted/percent scales, right-
 * and left-handed axis layouts) is unit-tested directly on the JVM.
 */
internal object CrosshairMath {

    data class Point2D(
        /** Snapped candle index in `0..bars.lastIndex`, or `-1` when hovering in future whitespace. */
        val candleIndex: Int,
        /** Continuous bar index used to position the vertical crosshair line (integer over candles, fractional in future space). */
        val barIndex: Double,
        /** Exact free-Y price at the pointer's vertical coordinate. */
        val price: Double,
        /** Epoch seconds for the time-axis pill (exact candle timestamp or projected future timestamp). */
        val timeSec: Long,
        /** True when `barIndex` is past the newest candle in future whitespace. */
        val isFuture: Boolean
    ) {
        val timeMs: Long get() = timeSec * 1000L
    }

    data class RectBox(val left: Float, val top: Float, val right: Float, val bottom: Float) {
        val width: Float get() = right - left
        val height: Float get() = bottom - top
        val centerX: Float get() = (left + right) * 0.5f
        val centerY: Float get() = (top + bottom) * 0.5f
        fun contains(x: Float, y: Float): Boolean = x in left..right && y in top..bottom
    }

    data class PlusButtonLayout(
        /** Visual rounded button rect in plot-translated coordinates (`0..plotWidth`). */
        val visualPlot: RectBox,
        /** Generous ≥48dp touch hit rect in full view coordinates (`0..viewWidth`). */
        val hitView: RectBox
    )

    /**
     * Resolves a pointer coordinate `(plotX, plotY)` in plot pixels (`0..plotWidth`, `0..plotHeight`)
     * into a 2D crosshair location:
     * - Y always tracks the exact free price (`viewport.priceAt`), clamped to `[0, plotHeight]`.
     * - X snaps cleanly to the nearest candle while over historical candles (`<= lastIndex + 0.5`)
     *   and glides smoothly into future whitespace past the last candle with projected timestamps.
     */
    fun resolve(
        plotX: Float,
        plotY: Float,
        plotWidth: Float,
        plotHeight: Float,
        viewport: Viewport,
        bars: List<Candle>,
        intervalSeconds: Long
    ): Point2D? {
        if (bars.isEmpty() || !plotWidth.isFinite() || !plotHeight.isFinite() ||
            plotWidth <= 0f || plotHeight <= 0f || !plotX.isFinite() || !plotY.isFinite() ||
            viewport.end < 0) return null
        val clampedX = plotX.coerceIn(0f, plotWidth)
        val clampedY = plotY.coerceIn(0f, plotHeight)
        val price = viewport.priceAt(clampedY.toDouble() / plotHeight.toDouble())
        if (!price.isFinite()) return null

        val exactIndex = viewport.indexAtExact(clampedX.toDouble() / plotWidth.toDouble())
        if (!exactIndex.isFinite()) return null

        val lastIdx = bars.lastIndex
        val stepSec = intervalSeconds.coerceAtLeast(1L).toDouble()
        return if (exactIndex <= lastIdx + 0.5) {
            val snapped = floor(exactIndex + 0.5).toInt().coerceIn(viewport.start, viewport.end)
            Point2D(
                candleIndex = snapped,
                barIndex = snapped.toDouble(),
                price = price,
                timeSec = bars[snapped].time,
                isFuture = false
            )
        } else {
            val maxVisibleIndex = viewport.indexAtExact(1.0)
            val futureIndex = exactIndex.coerceIn(lastIdx + 0.5, max(lastIdx + 0.5, maxVisibleIndex))
            val projectedSec = (bars[lastIdx].time + (futureIndex - lastIdx) * stepSec).roundToLong()
            Point2D(
                candleIndex = -1,
                barIndex = futureIndex,
                price = price,
                timeSec = projectedSec,
                isFuture = true
            )
        }
    }

    /**
     * Computes both the visual plot-space rect and the ≥48dp view-space hit rect for the
     * TradingView-style `[+]` quick-action button right beside the crosshair price pill.
     *
     * - When `scaleLeft == false` (price axis on right, `origin = 0f`), `[+]` sits immediately
     *   to the left of the price-axis divider (`plotWidth`).
     * - When `scaleLeft == true` (price axis on left, `origin = priceAxis`), `[+]` sits immediately
     *   to the right of the price-axis divider (`0f` in plot coordinates).
     */
    fun plusButtonLayout(
        cursorY: Float,
        plotWidth: Float,
        plotHeight: Float,
        originX: Float,
        scaleLeft: Boolean,
        dp: Float,
        fontPx: Float
    ): PlusButtonLayout? {
        if (!cursorY.isFinite() || !plotWidth.isFinite() || !plotHeight.isFinite() ||
            !originX.isFinite() || !dp.isFinite() || !fontPx.isFinite() ||
            plotWidth <= 0f || plotHeight <= 0f || dp <= 0f || fontPx <= 0f ||
            cursorY !in 0f..plotHeight) return null
        val pillHalf = min(plotHeight * 0.5f, fontPx * 0.84f)
        val centerY = cursorY.coerceIn(pillHalf, max(pillHalf, plotHeight - pillHalf))
        val btnSize = max(24f * dp, pillHalf * 2f)
        val halfBtn = btnSize * 0.5f
        val gap = 4f * dp
        val visualTop = (centerY - halfBtn).coerceIn(0f, max(0f, plotHeight - btnSize))
        val visualBottom = min(plotHeight, visualTop + btnSize)
        val visualLeft = if (scaleLeft) {
            gap
        } else {
            max(0f, plotWidth - gap - btnSize)
        }
        val visualRight = min(plotWidth, visualLeft + btnSize)
        val visual = RectBox(visualLeft, visualTop, visualRight, visualBottom)

        // Generous 48dp × 48dp touch target centered on the visual button in view coordinates.
        val hitHalf = 24f * dp
        val viewCenterX = originX + visual.centerX
        val viewCenterY = visual.centerY
        val hit = RectBox(
            left = viewCenterX - hitHalf,
            top = viewCenterY - hitHalf,
            right = viewCenterX + hitHalf,
            bottom = viewCenterY + hitHalf
        )
        return PlusButtonLayout(visualPlot = visual, hitView = hit)
    }
}
