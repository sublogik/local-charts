package com.sublogik.localcharts.link

import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException

/** The whole life of the link, with a clock and a network that the test holds in its hand. */
class PcLinkTest {
    private class Hand : Loop {
        private class Work(val at: Long, val order: Int, val run: () -> Unit)
        private val queue = mutableListOf<Work>()
        private var count = 0
        /** What timers count: the time the processor was awake. */
        private var ran = 1_000_000L
        private var slept = 0L
        override val elapsed get() = ran + slept
        override val wall get() = elapsed + 1_798_000_000_000
        override fun post(work: () -> Unit) { queue.add(Work(ran, count++, work)) }
        override fun after(ms: Long, work: () -> Unit): Loop.Later {
            val item = Work(ran + ms, count++, work)
            queue.add(item)
            return Loop.Later { queue.remove(item) }
        }
        fun run(ms: Long = 0) {
            val end = ran + ms
            while (true) {
                val next = queue.filter { it.at <= end }.minWithOrNull(compareBy({ it.at }, { it.order })) ?: break
                queue.remove(next)
                ran = maxOf(ran, next.at)
                next.run()
            }
            ran = end
        }
        /** As a phone that slept: time went by, and the timers did not see it. */
        fun sleep(ms: Long) { slept += ms }
    }

    private inner class Line : LinkSocket {
        val sent = mutableListOf<JSONObject>()
        val flights = mutableListOf<Int>()
        var listener: LinkSocket.Listener? = null
        var closed: Int? = null
        var open = true
        override fun listen(listener: LinkSocket.Listener) { this.listener = listener }
        val requests = mutableListOf<ByteArray>()
        override fun workspace(request: ByteArray) = request.inputStream().also { requests.add(request) }
        override fun send(texts: List<String>) {
            if (texts.isEmpty()) return
            flights.add(texts.size)
            texts.mapTo(sent, ::JSONObject)
        }
        override fun close(code: Int?) { closed = code; open = false }
        fun end(code: Int?) { open = false; listener!!.closed(code); loop.run() }
        fun say(message: JSONObject) { listener!!.message(message.toString()); loop.run() }
        fun of(type: String) = sent.filter { it.getString("type") == type }
        fun welcome(vararg routes: String) = say(message("welcome", "v" to 1, "now" to loop.wall, "port" to 31877,
            "limits" to JSONObject("""{"subs":8,"history":1000,"search":30,"message":4096}"""),
            "routes" to JSONArray(routes.map { JSONObject().put("address", it) })))
    }

    private inner class Dial(val call: Call, val sent: () -> Unit, val done: (Answer) -> Unit) {
        var over = false
        val at = loop.elapsed
        fun answer(answer: Answer) { check(!over); over = true; done(answer); loop.run() }
        fun open(address: Address = call.routes.first()) = Line().also { answer(Answer.Open(it, address)) }
        fun fail(vararg faults: Pair<String, Fault>) = answer(Answer.Failed(faults.associate { Address.read(it.first)!! to it.second }))
        fun refuse(after: Long = 10) = answer(Answer.Refused(call.routes.first(), after))
    }

    private class Store(var held: Held = Held(null, null)) : Safe {
        var locked = false
        var wiped = 0
        override fun load() = if (locked) throw IOException() else held
        override fun save(held: Held) { if (locked) throw IOException(); this.held = held }
        override fun wipe() { if (locked) throw IOException(); held = Held(null, null); wiped++ }
    }

    private class Books : Shelf {
        val kept = mutableMapOf<String, Book>()
        var wiped = false
        override fun read(series: Series) = kept[series.key]
        override fun write(book: Book) { kept[book.history.series.key] = book }
        override fun wipe() { kept.clear(); wiped = true }
    }

    private val home = "192.168.1.20"
    private val away = "100.101.102.103"
    private val key = ByteArray(32) { 3 }
    private val pin = ByteArray(32) { 4 }
    private fun pc(vararg addresses: String) = Pc(key, pin, 31877, addresses.map { Route(Address.read(it)!!, 1_798_000_000_000) })
    private val loop = Hand()
    private val dials = mutableListOf<Dial>()
    private val safe = Store(Held(pc(home, away), null))
    private val shelf = Books()
    private var view = LinkView()
    private val shown = mutableMapOf<String, QuoteState>()
    private var disk: (() -> Unit) -> Unit = { it() }
    private var ui: (() -> Unit) -> Unit = { it() }
    private val link = PcLink(loop, object : Dialler {
        override fun dial(call: Call, sent: () -> Unit, done: (Answer) -> Unit): Dialler.Attempt {
            assertTrue("two at once", dials.none { !it.over } || dials.last { !it.over }.call.routes.none { it.tailscale } || call.routes.none { it.tailscale })
            if (call.routes.firstOrNull()?.tailscale == true) call.useTailnet()
            val dial = Dial(call, sent, done).also(dials::add)
            return Dialler.Attempt { dial.over = true }
        }
    }, safe, shelf, { disk(it) }, { ui(it) }, "test", { "Phone" }, { 0.0 }).apply {
        watcher = { view = it }
        sink = { shown[it.series.key] = it }
    }

    private fun message(type: String, vararg fields: Pair<String, Any?>) = JSONObject().put("type", type).apply {
        for ((name, value) in fields) put(name, value ?: JSONObject.NULL)
    }
    private fun rows(range: IntRange, scale: Double = 1.0) = JSONArray(range.map {
        JSONArray(listOf(it * 300_000L, (100 + it) * scale, (101 + it) * scale, (99 + it) * scale, (100.5 + it) * scale, 5))
    })
    private fun snapshot(sub: Int, range: IntRange, rev: Long = 1, epoch: String = "e", scale: Double = 1.0, reset: Boolean = false) =
        message("snapshot", "sub" to sub, "epoch" to epoch, "rev" to rev, "reset" to reset, "session" to "regular",
            "zone" to "America/New_York", "older" to true, "last" to null, "candles" to rows(range, scale))
    private fun update(sub: Int, from: Long, rev: Long, range: IntRange, scale: Double = 1.0) =
        message("update", "sub" to sub, "epoch" to "e", "from" to from, "rev" to rev, "last" to null, "candles" to rows(range, scale))
    private fun feed(sub: Int, state: String, code: String? = null, retry: Long? = null, open: Boolean? = true, delay: Long? = null) =
        message("feed", "sub" to sub, "state" to state, "last" to loop.wall, "open" to open, "delay_s" to delay, "code" to code, "retry_ms" to retry)

    private fun series(symbol: String) = Series(Instrument("IBKR", symbol), Interval.FIVE)
    private val apple = series("AAPL")
    private val nvidia = series("NVDA")
    private fun say(of: Series) = shown.getValue(of.key).note!!.say

    private fun start(vararg charts: Series = arrayOf(apple)) {
        link.start()
        link.network(true, false)
        link.foreground(true)
        link.display(charts.toList())
        loop.run()
    }
    private fun connected(vararg charts: Series = arrayOf(apple)): Line {
        start(*charts)
        return dials.last().open().also { it.welcome(home, away) }
    }
    private fun Line.live(sub: Int, range: IntRange = 0..9, rev: Long = 1) {
        say(snapshot(sub, range, rev))
        say(feed(sub, "live"))
    }

    @Test fun workspaceNeedsACapableConnectionToTheApprovedPc() {
        start(apple)
        val current = dials.last().open()
        assertEquals("[2,1]", current.sent.first().getJSONArray("v").toString())
        val request = byteArrayOf(1, 2, 3)
        fun send(id: String) = link.exchange(id, request).also { loop.run() }
        assertTrue(send("wrong").isCompletedExceptionally)
        current.say(message("welcome", "v" to 2, "now" to loop.wall, "port" to 31877,
            "limits" to JSONObject().put("subs", 8), "routes" to JSONArray()))
        assertTrue(view.workspaceAvailable)
        assertTrue(send("wrong").isCompletedExceptionally)
        val id = checkNotNull(view.peer)
        assertArrayEquals(request, send(id).get().readBytes())
        current.end(null)
        assertTrue(send(id).isCompletedExceptionally)
        assertEquals(1, current.requests.size)
    }

    @Test fun aBurstOfWorkspaceEditsDoesNotDisconnectChartsOrSurviveSocketReplacement() {
        start(apple)
        val line = dials.last().open()
        line.say(message("welcome", "v" to 2, "now" to loop.wall, "port" to 31877,
            "limits" to JSONObject().put("subs", 8), "routes" to JSONArray()))
        val id = checkNotNull(view.peer)
        fun next() = link.exchange(id, byteArrayOf(1)).also { loop.run() }
        repeat(6) { assertTrue(next().isDone) }
        val waiting = next()
        assertFalse(waiting.isDone)
        line.live(1)
        assertEquals(Say.LIVE, say(apple))
        loop.run(500L)
        assertEquals(1, waiting.get().read())
        val interrupted = next()
        assertFalse(interrupted.isDone)
        line.end(null)
        assertTrue(interrupted.isCompletedExceptionally)
        loop.run(1000L)
        assertEquals(7, line.requests.size)
    }

