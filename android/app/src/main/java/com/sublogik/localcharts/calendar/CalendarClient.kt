package com.sublogik.localcharts.calendar

import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.nio.charset.StandardCharsets
import java.util.Locale
import kotlin.math.abs

/** Bounded UTF-8 response reader to prevent unbounded memory allocation on malformed feeds. */
internal fun readBoundedUtf8(response: Response, maxBytes: Int): String {
    val body = response.body ?: throw IOException("Empty response body")
    val contentLength = body.contentLength()
    if (contentLength > maxBytes.toLong()) {
        throw IOException("Response exceeds ${maxBytes / (1024 * 1024)} MB limit")
    }
    body.byteStream().use { input ->
        val out = ByteArrayOutputStream(minOf(maxBytes, 32_768))
        val buf = ByteArray(8_192)
        var total = 0
        while (true) {
            val read = input.read(buf)
            if (read == -1) break
            total += read
            if (total > maxBytes) {
                throw IOException("Response exceeds ${maxBytes / (1024 * 1024)} MB limit")
            }
            out.write(buf, 0, read)
        }
        return out.toString(StandardCharsets.UTF_8.name())
    }
}

sealed class CalendarError {
    data class Fetch(val message: String) : CalendarError()
    data object Unreadable : CalendarError()
}

sealed class CalendarFetchResult {
    data class Ok(val events: List<EconomicEvent>) : CalendarFetchResult()
    data class Err(val error: CalendarError) : CalendarFetchResult()
}

/**
 * Pure biquote `/api/calendar` URL builder, stretch splitter, and JSON parser.
 * Mirrors desktop `crates/calendar/src/biquote/mod.rs`.
 */
object BiquoteCalendar {
    const val BASE_URL: String = "https://biquote.io/api/calendar"
    const val PAGE_LIMIT: Int = 500
    const val MAX_BODY_BYTES: Int = 4 * 1024 * 1024
    private const val STRETCH_DAYS: Long = 30L

    /** Fetches one week `[monday - 1, monday + 8]` (extra day either side for local time zones). */
    fun fetchWeek(monday: Long, get: (String) -> String): CalendarFetchResult =
        fetchDays(monday - 1L, monday + 8L, get)

    fun fetchDays(first: Long, end: Long, get: (String) -> String): CalendarFetchResult {
        val seenIds = HashSet<String>()
        val events = ArrayList<EconomicEvent>()
        var from = first
        try {
            while (from < end) {
                val to = minOf(from + STRETCH_DAYS, end)
                stretch(from, to, get, seenIds, events)
                from = to
            }
        } catch (e: UnreadableFeedException) {
            return CalendarFetchResult.Err(CalendarError.Unreadable)
        } catch (e: IOException) {
            return CalendarFetchResult.Err(CalendarError.Fetch(e.message ?: "Network error"))
        } catch (e: RuntimeException) {
            return CalendarFetchResult.Err(CalendarError.Fetch(e.message ?: "Request failed"))
        }
        events.sortBy { it.atMs }
        return CalendarFetchResult.Ok(events)
    }

    private class UnreadableFeedException : Exception()

    private fun stretch(
        from: Long,
        to: Long,
        get: (String) -> String,
        seenIds: MutableSet<String>,
        out: MutableList<EconomicEvent>
    ) {
        val url = "$BASE_URL?limit=$PAGE_LIMIT&from=${CalendarClock.formatIsoDate(from)}&to=${CalendarClock.formatIsoDate(to)}"
        val raw = get(url)
        val array = try {
            JSONArray(raw)
        } catch (_: JSONException) {
            throw UnreadableFeedException()
        }
        if (array.length() >= PAGE_LIMIT && to - from > 2L) {
            val half = from + (to - from) / 2L
            stretch(from, half, get, seenIds, out)
            stretch(half, to, get, seenIds, out)
            return
        }
        parseRowsInto(array, seenIds, out)
    }

    fun parseEventsJson(raw: String): List<EconomicEvent>? {
        val array = try {
            JSONArray(raw)
        } catch (_: JSONException) {
            return null
        }
        val out = ArrayList<EconomicEvent>(array.length())
        parseRowsInto(array, HashSet(), out)
        out.sortBy { it.atMs }
        return out
    }

