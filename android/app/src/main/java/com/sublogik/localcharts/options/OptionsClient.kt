package com.sublogik.localcharts.options

import okhttp3.Call
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.ResponseBody
import org.json.JSONObject
import java.io.IOException
import java.util.Collections
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.abs

/** Bounded LRU cache keeping at most [maxExpiries] loaded expirations in memory. */
class OptionsChainCache(private val maxExpiries: Int = 12) {
    private val map = object : LinkedHashMap<Pair<String, Long>, OptionChainData>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Pair<String, Long>, OptionChainData>?): Boolean =
            size > maxExpiries
    }

    @Synchronized
    fun get(underlying: String, expiryDay: Long): OptionChainData? =
        map[underlying.uppercase(Locale.US) to expiryDay]

    @Synchronized
    fun put(chain: OptionChainData) {
        map[chain.underlying.uppercase(Locale.US) to chain.expiryDay] = chain
    }

    @Synchronized
    fun snapshotFor(underlying: String): Map<Long, OptionChainData> {
        val key = underlying.uppercase(Locale.US)
        return map.values.filter { it.underlying.equals(key, ignoreCase = true) }
            .associateBy { it.expiryDay }
    }

    @Synchronized
    fun size(): Int = map.size

    @Synchronized
    fun clear() = map.clear()
}

/** Result of fetching a keyless Yahoo option chain. */
sealed class OptionsFetchResult {
    data class Success(val chain: OptionChainData) : OptionsFetchResult()
    data class Unsupported(val symbol: String, val reason: UnsupportedReason) : OptionsFetchResult()
    data class Failure(val kind: ErrorKind) : OptionsFetchResult()
}

enum class UnsupportedReason {
    CRYPTO,
    FOREX,
    FUTURES,
    NON_US_OR_INDEX,
    NO_OPTIONS_LISTED
}

enum class ErrorKind {
    NETWORK,
    RATE_LIMITED,
    INVALID_SYMBOL,
    PROVIDER
}

/**
 * Pure JSON parser & symbol classifier for keyless Yahoo Finance v7/v8 option chains.
 * Separated from OkHttp so JVM unit tests verify every field and error path deterministically.
 */
object OptionsJsonParser {
    private const val DAY_SECONDS = 86_400L

    private val US_EXCHANGES = setOf(
        "NMS", "NGM", "NCM", "NAS", "NYQ", "NYSE", "ASE", "PCX", "BTS"
    )
    private val SYMBOL_REGEX = Regex("[A-Z0-9^][A-Z0-9.^_=\\-]{0,31}")
    private val CRYPTO_REGEX = Regex(
        """.*(?:-(?:USD|USDT|EUR|GBP|BTC|ETH)|(?:USDT|USDC|BUSD|FDUSD))$"""
    )
    private val FUTURES_REGEX = Regex(""".+(?:=F|\.(?:CME|CBT|CMX|NYB|NYM))$""")

    /** Pre-flight classification for obviously non-optionable markets (crypto/forex/futures). */
    fun preflightUnsupported(rawSymbol: String): UnsupportedReason? {
        val s = rawSymbol.trim().uppercase(Locale.US)
        if (s.startsWith("BINANCE:")) return UnsupportedReason.CRYPTO
        val clean = s.substringAfter(':')
        return when {
            clean.endsWith("=X") -> UnsupportedReason.FOREX
            FUTURES_REGEX.matches(clean) -> UnsupportedReason.FUTURES
            CRYPTO_REGEX.matches(clean) && clean.length >= 6 -> UnsupportedReason.CRYPTO
            clean.startsWith("^") -> UnsupportedReason.NON_US_OR_INDEX
            else -> null
        }
    }

    fun isValidTicker(rawSymbol: String): Boolean {
        val s = rawSymbol.trim().uppercase(Locale.US)
        return s.isNotEmpty() &&
            SYMBOL_REGEX.matches(s) &&
            s.any { it.isLetterOrDigit() } &&
            !s.contains("..") &&
            !s.contains('/')
    }

    fun isUsEquityOrEtf(exchange: String?, quoteType: String?, currency: String?): Boolean {
        val kindOk = quoteType == "EQUITY" || quoteType == "ETF"
        val exOk = exchange != null && exchange in US_EXCHANGES
        return kindOk && exOk && currency == "USD"
    }

