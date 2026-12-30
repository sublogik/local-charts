package com.sublogik.localcharts.data

import com.sublogik.localcharts.model.*
import java.time.Instant
import org.junit.Assert.*
import org.junit.Test

class MarketDayTest {
    private val series = Series(Instrument(Instrument.YAHOO, "^GSPC"), Interval.FIVE)
    private fun at(stamp: String) = Instant.parse(stamp).epochSecond
    private val now = at("2026-03-09T15:00:00Z")
    private val friday = at("2026-03-06T20:55:00Z")
    private fun bar(time: Long, price: Double) = Candle(time, price, price, price, price, null)
    private val history = History(series, listOf(bar(friday, 100.0), bar(now - 300, 110.0), bar(now, 108.0)),
        now, zone = "America/New_York")

    @Test fun previousSessionIncludesTheOvernightGapAcrossDst() {
        val day = MarketDay.of(history)!!
        assertEquals(2, day.bars.size)
        assertFalse(day.earlier)
        assertTrue(MarketDay.of(history.copy(asOf = now + TradingDay.DAY))!!.earlier)
        assertEquals(8.0, day.percent!!, .001)
        assertEquals(8.0, day.change!!, .001)
        assertEquals(100.0, history.changeReference()!!, .001)
        assertEquals(110.0, history.changeReference(2)!!, .001)
        assertNull(history.changeReference(0))
        assertNull(history.copy(bars = history.bars.drop(1)).changeReference())
        assertEquals(110.0, history.copy(series = series.copy(interval = Interval.DAY)).changeReference()!!, .001)
        // The equity session in Tokyo crosses UTC midnight.
        val tokyo = history.copy(zone = "Asia/Tokyo", bars = listOf(bar(friday, 20.0),
            bar(at("2026-03-08T23:55:00Z"), 19.0), bar(at("2026-03-09T00:05:00Z"), 18.0)))
        assertEquals(-10.0, MarketDay.of(tokyo)!!.percent!!, .001)
        val overnight = history.copy(
            tradingDay = TradingDay(at("2026-03-08T22:00:00Z"), at("2026-03-09T21:00:00Z")),
            bars = listOf(bar(friday, 100.0), bar(at("2026-03-08T23:55:00Z"), 90.0), bar(now, 107.0))
        )
        val session = MarketDay.of(overnight)!!
        assertEquals(2, session.bars.size)
        assertEquals(7.0, session.percent!!, .001)
        assertEquals(session.date, MarketDay.of(overnight.copy(bars = overnight.bars.dropLast(1)))!!.date)
        val night = overnight.copy(series = Series(Instrument(Instrument.IBKR, "TEST"), Interval.FIVE, Hours.EXTENDED))
        assertEquals(Hours.EXTENDED, night.series.shown)
        // The last candle's change in the place of the day's would read as the day's.
        assertNull(night.changeReference())
        assertNull(overnight.changeReference(hours = Hours.EXTENDED))
        assertEquals("5m", night.changeSpan(2))
        assertNull(night.changeSpan())
        assertNull(night.copy(series = night.series.copy(interval = Interval.DAY)).changeSpan())
        assertEquals("1W", night.copy(series = night.series.copy(interval = Interval.WEEK)).changeSpan())
        assertEquals(100.0, night.changeReference(hours = Hours.REGULAR)!!, .001)
        assertEquals(90.0, night.changeReference(2, Hours.REGULAR)!!, .001)
        val future = TradingDay(now + 90000, now + 92000)
        assertEquals(8.0, MarketDay.of(history.copy(tradingDay = future))!!.percent!!, .001)
    }

