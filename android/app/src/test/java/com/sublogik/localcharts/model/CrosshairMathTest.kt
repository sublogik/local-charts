package com.sublogik.localcharts.model

import org.junit.Assert.*
import org.junit.Test
import kotlin.math.abs

class CrosshairMathTest {

    private fun sampleBars(count: Int = 60, intervalSec: Long = 3_600L): List<Candle> =
        List(count) { i ->
            val base = 100.0 + i * 0.5
            Candle(
                time = 1_700_000_000L + i * intervalSec,
                open = base,
                high = base + 2.0,
                low = base - 2.0,
                close = base + 0.5,
                volume = 1_000.0
            )
        }

    @Test
    fun freeYTracksExactPointerPriceAboveBelowAndBetweenCandles() {
        val bars = sampleBars()
        val vp = Viewport().apply { fit(bars) }
        val plotW = 1000f
        val plotH = 600f

        // Pick a candle near the middle of the viewport
        val targetIdx = 40
        val barX = (vp.x(targetIdx) * plotW).toFloat()
        val bar = bars[targetIdx]

        // Pointer well ABOVE the candle's high (near top of plot)
        val highPt = CrosshairMath.resolve(barX, 20f, plotW, plotH, vp, bars, 3_600L)!!
        assertFalse(highPt.isFuture)
        assertEquals(targetIdx, highPt.candleIndex)
        assertEquals(targetIdx.toDouble(), highPt.barIndex, 1e-6)
        assertEquals(bar.time, highPt.timeSec)
        assertTrue("Crosshair Y must NOT glue to bar.close when finger is above", highPt.price > bar.high)
        assertEquals(vp.priceAt(20.0 / plotH), highPt.price, 1e-9)

        // Pointer well BELOW the candle's low (near bottom of plot)
        val lowPt = CrosshairMath.resolve(barX, plotH - 20f, plotW, plotH, vp, bars, 3_600L)!!
        assertEquals(targetIdx, lowPt.candleIndex)
        assertTrue("Crosshair Y must NOT glue to bar.close when finger is below", lowPt.price < bar.low)
        assertEquals(vp.priceAt((plotH - 20.0) / plotH), lowPt.price, 1e-9)

        // Out-of-bounds Y clamps cleanly to [0, plotHeight]
        val clampedTop = CrosshairMath.resolve(barX, -50f, plotW, plotH, vp, bars, 3_600L)!!
        assertEquals(vp.priceAt(0.0), clampedTop.price, 1e-9)
        val clampedBottom = CrosshairMath.resolve(barX, plotH + 50f, plotW, plotH, vp, bars, 3_600L)!!
        assertEquals(vp.priceAt(1.0), clampedBottom.price, 1e-9)
    }

    @Test
    fun freeYRespectsLogarithmicAndInvertedScaleModes() {
        val bars = sampleBars()
        val plotW = 800f
        val plotH = 500f

        val logVp = Viewport().apply {
            mode = PriceScaleMode.LOGARITHMIC
            fit(bars)
        }
        assertTrue(logVp.logarithmic)
        val midLog = CrosshairMath.resolve(400f, plotH * 0.5f, plotW, plotH, logVp, bars, 3_600L)!!
        assertEquals(logVp.priceAt(0.5), midLog.price, 1e-9)
        // Geometric mean in log mode is strictly lower than arithmetic mean
        val arithMean = (logVp.top + logVp.bottom) * 0.5
        assertTrue(midLog.price < arithMean)

        val invVp = Viewport().apply {
            inverted = true
            fit(bars)
        }
        val topInv = CrosshairMath.resolve(400f, 50f, plotW, plotH, invVp, bars, 3_600L)!!
        val botInv = CrosshairMath.resolve(400f, plotH - 50f, plotW, plotH, invVp, bars, 3_600L)!!
        assertTrue("Inverted scale has lower prices at top", topInv.price < botInv.price)
    }

    @Test
    fun futureWhitespaceGlidesSmoothlyWithProjectedTimestamp() {
        val intervalSec = 3_600L
        val bars = sampleBars(count = 60, intervalSec = intervalSec)
        val vp = Viewport().apply {
            fit(bars)
            // Pan right to create generous future whitespace past the last candle
            pan(-0.25, 0.0)
            fit(bars)
        }
        val plotW = 1000f
        val plotH = 600f
        val lastBar = bars.last()
        val lastBarX = (vp.x(bars.lastIndex) * plotW).toFloat()
        assertTrue("Need visible future whitespace on right", lastBarX < plotW - 100f)

        // Move pointer into future whitespace to the right of the last bar
        val futureX = plotW - 40f
        val pt = CrosshairMath.resolve(futureX, 250f, plotW, plotH, vp, bars, intervalSec)!!
        assertTrue(pt.isFuture)
        assertEquals(-1, pt.candleIndex)
        assertTrue("Future barIndex must exceed lastIndex", pt.barIndex > bars.lastIndex + 0.5)
        assertTrue("Projected future timestamp must be after last bar", pt.timeSec > lastBar.time)

        val expectedSec = lastBar.time + ((pt.barIndex - bars.lastIndex) * intervalSec)
        assertTrue(abs(pt.timeSec - expectedSec) <= 1.0)
        assertEquals(pt.timeSec * 1000L, pt.timeMs)
    }

