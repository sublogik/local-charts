package com.sublogik.localcharts.benchmarks

import android.app.Application
import android.os.Handler
import android.os.Looper
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.util.EnumMap
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Live HTTP fetchers for Tier A keyless and Tier B optional-key benchmark sources.
 *
 * Security invariants:
 * - Tier B optional BYO keys are read ONLY for their own provider and fail closed
 *   (`FetchError.KeyRequired`) with ZERO network traffic when unconfigured.
 * - Tier B requests use a non-redirecting client (`followRedirects=false`, `followSslRedirects=false`)
 *   and validate host pinning against `provider.host` so keys can never be redirected elsewhere.
 * - Every Tier B error passes through `BenchmarkKeyStore.redactError`.
 * - `fredgraph.csv` is NEVER scraped; FRED always uses the official `api.stlouisfed.org` JSON API.
 */
internal class BenchmarkClient(
    baseClient: OkHttpClient,
    private val keyStore: BenchmarkKeyStore
) {
    private val tierAClient: OkHttpClient = baseClient.newBuilder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(16, TimeUnit.SECONDS)
        .callTimeout(25, TimeUnit.SECONDS)
        .followRedirects(true)
        .followSslRedirects(false)
        .build()

    // Tier B strictly disables redirects so Authorization / api_key can never leak to another host.
    private val tierBClient: OkHttpClient = baseClient.newBuilder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(16, TimeUnit.SECONDS)
        .callTimeout(25, TimeUnit.SECONDS)
        .followRedirects(false)
        .followSslRedirects(false)
        .build()

    fun fetchSeries(series: BenchmarkSeries, nowMs: Long = System.currentTimeMillis()): FetchResult<SeriesHistory> {
        return when (val spec = series.source) {
            is SourceSpec.Yahoo -> fetchYahooSymbol(spec.symbol, nowMs)
            is SourceSpec.YahooFormula -> {
                val legs = LinkedHashMap<String, SeriesHistory>(spec.formula.legs.size)
                for (sym in spec.formula.legs) {
                    when (val res = fetchYahooSymbol(sym, nowMs)) {
                        is FetchResult.Ok -> legs[sym] = res.value
                        is FetchResult.Err -> return res
                    }
                }
                val combined = BenchmarkMath.evaluateFormula(spec.formula, legs, nowMs)
                if (combined != null) FetchResult.Ok(combined)
                else FetchResult.Err(FetchError.Parse("no overlapping dates for formula legs"))
            }
            is SourceSpec.Bls -> {
                val (endYear, _, _) = BenchmarkMath.civilFromDays(BenchmarkMath.floorDiv(nowMs, BenchmarkMath.DAY_MS))
                val startYear = endYear - 9
                val payload = """{"seriesid":["${spec.seriesId}"],"startyear":"$startYear","endyear":"$endYear"}"""
                when (val body = postJson(tierAClient, "https://api.bls.gov/publicAPI/v1/timeseries/data/", payload)) {
                    is FetchResult.Ok -> BenchmarkParsers.parseBlsV1(body.value, spec.seriesId, nowMs)
                    is FetchResult.Err -> body
                }
            }
            is SourceSpec.BankOfCanada -> {
                val enc = BenchmarkParsers.percentEncode(spec.seriesId)
                val url = "https://www.bankofcanada.ca/valet/observations/$enc/json"
                when (val body = getText(tierAClient, url)) {
                    is FetchResult.Ok -> BenchmarkParsers.parseBocValet(body.value, spec.seriesId, nowMs)
                    is FetchResult.Err -> body
                }
            }
            is SourceSpec.UsdaLmr -> {
                val url = "https://mpr.datamart.ams.usda.gov/services/v1.1/reports/${spec.reportId}?lastReports=250"
                when (val body = getText(tierAClient, url)) {
                    is FetchResult.Ok -> BenchmarkParsers.parseUsdaLmr(body.value, spec.field, nowMs)
                    is FetchResult.Err -> body
                }
            }
            is SourceSpec.FaoFood -> {
                val url = "https://www.fao.org/media/docs/worldfoodsituationlibraries/wfs-library/food_price_indices_data.csv"
                when (val body = getText(tierAClient, url)) {
                    is FetchResult.Ok -> BenchmarkParsers.parseFaoCsv(body.value, spec.column, nowMs)
                    is FetchResult.Err -> body
                }
            }
            is SourceSpec.UsTreasury -> {
                val (year, _, _) = BenchmarkMath.civilFromDays(BenchmarkMath.floorDiv(nowMs, BenchmarkMath.DAY_MS))
                val allPts = ArrayList<DataPoint>()
                for (y in (year - 10)..year) {
                    val url = "https://home.treasury.gov/resource-center/data-chart-center/interest-rates/pages/xml?data=daily_treasury_yield_curve&field_tdr_date_value=$y"
                    val body = getText(tierAClient, url)
                    if (body is FetchResult.Ok) {
                        val parsed = BenchmarkParsers.parseTreasuryXml(body.value, spec.field, nowMs)
                        if (parsed is FetchResult.Ok) allPts.addAll(parsed.value.points)
                    }
                }
                if (allPts.isEmpty()) FetchResult.Err(FetchError.Network("could not retrieve U.S. Treasury yield XML"))
                else FetchResult.Ok(SeriesHistory.fromUnsorted(allPts, nowMs))
            }
            is SourceSpec.DefiLlama -> when (spec.kind) {
                DefiLlamaKind.STABLECOIN_TOTAL -> when (val body = getText(tierAClient, "https://stablecoins.llama.fi/stablecoincharts/all")) {
                    is FetchResult.Ok -> BenchmarkParsers.parseDefiLlamaStablecoins(body.value, nowMs)
                    is FetchResult.Err -> body
                }
                DefiLlamaKind.DEFI_TVL -> when (val body = getText(tierAClient, "https://api.llama.fi/v2/historicalChainTvl")) {
                    is FetchResult.Ok -> BenchmarkParsers.parseDefiLlamaTvl(body.value, nowMs)
                    is FetchResult.Err -> body
                }
            }
            SourceSpec.AlternativeMeFng -> when (val body = getText(tierAClient, "https://api.alternative.me/fng/?limit=0")) {
                is FetchResult.Ok -> BenchmarkParsers.parseAlternativeFng(body.value, nowMs)
                is FetchResult.Err -> body
            }
            is SourceSpec.UnitedCompute -> when (val body = getText(tierAClient, "https://unitedcompute.ai/api/v1/index?history=daily")) {
                is FetchResult.Ok -> BenchmarkParsers.parseUnitedCompute(body.value, spec.gpu, nowMs)
                is FetchResult.Err -> body
            }
            // --- Tier B: strictly fail-closed with zero network traffic when unconfigured ---
            is SourceSpec.MemoryIndex -> {
                val key = keyStore.apiKey(OptionalProvider.MEMORY_INDEX)
                    ?: return FetchResult.Err(FetchError.KeyRequired(OptionalProvider.MEMORY_INDEX))
                val url = "https://memoryindex.io/api/v1/history/${BenchmarkParsers.percentEncode(spec.contract)}"
                fetchTierB(OptionalProvider.MEMORY_INDEX, url, key, authBearer = true) { body ->
                    BenchmarkParsers.parseMemoryIndex(body, spec.contract, nowMs)
                }
            }
            is SourceSpec.FredApi -> {
                val key = keyStore.apiKey(OptionalProvider.FRED)
                    ?: return FetchResult.Err(FetchError.KeyRequired(OptionalProvider.FRED))
                val url = "https://api.stlouisfed.org/fred/series/observations?series_id=${BenchmarkParsers.percentEncode(spec.seriesId)}&api_key=${BenchmarkParsers.percentEncode(key)}&file_type=json"
                fetchTierB(OptionalProvider.FRED, url, key, authBearer = false) { body ->
                    BenchmarkParsers.parseFredJson(body, nowMs)
                }
            }
            is SourceSpec.EiaV2 -> {
                val key = keyStore.apiKey(OptionalProvider.EIA)
                    ?: return FetchResult.Err(FetchError.KeyRequired(OptionalProvider.EIA))
                val url = "https://api.eia.gov/v2/${spec.route}/data/?api_key=${BenchmarkParsers.percentEncode(key)}&frequency=weekly&data[0]=value&facets[series][]=${BenchmarkParsers.percentEncode(spec.seriesId)}&sort[0][column]=period&sort[0][direction]=asc&length=1000"
                fetchTierB(OptionalProvider.EIA, url, key, authBearer = false) { body ->
                    BenchmarkParsers.parseEiaV2(body, nowMs)
                }
            }
            is SourceSpec.OrnnOcpi -> {
                val key = keyStore.apiKey(OptionalProvider.ORNN)
                    ?: return FetchResult.Err(FetchError.KeyRequired(OptionalProvider.ORNN))
                val url = "https://api.ornnai.com/api/gpu/${BenchmarkParsers.percentEncode(spec.gpu)}"
                fetchTierB(OptionalProvider.ORNN, url, key, authBearer = true) { body ->
                    BenchmarkParsers.parseOrnnOcpi(body, nowMs)
                }
            }
        }
    }

    private fun fetchTierB(
        provider: OptionalProvider,
        url: String,
        key: String,
        authBearer: Boolean,
        parse: (String) -> FetchResult<SeriesHistory>
    ): FetchResult<SeriesHistory> {
        val headers = if (authBearer) mapOf("Authorization" to "Bearer $key") else emptyMap()
        val req = buildRequest(url, headers)
        if (req.url.host != provider.host || !req.url.isHttps) {
            return FetchResult.Err(FetchError.Network("blocked host mismatch for ${provider.displayName}"))
        }
        val bodyRes = executeText(tierBClient, req)
        return when (bodyRes) {
            is FetchResult.Ok -> when (val parsed = parse(bodyRes.value)) {
                is FetchResult.Ok -> parsed
                is FetchResult.Err -> FetchResult.Err(BenchmarkKeyStore.redactError(parsed.error, key))
            }
            is FetchResult.Err -> FetchResult.Err(BenchmarkKeyStore.redactError(bodyRes.error, key))
        }
    }

    private fun fetchYahooSymbol(symbol: String, nowMs: Long): FetchResult<SeriesHistory> {
        val enc = BenchmarkParsers.percentEncode(symbol)
        val url = "https://query1.finance.yahoo.com/v8/finance/chart/$enc?range=max&interval=1d"
        return when (val body = getText(tierAClient, url)) {
            is FetchResult.Ok -> BenchmarkParsers.parseYahooChart(body.value, nowMs)
            is FetchResult.Err -> body
        }
    }

    private fun buildRequest(url: String, extraHeaders: Map<String, String> = emptyMap()): Request {
        val builder = Request.Builder()
            .url(url)
            .header("User-Agent", USER_AGENT)
        for ((k, v) in extraHeaders) builder.header(k, v)
        return builder.build()
    }

    private fun getText(client: OkHttpClient, url: String): FetchResult<String> =
        executeText(client, buildRequest(url))

    private fun postJson(client: OkHttpClient, url: String, json: String): FetchResult<String> {
        val req = Request.Builder()
            .url(url)
            .header("User-Agent", USER_AGENT)
            .post(json.toRequestBody(JSON_MEDIA))
            .build()
        return executeText(client, req)
    }

    private fun executeText(client: OkHttpClient, request: Request): FetchResult<String> {
        return try {
            client.newCall(request).execute().use { resp ->
                val code = resp.code
                if (code == 429) return FetchResult.Err(FetchError.RateLimited)
                if (code !in 200..299) return FetchResult.Err(FetchError.Status(code))
                val body = resp.body ?: return FetchResult.Err(FetchError.Parse("empty response body"))
                val declared = body.contentLength()
                if (declared > MAX_BODY_BYTES) {
                    return FetchResult.Err(FetchError.Network("body exceeds $MAX_BODY_BYTES bytes"))
                }
                val source = body.byteStream()
                val buf = ByteArrayOutputStream()
                val chunk = ByteArray(8192)
                var total = 0L
                while (true) {
                    val read = source.read(chunk)
                    if (read <= 0) break
                    total += read
                    if (total > MAX_BODY_BYTES) {
                        return FetchResult.Err(FetchError.Network("body exceeds $MAX_BODY_BYTES bytes"))
                    }
                    buf.write(chunk, 0, read)
                }
                FetchResult.Ok(buf.toString(Charsets.UTF_8.name()))
            }
        } catch (e: IOException) {
            FetchResult.Err(FetchError.Network(e.message ?: "network error"))
        }
    }

    companion object {
        private const val MAX_BODY_BYTES = 10L * 1024L * 1024L
        private const val USER_AGENT = "Mozilla/5.0 (Linux; Android) LocalCharts/2.2"
        private val JSON_MEDIA = "application/json; charset=utf-8".toMediaType()
    }
}