    private fun parseRowsInto(
        array: JSONArray,
        seenIds: MutableSet<String>,
        out: MutableList<EconomicEvent>
    ) {
        for (i in 0 until array.length()) {
            val row = array.optJSONObject(i) ?: continue
            val id = row.optNullableString("id") ?: continue
            val timeStr = row.optNullableString("time") ?: continue
            val countryCode = row.optNullableString("countryCode") ?: continue
            val name = row.optNullableString("name") ?: continue
            if (id.isBlank() || timeStr.isBlank() || countryCode.isBlank() || name.isBlank()) continue
            if (!seenIds.add(id)) continue
            val atMs = CalendarClock.parseIso8601(timeStr) ?: continue

            val importance = Importance.fromWire(row.optNullableString("importance"))
            val sector = Sector.fromWire(row.optNullableString("sector"))
            val scale = when (row.optNullableString("multiplier")?.lowercase(Locale.ROOT)) {
                "thousands" -> 'K'
                "millions" -> 'M'
                "billions" -> 'B'
                "trillions" -> 'T'
                else -> null
            }
            val percent = row.optNullableString("unit")?.equals("percent", ignoreCase = true) == true
            val digits = row.optNullableInt("digits")?.coerceIn(0, 6) ?: 2
            val actual = row.optNullableDouble("actual")
            val forecast = row.optNullableDouble("forecast")
            val revised = row.optNullableDouble("revisedPrevious")
            val previous = row.optNullableDouble("previous")
            val exactTime = !row.optNullableString("timeMode").equals("date", ignoreCase = true)

            out.add(
                EconomicEvent(
                    atMs = atMs,
                    country = countryCode.lowercase(Locale.ROOT),
                    name = name,
                    actual = actual,
                    forecast = forecast,
                    prior = revised ?: previous,
                    unit = CalendarUnit(percent = percent, scale = scale),
                    digits = digits,
                    exactTime = exactTime,
                    importance = importance,
                    sector = sector
                )
            )
        }
    }

    private fun JSONObject.optNullableString(key: String): String? {
        if (isNull(key)) return null
        val v = opt(key)
        return (v as? String)?.takeIf { it.isNotEmpty() }
    }

    private fun JSONObject.optNullableDouble(key: String): Double? {
        if (isNull(key)) return null
        val v = opt(key) ?: return null
        val d = when (v) {
            is Number -> v.toDouble()
            is String -> v.trim().toDoubleOrNull()
            else -> null
        }
        return d?.takeIf { it.isFinite() }
    }

    private fun JSONObject.optNullableInt(key: String): Int? {
        if (isNull(key)) return null
        val v = opt(key) ?: return null
        return when (v) {
            is Number -> v.toInt()
            is String -> v.trim().toIntOrNull()
            else -> null
        }
    }
}

/**
 * Keyless FairEconomy / ForexFactory JSON fallback strictly for filling missing `forecast` and
 * `prior` values on biquote releases. Exact 1-to-1 parity with desktop `crates/calendar/src/faireconomy/mod.rs`.
 */
object FairEconomyFallback {
    const val THIS_WEEK_URL: String = "https://nfs.faireconomy.media/ff_calendar_thisweek.json"
    const val NEXT_WEEK_URL: String = "https://nfs.faireconomy.media/ff_calendar_nextweek.json"
    const val MAX_BODY_BYTES: Int = 2 * 1024 * 1024

    data class FallbackFigure(
        val value: Double,
        val unit: CalendarUnit
    )

    data class FallbackEntry(
        val atMs: Long,
        val country: String,
        val title: String,
        val forecast: FallbackFigure?,
        val prior: FallbackFigure?
    )

    private enum class Period { NONE, MOM, QOQ, YOY }

