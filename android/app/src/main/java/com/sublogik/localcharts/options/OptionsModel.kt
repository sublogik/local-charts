package com.sublogik.localcharts.options

import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.sqrt

/** Option right: Call or Put. Market data words stay in English. */
enum class OptionRight(val word: String, val shortCode: Char) {
    CALL("Call", 'C'),
    PUT("Put", 'P')
}

/** Parsed US OCC equity/ETF option symbol (e.g. `AAPL261218C00200000`). */
data class OccContract(
    val root: String,
    val expiryDay: Long,
    val right: OptionRight,
    val strikeThousandths: Long
) {
    val strike: Double get() = strikeThousandths / 1_000.0

    /** `AAPL Dec 18 2026 200 Call`. */
    fun name(): String = "$root ${expiryText()} ${OccParser.strikeText(strike)} ${right.word}"

    /** `200 Call`. */
    fun strikeName(): String = "${OccParser.strikeText(strike)} ${right.word}"

    /** `Dec 18 2026`. */
    fun expiryText(): String = LocalDate.ofEpochDay(expiryDay).format(EXPIRY_FMT)

    companion object {
        private val EXPIRY_FMT: DateTimeFormatter =
            DateTimeFormatter.ofPattern("MMM d yyyy", Locale.US)
    }
}

/** Pure OCC symbol parser & strike formatter matching desktop `market_core::market::option`. */
object OccParser {
    private const val MAX_ROOT = 6
    private const val TAIL_LEN = 15

    /** Formats a strike without trailing meaningless zeros: `200`, `202.5`, `0.375`. */
    fun strikeText(strike: Double): String {
        if (!strike.isFinite()) return "—"
        val scaled = Math.round(strike * 1_000.0)
        val absScaled = abs(scaled)
        val whole = absScaled / 1_000L
        val frac = (absScaled % 1_000L).toInt()
        if (frac == 0) {
            return if (scaled < 0L) "-$whole" else whole.toString()
        }
        val sb = StringBuilder(12)
        if (scaled < 0L) sb.append('-')
        sb.append(whole).append('.')
        val d1 = frac / 100
        val d2 = (frac / 10) % 10
        val d3 = frac % 10
        sb.append(('0'.code + d1).toChar())
        if (d2 != 0 || d3 != 0) sb.append(('0'.code + d2).toChar())
        if (d3 != 0) sb.append(('0'.code + d3).toChar())
        return sb.toString()
    }

    /** Parses an OCC symbol in any case; returns `null` for non-OCC strings. */
    fun parse(symbol: String): OccContract? {
        val trimmed = symbol.trim()
        if (trimmed.length <= TAIL_LEN || trimmed.length > MAX_ROOT + TAIL_LEN) return null
        if (!trimmed.all { it.code < 128 }) return null

        val root = trimmed.substring(0, trimmed.length - TAIL_LEN)
        val tail = trimmed.substring(trimmed.length - TAIL_LEN)
        if (!root[0].isLetter() || !root.all { it.isLetterOrDigit() }) return null

        fun digits(s: String): Int? =
            if (s.all { it in '0'..'9' }) s.toIntOrNull() else null

        val year = 2_000 + (digits(tail.substring(0, 2)) ?: return null)
        val month = digits(tail.substring(2, 4)) ?: return null
        val day = digits(tail.substring(4, 6)) ?: return null
        val right = when (tail[6]) {
            'C', 'c' -> OptionRight.CALL
            'P', 'p' -> OptionRight.PUT
            else -> return null
        }
        val strikeStr = tail.substring(7)
        if (!strikeStr.all { it in '0'..'9' }) return null
        val strikeThousandths = strikeStr.toLongOrNull() ?: return null
        if (strikeThousandths <= 0L) return null

        val date = try {
            LocalDate.of(year, month, day)
        } catch (_: Exception) {
            return null
        }
        if (date.year != year || date.monthValue != month || date.dayOfMonth != day) return null

        return OccContract(
            root = root.uppercase(Locale.US),
            expiryDay = date.toEpochDay(),
            right = right,
            strikeThousandths = strikeThousandths
        )
    }
}

/** Parsed strike or contract quick-filter typed in the Option Chain header. */
sealed class ContractFilter {
    data object None : ContractFilter()
    data class Occ(val contract: OccContract) : ContractFilter()
    data class StrikeRight(val strike: Double, val right: OptionRight) : ContractFilter()
    data class Strike(val prefix: String) : ContractFilter()
}