/** UI filter/sort/selection state retained across rotation for one Benchmarks or Commodities surface. */
internal class BenchmarksUiState(commoditiesDefault: Boolean = false) {
    var section: SectionTab = if (commoditiesDefault) SectionTab.COMMODITIES else SectionTab.BENCHMARKS
    var mode: ViewMode = ViewMode.SPLIT
    var industry: Industry? = null
    var category: String? = null
    var commodityGroup: CommodityGroup? = null
    var search: String = ""
    var sortCol: SortColumn = SortColumn.Name
    var sortAsc: Boolean = true
    var selectedId: String = "comm_wti"
    var graphHorizon: Horizon = Horizon.Y5
    val overlays: MutableList<String> = mutableListOf()

    fun toggleOverlay(id: String) {
        if (id == selectedId) return
        if (!overlays.remove(id) && overlays.size < MAX_OVERLAYS) {
            overlays.add(id)
        }
    }

    fun filteredRows(snapshot: BenchmarksSnapshot, commoditiesOnly: Boolean): List<SeriesRow> {
        val effectiveSection = if (commoditiesOnly) SectionTab.COMMODITIES else section
        val query = search.trim().lowercase(Locale.ROOT)
        val filtered = snapshot.rows.filter { row ->
            if (snapshot.prefs.isSeriesHidden(row.series)) return@filter false
            when (effectiveSection) {
                SectionTab.BENCHMARKS -> {
                    val ind = industry
                    if (ind != null && row.series.industry != ind) return@filter false
                    val cat = category
                    if (cat != null && row.series.category != cat) return@filter false
                }
                SectionTab.COMMODITIES -> {
                    val group = row.series.commodityGroup ?: return@filter false
                    val cg = commodityGroup
                    if (cg != null && group != cg) return@filter false
                }
            }
            if (query.isNotEmpty()) {
                val hay = "${row.series.name} ${row.series.shortCode} ${row.series.category} ${row.series.source.sourceName} ${row.series.whyWatched}"
                    .lowercase(Locale.ROOT)
                if (query !in hay) return@filter false
            }
            true
        }
        return sortRows(filtered, sortCol, sortAsc)
    }

