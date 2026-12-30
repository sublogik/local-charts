package com.sublogik.localcharts.link

import android.os.Bundle
import android.os.SystemClock
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

/** The phone's whole link against the PC's real code. `android/lab` runs that on the computer beside the
 * emulator; without it these tests are skipped. */
class LinkLabTest {
    private val runner = InstrumentationRegistry.getInstrumentation()
    private val root = File(runner.targetContext.cacheDir, "qa-link-" + UUID.randomUUID())
    private val alias = "qa.link." + UUID.randomUUID()

    private fun lab(path: String) = ask(31900, path)
    private fun line(path: String) = ask(31881, path)
    private fun view() = JSONObject(lab("view"))

    /** One phone: everything but the screens. */
    private inner class Phone(name: String = "one") : AutoCloseable {
        val loop = LinkThread()
        val disk = Executors.newSingleThreadExecutor()
        val dialer = Dialer(loop, null)
        val vault = Vault(File(root, name), alias + name)
        val shelf = LinkCache(File(root, "$name-candles"))
        @Volatile var view = LinkView()
        val shown = ConcurrentHashMap<String, QuoteState>()
        val firsts = ConcurrentHashMap<String, Long>()
        val lives = ConcurrentHashMap<String, Long>()
        /** What each chart said, and when. */
        val told = java.util.concurrent.ConcurrentLinkedQueue<String>()
        val link = PcLink(loop, dialer, vault, shelf, { disk.execute(it) }, { it() }, "test", { "Lab phone $name" })

        init {
            link.watcher = { view = it }
            link.sink = {
                if (shown.put(it.series.key, it)?.note?.say != it.note?.say) {
                    told.add("${SystemClock.elapsedRealtime() % 1_000_000} ${it.series.instrument.ticker} ${it.note?.say}")
                }
                if (it.history != null) firsts.putIfAbsent(it.series.key, SystemClock.elapsedRealtime())
                if (it.note?.say == Say.LIVE) lives.putIfAbsent(it.series.key, SystemClock.elapsedRealtime())
            }
            link.start()
            link.network(true, false)
            link.foreground(true)
        }

        fun note(series: Series) = shown[series.key]?.note?.say
        fun bars(series: Series) = shown[series.key]?.history?.bars.orEmpty()
        fun add(address: String = "$HOST;31880"): Phone {
            pair(lab("code=$address"))
            until("the PC asks") { view().getString("code") == "asking" }
            assertTrue(view.pairing!!.sent)
            assertEquals(view.pairing!!.check, view().getString("check"))
            lab("allow")
            until("added") { view.pairing?.result == Pairing.Result.DONE }
            return this
        }
        fun pair(text: String) {
            link.cancelPairing()
            // The last result is not taken for this one's.
            until("cancelled") { view.pairing == null }
            link.pair((PairingCode.read(text) as PairingCode.Read.Good).code)
        }
        fun ends(text: String, then: () -> Unit = {}): Pairing.Result? {
            pair(text)
            until("begun") { view.pairing != null }
            then()
            until("a result", 20_000) { view.pairing?.result != null }
            return view.pairing!!.result
        }
        override fun close() {
            link.close()
            loop.post { dialer.close(); disk.shutdown(); loop.close() }
        }
    }

    private val phones = mutableListOf<Phone>()
    private fun phone(name: String = "one") = Phone(name).also(phones::add)

    private fun until(what: String, ms: Long = 8_000, check: () -> Boolean): Long {
        val from = SystemClock.elapsedRealtime()
        while (!check()) {
            if (SystemClock.elapsedRealtime() - from > ms) throw AssertionError("not in time: $what; " +
                phones.joinToString { p -> "${p.view.phase} ${p.view.trouble} ${p.shown.values.map { "${it.series.key} ${it.note}" }}" })
            Thread.sleep(5)
        }
        return SystemClock.elapsedRealtime() - from
    }

    private fun report(text: String) = runner.sendStatus(0, Bundle().apply { putString("measured", text) })

    @Before fun begin() {
        assumeTrue("no lab", labWanted() && try { lab("open") == "ok" && line("bytes").isNotEmpty() } catch (_: java.io.IOException) { false })
        for (path in listOf("remove", "endcode", "gateway=connected", "taken=0", "delayed=0", "silent=0", "market=open", "room=40",
            "slow=40", "split=1", "fail=", "tws=back")) lab(path)
        line("delay=0")
        line("stall=0")
    }