    @Test
    fun plusButtonLayoutHasGenerous48dpHitTargetOnBothRightAndLeftScales() {
        val dp = 3f
        val fontPx = 11f * dp
        val plotW = 900f
        val plotH = 1200f
        val axisW = 180f

        // Right-handed (price axis on right, originX = 0)
        val right = CrosshairMath.plusButtonLayout(
            cursorY = 500f,
            plotWidth = plotW,
            plotHeight = plotH,
            originX = 0f,
            scaleLeft = false,
            dp = dp,
            fontPx = fontPx
        )!!
        assertTrue("Visual button sits immediately left of right axis divider", right.visualPlot.right <= plotW)
        assertTrue("Visual button is near right edge of plot", right.visualPlot.left > plotW - 40f * dp)
        assertTrue("Hit width must be at least 48dp", right.hitView.width >= 48f * dp - 0.1f)
        assertTrue("Hit height must be at least 48dp", right.hitView.height >= 48f * dp - 0.1f)
        assertTrue(right.hitView.contains(right.visualPlot.centerX, right.visualPlot.centerY))
        // Tapping far in plot center must NOT hit [+]
        assertFalse(right.hitView.contains(plotW * 0.5f, 500f))

        // Left-handed (price axis on left, originX = axisW)
        val left = CrosshairMath.plusButtonLayout(
            cursorY = 500f,
            plotWidth = plotW,
            plotHeight = plotH,
            originX = axisW,
            scaleLeft = true,
            dp = dp,
            fontPx = fontPx
        )!!
        assertTrue("Visual button sits immediately right of left axis divider", left.visualPlot.left >= 0f)
        assertTrue("Visual button is near left edge of plot", left.visualPlot.right < 40f * dp)
        assertTrue("Hit width must be at least 48dp", left.hitView.width >= 48f * dp - 0.1f)
        assertTrue("Hit height must be at least 48dp", left.hitView.height >= 48f * dp - 0.1f)
        // Hit rect must be offset by originX (priceAxis) into full View coordinates!
        val expectedViewCenterX = axisW + left.visualPlot.centerX
        assertEquals(expectedViewCenterX, left.hitView.centerX, 0.01f)
        assertTrue(left.hitView.contains(expectedViewCenterX, left.visualPlot.centerY))
        assertFalse("Plot-local X without origin offset must miss left-handed hit rect", left.hitView.contains(5f, 500f))

        // Off-screen cursor Y returns null
        assertNull(CrosshairMath.plusButtonLayout(-10f, plotW, plotH, 0f, false, dp, fontPx))
        assertNull(CrosshairMath.plusButtonLayout(plotH + 10f, plotW, plotH, 0f, false, dp, fontPx))

        // Non-finite dimensions or coordinates must fail closed without NaN/Inf geometry
        val bars = sampleBars()
        val vp = Viewport().apply { fit(bars) }
        assertNull(CrosshairMath.resolve(100f, 100f, Float.NaN, plotH, vp, bars, 3_600L))
        assertNull(CrosshairMath.resolve(100f, 100f, Float.POSITIVE_INFINITY, plotH, vp, bars, 3_600L))
        assertNull(CrosshairMath.resolve(100f, 100f, plotW, Float.NaN, vp, bars, 3_600L))
        assertNull(CrosshairMath.resolve(Float.NaN, 100f, plotW, plotH, vp, bars, 3_600L))
        assertNull(CrosshairMath.resolve(100f, Float.POSITIVE_INFINITY, plotW, plotH, vp, bars, 3_600L))
        assertNull(CrosshairMath.plusButtonLayout(200f, Float.NaN, plotH, 0f, false, dp, fontPx))
        assertNull(CrosshairMath.plusButtonLayout(200f, plotW, Float.POSITIVE_INFINITY, 0f, false, dp, fontPx))
        assertNull(CrosshairMath.plusButtonLayout(200f, plotW, plotH, Float.NaN, false, dp, fontPx))
        assertNull(CrosshairMath.plusButtonLayout(200f, plotW, plotH, 0f, false, Float.NaN, fontPx))
    }
}