/** Parses `""`, `"135"`, `"135C"`, `"132.5P"`, `"200 c"`, or full OCC symbols. */
fun parseContractQuery(raw: String): ContractFilter {
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) return ContractFilter.None
    OccParser.parse(trimmed)?.let { return ContractFilter.Occ(it) }

    val compact = trimmed.uppercase(Locale.US).filterNot { it.isWhitespace() }
    if (compact.length >= 2) {
        val last = compact.last()
        if (last == 'C' || last == 'P') {
            val prefix = compact.dropLast(1).removePrefix("$")
            val strike = prefix.toDoubleOrNull()
            if (strike != null && strike.isFinite() && strike > 0.0) {
                return ContractFilter.StrikeRight(
                    strike = strike,
                    right = if (last == 'C') OptionRight.CALL else OptionRight.PUT
                )
            }
        }
    }

    val numeric = compact.removePrefix("$")
    if (numeric.isNotEmpty() && numeric.all { it in '0'..'9' || it == '.' }) {
        return ContractFilter.Strike(numeric)
    }
    return ContractFilter.None
}

enum class OptionColumn {
    BID,
    ASK,
    MID,
    LAST,
    SPREAD,
    DELTA,
    IV,
    VOLUME,
    GAMMA,
    TIME_VALUE,
    OPEN_INTEREST,
    VOL_OI,
    THETA,
    VEGA,
    INTRINSIC,
    POP,
    CHANGE,
    BREAK_EVEN
}

/** Curated column presets matching desktop Option Chain. */
enum class ColumnPreset(val columns: List<OptionColumn>) {
    STANDARD(
        listOf(
            OptionColumn.BID,
            OptionColumn.ASK,
            OptionColumn.LAST,
            OptionColumn.IV,
            OptionColumn.DELTA,
            OptionColumn.VOLUME,
            OptionColumn.OPEN_INTEREST
        )
    ),
    GREEKS(
        listOf(
            OptionColumn.BID,
            OptionColumn.ASK,
            OptionColumn.IV,
            OptionColumn.DELTA,
            OptionColumn.GAMMA,
            OptionColumn.THETA,
            OptionColumn.VEGA
        )
    ),
    INCOME(
        listOf(
            OptionColumn.BID,
            OptionColumn.ASK,
            OptionColumn.SPREAD,
            OptionColumn.TIME_VALUE,
            OptionColumn.DELTA,
            OptionColumn.THETA,
            OptionColumn.POP,
            OptionColumn.OPEN_INTEREST
        )
    ),
    LIQUIDITY(
        listOf(
            OptionColumn.BID,
            OptionColumn.ASK,
            OptionColumn.MID,
            OptionColumn.SPREAD,
            OptionColumn.VOLUME,
            OptionColumn.OPEN_INTEREST,
            OptionColumn.VOL_OI
        )
    )
}

enum class ChainSides {
    CALLS,
    BOTH,
    PUTS;

    fun rights(): List<OptionRight> = when (this) {
        CALLS -> listOf(OptionRight.CALL)
        BOTH -> listOf(OptionRight.CALL, OptionRight.PUT)
        PUTS -> listOf(OptionRight.PUT)
    }
}

enum class StrikeCount(val limit: Int?) {
    TEN(10),
    TWENTY(20),
    FORTY(40),
    ALL(null)
}

/** Computed per-contract figures including Black-Scholes Greeks & IV fallbacks. */
data class ComputedFigures(
    val bid: Double?,
    val ask: Double?,
    val mid: Double?,
    val last: Double?,
    val spread: Double?,
    val wideSpread: Boolean,
    val volume: Long?,
    val openInterest: Long?,
    val volOi: Double?,
    val iv: Double?,
    val ivEstimated: Boolean,
    val delta: Double?,
    val gamma: Double?,
    val theta: Double?,
    val vega: Double?,
    val greeksEstimated: Boolean,
    val intrinsic: Double?,
    val timeValue: Double?,
    val breakEven: Double?,
    val pop: Double?,
    val changePct: Double?,
    /** True when derived analytics (IV/Greeks/Time Value/Break-even/PoP) fell back from `mid` to `last`. */
    val priceEstimated: Boolean = false
) {
    fun valueOf(column: OptionColumn): Double? = when (column) {
        OptionColumn.BID -> bid
        OptionColumn.ASK -> ask
        OptionColumn.MID -> mid
        OptionColumn.LAST -> last
        OptionColumn.SPREAD -> spread
        OptionColumn.DELTA -> delta
        OptionColumn.IV -> iv
        OptionColumn.VOLUME -> volume?.toDouble()
        OptionColumn.GAMMA -> gamma
        OptionColumn.TIME_VALUE -> timeValue
        OptionColumn.OPEN_INTEREST -> openInterest?.toDouble()
        OptionColumn.VOL_OI -> volOi
        OptionColumn.THETA -> theta
        OptionColumn.VEGA -> vega
        OptionColumn.INTRINSIC -> intrinsic
        OptionColumn.POP -> pop
        OptionColumn.CHANGE -> changePct
        OptionColumn.BREAK_EVEN -> breakEven
    }
}