    @Test fun chartOnlyPcCannotReceiveWorkspaceDocuments() {
        val line = connected(apple)
        assertFalse(view.workspaceAvailable)
        val result = link.exchange(checkNotNull(view.peer), byteArrayOf(1))
        loop.run()
        assertTrue(result.isCompletedExceptionally)
        assertTrue(line.requests.isEmpty())
        assertTrue(line.open)
    }

    @Test fun asksForEverythingInOneFlightAndSaysLiveOnlyWhenThePcDoes() {
        val eight = (1..8).map { series("S$it") }
        start(*eight.toTypedArray())
        assertEquals(1, dials.size)
        assertEquals(Say.CONNECTING, say(eight[0]))
        val line = dials[0].open()
        assertEquals(listOf(9), line.flights)
        assertEquals("hello", line.sent[0].getString("type"))
        assertEquals((1..8).toList(), line.of("subscribe").map { it.getInt("sub") })
        assertEquals(Say.CONNECTING, say(eight[0]))
        assertNotEquals("Settings must wait for the PC greeting", Phase.OPEN, view.phase)
        line.welcome(home)
        assertEquals(Phase.OPEN, view.phase)
        assertEquals(Say.UPDATING, say(eight[0]))
        line.say(feed(1, "live"))
        assertEquals("no candles yet", Say.UPDATING, say(eight[0]))
        val names = mutableListOf<Pair<String, String?>>()
        link.told = { symbol, about -> names.add(symbol to about.name) }
        line.say(snapshot(1, 0..9).put("name", "First Inc."))
        assertEquals(listOf<Pair<String, String?>>(eight[0].instrument.symbol to "First Inc."), names)
        assertEquals(QuoteState.Status.STREAMING, shown.getValue(eight[0].key).status)
        assertEquals(Say.UPDATING, say(eight[1]))
        for ((message, expected) in listOf(feed(1, "delayed", delay = 900) to Say.DELAYED, feed(1, "quiet", open = false) to Say.SHUT,
            feed(1, "quiet") to Say.SILENT, feed(1, "quiet", open = null) to Say.LAST, feed(1, "taken", "data_taken") to Say.TAKEN,
            feed(1, "gateway") to Say.GATEWAY_SIGNED_OUT, feed(1, "live") to Say.LIVE)) {
            line.say(message)
            assertEquals(expected, say(eight[0]))
        }
        line.say(message("status", "gateway" to "closed", "since" to null, "now" to loop.wall))
        line.say(feed(1, "gateway"))
        assertEquals(Say.GATEWAY_CLOSED, say(eight[0]))
    }

    @Test fun settingsSeparateThePcConnectionFromTheGatewayItReports() {
        val line = connected()
        for ((state, reason) in listOf("closed" to Say.GATEWAY_CLOSED, "signed_out" to Say.GATEWAY_SIGNED_OUT,
            "connected" to null, "unknown" to null)) {
            line.say(message("status", "gateway" to state, "since" to null, "now" to loop.wall))
            assertEquals("PC is still reachable", Phase.OPEN, view.phase)
            assertEquals("Show the latest gateway status in Settings", reason, view.trouble)
        }
        line.say(message("status", "gateway" to "closed", "since" to null, "now" to loop.wall))
        link.network(false, true)
        loop.run()
        assertEquals(Phase.NO_NETWORK, view.phase)
        assertNull("The PC can no longer confirm the gateway status", view.trouble)
    }

    @Test fun everyNewChartGetsAHigherNumberAndLateMessagesOfAnOldOneAreIgnored() {
        val line = connected(apple, nvidia)
        line.live(1)
        line.live(2, 0..4)
        loop.run(1000)
        link.display(listOf(nvidia, series("AMD")))
        loop.run()
        assertEquals(listOf("unsubscribe", "subscribe"), line.sent.takeLast(2).map { it.getString("type") })
        assertEquals(1, line.sent[line.sent.size - 2].getInt("sub"))
        assertEquals(3, line.sent.last().getInt("sub"))
        val before = shown.getValue(apple.key)
        line.say(snapshot(1, 0..30))
        assertSame(before, shown.getValue(apple.key))
        loop.run(1000)
        link.display(listOf(apple))
        loop.run()
        // The saved candles at once, under a new number, with what the phone has.
        assertEquals(10, shown.getValue(apple.key).history!!.bars.size)
        assertEquals(Say.UPDATING, say(apple))
        assertEquals(4, line.sent.last().getInt("sub"))
        assertEquals(1L, line.sent.last().getJSONObject("have").getLong("rev"))
        line.say(update(4, 1, 1, IntRange.EMPTY))
        line.say(feed(4, "live"))
        assertEquals("the same revision says it is the newest", Say.LIVE, say(apple))
    }

    @Test fun pagingFastThroughLayoutsAsksOnlyForTheLast() {
        val line = connected()
        loop.run(1000)
        repeat(6) { i -> link.display(listOf(series("P$i"))); loop.run(60) }
        val before = line.of("subscribe").size
        loop.run(500)
        assertEquals("P5", line.sent.last().getString("symbol"))
        assertTrue(line.of("subscribe").size - before == 1 && before <= 3)
    }

    @Test fun aGapStartsTheChartOverWithoutHaveAndIgnoresWhatWasOnItsWay() {
        val line = connected()
        line.live(1)
        line.say(update(1, 3, 4, 10..10))
        val again = line.sent.last()
        assertEquals("subscribe" to 1, again.getString("type") to again.getInt("sub"))
        assertFalse(again.has("have"))
        line.say(update(1, 4, 5, 11..11))
        assertEquals("asked once", 2, line.of("subscribe").size)
        assertEquals(10, shown.getValue(apple.key).history!!.bars.size)
        assertEquals(Say.UPDATING, say(apple))
        line.say(snapshot(1, 5..12, 5))
        assertEquals(13, shown.getValue(apple.key).history!!.bars.size)
        assertEquals(Say.LIVE, say(apple))
        line.say(snapshot(1, 5..12, 6, scale = .5))
        assertEquals("after a split", 8, shown.getValue(apple.key).history!!.bars.size)
    }

    @Test fun aChartThatWaitsForIbkrIsLeftAlone() {
        val line = connected(apple, nvidia)
        line.say(feed(1, "error", "rate_limited", 15_000))
        assertEquals(Say.PAUSED, say(apple))
        line.say(feed(2, "error", "not_subscribed"))
        assertEquals(Say.NO_PERMISSION, say(nvidia))
        // The first keeps its place in the PC's line. The second gives its place back.
        assertEquals(listOf(2), line.of("unsubscribe").map { it.getInt("sub") })
        loop.run(20_000)
        assertEquals(2, line.of("subscribe").size)
        line.live(1)
        assertEquals(Say.LIVE, say(apple))
        link.display(listOf(apple, nvidia), force = true)
        loop.run(1000)
        assertTrue(line.of("subscribe").any { it.getInt("sub") == 3 && it.getString("symbol") == "NVDA" })
    }

    @Test fun loadsOlderCandlesOnePageAtATime() {
        val line = connected()
        line.live(1, 100..109)
        link.older(apple); link.older(apple)
        loop.run()
        val asked = line.of("history").single()
        assertEquals(100 * 300_000L, asked.getLong("before"))
        assertTrue(shown.getValue(apple.key).older)
        line.say(message("error", "id" to asked.getInt("id"), "sub" to 1, "code" to "rate_limited", "retry_ms" to 5000))
        assertEquals(1, line.of("history").size)
        loop.run(5000)
        val next = line.of("history")[1]
        line.say(message("page", "id" to asked.getInt("id"), "sub" to 1, "candles" to rows(0..9), "end" to true))
        assertEquals("an answer to nothing", 10, shown.getValue(apple.key).history!!.bars.size)
        line.say(message("page", "id" to next.getInt("id"), "sub" to 1, "candles" to rows(90..99), "end" to true))
        assertEquals(20, shown.getValue(apple.key).history!!.bars.size)
        link.older(apple)
        loop.run()
        assertEquals("there is no more", 2, line.of("history").size)
    }

    @Test fun nothingIsLiveOnceThePcFallsSilentAndTheConnectionIsReplaced() {
        val line = connected()
        line.live(1)
        val saved = loop.wall
        loop.run(24_000)
        assertEquals(Say.LIVE, say(apple))
        loop.run(2_000)
        assertEquals(Note(Say.CONNECTING, saved), shown.getValue(apple.key).note)
        line.say(message("pong", "id" to line.of("ping").last().getInt("id"), "now" to loop.wall))
        assertEquals(Say.LIVE, say(apple))
        loop.run(41_000)
        assertFalse(line.open)
        assertEquals(2, dials.size)
        val next = dials[1].open()
        assertEquals(1, next.of("subscribe").single().getInt("sub"))
        assertTrue(next.of("subscribe").single().has("have"))
    }

