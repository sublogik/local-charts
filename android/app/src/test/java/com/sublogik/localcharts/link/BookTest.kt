package com.sublogik.localcharts.link

import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import org.junit.Assert.*
import org.junit.Test
import java.util.Random

class BookTest {
    private val series = Series(Instrument("IBKR", "AAPL"), Interval.FIVE)
    private fun bar(i: Int, close: Double = 100.0 + i) = Candle(i * 300L, 100.0 + i, close + 1000, 1.0, close, 5.0)
    private fun bars(range: IntRange) = range.map { bar(it) }
    private fun snapshot(candles: List<Candle>, rev: Long = 1, epoch: String = "a", reset: Boolean = false, older: Boolean = true) =
        FromPc.Snapshot(1, epoch, rev, reset, "regular", "America/New_York", older, null, candles, false)
    private fun update(from: Long, rev: Long, candles: List<Candle>, epoch: String = "a") =
        FromPc.Update(1, epoch, from, rev, null, candles, false)
    private fun first(candles: List<Candle>, held: Book? = null, reset: Boolean = false, epoch: String = "b", older: Boolean = true) =
        Book.of(series, snapshot(candles, epoch = epoch, reset = reset, older = older), held, 9)!!
    private val Book.times get() = history.bars.map { (it.time / 300).toInt() }

    @Test fun keepsOlderCandlesOnlyWhereTheNewOnesJoinOnWithTheSamePrices() {
        val held = first(bars(0..9), older = false)
        assertEquals((0..14).toList(), first(bars(8..14), held).times)
        // Which says that there is nothing before them either.
        assertFalse(first(bars(8..14), held).older)
        val split = first(bars(8..14).map { it.copy(open = it.open / 2, high = it.high / 2, low = it.low / 2, close = it.close / 2) }, held)
        assertEquals((8..14).toList(), split.times)
        assertTrue(split.older)
        assertEquals("a gap", (11..14).toList(), first(bars(11..14), held).times)
        assertEquals("told to start over", (8..14).toList(), first(bars(8..14), held, reset = true).times)
        // The volume of a candle still grows after its prices are set.
        assertEquals((0..14).toList(), first(listOf(bar(8).copy(volume = 6.0)) + bars(9..14), held).times)
        assertNull(Book.of(series, snapshot(emptyList()), held, 9))
    }

    @Test fun whatThePcSaysOfAMarketGoesBeforeWhatItsSymbolSays() {
        val known = About("AAPL", "Apple Inc.", "NASDAQ", "USD", 3)
        val now = FromPc.Snapshot(1, "b", 1, false, "23h", "America/New_York", true, null, bars(0..9), false, known)
        val book = Book.of(series, now, null, 9)!!
        assertEquals(listOf("NASDAQ", "USD", 3), book.history.run { listOf(venue, currency, decimals) })
        assertEquals(com.sublogik.localcharts.model.Hours.EXCHANGES, book.hours)
        val unknown = first(bars(0..9)).history
        assertEquals(listOf("", "USD", 2), unknown.run { listOf(venue, currency, decimals) })
        val pound = Series(Instrument("IBKR", "VOD@LSE.GBP.1"), Interval.FIVE)
        assertEquals(listOf("LSE", "GBP"), Book.of(pound, snapshot(bars(0..9)), null, 9)!!.history.run { listOf(venue, currency) })
    }

    @Test fun takesUpdatesInOrderOnly() {
        val book = first(bars(0..9), epoch = "a")
        val next = book.apply(update(1, 3, listOf(bar(4, 7.0), bar(9, 8.0), bar(10))), 9)!!
        assertEquals((0..10).toList(), next.times)
        assertEquals(listOf(7.0, 8.0, 110.0), listOf(4, 9, 10).map { next.history.bars[it].close })
        assertEquals("a snapshot that was handed out stays as it was", 104.0, book.history.bars[4].close, 0.0)
        // Said again, and older than what is held: nothing changes.
        assertSame(next, next.apply(update(1, 3, listOf(bar(4, 1.0))), 9))
        assertSame(next, next.apply(update(1, 2, listOf(bar(4, 1.0))), 9))
        assertNull("one was missed", next.apply(update(4, 5, listOf(bar(10))), 9))
        assertNull("another run of the PC", next.apply(update(3, 4, listOf(bar(10)), epoch = "z"), 9))
    }

