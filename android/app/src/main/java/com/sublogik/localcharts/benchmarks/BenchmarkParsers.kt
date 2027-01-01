package com.sublogik.localcharts.benchmarks

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.util.Locale

internal sealed interface FetchError {
    data class KeyRequired(val provider: OptionalProvider) : FetchError
    data object RateLimited : FetchError
    data class Status(val code: Int) : FetchError
    data class Network(val message: String) : FetchError
    data class Parse(val message: String) : FetchError

    fun describe(): String = when (this) {
        is KeyRequired -> "optional key required for ${provider.displayName}"
        RateLimited -> "rate limited by provider"
        is Status -> "HTTP $code"
        is Network -> message
        is Parse -> "response format could not be parsed"
    }
}

internal sealed interface FetchResult<out T> {
    data class Ok<T>(val value: T) : FetchResult<T>
    data class Err(val error: FetchError) : FetchResult<Nothing>
}

/**
 * Pure parsers for every Tier A keyless and Tier B optional-key benchmark data source.
 * All dates are normalized to UTC Gregorian day numbers (`BenchmarkMath.daysFromCivil`), and all
 * non-finite or missing values (`"."`, `"null"`, `NaN`) are cleanly discarded.
 */
internal object BenchmarkParsers {
    private const val DAY_SECS = BenchmarkMath.DAY_SECS

    fun percentEncode(input: String): String {
        val bytes = input.toByteArray(Charsets.UTF_8)
        val out = StringBuilder(bytes.size + 8)
        for (b in bytes) {
            val u = b.toInt() and 0xFF
            val isUnreserved = (u in 'A'.code..'Z'.code) ||
                (u in 'a'.code..'z'.code) ||
                (u in '0'.code..'9'.code) ||
                u == '-'.code || u == '_'.code || u == '.'.code || u == '~'.code
            if (isUnreserved) {
                out.append(u.toChar())
            } else {
                out.append(String.format(Locale.US, "%%%02X", u))
            }
        }
        return out.toString()
    }

    /** Parses `YYYY-MM-DD` (or `YYYY-MM-DDTHH:MM:SS...`) into a UTC day number. */
    fun parseIsoDay(text: String): Long? {
        val datePart = text.trim().substringBefore('T').substringBefore(' ')
        val parts = datePart.split('-')
        if (parts.size < 3) return null
        val year = parts[0].toIntOrNull() ?: return null
        val month = parts[1].toIntOrNull() ?: return null
        val day = parts[2].toIntOrNull() ?: return null
        if (year !in 1900..2100 || month !in 1..12 || day !in 1..31) return null
        return BenchmarkMath.daysFromCivil(year, month, day)
    }

    /** Parses `MM/DD/YYYY` (USDA AMS LMR format) into a UTC day number. */
    fun parseUsDay(text: String): Long? {
        val parts = text.trim().split('/')
        if (parts.size < 3) return null
        val month = parts[0].toIntOrNull() ?: return null
        val day = parts[1].toIntOrNull() ?: return null
        val year = parts[2].toIntOrNull() ?: return null
        if (year !in 1900..2100 || month !in 1..12 || day !in 1..31) return null
        return BenchmarkMath.daysFromCivil(year, month, day)
    }

    /** Parses `YYYY-MM` (FAO monthly CSV format) as the 1st of that month. */
    fun parseYearMonth(text: String): Long? {
        val trimmed = text.trim()
        if (trimmed.length >= 10) {
            parseIsoDay(trimmed)?.let { return it }
        }
        val parts = trimmed.split('-')
        if (parts.size < 2) return null
        val year = parts[0].toIntOrNull() ?: return null
        val month = parts[1].toIntOrNull() ?: return null
        if (year !in 1900..2100 || month !in 1..12) return null
        return BenchmarkMath.daysFromCivil(year, month, 1)
    }

    private fun parseFinite(raw: Any?): Double? = when (raw) {
        null, JSONObject.NULL -> null
        is Number -> raw.toDouble().takeIf { it.isFinite() }
        is String -> {
            val clean = raw.trim().replace(",", "").replace("$", "").replace("%", "")
            if (clean.isEmpty() || clean == "." || clean.equals("nan", ignoreCase = true)) null
            else clean.toDoubleOrNull()?.takeIf { it.isFinite() }
        }
        else -> null
    }

    private fun parseLong(raw: Any?): Long? = when (raw) {
        null, JSONObject.NULL -> null
        is Number -> raw.toLong()
        is String -> raw.trim().toLongOrNull()
        else -> null
    }