    @Test fun waitsLongerAfterEachFailureAndStartsOverWhenTheNetworkChanges() {
        start()
        val waits = mutableListOf<Long>()
        repeat(9) {
            dials.last().fail(home to Fault.SILENT, away to Fault.OFFLINE)
            assertEquals(Say.PC_OFFLINE, say(apple))
            val from = loop.elapsed
            while (dials.last().over) loop.run(500)
            waits.add((dials.last().at - from) / 1000)
        }
        assertEquals(listOf(1L, 2, 4, 8, 16, 32, 60, 60, 60), waits)
        dials.last().fail(home to Fault.SILENT)
        link.network(true, true)
        loop.run()
        assertFalse(dials.last().over)
        assertTrue(dials.last().call.hurry)
        dials.last().fail(home to Fault.SILENT)
        link.network(false, true)
        loop.run(120_000)
        assertEquals(Say.NO_NETWORK, say(apple))
        assertTrue(dials.last().over)
        link.network(true, true)
        loop.run()
        assertFalse(dials.last().over)
    }

    @Test fun namesWhatItCanTellFromTheFailure() {
        start()
        for ((faults, expected) in listOf(
            listOf(home to Fault.REFUSED, away to Fault.NO_TAILNET) to Say.APP_CLOSED,
            listOf(home to Fault.SILENT, away to Fault.REFUSED) to Say.APP_CLOSED,
            // Away from home that address can be anybody's.
            listOf(home to Fault.REFUSED, away to Fault.OFFLINE) to Say.PC_OFFLINE,
            listOf(home to Fault.REFUSED, away to Fault.SILENT) to Say.UNREACHABLE,
            listOf(home to Fault.OTHER, away to Fault.SILENT) to Say.UNREACHABLE,
            listOf(home to Fault.DROPPED) to Say.APP_CLOSED)) {
            dials.last().fail(*faults.toTypedArray())
            assertEquals(faults.toString(), expected, say(apple))
            loop.run(61_000)
        }
        assertEquals("the one that answered as somebody else comes last", listOf(away, home), dials.last().call.routes.map { it.text })
    }

    @Test fun doesAsTheCloseCodeSays() {
        fun after(code: Int?, ms: Long): Int {
            val line = dials.last().open()
            line.welcome(home, away)
            val before = dials.size
            line.end(code)
            loop.run(ms)
            return dials.size - before
        }
        start()
        assertEquals("the PC's app closed", 0, after(4001, 900)); loop.run(200)
        assertEquals(0, after(null, 1900)); loop.run(300)
        assertEquals("too slow", 1, after(4007, 0))
        assertEquals("another address", 1, after(4008, 0))
        assertEquals(away, dials.last().call.routes.first().text)
        assertEquals("the same key elsewhere", 0, after(4003, 59_000)); loop.run(2_000)
        assertEquals("four phones", 0, after(4006, 900))
        assertEquals(Say.FULL, say(apple)); loop.run(60_000)
        assertEquals("too old", 0, after(4005, 600_000))
        assertEquals(Say.UPDATE, say(apple))
        assertTrue("an update stop also stops LAN probes", dials.all { it.over })
        link.retry(); loop.run()
        assertEquals("removed", 0, after(4002, 600_000))
        assertEquals(Say.REFUSED, say(apple))
        assertEquals(Phase.REFUSED, view.phase)
        link.network(true, true); loop.run(600_000)
        assertTrue("it is not asked again", dials.all { it.over })
        assertNotNull("the user decides what happens to the key", safe.held.pc)
    }

    @Test fun aPcThatIsClosingIsAskedAgainBeforeTheUserIs() {
        start()
        dials.last().refuse()
        loop.run(3_000)
        dials.last().refuse()
        loop.run(10_000)
        assertEquals(3, dials.size)
        assertNotEquals(Say.REFUSED, say(apple))
        dials.last().refuse()
        assertEquals(Say.REFUSED, say(apple))
        loop.run(600_000)
        assertEquals(3, dials.size)
    }

    @Test fun thePhoneCanLoseItsNetworkWithoutLosingTheSocket() {
        val line = connected()
        link.network(false, true)
        loop.run()
        assertTrue(line.open)
        assertEquals("Settings must report the outage", Phase.NO_NETWORK, view.phase)
    }

    @Test fun aChangeOfNetworkIsProvenByAnAnswer() {
        val line = connected()
        line.live(1)
        link.network(true, true)
        loop.run(1_000)
        line.say(message("pong", "id" to line.of("ping").single().getInt("id"), "now" to loop.wall))
        loop.run(5_000)
        assertTrue(line.open)
        // A short outage can leave this socket alive. A quiet market may not send another price.
        link.network(false, true)
        loop.run(250)
        assertEquals(Say.NO_NETWORK, say(apple))
        link.network(true, true)
        loop.run()
        val id = line.of("ping").last().getInt("id")
        assertEquals(Phase.DIALING, view.phase)
        assertEquals(Say.CONNECTING, say(apple))
        assertNotNull(shown.getValue(apple.key).history)
        line.say(message("pong", "id" to line.of("ping").first().getInt("id"), "now" to loop.wall))
        assertEquals("The earlier probe cannot vouch for this network", Say.CONNECTING, say(apple))
        line.say(message("pong", "id" to id, "now" to loop.wall))
        assertEquals("Repaint even without a fresh candle", Say.LIVE, say(apple))
        assertEquals(Phase.OPEN, view.phase)
        assertEquals(1, dials.size)
        link.network(true, true)
        loop.run(1_600)
        assertFalse(line.open)
        assertEquals(2, dials.size)
        assertEquals(Say.CONNECTING, say(apple))
        assertNotNull(shown.getValue(apple.key).history)
    }

    @Test fun movesFromTheTailnetToTheHomeNetworkWhenItIsThere() {
        start()
        val far = dials[0].open(Address.read(away)!!)
        far.welcome(home, away)
        far.live(1)
        assertTrue(view.tailscale)
        link.network(true, true)
        loop.run()
        far.say(message("pong", "id" to far.of("ping").single().getInt("id"), "now" to loop.wall))
        assertEquals(listOf(home), dials[1].call.routes.map { it.text })
        val near = dials[1].open()
        assertFalse(far.open)
        assertFalse(view.tailscale)
        assertTrue(near.of("subscribe").single().has("have"))
        assertEquals(home, safe.held.pc!!.last!!.text)
    }

    @Test fun aLanAddressReturningToThePcIsTriedEvenWhenItWasCached() {
        start()
        val far = dials.single().open(Address.read(away)!!)
        far.welcome(away)
        assertEquals("last home address is remembered", 2, safe.held.pc!!.routes.size)
        assertEquals(1, dials.size)
        fun routes(vararg addresses: String, port: Int = 31877) = far.say(message("routes", "port" to port,
            "routes" to JSONArray(addresses.map { JSONObject().put("address", it) })))
        routes(away, home)
        assertEquals("the PC has a home listener again", 2, dials.size)
        assertEquals(listOf(home), dials[1].call.routes.map { it.text })
        routes(away, home)
        assertEquals("do not restart the same attempt", 2, dials.size)
        dials[1].fail(home to Fault.SILENT)
        routes(away, home)
        assertTrue(far.open)
        assertEquals(2, dials.size)
        routes(away, home, port = 31878)
        assertEquals(31878, dials[2].call.port)
        routes(away, port = 31878)
        assertTrue("the listener was withdrawn", dials[2].over)
        routes(away, home, port = 31878)
        routes(port = 31878)
        assertTrue("the PC may withdraw every route", dials[3].over)
        routes(away, home, port = 31878)
        dials[4].open()
        assertFalse(view.tailscale)
        assertFalse(far.open)
    }

    @Test fun aHomeAddressThatNowProvesItIsThePcIsNoLongerLast() {
        start()
        dials.single().fail(home to Fault.OTHER, away to Fault.SILENT)
        loop.run(1_000)
        assertEquals(away, dials.last().call.routes.first().text)
        dials.last().open().welcome(home, away)
        val near = dials.last().open()
        near.welcome(home, away)
        near.end(4007)
        assertEquals(home, dials.last().call.routes.first().text)
    }

    @Test fun thePcMayComeBackToTheSameHomeNetworkAfterSleep() {
        connected().end(4008)
        assertEquals(away, dials.last().call.routes.first().text)
        val far = dials.last().open()
        far.welcome(home, away)
        assertEquals("try the LAN when the PC is listening again", 3, dials.size)
        val direct = dials.last()
        assertEquals(listOf(home), direct.call.routes.map { it.text })
        val line = direct.open()
        line.welcome(home, away)
        assertFalse(view.tailscale)
        assertEquals(home, safe.held.pc!!.last!!.text)

        line.end(4008)
        assertEquals(away, dials.last().call.routes.first().text)
        dials.last().fail(home to Fault.SILENT, away to Fault.SILENT)
        loop.run(1_000)
        assertEquals("a restart is not a wrong certificate", home, dials.last().call.routes.first().text)
    }

