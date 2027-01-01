package com.sublogik.localcharts.benchmarks

import com.sublogik.localcharts.ui.ScanCatalog
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

class BenchmarkPrefsAndRedactionTest {
    private class MemoryBlobStorage : KeyBlobStorage {
        var bytes: ByteArray? = null
        var wipedCount = 0
        var failRead = false

        override fun read(): ByteArray? {
            if (failRead) throw IOException("keystore locked")
            return bytes?.copyOf()
        }

        override fun write(plain: ByteArray) {
            bytes = plain.copyOf()
        }

        override fun wipe() {
            bytes = null
            wipedCount++
        }
    }

    private class MemoryPrefsStorage : PrefsStorage {
        var saved: String? = null
        override fun read(): String? = saved
        override fun write(raw: String) { saved = raw }
    }

    @Test fun prefsHideShowItemCategoryIndustryAndPersistJson() {
        val storage = MemoryPrefsStorage()
        val store = BenchmarkPrefsStore(storage)
        var prefs = store.load()

        val wti = BenchmarkCatalog.seriesById("comm_wti")!!
        val brent = BenchmarkCatalog.seriesById("comm_brent")!!
        val gold = BenchmarkCatalog.seriesById("comm_gold")!!

        assertFalse(prefs.isSeriesHidden(wti))
        assertEquals(0, prefs.hiddenSeriesCount())

        prefs = prefs.hideSeries(wti.id)
        assertTrue(prefs.isSeriesHidden(wti))
        assertFalse(prefs.isSeriesHidden(brent))
        assertEquals(1, prefs.hiddenSeriesCount())
        assertEquals(1, prefs.hiddenCommoditiesCount())

        prefs = prefs.hideCategory(Industry.ENERGY, "Crude Oil")
        assertTrue(prefs.isSeriesHidden(brent))
        assertFalse(prefs.isSeriesHidden(gold))

        prefs = prefs.hideIndustry(Industry.METALS)
        assertTrue(prefs.isSeriesHidden(gold))

        store.save(prefs)
        val reloaded = store.load()
        assertEquals(prefs, reloaded)

        val restored = reloaded.restoreAll()
        assertEquals(0, restored.hiddenSeriesCount())
        assertFalse(restored.hasAnyHidden())
    }

    @Test fun keyStoreLifecycleFailsClosedAndNeverLeaksSecrets() {
        val blob = MemoryBlobStorage()
        val ks = BenchmarkKeyStore(blob)

        assertEquals(KeyStatus(), ks.status())
        assertNull(ks.apiKey(OptionalProvider.FRED))

        assertTrue(ks.save(OptionalProvider.FRED, "  fred-secret-123  "))
        assertTrue(ks.save(OptionalProvider.EIA, "eia-secret-456"))
        assertEquals("fred-secret-123", ks.apiKey(OptionalProvider.FRED))
        assertEquals("eia-secret-456", ks.apiKey(OptionalProvider.EIA))
        assertTrue(ks.status().fred)
        assertTrue(ks.status().eia)
        assertFalse(ks.status().memoryIndex)
        assertFalse(ks.toString().contains("fred-secret"))

        // Keystore locked/corrupt -> reads fail closed, AND save() throws IOException without wiping sibling keys.
        blob.failRead = true
        assertNull(ks.apiKey(OptionalProvider.FRED))
        assertEquals(KeyStatus(), ks.status())
        try {
            ks.save(OptionalProvider.FRED, "")
            fail("expected IOException when keystore read fails during remove")
        } catch (_: IOException) {
            // Expected fail-closed behavior.
        }
        try {
            ks.save(OptionalProvider.MEMORY_INDEX, "mem-secret")
            fail("expected IOException when keystore read fails during save")
        } catch (_: IOException) {
            // Expected fail-closed behavior.
        }
        assertEquals(0, blob.wipedCount)
        blob.failRead = false
        // Sibling keys remain completely intact after transient keystore IOException!
        assertEquals("fred-secret-123", ks.apiKey(OptionalProvider.FRED))
        assertEquals("eia-secret-456", ks.apiKey(OptionalProvider.EIA))

        // Removing keys wipes the sealed blob once the last key is removed.
        assertFalse(ks.save(OptionalProvider.FRED, "   "))
        assertNull(ks.apiKey(OptionalProvider.FRED))
        assertEquals("eia-secret-456", ks.apiKey(OptionalProvider.EIA))
        assertFalse(ks.save(OptionalProvider.EIA, ""))
        assertNull(blob.bytes)
        assertEquals(1, blob.wipedCount)
    }