    private sealed class Canonical {
        data object InitialJoblessClaims : Canonical()
        data object ContinuingJoblessClaims : Canonical()
        data object JoblessClaims4WeekAvg : Canonical()
        data class Cpi(val core: Boolean, val period: Period) : Canonical()
        data class Ppi(val core: Boolean, val period: Period) : Canonical()
        data class Pce(val core: Boolean, val period: Period) : Canonical()
        data class RetailSales(val core: Boolean, val period: Period) : Canonical()
        data class DurableGoods(val core: Boolean, val period: Period) : Canonical()
        data object NonFarmPayrolls : Canonical()
        data object AdpEmployment : Canonical()
        data object UnemploymentRate : Canonical()
        data class AverageHourlyEarnings(val period: Period) : Canonical()
        data object JoltsJobOpenings : Canonical()
        data class Gdp(val period: Period) : Canonical()
        data class GdpPriceIndex(val period: Period) : Canonical()
        data object IsmManufacturingPmi : Canonical()
        data object IsmManufacturingPrices : Canonical()
        data object IsmServicesPmi : Canonical()
        data object CrudeOilInventories : Canonical()
        data object NaturalGasStorage : Canonical()
        data object PolicyRate : Canonical()
        data object EmpireStateManufacturing : Canonical()
        data object PhillyFedManufacturing : Canonical()
        data object MichiganSentiment : Canonical()
        data object CbConsumerConfidence : Canonical()
        data object ExistingHomeSales : Canonical()
        data object NewHomeSales : Canonical()
        data class PendingHomeSales(val period: Period) : Canonical()
        data object BuildingPermits : Canonical()
        data object HousingStarts : Canonical()
        data object TradeBalance : Canonical()
        data class IndustrialProduction(val period: Period) : Canonical()
        data class PersonalSpending(val period: Period) : Canonical()
        data class PersonalIncome(val period: Period) : Canonical()
    }

    private sealed class Identity {
        data class Known(val canonical: Canonical) : Identity()
        data class ExactNormalized(val text: String) : Identity()
    }

    private data class MatchKey(
        val country: String,
        val atMs: Long,
        val identity: Identity
    )

    private fun currencyToCountry(code: String): String? = when (code.trim().uppercase(Locale.ROOT)) {
        "USD" -> "us"
        "EUR" -> "eu"
        "GBP" -> "gb"
        "JPY" -> "jp"
        "CAD" -> "ca"
        "AUD" -> "au"
        "NZD" -> "nz"
        "CHF" -> "ch"
        "CNY" -> "cn"
        else -> null
    }

    private fun countryKey(code: String): String = when (val lower = code.lowercase(Locale.ROOT)) {
        "ez" -> "eu"
        else -> lower
    }

    /**
     * Parses a FairEconomy JSON array. Returns `null` on invalid top-level JSON; skips individual
     * unrecognised or malformed rows.
     */
    fun parse(json: String): List<FallbackEntry>? {
        val array = try {
            JSONArray(json)
        } catch (_: JSONException) {
            return null
        }
        val entries = ArrayList<FallbackEntry>(array.length())
        for (i in 0 until array.length()) {
            val row = array.optJSONObject(i) ?: continue
            val title = row.optNonNullString("title") ?: continue
            val countryRaw = row.optNonNullString("country") ?: continue
            val dateRaw = row.optNonNullString("date") ?: continue
            if (title.isBlank() || countryRaw.isBlank() || dateRaw.isBlank()) continue
            val country = currencyToCountry(countryRaw) ?: continue
            val atMs = CalendarClock.parseIso8601(dateRaw) ?: continue
            val forecast = row.optNonNullString("forecast")?.let(::parseFigure)
            val prior = row.optNonNullString("previous")?.let(::parseFigure)
            if (forecast == null && prior == null) continue
            entries.add(FallbackEntry(atMs, country, title, forecast, prior))
        }
        return entries
    }

    private fun JSONObject.optNonNullString(key: String): String? {
        if (isNull(key)) return null
        return opt(key) as? String
    }