/** One option contract quote from the venue. Missing or zero prices are represented as `null`. */
data class OptionContractQuote(
    val symbol: String,
    val underlying: String,
    val expiryDay: Long,
    val right: OptionRight,
    val strike: Double,
    val last: Double? = null,
    val bid: Double? = null,
    val ask: Double? = null,
    val changePct: Double? = null,
    val volume: Long? = null,
    val openInterest: Long? = null,
    val impliedVolatility: Double? = null,
    val inTheMoney: Boolean = false,
    val multiplier: Double = 100.0
) {
    val mid: Double? get() = OptionsMath.midPrice(bid, ask)

    /** Entry / reference price for analysis: quote mid, falling back to last trade when quotes are absent. */
    val markPrice: Double? get() = mid ?: last?.takeIf { it.isFinite() && it > 0.0 }

    /** Computes derived figures & Black-Scholes Greeks fallback for this contract. */
    fun figures(spot: Double?, nowMs: Long): ComputedFigures {
        val validSpot = spot?.takeIf { it.isFinite() && it > 0.0 }
        val years = if (validSpot != null) OptionsMath.yearsToExpiry(expiryDay, nowMs) else 0.0
        val sqrtT = if (years > 0.0) sqrt(years) else 0.0
        val rT = OptionsMath.RISK_FREE_RATE * years
        val discFactor = if (years > 0.0) exp(-rT) else 1.0
        val discK = if (years > 0.0 && strike.isFinite() && strike > 0.0) strike * discFactor else 0.0
        val logSK = if (validSpot != null && years > 0.0 && strike.isFinite() && strike > 0.0) ln(validSpot / strike) else 0.0
        return figuresPrecomputed(validSpot, years, sqrtT, rT, discK, logSK)
    }

    /**
     * Fast path sharing expiry-level [years], [sqrtT], [rT], and strike-level [discK] / [logSK]
     * across both Call and Put contracts at a strike row.
     *
     * Closed-market / after-hours rules:
     * - `bid`, `ask`, `mid`, `spread`, and `wideSpread` remain strictly tied to live `(bid, ask)`.
     * - Reference price falls back cleanly from `mid(bid, ask)` -> `last` (`priceEstimated = true`)
     *   for BS-implied IV, Greeks (`Delta`/`Gamma`/`Theta`/`Vega`), Time Value, Break-even, and `PoP`.
     */
    internal fun figuresPrecomputed(
        validSpot: Double?,
        years: Double,
        sqrtT: Double,
        rT: Double,
        discK: Double,
        logSK: Double
    ): ComputedFigures {
        val m = mid
        val refPrice = m ?: last?.takeIf { it.isFinite() && it > 0.0 }
        val priceEst = m == null && refPrice != null
        val spread = if (bid != null && ask != null && bid.isFinite() && ask.isFinite() && bid > 0.0 && ask >= bid) {
            ask - bid
        } else null
        val wideSpread = spread != null && m != null && m > 0.0 && (spread / m) > 0.05
        val volOi = if (volume != null && openInterest != null && openInterest > 0L) {
            volume.toDouble() / openInterest.toDouble()
        } else null
        val be = refPrice?.let { OptionsMath.breakEven(right, strike, it) }

        var iv = impliedVolatility?.takeIf { it.isFinite() && it > 0.0 }
        var ivEst = false
        var delta: Double? = null
        var gamma: Double? = null
        var theta: Double? = null
        var vega: Double? = null
        var greeksEst = false
        var intr: Double? = null
        var tv: Double? = null

        if (validSpot != null) {
            val intrinsicVal = OptionsMath.intrinsic(right, validSpot, strike)
            intr = intrinsicVal
            if (refPrice != null) {
                tv = max(0.0, refPrice - intrinsicVal)
            }
            if (years > 0.0 && strike.isFinite() && strike > 0.0) {
                if (iv == null && refPrice != null) {
                    val solved = OptionsMath.impliedVolatilitySolvedPrecomputed(
                        right = right,
                        spot = validSpot,
                        strike = strike,
                        years = years,
                        sqrtT = sqrtT,
                        rT = rT,
                        discK = discK,
                        price = refPrice,
                        logSpotOverStrike = logSK
                    )
                    if (solved != null) {
                        iv = solved.iv
                        ivEst = true
                        val theo = max(0.0, solved.theoretical)
                        val d = solved.delta
                        val gm = solved.pdfD1 / (validSpot * solved.width)
                        val vg = validSpot * solved.pdfD1 * sqrtT / 100.0
                        val rho = (validSpot * d - theo) * years / 100.0
                        val ivSpot = solved.iv * validSpot
                        val rate = OptionsMath.RISK_FREE_RATE
                        val th = (rate * theo - rate * validSpot * d - 0.5 * ivSpot * ivSpot * gm) / 365.0
                        if (solved.theoretical.isFinite() && d.isFinite() && gm.isFinite() &&
                            vg.isFinite() && th.isFinite() && rho.isFinite()
                        ) {
                            delta = d
                            gamma = gm
                            theta = th
                            vega = vg
                            greeksEst = true
                        }
                    }
                } else if (iv != null) {
                    val g = OptionsMath.greeksPrecomputed(
                        right = right,
                        spot = validSpot,
                        strike = strike,
                        prepaid = validSpot,
                        expYield = 1.0,
                        discK = discK,
                        years = years,
                        sqrtT = sqrtT,
                        rT = rT,
                        rate = OptionsMath.RISK_FREE_RATE,
                        yieldRate = 0.0,
                        iv = iv,
                        logPrepaidOverStrike = logSK
                    )
                    if (g != null) {
                        delta = g.delta
                        gamma = g.gamma
                        theta = g.theta
                        vega = g.vega
                        greeksEst = true
                    }
                }
            }
        }

        val pop = delta?.let { (1.0 - abs(it)).coerceIn(0.0, 1.0) }
        return ComputedFigures(
            bid = bid,
            ask = ask,
            mid = m,
            last = last,
            spread = spread,
            wideSpread = wideSpread,
            volume = volume,
            openInterest = openInterest,
            volOi = volOi,
            iv = iv,
            ivEstimated = ivEst,
            delta = delta,
            gamma = gamma,
            theta = theta,
            vega = vega,
            greeksEstimated = greeksEst,
            intrinsic = intr,
            timeValue = tv,
            breakEven = be,
            pop = pop,
            changePct = changePct,
            priceEstimated = priceEst
        )
    }
}

