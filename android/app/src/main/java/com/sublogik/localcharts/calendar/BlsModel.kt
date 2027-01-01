package com.sublogik.localcharts.calendar

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.time.LocalDate
import java.util.Locale
import kotlin.math.abs
import kotlin.math.pow
import kotlin.math.round

/** Official keyless U.S. Bureau of Labor Statistics Public Data API v1 endpoint. */
const val BLS_API_V1_URL: String = "https://api.bls.gov/publicAPI/v1/timeseries/data/"

const val BLS_MIN_YEAR: Int = 1900
const val BLS_MAX_YEAR: Int = 2200
private const val BLS_SPARKLINE_POINTS: Int = 12
private const val BLS_ZERO_DENOMINATOR_EPS: Double = 1e-12

/** The four market-moving U.S. BLS release families supported for in-app breakdowns. */
enum class BlsReport {
    CPI,
    EMPLOYMENT,
    PPI,
    JOLTS;

    /** Curated BLS series specifications fetched in one single POST (<= 25 series v1 limit). */
    fun specs(): List<BlsSeriesSpec> = when (this) {
        CPI -> CPI_SPECS
        EMPLOYMENT -> EMPLOYMENT_SPECS
        PPI -> PPI_SPECS
        JOLTS -> JOLTS_SPECS
    }

    /**
     * Builds the BLS v1 JSON POST body covering 3 calendar years ending at [endYear]
     * (`endYear - 2 .. endYear`), supplying 24+ months for YoY and 12-month sparklines while
     * staying well within BLS v1's 10-year and 25-series limits.
     */
    fun requestBody(endYear: Int): String {
        val clampedEnd = endYear.coerceIn(BLS_MIN_YEAR + 2, BLS_MAX_YEAR)
        val startYear = (clampedEnd - 2).coerceAtLeast(BLS_MIN_YEAR)
        val ids = JSONArray()
        for (spec in specs()) ids.put(spec.seriesId)
        return JSONObject()
            .put("seriesid", ids)
            .put("startyear", startYear.toString())
            .put("endyear", clampedEnd.toString())
            .toString()
    }

    companion object {
        fun fromNameOrNull(name: String?): BlsReport? =
            if (name == null) null else entries.firstOrNull { it.name == name }
    }
}

/**
 * Matches a calendar release to its BLS breakdown family. Strictly limited to U.S. releases
 * (`country == "us"`) and excludes private / non-BLS releases (ADP, BEA PCE/GDP, DOL claims, FOMC).
 */
fun matchBlsReport(event: EconomicEvent): BlsReport? {
    if (!event.country.equals("us", ignoreCase = true)) return null
    val report = ReportFamily.of(event.name)
    if (report != null) {
        return when (report) {
            ReportFamily.CPI -> BlsReport.CPI
            ReportFamily.PAYROLLS, ReportFamily.UNEMPLOYMENT, ReportFamily.EARNINGS -> BlsReport.EMPLOYMENT
            ReportFamily.PPI -> BlsReport.PPI
            ReportFamily.OPENINGS -> BlsReport.JOLTS
            ReportFamily.FOMC,
            ReportFamily.CLAIMS,
            ReportFamily.PCE,
            ReportFamily.GDP,
            ReportFamily.RETAIL_SALES,
            ReportFamily.PMI,
            ReportFamily.ADP,
            ReportFamily.CONFIDENCE,
            ReportFamily.HOUSING,
            ReportFamily.OIL -> null
        }
    }
    val padded = padAsciiWords(event.name)
    fun has(vararg needles: String): Boolean = needles.any { padded.contains(it) }
    return when {
        has(
            " labor force participation ",
            " participation rate ",
            " average weekly hours ",
            " u6 unemployment ",
            " u 6 unemployment "
        ) -> BlsReport.EMPLOYMENT
        has(" jolts ") -> BlsReport.JOLTS
        else -> null
    }
}

/** Semantic component grouping for rendering BLS breakdowns cleanly. */
enum class BlsGroup {
    HEADLINE,
    HOUSING_SHELTER,
    GOODS_SERVICES,
    PAYROLLS,
    HOUSEHOLD_SURVEY,
    WAGES_HOURS,
    COMPONENTS,
    DEMAND_TURNOVER
}

