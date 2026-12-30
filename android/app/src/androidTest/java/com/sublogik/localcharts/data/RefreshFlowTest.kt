package com.sublogik.localcharts.data

import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import okhttp3.HttpUrl
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume
import org.junit.Test
import java.io.File
import java.time.LocalDate
import kotlin.random.Random

/** Hours of open charts against a fake provider, in virtual time. */
class RefreshFlowTest {
    private val runner = InstrumentationRegistry.getInstrumentation()
    private val root = File(runner.targetContext.cacheDir, "qa-refresh-" + java.util.UUID.randomUUID())
    private val performance get() = InstrumentationRegistry.getArguments().getString("performance") == "1"
    private var desks = 0
    private val monday = LocalDate.of(2026, 12, 14)

    @After fun clear() { root.deleteRecursively() }

    /** Charts of one provider, on one clock. */
    private inner class Desk(start: Long, seed: Int = 1, val answer: Desk.(HttpUrl) -> FakeProvider.Reply) {
        private val cache = PreviewCache(File(root, "${desks++}"))
        val time = VirtualTime(start * 1000)
        val http = FakeProvider(time) { answer(it) }
        val limits = ProviderLimits { time.millis }
        val timing = Timing({ time.millis }, time, Random(seed))
        val feeds = mutableListOf<Feed>()
        val states = mutableListOf<MutableList<QuoteState>>()
        val now get() = time.millis / 1000

        fun open(series: Series): MutableList<QuoteState> {
            val seen = java.util.Collections.synchronizedList(mutableListOf<QuoteState>())
            states.add(seen)
            Feed(cache, http, limits, timing) { seen.add(it) }.also(feeds::add).start(series)
            return seen
        }
        fun run(seconds: Long, each: () -> Unit = {}) {
            time.run(time.millis + seconds * 1000) {
                runner.waitForIdleSync()
                each()
            }
        }
    }

    private fun stock(start: (FakeYahoo) -> Long, seed: Int = 1): Pair<Desk, FakeYahoo> {
        lateinit var yahoo: FakeYahoo
        val at = start(FakeYahoo(0, VirtualTime(0)))
        val desk = Desk(at, seed) { yahoo.answer(it) }
        yahoo = FakeYahoo(seed.toLong(), desk.time)
        return desk to yahoo
    }

    private fun series(interval: Interval, extended: Boolean = false) = Series(Instrument("YAHOO", "NVDA"), interval, if (extended) Hours.EXTENDED else Hours.REGULAR)

    /** What a complete page on every refresh, as before, would have made of the chart. */
    private inner class Complete(val desk: Desk, val yahoo: FakeYahoo, val series: Series) {
        var history: History? = null
        var compared = 0
        private var seen = 0
        private var replies = 0

        fun check(states: List<QuoteState>) {
            val requests = desk.http.asked.size
            // Each answer is as old as its request.
            if (requests > replies) {
                replies = requests
                val page = Quotes.parse(series, yahoo.answer(Quotes.page(series, desk.now, null)).body, desk.now)
                history = history?.let { Quotes.merge(it, page, false) } ?: page
            }
            if (states.size == seen) return
            seen = states.size
            val shown = states.last()
            if (shown.status != QuoteState.Status.DELAYED) return
            assertEquals(history!!.bars, shown.history!!.bars)
            assertEquals(history!!.events, shown.history!!.events)
            compared++
        }
    }