    // Monday closed at 100, Tuesday's session opened that evening at 101 and was at 99 at midnight.
    private val evening = listOf(bar(at("2026-12-28T21:55:00Z"), 100.0), bar(at("2026-12-28T23:00:00Z"), 101.0),
        bar(at("2026-12-29T04:55:00Z"), 99.0), bar(at("2026-12-29T05:00:00Z"), 98.0), bar(at("2026-12-29T15:00:00Z"), 97.0))
    private fun over(feed: String, symbol: String, zone: String = "America/New_York") =
        History(Series(Instrument(feed, symbol), Interval.FIVE), evening, evening.last().time, zone = zone)

    @Test fun theDayOfAFutureOfThePcStartsWhereThePcSaysAndIsNotGuessed() {
        for (symbol in listOf("MESH7@CME.USD.FUT.1", "MES@CME.USD.CONTFUT.1", "EUR@IDEALPRO.USD.CASH.1", "XAUUSD@SMART.USD.CMDTY.1")) {
            val old = MarketDay.of(over(Instrument.IBKR, symbol))!!
            assertNull("a PC that does not say: $symbol", old.percent)
            assertEquals(97.0, old.last, 0.0)
            assertNull(over(Instrument.IBKR, symbol).changeReference())
            val said = over(Instrument.IBKR, symbol).copy(dayStart = at("2026-12-28T23:00:00Z"))
            val day = MarketDay.of(said)!!
            assertEquals(-3.0, day.percent!!, .001)
            assertEquals(4, day.bars.size)
            assertEquals("the date it is traded for", "2026-12-29", day.date.toString())
            assertFalse(day.earlier)
            assertEquals(100.0, said.changeReference()!!, 0.0)
            assertNull("none before it is held", MarketDay.of(said.copy(bars = evening.drop(1)))!!.percent)
            assertNull("of a day long gone", MarketDay.of(said.copy(dayStart = at("2026-12-27T23:00:00Z")))!!.percent)
        }
        // Midnight is right where the session lies within its date, and unknown where the clock is.
        val share = over(Instrument.IBKR, "AAPL")
        assertEquals(99.0, MarketDay.of(share)!!.previous!!, 0.0)
        assertNull(MarketDay.of(over(Instrument.IBKR, "BHP@ASX.AUD.1", "UTC"))!!.percent)
        assertNotNull(MarketDay.of(over(Instrument.IBKR, "BTC@PAXOS.USD.CRYPTO.1", "UTC"))!!.percent)
    }

    /** Yahoo's answer names midnight to 23:59 as the regular session of a future, and London's for a pair. */
    @Test fun aFutureOrPairOfYahooStartsTheEveningBefore() {
        val listed = TradingDay(at("2026-12-29T05:00:00Z"), at("2026-12-30T04:59:00Z"))
        for (symbol in listOf("MES=F", "MESH27.CME", "ZC=F")) {
            val day = MarketDay.of(over(Instrument.YAHOO, symbol).copy(tradingDay = listed))!!
            assertEquals(symbol, -3.0, day.percent!!, .001)
            assertEquals("2026-12-29", day.date.toString())
        }
        val pair = over(Instrument.YAHOO, "EURUSD=X", "Europe/London")
        val pairs = pair.copy(bars = listOf(bar(at("2026-12-28T21:55:00Z"), 100.0), bar(at("2026-12-28T22:00:00Z"), 101.0),
            bar(at("2026-12-29T00:00:00Z"), 98.0), evening.last()),
            tradingDay = TradingDay(at("2026-12-29T00:00:00Z"), at("2026-12-29T23:59:00Z")))
        assertEquals(-3.0, MarketDay.of(pairs)!!.percent!!, .001)
        // Friday's last price, stamped at the close itself, is not the first of a new day.
        val friday = pairs.copy(bars = listOf(bar(at("2026-12-17T21:55:00Z"), 100.0), bar(at("2026-12-18T15:00:00Z"), 104.0),
            bar(at("2026-12-18T22:00:00Z"), 105.0)), asOf = at("2026-12-19T12:00:00Z"), tradingDay = null)
        val closed = MarketDay.of(friday)!!
        assertEquals(5.0, closed.percent!!, .001)
        assertEquals("2026-12-18", closed.date.toString())
        assertTrue(closed.earlier)
        // Sunday evening counts for Monday, from Friday's close.
        val sunday = over(Instrument.YAHOO, "MES=F").copy(asOf = at("2026-12-20T23:10:00Z"),
            bars = listOf(bar(at("2026-12-18T21:55:00Z"), 100.0), bar(at("2026-12-20T23:05:00Z"), 102.0)))
        assertEquals(2.0, MarketDay.of(sunday)!!.percent!!, .001)
        assertEquals("2026-12-21", MarketDay.of(sunday)!!.date.toString())
        // A market whose hours Yahoo leaves open is not guessed at. A coin's day is cut at midnight.
        assertNull(MarketDay.of(over(Instrument.YAHOO, "^NYICDX").copy(tradingDay = listed))!!.percent)
        val coin = over(Instrument.YAHOO, "BTC-USD", "UTC").copy(
            tradingDay = TradingDay(at("2026-12-29T00:00:00Z"), at("2026-12-29T23:59:00Z")))
        assertEquals(101.0, MarketDay.of(coin)!!.previous!!, 0.0)
    }