    private fun optStringNonBlank(obj: JSONObject, key: String): String? {
        if (!obj.has(key) || obj.isNull(key)) return null
        return obj.optString(key, "").takeIf { it.isNotBlank() }
    }

    /** Parses Yahoo Finance v8 `/v8/finance/chart/{symbol}?range=max&interval=1d` JSON. */
    fun parseYahooChart(body: String, fetchedAtMs: Long): FetchResult<SeriesHistory> {
        return try {
            val root = JSONObject(body)
            val result = root.optJSONObject("chart")?.optJSONArray("result")?.optJSONObject(0)
                ?: return FetchResult.Err(FetchError.Parse("missing chart.result"))
            val timestamps = result.optJSONArray("timestamp")
                ?: return FetchResult.Err(FetchError.Parse("missing timestamp array"))
            val closes = result.optJSONObject("indicators")
                ?.optJSONArray("quote")?.optJSONObject(0)?.optJSONArray("close")
                ?: return FetchResult.Err(FetchError.Parse("missing close array"))

            val n = minOf(timestamps.length(), closes.length())
            val pts = ArrayList<DataPoint>(n)
            for (i in 0 until n) {
                val sec = parseLong(timestamps.opt(i))
                val value = parseFinite(closes.opt(i))
                if (sec != null && value != null) {
                    pts.add(DataPoint(BenchmarkMath.floorDiv(sec, DAY_SECS), value))
                }
            }
            if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("empty Yahoo bar series"))
            else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
        } catch (e: JSONException) {
            FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
        }
    }

    /** Parses U.S. BLS Public Data API v1 JSON response for a given `seriesId`. */
    fun parseBlsV1(body: String, seriesId: String, fetchedAtMs: Long): FetchResult<SeriesHistory> {
        return try {
            val root = JSONObject(body)
            if (root.optString("status") == "REQUEST_NOT_PROCESSED") {
                return FetchResult.Err(FetchError.RateLimited)
            }
            val seriesArr = root.optJSONObject("Results")?.optJSONArray("series")
                ?: return FetchResult.Err(FetchError.Parse("missing Results.series"))
            var target: JSONObject? = null
            for (i in 0 until seriesArr.length()) {
                val item = seriesArr.optJSONObject(i) ?: continue
                if (item.optString("seriesID") == seriesId) {
                    target = item
                    break
                }
            }
            if (target == null && seriesArr.length() > 0) target = seriesArr.optJSONObject(0)
            val data = target?.optJSONArray("data")
                ?: return FetchResult.Err(FetchError.Parse("missing BLS data array"))

            val pts = ArrayList<DataPoint>(data.length())
            for (i in 0 until data.length()) {
                val obs = data.optJSONObject(i) ?: continue
                val year = optStringNonBlank(obs, "year")?.toIntOrNull() ?: continue
                if (year !in 1900..2100) continue
                val period = optStringNonBlank(obs, "period") ?: continue
                if (!period.startsWith("M")) continue
                val month = period.substring(1).toIntOrNull() ?: continue
                if (month !in 1..12) continue
                val value = parseFinite(obs.opt("value")) ?: continue
                pts.add(DataPoint(BenchmarkMath.daysFromCivil(year, month, 1), value))
            }
            if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("empty BLS observations"))
            else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
        } catch (e: JSONException) {
            FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
        }
    }

    /** Parses Bank of Canada Valet JSON (`/valet/observations/{seriesId}/json` or group JSON). */
    fun parseBocValet(body: String, seriesId: String, fetchedAtMs: Long): FetchResult<SeriesHistory> {
        return try {
            val root = JSONObject(body)
            val observations = root.optJSONArray("observations")
                ?: return FetchResult.Err(FetchError.Parse("missing Valet observations"))
            val pts = ArrayList<DataPoint>(observations.length())
            for (i in 0 until observations.length()) {
                val row = observations.optJSONObject(i) ?: continue
                val day = optStringNonBlank(row, "d")?.let(::parseIsoDay) ?: continue
                val entry = row.opt(seriesId)
                val value = when (entry) {
                    is JSONObject -> parseFinite(entry.opt("v"))
                    else -> parseFinite(entry)
                }
                if (value != null) pts.add(DataPoint(day, value))
            }
            if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("no Valet points for $seriesId"))
            else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
        } catch (e: JSONException) {
            FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
        }
    }

    /** Parses USDA AMS LMR Datamart JSON (`services/v1.1/reports/{2453,2498}`). */
    fun parseUsdaLmr(body: String, field: String, fetchedAtMs: Long): FetchResult<SeriesHistory> {
        return try {
            val trimmed = body.trim()
            val rows: JSONArray = if (trimmed.startsWith("[")) {
                JSONArray(trimmed)
            } else {
                JSONObject(trimmed).optJSONArray("results")
                    ?: return FetchResult.Err(FetchError.Parse("missing USDA results"))
            }
            val pts = ArrayList<DataPoint>(rows.length())
            for (i in 0 until rows.length()) {
                val row = rows.optJSONObject(i) ?: continue
                val dateStr = optStringNonBlank(row, "report_date") ?: optStringNonBlank(row, "published_date")
                val day = dateStr?.let { parseUsDay(it) ?: parseIsoDay(it) } ?: continue
                val grade = optStringNonBlank(row, "grade")
                if (grade != null && !grade.equals("Choice", ignoreCase = true)) continue
                val value = parseFinite(row.opt(field))
                    ?: parseFinite(row.opt("choice_600_900"))
                    ?: parseFinite(row.opt("carcass_value"))
                if (value != null) pts.add(DataPoint(day, value))
            }
            if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("empty USDA LMR series"))
            else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
        } catch (e: JSONException) {
            FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
        }
    }

    /** Parses FAO Food Price Index CSV (`food_price_indices_data.csv`). */
    fun parseFaoCsv(body: String, column: String, fetchedAtMs: Long): FetchResult<SeriesHistory> {
        var headerIdx: Int? = null
        val pts = ArrayList<DataPoint>()
        for (line in body.lineSequence()) {
            val trimmed = line.trim()
            if (trimmed.isEmpty()) continue
            val cols = trimmed.split(',').map(String::trim)
            if (headerIdx == null) {
                if (cols.firstOrNull()?.equals("Date", ignoreCase = true) == true) {
                    val pos = cols.indexOfFirst { it.equals(column, ignoreCase = true) || it.contains(column) }
                    if (pos >= 0) headerIdx = pos
                }
                continue
            }
            val day = cols.firstOrNull()?.let(::parseYearMonth) ?: continue
            val rawVal = cols.getOrNull(headerIdx) ?: continue
            val value = rawVal.toDoubleOrNull()?.takeIf { it.isFinite() } ?: continue
            pts.add(DataPoint(day, value))
        }
        return if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("FAO column '$column' not found"))
        else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
    }

    /**
     * Parses U.S. Treasury Daily Par Yield Curve XML feed for a named `<d:BC_*>` tag or derived
     * `SPREAD_2S10S` (10Y minus 2Y in basis points).
     */
    fun parseTreasuryXml(body: String, field: String, fetchedAtMs: Long): FetchResult<SeriesHistory> {
        val pts = ArrayList<DataPoint>()
        val blocks = body.split("<m:properties>")
        for (i in 1 until blocks.size) {
            val block = blocks[i]
            val end = block.indexOf("</m:properties>")
            if (end < 0) continue
            val props = block.substring(0, end)
            val dateRaw = extractXmlTag(props, "d:NEW_DATE") ?: continue
            val day = parseIsoDay(dateRaw) ?: continue
            val value: Double? = if (field == "SPREAD_2S10S") {
                val y10 = extractXmlTag(props, "d:BC_10YEAR")?.toDoubleOrNull()?.takeIf { it.isFinite() }
                val y2 = extractXmlTag(props, "d:BC_2YEAR")?.toDoubleOrNull()?.takeIf { it.isFinite() }
                if (y10 != null && y2 != null) (y10 - y2) * 100.0 else null
            } else {
                extractXmlTag(props, "d:$field")?.toDoubleOrNull()?.takeIf { it.isFinite() }
            }
            if (value != null) pts.add(DataPoint(day, value))
        }
        return if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("no Treasury XML observations for $field"))
        else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
    }

    private fun extractXmlTag(xml: String, tag: String): String? {
        val openPrefix = "<$tag"
        val start = xml.indexOf(openPrefix)
        if (start < 0) return null
        val gt = xml.indexOf('>', start + openPrefix.length)
        if (gt < 0) return null
        val close = "</$tag>"
        val end = xml.indexOf(close, gt + 1)
        if (end < 0) return null
        val text = xml.substring(gt + 1, end).trim()
        return text.takeIf { it.isNotEmpty() }
    }

    /** Parses DeFiLlama stablecoins total chart JSON (`stablecoins.llama.fi/stablecoincharts/all`). */
    fun parseDefiLlamaStablecoins(body: String, fetchedAtMs: Long): FetchResult<SeriesHistory> = try {
        val arr = JSONArray(body)
        val pts = ArrayList<DataPoint>(arr.length())
        for (i in 0 until arr.length()) {
            val item = arr.optJSONObject(i) ?: continue
            val sec = parseLong(item.opt("date")) ?: continue
            val usd = parseFinite(item.optJSONObject("totalCirculatingUSD")?.opt("peggedUSD"))
                ?: parseFinite(item.optJSONObject("totalCirculating")?.opt("peggedUSD"))
            if (usd != null) pts.add(DataPoint(BenchmarkMath.floorDiv(sec, DAY_SECS), usd))
        }
        if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("empty DeFiLlama stablecoin data"))
        else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
    } catch (e: JSONException) {
        FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
    }

    /** Parses DeFiLlama historical chain TVL JSON (`api.llama.fi/v2/historicalChainTvl`). */
    fun parseDefiLlamaTvl(body: String, fetchedAtMs: Long): FetchResult<SeriesHistory> = try {
        val arr = JSONArray(body)
        val pts = ArrayList<DataPoint>(arr.length())
        for (i in 0 until arr.length()) {
            val item = arr.optJSONObject(i) ?: continue
            val sec = parseLong(item.opt("date")) ?: continue
            val tvl = parseFinite(item.opt("tvl")) ?: continue
            pts.add(DataPoint(BenchmarkMath.floorDiv(sec, DAY_SECS), tvl))
        }
        if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("empty DeFiLlama TVL data"))
        else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
    } catch (e: JSONException) {
        FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
    }

    /** Parses Alternative.me Fear & Greed JSON (`api.alternative.me/fng/?limit=0`). */
    fun parseAlternativeFng(body: String, fetchedAtMs: Long): FetchResult<SeriesHistory> {
        return try {
            val root = JSONObject(body)
            val data = root.optJSONArray("data")
                ?: return FetchResult.Err(FetchError.Parse("missing F&G data"))
            val pts = ArrayList<DataPoint>(data.length())
            for (i in 0 until data.length()) {
                val item = data.optJSONObject(i) ?: continue
                val sec = parseLong(item.opt("timestamp")) ?: continue
                val value = parseFinite(item.opt("value")) ?: continue
                pts.add(DataPoint(BenchmarkMath.floorDiv(sec, DAY_SECS), value))
            }
            if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("empty F&G data"))
            else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
        } catch (e: JSONException) {
            FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
        }
    }

    /** Parses United Compute GPU Price Index JSON (`unitedcompute.ai/api/v1/index?history=daily`). */
    fun parseUnitedCompute(body: String, gpu: String, fetchedAtMs: Long): FetchResult<SeriesHistory> = try {
        val trimmed = body.trim()
        val arr: JSONArray? = if (trimmed.startsWith("[")) {
            JSONArray(trimmed)
        } else {
            val root = JSONObject(trimmed)
            root.optJSONArray("history") ?: root.optJSONArray("data")
        }
        val pts = ArrayList<DataPoint>()
        if (arr != null) {
            for (i in 0 until arr.length()) {
                val item = arr.optJSONObject(i) ?: continue
                val dateField = item.opt("date") ?: item.opt("timestamp")
                val day = when (dateField) {
                    is String -> parseIsoDay(dateField) ?: dateField.toLongOrNull()?.let { BenchmarkMath.floorDiv(it, DAY_SECS) }
                    is Number -> BenchmarkMath.floorDiv(dateField.toLong(), DAY_SECS)
                    else -> null
                } ?: continue
                val value = parseFinite(item.opt(gpu))
                    ?: parseFinite(item.optJSONObject("prices")?.opt(gpu))
                    ?: parseFinite(item.opt("price"))
                if (value != null) pts.add(DataPoint(day, value))
            }
        }
        if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("no United Compute observations for $gpu"))
        else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
    } catch (e: JSONException) {
        FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
    }

    /** Parses MemoryIndex.io JSON (`/history/{contract}` or snapshot prices list). */
    fun parseMemoryIndex(body: String, contract: String, fetchedAtMs: Long): FetchResult<SeriesHistory> = try {
        val root = JSONObject(body)
        val pts = ArrayList<DataPoint>()
        val hist = root.optJSONArray("history")
        if (hist != null) {
            for (i in 0 until hist.length()) {
                val item = hist.optJSONObject(i) ?: continue
                val day = optStringNonBlank(item, "date")?.let(::parseIsoDay) ?: continue
                val value = parseFinite(item.opt("price"))
                    ?: parseFinite(item.opt("spot"))
                    ?: parseFinite(item.opt("value"))
                if (value != null) pts.add(DataPoint(day, value))
            }
        }
        if (pts.isEmpty()) {
            val items = root.optJSONArray("prices") ?: root.optJSONArray("contracts")
            if (items != null) {
                for (i in 0 until items.length()) {
                    val item = items.optJSONObject(i) ?: continue
                    val id = optStringNonBlank(item, "id") ?: optStringNonBlank(item, "contract")
                    if (id != contract) continue
                    val day = (optStringNonBlank(item, "updated") ?: optStringNonBlank(item, "date"))
                        ?.let(::parseIsoDay) ?: BenchmarkMath.floorDiv(fetchedAtMs, BenchmarkMath.DAY_MS)
                    val value = parseFinite(item.opt("price")) ?: parseFinite(item.opt("spot"))
                    if (value != null) pts.add(DataPoint(day, value))
                }
            }
        }
        if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("MemoryIndex contract '$contract' not found"))
        else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
    } catch (e: JSONException) {
        FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
    }

    /** Parses official FRED API v2 JSON (`api.stlouisfed.org/fred/series/observations?...&file_type=json`). NEVER scrapes `fredgraph.csv`. */
    fun parseFredJson(body: String, fetchedAtMs: Long): FetchResult<SeriesHistory> {
        return try {
            val root = JSONObject(body)
            val obs = root.optJSONArray("observations")
                ?: return FetchResult.Err(FetchError.Parse("missing FRED observations"))
            val pts = ArrayList<DataPoint>(obs.length())
            for (i in 0 until obs.length()) {
                val row = obs.optJSONObject(i) ?: continue
                val day = optStringNonBlank(row, "date")?.let(::parseIsoDay) ?: continue
                val value = parseFinite(row.opt("value")) ?: continue
                pts.add(DataPoint(day, value))
            }
            if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("empty FRED observations"))
            else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
        } catch (e: JSONException) {
            FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
        }
    }

    /** Parses U.S. EIA API v2 JSON (`api.eia.gov/v2/...`). */
    fun parseEiaV2(body: String, fetchedAtMs: Long): FetchResult<SeriesHistory> {
        return try {
            val root = JSONObject(body)
            val data = root.optJSONObject("response")?.optJSONArray("data")
                ?: return FetchResult.Err(FetchError.Parse("missing EIA response.data"))
            val pts = ArrayList<DataPoint>(data.length())
            for (i in 0 until data.length()) {
                val row = data.optJSONObject(i) ?: continue
                val period = optStringNonBlank(row, "period") ?: continue
                val day = parseIsoDay(period) ?: parseYearMonth(period) ?: continue
                val value = parseFinite(row.opt("value")) ?: continue
                pts.add(DataPoint(day, value))
            }
            if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("empty EIA v2 observations"))
            else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
        } catch (e: JSONException) {
            FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
        }
    }

    /** Parses Ornn OCPI GPU transacted index JSON (`api.ornnai.com/api/gpu/...`). */
    fun parseOrnnOcpi(body: String, fetchedAtMs: Long): FetchResult<SeriesHistory> {
        return try {
            val trimmed = body.trim()
            val rows: JSONArray = if (trimmed.startsWith("[")) {
                JSONArray(trimmed)
            } else {
                JSONObject(trimmed).optJSONArray("data")
                    ?: return FetchResult.Err(FetchError.Parse("missing Ornn data array"))
            }
            val pts = ArrayList<DataPoint>(rows.length())
            for (i in 0 until rows.length()) {
                val row = rows.optJSONObject(i) ?: continue
                val day = (optStringNonBlank(row, "date") ?: optStringNonBlank(row, "timestamp"))
                    ?.let(::parseIsoDay) ?: continue
                val value = parseFinite(row.opt("price"))
                    ?: parseFinite(row.opt("ocpi"))
                    ?: parseFinite(row.opt("value"))
                if (value != null) pts.add(DataPoint(day, value))
            }
            if (pts.isEmpty()) FetchResult.Err(FetchError.Parse("empty Ornn OCPI observations"))
            else FetchResult.Ok(SeriesHistory.fromUnsorted(pts, fetchedAtMs))
        } catch (e: JSONException) {
            FetchResult.Err(FetchError.Parse(e.message ?: "invalid JSON"))
        }
    }
}