    /**
     * Parses formatted FairEconomy values (`"188K"`, `"-0.2%"`, `"1.64M"`, `"-110B"`, `"1,234.5M"`).
     * Rejects non-numeric, split (`"0.5|0.4"`), inequality (`"<0.1%"`), or unknown-unit strings.
     */
    fun parseFigure(text: String): FallbackFigure? {
        var s = text.trim()
        if (s.isEmpty() || s == "-" || s == "—" || s.equals("N/A", ignoreCase = true)) {
            return null
        }
        val percent = if (s.endsWith('%')) {
            s = s.dropLast(1).trimEnd()
            true
        } else {
            false
        }
        val scale: Char? = if (!percent && s.isNotEmpty()) {
            when (s.last()) {
                'K', 'k' -> {
                    s = s.dropLast(1)
                    'K'
                }
                'M', 'm' -> {
                    s = s.dropLast(1)
                    'M'
                }
                'B', 'b' -> {
                    s = s.dropLast(1)
                    'B'
                }
                'T', 't' -> {
                    s = s.dropLast(1)
                    'T'
                }
                else -> null
            }
        } else {
            null
        }
        s = s.trim()
        if (s.isEmpty()) return null
        for (ch in s) {
            if (!(ch in '0'..'9' || ch == '+' || ch == '-' || ch == '.' || ch == ',')) {
                return null
            }
        }
        val cleaned = if (',' in s) s.replace(",", "") else s
        val value = cleaned.toDoubleOrNull() ?: return null
        if (!value.isFinite()) return null
        return FallbackFigure(value, CalendarUnit(percent = percent, scale = scale))
    }

    private fun extractPeriod(padded: String): Period = when {
        padded.contains(" m m ") || padded.contains(" mom ") -> Period.MOM
        padded.contains(" q q ") || padded.contains(" qoq ") -> Period.QOQ
        padded.contains(" y y ") || padded.contains(" yoy ") -> Period.YOY
        else -> Period.NONE
    }

    private fun standardizePeriod(words: List<String>): String {
        val out = ArrayList<String>(words.size)
        var i = 0
        while (i < words.size) {
            if (i + 1 < words.size) {
                val a = words[i]
                val b = words[i + 1]
                when {
                    a == "m" && b == "m" -> {
                        out.add("mom")
                        i += 2
                        continue
                    }
                    a == "q" && b == "q" -> {
                        out.add("qoq")
                        i += 2
                        continue
                    }
                    a == "y" && b == "y" -> {
                        out.add("yoy")
                        i += 2
                        continue
                    }
                }
            }
            out.add(words[i])
            i += 1
        }
        return out.joinToString(" ")
    }