    @Test fun aMiniatureIsNotAskedForAgainWithinTheNormalTime() {
        val last = LastMiniatures()
        assertNull(last.of(series, now))
        last.keep(history, now)
        assertEquals(history to 30L, last.of(series, now))
        assertEquals(1L, last.of(series, now + 29)!!.second)
        assertNull(last.of(series, now + 30))
        assertNull("the clock was set back", last.of(series, now - 5))
        assertNull(last.of(series.copy(hours = Hours.EXTENDED), now).takeIf { series.copy(hours = Hours.EXTENDED) != series })
        repeat(48) { last.keep(history.copy(series = Series(Instrument(Instrument.YAHOO, "T$it"), Interval.FIVE)), now) }
        assertNull("only so many are kept", last.of(series, now))
    }

    @Test fun noChangeFromMissingUnreliableOrIncomparablePrices() {
        for (sample in listOf(
            history.copy(bars = history.bars.drop(1)),
            history.copy(bars = listOf(bar(friday, 0.0), history.bars.last())),
            history.copy(bars = listOf(bar(1L, 44.0), history.bars.last())),
            history.copy(events = listOf(MarketEvent(now - 600, MarketEvent.Kind.SPLIT, "2:1")))
        )) assertNull(MarketDay.of(sample)!!.percent)
        assertNull(MarketDay.of(history.copy(series = series.copy(interval = Interval.DAY))))
        assertNull(MarketDay.of(history.copy(asOf = now - 1)))
        assertNull(MarketDay.of(history.copy(zone = "Unknown/Location")))
    }

    @Test fun countdownUsesOnlyPublishedBoundariesIncludingHalfDays() {
        val open = at("2026-11-27T14:30:00Z")
        val close = at("2026-11-27T18:00:00Z")
        val day = TradingDay.of(open, close, open - 60, close + 60)!!
        assertEquals(MarketStatus(false, open), day.status(open - 10))
        assertEquals(MarketStatus(true, close), day.status(open))
        assertEquals(MarketStatus(false, null), day.status(close))
        assertNull(day.status(open + TradingDay.DAY))
        assertNull(day.status(0L))
        assertNull(TradingDay.of(close, open, 0, 0))
        assertNull(TradingDay.of(0, close, 0, 0))
        assertNull(TradingDay.of(open, close + TradingDay.DAY, 0, 0))
        assertNull(TradingDay.of(open, close, close, open)!!.pre)
        assertNull(TradingDay.of(open, close, close, open)!!.post)
    }

