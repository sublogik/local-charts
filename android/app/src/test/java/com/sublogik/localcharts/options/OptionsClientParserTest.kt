package com.sublogik.localcharts.options

import com.sublogik.localcharts.data.Quotes
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

class OptionsClientParserTest {

    private val sampleYahooJson = """
        {
          "optionChain": {
            "result": [{
              "underlyingSymbol": "AAPL",
              "expirationDates": [1799971200, 1797552000, 1797552000],
              "quote": {
                "symbol": "AAPL",
                "exchange": "NMS",
                "quoteType": "EQUITY",
                "currency": "USD",
                "regularMarketPrice": 201.5,
                "regularMarketChangePercent": 1.34
              },
              "options": [{
                "expirationDate": 1797552000,
                "calls": [
                  {"contractSymbol":"AAPL261218C00210000","strike":210.0,"lastPrice":1.2},
                  {"contractSymbol":"AAPL261218C00200000","strike":200.0,"lastPrice":4.35,"bid":4.3,"ask":4.4,"volume":1200,"openInterest":5400,"impliedVolatility":0.25,"inTheMoney":true},
                  {"strike":220.0}
                ],
                "puts": [
                  {"contractSymbol":"AAPL261218P00200000","strike":200.0,"lastPrice":2.1,"bid":0.0,"ask":0.0,"impliedVolatility":0.0312596875}
                ]
              }]
            }],
            "error": null
          }
        }
    """.trimIndent()

    @Test
    fun parsesYahooChainSortedDedupedAndDropsResidualIv() {
        val result = OptionsJsonParser.parse(sampleYahooJson, "AAPL", 1_795_000_000_000L)
        assertTrue(result is OptionsFetchResult.Success)
        val chain = (result as OptionsFetchResult.Success).chain

        assertEquals("AAPL", chain.underlying)
        assertEquals(201.5, chain.spot!!, 1e-9)
        assertEquals(1.34, chain.changePct!!, 1e-9)
        assertEquals(2, chain.expiries.size)
        assertTrue(chain.expiries[0] < chain.expiries[1])
        assertEquals(chain.expiries[0], chain.expiryDay)

        // Entry with no contractSymbol is skipped; strikes are sorted ascending.
        assertEquals(listOf(200.0, 210.0), chain.rows.map { it.strike })

        val call200 = chain.rows[0].call!!
        assertEquals(4.3, call200.bid!!, 1e-9)
        assertEquals(4.4, call200.ask!!, 1e-9)
        assertEquals(4.35, call200.last!!, 1e-9)
        assertEquals(1200L, call200.volume)
        assertEquals(5400L, call200.openInterest)
        assertEquals(0.25, call200.impliedVolatility!!, 1e-9)
        assertTrue(call200.inTheMoney)

        // Put with bid=0 & ask=0 maps them to null and drops Yahoo's residual 3.1% IV.
        val put200 = chain.rows[0].put!!
        assertNull(put200.bid)
        assertNull(put200.ask)
        assertNull(put200.impliedVolatility)
        assertEquals(2.1, put200.last!!, 1e-9)
    }

    @Test
    fun fallsBackToRegularMarketPreviousCloseWhenRegularMarketPriceOmittedOrZero() {
        fun quoteJson(priceField: String): String = """
            {
              "optionChain": {
                "result": [{
                  "underlyingSymbol": "AAPL",
                  "expirationDates": [1797552000],
                  "quote": {
                    "symbol": "AAPL",
                    "exchange": "NMS",
                    "quoteType": "EQUITY",
                    "currency": "USD",
                    $priceField
                  },
                  "options": [{
                    "expirationDate": 1797552000,
                    "calls": [{"contractSymbol":"AAPL261218C00200000","strike":200.0,"lastPrice":4.35}],
                    "puts": []
                  }]
                }],
                "error": null
              }
            }
        """.trimIndent()

        // Omitted regularMarketPrice -> falls back to regularMarketPreviousClose.
        val omitted = OptionsJsonParser.parse(
            quoteJson(""""regularMarketPreviousClose": 199.75"""), "AAPL", 1000L
        ) as OptionsFetchResult.Success
        assertEquals(199.75, omitted.chain.spot!!, 1e-9)

        // Zero regularMarketPrice -> falls back to regularMarketPreviousClose.
        val zeroed = OptionsJsonParser.parse(
            quoteJson(""""regularMarketPrice": 0.0, "regularMarketPreviousClose": 198.5"""), "AAPL", 1000L
        ) as OptionsFetchResult.Success
        assertEquals(198.5, zeroed.chain.spot!!, 1e-9)

        // Null regularMarketPrice -> falls back to regularMarketPreviousClose.
        val nulled = OptionsJsonParser.parse(
            quoteJson(""""regularMarketPrice": null, "regularMarketPreviousClose": 197.25"""), "AAPL", 1000L
        ) as OptionsFetchResult.Success
        assertEquals(197.25, nulled.chain.spot!!, 1e-9)

        // Positive regularMarketPrice takes precedence over regularMarketPreviousClose.
        val live = OptionsJsonParser.parse(
            quoteJson(""""regularMarketPrice": 202.1, "regularMarketPreviousClose": 199.75"""), "AAPL", 1000L
        ) as OptionsFetchResult.Success
        assertEquals(202.1, live.chain.spot!!, 1e-9)

        // Both missing/zero -> spot remains null.
        val neither = OptionsJsonParser.parse(
            quoteJson(""""regularMarketPrice": 0.0, "regularMarketPreviousClose": 0.0"""), "AAPL", 1000L
        ) as OptionsFetchResult.Success
        assertNull(neither.chain.spot)
    }