    fun activeFetchIds(snapshot: BenchmarksSnapshot, commoditiesOnly: Boolean): List<String> {
        val out = LinkedHashSet<String>()
        if (BenchmarkCatalog.seriesById(selectedId) != null) out.add(selectedId)
        for (ov in overlays) {
            if (BenchmarkCatalog.seriesById(ov) != null) out.add(ov)
        }
        for (row in filteredRows(snapshot, commoditiesOnly).take(28)) {
            out.add(row.series.id)
        }
        return out.toList()
    }

    companion object {
        const val MAX_OVERLAYS = 3

        fun firstVisibleOrDefault(prefs: BenchmarkPrefs, commodities: Boolean): String =
            BenchmarkCatalog.CATALOG.firstOrNull {
                (!commodities || it.isCommodity) && !prefs.isSeriesHidden(it)
            }?.id ?: "comm_wti"

        fun sortRows(rows: List<SeriesRow>, col: SortColumn, asc: Boolean): List<SeriesRow> = when (col) {
            SortColumn.Name -> if (asc) rows else rows.sortedByDescending { it.series.name }
            SortColumn.Last -> rows.sortedWith { a, b -> cmpOptDouble(a.latest, b.latest, asc) }
            is SortColumn.HorizonCol -> rows.sortedWith { a, b ->
                cmpOptDouble(a.evolution.get(col.horizon), b.evolution.get(col.horizon), asc)
            }
            SortColumn.Updated -> rows.sortedWith { a, b -> cmpOptLong(a.updatedDay, b.updatedDay, asc) }
        }

        private fun cmpOptDouble(a: Double?, b: Double?, asc: Boolean): Int = when {
            a != null && b != null -> if (asc) a.compareTo(b) else b.compareTo(a)
            a != null -> -1
            b != null -> 1
            else -> 0
        }

        private fun cmpOptLong(a: Long?, b: Long?, asc: Boolean): Int = when {
            a != null && b != null -> if (asc) a.compareTo(b) else b.compareTo(a)
            a != null -> -1
            b != null -> 1
            else -> 0
        }
    }
}