    @Test fun theDayTurnsWhileAChartIsOpenAndAnOlderPcSaysNothing() {
        val old = first(bars(0..9), epoch = "a")
        assertNull(old.history.dayStart)
        assertNull(old.apply(update(1, 2, listOf(bar(10))), 9)!!.history.dayStart)
        val said = Book.of(series, FromPc.Snapshot(1, "a", 1, false, "regular", "America/New_York", true, null, bars(0..9), false,
            day = 600), null, 9)!!
        assertEquals(600L, said.history.dayStart)
        val next = said.apply(FromPc.Update(1, "a", 1, 2, null, listOf(bar(10)), false, day = 3000), 9)!!
        assertEquals(3000L, next.history.dayStart)
        assertEquals("handed out before", 600L, said.history.dayStart)
        // Kept from before the PC was updated: there is no new candle, only the day.
        val learned = old.apply(FromPc.Update(1, "a", 1, 1, null, emptyList(), false, day = 600), 9)!!
        assertEquals(600L, learned.history.dayStart)
        assertSame(old.history.bars, learned.history.bars)
    }

    @Test fun theCacheKeepsTheDayAndStillReadsWhatIsOlder() {
        val cache = LinkCache(java.io.File("unused"))
        fun read(bytes: ByteArray) = cache.read(java.io.DataInputStream(bytes.inputStream()), series)
        for (day in listOf(600L, null)) {
            val held = first(bars(0..9)).let { it.copy(history = it.history.copy(dayStart = day)) }
            val bytes = java.io.ByteArrayOutputStream().also { cache.write(java.io.DataOutputStream(it), held) }.toByteArray()
            assertEquals(held, read(bytes))
            // As version 2 wrote it: the same without the last field.
            val before = bytes.copyOf(bytes.size - 8).also { it[3] = 2 }
            assertEquals(held.copy(history = held.history.copy(dayStart = null)), read(before))
            assertNull(read(bytes.clone().also { it[3] = 1 }))
        }
    }

    @Test fun pagesGrowToTheStartAndNoFurther() {
        fun page(range: IntRange, end: Boolean) = FromPc.Page(1, 1, bars(range), end)
        val book = first(bars(20..29))
        val more = book.extend(page(10..20, false))
        assertEquals((10..29).toList(), more.times)
        assertTrue(more.older)
        assertFalse(more.extend(page(0..9, true)).older)
        assertFalse("nothing new", more.extend(page(12..15, false)).older)
        val full = first(bars(30_000..30_000 + History.MAX_BARS - 5)).extend(page(29_000..29_999, false))
        assertEquals(History.MAX_BARS, full.history.bars.size)
        assertEquals(30_000 + History.MAX_BARS - 5, full.times.last())
        assertFalse(full.older)
    }

    @Test fun findsThePlacesOfAPrice() {
        fun at(vararg prices: Double) = Book.places(prices.mapIndexed { i, p -> Candle(i.toLong(), p, p, p, p, null) })
        assertEquals(2, at(270.0, 6012.25, 1.1))
        assertEquals(3, at(270.0, 2.155))
        assertEquals(4, at(0.0125, 3.0))
        assertEquals(5, at(1.0 / 3))
    }

    /** Whatever is lost or sent twice, the book is the PC's or says that it is not. */
    @Test fun neverHoldsWhatThePcDoesNot() {
        val random = Random(5)
        repeat(300) {
            val truth = bars(0..20).toMutableList()
            val changed = truth.map { 1L }.toMutableList()
            var rev = 1L
            var sent = 1L
            var book = first(truth, epoch = "a")
            repeat(60) {
                rev++
                val i = if (random.nextInt(4) == 0) truth.size else truth.size - 1 - random.nextInt(4)
                val next = bar(i, 1 + random.nextInt(500).toDouble())
                if (i == truth.size) { truth.add(next); changed.add(rev) } else { truth[i] = next; changed[i] = rev }
                if (random.nextInt(3) > 0) return@repeat
                val message = update(sent, rev, truth.filterIndexed { at, _ -> changed[at] > sent })
                sent = rev
                if (random.nextInt(5) == 0) return@repeat // lost
                book = book.apply(message, 9) ?: first(truth.toList(), book, epoch = "a").copy(rev = rev)
                assertEquals(truth, book.history.bars)
                if (random.nextInt(5) == 0) assertSame(book, book.apply(message, 9))
            }
        }
    }
}