    @Test
    fun classifiesUnsupportedMarketsHonestly() {
        assertEquals(UnsupportedReason.CRYPTO, OptionsJsonParser.preflightUnsupported("BTC-USD"))
        assertEquals(UnsupportedReason.CRYPTO, OptionsJsonParser.preflightUnsupported("BINANCE:BTCUSDT"))
        assertEquals(UnsupportedReason.FOREX, OptionsJsonParser.preflightUnsupported("EURUSD=X"))
        assertEquals(UnsupportedReason.FUTURES, OptionsJsonParser.preflightUnsupported("ES=F"))
        assertEquals(UnsupportedReason.NON_US_OR_INDEX, OptionsJsonParser.preflightUnsupported("^GSPC"))
        assertNull(OptionsJsonParser.preflightUnsupported("AAPL"))
        assertNull(OptionsJsonParser.preflightUnsupported("SPY"))

        val noOptionsJson = """
            {"optionChain":{"result":[{"underlyingSymbol":"XYZ","expirationDates":[],"quote":{"exchange":"NYQ","quoteType":"EQUITY","currency":"USD"},"options":[]}],"error":null}}
        """.trimIndent()
        val resNone = OptionsJsonParser.parse(noOptionsJson, "XYZ", 1000L)
        assertEquals(OptionsFetchResult.Unsupported("XYZ", UnsupportedReason.NO_OPTIONS_LISTED), resNone)

        val londonJson = """
            {"optionChain":{"result":[{"underlyingSymbol":"VOD.L","expirationDates":[1797552000],"quote":{"exchange":"LSE","quoteType":"EQUITY","currency":"GBp"},"options":[]}],"error":null}}
        """.trimIndent()
        val resAbroad = OptionsJsonParser.parse(londonJson, "VOD.L", 1000L)
        assertEquals(OptionsFetchResult.Unsupported("VOD.L", UnsupportedReason.NON_US_OR_INDEX), resAbroad)

        val emptyResults = """{"optionChain":{"result":[],"error":null}}"""
        val resEmpty = OptionsJsonParser.parse(emptyResults, "UNLISTED", 1000L)
        assertEquals(OptionsFetchResult.Unsupported("UNLISTED", UnsupportedReason.NO_OPTIONS_LISTED), resEmpty)
    }

    @Test
    fun cookieCrumbAndUrlHelpersMatchDesktopRules() {
        val header = OptionsJsonParser.cookieHeader(
            listOf(
                "A3=d=AQAB&S=xyz; Expires=Thu, 2 Dec 2027 04:56:21 GMT; Secure",
                "B=abc; Path=/",
                "Secure"
            )
        )
        assertEquals("A3=d=AQAB&S=xyz; B=abc", header)
        assertNull(OptionsJsonParser.cookieHeader(emptyList()))

        assertTrue(OptionsJsonParser.isValidCrumb("Dk3r.TZ9aXy"))
        for (bad in listOf("", "two words", "<html>", "{\"finance\":{}}", "Too Many Requests", "Invalid Crumb")) {
            assertFalse(OptionsJsonParser.isValidCrumb(bad))
        }
        assertTrue(OptionsJsonParser.refusesCrumb("""{"finance":{"error":{"description":"Invalid Crumb"}}}"""))
        assertFalse(OptionsJsonParser.refusesCrumb("""{"optionChain":{"result":[]}}"""))

        val url = OptionsJsonParser.buildOptionsUrl("aapl", 20805L, "crumb1")
        assertEquals(
            "https://query1.finance.yahoo.com/v7/finance/options/AAPL?date=1797552000&crumb=crumb1",
            url.toString()
        )
    }