    @Test fun aShortRefreshShowsWhatACompletePageWould() {
        val random = Random(7)
        val starts = listOf(monday to 9, monday to 12, monday.plusDays(4) to 15, monday.plusDays(5) to 8, monday to 3,
            LocalDate.of(2026, 3, 6) to 15, LocalDate.of(2026, 3, 9) to 8, LocalDate.of(2026, 10, 30) to 19, LocalDate.of(2026, 11, 2) to 3,
            LocalDate.of(2026, 11, 30) to 15, LocalDate.of(2027, 1, 4) to 9)
        val rounds = if (performance) 12 else 3
        var compared = 0
        for (interval in Interval.of(Instrument("YAHOO", "NVDA"))) for (extended in listOf(false, true)) {
            if (extended && !interval.intraday) continue
            repeat(rounds) { n ->
                val (day, hour) = starts[random.nextInt(starts.size)]
                val (desk, yahoo) = stock({ it.at(day, hour) + random.nextLong(3600) }, random.nextInt(1, 9999))
                desk.http.latency = random.nextLong(20, 900)
                // What changes only far behind the latest candles waits for the hourly page.
                val step = if (interval == Interval.MINUTE) 60L else 300L
                val at = desk.now + random.nextLong(9000)
                if (n % 3 == 1) yahoo.dividend = yahoo.at(day, 9, 30) to if (interval.intraday) yahoo.at(day, 9, 30) else at
                if (n % 3 == 2) yahoo.split = at to if (interval.intraday) at / step * step else yahoo.at(day, 0)
                // A correction of a candle that closed minutes ago.
                if (n % 2 == 1) yahoo.corrections.add(desk.now + 5000 to (desk.now + 5000) / step * step - 2 * step)
                val chart = series(interval, extended)
                val before = Complete(desk, yahoo, chart)
                val states = desk.open(chart)
                desk.run(3 * 3600) { before.check(states) }
                assertTrue("$interval $extended $day $hour", before.compared > 20)
                compared += before.compared
                val usual = 3 * 3600 / (if (interval.intraday) 30 else 90)
                assertTrue(desk.http.asked.size <= usual + 2)
                assertTrue(states.none { it.status == QuoteState.Status.OFFLINE })
            }
        }
        assertTrue(compared > 1500 * rounds)
    }

    @Test fun aSplitReloadsTheChartOnceAndTakesTheNextRefreshsPlace() {
        val (desk, yahoo) = stock({ it.at(monday, 10) })
        // From 10:10 every candle before 10:08 has half its price.
        yahoo.split = desk.now + 600 to yahoo.at(monday, 10, 8)
        val states = desk.open(series(Interval.MINUTE))
        desk.run(1800)
        val complete = desk.http.asked.filter { !it.short }
        assertEquals(2, complete.size)
        val gaps = desk.http.asked.zipWithNext { a, b -> b.at - a.at }
        assertEquals(1, gaps.count { it < 1000 })
        assertEquals(1, gaps.count { it > 59_000 })
        assertTrue(states.last().history!!.bars.first().close < 60)
    }

    @Test fun shortAnswersThatNeverFitAreLeftAloneForAnHour() {
        lateinit var yahoo: FakeYahoo
        val at = FakeYahoo(0, VirtualTime(0)).at(monday, 10)
        val desk = Desk(at) { url ->
            val reply = yahoo.answer(url)
            if (!FakeProvider.short(url)) reply
            else FakeProvider.Reply(reply.body.replace("\"volume\":[", "\"volume\":[1,"))
        }
        yahoo = FakeYahoo(3, desk.time)
        val states = desk.open(series(Interval.MINUTE))
        desk.run(7200)
        assertEquals(2, desk.http.asked.count { it.short })
        assertTrue(desk.http.asked.size <= 7200 / 30 + 1)
        assertTrue(states.none { it.status == QuoteState.Status.OFFLINE })
    }

    @Test fun anEmptyShortAnswerKeepsTheChartAndTheNextIsComplete() {
        val (desk, yahoo) = stock({ it.at(monday, 11) })
        val states = desk.open(series(Interval.MINUTE))
        desk.run(100)
        yahoo.empty = FakeProvider::short
        val before = states.last().history!!.bars.size
        desk.run(29)
        assertEquals(before, states.last().history!!.bars.size)
        assertEquals(QuoteState.Status.DELAYED, states.last().status)
        yahoo.empty = { false }
        desk.run(31)
        assertFalse(desk.http.asked.last().short)
        desk.run(40)
        assertTrue(desk.http.asked.last().short)
        assertTrue(states.none { it.problem != null })
    }