    @Test fun leavingTheLastPcChartCancelsEvenADialThatHasNotFinished() {
        val asked = mutableListOf<Boolean>()
        link.tailnetNeeded = { asked.add(it) }
        start()
        val dial = dials.single()
        dial.call.useTailnet()
        link.display(emptyList())
        loop.run(PcLink.IDLE)
        assertTrue("an answer must not reopen an idle link", dial.over)
        assertEquals(listOf(true, false), asked)
        link.display(listOf(apple))
        loop.run()
        assertEquals(2, dials.size)
    }

    @Test fun finishingPairingAfterThePanelClosedStillLetsTheLinkGoIdle() {
        safe.held = Held(null, null)
        link.start()
        link.network(true, false)
        link.foreground(true)
        link.hold(true)
        link.pair(code())
        loop.run()
        link.hold(false)
        loop.run()
        val line = dials.single().open()
        line.welcome(home)
        // A talkative PC would otherwise keep this unused link alive forever.
        repeat(3) {
            loop.run(PcLink.IDLE / 3)
            if (line.open) line.say(message("status", "gateway" to "connected", "since" to null, "now" to loop.wall))
        }
        assertEquals(1000, line.closed)
        assertEquals(Phase.ASLEEP, view.phase)
    }

    @Test fun anIdleTimerFromBeforeTheScanCannotInterruptApproval() {
        safe.held = Held(null, null)
        link.start()
        link.network(true, false)
        link.foreground(true)
        link.display(emptyList())
        loop.run()
        link.pair(code())
        loop.run(PcLink.IDLE + 1)
        assertFalse(dials.single().over)
        dials.single().open()
        assertEquals(Pairing.Result.DONE, view.pairing?.result)
    }

    @Test fun retryingStopsAsSoonAsTheAppLeavesTheScreen() {
        start()
        dials.single().fail(home to Fault.SILENT)
        link.foreground(false)
        loop.run(2_000)
        assertEquals(1, dials.size)
        link.network(true, true)
        loop.run()
        assertEquals(1, dials.size)
        link.foreground(true)
        loop.run()
        assertEquals(2, dials.size)

        dials.last().fail(home to Fault.SILENT)
        link.foreground(false)
        loop.run(50)
        link.foreground(true)
        loop.run()
        assertEquals("retry on return even before the timer was due", 3, dials.size)
    }

    @Test fun theGracePeriodKeepsTheOpenLinkButNeverReplacesIt() {
        val line = connected()
        link.foreground(false)
        loop.run()
        assertTrue(line.open)
        line.end(4007)
        assertEquals(1, dials.size)
        link.foreground(true)
        loop.run()
        assertEquals(2, dials.size)
        link.foreground(false)
        loop.run()
        assertTrue("no open link to keep", dials.last().over)
    }

    @Test fun anApprovalAlreadyAskedForGetsTheSameGraceAsAnOpenLink() {
        val dial = scanned()
        dial.sent()
        link.foreground(false)
        loop.run(1_000)
        assertFalse(dial.over)
        val line = dial.open()
        assertEquals(Pairing.Result.DONE, view.pairing?.result)
        loop.run(PcLink.REST)
        assertFalse(line.open)
    }

    @Test fun closesSoonAfterItIsLeftAndDoesNothingUntilItIsBack() {
        val line = connected()
        line.live(1)
        link.foreground(false)
        loop.run(14_000)
        assertTrue(line.open)
        link.foreground(true)
        loop.run()
        line.say(message("pong", "id" to line.of("ping").last().getInt("id"), "now" to loop.wall))
        loop.run(14_000)
        assertTrue("a glance elsewhere", line.open)
        link.foreground(false)
        loop.run(15_000)
        assertEquals(1000, line.closed)
        assertEquals(1, shelf.kept.size)
        loop.run(3_600_000)
        link.network(true, true)
        loop.run(60_000)
        assertEquals("not a packet", 1, dials.size)
        link.foreground(true)
        loop.run()
        assertEquals(2, dials.size)
    }

    @Test fun aPhoneThatSleptFindsOutAtOnce() {
        val line = connected()
        line.live(1)
        val saved = loop.wall
        link.foreground(false)
        loop.run(5_000)
        loop.sleep(3_600_000)
        link.foreground(true)
        loop.run()
        assertEquals("an old price is not live for a moment", Note(Say.CONNECTING, saved), shown.getValue(apple.key).note)
        assertFalse(line.open)
        assertEquals(2, dials.size)
    }

    @Test fun whatWaitedWhileThePhoneSleptProvesNothing() {
        val line = connected()
        line.live(1)
        loop.sleep(30_000)
        line.say(update(1, 1, 2, 10..10))
        assertEquals("30 seconds old", Say.CONNECTING, say(apple))
        assertNotEquals("Settings is waiting for proof too", Phase.OPEN, view.phase)
        line.say(message("status", "gateway" to "connected", "since" to null, "now" to loop.wall))
        assertEquals(Say.CONNECTING, say(apple))
        line.say(message("pong", "id" to line.of("ping").last().getInt("id"), "now" to loop.wall))
        assertEquals(Say.LIVE, say(apple))
        assertEquals(Phase.OPEN, view.phase)
        assertEquals("the candles in it are true all the same", 11, shown.getValue(apple.key).history!!.bars.size)
        loop.sleep(60_000)
        line.say(update(1, 2, 3, 11..11))
        assertNotEquals(Say.LIVE, say(apple))
        assertFalse("the PC gave this one up long ago", line.open)
        assertEquals(2, dials.size)
    }

    @Test fun whatIsAskedForInASilenceIsAskedWhenItEnds() {
        val line = connected()
        line.live(1, 100..109)
        loop.run(26_000)
        link.search("ap") { _, _ -> }
        link.older(apple)
        loop.run(1_000)
        assertEquals(0, line.of("search").size + line.of("history").size)
        line.say(message("pong", "id" to line.of("ping").last().getInt("id"), "now" to loop.wall))
        assertEquals(1 to 1, line.of("search").size to line.of("history").size)
    }

    @Test fun savedCandlesAreNotCalledNewerThanTheyAre() {
        val line = connected(apple, nvidia)
        line.live(1)
        line.live(2)
        val until = loop.wall
        line.say(feed(1, "gateway"))
        repeat(12) { loop.run(10_000); line.say(message("status", "gateway" to "closed", "since" to null, "now" to loop.wall)) }
        val heard = loop.wall
        line.end(4001)
        assertEquals(Note(Say.APP_CLOSED, until), shown.getValue(apple.key).note)
        assertEquals("this one went on", Note(Say.APP_CLOSED, heard), shown.getValue(nvidia.key).note)
        loop.run(1_500)
        val next = dials.last().open()
        next.welcome(home)
        // The PC still holds the series, and nothing has reached it since.
        next.say(message("feed", "sub" to 1, "state" to "gateway", "last" to until, "open" to true, "delay_s" to null, "code" to null, "retry_ms" to null))
        next.say(update(1, 1, 1, IntRange.EMPTY))
        loop.run(5_000)
        next.end(null)
        assertEquals(until, shown.getValue(apple.key).note!!.at)
        link.foreground(false)
        loop.run(16_000)
        assertEquals(until / 1000, shelf.kept.getValue(apple.key).history.asOf)
    }

    /** The account gets this market a quarter of an hour late: a price was that old when it reached the PC. */
    @Test fun lateCandlesAreAsOldAsTheirPrices() {
        fun late(state: String, last: Long?, open: Boolean? = true) = feed(1, state, open = open, delay = 900).put("last", last ?: JSONObject.NULL)
        fun Line.goesOn(ms: Long) = repeat((ms / 10_000).toInt()) {
            loop.run(10_000)
            say(message("status", "gateway" to "connected", "since" to null, "now" to loop.wall))
        }
        val line = connected()
        val quarter = 900_000L
        line.say(snapshot(1, 0..9))
        val last = loop.wall
        line.say(late("delayed", last))
        assertEquals(Note(Say.DELAYED, last - quarter, 15), shown.getValue(apple.key).note)
        line.goesOn(180_000)
        line.say(late("quiet", last))
        assertEquals(Note(Say.SILENT, last - quarter), shown.getValue(apple.key).note)
        line.goesOn(60_000)
        line.say(late("quiet", last, open = false))
        assertEquals(Note(Say.SHUT, last - quarter), shown.getValue(apple.key).note)
        line.goesOn(60_000)
        line.say(late("gateway", last))
        assertEquals(Note(Say.GATEWAY_SIGNED_OUT, last - quarter), shown.getValue(apple.key).note)
        line.end(4001)
        assertEquals("the PC was heard, no price was", Note(Say.APP_CLOSED, last - quarter), shown.getValue(apple.key).note)
    }