    @After fun end() {
        phones.forEach { it.close() }
        phones.forEach { it.vault.wipe() }
        root.deleteRecursively()
    }

    private fun share(symbol: String, interval: Interval = Interval.MINUTE, hours: Hours = Hours.REGULAR) =
        Series(Instrument("IBKR", symbol), interval, hours)
    private val eight = listOf(share("AAPL"), share("AMD"), share("NVDA", Interval.FIVE, Hours.EXTENDED), share("MSFT", Interval.HOUR, Hours.ALL),
        share("TSLA", Interval.DAY), share("SPY", Interval.DAY, Hours.EXTENDED_DAYS), share("MES@CME.USD.CONTFUT.1", Interval.FIVE),
        share("EUR.USD@IDEALPRO.USD.CASH.12087792", Interval.WEEK))

    @Test fun everyWayThatPairingEnds() {
        val phone = phone()
        phone.add()
        assertEquals(1, view().getJSONArray("phones").length())
        phone.link.remove {}
        until("removed") { !phone.view.paired }
        lab("remove")

        val code = lab("code=$HOST")
        assertEquals("refused", Pairing.Result.NOT_ALLOWED, phone.ends(code) {
            until("the PC asks") { view().getString("code") == "asking" }
            Thread.sleep(4_100)
            lab("deny")
        })
        assertEquals("used", Pairing.Result.DEAD, phone.ends(code))
        val old = lab("code=$HOST")
        lab("code=$HOST")
        assertEquals("replaced", Pairing.Result.DEAD, phone.ends(old))
        lab("endcode")
        val gone = lab("code=$HOST")
        lab("close")
        assertEquals("the app is not open", Pairing.Result.UNREACHABLE, phone.ends(gone))
        assertFalse(phone.view.paired)
    }

    @Test fun anotherCertificateIsSentNothing() {
        val phone = phone().add()
        phone.link.hold(true)
        until("connected") { phone.view.phase == Phase.OPEN }
        lab("close"); lab("identity"); lab("open")
        val code = lab("code=$HOST")
        val wrong = code.split('.').toMutableList().also { it[2] = PairingCode.write(ByteArray(32) { 1 }) }.joinToString(".")
        until("not found") { phone.view.trouble != null && phone.view.phase == Phase.WAITING }
        Thread.sleep(4_000)
        assertNotEquals(Phase.OPEN, phone.view.phase)
        assertEquals(Pairing.Result.OTHER, phone("two").ends(wrong))
        assertEquals("the PC never saw a request with the code", "waiting", view().getString("code"))
    }

    @Test fun eightChartsAtEverySpeed() {
        var phone = phone().add()
        for (delay in listOf(0, 60, 520)) {
            for (saved in listOf(false, true)) {
                // The app as it starts: nothing in memory, and candles on the storage or not.
                phone.link.foreground(false)
                until("closed", 20_000) { phone.view.phase == Phase.ASLEEP }
                line("delay=$delay")
                val written = java.util.concurrent.CountDownLatch(1)
                phone.disk.execute(written::countDown)
                written.await()
                phone = phone()
                if (!saved) phone.shelf.wipe()
                until("loaded") { phone.view.paired }
                val before = line("bytes").split(' ').map(String::toLong)
                val from = SystemClock.elapsedRealtime()
                phone.link.display(eight)
                until("eight live charts", 20_000) { phone.lives.size == 8 }
                val after = line("bytes").split(' ').map(String::toLong)
                report("delay $delay ms, ${if (saved) "with" else "without"} saved candles: first candles ${phone.firsts.values.min() - from} ms, " +
                    "8 charts live ${phone.lives.values.max() - from} ms, ${(after[0] - before[0]) / 1024} KB in, " +
                    "${(after[1] - before[1]) / 1024} KB out, ${after[2] - before[2]} connection")
                assertEquals("one connection", 1L, after[2] - before[2])
                if (phone.lives.values.max() - from > 4_000) report("slow, from ${from % 1_000_000}: ${phone.told}")
                Thread.sleep(300)
            }
            phone.told.clear()
            line("cut")
            val back = until("lost") { eight.all { phone.note(it) != Say.LIVE } } + until("back", 15_000) { eight.all { phone.note(it) == Say.LIVE } }
            report("delay $delay ms: live again $back ms after the connection broke")
            if (back > 5_000) report("slow: ${phone.told}")
        }
        for (series in eight) {
            val truth = JSONArray(lab("candles=${series.instrument.symbol};${series.interval.wire};${series.shown.wire}"))
            val times = (0 until truth.length()).associate { truth.getJSONArray(it).let { row -> row.getLong(0) / 1000 to row.getDouble(1) } }
            val held = phone.bars(series)
            assertTrue(series.key, held.size >= 300)
            // The PC sends prices with fewer digits than the market made up.
            for (bar in held.dropLast(1)) assertEquals(series.key, times.getValue(bar.time), bar.open, 0.006)
        }
    }