    @Test fun aCompletePageComesOnOpeningAfterAFailureEachHourAndOnANewDay() {
        val (desk, yahoo) = stock({ it.at(monday, 19, 30) })
        val chart = series(Interval.FIVE, true)
        desk.open(chart)
        desk.run(1500)
        assertEquals(1, desk.http.asked.count { !it.short })
        // A late correction far behind the short request shows within the hour.
        val old = yahoo.at(monday, 12)
        yahoo.corrections.add(desk.now to old)
        val prior = desk.states[0].last().history!!.bars.first { it.time == old }.volume!!
        desk.run(2200)
        assertEquals(2, desk.http.asked.count { !it.short })
        assertEquals(prior + 7, desk.states[0].last().history!!.bars.first { it.time == old }.volume!!, 0.0)
        desk.http.asked.clear()
        desk.run(yahoo.at(monday.plusDays(1), 4) - desk.now + 240)
        val opened = desk.http.asked.filter { it.at / 1000 >= yahoo.at(monday.plusDays(1), 4) }
        assertTrue(opened.any { !it.short })
        assertTrue(opened.last().short)
        desk.feeds[0].start(chart)
        desk.run(10)
        assertFalse(desk.http.asked.last().short)
    }

    @Test fun aShutMarketIsAskedLessAndTheOpenIsNotMissed() {
        for ((extended, open) in listOf(false to (9 to 30), true to (4 to 0))) {
            // From Friday evening over the weekend, a day off and a change to summer time.
            val friday = LocalDate.of(2026, 3, 6)
            val (desk, yahoo) = stock({ it.at(friday, 20, 40) })
            yahoo.holidays = setOf(friday.plusDays(3))
            val states = desk.open(series(Interval.MINUTE, extended))
            val opens = yahoo.at(friday.plusDays(4), open.first, open.second)
            desk.run(opens - desk.now - 1)
            assertTrue(states.none { it.problem != null })
            val hours = (desk.now - yahoo.at(friday, 20, 40)) / 3600
            assertTrue("${desk.http.asked.size} in $hours h", desk.http.asked.size < hours * 120 / 7)
            desk.run(70)
            assertTrue(states.last().history!!.bars.last().time >= opens)
            assertTrue(desk.http.asked.any { it.at / 1000 in opens..opens + 30 })
            desk.http.asked.clear()
            desk.run(600)
            assertTrue(desk.http.asked.size in 18..21)
        }
    }

    private fun refusal(retryAfter: String?, seconds: Long, charts: Int = 8): Desk {
        lateinit var yahoo: FakeYahoo
        val at = FakeYahoo(0, VirtualTime(0)).at(monday, 11)
        val desk = Desk(at) { if (now in at + 100 until at + 100 + seconds) FakeProvider.Reply("", 429, retryAfter) else yahoo.answer(it) }
        yahoo = FakeYahoo(5, desk.time)
        repeat(charts) { desk.open(Series(Instrument("YAHOO", "ROW$it"), Interval.MINUTE)) }
        return desk
    }

    private fun Desk.refused() = http.asked.filter { it.reply?.code == 429 }

    @Test fun aRefusalHoldsEveryChartForAsLongAsTheProviderSays() {
        val desk = refusal("200", 190)
        val began = desk.now
        desk.run(125)
        assertEquals(8, desk.refused().size)
        desk.http.asked.clear()
        // Neither a new chart nor a reload may ask during the pause.
        desk.open(series(Interval.HOUR))
        desk.feeds[0].start(Series(Instrument("YAHOO", "ROW0"), Interval.MINUTE))
        desk.run(150)
        assertEquals(emptyList<FakeProvider.Asked>(), desk.http.asked)
        assertTrue(desk.states.all { it.last().problem == Quotes.Failure.RATE })
        desk.run(80)
        assertTrue(desk.http.asked.first().at / 1000 >= began + 100 + 200)
        // Ten turns share the eight places.
        assertTrue(desk.http.peak(900) <= 2)
        assertTrue(desk.states.all { it.last().status == QuoteState.Status.DELAYED })
    }

