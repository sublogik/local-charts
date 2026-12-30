package com.sublogik.localcharts.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.util.Locale

class ScanFiltersTest {
    private val comma = ScanFilterText(Locale.GERMANY)

    @Test fun signedPricesAndPercentagesUseTheLocaleOrAnUngroupedDot() {
        val bounds = comma.read(listOf(" −12,5 ", "+.5", "-,75", "+2.25")) { error("unexpected field $it") }
        assertEquals(ScanFilter(-12.5, 0.5, -0.75, 2.25), bounds)
        assertEquals("-12,5", comma.display(-12.5))
        assertEquals(
            ScanFilter(1.5, 2.0, null, null),
            comma.read(listOf("१,५", "२", "", "  ")) { error("unexpected field $it") }
        )
    }

    @Test fun anEmptyFormRemovesAllBoundsAndEqualEndpointsAreAllowed() {
        assertEquals("", comma.display(null))
        assertEquals(ScanFilter(), comma.read(listOf("", " ", "", "")) { error("unexpected field $it") })
        val exact = comma.read(listOf("0", "0", "-1,5", "-1.5")) { error("unexpected field $it") }
        assertEquals(ScanFilter(0.0, 0.0, -1.5, -1.5), exact)
    }

    @Test fun malformedBoundsAreNeverSilentlyRemovedOrRoundedToZero() {
        val bad = listOf(
            "-", ".", "++1", "1-2", "1,2.3", "1 000", "2%", "price 7", "4.2junk",
            "NaN", "Infinity", "1e3", "0x1p2", "9".repeat(400), "0." + "0".repeat(400) + "1"
        )
        for (value in bad) {
            var field = -1
            assertNull(value, comma.read(listOf("2", "", value, "")) { field = it })
            assertEquals(value, 2, field)
        }
        val dot = ScanFilterText(Locale.US)
        assertNull(dot.read(listOf("1,234", "", "", "")) { assertEquals(0, it) })
    }

    @Test fun aReversedRangePointsToItsOwnUpperBound() {
        var field = -1
        assertNull(comma.read(listOf("10", "9,9", "", "")) { field = it })
        assertEquals(1, field)
        assertNull(comma.read(listOf("", "", "-1", "-2")) { field = it })
        assertEquals(3, field)
    }

    @Test fun reopeningPreservesSmallAndLargeBoundsWithoutExponentOrGrouping() {
        val bounds = ScanFilter(-1.2e20, 1200.5, -0.0000001, Double.MIN_VALUE)
        val text = listOf(bounds.minPrice, bounds.maxPrice, bounds.minChange, bounds.maxChange).map(comma::display)
        assertEquals("1200,5", text[1])
        assertEquals("-0,0000001", text[2])
        assertEquals(bounds, comma.read(text) { error("unexpected field $it") })
    }
}
