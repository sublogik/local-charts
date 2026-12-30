package com.sublogik.localcharts.ui

import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.Quotes
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.model.*
import org.junit.Assert.*
import org.junit.Test

class WatchScanTest {
    private val scan = WatchScan()
    private val first = Instrument(Instrument.YAHOO, "TEST")
    private val open = TradingDay.DAY * 1000
    private fun bar(time: Long, price: Double) = Candle(time, price, price, price, price, null)

    private fun quote(series: Series, price: Double = 110.0, prior: Double? = 100.0): QuoteState {
        val bars = listOfNotNull(prior?.let { bar(open - 300, it) }, bar(open, 95.0), bar(open + 300, price))
        return QuoteState(series, History(series, bars, open + 350, dayStart = open), QuoteState.Status.DELAYED)
    }

    @Test fun signedRangesIncludeTheBoundsAndUseThePreviousSessionsClose() {
        assertEquals(0, ScanFilter().count)
        assertTrue(ScanFilter().valid)
        val filter = ScanFilter(-30.0, -10.0, -50.0, 50.0)
        assertTrue(filter.valid)
        assertEquals(4, filter.count)
        val input = (1..5).map { Instrument(Instrument.YAHOO, "S$it") }
        scan.run(input, filter)
        for ((series, last) in scan.sources().zip(listOf(-30.0, -10.0, -31.0, -9.0, -20.0))) {
            val prior = if (last == -20.0) -5.0 else -20.0
            assertTrue(scan.accept(quote(series, last, prior)))
        }
        assertEquals(listOf(-30.0, -10.0), scan.results(ScanSort.LAST, false).map { it.day()!!.last })
        assertEquals(5, scan.checked)
        assertEquals(0, scan.skipped)
        // Equal limits accept the precise decimal move, excluding both adjacent prices.
        val entries = input.take(3)
        for ((prior, last, limit) in listOf(
            Triple(10.0, 10.1, 1.0), Triple(10.0, 9.9, -1.0),
            Triple(-10.0, -9.9, 1.0), Triple(-10.0, -10.1, -1.0), Triple(10.0, 10.01, 0.1)
        )) {
            scan.run(entries, ScanFilter(minChange = limit, maxChange = limit))
            val prices = listOf(Math.nextDown(last), last, Math.nextUp(last))
            for ((entry, price) in entries.zip(prices)) assertTrue(scan.accept(quote(entry.intraday(), price, prior)))
            assertEquals(listOf(entries[1]), scan.results(ScanSort.CHANGE, true).map { it.series.instrument })
            assertEquals(0, scan.skipped)
        }
        for (bad in listOf(ScanFilter(1.0, 0.0), ScanFilter(minChange = 1.0, maxChange = 0.0),
            ScanFilter(Double.NaN), ScanFilter(maxPrice = Double.POSITIVE_INFINITY),
            ScanFilter(minChange = Double.NEGATIVE_INFINITY), ScanFilter(maxChange = Double.NaN))) {
            assertFalse(bad.valid)
            scan.run(input, bad)
            assertFalse(scan.running)
            assertTrue(scan.sources().isEmpty())
        }
    }

    @Test fun onlyThePendingPartOfOneBatchIsLeasedAndTimeoutAdvancesOnce() {
        val items = (0..17).map { Instrument(Instrument.YAHOO, "Q$it") }
        scan.run(items + items.first() + Instrument("OTHER", "Q1"), ScanFilter())
        assertEquals(19, scan.total)
        assertEquals(1, scan.skipped)
        val batch = scan.batchId
        assertEquals(items.take(8).map { it.intraday() }, scan.sources())
        assertFalse(scan.accept(quote(items[8].intraday())))
        assertFalse(scan.accept(quote(Series(items.first(), Interval.HOUR))))
        val first = scan.sources()[4]
        assertTrue(scan.accept(quote(first)))
        assertFalse(scan.accept(quote(first)))
        assertEquals(batch, scan.batchId)
        assertEquals(7, scan.sources().size)
        assertFalse(first in scan.sources())
        scan.timeout()
        assertNotEquals(batch, scan.batchId)
        assertEquals(8, scan.skipped)
        assertEquals(9, scan.checked)
        val second = scan.batchId
        assertEquals(items.drop(8).take(8).map { it.intraday() }, scan.sources())
        for (series in scan.sources().reversed()) assertTrue(scan.accept(quote(series)))
        assertNotEquals(second, scan.batchId)
        assertEquals(2, scan.sources().size)
        scan.timeout()
        assertFalse(scan.running)
        assertEquals(scan.total, scan.checked)
        assertEquals(10, scan.skipped)
        assertEquals(9, scan.results(ScanSort.SYMBOL, false).size)
        scan.timeout()
        assertEquals(10, scan.skipped)
    }

