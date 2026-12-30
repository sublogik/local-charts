package com.sublogik.localcharts.data

import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.MarketEvent
import com.sublogik.localcharts.model.Series
import org.junit.Assert.*
import org.junit.Test
import java.time.ZonedDateTime

class RefreshTest {
    private val series = Series(Instrument("YAHOO", "NVDA"), Interval.MINUTE)
    private val now = 1_797_256_800L
    private val refresh = Refresh(series)

    private fun history(bars: List<Candle>, events: List<MarketEvent> = emptyList()) =
        History(series, bars, now, zone = "America/New_York", events = events)
    private fun bars(range: IntRange, price: Double = 5.0) = range.map { Candle(now - 6000 + it * 60, price, price, price, price, 9.0) }
    private val whole = history(bars(0..99))
    private fun open(): Long {
        refresh.complete(Quotes.Page(whole), now)
        return refresh.start(whole, now + 30)!!
    }
    private fun tail(from: Long, bars: List<Candle> = whole.bars, events: List<MarketEvent> = emptyList()) =
        Quotes.Page(history(bars.filter { it.time >= from }, events))

    @Test fun onlyTheLastCandlesAreAskedForAfterACompletePage() {
        assertNull(refresh.start(whole, now))
        assertEquals(whole.bars[90].time, open())
        // Neither an hour, a gap, a changed clock nor a chart with few candles.
        assertNull(refresh.start(whole, now + 3600))
        assertNull(refresh.start(whole, now + 331))
        assertNull(refresh.start(whole, now - 1))
        assertNull(refresh.start(history(bars(0..8)), now))
        refresh.failed()
        assertNull(refresh.start(whole, now + 30))
    }

    @Test fun theFirstCandleOfAShortAnswerIsNotUsed() {
        val from = open()
        val cut = tail(from, whole.bars.map { if (it.time == from) it.copy(volume = 0.0) else it } + bars(100..100, 6.0))
        assertEquals(whole.bars + bars(100..100, 6.0), refresh.merge(whole, cut, from, now + 30)!!.bars)
        assertEquals(30, refresh.pause())
    }

    @Test fun aNewDividendOrChangedClosedCandleNeedsTheCompletePage() {
        for (page in listOf<(Long) -> Quotes.Page>(
            { tail(it, bars(0..99, 2.5)) },
            { tail(it, bars(0..99) - bars(94..94).toSet()) },
            { tail(it, events = listOf(MarketEvent(now - 100, MarketEvent.Kind.DIVIDEND, "0.27"))) })) {
            val from = open()
            assertNotNull(refresh.merge(whole, tail(from), from, now + 30))
            assertNull(refresh.merge(whole, page(from), from, now + 60))
            assertNull(refresh.start(whole, now + 60))
            refresh.complete(Quotes.Page(whole), now + 60)
            assertEquals(60, refresh.pause())
            assertEquals(30, refresh.pause())
            assertNotNull(refresh.start(whole, now + 120))
        }
    }

    @Test fun theLastTwoMinutesMayStillChange() {
        val from = open()
        val late = whole.bars.map { if (it.time >= now - 180) it.copy(volume = 12.0) else it }
        assertEquals(late, refresh.merge(whole, tail(from, late), from, now + 30)!!.bars)
    }

    @Test fun anAnswerThatNeverFitsIsNotAskedForAgainForAnHour() {
        val from = open()
        assertNull(refresh.merge(whole, tail(from, bars(0..99, 2.5)), from, now + 30))
        refresh.complete(Quotes.Page(whole), now + 31)
        assertNull(refresh.start(whole, now + 90))
        refresh.complete(Quotes.Page(whole), now + 3630)
        assertNotNull(refresh.start(whole, now + 3660))
    }

    private fun newYork(text: String) = ZonedDateTime.parse("$text[America/New_York]").toEpochSecond()

    @Test fun theNextOpenIsKnownAcrossAWeekendAndSummerTime() {
        val open = newYork("2026-03-06T09:30:00-05:00")
        val hours = Refresh.Hours(open, open + 23_400, "America/New_York")
        val traded = open + 23_400
        fun left(at: String) = hours.untilOpen(traded, newYork(at))
        assertNull(left("2026-03-06T12:00:00-05:00"))
        assertNull(left("2026-03-06T16:29:00-05:00"))
        assertEquals(16 * 3600L, left("2026-03-06T17:30:00-05:00"))
        // Each day may have a session until the answer says otherwise.
        assertNull(left("2026-03-09T09:30:00-04:00"))
        assertEquals(60L, left("2026-03-09T09:29:00-04:00"))
        assertEquals(1800L, left("2026-03-06T09:00:00-05:00") ?: 1800L)
        assertEquals(1800L, hours.untilOpen(open - 60_000, open - 1800))
        // Trades outside the usual hours, and markets without daily hours.
        assertNull(hours.untilOpen(open + 40_000, open + 41_000))
        assertNull(Refresh.Hours(open, open + 86_340, "UTC").untilOpen(0, open + 100_000))
        assertNull(Refresh.Hours(open, open, "UTC").untilOpen(0, open + 100_000))
    }
}