    @Test fun aRefusalWithoutATimeIsAskedAboutLessAndLess() {
        val desk = refusal(null, 3000)
        desk.run(3100)
        // Eight were under way. After that one or two ask at each end of a pause.
        assertTrue("${desk.refused().size}", desk.refused().size in 9..16)
        desk.run(1000)
        assertTrue(desk.states.all { it.last().status == QuoteState.Status.DELAYED })
    }

    private fun spot(row: Int) = Series(Instrument("BINANCE", "ROW${row}USDT"), Interval.HOUR)
    private val klines = """[[1797256800000,"5","7","4","6","2"]]"""
    private fun trade(row: Int) = """{"k":{"s":"ROW${row}USDT","i":"1h","t":1797256800000,"o":"5","h":"7","l":"4","c":"6","v":"3"}}"""

    private fun streams(): Desk {
        val desk = Desk(1797256900) { FakeProvider.Reply(klines) }
        repeat(8) { desk.open(spot(it)) }
        return desk
    }

    @Test fun aStreamThatDropsAfterItsFirstCandleIsNotReopenedInALoop() {
        val desk = streams()
        desk.http.stream = { socket ->
            desk.http.later(200) { socket.open() }
            desk.http.later(400) { repeat(8) { socket.say(trade(it)) } }
            desk.http.later(900) { socket.drop() }
        }
        desk.run(300)
        // Binance allows 300 attempts in five minutes from one address.
        assertTrue("${desk.http.streams.size}", desk.http.streams.size in 32..64)
        assertTrue(desk.states.all { states -> states.any { it.status == QuoteState.Status.STREAMING } })
    }

    /** The stream sends only the current candle. What closed between the first answer and its opening is read. */
    @Test fun noCandleIsLostWhileAStreamOpens() {
        val minute = 1797256800L
        val chart = Series(Instrument("BINANCE", "ROW0USDT"), Interval.MINUTE)
        fun price(at: Long) = 100 + (at - minute) * .1
        // A trade each second, each higher than the one before.
        fun row(open: Long, now: Long): List<Double> {
            val last = minOf(now, open + 59)
            return listOf(price(open), price(last), price(open), price(last), (last - open + 1).toDouble())
        }
        for (handshake in listOf(5_000L, 125_000L)) {
            val desk = Desk(minute + 57) { url ->
                val from = url.queryParameter("startTime")?.toLong()?.div(1000) ?: (minute - 600)
                FakeProvider.Reply((from..now step 60).joinToString(",", "[", "]") { open ->
                    row(open, now).joinToString(",", "[${open * 1000},", "]") { "\"$it\"" }
                })
            }
            fun tick(at: Long): String {
                val open = at - at % 60
                val (o, h, l, c, v) = row(open, at)
                return """{"k":{"s":"ROW0USDT","i":"1m","t":${open * 1000},"o":"$o","h":"$h","l":"$l","c":"$c","v":"$v"}}"""
            }
            desk.http.stream = { socket ->
                desk.http.later(handshake) {
                    socket.open()
                    // Before the second answer comes, and with every trade after it.
                    for (wait in listOf(20L, 100L) + (1L..70L).map { it * 1_000 }) desk.http.later(wait) { socket.say(tick(desk.now)) }
                }
            }
            val states = desk.open(chart)
            fun check(what: String) {
                val shown = states.last().history!!.bars
                val asOf = shown.last().let { it.time + it.volume!!.toLong() - 1 }
                assertEquals("$handshake $what", (minute - 600..asOf step 60).toList(), shown.map { it.time })
                for (bar in shown) assertEquals("$handshake $what ${bar.time - minute}", row(bar.time, asOf),
                    listOf(bar.open, bar.high, bar.low, bar.close, bar.volume))
            }
            desk.run(handshake / 1000 + 4) {
                if (states.lastOrNull()?.status == QuoteState.Status.STREAMING) check("as soon as it says so")
            }
            assertEquals(QuoteState.Status.STREAMING, states.last().status)
            check("open")
            desk.run(60)
            check("a candle later")
            assertEquals("the page and what followed it", 2, desk.http.asked.size)
            assertEquals(1, desk.http.streams.size)
        }
    }

