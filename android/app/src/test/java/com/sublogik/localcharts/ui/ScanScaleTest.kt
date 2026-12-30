package com.sublogik.localcharts.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ScanScaleTest {
    @Test fun directionAndSelectedCountUseActualMembersAtAnInclusiveLimit() {
        val scale = ScanScale(listOf(0.0), true, null, null)
        val distribution = ScanDistribution(scale, listOf(-.01, 0.0, .01, .02), 14)
        distribution.select(0.0, 0.0)
        val flat = distribution.bins.single { it.selected == 1 }
        assertEquals(0, flat.sign)
        assertEquals(3, flat.total)
        distribution.select(.01, .02)
        assertEquals(2, flat.selected)
        assertEquals(1, flat.sign)
        distribution.select(null, null)
        assertEquals(4, distribution.bins.sumOf { it.selected })
        assertEquals(-1, distribution.bins.single { it.selected == 1 }.sign)
        assertEquals(0, flat.sign)
    }

    @Test fun emptyRangesHaveUsefulDefaultsAndDecimalStops() {
        val price = ScanScale(emptyList(), false, null, null)
        assertEquals(0.0, price.low, 0.0)
        assertEquals(100.0, price.high, 0.0)
        assertEquals(31.0, price.value(.306f), 0.0)

        val change = ScanScale(listOf(Double.NaN, Double.POSITIVE_INFINITY), true, null, null)
        assertEquals(-10.0, change.low, 0.0)
        assertEquals(10.0, change.high, 0.0)
        assertEquals(0f, change.fraction(-11.0), 0f)
        assertEquals(1f, change.fraction(12.0), 0f)
        assertEquals(-0.3, change.value(.485f), 0.0)
        assertEquals(0.3, change.value(.515f), 0.0)
    }

    @Test fun theScaleHugsTheSamplesAndIncludesTypedLimits() {
        val prices = ScanScale(listOf(109.7, 101.2), false, null, null)
        assertEquals(101.0, prices.low, 0.0)
        assertEquals(110.0, prices.high, 0.0)
        val extended = ScanScale(listOf(-3.12, 9.71), false, -12.35, 40.24)
        assertEquals(-15.0, extended.low, 0.0)
        assertEquals(45.0, extended.high, 0.0)
        assertEquals(.25f, extended.fraction(0.0), 0f)
        val waiting = ScanScale(emptyList(), true, -50.0, 35.0)
        assertTrue(waiting.low <= -50.0 && waiting.high >= 35.0)
    }

    @Test fun tinyPricesAndEntirelyNegativeChangesKeepTheirResolution() {
        val tiny = ScanScale(listOf(.000012, .000017), false, null, null)
        assertEquals(.0000145, tiny.value(.5f), 0.0)
        val losses = ScanScale(listOf(-8.4, -2.8), true, null, null)
        assertTrue(losses.low <= -8.4 && losses.high >= -2.8 && losses.high < 0.0)
        assertEquals(-5.5, losses.value(losses.fraction(-5.5)), 0.0)
    }

    @Test fun constantAndExtremeInputsGiveFiniteOrderedBoundsAndStops() {
        for (samples in listOf(
            listOf(0.0), listOf(-25.0, -25.0), listOf(Double.MIN_VALUE),
            listOf(Double.MAX_VALUE), listOf(-Double.MAX_VALUE, Double.MAX_VALUE)
        )) {
            val scale = ScanScale(samples, false, null, null)
            assertTrue(scale.low.isFinite() && scale.high.isFinite() && scale.low < scale.high)
            assertTrue(samples.all { it in scale.low..scale.high })
            assertEquals(scale.low, scale.value(-1f), 0.0)
            assertEquals(scale.high, scale.value(2f), 0.0)
            var previous = scale.low
            for (i in 0..100) {
                val current = scale.value(i / 100f)
                assertTrue(current.isFinite() && current >= previous && current <= scale.high)
                assertTrue(scale.fraction(current) in scale.fraction(previous)..1f)
                previous = current
            }
        }
    }
}