/** Stable identifier for every curated BLS component row so the UI localizes each label cleanly. */
enum class BlsCategory(val group: BlsGroup) {
    // CPI
    CPI_ALL_ITEMS(BlsGroup.HEADLINE),
    CPI_CORE(BlsGroup.HEADLINE),
    CPI_SHELTER(BlsGroup.HOUSING_SHELTER),
    CPI_OER(BlsGroup.HOUSING_SHELTER),
    CPI_RENT(BlsGroup.HOUSING_SHELTER),
    CPI_FOOD(BlsGroup.GOODS_SERVICES),
    CPI_ENERGY(BlsGroup.GOODS_SERVICES),
    CPI_SERVICES_EX_ENERGY(BlsGroup.GOODS_SERVICES),
    CPI_USED_VEHICLES(BlsGroup.GOODS_SERVICES),
    CPI_NEW_VEHICLES(BlsGroup.GOODS_SERVICES),
    CPI_MEDICAL_CARE(BlsGroup.GOODS_SERVICES),
    // Employment Situation
    EMP_TOTAL_NONFARM(BlsGroup.PAYROLLS),
    EMP_TOTAL_PRIVATE(BlsGroup.PAYROLLS),
    EMP_MANUFACTURING(BlsGroup.PAYROLLS),
    EMP_HEALTH_CARE(BlsGroup.PAYROLLS),
    EMP_LEISURE_HOSPITALITY(BlsGroup.PAYROLLS),
    EMP_GOVERNMENT(BlsGroup.PAYROLLS),
    EMP_UNEMPLOYMENT_U3(BlsGroup.HOUSEHOLD_SURVEY),
    EMP_UNDEREMPLOYMENT_U6(BlsGroup.HOUSEHOLD_SURVEY),
    EMP_PARTICIPATION_RATE(BlsGroup.HOUSEHOLD_SURVEY),
    EMP_AVERAGE_HOURLY_EARNINGS(BlsGroup.WAGES_HOURS),
    EMP_AVERAGE_WEEKLY_HOURS(BlsGroup.WAGES_HOURS),
    // PPI
    PPI_FINAL_DEMAND(BlsGroup.HEADLINE),
    PPI_CORE_EX_FOOD_ENERGY(BlsGroup.HEADLINE),
    PPI_CORE_EX_FOOD_ENERGY_TRADE(BlsGroup.HEADLINE),
    PPI_GOODS(BlsGroup.COMPONENTS),
    PPI_SERVICES(BlsGroup.COMPONENTS),
    PPI_TRADE_SERVICES(BlsGroup.COMPONENTS),
    PPI_ENERGY(BlsGroup.COMPONENTS),
    // JOLTS
    JOLTS_OPENINGS(BlsGroup.DEMAND_TURNOVER),
    JOLTS_OPENINGS_RATE(BlsGroup.DEMAND_TURNOVER),
    JOLTS_HIRES(BlsGroup.DEMAND_TURNOVER),
    JOLTS_QUITS_RATE(BlsGroup.DEMAND_TURNOVER),
    JOLTS_LAYOFFS(BlsGroup.DEMAND_TURNOVER)
}

/** How a BLS series' values, MoM/YoY deltas and 12-month sparkline are computed and formatted. */
enum class BlsSeriesKind {
    /** Price index level (CPI, PPI): MoM and YoY are % changes; sparkline is MoM %. */
    INDEX,
    /** Payroll employment level in thousands (CES): MoM/YoY are deltas in K/M; sparkline is MoM K. */
    PAYROLLS_LEVEL,
    /** Percentage rate (U-3, U-6, LFPR, JOLTS rates): latest is %, MoM/YoY are pp; sparkline is level. */
    RATE,
    /** Hourly earnings in USD (`CES0500000003`): MoM and YoY are % changes; sparkline is MoM %. */
    WAGE,
    /** Weekly hours (`CES0500000002`): latest is hours, MoM/YoY are hour deltas; sparkline is level. */
    HOURS,
    /** Count in thousands (JOLTS Openings, Hires, Layoffs): latest is K/M, MoM/YoY deltas; sparkline is level. */
    COUNT_THOUSANDS
}