    @Test fun aStreamThatDropsWhileItsCandlesAreReadIsOpenedOnce() {
        val desk = Desk(1797256900) { FakeProvider.Reply(klines) }
        val states = desk.open(spot(0))
        desk.http.stream = { socket ->
            desk.http.later(200) { socket.open() }
            if (desk.http.streams.size == 1) desk.http.later(250) { socket.drop() }
        }
        desk.run(60)
        assertEquals(2, desk.http.streams.size)
        assertEquals(4, desk.http.asked.size)
        assertEquals(QuoteState.Status.STREAMING, states.last().status)
        assertEquals(1, states.count { it.status == QuoteState.Status.OFFLINE })
    }

    @Test fun eightStreamsThatDropTogetherComeBackApartAndPromptly() {
        val desk = streams()
        val open = mutableListOf<FakeProvider.Socket>()
        desk.http.stream = { socket -> open.add(socket); desk.http.later(200) { socket.open() } }
        desk.run(60)
        assertEquals(8, open.size)
        val lost = open.toList()
        open.clear()
        desk.http.streams.clear()
        lost.forEach { it.drop() }
        desk.run(4)
        assertEquals(8, open.size)
        assertTrue(desk.http.streams.distinct().size > 4)
        assertTrue(desk.states.all { it.last().status == QuoteState.Status.STREAMING })
    }

    @Test fun aRefusedStreamHoldsTheOtherChartsToo() {
        val desk = streams()
        desk.http.stream = { socket -> desk.http.later(200) { socket.refuse(429, "240") } }
        desk.run(230)
        assertEquals(8, desk.http.streams.size)
        assertEquals(8, desk.http.asked.size)
        desk.http.stream = { socket -> desk.http.later(200) { socket.open() } }
        desk.run(30)
        assertTrue(desk.states.all { it.last().status == QuoteState.Status.STREAMING })
    }

    @Test fun slowAnswersAreNeverAskedForTwice() {
        val (desk, _) = stock({ it.at(monday, 11) })
        desk.http.latency = 11_000
        repeat(8) { desk.open(Series(Instrument("YAHOO", "ROW$it"), Interval.MINUTE)) }
        desk.run(600)
        assertTrue(desk.http.asked.size <= 8 * (600 / 41 + 1))
        assertTrue(desk.states.all { it.last().status == QuoteState.Status.DELAYED })
    }

    /** Run with `-e performance 1`. Prints what the provider sees when things go wrong. */
    @Test fun costOfTroubleWithEightCharts() {
        Assume.assumeTrue(performance)
        fun report(label: String, desk: Desk) = println("TROUBLE %-34s requests %d, refused %d, wire KB %.0f, streams %d, peak requests/s %d, peak streams/s %d".format(
            label, desk.http.asked.size, desk.refused().size, desk.http.asked.sumOf { it.reply!!.bytes } / 1000.0, desk.http.streams.size,
            desk.http.peak(1000), desk.http.peak(1000, desk.http.streams)))
        report("429, wait 900 s, over 20 min", refusal("900", 890).also { it.run(1200) })
        report("429 for 50 min, no time, over 60", refusal(null, 3000).also { it.run(3600) })
        report("drop after one candle, 5 min", streams().also { desk ->
            desk.http.stream = { socket ->
                desk.http.later(200) { socket.open() }
                desk.http.later(400) { repeat(8) { socket.say(trade(it)) } }
                desk.http.later(900) { socket.drop() }
            }
            desk.run(300)
        })
        report("all drop once, then stay, 5 min", streams().also { desk ->
            val sockets = mutableListOf<FakeProvider.Socket>()
            desk.http.stream = { socket -> sockets.add(socket); desk.http.later(200) { socket.open() } }
            desk.run(60)
            desk.http.asked.clear()
            desk.http.streams.clear()
            sockets.toList().forEach { it.drop() }
            desk.run(300)
        })
        report("answers take 11 s, over 10 min", stock({ it.at(monday, 11) }).first.also { desk ->
            desk.http.latency = 11_000
            repeat(8) { desk.open(Series(Instrument("YAHOO", "ROW$it"), Interval.MINUTE)) }
            desk.run(600)
        })
        report("no network for 5 of 15 min", run {
            lateinit var yahoo: FakeYahoo
            val at = FakeYahoo(0, VirtualTime(0)).at(monday, 11)
            Desk(at) { if (now in at + 100 until at + 400) FakeProvider.Reply("", lost = true) else yahoo.answer(it) }.also { desk ->
                yahoo = FakeYahoo(5, desk.time)
                repeat(8) { desk.open(Series(Instrument("YAHOO", "ROW$it"), Interval.MINUTE)) }
                desk.run(900)
            }
        })
    }