/**
 * Retained across rotation inside `MainActivity.Workspace`. Coordinates disk cache, encrypted
 * local BYO keys, hide/show preferences, and bounded background fetches.
 */
internal class BenchmarkSession internal constructor(
    val prefsStore: BenchmarkPrefsStore,
    val keyStore: BenchmarkKeyStore,
    val cache: BenchmarkCache,
    val client: BenchmarkClient,
    private val postToMain: (() -> Unit) -> Unit
) {
    constructor(app: Application, httpClient: OkHttpClient) : this(
        app = app,
        httpClient = httpClient,
        sharedKeyStore = BenchmarkKeyStore(app)
    )

    private constructor(
        app: Application,
        httpClient: OkHttpClient,
        sharedKeyStore: BenchmarkKeyStore
    ) : this(
        prefsStore = BenchmarkPrefsStore(app),
        keyStore = sharedKeyStore,
        cache = BenchmarkCache(File(app.cacheDir, "benchmarks/history-v1.json")),
        client = BenchmarkClient(httpClient, sharedKeyStore),
        postToMain = { block -> Handler(Looper.getMainLooper()).post(block) }
    )

    val mainUi = BenchmarksUiState(commoditiesDefault = false)
    val screenerCommoditiesUi = BenchmarksUiState(commoditiesDefault = true)

    private val worker = Executors.newFixedThreadPool(3)
    private val closed = AtomicBoolean(false)
    private val lock = Any()
    /** Serializes Tier B key save/purge against disk cache writes so a removed key can never resurrect cached data. */
    private val keyCacheLock = Any()

    private val histories = LinkedHashMap<String, SeriesHistory>()
    private val states = LinkedHashMap<String, RowState>()
    private val providerGenerations = EnumMap<OptionalProvider, Long>(OptionalProvider::class.java)
    private val inFlight = ConcurrentHashMap.newKeySet<String>()
    private val listeners = LinkedHashSet<() -> Unit>()
    private val pendingCacheIds = LinkedHashSet<String>()
    private var prefs: BenchmarkPrefs = prefsStore.load()
    private var keyStatus: KeyStatus = keyStore.status()
    private var cacheLoadStarted = false
    private var cacheReady = false
    private var notifyScheduled = false

    init {
        for (p in OptionalProvider.entries) providerGenerations[p] = 0L
        initRowStatesLocked()
    }

    private fun initRowStatesLocked() {
        for (s in BenchmarkCatalog.CATALOG) {
            val prov = s.source.optionalProvider
            states[s.id] = if (prov != null && !keyStatus.isConfigured(prov)) {
                RowState.KeyRequired(prov)
            } else {
                RowState.Idle
            }
        }
    }

    private fun submit(task: () -> Unit): Boolean {
        if (closed.get()) return false
        return try {
            worker.execute {
                if (!closed.get()) task()
            }
            true
        } catch (_: RejectedExecutionException) {
            false
        }
    }

    fun watch(listener: () -> Unit) {
        synchronized(lock) { listeners.add(listener) }
        ensureCacheLoaded()
    }

    fun unwatch(listener: () -> Unit) {
        synchronized(lock) { listeners.remove(listener) }
    }

    private fun ensureCacheLoaded() {
        val shouldLoad = synchronized(lock) {
            if (cacheLoadStarted) false else {
                cacheLoadStarted = true
                true
            }
        }
        if (!shouldLoad) return
        val submitted = submit {
            val cached = synchronized(keyCacheLock) { cache.load() }
            val status = keyStore.status()
            val drained: List<String>
            synchronized(lock) {
                keyStatus = status
                for (s in BenchmarkCatalog.CATALOG) {
                    val prov = s.source.optionalProvider
                    if (prov != null && !status.isConfigured(prov)) {
                        histories.remove(s.id)
                        states[s.id] = RowState.KeyRequired(prov)
                        continue
                    }
                    val h = cached[s.id]
                    if (h != null && histories[s.id] == null) {
                        histories[s.id] = h
                        if (states[s.id] !is RowState.Loading) states[s.id] = RowState.Ready
                    }
                }
                cacheReady = true
                drained = pendingCacheIds.toList()
                pendingCacheIds.clear()
            }
            scheduleNotify()
            if (drained.isNotEmpty()) {
                requestSeries(drained, force = false)
            }
        }
        if (!submitted) {
            synchronized(lock) { cacheLoadStarted = false }
        }
    }

    fun snapshot(): BenchmarksSnapshot = synchronized(lock) {
        val rows = BenchmarkCatalog.CATALOG.map { s ->
            val state = states[s.id] ?: RowState.Idle
            val hist = histories[s.id]
            if (hist != null && state !is RowState.KeyRequired) {
                SeriesRow.fromHistory(s, hist, state, fromCache = false)
            } else {
                SeriesRow.empty(s, state)
            }
        }
        val loading = states.values.count { it is RowState.Loading }
        BenchmarksSnapshot(
            rows = rows,
            histories = LinkedHashMap(histories),
            prefs = prefs,
            keys = keyStatus,
            loadingCount = loading
        )
    }

    fun updatePrefs(transform: (BenchmarkPrefs) -> BenchmarkPrefs) {
        if (closed.get()) return
        val updated = synchronized(lock) {
            val next = transform(prefs)
            if (next == prefs) return
            prefs = next
            next
        }
        submit { prefsStore.save(updated) }
        scheduleNotify()
    }

    /**
     * Saves or removes a local Tier B optional API key.
     * On removal, bumps the provider's generation token under lock and atomically purges all
     * histories for that provider from memory and disk cache so no in-flight fetch can resurrect them.
     */
    fun saveOptionalKey(
        provider: OptionalProvider,
        raw: String,
        onComplete: (configured: Boolean, error: String?) -> Unit
    ) {
        if (closed.get()) return
        submit {
            try {
                val affected = BenchmarkCatalog.seriesForProvider(provider)
                val affectedIds = affected.map { it.id }.toSet()
                val configured: Boolean
                synchronized(keyCacheLock) {
                    configured = keyStore.save(provider, raw)
                    if (!configured) {
                        cache.purgeIds(affectedIds)
                    }
                    val newStatus = keyStore.status()
                    synchronized(lock) {
                        providerGenerations[provider] = (providerGenerations[provider] ?: 0L) + 1L
                        keyStatus = newStatus
                        for (s in affected) {
                            if (!configured) {
                                histories.remove(s.id)
                                states[s.id] = RowState.KeyRequired(provider)
                            } else {
                                states[s.id] = RowState.Idle
                            }
                        }
                    }
                }
                if (!configured) {
                    // Mutate UI overlay lists strictly on the main thread.
                    postToMain {
                        mainUi.overlays.removeAll(affectedIds)
                        screenerCommoditiesUi.overlays.removeAll(affectedIds)
                        scheduleNotify()
                        onComplete(false, null)
                    }
                } else {
                    scheduleNotify()
                    requestSeries(affected.map { it.id }, force = true)
                    postToMain { onComplete(true, null) }
                }
            } catch (e: IOException) {
                val safeMsg = BenchmarkKeyStore.redactSecretText(e.message ?: "keystore error", raw.trim())
                postToMain { onComplete(keyStore.isConfigured(provider), safeMsg) }
            }
        }
    }

    fun requestSeries(ids: List<String>, force: Boolean = false) {
        if (closed.get() || ids.isEmpty()) return
        ensureCacheLoaded()
        val now = System.currentTimeMillis()
        val toFetch = ArrayList<Pair<BenchmarkSeries, Long>>()
        synchronized(lock) {
            if (!force && !cacheReady) {
                pendingCacheIds.addAll(ids)
                return
            }
            for (id in ids) {
                val series = BenchmarkCatalog.seriesById(id) ?: continue
                val prov = series.source.optionalProvider
                if (prov != null && !keyStatus.isConfigured(prov)) {
                    states[id] = RowState.KeyRequired(prov)
                    continue
                }
                val existing = histories[id]
                if (!force && existing != null && BenchmarkCache.isFresh(existing, series.cadence, now)) {
                    if (states[id] !is RowState.Ready) states[id] = RowState.Ready
                    continue
                }
                if (inFlight.add(id)) {
                    states[id] = RowState.Loading
                    val gen = prov?.let { providerGenerations[it] ?: 0L } ?: 0L
                    toFetch.add(series to gen)
                }
            }
        }
        if (toFetch.isEmpty()) return
        scheduleNotify()
        for ((series, reqGen) in toFetch) {
            val submitted = submit {
                val fetchedAt = System.currentTimeMillis()
                val res = client.fetchSeries(series, fetchedAt)
                inFlight.remove(series.id)
                val prov = series.source.optionalProvider
                when (res) {
                    is FetchResult.Ok -> {
                        synchronized(keyCacheLock) {
                            val stillValid = synchronized(lock) {
                                prov == null || (providerGenerations[prov] == reqGen && keyStatus.isConfigured(prov))
                            }
                            if (stillValid) {
                                synchronized(lock) {
                                    histories[series.id] = res.value
                                    states[series.id] = RowState.Ready
                                }
                                cache.saveMerging(mapOf(series.id to res.value))
                            }
                        }
                    }
                    is FetchResult.Err -> {
                        synchronized(lock) {
                            if (prov == null || (providerGenerations[prov] == reqGen && keyStatus.isConfigured(prov))) {
                                states[series.id] = when (val err = res.error) {
                                    is FetchError.KeyRequired -> RowState.KeyRequired(err.provider)
                                    else -> RowState.Error(err.describe())
                                }
                            } else if (!keyStatus.isConfigured(prov)) {
                                states[series.id] = RowState.KeyRequired(prov)
                            }
                        }
                    }
                }
                scheduleNotify()
            }
            if (!submitted) {
                inFlight.remove(series.id)
            }
        }
    }

    private fun scheduleNotify() {
        if (closed.get()) return
        val shouldPost = synchronized(lock) {
            if (notifyScheduled) false else {
                notifyScheduled = true
                true
            }
        }
        if (!shouldPost) return
        postToMain {
            val currentListeners = synchronized(lock) {
                notifyScheduled = false
                listeners.toList()
            }
            for (l in currentListeners) l()
        }
    }

    fun close() {
        if (closed.compareAndSet(false, true)) {
            worker.shutdownNow()
        }
    }
}
