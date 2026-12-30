package com.sublogik.localcharts.model

import org.junit.Assert.*
import org.junit.Test

class ChartClockTest {
    @Test fun liveRevisionsShareOneDeadlineButAnOutageNeverWaits() {
        val clock = ChartClock()
        assertEquals(0L, clock.delay(0, false))
        assertEquals(240L, clock.delay(10, true))
        assertEquals(10L, clock.delay(240, true))
        assertEquals(0L, clock.delay(250, true))
        assertEquals(0L, clock.delay(251, false))
    }

    @Test fun onlyAnOpenLiveIntradayCandleCountsDown() {
        val clock = ChartClock()
        val series = Series(Instrument("BINANCE", "TESTUSDT"), Interval.MINUTE)
        val history = History(series, listOf(Candle(10, 2.0, 2.0, 2.0, 2.0, null)), 20)
        assertEquals(50L, clock.remaining(history, 20, true))
        assertNull(clock.remaining(history, 20, false))
        assertNull(clock.remaining(history, 70, true))
        assertNull(clock.remaining(history, 9, true))
        assertNull(clock.remaining(history.copy(series = series.copy(interval = Interval.DAY)), 20, true))
    }
}
