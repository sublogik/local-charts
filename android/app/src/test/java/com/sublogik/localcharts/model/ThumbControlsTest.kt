package com.sublogik.localcharts.model

import org.junit.Assert.*
import org.junit.Test

class IntervalScrubTest {
    private val list = IntervalScrub.defaults
    @Test fun detentsWrapInBothDirectionsAndReturnToStart() {
        assertNull(IntervalScrub.preview(list, Interval.MINUTE, -28f, 0f))
        assertEquals(Interval.WEEK, IntervalScrub.preview(list, Interval.MINUTE, 29f, 0f))
        assertEquals(Interval.MINUTE, IntervalScrub.preview(list, Interval.WEEK, 0f, -29f))
        assertEquals(Interval.FIFTEEN, IntervalScrub.preview(list, Interval.MINUTE, -57f, -5f))
        assertNull(IntervalScrub.preview(list, Interval.MINUTE, 0f, 90f))
    }
    @Test fun missingAndSingleFavoritesAndOffListIntervals() {
        assertNull(IntervalScrub.preview(emptyList(), Interval.DAY, 40f, 0f))
        assertEquals(Interval.DAY, IntervalScrub.preview(listOf(Interval.DAY), Interval.DAY, 40f, 0f))
        assertEquals(Interval.FIVE, IntervalScrub.preview(list, Interval.THREE, -40f, 0f))
        assertEquals(Interval.MINUTE, IntervalScrub.preview(list, Interval.THREE, 40f, 0f))
    }
}

class SymbolCarouselTest {
    private val a = Instrument("YAHOO", "A")
    private val b = Instrument("YAHOO", "B")
    private val c = Instrument("YAHOO", "C")
    @Test fun wrapOnlyWhenThereIsSomewhereToGo() {
        assertNull(SymbolCarousel.next(emptyList(), a, -100f))
        assertNull(SymbolCarousel.next(listOf(a), a, -100f))
        val symbols = listOf(a, b, c)
        assertNull(SymbolCarousel.next(symbols, a, 36f))
        assertEquals(b, SymbolCarousel.next(symbols, a, -37f))
        assertEquals(c, SymbolCarousel.next(symbols, a, 37f))
        assertEquals(a, SymbolCarousel.next(symbols, c, -37f))
        assertEquals(a, SymbolCarousel.next(listOf(a, b), c, -37f))
    }

    @Test fun physicalThumbSideDeterminesOrder() {
        val left = controlOrder(HandPreference.LEFT)
        assertEquals(Control.SYMBOL, left.first())
        assertEquals(left.reversed(), controlOrder(HandPreference.RIGHT))
    }
}