    @Test
    fun lruCacheEnforcesTwelveExpiryBound() {
        val cache = OptionsChainCache(12)
        for (i in 1..15) {
            cache.put(
                OptionChainData(
                    underlying = "AAPL",
                    spot = 200.0,
                    changePct = 0.0,
                    expiries = listOf(20_000L + i),
                    expiryDay = 20_000L + i,
                    rows = emptyList(),
                    fetchedAtMs = 1000L * i
                )
            )
        }
        assertEquals(12, cache.size())
        assertNull(cache.get("AAPL", 20_001L))
        assertNull(cache.get("AAPL", 20_002L))
        assertNull(cache.get("AAPL", 20_003L))
        assertNotNull(cache.get("AAPL", 20_004L))
        assertNotNull(cache.get("AAPL", 20_015L))

        // Touching 20_004 refreshes its recency, so adding 20_016 evicts 20_005 instead.
        cache.put(
            OptionChainData(
                underlying = "AAPL",
                spot = 200.0,
                changePct = 0.0,
                expiries = listOf(20_016L),
                expiryDay = 20_016L,
                rows = emptyList(),
                fetchedAtMs = 16_000L
            )
        )
        assertEquals(12, cache.size())
        assertNotNull(cache.get("AAPL", 20_004L))
        assertNull(cache.get("AAPL", 20_005L))
    }

    @Test
    fun boundedBodyReaderRejectsOversizedPayloads() {
        val media = "application/json".toMediaType()
        val exact = "a".repeat(64).toResponseBody(media)
        assertEquals(64, OptionsJsonParser.readBoundedBody(exact, 64L)?.length)

        val oversized = "a".repeat(65).toResponseBody(media)
        assertNull(OptionsJsonParser.readBoundedBody(oversized, 64L))

        assertNull(OptionsJsonParser.readBoundedBody(null, 64L))
    }

    @Test
    fun handshakeRateLimitReturnsRateLimitedWithoutUnauthenticatedFallback() {
        val optionsHostHits = AtomicInteger(0)
        val cookieHits = AtomicInteger(0)
        val http = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val url = chain.request().url.toString()
                when {
                    url.contains("fc.yahoo.com") -> {
                        cookieHits.incrementAndGet()
                        Response.Builder()
                            .request(chain.request())
                            .protocol(Protocol.HTTP_1_1)
                            .code(429)
                            .message("Too Many Requests")
                            .body("Too Many Requests".toResponseBody("text/plain".toMediaType()))
                            .build()
                    }
                    url.contains("/v7/finance/options/") -> {
                        optionsHostHits.incrementAndGet()
                        Response.Builder()
                            .request(chain.request())
                            .protocol(Protocol.HTTP_1_1)
                            .code(401)
                            .message("Unauthorized")
                            .body("Unauthorized".toResponseBody("text/plain".toMediaType()))
                            .build()
                    }
                    else -> throw IOException("Unexpected URL: $url")
                }
            }
            .build()

