package com.sublogik.localcharts.benchmarks

import java.time.LocalDate
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlin.math.abs
import kotlin.math.roundToInt

/** One series prepared for multi-series normalized `%` comparison overlay in Graph view. */
internal data class NormalizedSeries(
    val id: String,
    val label: String,
    val points: List<DataPoint>,
    val latestPct: Double?
)

/**
 * Pure historical evolution math, downsampling, normalized overlays, and formula spread evaluation.
 *
 * Guarantees zero NaN/Inf across every output, cadence-aware horizon gating (`7D = null` on
 * monthly data), tightened inception tolerance, and clean minus/zero formatting.
 */
internal object BenchmarkMath {
    const val DAY_SECS: Long = 86_400L
    const val DAY_MS: Long = 86_400_000L

    /** Howard Hinnant's civil-to-days algorithm (UTC Gregorian day since 1970-01-01). */
    fun daysFromCivil(year: Int, month: Int, day: Int): Long {
        val y = year.toLong() - if (month <= 2) 1L else 0L
        val era = (if (y >= 0) y else y - 399L) / 400L
        val yoe = y - era * 400L
        val m = month.toLong()
        val doy = (153L * (m + if (m > 2L) -3L else 9L) + 2L) / 5L + day.toLong() - 1L
        val doe = yoe * 365L + yoe / 4L - yoe / 100L + doy
        return era * 146_097L + doe - 719_468L
    }

    /** Howard Hinnant's days-to-civil algorithm: returns `(year, month, day)`. */
    fun civilFromDays(days: Long): Triple<Int, Int, Int> {
        val z = days + 719_468L
        val era = (if (z >= 0) z else z - 146_096L) / 146_097L
        val doe = z - era * 146_097L
        val yoe = (doe - doe / 1_460L + doe / 36_524L - doe / 146_096L) / 365L
        val y = yoe + era * 400L
        val doy = doe - (365L * yoe + yoe / 4L - yoe / 100L)
        val mp = (5L * doy + 2L) / 153L
        val d = doy - (153L * mp + 2L) / 5L + 1L
        val m = mp + if (mp < 10L) 3L else -9L
        val year = y + if (m <= 2L) 1L else 0L
        return Triple(year.toInt(), m.toInt(), d.toInt())
    }

    fun floorDiv(a: Long, b: Long): Long = Math.floorDiv(a, b)

    fun formatIsoDay(day: Long): String {
        val (y, m, d) = civilFromDays(day)
        return String.format(Locale.US, "%04d-%02d-%02d", y, m, d)
    }

    fun formatShortDay(day: Long, locale: Locale = Locale.getDefault()): String {
        val (y, m, d) = civilFromDays(day)
        return try {
            val date = LocalDate.of(y, m, d)
            DateTimeFormatter.ofPattern("MMM d, yyyy", locale).format(date)
        } catch (_: Throwable) {
            formatIsoDay(day)
        }
    }

    /**
     * Maximum allowable gap (in days) between the exact target date and the observation used for
     * comparison. Prevents a short history from falsely populating a longer horizon.
     */
    fun toleranceDays(cadence: Cadence, horizonDays: Long): Long = when (cadence) {
        Cadence.LIVE, Cadence.DAILY -> when {
            horizonDays <= 14L -> 3L
            horizonDays <= 95L -> 7L
            else -> 15L
        }
        Cadence.WEEKLY -> if (horizonDays <= 14L) 3L else 10L
        Cadence.MONTHLY -> 22L
    }

    /**
     * Computes evolution across all 10 horizons (`7D..10Y`, `All`).
     * - Monthly series return `null` for `7D`.
     * - If series inception is newer than `latest.day - horizonDays + tolerance`, returns `null`.
     * - Never produces `NaN` or `Inf` (zero base returns `null`).
     */
    fun computeEvolution(history: SeriesHistory, cadence: Cadence): Evolution {
        val latest = history.latest() ?: return Evolution.EMPTY
        if (!latest.value.isFinite() || history.points.size < 2) return Evolution.EMPTY
        val earliest = history.earliest() ?: return Evolution.EMPTY

        val out = MutableList<Double?>(Horizon.entries.size) { null }
        for (horizon in Horizon.entries) {
            if (!cadence.supportsHorizon(horizon)) continue
            val days = horizon.days
            val base: DataPoint? = if (days == null) {
                earliest.takeIf { it.day < latest.day }
            } else {
                val target = latest.day - days
                val tol = toleranceDays(cadence, days)
                if (earliest.day > target + tol) null
                else findReferencePoint(history.points, target, tol, latest.day)
            }
            if (base != null) {
                val pct = pctChange(base.value, latest.value)
                if (pct != null) out[horizon.ordinal] = pct
            }
        }
        return Evolution(out)
    }

    private fun findReferencePoint(
        points: List<DataPoint>,
        targetDay: Long,
        tolDays: Long,
        latestDay: Long
    ): DataPoint? {
        val idx = upperBound(points, targetDay)
        val before = if (idx > 0) points[idx - 1] else null
        val after = points.getOrNull(idx)?.takeIf { it.day < latestDay }
        if (before != null && targetDay - before.day <= tolDays) return before
        if (after != null && after.day - targetDay <= tolDays) return after
        return null
    }