    private fun canonicalIdentity(title: String): Identity {
        val words = splitAsciiWords(title)
        val padded = buildString(title.length + 2) {
            append(' ')
            for (w in words) {
                append(w)
                append(' ')
            }
        }
        val period = extractPeriod(padded)
        fun has(needle: String): Boolean = padded.contains(needle)
        fun any(vararg needles: String): Boolean = needles.any { padded.contains(it) }

        val known: Canonical? = when {
            any(" continuing jobless claims ", " continuing claims ") ->
                Canonical.ContinuingJoblessClaims
            has(" jobless claims ") && any(" 4 week ", " 4week ", " average ", " avg ") ->
                Canonical.JoblessClaims4WeekAvg
            any(" initial jobless claims ", " unemployment claims ") &&
                !any(" continuing ", " 4 week ", " 4week ", " average ", " avg ") ->
                Canonical.InitialJoblessClaims
            any(" adp ") && any(" employment ", " payrolls ") ->
                Canonical.AdpEmployment
            any(
                " non farm payrolls ",
                " nonfarm payrolls ",
                " non farm employment change ",
                " nonfarm employment change "
            ) && !has(" adp ") && !has(" private ") ->
                Canonical.NonFarmPayrolls
            has(" unemployment rate ") &&
                !any(" u 6 ", " u6 ", " youth ", " underemployment ") ->
                Canonical.UnemploymentRate
            has(" average hourly earnings ") ->
                Canonical.AverageHourlyEarnings(period)
            has(" jolts ") && has(" job openings ") ->
                Canonical.JoltsJobOpenings
            any(" pce price index ", " personal consumption expenditures price ") ->
                Canonical.Pce(core = has(" core "), period = period)
            any(" cpi ", " consumer price index ", " consumer prices index ", " inflation rate ") &&
                !any(" trimmed ", " median ", " flash ", " harmonized ", " hicp ") ->
                Canonical.Cpi(core = has(" core "), period = period)
            any(" ppi ", " producer price index ", " producer prices index ") &&
                !any(" input ", " output ") ->
                Canonical.Ppi(core = has(" core "), period = period)
            has(" retail sales ") && !any(" control group ", " ex gas ") ->
                Canonical.RetailSales(
                    core = has(" core ") || has(" ex autos ") || has(" excluding autos "),
                    period = period
                )
            has(" durable goods orders ") && !has(" ex defense ") ->
                Canonical.DurableGoods(
                    core = has(" core ") || has(" ex transportation ") || has(" excluding transportation "),
                    period = period
                )
            has(" gdp price index ") || has(" gdp deflator ") ->
                Canonical.GdpPriceIndex(period)
            (has(" gdp ") || has(" gross domestic product ")) && !any(
                " price ",
                " deflator ",
                " per capita ",
                " atlanta ",
                " sales ",
                " consumption ",
                " investment ",
                " demand ",
                " expenditure ",
                " chain ",
                " pce ",
                " core ",
                " capital "
            ) -> Canonical.Gdp(period)
            has(" ism manufacturing prices ") -> Canonical.IsmManufacturingPrices
            has(" ism manufacturing pmi ") -> Canonical.IsmManufacturingPmi
            any(" ism services pmi ", " ism non manufacturing pmi ") -> Canonical.IsmServicesPmi
            any(" crude oil inventories ", " crude oil stocks change ", " eia crude oil stocks ") &&
                !has(" cushing ") -> Canonical.CrudeOilInventories
            any(" natural gas storage ", " natural gas stocks change ") -> Canonical.NaturalGasStorage
            any(
                " federal funds rate ",
                " fed interest rate decision ",
                " interest rate decision ",
                " main refinancing rate ",
                " official bank rate ",
                " boj policy rate ",
                " snb policy rate ",
                " cash rate ",
                " overnight rate "
            ) && !any(
                " statement ",
                " statements ",
                " minutes ",
                " press conference ",
                " projection ",
                " projections "
            ) -> Canonical.PolicyRate
            has(" empire state manufacturing ") -> Canonical.EmpireStateManufacturing
            any(" philly fed manufacturing ", " philadelphia fed manufacturing ") ->
                Canonical.PhillyFedManufacturing
            any(" uom consumer sentiment ", " michigan consumer sentiment ") &&
                !has(" expectations ") && !has(" inflation ") -> Canonical.MichiganSentiment
            has(" cb consumer confidence ") -> Canonical.CbConsumerConfidence
            has(" existing home sales ") && !has(" mom ") && !has(" m m ") ->
                Canonical.ExistingHomeSales
            has(" new home sales ") && !has(" mom ") && !has(" m m ") -> Canonical.NewHomeSales
            has(" pending home sales ") -> Canonical.PendingHomeSales(period)
            has(" building permits ") && period == Period.NONE -> Canonical.BuildingPermits
            has(" housing starts ") && period == Period.NONE -> Canonical.HousingStarts
            has(" trade balance ") && !any(" goods ", " non eu ") -> Canonical.TradeBalance
            has(" industrial production ") -> Canonical.IndustrialProduction(period)
            has(" personal spending ") -> Canonical.PersonalSpending(period)
            has(" personal income ") -> Canonical.PersonalIncome(period)
            else -> null
        }

        return if (known != null) Identity.Known(known)
        else Identity.ExactNormalized(standardizePeriod(words))
    }

    private fun scaleFactor(scale: Char?): Double = when (scale) {
        null -> 1.0
        'K' -> 1e3
        'M' -> 1e6
        'B' -> 1e9
        'T' -> 1e12
        else -> 1.0
    }

    private data class Converted(
        val value: Double,
        val updatedUnit: CalendarUnit
    )