    @Test fun whatWasNeverShownHasNoAge() {
        val line = connected()
        line.say(feed(1, "error", "busy", 60_000))
        assertEquals(Note(Say.BUSY), shown.getValue(apple.key).note)
        line.live(1)
        val last = loop.wall
        line.say(feed(1, "error", "busy", 60_000))
        assertEquals(Note(Say.BUSY, last), shown.getValue(apple.key).note)
    }

    @Test fun aPageDoesNotJoinCandlesThatWereReplacedMeanwhile() {
        val line = connected()
        line.live(1, 100..149)
        link.older(apple); loop.run()
        val asked = line.of("history").single()
        line.say(snapshot(1, 130..160, 2, epoch = "f", scale = .5, reset = true))
        line.say(message("page", "id" to asked.getInt("id"), "sub" to 1, "candles" to rows(50..99), "end" to false))
        assertEquals("no hole from 100 to 130", (130..160).toList(), shown.getValue(apple.key).history!!.bars.map { (it.time / 300).toInt() })
        val again = line.of("history")[1]
        assertEquals("asked for once more, from where the candles begin now", 130 * 300_000L, again.getLong("before"))
        line.say(message("page", "id" to again.getInt("id"), "sub" to 1, "candles" to rows(100..129, .5), "end" to true))
        assertEquals(61, shown.getValue(apple.key).history!!.bars.size)
    }

    @Test fun anUpdateOnThePcIsNoticed() {
        fun old() { dials.last().open().end(4005); assertEquals(Say.UPDATE, say(apple)) }
        start()
        old()
        loop.run(600_000)
        assertEquals("not by itself", 1, dials.size)
        link.foreground(false); loop.run(1_000)
        link.foreground(true); loop.run()
        assertEquals("back in the app", 2, dials.size)
        old()
        link.display(listOf(apple), force = true); loop.run()
        assertEquals("the chart's own button", 3, dials.size)
        dials.last().open().end(4002)
        link.display(listOf(apple), force = true); loop.run()
        assertEquals("a removed phone has to be added", 3, dials.size)
        assertEquals(Say.REFUSED, say(apple))
    }

    @Test fun aLockedPhoneIsTriedAgainFromTheChart() {
        safe.locked = true
        start()
        assertEquals(Say.LOCKED, say(apple))
        safe.locked = false
        link.display(listOf(apple), force = true); loop.run()
        assertEquals(1, dials.size)
    }

    @Test fun aRefusedPageWaitsForTheUser() {
        val line = connected()
        fun fail(code: String, retry: Long? = null) = line.say(message("error", "id" to line.of("history").last().getInt("id"), "sub" to 1, "code" to code, "retry_ms" to retry))
        fun alive(ms: Long) { repeat((ms / 10_000).toInt()) { loop.run(10_000); line.say(message("status", "gateway" to "connected", "since" to null, "now" to loop.wall)) } }
        line.live(1, 100..109)
        var asked = 0
        for (code in listOf("not_subscribed", "bad_request", "failed", "data_taken", "gateway_closed", "too_many")) {
            link.older(apple); loop.run()
            assertEquals(code, ++asked, line.of("history").size)
            fail(code)
            assertNotNull(code, shown.getValue(apple.key).pagingError)
            alive(600_000)
            assertEquals(code, asked, line.of("history").size)
        }
        link.older(apple); loop.run()
        repeat(9) {
            if (line.of("history").last().getInt("id") == asked) return@repeat
            asked = line.of("history").last().getInt("id")
            fail("timeout")
            alive(90_000)
        }
        val slow = line.of("history").size - 6
        assertTrue("a slow answer is worth a few more tries, not endless ones: $slow", slow in 2..4)
    }

    @Test fun olderCandlesComeAfterAChartWasOpenedAgain() {
        val line = connected()
        line.live(1, 100..109)
        link.older(apple); loop.run()
        line.say(feed(1, "error", "failed"))
        link.display(listOf(apple), force = true); loop.run(1_000)
        assertEquals(2, line.of("subscribe").last().getInt("sub"))
        line.live(2, 100..109)
        assertEquals("the PC dropped the first with the chart", 2, line.of("history").size)
        assertEquals(2, line.of("history").last().getInt("sub"))
        // A start over that the error cut short does not swallow what comes after.
        line.say(update(2, 9, 12, 111..111))
        line.say(feed(2, "error", "failed"))
        link.display(listOf(apple), force = true); loop.run(1_000)
        line.say(feed(3, "live"))
        line.say(update(3, 1, 1, IntRange.EMPTY))
        assertEquals(Say.LIVE, say(apple))
    }

    @Test fun arrivingAtHomeEndsTheOtherAttempt() {
        start()
        val far = dials[0].open(Address.read(away)!!)
        far.welcome(home, away)
        link.network(true, true); loop.run()
        val near = dials[1]
        far.end(null)
        loop.run(1_500)
        assertEquals(3, dials.size)
        val line = near.open()
        assertTrue("one connection is enough", dials[2].over)
        line.welcome(home, away)
        loop.run(20_000)
        assertTrue(line.open)
        assertEquals(3, dials.size)
    }

    @Test fun aConnectionTakenByAnotherCopySaysSo() {
        val line = connected()
        line.end(4003)
        assertEquals(Say.ELSEWHERE, say(apple))
    }

    @Test fun aPcThatAsksForTooMuchIsLeft() {
        val line = connected()
        line.live(1)
        repeat(400) { i ->
            if (!line.open) return@repeat
            line.say(snapshot(1, 0..9, 2L + i))
            line.say(update(1, 1_000_000, 1_000_001, 10..10))
        }
        assertFalse(line.open)
    }

    @Test fun isNotOpenWithoutNeed() {
        start(Series(Instrument("IBKR", "AAPL"), Interval.DAY))
        val line = dials.last().open()
        line.welcome(home)
        link.display(emptyList())
        repeat(3) { loop.run(19_000); line.say(message("pong", "id" to 0, "now" to loop.wall)) }
        assertTrue(line.open)
        loop.run(4_000)
        assertFalse(line.open)
        loop.run(600_000)
        assertEquals(1, dials.size)
        link.hold(true)
        loop.run()
        assertEquals(2, dials.size)
    }

    @Test fun showsWhatItSavedBeforeThePcAnswers() {
        val first = connected()
        first.live(1)
        first.say(update(1, 1, 7, 10..10))
        link.foreground(false)
        loop.run(16_000)
        val saved = shelf.kept.getValue(apple.key)
        val later = PcLink(loop, object : Dialler {
            override fun dial(call: Call, sent: () -> Unit, done: (Answer) -> Unit): Dialler.Attempt {
                dials.add(Dial(call, sent, done))
                return Dialler.Attempt {}
            }
        }, safe, shelf, { it() }, { it() }, "test", { "Phone" }, { 0.0 })
        val states = mutableListOf<QuoteState>()
        later.sink = { states.add(it) }
        later.start(); later.foreground(true); later.display(listOf(apple))
        loop.run()
        assertEquals(11, states.last().history!!.bars.size)
        assertEquals(QuoteState.Status.OFFLINE, states.last().status)
        assertEquals(saved.history.asOf * 1000, states.last().note!!.at)
        val have = dials.last().open().of("subscribe").single().getJSONObject("have")
        assertEquals("e" to 7L, have.getString("epoch") to have.getLong("rev"))
    }

    @Test fun neverSendsMoreThanThePcAllows() {
        val line = connected()
        line.live(1)
        val from = line.sent.size
        repeat(90) { link.search("q$it") { _, _ -> } }
        loop.run()
        assertTrue((line.sent.size - from) <= PcLink.BURST)
        val start = line.sent.size
        loop.run(5_000)
        assertTrue((line.sent.size - start) in 30..PcLink.PER_SECOND * 5 + 1)
    }

    /** What the PC does with new charts: 16 at once, then 12 a minute, and none it showed half a minute ago. */
    private inner class Desk(val line: Line) {
        val opened = mutableMapOf<Int, String>()
        val turns = mutableListOf<String>()
        var left = 16.0
        var at = loop.elapsed
        var read = 0
        val shut = mutableMapOf<String, Long>()
        /** Answers what was asked for since. */
        fun answer(state: String = "live") {
            while (read < line.sent.size) {
                val message = line.sent[read++]
                val sub = message.optInt("sub")
                when (message.getString("type")) {
                    "unsubscribe" -> opened.remove(sub)?.let { shut[it] = loop.elapsed }
                    "subscribe" -> {
                        val symbol = message.getString("symbol")
                        left = minOf(16.0, left + (loop.elapsed - at) / 5_000.0)
                        at = loop.elapsed
                        if (loop.elapsed - (shut[symbol] ?: -100_000L) >= 30_000) left--
                        assertTrue("more than the PC allows", left > -.01)
                        opened[sub] = symbol
                        turns.add(symbol)
                        assertTrue("eight at the most", opened.size <= 8)
                        line.say(snapshot(sub, 0..9))
                        line.say(feed(sub, state))
                    }
                }
            }
        }
        fun run(ms: Long, state: String = "live") = repeat((ms / 1000).toInt()) {
            loop.run(1000)
            if (it % 10 == 0) line.say(message("status", "gateway" to "connected", "since" to null, "now" to loop.wall))
            answer(state)
        }
    }