    @Test fun refiningUsesTheSameSnapshotAndRestoresExcludedRowsWithoutAnotherRequest() {
        val input = (1..3).map { Instrument(Instrument.YAHOO, "S$it") }
        scan.run(input, ScanFilter(minChange = 2.0))
        val batch = scan.batchId
        val pending = scan.sources()
        scan.accept(quote(pending.first(), 99.0))
        scan.accept(quote(pending[1], 109.0, null))
        assertTrue(scan.results(ScanSort.LAST, false).isEmpty())
        assertEquals(1, scan.skipped)
        assertEquals(listOf(99.0, 109.0), scan.prices)
        assertEquals(listOf(-1.0), scan.moves)
        scan.refine(ScanFilter(maxPrice = 110.0))
        assertEquals(0, scan.skipped)
        assertEquals(batch, scan.batchId)
        assertEquals(listOf(pending.last()), scan.sources())
        scan.accept(quote(pending.last(), 120.0))
        assertEquals(2, scan.results(ScanSort.LAST, false).size)
        scan.refine(ScanFilter())
        assertFalse(scan.running)
        assertEquals(3, scan.results(ScanSort.LAST, false).size)
        scan.clear()
        assertTrue(scan.prices.isEmpty() && scan.moves.isEmpty())
    }

    @Test fun queuedPcRowsGetTimeForTheFullRefillOnlyInTheirBatch() {
        scan.run(listOf(first), ScanFilter())
        val direct = scan.deadlineMillis()
        val linked = (1..8).map { Instrument(Instrument.IBKR, "Q$it") }
        scan.run(linked + first, ScanFilter())
        assertTrue(scan.deadlineMillis() >= direct + 60_000L)
        scan.timeout()
        assertEquals(listOf(first.intraday()), scan.sources())
        assertEquals(direct, scan.deadlineMillis())
    }

    @Test fun chartSwipesFollowFilteredResultsInTheChosenOrder() {
        val session = ScanSession()
        val entries = listOf("AAA", "BBB", "CCC").map { Instrument(Instrument.YAHOO, it) }
        session.scan.run(entries, ScanFilter(minPrice = 10.0))
        session.scan.sources().zip(listOf(50.0, 5.0, 130.0)).forEach { (series, last) ->
            session.scan.accept(quote(series, last))
        }
        session.sort = ScanSort.LAST
        assertEquals(listOf(entries.last(), entries.first()), session.carousel())
        session.descending = false
        assertEquals(listOf(entries.first(), entries.last()), session.carousel())

        // AAA and CCC both gained exactly 1%. BBB gained slightly more.
        session.scan.run(entries, ScanFilter())
        session.scan.accept(quote(entries[2].intraday(), 101.0, 100.0))
        session.scan.accept(quote(entries[1].intraday(), Math.nextUp(10.1), 10.0))
        session.scan.accept(quote(entries[0].intraday(), 10.1, 10.0))
        assertEquals(session.scan.moves.first(), session.scan.moves.last(), 0.0)
        session.sort = ScanSort.CHANGE
        assertEquals(listOf(entries[0], entries[2], entries[1]), session.carousel())
        session.descending = true
        assertEquals(listOf(entries[1], entries[0], entries[2]), session.carousel())
    }

    @Test fun stopRetainsMatchesAndANewRunInvalidatesOldTimers() {
        val items = mutableListOf(first, Instrument(Instrument.YAHOO, "NEXT"))
        scan.run(items, ScanFilter())
        items.clear()
        val id = scan.batchId
        val sources = scan.sources()
        assertTrue(scan.accept(quote(sources.first())))
        scan.stop()
        assertNotEquals(id, scan.batchId)
        assertFalse(scan.running)
        assertTrue(scan.sources().isEmpty())
        assertFalse(scan.accept(quote(sources.last())))
        assertEquals(1, scan.checked)
        assertEquals(2, scan.total)
        assertEquals(first, scan.results(ScanSort.SYMBOL, false).single().series.instrument)
        val stopped = scan.batchId
        scan.run(listOf(first), ScanFilter())
        assertNotEquals(stopped, scan.batchId)
        assertTrue(scan.results(ScanSort.SYMBOL, false).isEmpty())
        assertEquals(0, scan.checked)
        scan.clear()
        assertEquals(0, scan.total)
        assertFalse(scan.running)
    }