/** One strike row containing the Call and/or Put contract at [strike]. */
data class ChainRow(
    val strike: Double,
    val call: OptionContractQuote?,
    val put: OptionContractQuote?
) {
    fun contract(right: OptionRight): OptionContractQuote? = when (right) {
        OptionRight.CALL -> call
        OptionRight.PUT -> put
    }
}

/** Put/Call summary ratios across all strikes of the active expiration. */
data class ChainRatios(
    val putCallOi: Double? = null,
    val putCallVol: Double? = null
)

/** Market-implied 1-SD expected move (`±$ / ±%`). */
data class ExpectedMove(
    val dollars: Double,
    val percent: Double,
    val estimated: Boolean = true
)

/**
 * Precomputed per-chain summary metrics and per-contract Black-Scholes figures.
 * Cached on [OptionChainData] so repeated renders, scrolling, filtering, and leg toggles
 * perform O(1) lookups with zero Black-Scholes or O(N²) recomputation.
 */
class ChainAnalytics internal constructor(
    val nowMs: Long,
    val todayDay: Long,
    val atmIndex: Int,
    val atmIv: Double?,
    val ratios: ChainRatios,
    val maxPain: Double?,
    val peakOpenInterest: Long,
    val expectedMove: ExpectedMove?,
    val isMarketClosedLastOnly: Boolean,
    private val callFigures: Array<ComputedFigures?>,
    private val putFigures: Array<ComputedFigures?>
) {
    fun callFiguresAt(rowIndex: Int): ComputedFigures? =
        if (rowIndex in callFigures.indices) callFigures[rowIndex] else null

    fun putFiguresAt(rowIndex: Int): ComputedFigures? =
        if (rowIndex in putFigures.indices) putFigures[rowIndex] else null

    fun figuresAt(rowIndex: Int, right: OptionRight): ComputedFigures? = when (right) {
        OptionRight.CALL -> callFiguresAt(rowIndex)
        OptionRight.PUT -> putFiguresAt(rowIndex)
    }
}