/** Static definition of one BLS time series inside a [BlsReport]. */
data class BlsSeriesSpec(
    val seriesId: String,
    val category: BlsCategory,
    val kind: BlsSeriesKind,
    val headline: Boolean
)

private val CPI_SPECS: List<BlsSeriesSpec> = listOf(
    BlsSeriesSpec("CUSR0000SA0", BlsCategory.CPI_ALL_ITEMS, BlsSeriesKind.INDEX, headline = true),
    BlsSeriesSpec("CUSR0000SA0L1E", BlsCategory.CPI_CORE, BlsSeriesKind.INDEX, headline = true),
    BlsSeriesSpec("CUSR0000SAH1", BlsCategory.CPI_SHELTER, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("CUSR0000SEHC", BlsCategory.CPI_OER, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("CUSR0000SEHA", BlsCategory.CPI_RENT, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("CUSR0000SAF1", BlsCategory.CPI_FOOD, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("CUSR0000SA0E", BlsCategory.CPI_ENERGY, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("CUSR0000SASLE", BlsCategory.CPI_SERVICES_EX_ENERGY, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("CUSR0000SETA02", BlsCategory.CPI_USED_VEHICLES, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("CUSR0000SETA01", BlsCategory.CPI_NEW_VEHICLES, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("CUSR0000SAM", BlsCategory.CPI_MEDICAL_CARE, BlsSeriesKind.INDEX, headline = false)
)

private val EMPLOYMENT_SPECS: List<BlsSeriesSpec> = listOf(
    BlsSeriesSpec("CES0000000001", BlsCategory.EMP_TOTAL_NONFARM, BlsSeriesKind.PAYROLLS_LEVEL, headline = true),
    BlsSeriesSpec("CES0500000001", BlsCategory.EMP_TOTAL_PRIVATE, BlsSeriesKind.PAYROLLS_LEVEL, headline = false),
    BlsSeriesSpec("CES3000000001", BlsCategory.EMP_MANUFACTURING, BlsSeriesKind.PAYROLLS_LEVEL, headline = false),
    BlsSeriesSpec("CES6562000001", BlsCategory.EMP_HEALTH_CARE, BlsSeriesKind.PAYROLLS_LEVEL, headline = false),
    BlsSeriesSpec("CES7000000001", BlsCategory.EMP_LEISURE_HOSPITALITY, BlsSeriesKind.PAYROLLS_LEVEL, headline = false),
    BlsSeriesSpec("CES9000000001", BlsCategory.EMP_GOVERNMENT, BlsSeriesKind.PAYROLLS_LEVEL, headline = false),
    BlsSeriesSpec("LNS14000000", BlsCategory.EMP_UNEMPLOYMENT_U3, BlsSeriesKind.RATE, headline = true),
    BlsSeriesSpec("LNS13327709", BlsCategory.EMP_UNDEREMPLOYMENT_U6, BlsSeriesKind.RATE, headline = false),
    BlsSeriesSpec("LNS11300000", BlsCategory.EMP_PARTICIPATION_RATE, BlsSeriesKind.RATE, headline = false),
    BlsSeriesSpec("CES0500000003", BlsCategory.EMP_AVERAGE_HOURLY_EARNINGS, BlsSeriesKind.WAGE, headline = true),
    BlsSeriesSpec("CES0500000002", BlsCategory.EMP_AVERAGE_WEEKLY_HOURS, BlsSeriesKind.HOURS, headline = false)
)

private val PPI_SPECS: List<BlsSeriesSpec> = listOf(
    BlsSeriesSpec("WPSFD4", BlsCategory.PPI_FINAL_DEMAND, BlsSeriesKind.INDEX, headline = true),
    BlsSeriesSpec("WPSFD49104", BlsCategory.PPI_CORE_EX_FOOD_ENERGY, BlsSeriesKind.INDEX, headline = true),
    BlsSeriesSpec("WPSFD49116", BlsCategory.PPI_CORE_EX_FOOD_ENERGY_TRADE, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("WPSFD41", BlsCategory.PPI_GOODS, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("WPSFD42", BlsCategory.PPI_SERVICES, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("WPSFD423", BlsCategory.PPI_TRADE_SERVICES, BlsSeriesKind.INDEX, headline = false),
    BlsSeriesSpec("WPSFD412", BlsCategory.PPI_ENERGY, BlsSeriesKind.INDEX, headline = false)
)

private val JOLTS_SPECS: List<BlsSeriesSpec> = listOf(
    BlsSeriesSpec("JTS000000000000000JOL", BlsCategory.JOLTS_OPENINGS, BlsSeriesKind.COUNT_THOUSANDS, headline = true),
    BlsSeriesSpec("JTS000000000000000JOR", BlsCategory.JOLTS_OPENINGS_RATE, BlsSeriesKind.RATE, headline = false),
    BlsSeriesSpec("JTS000000000000000HIL", BlsCategory.JOLTS_HIRES, BlsSeriesKind.COUNT_THOUSANDS, headline = false),
    BlsSeriesSpec("JTS000000000000000QUR", BlsCategory.JOLTS_QUITS_RATE, BlsSeriesKind.RATE, headline = true),
    BlsSeriesSpec("JTS000000000000000LDL", BlsCategory.JOLTS_LAYOFFS, BlsSeriesKind.COUNT_THOUSANDS, headline = false)
)

/** One monthly observation from a BLS time series. */
data class MonthPoint(
    val year: Int,
    /** Calendar month `1..12`. */
    val month: Int,
    val value: Double
) : Comparable<MonthPoint> {
    override fun compareTo(other: MonthPoint): Int {
        val cmp = year.compareTo(other.year)
        return if (cmp != 0) cmp else month.compareTo(other.month)
    }
}

/** One parsed BLS series with its chronological monthly observations (`M01..M12` only). */
data class BlsSeries(
    val spec: BlsSeriesSpec,
    val points: List<MonthPoint>
) {
    fun visiblePoints(report: BlsReport, replayCutoffMs: Long?): List<MonthPoint> {
        if (replayCutoffMs == null) return points
        return points.takeWhile { pt ->
            BlsMath.earliestSafeReleaseMs(report, pt.year, pt.month) <= replayCutoffMs
        }
    }

    fun metrics(report: BlsReport, replayCutoffMs: Long? = null): BlsRowMetrics {
        val visible = visiblePoints(report, replayCutoffMs)
        val latest = visible.lastOrNull()
        val mom = if (latest != null && visible.size >= 2) {
            val prev = visible[visible.size - 2]
            if (BlsMath.isConsecutiveMonth(prev, latest)) {
                BlsMath.change(spec.kind, prev.value, latest.value)
            } else {
                null
            }
        } else {
            null
        }
        val yoy = if (latest != null) {
            val targetYear = latest.year - 1
            val targetMonth = latest.month
            val priorYear = visible.firstOrNull { it.year == targetYear && it.month == targetMonth }
            if (priorYear != null) BlsMath.change(spec.kind, priorYear.value, latest.value) else null
        } else {
            null
        }
        val sparkline = BlsMath.sparklineValues(spec.kind, visible)
        return BlsRowMetrics(spec, latest, mom, yoy, sparkline)
    }
}

/** Computed display metrics for one BLS component row. */
data class BlsRowMetrics(
    val spec: BlsSeriesSpec,
    val latest: MonthPoint?,
    val mom: Double?,
    val yoy: Double?,
    val sparkline: List<Double>
) {
    /** First column figure (`MoM` for CPI/PPI/Payrolls/Wage, `Latest` for Rate/Hours/Count). */
    fun primaryText(): String = when (spec.kind) {
        BlsSeriesKind.INDEX, BlsSeriesKind.WAGE -> BlsMath.formatSignedPercent(mom)
        BlsSeriesKind.PAYROLLS_LEVEL -> BlsMath.formatSignedThousands(mom)
        BlsSeriesKind.RATE -> latest?.takeIf { it.value.isFinite() }
            ?.let { String.format(Locale.US, "%.1f%%", it.value) } ?: "—"
        BlsSeriesKind.HOURS -> latest?.takeIf { it.value.isFinite() }
            ?.let { String.format(Locale.US, "%.1fh", it.value) } ?: "—"
        BlsSeriesKind.COUNT_THOUSANDS -> latest?.takeIf { it.value.isFinite() }
            ?.let { BlsMath.formatLevelThousands(it.value) } ?: "—"
    }

    /** YoY figure shown in the second value column. */
    fun yoyText(): String = when (spec.kind) {
        BlsSeriesKind.INDEX, BlsSeriesKind.WAGE -> BlsMath.formatSignedPercent(yoy)
        BlsSeriesKind.PAYROLLS_LEVEL, BlsSeriesKind.COUNT_THOUSANDS -> BlsMath.formatSignedThousands(yoy)
        BlsSeriesKind.RATE -> BlsMath.formatSignedPp(yoy)
        BlsSeriesKind.HOURS -> BlsMath.formatSignedHours(yoy)
    }

    /** Latest raw observation formatted with its native unit. */
    fun latestRawText(): String {
        val pt = latest?.takeIf { it.value.isFinite() } ?: return "—"
        return when (spec.kind) {
            BlsSeriesKind.INDEX -> String.format(Locale.US, "%.1f", pt.value)
            BlsSeriesKind.PAYROLLS_LEVEL, BlsSeriesKind.COUNT_THOUSANDS -> BlsMath.formatLevelThousands(pt.value)
            BlsSeriesKind.RATE -> String.format(Locale.US, "%.1f%%", pt.value)
            BlsSeriesKind.WAGE -> String.format(Locale.US, "$%.2f", pt.value)
            BlsSeriesKind.HOURS -> String.format(Locale.US, "%.1fh", pt.value)
        }
    }

    /** MoM change formatted with its native unit. */
    fun momText(): String = when (spec.kind) {
        BlsSeriesKind.INDEX, BlsSeriesKind.WAGE -> BlsMath.formatSignedPercent(mom)
        BlsSeriesKind.PAYROLLS_LEVEL, BlsSeriesKind.COUNT_THOUSANDS -> BlsMath.formatSignedThousands(mom)
        BlsSeriesKind.RATE -> BlsMath.formatSignedPp(mom)
        BlsSeriesKind.HOURS -> BlsMath.formatSignedHours(mom)
    }
}

/** Full parsed BLS report breakdown holding every curated series in display order. */
data class BlsBreakdown(
    val report: BlsReport,
    val series: List<BlsSeries>
) {
    fun rows(replayCutoffMs: Long? = null): List<BlsRowMetrics> =
        series.map { it.metrics(report, replayCutoffMs) }

    fun latestPeriod(replayCutoffMs: Long? = null): Pair<Int, Int>? =
        series
            .mapNotNull { s -> s.visiblePoints(report, replayCutoffMs).lastOrNull() }
            .maxOrNull()
            ?.let { it.year to it.month }
}

/** Errors returned while fetching or parsing a BLS breakdown. */
sealed class BlsError {
    /** BLS v1 daily IP request limit or HTTP 429 was hit. */
    data object RateLimited : BlsError()
    /** Network or HTTP failure, or BLS error message. */
    data class Fetch(val message: String) : BlsError()
    /** Unparseable JSON or no usable monthly observations. */
    data object Unreadable : BlsError()
}

sealed class BlsResult {
    data class Ok(val breakdown: BlsBreakdown) : BlsResult()
    data class Err(val error: BlsError) : BlsResult()
}

/** Pure math, formatting, and publication lag helpers for BLS breakdowns. */
object BlsMath {
    fun monthIndex(year: Int, month: Int): Int = year * 12 + (month - 1)

    fun isConsecutiveMonth(prev: MonthPoint, cur: MonthPoint): Boolean =
        monthIndex(cur.year, cur.month) - monthIndex(prev.year, prev.month) == 1

    /**
     * Computes MoM or YoY change with strict NaN/Inf/zero-denominator guards.
     */
    fun change(kind: BlsSeriesKind, earlier: Double, later: Double): Double? {
        if (!earlier.isFinite() || !later.isFinite()) return null
        val result = when (kind) {
            BlsSeriesKind.INDEX, BlsSeriesKind.WAGE -> {
                if (abs(earlier) < BLS_ZERO_DENOMINATOR_EPS) return null
                ((later - earlier) / earlier) * 100.0
            }
            BlsSeriesKind.PAYROLLS_LEVEL,
            BlsSeriesKind.RATE,
            BlsSeriesKind.HOURS,
            BlsSeriesKind.COUNT_THOUSANDS -> later - earlier
        }
        return result.takeIf { it.isFinite() }
    }

    /** Up to 12 chronological finite points for inline sparklines. */
    fun sparklineValues(kind: BlsSeriesKind, points: List<MonthPoint>): List<Double> {
        val values = when (kind) {
            BlsSeriesKind.INDEX, BlsSeriesKind.WAGE, BlsSeriesKind.PAYROLLS_LEVEL -> {
                val out = ArrayList<Double>(points.size)
                for (i in 1 until points.size) {
                    val prev = points[i - 1]
                    val cur = points[i]
                    if (isConsecutiveMonth(prev, cur)) {
                        change(kind, prev.value, cur.value)?.let { out.add(it) }
                    }
                }
                out
            }
            BlsSeriesKind.RATE, BlsSeriesKind.HOURS, BlsSeriesKind.COUNT_THOUSANDS ->
                points.mapNotNull { it.value.takeIf(Double::isFinite) }
        }
        return if (values.size > BLS_SPARKLINE_POINTS) {
            values.subList(values.size - BLS_SPARKLINE_POINTS, values.size)
        } else {
            values
        }
    }

    /**
     * Conservative UTC timestamp by which a BLS monthly observation for `(year, month)` is
     * guaranteed to have been published (prevents replay leaks).
     */
    fun earliestSafeReleaseMs(report: BlsReport, year: Int, month: Int): Long {
        val clampedYear = year.coerceIn(BLS_MIN_YEAR, BLS_MAX_YEAR)
        val clampedMonth = month.coerceIn(1, 12)
        val (lagMonths, safeDay) = when (report) {
            BlsReport.EMPLOYMENT -> 1 to 8
            BlsReport.CPI -> 1 to 16
            BlsReport.PPI -> 1 to 17
            BlsReport.JOLTS -> 2 to 10
        }
        val total = clampedYear * 12 + (clampedMonth - 1) + lagMonths
        val relYear = Math.floorDiv(total, 12)
        val relMonth = Math.floorMod(total, 12) + 1
        return LocalDate.of(relYear, relMonth, safeDay).toEpochDay() * CalendarClock.DAY_MS
    }

    private fun normalizeZero(value: Double, decimals: Int): Double {
        val scale = 10.0.pow(decimals)
        return if (round(value * scale) == 0.0) 0.0 else value
    }

    fun formatSignedPercent(value: Double?): String {
        if (value == null || !value.isFinite()) return "—"
        val v = normalizeZero(value, 1)
        return if (v > 0.0) String.format(Locale.US, "+%.1f%%", v)
        else String.format(Locale.US, "%.1f%%", v)
    }

    fun formatSignedPp(value: Double?): String {
        if (value == null || !value.isFinite()) return "—"
        val v = normalizeZero(value, 1)
        return if (v > 0.0) String.format(Locale.US, "+%.1f pp", v)
        else String.format(Locale.US, "%.1f pp", v)
    }

    fun formatSignedHours(value: Double?): String {
        if (value == null || !value.isFinite()) return "—"
        val v = normalizeZero(value, 1)
        return if (v > 0.0) String.format(Locale.US, "+%.1fh", v)
        else String.format(Locale.US, "%.1fh", v)
    }

    fun formatLevelThousands(thousands: Double): String {
        if (!thousands.isFinite()) return "—"
        return if (abs(thousands) >= 1_000.0) {
            String.format(Locale.US, "%.2fM", thousands / 1_000.0)
        } else {
            String.format(Locale.US, "%.0fK", thousands)
        }
    }

    fun formatSignedThousands(value: Double?): String {
        if (value == null || !value.isFinite()) return "—"
        val rounded = round(value)
        if (rounded == 0.0) return "0K"
        val sign = if (rounded > 0.0) "+" else "-"
        val magnitude = abs(rounded)
        return if (magnitude >= 1_000.0) {
            String.format(Locale.US, "%s%.2fM", sign, magnitude / 1_000.0)
        } else {
            String.format(Locale.US, "%s%.0fK", sign, magnitude)
        }
    }
}

/** Pure JSON parser for BLS Public Data API v1 responses. */
object BlsParser {
    fun parseResponse(report: BlsReport, body: String): BlsResult {
        val root = try {
            JSONObject(body)
        } catch (_: JSONException) {
            return BlsResult.Err(BlsError.Unreadable)
        }
        val status = root.optNonNullString("status").orEmpty()
        val messages = readMessages(root.optJSONArray("message"))
        val rateLimitedMessage = messages.any(::isRateLimitMessage)
        if (status != "REQUEST_SUCCEEDED") {
            return when {
                rateLimitedMessage -> BlsResult.Err(BlsError.RateLimited)
                messages.isNotEmpty() -> BlsResult.Err(BlsError.Fetch(messages.joinToString("; ")))
                else -> BlsResult.Err(BlsError.Unreadable)
            }
        }

        val seriesArray = root.optJSONObject("Results")?.optJSONArray("series")
        val byId = HashMap<String, List<MonthPoint>>()
        if (seriesArray != null) {
            for (i in 0 until seriesArray.length()) {
                val item = seriesArray.optJSONObject(i) ?: continue
                val seriesId = item.optNonNullString("seriesID")?.trim().orEmpty()
                if (seriesId.isEmpty()) continue
                val data = item.optJSONArray("data") ?: continue
                val byMonth = HashMap<Pair<Int, Int>, Double>()
                for (j in 0 until data.length()) {
                    val datum = data.optJSONObject(j) ?: continue
                    val month = parseMonthlyPeriod(datum.optNonNullString("period").orEmpty()) ?: continue
                    val year = datum.optNonNullString("year")?.trim()?.toIntOrNull() ?: continue
                    if (year !in BLS_MIN_YEAR..BLS_MAX_YEAR) continue
                    val value = datum.optNonNullString("value")?.trim()?.toDoubleOrNull() ?: continue
                    if (!value.isFinite()) continue
                    val key = year to month
                    if (!byMonth.containsKey(key)) {
                        byMonth[key] = value
                    }
                }
                val points = byMonth.entries
                    .map { (ym, v) -> MonthPoint(ym.first, ym.second, v) }
                    .sorted()
                byId[seriesId] = points
            }
        }

        val orderedSeries = report.specs().map { spec ->
            BlsSeries(spec = spec, points = byId[spec.seriesId].orEmpty())
        }
        val hasAnyData = orderedSeries.any { it.points.isNotEmpty() }
        if (!hasAnyData) {
            return if (rateLimitedMessage) BlsResult.Err(BlsError.RateLimited)
            else BlsResult.Err(BlsError.Unreadable)
        }
        return BlsResult.Ok(BlsBreakdown(report = report, series = orderedSeries))
    }

    /** Accepts strictly `M01..M12`; rejects `M13` (annual average), quarterly (`Q01`), etc. */
    internal fun parseMonthlyPeriod(period: String): Int? {
        val trimmed = period.trim()
        if (trimmed.length != 3 || trimmed[0] != 'M') return null
        if (!trimmed[1].isDigit() || !trimmed[2].isDigit()) return null
        val month = trimmed.substring(1).toIntOrNull() ?: return null
        return month.takeIf { it in 1..12 }
    }

    private fun readMessages(array: JSONArray?): List<String> {
        if (array == null) return emptyList()
        val out = ArrayList<String>(array.length())
        for (i in 0 until array.length()) {
            if (array.isNull(i)) continue
            val s = (array.opt(i) as? String)?.trim().orEmpty()
            if (s.isNotEmpty()) out.add(s)
        }
        return out
    }

    private fun JSONObject.optNonNullString(key: String): String? {
        if (isNull(key)) return null
        return opt(key) as? String
    }

    private fun isRateLimitMessage(message: String): Boolean {
        val lower = message.lowercase(Locale.ROOT)
        return "threshold" in lower ||
            "daily limit" in lower ||
            "rate limit" in lower ||
            "too many requests" in lower ||
            "quota" in lower
    }
}

/**
 * Returns true when a matching U.S. BLS release in [events] published within the last
 * [windowMs] (default 45 minutes), activating the 1-minute post-release BLS cache refresh cadence.
 */
fun inBlsPostReleaseWindow(
    events: List<EconomicEvent>,
    report: BlsReport,
    nowMs: Long,
    windowMs: Long = 45 * 60_000L
): Boolean = events.any { event ->
    event.exactTime &&
        matchBlsReport(event) == report &&
        event.atMs <= nowMs &&
        nowMs - event.atMs <= windowMs
}