        val client = OptionsClient(http)
        try {
            val firstLatch = CountDownLatch(1)
            val firstRes = AtomicReference<OptionsFetchResult>()
            client.fetch("AAPL", null) {
                firstRes.set(it)
                firstLatch.countDown()
            }
            assertTrue(firstLatch.await(5, TimeUnit.SECONDS))
            assertEquals(OptionsFetchResult.Failure(ErrorKind.RATE_LIMITED), firstRes.get())
            assertEquals("Must not send unauthenticated options requests after 429 handshake", 0, optionsHostHits.get())
            assertEquals(1, cookieHits.get())

            // Subsequent request while barred must immediately return RATE_LIMITED without re-hitting fc.yahoo.com.
            val secondLatch = CountDownLatch(1)
            val secondRes = AtomicReference<OptionsFetchResult>()
            client.fetch("AAPL", null) {
                secondRes.set(it)
                secondLatch.countDown()
            }
            assertTrue(secondLatch.await(5, TimeUnit.SECONDS))
            assertEquals(OptionsFetchResult.Failure(ErrorKind.RATE_LIMITED), secondRes.get())
            assertEquals("Handshake backoff must not be overwritten or retried early", 1, cookieHits.get())
            assertEquals(0, optionsHostHits.get())
        } finally {
            client.close()
        }
    }

    @Test
    fun cancelledRequestOnHost1DoesNotFallThroughToHost2() {
        val host1Entered = CountDownLatch(1)
        val host2Hits = AtomicInteger(0)
        val delivered = AtomicInteger(0)

        val http = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val url = chain.request().url.toString()
                when {
                    url.contains("fc.yahoo.com") -> Response.Builder()
                        .request(chain.request())
                        .protocol(Protocol.HTTP_1_1)
                        .code(404)
                        .message("Not Found")
                        .addHeader("Set-Cookie", "A3=ok; Path=/")
                        .body("".toResponseBody("text/plain".toMediaType()))
                        .build()
                    url.contains("getcrumb") -> Response.Builder()
                        .request(chain.request())
                        .protocol(Protocol.HTTP_1_1)
                        .code(200)
                        .message("OK")
                        .body("crumb1".toResponseBody("text/plain".toMediaType()))
                        .build()
                    url.contains(OptionsJsonParser.YAHOO_HOST_1) -> {
                        host1Entered.countDown()
                        // Simulate cancellation while host1 is in-flight.
                        val deadline = System.currentTimeMillis() + 3_000L
                        while (!chain.call().isCanceled() && System.currentTimeMillis() < deadline) {
                            Thread.sleep(10)
                        }
                        throw IOException("Canceled")
                    }
                    url.contains(OptionsJsonParser.YAHOO_HOST_2) -> {
                        host2Hits.incrementAndGet()
                        Response.Builder()
                            .request(chain.request())
                            .protocol(Protocol.HTTP_1_1)
                            .code(200)
                            .message("OK")
                            .body(sampleYahooJson.toResponseBody("application/json".toMediaType()))
                            .build()
                    }
                    else -> throw IOException("Unexpected URL: $url")
                }
            }
            .build()

        val client = OptionsClient(http)
        try {
            client.fetch("AAPL", null) { delivered.incrementAndGet() }
            assertTrue(host1Entered.await(5, TimeUnit.SECONDS))
            client.cancelPending()
            Thread.sleep(150)
            assertEquals("Cancelled host1 call must never fall through to host2", 0, host2Hits.get())
            assertEquals("Cancelled request must not deliver result", 0, delivered.get())
        } finally {
            client.close()
        }
    }

    @Test
    fun backgroundPrefetchWarmsNextTwoExpiriesAndCancelsOnSwitchOrPause() {
        val exp1 = 20_805L
        val exp2 = 20_812L
        val exp3 = 20_819L
        val exp4 = 20_826L
        val optionsHits = AtomicInteger(0)

        fun chainJson(expDay: Long): String = """
            {
              "optionChain": {
                "result": [{
                  "underlyingSymbol": "AAPL",
                  "expirationDates": [${exp1 * 86400}, ${exp2 * 86400}, ${exp3 * 86400}, ${exp4 * 86400}],
                  "quote": {
                    "symbol": "AAPL",
                    "exchange": "NMS",
                    "quoteType": "EQUITY",
                    "currency": "USD",
                    "regularMarketPrice": 201.5,
                    "regularMarketChangePercent": 0.5
                  },
                  "options": [{
                    "expirationDate": ${expDay * 86400},
                    "calls": [{"contractSymbol":"AAPL261218C00200000","strike":200.0,"lastPrice":4.35}],
                    "puts": [{"contractSymbol":"AAPL261218P00200000","strike":200.0,"lastPrice":2.1}]
                  }]
                }],
                "error": null
              }
            }
        """.trimIndent()

        val http = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val url = chain.request().url
                when {
                    url.host.contains("fc.yahoo.com") -> Response.Builder()
                        .request(chain.request())
                        .protocol(Protocol.HTTP_1_1)
                        .code(404)
                        .message("Not Found")
                        .addHeader("Set-Cookie", "A3=ok; Path=/")
                        .body("".toResponseBody("text/plain".toMediaType()))
                        .build()
                    url.encodedPath.contains("getcrumb") -> Response.Builder()
                        .request(chain.request())
                        .protocol(Protocol.HTTP_1_1)
                        .code(200)
                        .message("OK")
                        .body("crumb1".toResponseBody("text/plain".toMediaType()))
                        .build()
                    url.encodedPath.contains("/v7/finance/options/") -> {
                        optionsHits.incrementAndGet()
                        val dateSec = url.queryParameter("date")?.toLongOrNull()
                        val day = dateSec?.let { it / 86_400L } ?: exp1
                        Response.Builder()
                            .request(chain.request())
                            .protocol(Protocol.HTTP_1_1)
                            .code(200)
                            .message("OK")
                            .body(chainJson(day).toResponseBody("application/json".toMediaType()))
                            .build()
                    }
                    else -> throw IOException("Unexpected URL: $url")
                }
            }
            .build()

        val client = OptionsClient(http)
        try {
            val primaryLatch = CountDownLatch(1)
            val primaryChain = AtomicReference<OptionChainData>()
            client.fetch("AAPL", exp1) { res ->
                if (res is OptionsFetchResult.Success) primaryChain.set(res.chain)
                primaryLatch.countDown()
            }
            assertTrue(primaryLatch.await(5, TimeUnit.SECONDS))
            val chain1 = primaryChain.get()!!
            assertEquals(1, optionsHits.get())

            val prefetchLatch = CountDownLatch(2)
            client.prefetchAdjacent(chain1, maxCount = 2) { prefetchLatch.countDown() }
            assertTrue(prefetchLatch.await(5, TimeUnit.SECONDS))
            assertEquals(3, optionsHits.get())
            assertNotNull(client.cache.get("AAPL", exp2))
            assertNotNull(client.cache.get("AAPL", exp3))
            assertNull("Must prefetch at most maxCount=2 adjacent expiries", client.cache.get("AAPL", exp4))

            // Tapping prefetched expiry 2 must hit cache synchronously with 0 new HTTP requests.
            val cachedLatch = CountDownLatch(1)
            val cachedRes = AtomicReference<OptionsFetchResult>()
            client.fetch("AAPL", exp2) {
                cachedRes.set(it)
                cachedLatch.countDown()
            }
            assertTrue(cachedLatch.await(1, TimeUnit.SECONDS))
            assertTrue(cachedRes.get() is OptionsFetchResult.Success)
            assertEquals(3, optionsHits.get())
        } finally {
            client.close()
        }
    }

    @Test
    fun prefetchAdjacentNearTailPicksImmediatePreviousAndFetchAuxiliaryReusesPrefetchedCache() {
        val exp0 = 20_805L
        val exp1 = 20_812L
        val exp2 = 20_819L
        val exp3 = 20_826L
        val requestedExpiries = java.util.Collections.synchronizedList(mutableListOf<Long>())
        val exp3Entered = CountDownLatch(1)
        val releaseExp3 = CountDownLatch(1)

        fun chainJson(expDay: Long): String = """
            {
              "optionChain": {
                "result": [{
                  "underlyingSymbol": "AAPL",
                  "expirationDates": [${exp0 * 86400}, ${exp1 * 86400}, ${exp2 * 86400}, ${exp3 * 86400}],
                  "quote": {
                    "symbol": "AAPL",
                    "exchange": "NMS",
                    "quoteType": "EQUITY",
                    "currency": "USD",
                    "regularMarketPrice": 201.5,
                    "regularMarketChangePercent": 0.5
                  },
                  "options": [{
                    "expirationDate": ${expDay * 86400},
                    "calls": [{"contractSymbol":"AAPL261218C00200000","strike":200.0,"lastPrice":4.35}],
                    "puts": [{"contractSymbol":"AAPL261218P00200000","strike":200.0,"lastPrice":2.1}]
                  }]
                }],
                "error": null
              }
            }
        """.trimIndent()

        val http = OkHttpClient.Builder()
            .addInterceptor { chain ->
                val url = chain.request().url
                when {
                    url.host.contains("fc.yahoo.com") -> Response.Builder()
                        .request(chain.request()).protocol(Protocol.HTTP_1_1).code(404).message("Not Found")
                        .addHeader("Set-Cookie", "A3=ok; Path=/")
                        .body("".toResponseBody("text/plain".toMediaType())).build()
                    url.encodedPath.contains("getcrumb") -> Response.Builder()
                        .request(chain.request()).protocol(Protocol.HTTP_1_1).code(200).message("OK")
                        .body("crumb1".toResponseBody("text/plain".toMediaType())).build()
                    url.encodedPath.contains("/v7/finance/options/") -> {
                        val day = url.queryParameter("date")?.toLongOrNull()?.div(86_400L) ?: exp2
                        requestedExpiries.add(day)
                        if (day == exp3) {
                            exp3Entered.countDown()
                            releaseExp3.await(3, TimeUnit.SECONDS)
                        }
                        Response.Builder()
                            .request(chain.request()).protocol(Protocol.HTTP_1_1).code(200).message("OK")
                            .body(chainJson(day).toResponseBody("application/json".toMediaType())).build()
                    }
                    else -> throw IOException("Unexpected URL: $url")
                }
            }
            .build()

        val client = OptionsClient(http)
        try {
            // Primary chain at idx == expiries.size - 2 (exp2): prefetchAdjacent(maxCount=2)
            // must prefetch exp3 (idx + 1) AND exp1 (idx - 1), NOT exp0 (idx - 2).
            val primaryLatch = CountDownLatch(1)
            val chain2Ref = AtomicReference<OptionChainData>()
            client.fetch("AAPL", exp2) { res ->
                if (res is OptionsFetchResult.Success) chain2Ref.set(res.chain)
                primaryLatch.countDown()
            }
            assertTrue(primaryLatch.await(5, TimeUnit.SECONDS))

            val prefetched = java.util.Collections.synchronizedList(mutableListOf<Long>())
            val prefetchDone = CountDownLatch(2)
            client.prefetchAdjacent(chain2Ref.get()!!, maxCount = 2) { day ->
                prefetched.add(day)
                prefetchDone.countDown()
            }
            assertTrue(exp3Entered.await(5, TimeUnit.SECONDS))

            // While exp3 is still being prefetched on the executor, queue fetchAuxiliary for exp3.
            // Once prefetch finishes populating cache, fetchAuxiliary must hit cache inside the
            // executor instead of sending a duplicate network request for exp3!
            val auxLatch = CountDownLatch(1)
            val auxRes = AtomicReference<OptionsFetchResult>()
            client.fetchAuxiliary("AAPL", exp3) {
                auxRes.set(it)
                auxLatch.countDown()
            }
            releaseExp3.countDown()

            assertTrue(prefetchDone.await(5, TimeUnit.SECONDS))
            assertTrue(auxLatch.await(5, TimeUnit.SECONDS))
            assertTrue(auxRes.get() is OptionsFetchResult.Success)
            assertEquals("Neighbor order at idx=size-2 must be [idx+1, idx-1]", listOf(exp3, exp1), prefetched.toList())
            assertEquals("exp3 must be requested over HTTP exactly once", 1, requestedExpiries.count { it == exp3 })
            assertNull("exp0 (idx-2) must not be prefetched", client.cache.get("AAPL", exp0))
        } finally {
            client.close()
        }
    }

    @Test
    fun yahooOccOptionChartUsesFullIntradayLookbackAcrossClosedMarketsAndHolidays() {
        val now = 1_798_000_000L
        val occ = Instrument(Instrument.YAHOO, "AAPL270104C00332500")
        val stock = Instrument(Instrument.YAHOO, "AAPL")

        fun spanDays(inst: Instrument, interval: Interval): Long {
            val url = Quotes.page(Series(inst, interval), now, before = null)
            val p1 = url.queryParameter("period1")!!.toLong()
            val p2 = url.queryParameter("period2")!!.toLong()
            return (p2 - p1) / 86_400L
        }

        // OCC option uses full Yahoo intraday history so thin/closed-market contracts reach last traded bars.
        assertEquals(7L, spanDays(occ, Interval.MINUTE))
        assertEquals(59L, spanDays(occ, Interval.FIVE))
        assertEquals(59L, spanDays(occ, Interval.FIFTEEN))
        assertTrue(spanDays(occ, Interval.HOUR) >= 365L)

        // Stocks retain their compact default intraday windows.
        assertTrue(spanDays(stock, Interval.MINUTE) <= 5L)
        assertTrue(spanDays(stock, Interval.FIVE) <= 15L)

        // Preview for OCC intraday also spans full intraday lookback.
        val previewUrl = Quotes.preview(Series(occ, Interval.FIVE), now)
        val previewSpanDays = (previewUrl.queryParameter("period2")!!.toLong() -
            previewUrl.queryParameter("period1")!!.toLong()) / 86_400L
        assertTrue(previewSpanDays >= 58L)
    }
}