    /** The night of the exchanges is not the one with every venue, and the PC says what the market is. */
    @Test fun theExchangesNightAndTheNameComeFromThePc() {
        val phone = phone().add()
        val told = ConcurrentHashMap<String, About>()
        phone.link.told = { symbol, about -> if (about.name != null) told[symbol] = about }
        val nights = listOf(share("AAPL", hours = Hours.EXCHANGES), share("AAPL", hours = Hours.ALL))
        phone.link.display(nights)
        until("live") { nights.all { phone.note(it) == Say.LIVE } }
        assertEquals(listOf(Hours.EXCHANGES, Hours.ALL), nights.map { phone.shown[it.key]!!.hours })
        until("named") { nights.all { phone.shown[it.key]!!.history!!.venue == "NASDAQ" } }
        assertEquals("Apple Inc.", told["AAPL"]?.name)
        assertEquals(2, phone.shown[nights[0].key]!!.history!!.decimals)
        // The app as it starts again shows it before the PC answers.
        phone.link.foreground(false)
        until("closed", 20_000) { phone.view.phase == Phase.ASLEEP }
        val written = java.util.concurrent.CountDownLatch(1)
        phone.disk.execute(written::countDown)
        written.await()
        assertEquals("NASDAQ", phone.shelf.read(nights[0])!!.history.venue)
    }

    @Test fun thePcsAppClosesAndOpensAgain() {
        val phone = phone().add(HOST)
        val chart = share("AAPL")
        phone.link.display(listOf(chart))
        until("live") { phone.note(chart) == Say.LIVE }
        lab("close")
        until("said") { phone.note(chart) == Say.APP_CLOSED }
        assertTrue(phone.bars(chart).size >= 300)
        Thread.sleep(5_000)
        // The emulator can take longer than a phone waits to say that nothing listens on the computer.
        assertTrue("${phone.note(chart)}", phone.note(chart) in listOf(Say.APP_CLOSED, Say.UNREACHABLE))
        lab("open")
        report("live ${until("live again", 12_000) { phone.note(chart) == Say.LIVE }} ms after the PC's app opened")
    }

    @Test fun theGatewayAndIbkrComeAndGo() {
        val phone = phone().add()
        val chart = share("AAPL")
        phone.link.display(listOf(chart))
        until("live") { phone.note(chart) == Say.LIVE }
        for ((path, expected) in listOf("gateway=closed" to Say.GATEWAY_CLOSED, "gateway=signed_out" to Say.GATEWAY_SIGNED_OUT,
            "gateway=connected" to Say.LIVE, "taken=1" to Say.TAKEN, "taken=0" to Say.LIVE, "delayed=1" to Say.DELAYED,
            "delayed=0" to Say.LIVE, "silent=1" to Say.SILENT, "market=closed" to Say.SHUT, "market=" to Say.LAST, "market=open" to Say.SILENT,
            "silent=0" to Say.LIVE)) {
            lab(path)
            val ms = until(path, 75_000) { phone.note(chart) == expected }
            if (expected == Say.LIVE || expected == Say.TAKEN) report("$path: $expected after $ms ms")
            assertTrue("the candles stay", phone.bars(chart).size >= 300)
        }
    }

    @Test fun whatIbkrDoesNotHaveIsSaid() {
        val phone = phone().add()
        for ((fail, expected) in listOf("unknown" to Say.UNKNOWN_SYMBOL, "plan" to Say.NO_PERMISSION, "nodata" to Say.NO_DATA)) {
            lab("fail=$fail")
            val chart = share("Z$fail".uppercase())
            phone.link.display(listOf(chart))
            until(fail, 15_000) { phone.note(chart) == expected }
            lab("fail=")
            // The PC looks once a second. Asked again before that, it gives the answer it has.
            Thread.sleep(2_500)
            phone.link.display(listOf(chart), force = true)
            until("$fail is over", 75_000) { phone.note(chart) == Say.LIVE }
        }
        lab("fail=rate")
        val chart = share("ZRATE")
        phone.link.display(listOf(chart))
        until("waits") { phone.note(chart) == Say.PAUSED }
        lab("fail=")
        until("opens by itself", 90_000) { phone.note(chart) == Say.LIVE }
    }