    private fun convertFor(fig: FallbackFigure, target: EconomicEvent): Converted? {
        val existing = target.actual ?: target.forecast ?: target.prior

        // 1. Percentage compatibility.
        if (target.unit.percent != fig.unit.percent) {
            if (fig.unit.percent && !target.unit.percent && target.unit.scale == null && existing == null) {
                return Converted(fig.value, target.unit.copy(percent = true))
            }
            return null
        }
        if (target.unit.percent) {
            return if (fig.unit.scale == null) Converted(fig.value, target.unit) else null
        }

        // 2. Non-percent scale compatibility.
        val tScale = target.unit.scale
        val fScale = fig.unit.scale
        return when {
            tScale == null && fScale == null -> Converted(fig.value, target.unit)
            tScale != null && fScale != null && tScale == fScale -> Converted(fig.value, target.unit)
            tScale != null && fScale != null -> {
                val ratio = scaleFactor(fScale) / scaleFactor(tScale)
                val value = fig.value * ratio
                if (value.isFinite()) Converted(value, target.unit) else null
            }
            tScale == null && fScale != null -> {
                if (existing != null) {
                    val scaled = fig.value * scaleFactor(fScale)
                    if (!scaled.isFinite()) return null
                    val a = abs(existing)
                    val b = abs(scaled)
                    if (a > 0.0 && b > 0.0) {
                        val ratio = a / b
                        if (ratio in 0.1..10.0) return Converted(scaled, target.unit)
                    }
                    null
                } else {
                    Converted(fig.value, target.unit.copy(scale = fScale))
                }
            }
            else -> {
                // Bare non-zero number against a scaled target is ambiguous.
                if (fig.value == 0.0) Converted(0.0, target.unit) else null
            }
        }
    }

    /**
     * Fills strictly missing (`null`) `forecast` and `prior` fields on [events] from matching
     * FairEconomy [entries]. Never overwrites any non-null value, and enforces strict 1-to-1
     * deduplication on both the fallback side and the biquote target side.
     *
     * Returns `(mergedEvents, updatedEventCount)`.
     */
    fun fillMissing(
        events: List<EconomicEvent>,
        entries: List<FallbackEntry>
    ): Pair<List<EconomicEvent>, Int> {
        if (entries.isEmpty() || events.isEmpty()) return events to 0

        // Fallback-side 1-to-1 index: duplicate keys become null (ambiguous -> skipped).
        val index = HashMap<MatchKey, FallbackEntry?>(entries.size)
        for (entry in entries) {
            val key = MatchKey(countryKey(entry.country), entry.atMs, canonicalIdentity(entry.title))
            if (index.containsKey(key)) {
                index[key] = null
            } else {
                index[key] = entry
            }
        }

        // Biquote target-side 1-to-1 count: 2+ targets collapsing to the same key are all skipped.
        val targetCounts = HashMap<MatchKey, Int>(events.size)
        for (event in events) {
            if (!event.exactTime) continue
            val key = MatchKey(countryKey(event.country), event.atMs, canonicalIdentity(event.name))
            targetCounts[key] = (targetCounts[key] ?: 0) + 1
        }

        var updatedCount = 0
        val merged = ArrayList<EconomicEvent>(events.size)
        for (event in events) {
            if (!event.exactTime || (event.forecast != null && event.prior != null)) {
                merged.add(event)
                continue
            }
            val key = MatchKey(countryKey(event.country), event.atMs, canonicalIdentity(event.name))
            if (targetCounts[key] != 1) {
                merged.add(event)
                continue
            }
            val entry = index[key]
            if (entry == null) {
                merged.add(event)
                continue
            }
            var current = event
            var changed = false
            if (current.forecast == null && entry.forecast != null) {
                val converted = convertFor(entry.forecast, current)
                if (converted != null) {
                    current = current.copy(forecast = converted.value, unit = converted.updatedUnit)
                    changed = true
                }
            }
            if (current.prior == null && entry.prior != null) {
                val converted = convertFor(entry.prior, current)
                if (converted != null) {
                    current = current.copy(prior = converted.value, unit = converted.updatedUnit)
                    changed = true
                }
            }
            if (changed) updatedCount++
            merged.add(current)
        }
        return merged to updatedCount
    }
}

/**
 * Keyless weekly calendar transport: primary biquote fetch + cached FairEconomy fallback strictly
 * filling missing `forecast` / `prior` values for current and next calendar weeks.
 */