    @Test fun tierBSeriesFailClosedWithZeroNetworkCallsWithoutKey() {
        val networkCalls = AtomicInteger(0)
        val client = OkHttpClient.Builder()
            .addInterceptor { chain ->
                networkCalls.incrementAndGet()
                throw AssertionError("Network must not be touched for unconfigured Tier B provider: ${chain.request().url}")
            }
            .build()
        val ks = BenchmarkKeyStore(MemoryBlobStorage())
        val fetcher = BenchmarkClient(client, ks)

        assertEquals(
            FetchResult.Err(FetchError.KeyRequired(OptionalProvider.MEMORY_INDEX)),
            fetcher.fetchSeries(BenchmarkCatalog.seriesById("mem_ddr5_16g")!!, 1_000L)
        )
        assertEquals(
            FetchResult.Err(FetchError.KeyRequired(OptionalProvider.FRED)),
            fetcher.fetchSeries(BenchmarkCatalog.seriesById("fred_hy_oas")!!, 1_000L)
        )
        assertEquals(
            FetchResult.Err(FetchError.KeyRequired(OptionalProvider.EIA)),
            fetcher.fetchSeries(BenchmarkCatalog.seriesById("eia_crude_stocks")!!, 1_000L)
        )
        assertEquals(
            FetchResult.Err(FetchError.KeyRequired(OptionalProvider.ORNN)),
            fetcher.fetchSeries(BenchmarkCatalog.seriesById("ornn_h100_ocpi")!!, 1_000L)
        )
        assertEquals(0, networkCalls.get())
    }

    @Test fun errorRedactionStripsRawEncodedApiKeyAndBearerTokens() {
        val secret = "sk-live+fred/secret=9988"
        val netErr = FetchError.Network(
            "GET https://api.stlouisfed.org/fred/series/observations?series_id=CSUSHPINSA&api_key=sk-live%2Bfred%2Fsecret%3D9988&file_type=json failed (key $secret) Authorization: Bearer my-bearer-token_123"
        )
        val redacted = BenchmarkKeyStore.redactError(netErr, secret) as FetchError.Network
        assertFalse("raw secret leaked: ${redacted.message}", secret in redacted.message)
        assertFalse("encoded secret leaked: ${redacted.message}", "sk-live" in redacted.message)
        assertFalse("bearer token leaked: ${redacted.message}", "my-bearer-token_123" in redacted.message)
        assertTrue("missing api_key redaction: ${redacted.message}", "api_key=<redacted>" in redacted.message)
        assertTrue("missing bearer redaction: ${redacted.message}", "Bearer <redacted>" in redacted.message)

        val parseErr = FetchError.Parse(
            "unexpected body for https://api.eia.gov/v2/petroleum/data/?api_key=MY_EIA_TOKEN_42&frequency=weekly"
        )
        val redactedParse = BenchmarkKeyStore.redactError(parseErr, "MY_EIA_TOKEN_42") as FetchError.Parse
        assertFalse("MY_EIA_TOKEN_42" in redactedParse.message)
        assertTrue("api_key=<redacted>" in redactedParse.message)
    }