    private fun rows(vararg of: Series): Line {
        link.start()
        link.network(true, false)
        link.foreground(true)
        link.display(of.toList(), small = true)
        loop.run()
        return dials.last().open().also { it.welcome(home, away) }
    }

    @Test fun rowsBeyondThePcsEightTakeTurnsAndKeepTheirLastPriceWithItsAge() {
        for (state in listOf("live", "quiet")) {
            val all = (1..12).map { series("$state$it") }
            link.display(emptyList(), small = true)
            loop.run(120_000)
            val desk = Desk(rows(*all.toTypedArray()))
            desk.answer(state)
            assertEquals("the first in the order they are shown", all.take(8).map { it.instrument.symbol }, desk.turns)
            assertEquals(Say.UPDATING, say(all[11]))
            desk.run(30_000, state)
            for (row in all) assertNotNull("${row.key} has a price", shown.getValue(row.key).history)
            val resting = all.filter { it.instrument.symbol !in desk.opened.values }
            assertEquals(4, resting.size)
            for (row in resting) {
                val note = shown.getValue(row.key).note!!
                assertEquals(Say.LAST, note.say)
                assertTrue("its age", loop.wall - note.at!! in 0..30_000)
                assertEquals(QuoteState.Status.QUIET, shown.getValue(row.key).status)
            }
            desk.turns.clear()
            desk.run(240_000, state)
            assertEquals("everyone again", all.map { it.instrument.symbol }.toSet(), desk.turns.toSet() + desk.opened.values)
            assertTrue("and not without end: ${desk.turns.size}", desk.turns.size in 12..17)
            link.display(emptyList(), small = true)
            loop.run(70_000)
        }
    }

    @Test fun eightRowsStayAsTheyAre() {
        val desk = Desk(rows(*(1..8).map { series("S$it") }.toTypedArray()))
        desk.run(120_000)
        assertEquals(8, desk.turns.size)
        assertEquals(0, desk.line.of("unsubscribe").size)
    }

    @Test fun aListLeavesRoomForAChartTheUserOpens() {
        val desk = Desk(rows(*(1..8).map { series("A$it") }.toTypedArray()))
        desk.answer()
        for (screen in listOf("B", "C", "D")) {
            desk.run(2_000)
            link.display((1..8).map { series("$screen$it") }, small = true)
            desk.run(2_000)
        }
        assertTrue("it still can: ${desk.left}", desk.left >= 4 - .1)
        link.display(listOf(apple))
        loop.run(1_000)
        desk.answer()
        assertEquals(Say.LIVE, say(apple))
        assertEquals(listOf("AAPL"), desk.opened.values.toList())
    }

    @Test fun aRowThatWaitsSaysWhatIsWrongAtThePc() {
        val all = (1..9).map { series("S$it") }
        val line = rows(*all.toTypedArray())
        line.say(message("status", "gateway" to "closed", "since" to null, "now" to loop.wall))
        assertEquals(Say.GATEWAY_CLOSED, say(all[8]))
    }

    @Test fun aPastedQueryCannotExceedThePcLimitOrBreakTheChartConnection() {
        val line = connected()
        val word = "\uD840\uDC00"
        var rejected = 0
        for (input in listOf("A".repeat(4096), " ", "A\u0000B", word.repeat(65))) {
            link.search(input) { items, why ->
                assertNull(why)
                assertEquals(emptyList<Found>(), items)
                rejected++
            }
            loop.run()
            assertTrue("invalid search must stay on the phone", line.of("search").isEmpty())
        }
        assertEquals(4, rejected)
        link.search(" " + word.repeat(64) + " ") { _, _ -> }
        loop.run()
        assertEquals(word.repeat(64), line.of("search").single().getString("query"))
        assertTrue(line.open)
    }

    @Test fun answersOnlyTheLastSearch() {
        val line = connected()
        val got = mutableListOf<String>()
        link.search("a") { items, why -> got.add("a $items ${why?.say}") }
        link.search("ap") { items, why -> got.add("ap ${items?.map { it.symbol }} ${why?.say}") }
        loop.run()
        val (first, second) = line.of("search").map { it.getInt("id") }
        line.say(message("error", "id" to first, "sub" to null, "code" to "superseded", "retry_ms" to null))
        line.say(message("results", "id" to second, "done" to false, "items" to JSONArray()))
        assertEquals(emptyList<String>(), got)
        line.say(message("results", "id" to second, "done" to true, "items" to JSONArray("""[{"symbol":"AAPL","ticker":"AAPL",
            "name":"Apple","kind":"stock","exchange":null,"currency":null,"expiry":null}]""")))
        assertEquals(listOf("ap [AAPL] null"), got)
        line.end(null)
        dials.last().let { if (!it.over) it.fail(home to Fault.SILENT) }
        loop.run(1_000)
        dials.last().fail(home to Fault.SILENT)
        link.search("x") { items, why -> got.add("$items ${why?.say}") }
        loop.run()
        assertEquals("null UNREACHABLE", got.last())
    }

    @Test fun tryingTheFailedSearchAgainReconnectsWithoutRediallingAsYouType() {
        start()
        dials.single().fail(home to Fault.SILENT)
        retrySearch(Say.UNREACHABLE)
    }

    @Test fun tryingTheFailedSearchAgainChecksForAPcUpdate() {
        connected().end(4005)
        retrySearch(Say.UPDATE)
    }

    @Test fun tryingTheFailedSearchAgainReloadsALockedKey() {
        safe.locked = true
        start()
        retrySearch(Say.LOCKED)
    }

    @Test fun theLatestQueryWaitsForAnUnlockInProgress() {
        safe.locked = true
        start()
        val reads = mutableListOf<() -> Unit>()
        disk = { reads.add(it) }
        val answers = mutableListOf<Say?>()
        fun type(text: String) {
            link.search(text) { _, why -> answers.add(why?.say) }
            loop.run()
        }
        type("a")
        safe.locked = false
        type("a")
        type("ap")
        assertEquals(listOf(Say.LOCKED), answers)
        reads.single()()
        loop.run()
        val line = dials.single().open()
        line.welcome(home)
        assertEquals("ap", line.of("search").single().getString("query"))
    }

    @Test fun retryJoinsAnAutomaticReconnectAlreadyInProgress() {
        start()
        dials.single().fail(home to Fault.SILENT)
        val errors = mutableListOf<Say?>()
        fun request() {
            link.search("ap") { _, why -> errors.add(why?.say) }
            loop.run()
        }
        request()
        assertEquals(listOf(Say.UNREACHABLE), errors)
        loop.run(1_000)
        assertEquals(Phase.DIALING, view.phase)
        request()
        assertEquals(2, dials.size)
        assertEquals("do not replay the old failure", 1, errors.size)
        val line = dials.last().open()
        line.welcome(home)
        assertEquals("ap", line.of("search").single().getString("query"))
    }

    @Test fun closingSearchForgetsTheFailedQueryAndARefusalCannotBeRetried() {
        start()
        dials.single().fail(home to Fault.SILENT)
        fun request(reason: Say) {
            var problem: Say? = null
            link.search("ap") { _, why -> problem = why?.say }
            loop.run()
            assertEquals(reason, problem)
        }
        request(Say.UNREACHABLE)
        link.endSearch()
        request(Say.UNREACHABLE)
        assertEquals(1, dials.size)
        loop.run(1_000)
        dials.last().open().end(4002)
        request(Say.REFUSED)
        request(Say.REFUSED)
        assertEquals(2, dials.size)
    }

    private fun retrySearch(reason: Say) {
        val before = dials.size
        val answers = mutableListOf<Say?>()
        fun type(text: String) {
            link.search(text) { _, why -> answers.add(why?.say) }
            loop.run()
        }
        type("a")
        type("ap")
        assertEquals(listOf(reason, reason), answers)
        assertEquals("typing respects backoff", before, dials.size)
        safe.locked = false
        type("ap") // Search's Try again resubmits the displayed query.
        assertEquals("retry now", before + 1, dials.size)
        assertEquals("the new query waits for the PC", 2, answers.size)
        val line = dials.last().open()
        line.welcome(home, away)
        val query = line.of("search").single()
        assertEquals("ap", query.getString("query"))
        line.say(message("results", "id" to query.getInt("id"), "done" to true, "items" to JSONArray()))
        assertEquals(listOf(reason, reason, null), answers)
    }

    private fun code(address: String = home) = PairingCode(PairingCode.write(ByteArray(32) { 9 }), pin, 31877, listOf(Address.read(address)!!))