    /** First index where `points[i].day > targetDay`. */
    private fun upperBound(points: List<DataPoint>, targetDay: Long): Int {
        var lo = 0
        var hi = points.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (points[mid].day <= targetDay) lo = mid + 1 else hi = mid
        }
        return lo
    }

    /** First index where `points[i].day >= targetDay`. */
    fun lowerBound(points: List<DataPoint>, targetDay: Long): Int {
        var lo = 0
        var hi = points.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (points[mid].day < targetDay) lo = mid + 1 else hi = mid
        }
        return lo
    }

    /** Safe finite percentage change; returns `null` when `base` is zero or either operand is non-finite. */
    fun pctChange(base: Double, current: Double): Double? {
        if (!base.isFinite() || !current.isFinite() || abs(base) < 1e-12) return null
        val pct = ((current - base) / abs(base)) * 100.0
        return pct.takeIf { it.isFinite() }
    }

    /** Downsamples the trailing points of a series for crisp inline sparklines. */
    fun sparklinePoints(history: SeriesHistory, maxPoints: Int = 42): List<Double> {
        if (history.points.isEmpty() || maxPoints <= 0) return emptyList()
        val latestDay = history.points.last().day
        val cutoff = latestDay - 365L
        val startIdx = lowerBound(history.points, cutoff)
        val slice = if (history.points.size - startIdx >= 6) {
            history.points.subList(startIdx, history.points.size)
        } else {
            history.points
        }
        if (slice.size <= maxPoints) return slice.map { it.value }
        val step = (slice.size - 1).toDouble() / (maxPoints - 1).coerceAtLeast(1).toDouble()
        return List(maxPoints) { i ->
            val idx = (i * step).roundToInt().coerceIn(0, slice.lastIndex)
            slice[idx].value
        }
    }

    /** Slices a series to the selected graph horizon (`1M`..`All`). */
    fun sliceForHorizon(history: SeriesHistory, horizon: Horizon): List<DataPoint> {
        val latest = history.latest() ?: return emptyList()
        val days = horizon.days ?: return history.points
        val cutoff = latest.day - days
        val idx = lowerBound(history.points, cutoff)
        val start = (idx - 1).coerceAtLeast(0)
        return history.points.subList(start, history.points.size)
    }

    /** Converts a sliced history into `% change from window start` for multi-series overlays. */
    fun normalizeToPct(
        id: String,
        label: String,
        history: SeriesHistory,
        horizon: Horizon
    ): NormalizedSeries? {
        val sliced = sliceForHorizon(history, horizon)
        val first = sliced.firstOrNull { it.value.isFinite() && abs(it.value) >= 1e-12 } ?: return null
        val base = first.value
        val pts = ArrayList<DataPoint>(sliced.size)
        for (p in sliced) {
            val pct = pctChange(base, p.value) ?: continue
            pts.add(DataPoint(p.day, pct))
        }
        if (pts.isEmpty()) return null
        return NormalizedSeries(id, label, pts, pts.lastOrNull()?.value)
    }

    /** Evaluates a verified commodity formula spread from its component Yahoo daily histories. */
    fun evaluateFormula(
        formula: FormulaKind,
        legs: Map<String, SeriesHistory>,
        fetchedAtMs: Long
    ): SeriesHistory? {
        val maps = formula.legs.map { sym ->
            val h = legs[sym] ?: return null
            h.points.associate { it.day to it.value }
        }
        if (maps.isEmpty()) return null
        val primary = maps[0]
        val points = ArrayList<DataPoint>(primary.size)
        val vals = DoubleArray(maps.size)
        for ((day, v0) in primary) {
            vals[0] = v0
            var complete = true
            for (i in 1 until maps.size) {
                val v = maps[i][day]
                if (v == null) {
                    complete = false
                    break
                }
                vals[i] = v
            }
            if (!complete) continue
            val result = when (formula) {
                FormulaKind.CRACK_321 -> (2.0 * vals[0] * 42.0 + vals[1] * 42.0 - 3.0 * vals[2]) / 3.0
                FormulaKind.WTI_BRENT -> vals[0] - vals[1]
                FormulaKind.GOLD_SILVER -> if (abs(vals[1]) < 1e-12) continue else vals[0] / vals[1]
                FormulaKind.COPPER_GOLD -> if (abs(vals[1]) < 1e-12) continue else (vals[0] / vals[1]) * 1000.0
                FormulaKind.SOYBEAN_CRUSH -> (vals[0] * 0.022 + vals[1] * 0.11) - (vals[2] / 100.0)
            }
            if (result.isFinite()) points.add(DataPoint(day, result))
        }
        if (points.isEmpty()) return null
        return SeriesHistory.fromUnsorted(points, fetchedAtMs)
    }

    /** Finds the data point nearest to `targetDay`. */
    fun nearestPoint(points: List<DataPoint>, targetDay: Long): DataPoint? {
        if (points.isEmpty()) return null
        val idx = lowerBound(points, targetDay)
        val left = points.getOrNull(idx - 1)
        val right = points.getOrNull(idx)
        return when {
            left != null && right != null ->
                if (abs(targetDay - left.day) <= abs(right.day - targetDay)) left else right
            left != null -> left
            else -> right
        }
    }

    /**
     * Formats a finite percentage evolution value (`+12.4%`, `-3.1%`, `0.0%`, or `—`).
     * Never prints signed zero (`-0.0%` or `+0.0%`).
     */
    fun formatPct(pct: Double?): String {
        if (pct == null || !pct.isFinite()) return "—"
        return when {
            abs(pct) < 0.05 -> "0.0%"
            abs(pct) >= 100.0 -> String.format(Locale.US, "%+.0f%%", pct)
            else -> String.format(Locale.US, "%+.1f%%", pct)
        }
    }
}