    @Test fun cacheRoundTripTtlAndPurgeOnKeyRemoval() {
        val dir = Files.createTempDirectory("lc-android-bench-cache").toFile()
        try {
            val cache = BenchmarkCache(File(dir, "history-v1.json"))
            val now = 1_800_000_000_000L
            val wti = SeriesHistory.fromUnsorted(listOf(DataPoint(20_000L, 70.0), DataPoint(20_001L, 72.0)), now)
            val mem = SeriesHistory.fromUnsorted(listOf(DataPoint(20_000L, 5.5)), now)
            val gold = SeriesHistory.fromUnsorted(listOf(DataPoint(20_000L, 2500.0)), now + 500L)

            cache.saveMerging(mapOf("comm_wti" to wti, "mem_ddr5_16g" to mem))
            val loaded = cache.load()
            assertEquals(wti, loaded["comm_wti"])
            assertEquals(mem, loaded["mem_ddr5_16g"])

            // Cadence TTL checks
            assertTrue(BenchmarkCache.isFresh(wti, Cadence.DAILY, now + 10L * 60L * 1_000L))
            assertFalse(BenchmarkCache.isFresh(wti, Cadence.DAILY, now + 31L * 60L * 1_000L))
            assertTrue(BenchmarkCache.isFresh(wti, Cadence.MONTHLY, now + 12L * 60L * 60L * 1_000L))
            assertFalse(BenchmarkCache.isFresh(wti, Cadence.MONTHLY, now + 25L * 60L * 60L * 1_000L))

            // Concurrent save merging preserves untouched entries & purges removed Tier B provider series.
            cache.saveMerging(mapOf("comm_gold" to gold), deleted = setOf("mem_ddr5_16g"))
            val afterPurge = cache.load()
            assertEquals(wti, afterPurge["comm_wti"])
            assertEquals(gold, afterPurge["comm_gold"])
            assertFalse(afterPurge.containsKey("mem_ddr5_16g"))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test fun commoditiesUniverseIsStrictlySeparatedFromStocks() {
        val snapshot = BenchmarksSnapshot(
            rows = BenchmarkCatalog.CATALOG.map { SeriesRow.empty(it, RowState.Idle) },
            histories = emptyMap(),
            prefs = BenchmarkPrefs(),
            keys = KeyStatus(),
            loadingCount = 0
        )
        val commUi = BenchmarksUiState(commoditiesDefault = true)
        val commRows = commUi.filteredRows(snapshot, commoditiesOnly = true)
        assertTrue(commRows.size >= 40)
        assertTrue("every Commodities row must have a CommodityGroup", commRows.all { it.series.isCommodity })

        // Verify zero overlap between Screener Stocks presets and Commodities universe.
        val stockSymbols = (ScanCatalog.yahooUsLargeCap + ScanCatalog.yahooUsSectors).map { it.symbol }.toSet()
        val commoditySymbols = commRows.mapNotNull { it.series.chartSymbol }.toSet()
        assertTrue(
            "Commodities and Stock presets must not overlap",
            stockSymbols.intersect(commoditySymbols).isEmpty()
        )
    }

    @Test fun tierBRejects3xxRedirectsAsStatusErrors() {
        val blob = MemoryBlobStorage()
        val ks = BenchmarkKeyStore(blob)
        ks.save(OptionalProvider.FRED, "fred-secret-key")
        val client = OkHttpClient.Builder()
            .addInterceptor { chain ->
                Response.Builder()
                    .request(chain.request())
                    .protocol(Protocol.HTTP_1_1)
                    .code(302)
                    .message("Found")
                    .header("Location", "https://evil.example/steal")
                    .body("".toResponseBody("text/plain".toMediaType()))
                    .build()
            }
            .build()
        val fetcher = BenchmarkClient(client, ks)
        val res = fetcher.fetchSeries(BenchmarkCatalog.seriesById("fred_hy_oas")!!, 1_000L)
        assertEquals(FetchResult.Err(FetchError.Status(302)), res)
    }

    @Test fun coldStartCacheHydrationSkipsRedundantNetworkFetch() {
        val dir = Files.createTempDirectory("lc-bench-coldstart").toFile()
        try {
            val now = System.currentTimeMillis()
            val cache = BenchmarkCache(File(dir, "history-v1.json"))
            val freshHist = SeriesHistory.fromUnsorted(
                listOf(DataPoint(20_000L, 71.0), DataPoint(20_001L, 72.5)),
                now
            )
            cache.saveMerging(mapOf("comm_wti" to freshHist))

            val networkCalls = AtomicInteger(0)
            val http = OkHttpClient.Builder()
                .addInterceptor { chain ->
                    networkCalls.incrementAndGet()
                    throw IOException("network should not be called for fresh cached series: ${chain.request().url}")
                }
                .build()
            val ks = BenchmarkKeyStore(MemoryBlobStorage())
            val session = BenchmarkSession(
                prefsStore = BenchmarkPrefsStore(MemoryPrefsStorage()),
                keyStore = ks,
                cache = cache,
                client = BenchmarkClient(http, ks),
                postToMain = { it() }
            )
            val hydrated = CountDownLatch(1)
            session.watch {
                if (session.snapshot().history("comm_wti") != null) hydrated.countDown()
            }
            session.requestSeries(listOf("comm_wti"), force = false)
            assertTrue("cache should hydrate comm_wti", hydrated.await(3, TimeUnit.SECONDS))
            // Give worker queue a moment to confirm no redundant network fetch fired.
            Thread.sleep(150)
            assertEquals(0, networkCalls.get())
            assertEquals(72.5, session.snapshot().row("comm_wti")!!.latest!!, 1e-9)
            session.close()
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test fun keyRemovalRaceNeverResurrectsTierBCacheOrClobbersKeyRequired() {
        val dir = Files.createTempDirectory("lc-bench-keyrace").toFile()
        try {
            val fetchStarted = CountDownLatch(1)
            val allowResponse = CountDownLatch(1)
            val http = OkHttpClient.Builder()
                .addInterceptor { chain ->
                    fetchStarted.countDown()
                    allowResponse.await(5, TimeUnit.SECONDS)
                    Response.Builder()
                        .request(chain.request())
                        .protocol(Protocol.HTTP_1_1)
                        .code(200)
                        .message("OK")
                        .body("""{"observations":[{"date":"2026-12-30","value":"3.14"}]}""".toResponseBody("application/json".toMediaType()))
                        .build()
                }
                .build()
            val ks = BenchmarkKeyStore(MemoryBlobStorage())
            ks.save(OptionalProvider.FRED, "fred-live-key")
            val cache = BenchmarkCache(File(dir, "history-v1.json"))
            val session = BenchmarkSession(
                prefsStore = BenchmarkPrefsStore(MemoryPrefsStorage()),
                keyStore = ks,
                cache = cache,
                client = BenchmarkClient(http, ks),
                postToMain = { it() }
            )
            session.requestSeries(listOf("fred_hy_oas"), force = true)
            assertTrue("Tier B fetch should start", fetchStarted.await(3, TimeUnit.SECONDS))

            // Remove the FRED key while the HTTP request is in flight!
            val removed = CountDownLatch(1)
            session.saveOptionalKey(OptionalProvider.FRED, "") { configured, err ->
                assertFalse(configured)
                assertNull(err)
                removed.countDown()
            }
            assertTrue("key removal should complete", removed.await(3, TimeUnit.SECONDS))

            // Now let the stale in-flight HTTP response arrive.
            allowResponse.countDown()
            Thread.sleep(200)

            val snap = session.snapshot()
            assertNull("stale Tier B fetch must not resurrect memory history", snap.history("fred_hy_oas"))
            assertEquals(RowState.KeyRequired(OptionalProvider.FRED), snap.row("fred_hy_oas")!!.state)
            assertNull("stale Tier B fetch must not resurrect disk cache", cache.load()["fred_hy_oas"])
            session.close()
        } finally {
            dir.deleteRecursively()
        }
    }
}