    /** Parses a Yahoo Finance `/v7/finance/options/{symbol}` JSON response body. */
    fun parse(body: String, requestedSymbol: String, fetchedAtMs: Long): OptionsFetchResult {
        val root = try {
            JSONObject(body)
        } catch (_: Exception) {
            return OptionsFetchResult.Failure(ErrorKind.PROVIDER)
        }
        val optionChain = root.optJSONObject("optionChain")
            ?: return OptionsFetchResult.Failure(ErrorKind.PROVIDER)

        val apiError = optionChain.optJSONObject("error")
        if (apiError != null) {
            val code = apiError.optString("code")
            return when (code) {
                "Not Found" -> OptionsFetchResult.Unsupported(requestedSymbol, UnsupportedReason.NO_OPTIONS_LISTED)
                "Too Many Requests" -> OptionsFetchResult.Failure(ErrorKind.RATE_LIMITED)
                else -> OptionsFetchResult.Failure(ErrorKind.PROVIDER)
            }
        }

        val results = optionChain.optJSONArray("result")
            ?: return OptionsFetchResult.Failure(ErrorKind.PROVIDER)
        if (results.length() == 0) {
            return OptionsFetchResult.Unsupported(requestedSymbol, UnsupportedReason.NO_OPTIONS_LISTED)
        }
        val first = results.optJSONObject(0)
            ?: return OptionsFetchResult.Unsupported(requestedSymbol, UnsupportedReason.NO_OPTIONS_LISTED)

        val quote = first.optJSONObject("quote")
        val exchange = quote?.optString("exchange")?.takeIf { it.isNotBlank() }
        val quoteType = quote?.optString("quoteType")?.takeIf { it.isNotBlank() }
        val currency = quote?.optString("currency")?.takeIf { it.isNotBlank() }

        when (quoteType) {
            "CRYPTOCURRENCY" -> return OptionsFetchResult.Unsupported(requestedSymbol, UnsupportedReason.CRYPTO)
            "CURRENCY" -> return OptionsFetchResult.Unsupported(requestedSymbol, UnsupportedReason.FOREX)
            "FUTURE" -> return OptionsFetchResult.Unsupported(requestedSymbol, UnsupportedReason.FUTURES)
        }

        if (quote != null && !isUsEquityOrEtf(exchange, quoteType, currency)) {
            return OptionsFetchResult.Unsupported(requestedSymbol, UnsupportedReason.NON_US_OR_INDEX)
        }

        val underlying = (first.optString("underlyingSymbol").takeIf { it.isNotBlank() }
            ?: quote?.optString("symbol")?.takeIf { it.isNotBlank() }
            ?: requestedSymbol).uppercase(Locale.US)

        val expiriesArray = first.optJSONArray("expirationDates")
        val expiries = buildList {
            if (expiriesArray != null) {
                for (i in 0 until expiriesArray.length()) {
                    if (!expiriesArray.isNull(i)) {
                        val sec = expiriesArray.optLong(i, Long.MIN_VALUE)
                        if (sec != Long.MIN_VALUE && sec > 0L) {
                            add(Math.floorDiv(sec, DAY_SECONDS))
                        }
                    }
                }
            }
        }.distinct().sorted()

        if (expiries.isEmpty()) {
            return OptionsFetchResult.Unsupported(underlying, UnsupportedReason.NO_OPTIONS_LISTED)
        }

        val spot = quote?.optDouble("regularMarketPrice")?.takeIf { it.isFinite() && it > 0.0 }
            ?: quote?.optDouble("regularMarketPreviousClose")?.takeIf { it.isFinite() && it > 0.0 }
        val changePct = quote?.optDouble("regularMarketChangePercent")?.takeIf { it.isFinite() }

        val optionsArray = first.optJSONArray("options")
        val listed = optionsArray?.optJSONObject(0)
        val expiryDay = listed?.optLong("expirationDate", Long.MIN_VALUE)
            ?.takeIf { it != Long.MIN_VALUE && it > 0L }
            ?.let { Math.floorDiv(it, DAY_SECONDS) }
            ?: expiries.first()

        val calls = parseSide(listed?.optJSONArray("calls"), underlying, expiryDay, OptionRight.CALL)
        val puts = parseSide(listed?.optJSONArray("puts"), underlying, expiryDay, OptionRight.PUT)

        val rowsByStrike = linkedMapOf<Long, Pair<OptionContractQuote?, OptionContractQuote?>>()
        fun strikeKey(k: Double): Long = Math.round(k * 1_000.0)

        for (c in calls) {
            val key = strikeKey(c.strike)
            val prev = rowsByStrike[key]
            rowsByStrike[key] = c to prev?.second
        }
        for (p in puts) {
            val key = strikeKey(p.strike)
            val prev = rowsByStrike[key]
            rowsByStrike[key] = prev?.first to p
        }

        val rows = rowsByStrike.entries
            .sortedBy { it.key }
            .map { (_, pair) ->
                val strike = pair.first?.strike ?: pair.second!!.strike
                ChainRow(strike = strike, call = pair.first, put = pair.second)
            }

        return OptionsFetchResult.Success(
            OptionChainData(
                underlying = underlying,
                currency = currency ?: "USD",
                exchange = exchange.orEmpty(),
                spot = spot,
                changePct = changePct,
                expiries = expiries,
                expiryDay = expiryDay,
                rows = rows,
                fetchedAtMs = fetchedAtMs
            )
        )
    }