class CalendarClient(
    private val http: OkHttpClient
) {
    private class CachedFallbackFeed {
        var entries: List<FairEconomyFallback.FallbackEntry> = emptyList()
        var fetchedAtMs: Long? = null
        var nextTryAtMs: Long = 0L
        var failures: Int = 0

        fun getOrFetch(url: String, nowMs: Long, get: (String) -> String): List<FairEconomyFallback.FallbackEntry> {
            val fetched = fetchedAtMs
            if (fetched != null && nowMs - fetched < FALLBACK_TTL_MS) {
                return entries
            }
            if (nowMs < nextTryAtMs) {
                return entries
            }
            try {
                val body = get(url)
                val parsed = FairEconomyFallback.parse(body)
                if (parsed != null) {
                    entries = parsed
                    fetchedAtMs = nowMs
                    nextTryAtMs = 0L
                    failures = 0
                } else {
                    recordFailure(nowMs)
                }
            } catch (_: Exception) {
                recordFailure(nowMs)
            }
            return entries
        }

        private fun recordFailure(nowMs: Long) {
            failures += 1
            val shift = (failures - 1).coerceAtMost(4)
            val mult = 1L shl shift
            val backoff = minOf(BASE_BACKOFF_MS * mult, MAX_BACKOFF_MS)
            nextTryAtMs = nowMs + backoff
        }
    }

    private val fallbackLock = Any()
    private val thisWeekFeed = CachedFallbackFeed()
    private val nextWeekFeed = CachedFallbackFeed()

    fun fetchWeek(monday: Long, nowMs: Long = System.currentTimeMillis()): CalendarFetchResult {
        val result = BiquoteCalendar.fetchWeek(monday) { url ->
            httpGet(url, BiquoteCalendar.MAX_BODY_BYTES)
        }
        if (result !is CalendarFetchResult.Ok) return result
        val enriched = enrichMissing(result.events, nowMs)
        return CalendarFetchResult.Ok(enriched)
    }

    private fun enrichMissing(events: List<EconomicEvent>, nowMs: Long): List<EconomicEvent> {
        val today = Math.floorDiv(nowMs, CalendarClock.DAY_MS)
        val thisMonday = CalendarClock.mondayOf(today)
        val thisRange = (thisMonday - 2L)..(thisMonday + 7L)
        val nextRange = (thisMonday + 5L)..(thisMonday + 14L)

        var needThis = false
        var needNext = false
        for (event in events) {
            if (!event.exactTime || (event.forecast != null && event.prior != null)) continue
            val day = Math.floorDiv(event.atMs, CalendarClock.DAY_MS)
            if (day in thisRange) needThis = true
            if (day in nextRange) needNext = true
            if (needThis && needNext) break
        }
        if (!needThis && !needNext) return events

        var current = events
        synchronized(fallbackLock) {
            if (needThis) {
                val entries = thisWeekFeed.getOrFetch(FairEconomyFallback.THIS_WEEK_URL, nowMs) { url ->
                    httpGet(url, FairEconomyFallback.MAX_BODY_BYTES)
                }
                current = FairEconomyFallback.fillMissing(current, entries).first
            }
            if (needNext) {
                val entries = nextWeekFeed.getOrFetch(FairEconomyFallback.NEXT_WEEK_URL, nowMs) { url ->
                    httpGet(url, FairEconomyFallback.MAX_BODY_BYTES)
                }
                current = FairEconomyFallback.fillMissing(current, entries).first
            }
        }
        return current
    }

    private fun httpGet(url: String, maxBytes: Int): String {
        val request = Request.Builder()
            .url(url)
            .header("Accept", "application/json")
            .header("User-Agent", USER_AGENT)
            .get()
            .build()
        http.newCall(request).execute().use { response ->
            if (!response.isSuccessful) {
                throw IOException("HTTP ${response.code}")
            }
            return readBoundedUtf8(response, maxBytes)
        }
    }

    companion object {
        private const val USER_AGENT = "LocalCharts-Android"
        private const val FALLBACK_TTL_MS = 20 * 60_000L
        private const val BASE_BACKOFF_MS = 5 * 60_000L
        private const val MAX_BACKOFF_MS = 30 * 60_000L
    }
}