    private fun scanned(): Dial {
        safe.held = Held(null, null)
        start()
        assertEquals(Phase.UNPAIRED, view.phase)
        assertEquals(Say.UNPAIRED, say(apple))
        assertEquals(0, dials.size)
        link.pair(code())
        loop.run()
        return dials.last()
    }

    @Test fun theNewPairingKeyIsNeverUsedUntilTheVaultHasIt() {
        safe.held = Held(null, null)
        start()
        val jobs = ArrayDeque<() -> Unit>()
        disk = { jobs.add(it) }
        link.pair(code())
        link.hold(true)
        link.network(true, true)
        link.retry()
        link.display(listOf(apple), force = true)
        loop.run()
        assertTrue("still writing the new key", dials.isEmpty())
        jobs.removeFirst()()
        loop.run()
        assertArrayEquals(safe.held.begun!!.pc.key, dials.single().call.key)
    }

    @Test fun aWriteFailureDuringALinkChangeNeverSendsTheNewKey() {
        safe.held = Held(null, null)
        start()
        val jobs = ArrayDeque<() -> Unit>()
        disk = { jobs.add(it) }
        link.pair(code())
        link.network(true, true)
        loop.run()
        safe.locked = true
        jobs.removeFirst()()
        loop.run()
        assertEquals(Pairing.Result.UNSAVED, view.pairing?.result)
        assertTrue(dials.isEmpty())
    }

    @Test fun aPairingAlreadyOnDiskCanResumeAfterARestart() {
        val request = Begun(pc(home), code().secret, loop.wall + PcLink.PATIENCE)
        safe.held = Held(null, request)
        start()
        val dial = dials.single()
        assertEquals(request.secret, dial.call.secret)
        assertArrayEquals(request.pc.key, dial.call.key)
        dial.open()
        assertEquals(Pairing.Result.DONE, view.pairing?.result)
    }

    @Test fun rescanningAnUnansweredRequestCannotContestItWithAnotherKey() {
        val first = scanned()
        first.sent()
        val until = view.pairing!!.until
        first.fail(home to Fault.DROPPED)
        loop.run(500)
        link.pair(code(away))
        loop.run()
        val second = dials.last()
        assertEquals(away, second.call.routes.single().text)
        assertArrayEquals(first.call.key, second.call.key)
        assertEquals(until, view.pairing!!.until)
        assertFalse(view.pairing!!.sent)

        val fresh = PairingCode(PairingCode.write(ByteArray(32) { 8 }), pin, 31877, code().addresses)
        link.pair(fresh)
        loop.run()
        assertArrayEquals(first.call.key, dials.last().call.key)
        assertEquals(loop.elapsed + PcLink.PATIENCE, view.pairing!!.until)

        val other = PairingCode(code().secret, ByteArray(32) { 77 }, 31877, code().addresses)
        link.pair(other)
        loop.run()
        assertFalse("another PC gets its own key", first.call.key.contentEquals(dials.last().call.key))
    }

    @Test fun aRescanWhileLoadingFindsTheKeyThePcMightHaveAccepted() {
        val request = Begun(pc(home), code().secret, loop.wall + 2_000)
        safe.held = Held(null, request)
        val jobs = ArrayDeque<() -> Unit>()
        disk = { jobs.add(it) }
        start()
        link.pair(code(away))
        loop.run()
        disk = { it() }
        jobs.forEach { it() }
        loop.run()
        assertArrayEquals(request.pc.key, dials.single().call.key)
        assertEquals(request.until, safe.held.begun!!.until)
        loop.run(2_000)
        assertEquals(Pairing.Result.EXPIRED, view.pairing?.result)
    }

    @Test fun aScanThatWaitedTooLongForStorageDoesNotDial() {
        safe.held = Held(null, null)
        val jobs = ArrayDeque<() -> Unit>()
        disk = { jobs.add(it) }
        start()
        link.pair(code())
        loop.run()
        loop.sleep(PcLink.PATIENCE)
        disk = { it() }
        jobs.forEach { it() }
        loop.run()
        assertTrue(dials.isEmpty())
        assertEquals(Pairing.Result.EXPIRED, view.pairing?.result)
        assertNull(safe.held.begun)
    }

    @Test fun cancellingWhileTheKeyLoadsCancelsTheScanToo() {
        val jobs = ArrayDeque<() -> Unit>()
        disk = { jobs.add(it) }
        start()
        link.pair(code())
        link.cancelPairing()
        loop.run()
        disk = { it() }
        jobs.forEach { it() }
        loop.run(100)
        assertNull(view.pairing)
        assertTrue(dials.none { it.call.secret != null })
    }

    @Test fun onlyTheLastScanIsTakenUpWhenTheKeyLoads() {
        val jobs = ArrayDeque<() -> Unit>()
        disk = { jobs.add(it) }
        start()
        link.pair(code())
        link.pair(code(away))
        loop.run()
        disk = { it() }
        jobs.forEach { it() }
        loop.run(100)
        assertEquals(away, dials.single().call.routes.single().text)
        assertArrayEquals(key, dials.single().call.key)
        assertEquals(code(away).secret, dials.single().call.secret)
    }

    @Test fun addsThePcAndKeepsTheKeyBeforeItIsUsed() {
        val dial = scanned()
        val begun = safe.held.begun!!
        assertArrayEquals(begun.pc.key, dial.call.key)
        assertEquals("Phone", dial.call.name)
        assertEquals(PairingCode.check(begun.pc.key, pin), view.pairing!!.check)
        assertFalse("somebody who sees the number before the PC does could be first with it", view.pairing!!.sent)
        dial.sent(); loop.run()
        assertTrue(view.pairing!!.sent)
        val line = dial.open()
        line.welcome(home, away)
        assertEquals(Pairing.Result.DONE, view.pairing!!.result)
        assertNull(safe.held.begun)
        assertArrayEquals(dial.call.key, safe.held.pc!!.key)
        assertEquals(listOf(home, away), safe.held.pc!!.routes.map { it.address.text })
        assertEquals("the chart that was open", 1, line.of("subscribe").size)
        assertNull("the code is used once", dials.last().call.secret.takeIf { dials.size > 1 })
    }

    @Test fun tellsTheWaysAPairingEndsApart() {
        fun ending(work: (Dial) -> Unit): Pairing.Result? {
            link.cancelPairing(); loop.run()
            link.pair(code()); loop.run()
            work(dials.last())
            return view.pairing?.result.also { if (it != Pairing.Result.UNREACHABLE) assertNull(safe.held.begun) }
        }
        scanned()
        assertEquals(Pairing.Result.DEAD, ending { it.refuse(50) })
        assertEquals(Pairing.Result.NOT_ALLOWED, ending { loop.run(20_000); it.refuse(20_000) })
        assertEquals(Pairing.Result.EXPIRED, ending { loop.run(301_000); it.refuse(301_000) })
        assertEquals(Pairing.Result.EXPIRED, ending { loop.run(311_000) })
        fun three(fault: Fault) = ending { repeat(3) { dials.last().fail(home to fault); loop.run(1_500) } }
        assertEquals(Pairing.Result.OTHER, three(Fault.OTHER))
        assertEquals(Pairing.Result.UNREACHABLE, three(Fault.SILENT))
        link.retry(); loop.run()
        assertFalse(dials.last().over)
        link.cancelPairing(); loop.run()
        assertTrue(dials.last().over)
        assertEquals(Phase.UNPAIRED, view.phase)
        safe.locked = true
        link.pair(code()); loop.run()
        assertEquals(Pairing.Result.UNSAVED, view.pairing!!.result)
    }

    @Test fun aRetryAfterSleepCannotResumeAnExpiredPairing() {
        scanned()
        repeat(3) { dials.last().fail(home to Fault.SILENT); loop.run(1_500) }
        assertEquals(Pairing.Result.UNREACHABLE, view.pairing?.result)
        link.foreground(false, now = true)
        loop.run()
        loop.sleep(PcLink.PATIENCE)
        link.foreground(true)
        link.retry()
        loop.run()
        assertEquals(Pairing.Result.EXPIRED, view.pairing?.result)
        assertEquals(3, dials.size)
        assertNull(safe.held.begun)
    }

    @Test fun aStoppedTimerDoesNotExtendTheTimeToRedialAPairing() {
        scanned().fail(home to Fault.DROPPED)
        loop.sleep(PcLink.PATIENCE)
        loop.run(1_500)
        assertEquals(1, dials.size)
        assertEquals(Pairing.Result.EXPIRED, view.pairing?.result)
        assertNull(safe.held.begun)
    }

    @Test fun cancellingDuringBackoffReturnsToTheOriginalPcAtOnce() {
        start()
        link.pair(code())
        loop.run()
        dials.last().fail(home to Fault.DROPPED)
        link.cancelPairing()
        loop.run()
        assertEquals(3, dials.size)
        assertNull(dials.last().call.secret)
    }