    private fun parseSide(
        array: org.json.JSONArray?,
        underlying: String,
        fallbackExpiry: Long,
        expectedRight: OptionRight
    ): List<OptionContractQuote> {
        if (array == null) return emptyList()
        val list = ArrayList<OptionContractQuote>(array.length())
        for (i in 0 until array.length()) {
            val obj = array.optJSONObject(i) ?: continue
            val symbol = obj.optString("contractSymbol").takeIf { it.isNotBlank() } ?: continue
            val occ = OccParser.parse(symbol) ?: continue
            if (occ.right != expectedRight) continue

            fun posPrice(key: String): Double? {
                if (obj.isNull(key)) return null
                val v = obj.optDouble(key, Double.NaN)
                return if (v.isFinite() && v > 0.0) v else null
            }
            fun nonNegCount(key: String): Long? {
                if (obj.isNull(key)) return null
                val raw = obj.opt(key) as? Number ?: return null
                val v = raw.toLong()
                return if (v >= 0L) v else null
            }

            val bid = posPrice("bid")
            val ask = posPrice("ask")
            val last = posPrice("lastPrice")
            // Yahoo writes a residual IV (~3.1%) when both bid and ask are 0/missing.
            val iv = posPrice("impliedVolatility")?.takeIf { bid != null || ask != null }
            val changePct = if (obj.isNull("percentChange")) null else {
                obj.optDouble("percentChange", Double.NaN).takeIf { it.isFinite() }
            }

            list.add(
                OptionContractQuote(
                    symbol = symbol.uppercase(Locale.US),
                    underlying = underlying,
                    expiryDay = if (abs(occ.expiryDay - fallbackExpiry) <= 3L) fallbackExpiry else occ.expiryDay,
                    right = occ.right,
                    strike = occ.strike,
                    last = last,
                    bid = bid,
                    ask = ask,
                    changePct = changePct,
                    volume = nonNegCount("volume"),
                    openInterest = nonNegCount("openInterest"),
                    impliedVolatility = iv,
                    inTheMoney = obj.optBoolean("inTheMoney", false)
                )
            )
        }
        list.sortBy { it.strike }
        return list
    }

    /** Builds the Yahoo v7 options endpoint URL. */
    fun buildOptionsUrl(symbol: String, expiryDay: Long?, crumb: String?, host: String = YAHOO_HOST_1): HttpUrl {
        val builder = "https://$host/v7/finance/options/".toHttpUrl().newBuilder()
            .addPathSegment(symbol.trim().uppercase(Locale.US))
        if (expiryDay != null) {
            builder.addQueryParameter("date", (expiryDay * DAY_SECONDS).toString())
        }
        if (!crumb.isNullOrBlank()) {
            builder.addQueryParameter("crumb", crumb)
        }
        return builder.build()
    }

    /** Extracts `Cookie` header pairs from raw `Set-Cookie` headers. */
    fun cookieHeader(setCookies: List<String>): String? {
        val pairs = setCookies.mapNotNull { raw ->
            raw.substringBefore(';').trim().takeIf { '=' in it }
        }
        return if (pairs.isNotEmpty()) pairs.joinToString("; ") else null
    }