    /** Run with `-e performance 1`. Prints requests, bytes and parse work per chart-hour, and how many times
     * less that is than a complete page on every refresh, which is what the app asked for before. */
    @Test fun costOfAnOpenChart() {
        Assume.assumeTrue(performance)
        for ((interval, extended) in listOf(Interval.MINUTE to false, Interval.MINUTE to true, Interval.HOUR to false,
            Interval.DAY to false, Interval.WEEK to false)) for ((label, day, hour) in listOf(
                Triple("open", monday, 11), Triple("shut", monday.plusDays(5), 11))) for (charts in listOf(1, 8)) {
            val (desk, yahoo) = stock({ it.at(day, hour) })
            val hours = if (extended) Hours.EXTENDED else Hours.REGULAR
            repeat(charts) { desk.open(Series(Instrument("YAHOO", "ROW$it"), interval, hours)) }
            desk.run(30)
            desk.http.asked.clear()
            desk.run(3600)
            val asked = desk.http.asked
            val chartHours = charts.toDouble()
            val bodies = asked.map { it.reply!!.body }
            val chart = Series(Instrument("YAHOO", "ROW0"), interval, hours)
            val own = asked.filter { it.url.pathSegments.last() == "ROW0" }.map { it.reply!!.body }
            own.forEach { Quotes.parse(chart, it, desk.now) }
            val started = System.nanoTime()
            own.forEach { Quotes.parse(chart, it, desk.now) }
            val parse = (System.nanoTime() - started) / 1e6
            // The same hour again, with the pause and the page of before.
            val end = desk.time.millis
            val pause = (if (interval.intraday) 30_000L else 90_000L) + desk.http.latency
            val before = (end - 3_600_000 until end step pause).map { at ->
                desk.time.millis = at
                yahoo.answer(Quotes.page(chart, at / 1000, null))
            }
            val wire = asked.sumOf { it.reply!!.bytes } / chartHours
            val old = before.sumOf { it.bytes }.toDouble()
            println("BEFORE %-4s %-5s %s x%d: requests/h %d, wire KB/h %.1f, json KB/h %.0f, now %.1f times less on the wire, %.1f times less json".format(
                interval.label, if (extended) "ext" else "reg", label, charts, before.size, old / 1000,
                before.sumOf { it.body.length } / 1000.0, old / wire,
                before.sumOf { it.body.length } * chartHours / bodies.sumOf { it.length }))
            println("COST %-4s %-5s %s x%d: requests/h %.1f, wire KB/h %.1f, json KB/h %.0f, parse ms/h %.1f, peak/s %d".format(
                interval.label, if (extended) "ext" else "reg", label, charts, asked.size / chartHours, asked.sumOf { it.reply!!.bytes } / chartHours / 1000,
                bodies.sumOf { it.length } / chartHours / 1000, parse, desk.http.peak(1000)))
        }
    }
}
