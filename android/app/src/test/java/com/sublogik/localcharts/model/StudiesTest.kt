package com.sublogik.localcharts.model

import org.junit.Assert.*
import org.junit.Test

class StudiesTest {
    private fun candles(n: Int = 100) = List(n) {
        val close = it * .5 + .124
        Candle(86_400L * (it + 1), close, close + 2, close - 1, close, 20.0)
    }

    @Test fun editingTheLatestBarMatchesTheFullMovingAverage() {
        val bars = candles()
        val live = Studies()
        val opt = ChartOptions(ema = 8, sma = 20)
        live.update(bars, opt)
        assertTrue(live.sma[18].isNaN())
        assertEquals((bars[0].close + bars[19].close) / 2, live.sma[19], 1e-12)
        assertEquals(bars.first().close, live.ema.first(), 0.0)
        val series = Series(Instrument("BINANCE", "ETHUSDT"), Interval.DAY)
        var current = History(series, bars, 1)
        for (i in 1..8) {
            current = current.tick(bars.last().copy(close = bars.last().close + .1 * i), 1L + i)
            val next = current.bars
            live.update(next, opt)
            val fresh = Studies().apply { update(next, opt) }
            assertArrayEquals(fresh.ema, live.ema, 1e-12)
            assertArrayEquals(fresh.sma, live.sma, 1e-12)
        }
        // A backfill can correct older prices with the same last timestamp.
        val corrected = current.bars.toMutableList()
        corrected[97] = corrected[97].copy(close = corrected[97].close - 1.0)
        live.update(corrected, opt)
        val expected = Studies().apply { update(corrected, opt) }
        assertArrayEquals(expected.ema, live.ema, 1e-12)
        assertArrayEquals(expected.sma, live.sma, 1e-12)
        live.update(bars, ChartOptions())
        assertTrue(live.sma.isEmpty() && live.ema.isEmpty())
    }

    @Test fun roundingAndCorporateEventsHandleTinyAndWeeklyPrices() {
        assertEquals(.000005, Scale.step(.000026, 6), 1e-14)
        assertTrue(Scale.digits(.000045423, .00000001) >= 8)
        val bars = candles(18).filterIndexed { i, _ -> i % 7 == 0 }
        assertEquals(0, Scale.nearestBar(bars, 6 * 86_400, Interval.WEEK))
        assertNull(Scale.nearestBar(bars, 6 * 86_400, Interval.DAY))
        assertEquals(2, Scale.nearestBar(bars, 15 * 86_400, Interval.DAY))
    }
}