/** Complete option chain snapshot for one expiration date. */
data class OptionChainData(
    val underlying: String,
    val currency: String = "USD",
    val exchange: String = "",
    val spot: Double?,
    val changePct: Double?,
    val expiries: List<Long>,
    val expiryDay: Long,
    val rows: List<ChainRow>,
    val fetchedAtMs: Long
) {
    private class StructuralMetrics(
        val atmIndex: Int,
        val ratios: ChainRatios,
        val maxPain: Double?,
        val peakOpenInterest: Long,
        val isMarketClosedLastOnly: Boolean
    )

    @Volatile
    private var cachedStructural: StructuralMetrics? = null

    @Volatile
    private var cachedAnalytics: ChainAnalytics? = null

    private fun structural(): StructuralMetrics {
        cachedStructural?.let { return it }
        val built = computeStructural()
        cachedStructural = built
        return built
    }

    private fun computeStructural(): StructuralMetrics {
        val n = rows.size
        var callOiSum = 0.0
        var putOiSum = 0.0
        var callVolSum = 0.0
        var putVolSum = 0.0
        var peakOi = 0L
        var hasQuote = false
        var hasLast = false
        var sorted = true
        var prevStrike = Double.NEGATIVE_INFINITY

        for (i in 0 until n) {
            val row = rows[i]
            val k = row.strike
            if (k < prevStrike) sorted = false
            prevStrike = k

            val c = row.call
            if (c != null) {
                val oi = c.openInterest
                if (oi != null && oi > 0L) {
                    callOiSum += oi.toDouble()
                    if (oi > peakOi) peakOi = oi
                }
                val vol = c.volume
                if (vol != null && vol > 0L) callVolSum += vol.toDouble()
                if (!hasQuote && hasPositiveQuote(c)) hasQuote = true
                if (!hasLast && c.last != null && c.last.isFinite() && c.last > 0.0) hasLast = true
            }
            val p = row.put
            if (p != null) {
                val oi = p.openInterest
                if (oi != null && oi > 0L) {
                    putOiSum += oi.toDouble()
                    if (oi > peakOi) peakOi = oi
                }
                val vol = p.volume
                if (vol != null && vol > 0L) putVolSum += vol.toDouble()
                if (!hasQuote && hasPositiveQuote(p)) hasQuote = true
                if (!hasLast && p.last != null && p.last.isFinite() && p.last > 0.0) hasLast = true
            }
        }

        val ratios = ChainRatios(
            putCallOi = if (callOiSum > 0.0 && putOiSum > 0.0) putOiSum / callOiSum else null,
            putCallVol = if (callVolSum > 0.0 && putVolSum > 0.0) putVolSum / callVolSum else null
        )
        val mp = if (n > 0 && (callOiSum + putOiSum) > 0.0) {
            if (sorted) computeMaxPainLinear() else computeMaxPainQuadratic()
        } else null

        return StructuralMetrics(
            atmIndex = nearestStrikeIndex(spot),
            ratios = ratios,
            maxPain = mp,
            peakOpenInterest = peakOi,
            isMarketClosedLastOnly = !hasQuote && hasLast
        )
    }

    private fun hasPositiveQuote(q: OptionContractQuote): Boolean =
        (q.bid != null && q.bid.isFinite() && q.bid > 0.0) ||
            (q.ask != null && q.ask.isFinite() && q.ask > 0.0)

    /**
     * Exact O(N) Max Pain on sorted strikes using strictly additive incremental recurrences
     * (zero floating-point cancellation, identical tie-breaking to lowest strike).
     */
    private fun computeMaxPainLinear(): Double {
        val n = rows.size
        val callPayout = DoubleArray(n)
        var cumCallOi = 0.0
        var accCall = 0.0
        for (i in 1 until n) {
            val prevOi = (rows[i - 1].call?.openInterest ?: 0L).coerceAtLeast(0L).toDouble()
            cumCallOi += prevOi
            accCall += cumCallOi * (rows[i].strike - rows[i - 1].strike)
            callPayout[i] = accCall
        }

        val totalPayout = DoubleArray(n)
        var cumPutOi = 0.0
        var accPut = 0.0
        totalPayout[n - 1] = callPayout[n - 1]
        for (i in n - 2 downTo 0) {
            val nextOi = (rows[i + 1].put?.openInterest ?: 0L).coerceAtLeast(0L).toDouble()
            cumPutOi += nextOi
            accPut += cumPutOi * (rows[i + 1].strike - rows[i].strike)
            totalPayout[i] = callPayout[i] + accPut
        }

        var bestStrike = rows[0].strike
        var minPayout = totalPayout[0]
        for (i in 1 until n) {
            val p = totalPayout[i]
            if (p < minPayout) {
                minPayout = p
                bestStrike = rows[i].strike
            }
        }
        return bestStrike
    }

    private fun computeMaxPainQuadratic(): Double {
        val n = rows.size
        var bestStrike = rows[0].strike
        var minPayout = Double.POSITIVE_INFINITY
        for (i in 0 until n) {
            val candidate = rows[i].strike
            var payout = 0.0
            for (j in 0 until n) {
                val r = rows[j]
                val k = r.strike
                val callOi = (r.call?.openInterest ?: 0L).coerceAtLeast(0L).toDouble()
                val putOi = (r.put?.openInterest ?: 0L).coerceAtLeast(0L).toDouble()
                payout += callOi * max(0.0, candidate - k) + putOi * max(0.0, k - candidate)
            }
            if (payout < minPayout) {
                minPayout = payout
                bestStrike = candidate
            }
        }
        return bestStrike
    }

    /**
     * Fast-path underlying spot/change update preserving spot-invariant structural metrics
     * (`ratios`, `maxPain`, `peakOpenInterest`, `isMarketClosedLastOnly`) without rescanning
     * [rows] or allocating new [ChainRow] objects:
     * - Returns `this` when neither `spot` nor `changePct` changed (keeps all caches hot).
     * - When only `changePct` changed (`spot` unchanged), carries over both structural metrics
     *   and [ChainAnalytics] with zero Black-Scholes recomputation.
     * - When `spot` changed, returns a new [OptionChainData] instance whose structural metrics
     *   reuse `ratios`/`maxPain`/`peakOpenInterest`/`isMarketClosedLastOnly` (updating `atmIndex`
     *   in O(log N)) and whose [ChainAnalytics] is cleanly cleared (invalidating both
     *   [ChainAnalytics] and `StrategyAnalysisCache` for the new spot).
     */
    fun withUpdatedSpot(newSpot: Double?, newChangePct: Double? = changePct): OptionChainData {
        val validSpot = newSpot?.takeIf { it.isFinite() && it > 0.0 }
        val validChg = newChangePct?.takeIf { it.isFinite() }
        val curSpot = spot?.takeIf { it.isFinite() && it > 0.0 }
        val curChg = changePct?.takeIf { it.isFinite() }
        val sameSpot = (curSpot == null && validSpot == null) ||
            (curSpot != null && validSpot != null && curSpot.toBits() == validSpot.toBits())
        val sameChg = (curChg == null && validChg == null) ||
            (curChg != null && validChg != null && curChg.toBits() == validChg.toBits())
        val alreadyNormalized = (spot == null) == (curSpot == null) &&
            (changePct == null) == (curChg == null)
        if (alreadyNormalized && sameSpot && sameChg) return this

        val updated = copy(spot = validSpot, changePct = validChg)
        val prevStructural = cachedStructural
        if (prevStructural != null) {
            updated.cachedStructural = if (sameSpot) {
                prevStructural
            } else {
                StructuralMetrics(
                    atmIndex = updated.nearestStrikeIndex(validSpot),
                    ratios = prevStructural.ratios,
                    maxPain = prevStructural.maxPain,
                    peakOpenInterest = prevStructural.peakOpenInterest,
                    isMarketClosedLastOnly = prevStructural.isMarketClosedLastOnly
                )
            }
        }
        if (sameSpot) {
            updated.cachedAnalytics = cachedAnalytics
        }
        return updated
    }

    /**
     * True when contracts have last/closing prices while live `bid`/`ask` quotes are absent
     * across the chain (after-hours / weekends).
     */
    val isMarketClosedLastOnly: Boolean
        get() = structural().isMarketClosedLastOnly

    /**
     * Returns precomputed and cached [ChainAnalytics] (all contract figures + summary metrics)
     * for `(nowMs, todayDay)`. Repeated calls with the same timestamps return immediately in O(1).
     */
    fun analytics(
        nowMs: Long = fetchedAtMs,
        todayDay: Long = defaultNyDay(nowMs)
    ): ChainAnalytics {
        cachedAnalytics?.let { existing ->
            if (existing.nowMs == nowMs && existing.todayDay == todayDay) return existing
        }
        val st = structural()
        val n = rows.size
        val validSpot = spot?.takeIf { it.isFinite() && it > 0.0 }
        val years = if (validSpot != null) OptionsMath.yearsToExpiry(expiryDay, nowMs) else 0.0
        val sqrtT = if (years > 0.0) sqrt(years) else 0.0
        val rT = OptionsMath.RISK_FREE_RATE * years
        val discFactor = if (years > 0.0) exp(-rT) else 1.0

        val callFigs = arrayOfNulls<ComputedFigures>(n)
        val putFigs = arrayOfNulls<ComputedFigures>(n)
        for (i in 0 until n) {
            val row = rows[i]
            val k = row.strike
            val rowDiscK = if (years > 0.0 && k.isFinite() && k > 0.0) k * discFactor else 0.0
            val rowLogSK = if (validSpot != null && years > 0.0 && k.isFinite() && k > 0.0) ln(validSpot / k) else 0.0
            val c = row.call
            if (c != null) {
                callFigs[i] = if (c.expiryDay == expiryDay && c.strike == k) {
                    c.figuresPrecomputed(validSpot, years, sqrtT, rT, rowDiscK, rowLogSK)
                } else {
                    c.figures(validSpot, nowMs)
                }
            }
            val p = row.put
            if (p != null) {
                putFigs[i] = if (p.expiryDay == expiryDay && p.strike == k) {
                    p.figuresPrecomputed(validSpot, years, sqrtT, rT, rowDiscK, rowLogSK)
                } else {
                    p.figures(validSpot, nowMs)
                }
            }
        }

        val atmIvVal = if (validSpot != null && n > 0) {
            val cIv = callFigs[st.atmIndex]?.iv
            val pIv = putFigs[st.atmIndex]?.iv
            when {
                cIv != null && pIv != null -> (cIv + pIv) * 0.5
                cIv != null -> cIv
                else -> pIv
            }
        } else null

        val em = computeExpectedMove(validSpot, st.atmIndex, atmIvVal, todayDay)
        val built = ChainAnalytics(
            nowMs = nowMs,
            todayDay = todayDay,
            atmIndex = st.atmIndex,
            atmIv = atmIvVal,
            ratios = st.ratios,
            maxPain = st.maxPain,
            peakOpenInterest = st.peakOpenInterest,
            expectedMove = em,
            isMarketClosedLastOnly = st.isMarketClosedLastOnly,
            callFigures = callFigs,
            putFigures = putFigs
        )
        cachedAnalytics = built
        return built
    }

    private fun computeExpectedMove(
        validSpot: Double?,
        atmIdx: Int,
        atmIvVal: Double?,
        todayDay: Long
    ): ExpectedMove? {
        if (validSpot == null || rows.isEmpty()) return null
        val row = rows[atmIdx]
        val callP = row.call?.markPrice
        val putP = row.put?.markPrice
        if (callP != null && putP != null) {
            val dollars = 0.85 * (callP + putP)
            val percent = (dollars / validSpot) * 100.0
            if (dollars.isFinite() && percent.isFinite() && dollars > 0.0) {
                return ExpectedMove(dollars, percent, estimated = true)
            }
        }
        val iv = atmIvVal ?: return null
        val days = max(1L, expiryDay - todayDay).toDouble()
        val dollars = validSpot * iv * sqrt(days / 365.0)
        val percent = (dollars / validSpot) * 100.0
        return if (dollars.isFinite() && percent.isFinite() && dollars > 0.0) {
            ExpectedMove(dollars, percent, estimated = true)
        } else null
    }

    /** Binary search for [strike] (tolerance `1e-4`), falling back to linear scan if unsorted. */
    internal fun findStrikeIndex(strike: Double): Int? {
        if (rows.isEmpty()) return null
        var lo = 0
        var hi = rows.size - 1
        while (lo <= hi) {
            val mid = (lo + hi) ushr 1
            val k = rows[mid].strike
            if (abs(k - strike) < 1e-4) return mid
            if (k < strike) lo = mid + 1 else hi = mid - 1
        }
        for (i in rows.indices) {
            if (abs(rows[i].strike - strike) < 1e-4) return i
        }
        return null
    }

    /** Index of the strike closest to [spot]. Ties go to the lower strike. */
    fun nearestStrikeIndex(spotPrice: Double? = spot): Int {
        if (rows.isEmpty()) return 0
        val s = spotPrice?.takeIf { it.isFinite() && it > 0.0 } ?: return rows.size / 2
        var lo = 0
        var hi = rows.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (rows[mid].strike < s) lo = mid + 1 else hi = mid
        }
        return when {
            lo == 0 -> 0
            lo == rows.size || (s - rows[lo - 1].strike) <= (rows[lo].strike - s) -> lo - 1
            else -> lo
        }
    }

    /** Average ATM implied volatility (or whichever side is quoted) at the nearest strike. */
    fun atmIv(nowMs: Long = fetchedAtMs): Double? {
        cachedAnalytics?.takeIf { it.nowMs == nowMs }?.let { return it.atmIv }
        val s = spot?.takeIf { it.isFinite() && it > 0.0 } ?: return null
        if (rows.isEmpty()) return null
        val row = rows[nearestStrikeIndex(s)]
        val cIv = row.call?.figures(s, nowMs)?.iv
        val pIv = row.put?.figures(s, nowMs)?.iv
        return when {
            cIv != null && pIv != null -> (cIv + pIv) * 0.5
            cIv != null -> cIv
            else -> pIv
        }
    }

    /** Put/Call open interest and volume ratios across all strikes in this expiry. */
    fun ratios(): ChainRatios = structural().ratios

    /**
     * Implied 1-SD expected move from the ATM straddle (`0.85 * (ATM Call + ATM Put)`),
     * falling back to `spot * atmIv * sqrt(max(1, dte) / 365.0)` when one side is unquoted.
     */
    fun expectedMove(todayDay: Long, nowMs: Long = fetchedAtMs): ExpectedMove? {
        cachedAnalytics?.takeIf { it.nowMs == nowMs && it.todayDay == todayDay }?.let { return it.expectedMove }
        val s = spot?.takeIf { it.isFinite() && it > 0.0 } ?: return null
        if (rows.isEmpty()) return null
        val atmIdx = structural().atmIndex
        val row = rows[atmIdx]
        val callP = row.call?.markPrice
        val putP = row.put?.markPrice
        if (callP != null && putP != null) {
            val dollars = 0.85 * (callP + putP)
            val percent = (dollars / s) * 100.0
            if (dollars.isFinite() && percent.isFinite() && dollars > 0.0) {
                return ExpectedMove(dollars, percent, estimated = true)
            }
        }
        return computeExpectedMove(s, atmIdx, atmIv(nowMs), todayDay)
    }

    /** Strike that minimizes total OI-weighted intrinsic payout across all calls and puts. */
    fun maxPain(): Double? = structural().maxPain

    /** Peak open interest across all calls and puts in this expiry (for OI strength bars). */
    fun peakOpenInterest(): Long = structural().peakOpenInterest

    /** Matching row indices when [query] targets a strike or contract; `null` if no filter active. */
    fun filteredIndices(query: String): List<Int>? {
        return when (val parsed = parseContractQuery(query)) {
            ContractFilter.None -> null
            is ContractFilter.Occ -> {
                val target = parsed.contract.strike
                val exact = rows.indices.filter { abs(rows[it].strike - target) < 1e-4 }
                if (exact.isNotEmpty() || rows.isEmpty()) {
                    exact
                } else {
                    val nearest = rows.indices.minByOrNull { abs(rows[it].strike - target) }
                    listOfNotNull(nearest)
                }
            }
            is ContractFilter.StrikeRight -> {
                val exact = rows.indices.filter { abs(rows[it].strike - parsed.strike) < 1e-4 }
                if (exact.isNotEmpty()) return exact
                val prefix = OccParser.strikeText(parsed.strike)
                rows.indices.filter { OccParser.strikeText(rows[it].strike).startsWith(prefix) }
            }
            is ContractFilter.Strike -> {
                val prefix = parsed.prefix
                rows.indices.filter { i ->
                    val plain = OccParser.strikeText(rows[i].strike)
                    val fixed = String.format(Locale.US, "%.2f", rows[i].strike)
                    plain.startsWith(prefix) || fixed.startsWith(prefix)
                }
            }
        }
    }

    /** Visible strike row indices honoring [query] filter or [strikeCount] centered around ATM. */
    fun visibleRowIndices(query: String, strikeCount: StrikeCount): List<Int> {
        if (rows.isEmpty()) return emptyList()
        filteredIndices(query)?.let { return it }
        val limit = strikeCount.limit ?: return rows.indices.toList()
        val count = minOf(limit, rows.size)
        val atm = nearestStrikeIndex()
        val start = (atm - count / 2).coerceIn(0, rows.size - count)
        return (start until start + count).toList()
    }

    companion object {
        private val NEW_YORK: ZoneId = ZoneId.of("America/New_York")

        internal fun defaultNyDay(nowMs: Long): Long =
            Instant.ofEpochMilli(nowMs).atZone(NEW_YORK).toLocalDate().toEpochDay()
    }
}