    @Test fun pagesBackToTheStartAndDropsWhatASplitChanged() {
        val phone = phone().add()
        val chart = share("AAPL", Interval.FIVE)
        phone.link.display(listOf(chart))
        until("live") { phone.note(chart) == Say.LIVE }
        var size = phone.bars(chart).size
        var pages = 0
        while (true) {
            phone.link.older(chart)
            until("asked") { phone.shown[chart.key]!!.older || phone.bars(chart).size > size }
            until("page") { !phone.shown[chart.key]!!.older }
            if (phone.bars(chart).size == size) break
            size = phone.bars(chart).size
            if (++pages > 8) break
            if (size >= 2_300) break
        }
        // One more for every five minutes that the lab has run.
        assertTrue("$size candles", size in 2_300..2_400)
        val bars = phone.bars(chart)
        assertTrue(bars.zipWithNext().all { (a, b) -> a.time < b.time })
        lab("split=0.5")
        lab("close"); lab("open")
        until("half the price", 20_000) { phone.note(chart) == Say.LIVE && phone.bars(chart).first().time != bars.first().time }
        assertTrue("no candle from before the split", phone.bars(chart).maxOf { it.high } < bars.minOf { it.low })
    }

    @Test fun searchesOnThePc() {
        val phone = phone().add()
        lab("slow=400")
        phone.link.hold(true)
        val got = mutableListOf<Pair<List<Found>?, Note?>>()
        phone.link.search("app") { items, why -> got.add(items to why) }
        until("open") { phone.view.phase == Phase.OPEN }
        phone.link.search("e-mini") { items, why -> got.add(items to why) }
        until("found") { got.isNotEmpty() }
        assertEquals(listOf("MESH7", "MES"), got.single().first!!.map { it.ticker })
        val future = got.single().first!!.first()
        assertEquals(listOf("Micro E-mini S&P 500", "CME", "USD", "2027-03-19"), listOf(future.name, future.exchange, future.currency, future.expiry))
    }

    @Test fun removedOnThePc() {
        val phone = phone().add()
        val chart = share("AAPL")
        phone.link.display(listOf(chart))
        until("live") { phone.note(chart) == Say.LIVE }
        lab("remove")
        until("said") { phone.note(chart) == Say.REFUSED }
        phone.link.foreground(false)
        phone.link.foreground(true)
        Thread.sleep(2_000)
        assertEquals("not asked again", Say.REFUSED, phone.note(chart))
        phone.add()
        until("live", 10_000) { phone.note(chart) == Say.LIVE }
    }

    @Test fun aNetworkThatSwallowsEverythingIsNoticed() {
        val phone = phone().add()
        val chart = share("AAPL")
        phone.link.display(listOf(chart))
        until("live") { phone.note(chart) == Say.LIVE }
        line("stall=1")
        until("no longer live", 26_000) { phone.note(chart) != Say.LIVE }
        line("stall=0")
        until("live again", 20_000) { phone.note(chart) == Say.LIVE }
        line("stall=1")
        phone.link.network(true, true)
        val noticed = until("noticed", 2_500) { phone.note(chart) != Say.LIVE }
        line("stall=0")
        report("a dead line noticed $noticed ms after the network changed, live " +
            "${until("live again", 20_000) { phone.note(chart) == Say.LIVE }} ms after it passed traffic again")
    }

    @Test fun theBackgroundIsSilent() {
        val phone = phone().add()
        phone.link.display(eight)
        until("live", 10_000) { eight.all { phone.note(it) == Say.LIVE } }
        val before = line("bytes").split(' ')[0].toLong()
        Thread.sleep(10_000)
        report("8 live charts: ${(line("bytes").split(' ')[0].toLong() - before) / 10} bytes a second in")
        phone.link.foreground(false)
        until("closed", 17_000) { phone.view.phase == Phase.ASLEEP }
        until("the PC knows") { !view().getJSONArray("phones").getJSONObject(0).getBoolean("connected") }
        val quiet = line("bytes")
        Thread.sleep(20_000)
        assertEquals("not a byte", quiet, line("bytes"))
        phone.link.foreground(true)
        until("live again", 10_000) { eight.all { phone.note(it) == Say.LIVE } }
        phone.link.foreground(false, now = true)
        until("closed at once when the screen is off", 500) { phone.view.phase == Phase.ASLEEP }
    }
}
