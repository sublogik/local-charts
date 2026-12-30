package com.sublogik.localcharts.ui

import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.Quotes
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.model.*
import org.junit.Assert.*
import org.junit.Test

class PreviewTest {
    private val equity = Instrument(Instrument.YAHOO, "DEMO")
    private val series = equity.intraday()
    private val candle = Candle(1000, 10.0, 10.0, 10.0, 10.0, null)
    private val session = TradingDay.of(800, 1200, 700, 1400)!!
    private val history = History(series, listOf(candle), 1050, tradingDay = session)

    @Test fun staleUnavailableAndOtherListingsDoNotLeakThroughThePreview() {
        val delayed = QuoteState(series, history, QuoteState.Status.DELAYED)
        assertSame(history, delayed.previewHistory())
        assertEquals(10.0, delayed.day()!!.last, 0.0)
        for (status in QuoteState.Status.entries - QuoteState.Status.STREAMING - QuoteState.Status.DELAYED) {
            assertNull(delayed.copy(status = status).previewHistory())
        }
        assertNull(delayed.copy(problem = Quotes.Failure.NETWORK).previewHistory())
        assertNull(delayed.copy(history = history.copy(asOf = 999)).previewHistory())
        assertNull(delayed.copy(history = history.copy(series = series.copy(interval = Interval.HOUR))).previewHistory())
        val linked = Series(Instrument(Instrument.IBKR, equity.symbol), Interval.FIVE)
        assertNull(delayed.copy(series = linked).previewHistory())
        val pc = QuoteState(linked, history.copy(series = linked), QuoteState.Status.STREAMING, note = Note(Say.LIVE))
        assertNotNull(pc.day())
        assertNull(pc.copy(note = null).previewHistory())
        assertNull(delayed.copy(note = Note(Say.TAKEN)).previewHistory())
        assertNull(delayed.copy(note = Note(Say.DELAYED), status = QuoteState.Status.LATE).previewHistory())
        for (unknown in listOf(series.copy(interval = Interval.TWO), series.copy(instrument = Instrument("OTHER", "DEMO")))) {
            assertNull(QuoteState(unknown, history.copy(series = unknown), QuoteState.Status.STREAMING).previewHistory())
        }
        // A row that waits for its turn, or whose market is shut, keeps the last price and says of when it is.
        for (say in listOf(Say.LAST, Say.SILENT, Say.SHUT)) {
            val last = pc.copy(note = Note(say, 1_000_000), status = QuoteState.Status.QUIET)
            assertEquals(10.0, last.day()!!.last, 0.0)
            assertNull("not as a current one", last.previewHistory())
            assertNull(last.copy(note = Note(say)).day())
        }
        assertNull(pc.copy(note = Note(Say.APP_CLOSED, 1_000_000), status = QuoteState.Status.OFFLINE).day())
        assertNull(pc.copy(hours = Hours.EXTENDED).day())
        assertNull(pc.copy(note = Note(Say.TAKEN)).day())
        assertNotNull(pc.copy(note = Note(Say.DELAYED, minutes = 15), status = QuoteState.Status.LATE).day())
    }

    @Test fun sessionRulerUsesOnlyThisListingsReportedHours() {
        val times = SessionTimes.of(series, history, 1000)!!
        assertEquals(700L to 1400L, times.range(Hours.EXTENDED))
        assertEquals(800L to 1200L, times.range(Hours.REGULAR))
        assertNull(times.range(Hours.ALL))
        assertEquals(.5f, times.fraction(1050), .0001f)
        val noPre = SessionTimes.of(series, history.copy(tradingDay = session.copy(pre = null)), 1000)!!
        assertNull(noPre.range(Hours.EXTENDED))
        assertEquals(listOf(800L, 1200L, 1400L), noPre.marks)
        assertNull(SessionTimes.of(series, history, 100000))
        assertNull(SessionTimes.of(series, history.copy(tradingDay = null), 1000))
        val weekend = history.copy(tradingDay = session.copy(followingOpen = 96000))
        assertNull(SessionTimes.of(series, weekend, 94000))
        assertNull(SessionTimes.of(series, history.copy(zone = "Invalid/Zone"), 1000))
        assertNull(SessionTimes.of(series.copy(hours = Hours.EXTENDED), history, 1000))
        val single = Series(Instrument(Instrument.YAHOO, "^DEMO"), Interval.FIVE)
        assertNull(SessionTimes.of(single, history.copy(series = single), 1000))
    }
}