    @Test fun previewRequestsNeverTurnAnUnsupportedOrPcListingIntoAPublicOne() {
        val pc = List(12) { Series(Instrument(Instrument.IBKR, "PC$it"), Interval.FIVE) }
        val public = List(50) { Series(Instrument(Instrument.YAHOO, "TEST$it"), Interval.FIVE) }
        val unsupported = Series(Instrument("OTHER", "TEST"), Interval.DAY)
        val plan = visiblePreviews(listOf(unsupported, pc.first()) + pc + public)
        // Those of the PC take turns, see PcLinkTest.
        assertEquals(pc + public.take(12), plan.values.toList())
        for (item in pc + unsupported) {
            assertEquals(Quotes.Failure.UNSUPPORTED, assertThrows(Quotes.Rejected::class.java) {
                Quotes.preview(item, now)
            }.problem)
        }
        val url = Quotes.preview(series, now)
        assertEquals("^GSPC", url.pathSegments.last())
        assertEquals("5m", url.queryParameter("interval"))
        assertEquals("false", url.queryParameter("includePrePost"))
        assertTrue(url.queryParameter("period1")!!.toLong() > Quotes.page(series, now, null).queryParameter("period1")!!.toLong())
        assertTrue(Quotes.preview(Series(Instrument(Instrument.BINANCE, "TESTUSD"), Interval.FIVE), now)
            .queryParameter("limit")!!.toInt() < 1000)
    }

    @Test fun sessionAndNameAreFromTheSameQualifiedAnswer() {
        val body = """{"chart":{"result":[{"meta":{"symbol":"^GSPC","shortName":"Test index",
            "currentTradingPeriod":{"pre":{"start":20},"regular":{"start":30,"end":90},"post":{"end":100}}},
            "timestamp":[40],"indicators":{"quote":[{"open":[3],"high":[5],"low":[2],"close":[4]}]}}]}}"""
        val parsed = Quotes.parse(series, body, now)
        assertEquals(TradingDay(30, 90, 20, 100), parsed.tradingDay)
        assertEquals("Test index", parsed.name)
        fun scheduled(window: String) = Quotes.parse(series,
            body.replace("\"shortName\"", "\"tradingPeriods\":$window,\"shortName\""), now).tradingDay!!
        val periods = """[[{"start":95000,"end":96000}],[{"start":93000,"end":93100}]]"""
        val next = scheduled(periods)
        assertEquals(next, scheduled("""{"regular":$periods,"pre":[[{"start":500,"end":660}]]}"""))
        assertEquals(MarketStatus(false, 93000), next.status(90))
        assertEquals(MarketStatus(false, 93000), next.status(92999))
        assertNull(next.status(93000))
        val invalid = """[[{"start":50,"end":130},{"start":100,"end":80},{"start":720000,"end":720600},
            {"start":"130","end":150},{"start":145.5,"end":160},null]]"""
        assertNull(scheduled(invalid).followingOpen)
        assertNull(scheduled("""{"post":$periods}""").followingOpen)
        assertNull(Quotes.parse(series, body.replace("\"start\":30", "\"start\":30.5"), now).tradingDay)
        assertNull(MarketDay.of(parsed))
        val partial = Quotes.parse(series, body.replace("\"shortName\":\"Test index\"",
            "\"exchangeTimezoneName\":null,\"shortName\":false,\"currency\":null,\"exchangeName\":32"), now)
        assertNull(MarketDay.of(partial))
        assertNull(partial.name)
        assertEquals("", partial.currency)
        val number = body.replace("\"shortName\":\"Test index\"", "\"currency\":12,\"exchangeName\":null")
        assertEquals("", Quotes.parse(series, number, now).currency)
        assertEquals("", partial.venue)
        assertNull(Quotes.parse(series, body.replace("Test index", "x\\ny"), now).name)
        assertEquals(Quotes.Failure.SYMBOL, assertThrows(Quotes.Rejected::class.java) {
            Quotes.parse(series, body.replace("^GSPC", "OTHER"), now)
        }.problem)
    }
}