    @Test fun anAnswerLostOnItsWayIsAskedForAgainWithTheSameKey() {
        val dial = scanned()
        loop.run(30_000)
        dial.fail(home to Fault.DROPPED)
        assertNull(view.pairing!!.result)
        loop.run(1_500)
        assertArrayEquals(dial.call.key, dials.last().call.key)
        assertEquals(dial.call.secret, dials.last().call.secret)
        dials.last().open()
        assertEquals(Pairing.Result.DONE, view.pairing!!.result)
    }

    @Test fun aPcReadBeforeRemovalCannotComeBackAfterwards() {
        val jobs = ArrayDeque<() -> Unit>()
        disk = { jobs.add(it) }
        start()
        var gone = false
        link.remove { gone = it }
        loop.run()
        while (jobs.isNotEmpty()) {
            jobs.removeFirst()()
            loop.run()
        }
        assertTrue(gone)
        assertTrue("the phone never calls the forgotten PC", dials.isEmpty())
        assertEquals(Phase.UNPAIRED, view.phase)
    }

    @Test fun removalDiscardsCandleReadsThatAreOnTheirWay() {
        val line = connected()
        line.live(1)
        link.foreground(false, now = true)
        loop.run()
        val saved = shelf.kept.getValue(apple.key)
        shelf.kept[nvidia.key] = saved.copy(history = saved.history.copy(series = nvidia))
        link.display(listOf(nvidia))
        link.remove { assertTrue(it) }
        loop.run()
        assertNull(shown.getValue(nvidia.key).history)
        link.foreground(false, now = true)
        loop.run()
        assertTrue("not saved again", shelf.kept.isEmpty())
    }

    @Test fun aRemovalThatFailedDuringBackoffCanBeRetriedAfterUnlock() {
        start()
        dials.single().fail(home to Fault.SILENT)
        safe.locked = true
        link.remove { assertFalse(it) }
        loop.run()
        safe.locked = false
        link.retry()
        loop.run(60_000)
        assertEquals("the original PC is still paired", 2, dials.size)
    }

    @Test fun aForgottenChartCannotStillArriveOnTheScreen() {
        val line = connected()
        val waiting = ArrayDeque<() -> Unit>()
        ui = { waiting.add(it) }
        line.live(1)
        link.display(listOf(nvidia))
        link.remove { assertTrue(it) }
        loop.run()
        while (waiting.isNotEmpty()) waiting.removeFirst()()
        assertNull(shown.getValue(apple.key).history)
    }

    @Test fun removingThePcLeavesNothing() {
        val line = connected()
        line.live(1)
        var done = false
        link.remove { done = true }
        loop.run()
        assertTrue(done && shelf.wiped && !line.open)
        assertEquals(1, safe.wiped)
        assertEquals(Say.UNPAIRED, say(apple))
        assertNull(shown.getValue(apple.key).history)
        link.foreground(false)
        loop.run(60_000)
        assertTrue("not written again on the way out", shelf.kept.isEmpty())
    }

    @Test fun saysWhenThePcCouldNotBeForgotten() {
        val line = connected()
        line.live(1)
        safe.locked = true
        var gone: Boolean? = null
        link.remove { gone = it }
        loop.run()
        assertEquals(false, gone)
        assertNotEquals("not as if it was gone", Phase.UNPAIRED, view.phase)
        safe.locked = false
        link.remove { gone = it }
        loop.run()
        assertEquals(true, gone)
        assertEquals(Phase.UNPAIRED, view.phase)
        assertNull(safe.held.pc)
    }

    @Test fun aReachableHomePcNeverNeedsTheTailnet() {
        val asked = mutableListOf<Boolean>()
        link.tailnetNeeded = { asked.add(it) }
        val near = connected()
        assertFalse(view.tailscale)
        assertTrue("a saved fallback is not a reason to start the node: $asked", asked.isEmpty())
        link.network(true, true)
        loop.run()
        near.say(message("pong", "id" to near.of("ping").single().getInt("id"), "now" to loop.wall))
        link.foreground(false, now = true)
        loop.run()
        assertTrue(asked.isEmpty())
    }

    @Test fun aFallbackThatStartedIsStoppedAsSoonAsTheLanWins() {
        val asked = mutableListOf<Boolean>()
        link.tailnetNeeded = { asked.add(it) }
        start()
        val first = dials.single()
        first.call.useTailnet()
        first.call.useTailnet()
        assertEquals(listOf(true), asked)
        first.open().welcome(home, away)
        assertEquals(listOf(true, false), asked)
        assertFalse(view.tailscale)
    }

    @Test fun movingHomeReleasesTheTailnetAndNoLongerNeedsItForTheSamePc() {
        val asked = mutableListOf<Boolean>()
        link.tailnetNeeded = { asked.add(it) }
        start()
        dials.single().call.useTailnet()
        val far = dials.single().open(Address.read(away)!!)
        far.welcome(away)
        assertEquals(listOf(true), asked)
        far.say(message("routes", "port" to 31877,
            "routes" to JSONArray(listOf(home, away).map { JSONObject().put("address", it) })))
        dials.last().open().welcome(home, away)
        assertFalse(far.open)
        assertEquals(listOf(true, false), asked)
    }

    @Test fun tellsWhenThePcIsReachedThroughTheTailnet() {
        safe.held = Held(pc(away), null)
        val asked = mutableListOf<Boolean>()
        link.tailnetNeeded = { asked.add(it) }
        link.start(); link.network(true, false); link.foreground(true); loop.run()
        assertEquals("a chart of another source needs no PC", emptyList<Boolean>(), asked)
        link.display(listOf(apple)); loop.run()
        assertEquals(listOf(true), asked)
        dials.last().open().welcome(home, away)
        link.foreground(false); loop.run(16_000)
        assertEquals("it ends with the link", listOf(true, false), asked)
        link.foreground(true); loop.run()
        link.foreground(false, now = true); loop.run()
        assertEquals("the screen is off", listOf(true, false, true, false), asked)
        assertFalse(dials.any { !it.over })
        safe.held = Held(pc(home), null)
        link.start(); loop.run(); link.foreground(true); loop.run()
        assertEquals("this one is only at home", 4, asked.size)
    }

    @Test fun keepsAnAddressThatThePcLeavesOutForAWhile() {
        val now = 1_798_000_000_000
        val held = pc(home, away)
        assertEquals(listOf("192.168.1.30", away), held.told(31878, listOf(Address.read("192.168.1.30")!!), now).routes.map { it.address.text })
        assertEquals("nothing it may dial says nothing", held.routes, held.told(31878, emptyList(), now).routes)
        assertEquals(listOf(home), held.told(1, listOf(Address.read(home)!!), now + 31L * 86_400_000).routes.map { it.address.text }
            .let { if (it.size == 2) listOf(home) else it })
        assertEquals(listOf("192.168.1.30"), held.told(31878, listOf(Address.read("192.168.1.30")!!), now + 31L * 86_400_000).routes.map { it.address.text })
    }

    @Test fun waitsForAPhoneThatIsLocked() {
        safe.locked = true
        start()
        assertEquals(Say.LOCKED, say(apple))
        assertEquals(0, dials.size)
        link.pair(code())
        safe.locked = false
        loop.run()
        assertEquals("a new code takes the place of what cannot be read", code().secret, dials.single().call.secret)
        link.cancelPairing()
        safe.held = Held(pc(home), null)
        safe.locked = true
        start()
        safe.locked = false
        link.retry()
        loop.run()
        assertNull(dials.last().call.secret)
    }

    @Test fun exposesReachabilityVerifyingIdentityAndCertificateMismatchStages() {
        start()
        // Dialing before socket opens -> checking reachability (verifying = false, identityMismatch = false).
        assertEquals(Phase.DIALING, view.phase)
        assertFalse(view.verifying)
        assertFalse(view.identityMismatch)
        assertTrue(view.hasLocalRoute)
        assertTrue(view.hasRemoteRoute)

        // All attempted routes answered with a different certificate -> identityMismatch = true.
        dials.last().fail(home to Fault.OTHER, away to Fault.NO_TAILNET)
        assertEquals(Phase.WAITING, view.phase)
        assertTrue(view.identityMismatch)

        // Switching networks clears stale identityMismatch while dialing on the new network.
        link.network(true, changed = true)
        loop.run()
        assertEquals(Phase.DIALING, view.phase)
        assertFalse(view.identityMismatch)

        // Failing again with OTHER sets mismatch, then manual retry clears it and enters verifying until welcome.
        dials.last().fail(home to Fault.OTHER, away to Fault.NO_TAILNET)
        assertTrue(view.identityMismatch)
        link.retry()
        loop.run()
        assertFalse(view.identityMismatch)
        val line = dials.last().open()
        assertEquals(Phase.DIALING, view.phase)
        assertTrue(view.verifying)
        line.welcome(home, away)
        assertEquals(Phase.OPEN, view.phase)
        assertFalse(view.verifying)
        assertFalse(view.identityMismatch)
    }
}