    /** Validates a Yahoo crumb string (not empty, no whitespace/HTML/JSON/error words). */
    fun isValidCrumb(text: String): Boolean {
        val t = text.trim()
        if (t.isEmpty() || t.length > 128) return false
        if (t.any { it.isWhitespace() || it.isISOControl() }) return false
        if ('<' in t || '>' in t || t.startsWith('{') || t.startsWith('[')) return false
        val lower = t.lowercase(Locale.US)
        return NOT_A_CRUMB.none { lower.contains(it) }
    }

    fun refusesCrumb(body: String): Boolean {
        if (body.length > 200) return false
        val lower = body.lowercase(Locale.US)
        return lower.contains("invalid crumb") ||
            lower.contains("invalid credentials") ||
            lower.contains("unauthorized")
    }

    /**
     * Reads an HTTP response body bounded strictly to [maxBytes] using Okio lookahead
     * (`source.request(maxBytes + 1L)`), returning `null` if missing or oversized so hostile
     * payloads cannot OOM the app.
     */
    internal fun readBoundedBody(body: ResponseBody?, maxBytes: Long): String? {
        if (body == null || maxBytes <= 0L) return null
        val source = body.source()
        if (source.request(maxBytes + 1L)) return null
        return source.readUtf8()
    }

    const val YAHOO_HOST_1 = "query1.finance.yahoo.com"
    const val YAHOO_HOST_2 = "query2.finance.yahoo.com"
    const val MAX_CHAIN_BYTES = 8L * 1024L * 1024L
    const val MAX_CRUMB_BYTES = 4L * 1024L

    private val NOT_A_CRUMB = listOf(
        "too many requests",
        "unauthorized",
        "forbidden",
        "invalid crumb",
        "invalid credentials",
        "rate limit",
        "not found",
        "error"
    )
}

/**
 * Keyless Yahoo Finance Option Chain network client with:
 * - Cookie + crumb session handshake matching desktop `yahoo/auth.rs`
 * - Request cancellation on underlying/expiry switch
 * - Bounded 12-expiry LRU memory cache
 * - Strictly read-only HTTP GET requests (zero order submission)
 */