    @Test fun cachedOrOfflineChartsAndWrongSessionsNeverProduceMatches() {
        val items = (1..6).map { Instrument(Instrument.YAHOO, "A$it") }
        scan.run(items, ScanFilter())
        val rows = scan.sources().map { quote(it) }
        for (stage in listOf(QuoteState.Status.LOADING, QuoteState.Status.SAVED, QuoteState.Status.REFRESHING)) {
            assertFalse(scan.accept(rows.first().copy(status = stage)))
        }
        assertEquals(0, scan.checked)
        assertTrue(scan.accept(rows[0].copy(status = QuoteState.Status.OFFLINE)))
        assertTrue(scan.accept(rows[1].copy(problem = Quotes.Failure.NETWORK)))
        assertTrue(scan.accept(rows[2].copy(hours = Hours.EXTENDED)))
        assertTrue(scan.accept(rows[3].copy(history = rows[2].history)))
        assertTrue(scan.accept(rows[4].copy(history = rows[4].history!!.copy(asOf = open))))
        assertTrue(scan.accept(rows[5].copy(status = QuoteState.Status.STREAMING)))
        assertEquals(5, scan.skipped)
        assertEquals(items.last(), scan.results(ScanSort.SYMBOL, true).single().series.instrument)
    }

    @Test fun aPcRowWaitsForItsTurnAndDatedQuietHistoryIsNotALivePrice() {
        val pc = Instrument(Instrument.IBKR, "TEST")
        scan.run(listOf(first, pc), ScanFilter())
        val row = quote(pc.intraday())
        val quiet = row.copy(status = QuoteState.Status.QUIET, note = Note(Say.LAST, 1))
        assertNotNull(quiet.day())
        assertFalse(scan.accept(quiet))
        assertFalse(scan.accept(row.copy(status = QuoteState.Status.OFFLINE, note = Note(Say.UPDATING, 1))))
        assertTrue(scan.accept(quiet.copy(note = Note(Say.SHUT, 1))))
        assertEquals(1, scan.skipped)
        assertTrue(scan.accept(quote(first.intraday())))
        assertEquals(first, scan.results(ScanSort.SYMBOL, false).single().series.instrument)
        scan.run(listOf(pc), ScanFilter())
        val delayed = row.copy(status = QuoteState.Status.LATE, note = Note(Say.DELAYED, minutes = 15),
            history = row.history!!.copy(asOf = open + 2 * TradingDay.DAY))
        assertTrue(scan.accept(delayed))
        val shown = scan.results(ScanSort.SYMBOL, false).single()
        assertEquals(delayed.note, shown.note)
        assertTrue(shown.day()!!.earlier)
    }

    @Test fun missingPercentIsUnavailableOnlyWhenRequiredAndSortsLastInBothDirections() {
        val items = listOf("B", "A", "D", "C").map { Instrument(Instrument.YAHOO, it) }
        val rows = items.map { quote(it.intraday(), if (it.symbol == "D") 80.0 else 105.0,
            if (it.symbol == "C") null else 100.0) }
        scan.run(items, ScanFilter())
        rows.forEach { assertTrue(scan.accept(it)) }
        fun order(sort: ScanSort, reverse: Boolean) =
            scan.results(sort, reverse).map { it.series.instrument.ticker }.joinToString("")
        assertEquals("DABC", order(ScanSort.CHANGE, false))
        assertEquals("ABDC", order(ScanSort.CHANGE, true))
        assertEquals("DCBA", order(ScanSort.SYMBOL, true))
        assertEquals("ABCD", order(ScanSort.LAST, true))
        assertEquals(0, scan.skipped)
        scan.run(items, ScanFilter(minChange = 0.0))
        rows.forEach { assertTrue(scan.accept(it)) }
        assertEquals(1, scan.skipped)
        assertEquals("AB", order(ScanSort.SYMBOL, false))
    }

    @Test fun theSparklineDoesNotRetainFullHistoryOrResurrectASplitReference() {
        val series = first.intraday()
        val bars = List(History.MAX_BARS) {
            val n = it - History.MAX_BARS + 250
            bar(open + n * 300L, when (n) { 14 -> 2.0; 15 -> 200.0; 249 -> 125.0; else -> 100.0 })
        }
        for (split in listOf(false, true)) {
            val events = if (split) listOf(MarketEvent(open, MarketEvent.Kind.SPLIT, "2:1")) else emptyList()
            val full = History(series, bars, bars.last().time, events = events, dayStart = open)
            scan.run(listOf(first), ScanFilter())
            scan.accept(QuoteState(series, full, QuoteState.Status.DELAYED))
            val shown = scan.results(ScanSort.LAST, false).single()
            val retained = requireNotNull(shown.history)
            assertTrue(retained.bars.size <= 83)
            assertTrue(retained.events.isEmpty())
            val day = shown.day()!!
            assertEquals(125.0, day.last, 0.0)
            assertEquals(2.0, day.bars.minOf { it.close }, 0.0)
            assertEquals(200.0, day.bars.maxOf { it.close }, 0.0)
            if (split) assertNull(day.percent) else assertEquals(25.0, day.percent!!, 0.0)
        }
    }
}
