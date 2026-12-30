package com.sublogik.localcharts.data

import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.MarketEvent
import com.sublogik.localcharts.model.Series
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class FeedTest {
    private val yahoo = Series(Instrument("YAHOO", "NVDA"), Interval.FIVE, Hours.EXTENDED)
    private val spot = Series(Instrument("BINANCE", "ETHUSDT"), Interval.HOUR)
    private val cacheRoot = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, "qa-bars-" + java.util.UUID.randomUUID())
    private val cache = PreviewCache(cacheRoot)
    private val now = 1800000000L

    private val feeds = mutableListOf<Feed>()
    private val sessions = mutableListOf<ChartSession>()

    @After fun clearTestCache() {
        for (feed in feeds) {
            feed.close()
            assertTrue(feed.awaitClosed(3, TimeUnit.SECONDS))
        }
        for (session in sessions) {
            session.close()
            assertTrue(session.awaitClosed(3, TimeUnit.SECONDS))
        }
        cacheRoot.listFiles()?.forEach { it.delete() }
        cacheRoot.delete()
    }

    private fun body(symbol: String = "NVDA") = """
        {"chart":{"result":[{
            "meta":{"symbol":"$symbol","exchangeName":"NMS","currency":"USD","exchangeTimezoneName":"America/New_York"},
            "timestamp":[100,200,300,400,null],
            "indicators":{"quote":[{"open":[3,4,5,6,8],"high":[4,5,7,8,9],"low":[2,3,4,5,7],
                "close":[4,null,5,7,8],"volume":[null,20,30,40,55]}]},
            "events":{"dividends":{"100":{"date":100,"amount":0.02}},"splits":{"300":{"date":300,"splitRatio":"2:1"}}}
        }]}}
    """.trimIndent()

    @Test fun publicHistoryIsQualifiedAndOnlyIncludesRealBars() {
        val result = Quotes.parse(yahoo, body(), now)
        assertEquals(listOf(100L, 300L, 400L), result.bars.map { it.time })
        assertNull(result.bars.first().volume)
        assertEquals(listOf(MarketEvent.Kind.DIVIDEND, MarketEvent.Kind.SPLIT), result.events.map { it.kind })
        assertEquals(2, Quotes.parse(yahoo, body(), now, 400).bars.size)
        assertEquals(Quotes.Failure.SYMBOL,
            (runCatching { Quotes.parse(yahoo, body("AMD"), now) }.exceptionOrNull() as Quotes.Rejected).problem)
        assertEquals("true", Quotes.page(yahoo, now, null).queryParameter("includePrePost"))
        assertEquals("false", Quotes.page(yahoo.copy(interval = Interval.DAY), now, null).queryParameter("includePrePost"))
        assertEquals("99999", Quotes.page(spot, now, 100).queryParameter("endTime"))
        val tick = """{"k":{"s":"ETHUSDT","i":"1h","t":1800000000000,"o":"5","h":"7","l":"4","c":"6","v":"2"}}"""
        assertEquals(now, Quotes.tick(spot, tick)?.time)
        assertNull(Quotes.tick(spot, tick.replace("ETHUSDT", "ETHBTC")))
        assertNull(Quotes.tick(spot, tick.replace("1h", "1d")))
    }

    private fun monthly(vararg rows: String) = Quotes.parse(
        yahoo.copy(interval = Interval.MONTH), """
        {"chart":{"result":[{
            "meta":{"symbol":"NVDA","exchangeName":"NMS","currency":"USD","exchangeTimezoneName":"America/New_York"},
            "timestamp":[${rows.joinToString { it.split(' ')[0] }}],
            "indicators":{"quote":[{"open":[${rows.joinToString { it.split(' ')[1] }}],
                "high":[${rows.joinToString { it.split(' ')[2] }}],"low":[${rows.joinToString { it.split(' ')[3] }}],
                "close":[${rows.joinToString { it.split(' ')[4] }}],"volume":[${rows.joinToString { it.split(' ')[5] }}]}]}
        }]}}
    """.trimIndent(), now).bars

    @Test fun theLatestSessionBelongsToItsMonthInsteadOfBeingAnotherCandle() {
        // As Yahoo answers: 1 November and 1 December 2026 in New York, then the last session.
        val november = "1793505600 207 210 124 152 7000"
        val december = "1796101200 157 160 118 141 4800"
        val first = Candle(1793505600, 207.0, 210.0, 124.0, 152.0, 7000.0)
        // After the close the month has that session in it.
        assertEquals(listOf(first, Candle(1796101200, 157.0, 160.0, 118.0, 141.0, 4800.0)),
            monthly(november, december, "1798153200 140 143 139 141 116"))
        // While the next session trades it does not.
        assertEquals(listOf(first, Candle(1796101200, 157.0, 161.0, 117.0, 138.0, 4820.0)),
            monthly(november, december, "1798468711 138 161 117 138 20"))
        // The first session of a new month is that month's candle.
        assertEquals(listOf(1793505600L, 1796101200L, 1798815600L),
            monthly(november, december, "1798815600 142 144 140 143 90").map { it.time })
    }

    private class Socket(private val request: Request, val listener: WebSocketListener) : WebSocket {
        val cancelled = CountDownLatch(1)
        override fun request() = request
        override fun queueSize() = 0L
        override fun send(text: String) = true
        override fun send(bytes: ByteString) = true
        override fun close(code: Int, reason: String?) = true
        override fun cancel() = cancelled.countDown()
        fun open() = listener.onOpen(this, Response.Builder().request(request)
            .protocol(Protocol.HTTP_1_1).code(101).message("Switching Protocols").build())
    }

    /** Answers history itself and hands each stream to the test. */
    private class Streams(older: (Int) -> Int = { 200 }) : OkHttpClient() {
        val olderAsked = java.util.concurrent.atomic.AtomicInteger()
        val sockets = java.util.concurrent.LinkedBlockingQueue<Socket>()
        private val http = OkHttpClient.Builder().addInterceptor { chain ->
            val before = chain.request().url.queryParameter("endTime") != null
            val code = if (before) older(olderAsked.incrementAndGet()) else 200
            val time = if (before) 1799992800000 else 1799996400000
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(code).message("Reply")
                .body("""[[$time,"5","7","4","6","2"]]""".toResponseBody()).build()
        }.build()
        override fun newCall(request: Request) = http.newCall(request)
        override fun newWebSocket(request: Request, listener: WebSocketListener): WebSocket =
            Socket(request, listener).also(sockets::add)
        fun next(): Socket = requireNotNull(sockets.poll(4, TimeUnit.SECONDS))
    }

    @Test fun leavingALayoutClosesEveryStreamItOpened() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val streams = Streams()
        val grid = List(8) { spot.copy(instrument = Instrument("BINANCE", "ROW${it}USDT")) }
        SeriesPool { ChartSession(cache, streams).also { sessions.add(it) } }.use { pool ->
            runner.runOnMainSync { pool.display(grid) {} }
            val opened = List(8) { streams.next() }
            runner.runOnMainSync { pool.display(listOf(grid[3])) {} }
            val (kept, left) = opened.partition { "row3usdt" in it.request().url.toString() }
            for (socket in left) assertTrue(socket.cancelled.await(4, TimeUnit.SECONDS))
            assertEquals(1L, kept.single().cancelled.count)
            runner.runOnMainSync { pool.display(emptyList()) {} }
            assertTrue(kept.single().cancelled.await(4, TimeUnit.SECONDS))
            assertTrue(streams.sockets.isEmpty())
        }
    }

    @Test fun aPairWithoutTradesIsConnectedOnceItsStreamOpens() {
        val streams = Streams()
        val connected = CountDownLatch(1)
        Feed(cache, streams) {
            if (it.status == QuoteState.Status.STREAMING) connected.countDown()
        }.also { feeds.add(it) }.use { feed ->
            feed.start(spot)
            val socket = streams.next()
            socket.open()
            assertTrue(connected.await(4, TimeUnit.SECONDS))
            assertEquals(1L, socket.cancelled.count)
        }
    }

    @Test fun olderCandlesRefusedForAMomentLoadWhileTheStreamStaysConnected() {
        val streams = Streams { if (it == 1) 500 else 200 }
        val connected = CountDownLatch(1)
        val refused = CountDownLatch(1)
        val loaded = CountDownLatch(1)
        Feed(cache, streams, pagingPause = 2) {
            if (it.status == QuoteState.Status.STREAMING) connected.countDown()
            if (it.pagingError != null) refused.countDown()
            if (it.history?.bars?.size == 2) loaded.countDown()
        }.also { feeds.add(it) }.use { feed ->
            feed.start(spot)
            val socket = streams.next()
            socket.open()
            assertTrue(connected.await(4, TimeUnit.SECONDS))
            feed.older(spot)
            assertTrue(refused.await(4, TimeUnit.SECONDS))
            // The chart asks again at once, and then not until it has more candles.
            feed.older(spot)
            assertFalse(loaded.await(500, TimeUnit.MILLISECONDS))
            assertEquals(1, streams.olderAsked.get())
            assertTrue(loaded.await(6, TimeUnit.SECONDS))
            assertEquals(2, streams.olderAsked.get())
            assertEquals(1L, socket.cancelled.count)
        }
    }

    @Test fun historyRespectsProviderSessionAndRecoversFromPartialWrites() {
        val data = Quotes.parse(yahoo, body(), now)
        cache.write(data)
        assertEquals(data, cache.read(yahoo))
        assertNull(cache.read(yahoo.copy(hours = Hours.REGULAR)))
        assertNull(cache.read(yahoo.copy(instrument = Instrument("IBKR", "NVDA"))))
        val f = cacheRoot.listFiles()!!.single()
        f.writeBytes(f.readBytes().take(17).toByteArray())
        assertNull(cache.read(yahoo))
        cache.write(data)
        assertEquals(data, cache.read(yahoo))
    }

    @Test fun aSlowSessionClosingCannotReplaceANewerChart() {
        val fresh = Quotes.parse(yahoo, body(), now)
        cache.write(fresh)
        cache.write(fresh.copy(asOf = now - 1, bars = fresh.bars.dropLast(1)))
        cache.write(fresh.copy(bars = fresh.bars.dropLast(1)))
        assertEquals(fresh, cache.read(yahoo))
    }

    @Test fun refreshReplacesOverlapButOlderRequestsKeepTheLatestCandle() {
        val newest = Quotes.parse(yahoo, body(), now)
        val old = History(yahoo, listOf(1L, 95L, 100L, 200L).map { Candle(it, 2.0, 3.0, 1.0, 1.5, 0.0) }, now - 1)
        val result = Quotes.merge(old, newest, false)
        assertEquals(listOf(1L, 95L, 100L, 300L, 400L), result.bars.map { it.time })
        assertEquals(4.0, result.bars[2].close, 0.0)
        assertEquals(result, Quotes.merge(newest, old, true))
    }

    @Test fun switchingFeedsDiscardsLateResultsAndFreshensTheRightPreview() {
        val amd = yahoo.copy(instrument = Instrument("YAHOO", "AMD"))
        cache.write(Quotes.parse(amd, body("AMD"), now - 10))
        val pending = CountDownLatch(1)
        val complete = CountDownLatch(1)
        val release = CountDownLatch(1)
        val seen = CopyOnWriteArrayList<QuoteState>()
        val client = OkHttpClient.Builder().addInterceptor { chain ->
            val symbol = chain.request().url.pathSegments.last()
            if (symbol == "NVDA") {
                pending.countDown()
                release.await(6, TimeUnit.SECONDS)
            }
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(200)
                .message("OK").body(body(symbol).toResponseBody()).build()
        }.build()
        Feed(cache, client) {
            seen.add(it)
            if (it.series == amd && it.status == QuoteState.Status.DELAYED) complete.countDown()
        }.also { feeds.add(it) }.use { feed ->
            try {
                feed.start(yahoo)
                assertTrue(pending.await(4, TimeUnit.SECONDS))
                feed.start(amd)
                assertTrue(complete.await(4, TimeUnit.SECONDS))
            } finally { release.countDown() }
            InstrumentationRegistry.getInstrumentation().waitForIdleSync()
            assertEquals(listOf(QuoteState.Status.SAVED, QuoteState.Status.DELAYED), seen.map { it.status })
            assertTrue(seen.all { it.history?.series == amd })
        }
    }

    @Test fun duplicateTilesShareOneRequestAndFocusingDoesNotRefetchUntilResume() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val calls = CopyOnWriteArrayList<String>()
        val ready = CountDownLatch(8)
        val resumed = CountDownLatch(1)
        val grid = List(8) { yahoo.copy(instrument = Instrument("YAHOO", "ROW$it")) }
        val client = OkHttpClient.Builder().addInterceptor { chain ->
            val symbol = chain.request().url.pathSegments.last()
            calls.add(symbol)
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(200)
                .message("OK").body(body(symbol).toResponseBody()).build()
        }.build()
        val views = mutableSetOf<String>()
        SeriesPool { ChartSession(cache, client).also { sessions.add(it) } }.use { pool ->
            runner.runOnMainSync {
                pool.display(grid + grid.reversed()) { event ->
                    if (event.status == QuoteState.Status.DELAYED && views.add(event.series.key)) ready.countDown()
                }
            }
            assertTrue(ready.await(6, TimeUnit.SECONDS))
            val expected = grid[3]
            var shown: QuoteState? = null
            runner.runOnMainSync {
                pool.display(listOf(expected)) { shown = it }
                assertEquals(expected, shown?.history?.series)
                assertEquals(8, sessions.size)
                pool.display(emptyList()) {}
                pool.display(listOf(expected)) {
                    if (it.status == QuoteState.Status.DELAYED) resumed.countDown()
                }
            }
            assertTrue(resumed.await(4, TimeUnit.SECONDS))
            runner.runOnMainSync { pool.detach() }
            assertEquals((grid + expected).map { it.instrument.ticker }.sorted(), calls.sorted())
        }
    }

    @Test fun orientationReusesTheStreamAndBackNavigationStopsIt() {
        val count = java.util.concurrent.atomic.AtomicInteger()
        val delivered = CountDownLatch(1)
        val client = OkHttpClient.Builder().addInterceptor { chain ->
            count.incrementAndGet()
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(200)
                .message("OK").body(body().toResponseBody()).build()
        }.build()
        val instrument = InstrumentationRegistry.getInstrumentation()
        ChartSession(cache, client).also { sessions.add(it) }.use { session ->
            instrument.runOnMainSync {
                session.listener = { if (it.status == QuoteState.Status.DELAYED) delivered.countDown() }
                session.show(yahoo)
            }
            assertTrue(delivered.await(4, TimeUnit.SECONDS))
            var shown: QuoteState? = null
            instrument.runOnMainSync {
                session.listener = null
                session.show(yahoo)
                session.listener = { shown = it }
            }
            assertEquals(yahoo, shown?.history?.series)
            assertEquals(1, count.get())
            instrument.runOnMainSync {
                session.listener = null
                session.show(null)
                shown = null
                session.listener = { shown = it }
            }
            assertNull(shown)
        }
    }

    @Test fun olderCandlesAskedForWhileOfflineLoadAfterReconnecting() {
        val daily = yahoo.copy(interval = Interval.DAY)
        val count = java.util.concurrent.atomic.AtomicInteger()
        val offline = CountDownLatch(1)
        val older = CountDownLatch(1)
        cache.write(Quotes.parse(daily, body(), now - 1000))
        val client = OkHttpClient.Builder().addInterceptor { chain ->
            if (count.incrementAndGet() == 1) throw java.io.IOException()
            // The first candle of the page is at 100.
            if (chain.request().url.queryParameter("period2") == "100") older.countDown()
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(200)
                .message("OK").body(body().toResponseBody()).build()
        }.build()
        Feed(cache, client) {
            if (it.status == QuoteState.Status.OFFLINE) offline.countDown()
        }.also { feeds.add(it) }.use { feed ->
            feed.start(daily)
            assertTrue(offline.await(4, TimeUnit.SECONDS))
            feed.older(daily)
            assertTrue(older.await(6, TimeUnit.SECONDS))
        }
    }

    @Test fun aDroppedRequestKeepsPreviewAndRecoversWithoutASecondTap() {
        val count = java.util.concurrent.atomic.AtomicInteger()
        val delivered = CountDownLatch(1)
        val seen = CopyOnWriteArrayList<QuoteState>()
        cache.write(Quotes.parse(yahoo, body(), now - 1000))
        val client = OkHttpClient.Builder().addInterceptor { chain ->
            if (count.incrementAndGet() == 1) throw java.io.IOException()
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(200)
                .message("OK").body(body().toResponseBody()).build()
        }.build()
        Feed(cache, client) {
            seen.add(it)
            if (it.status == QuoteState.Status.DELAYED) delivered.countDown()
        }.also { feeds.add(it) }.use { feed ->
            feed.start(yahoo)
            assertTrue(delivered.await(6, TimeUnit.SECONDS))
            assertEquals(listOf(QuoteState.Status.SAVED, QuoteState.Status.OFFLINE, QuoteState.Status.DELAYED),
                seen.map { it.status })
            assertEquals(now - 1000, seen[1].history?.asOf)
            assertEquals(2, count.get())
        }
    }
}