internal class OptionsClient(
    private val http: OkHttpClient,
    val cache: OptionsChainCache = OptionsChainCache(12)
) {
    private data class YahooSession(val cookie: String, val crumb: String)

    private sealed class SessionOutcome {
        data class Ready(val session: YahooSession) : SessionOutcome()
        data class Error(val kind: ErrorKind) : SessionOutcome()
        data object Cancelled : SessionOutcome()
    }

    private sealed class HandshakeOutcome {
        data class Ready(val session: YahooSession) : HandshakeOutcome()
        data object RateLimited : HandshakeOutcome()
        data object Failed : HandshakeOutcome()
        data object Cancelled : HandshakeOutcome()
    }

    private val executor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "options-chain-fetch").apply { isDaemon = true }
    }
    private val seq = AtomicLong(0L)
    private val sessionLock = Any()
    private var session: YahooSession? = null
    private var handshakeBarredUntilMs: Long = 0L
    private var handshakeBarredError: ErrorKind = ErrorKind.PROVIDER
    @Volatile
    private var prefetchBarredUntilMs: Long = 0L

    private val inFlightCalls: MutableSet<Call> = Collections.newSetFromMap(ConcurrentHashMap())

    private fun isCancelled(expectedSeq: Long): Boolean = seq.get() != expectedSeq

    /** Cancels all in-flight calls (primary, handshake, and auxiliary) immediately. */
    fun cancelPending() {
        seq.incrementAndGet()
        val snapshot = inFlightCalls.toList()
        inFlightCalls.clear()
        for (call in snapshot) {
            call.cancel()
        }
    }

    /**
     * Fetches the option chain for [symbol] and optional [expiryDay].
     * Cancels any previous in-flight requests immediately so stale responses are never delivered.
     */
    fun fetch(
        symbol: String,
        expiryDay: Long?,
        forceRefresh: Boolean = false,
        onResult: (OptionsFetchResult) -> Unit
    ) {
        val cleaned = symbol.trim().uppercase(Locale.US)
        cancelPending()
        val mySeq = seq.get()

        OptionsJsonParser.preflightUnsupported(cleaned)?.let { reason ->
            onResult(OptionsFetchResult.Unsupported(cleaned, reason))
            return
        }
        if (!OptionsJsonParser.isValidTicker(cleaned)) {
            onResult(OptionsFetchResult.Failure(ErrorKind.INVALID_SYMBOL))
            return
        }

        if (!forceRefresh && expiryDay != null) {
            cache.get(cleaned, expiryDay)?.let { cached ->
                onResult(OptionsFetchResult.Success(cached))
                return
            }
        }

        executor.execute {
            if (isCancelled(mySeq)) return@execute
            val result = fetchBlocking(cleaned, expiryDay, mySeq)
            if (result != null && !isCancelled(mySeq)) {
                onResult(result)
            }
        }
    }

    /**
     * Fetches a secondary expiry chain (for Calendar spread preset) without cancelling
     * the primary chain, while remaining bound to the current [seq] generation so switching
     * underlying/expiry or pausing cancels it cleanly.
     */
    fun fetchAuxiliary(
        symbol: String,
        expiryDay: Long,
        onResult: (OptionsFetchResult) -> Unit
    ) {
        val cleaned = symbol.trim().uppercase(Locale.US)
        val mySeq = seq.get()
        cache.get(cleaned, expiryDay)?.let { cached ->
            if (!isCancelled(mySeq)) onResult(OptionsFetchResult.Success(cached))
            return
        }
        executor.execute {
            if (isCancelled(mySeq)) return@execute
            cache.get(cleaned, expiryDay)?.let { cached ->
                if (!isCancelled(mySeq)) onResult(OptionsFetchResult.Success(cached))
                return@execute
            }
            val result = fetchBlocking(cleaned, expiryDay, mySeq)
            if (result != null && !isCancelled(mySeq)) {
                onResult(result)
            }
        }
    }

    /**
     * Politely prefetches the next 1–2 nearest uncached expiries for [chain] into the
     * 12-expiry LRU [cache] in the background, bound to the current [seq] generation so
     * switching underlying/expiry, pausing, or closing cancels it immediately.
     */
    fun prefetchAdjacent(
        chain: OptionChainData,
        maxCount: Int = DEFAULT_PREFETCH_COUNT,
        onPrefetched: ((Long) -> Unit)? = null
    ) {
        if (maxCount <= 0 || chain.expiries.size <= 1) return
        if (System.currentTimeMillis() < prefetchBarredUntilMs) return
        val cleaned = chain.underlying.trim().uppercase(Locale.US)
        val idx = chain.expiries.indexOf(chain.expiryDay)
        if (idx < 0) return

        val targets = ArrayList<Long>(maxCount)
        for (i in (idx + 1) until chain.expiries.size) {
            if (targets.size >= maxCount) break
            val nextDay = chain.expiries[i]
            if (cache.get(cleaned, nextDay) == null) targets.add(nextDay)
        }
        for (i in (idx - 1) downTo 0) {
            if (targets.size >= maxCount) break
            val prevDay = chain.expiries[i]
            if (cache.get(cleaned, prevDay) == null) targets.add(prevDay)
        }
        if (targets.isEmpty()) return

        val mySeq = seq.get()
        executor.execute {
            for (expiryDay in targets) {
                if (isCancelled(mySeq)) return@execute
                if (System.currentTimeMillis() < prefetchBarredUntilMs) return@execute
                if (cache.get(cleaned, expiryDay) != null) continue
                val res = fetchBlocking(cleaned, expiryDay, mySeq) ?: return@execute
                when (res) {
                    is OptionsFetchResult.Success -> onPrefetched?.invoke(expiryDay)
                    is OptionsFetchResult.Failure -> {
                        if (res.kind == ErrorKind.RATE_LIMITED) {
                            prefetchBarredUntilMs = System.currentTimeMillis() + PREFETCH_RATE_LIMIT_PAUSE_MS
                            return@execute
                        }
                    }
                    is OptionsFetchResult.Unsupported -> return@execute
                }
            }
        }
    }

    fun close() {
        cancelPending()
        executor.shutdownNow()
    }

    private fun fetchBlocking(
        symbol: String,
        expiryDay: Long?,
        mySeq: Long
    ): OptionsFetchResult? {
        if (isCancelled(mySeq)) return null
        val nowMs = System.currentTimeMillis()
        var current = when (val s = getOrRefreshSession(rejected = null, mySeq = mySeq)) {
            is SessionOutcome.Ready -> s.session
            is SessionOutcome.Error -> return OptionsFetchResult.Failure(s.kind)
            SessionOutcome.Cancelled -> return null
        }

        var attempt = executeChainRequest(symbol, expiryDay, current, mySeq)
        if (attempt.cancelled || isCancelled(mySeq)) return null

        if (attempt.wantsSession) {
            current = when (val s = getOrRefreshSession(rejected = current, mySeq = mySeq)) {
                is SessionOutcome.Ready -> s.session
                is SessionOutcome.Error -> return OptionsFetchResult.Failure(s.kind)
                SessionOutcome.Cancelled -> return null
            }
            attempt = executeChainRequest(symbol, expiryDay, current, mySeq)
            if (attempt.cancelled || isCancelled(mySeq)) return null
            if (attempt.wantsSession) {
                forgetSession(current)
                return OptionsFetchResult.Failure(ErrorKind.PROVIDER)
            }
        }

        if (attempt.status == 429) {
            return OptionsFetchResult.Failure(ErrorKind.RATE_LIMITED)
        }
        if (attempt.status == 404) {
            return OptionsFetchResult.Unsupported(symbol, UnsupportedReason.NO_OPTIONS_LISTED)
        }
        val body = attempt.body ?: return OptionsFetchResult.Failure(attempt.error ?: ErrorKind.NETWORK)
        if (attempt.status !in 200..299) {
            return OptionsFetchResult.Failure(ErrorKind.PROVIDER)
        }

        val parsed = OptionsJsonParser.parse(body, symbol, nowMs)
        if (parsed is OptionsFetchResult.Success) {
            cache.put(parsed.chain)
        }
        return parsed
    }

    private data class RawAttempt(
        val status: Int = 0,
        val body: String? = null,
        val wantsSession: Boolean = false,
        val cancelled: Boolean = false,
        val error: ErrorKind? = null
    )

    private fun executeChainRequest(
        symbol: String,
        expiryDay: Long?,
        sess: YahooSession,
        mySeq: Long
    ): RawAttempt {
        val hosts = listOf(OptionsJsonParser.YAHOO_HOST_1, OptionsJsonParser.YAHOO_HOST_2)
        var lastAttempt = RawAttempt(error = ErrorKind.NETWORK)
        for (host in hosts) {
            if (isCancelled(mySeq)) return RawAttempt(cancelled = true)
            val url = OptionsJsonParser.buildOptionsUrl(symbol, expiryDay, sess.crumb, host)
            val req = Request.Builder()
                .url(url)
                .header("User-Agent", USER_AGENT)
                .header("Accept", "*/*")
                .header("Cookie", sess.cookie)
                .build()
            val call = http.newCall(req)
            inFlightCalls.add(call)
            if (isCancelled(mySeq)) {
                call.cancel()
                inFlightCalls.remove(call)
                return RawAttempt(cancelled = true)
            }
            try {
                call.execute().use { resp ->
                    val code = resp.code
                    val text = OptionsJsonParser.readBoundedBody(resp.body, OptionsJsonParser.MAX_CHAIN_BYTES)
                        ?: return RawAttempt(status = code, error = ErrorKind.PROVIDER)
                    if (code == 401 || code == 403 || (code in 200..299 && OptionsJsonParser.refusesCrumb(text))) {
                        return RawAttempt(status = code, wantsSession = true)
                    }
                    if (code == 429 || code == 404 || code in 200..299) {
                        return RawAttempt(status = code, body = text)
                    }
                    lastAttempt = RawAttempt(status = code, body = text, error = ErrorKind.PROVIDER)
                }
            } catch (_: IOException) {
                if (call.isCanceled() || isCancelled(mySeq)) {
                    return RawAttempt(cancelled = true)
                }
                lastAttempt = RawAttempt(error = ErrorKind.NETWORK)
            } finally {
                inFlightCalls.remove(call)
            }
        }
        return lastAttempt
    }

    private fun forgetSession(rejected: YahooSession) = synchronized(sessionLock) {
        if (session === rejected) {
            session = null
        }
    }

    private fun getOrRefreshSession(rejected: YahooSession?, mySeq: Long): SessionOutcome = synchronized(sessionLock) {
        if (isCancelled(mySeq)) return SessionOutcome.Cancelled
        val existing = session
        if (existing != null && existing !== rejected) return SessionOutcome.Ready(existing)
        val now = System.currentTimeMillis()
        if (now < handshakeBarredUntilMs) return SessionOutcome.Error(handshakeBarredError)

        when (val outcome = performHandshake(mySeq)) {
            is HandshakeOutcome.Ready -> {
                session = outcome.session
                SessionOutcome.Ready(outcome.session)
            }
            HandshakeOutcome.RateLimited -> {
                handshakeBarredUntilMs = System.currentTimeMillis() + HANDSHAKE_PAUSE_RATE_LIMITED_MS
                handshakeBarredError = ErrorKind.RATE_LIMITED
                if (existing === rejected) session = null
                SessionOutcome.Error(ErrorKind.RATE_LIMITED)
            }
            HandshakeOutcome.Failed -> {
                handshakeBarredUntilMs = System.currentTimeMillis() + HANDSHAKE_PAUSE_MS
                handshakeBarredError = ErrorKind.PROVIDER
                if (existing === rejected) session = null
                SessionOutcome.Error(ErrorKind.PROVIDER)
            }
            HandshakeOutcome.Cancelled -> SessionOutcome.Cancelled
        }
    }

    private fun performHandshake(mySeq: Long): HandshakeOutcome {
        if (isCancelled(mySeq)) return HandshakeOutcome.Cancelled
        val cookieReq = Request.Builder()
            .url(COOKIE_URL)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "*/*")
            .build()
        val cookieCall = http.newCall(cookieReq)
        inFlightCalls.add(cookieCall)
        if (isCancelled(mySeq)) {
            cookieCall.cancel()
            inFlightCalls.remove(cookieCall)
            return HandshakeOutcome.Cancelled
        }
        val cookie = try {
            cookieCall.execute().use { resp ->
                if (resp.code == 429) return HandshakeOutcome.RateLimited
                OptionsJsonParser.cookieHeader(resp.headers("Set-Cookie"))
            }
        } catch (_: IOException) {
            return if (cookieCall.isCanceled() || isCancelled(mySeq)) {
                HandshakeOutcome.Cancelled
            } else HandshakeOutcome.Failed
        } finally {
            inFlightCalls.remove(cookieCall)
        } ?: return HandshakeOutcome.Failed

        if (isCancelled(mySeq)) return HandshakeOutcome.Cancelled
        val crumbReq = Request.Builder()
            .url(CRUMB_URL)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "*/*")
            .header("Cookie", cookie)
            .build()
        val crumbCall = http.newCall(crumbReq)
        inFlightCalls.add(crumbCall)
        if (isCancelled(mySeq)) {
            crumbCall.cancel()
            inFlightCalls.remove(crumbCall)
            return HandshakeOutcome.Cancelled
        }
        val crumb = try {
            crumbCall.execute().use { resp ->
                if (resp.code == 429) return HandshakeOutcome.RateLimited
                if (resp.code !in 200..299) return HandshakeOutcome.Failed
                OptionsJsonParser.readBoundedBody(resp.body, OptionsJsonParser.MAX_CRUMB_BYTES)?.trim().orEmpty()
            }
        } catch (_: IOException) {
            return if (crumbCall.isCanceled() || isCancelled(mySeq)) {
                HandshakeOutcome.Cancelled
            } else HandshakeOutcome.Failed
        } finally {
            inFlightCalls.remove(crumbCall)
        }
        if (!OptionsJsonParser.isValidCrumb(crumb)) return HandshakeOutcome.Failed
        return HandshakeOutcome.Ready(YahooSession(cookie = cookie, crumb = crumb))
    }

    private companion object {
        const val COOKIE_URL = "https://fc.yahoo.com/consent"
        const val CRUMB_URL = "https://query1.finance.yahoo.com/v1/test/getcrumb"
        const val HANDSHAKE_PAUSE_MS = 15_000L
        const val HANDSHAKE_PAUSE_RATE_LIMITED_MS = 60_000L
        const val PREFETCH_RATE_LIMIT_PAUSE_MS = 120_000L
        const val DEFAULT_PREFETCH_COUNT = 2
        const val USER_AGENT =
            "Mozilla/5.0 (Linux; Android 14; Mobile) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Mobile Safari/537.36"
    }
}
