package com.sublogik.localcharts.options

import java.time.DayOfWeek
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.util.concurrent.ConcurrentHashMap
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt

/** Black-Scholes pricing parameters for one option leg. */
data class BsModel(
    val spot: Double,
    val strike: Double,
    val right: OptionRight,
    val years: Double,
    val rate: Double = OptionsMath.RISK_FREE_RATE,
    val yieldRate: Double = 0.0
) {
    private fun discounted(): Pair<Double, Double>? {
        val prepaid = if (yieldRate == 0.0) spot else spot * exp(-yieldRate * years)
        val discounted = strike * exp(-rate * years)
        return if (
            yieldRate.isFinite() &&
            prepaid.isFinite() && prepaid >= 0.0 &&
            discounted.isFinite() && discounted > 0.0 &&
            years.isFinite() && years > 0.0 &&
            rate.isFinite()
        ) {
            prepaid to discounted
        } else null
    }

    fun impliedVolatility(price: Double): Double? {
        if (!spot.isFinite() || spot <= 0.0 || !strike.isFinite() || strike <= 0.0 ||
            !years.isFinite() || years <= 0.0 || !rate.isFinite() || !yieldRate.isFinite()
        ) return null
        val prepaid = if (yieldRate == 0.0) spot else spot * exp(-yieldRate * years)
        if (!prepaid.isFinite() || prepaid <= 0.0) return null
        return OptionsMath.impliedVolatility(right, prepaid, strike, years, price, rate)
    }

    /**
     * Solves implied volatility from [price] and returns `(iv, BsEstimate)` in one fused pass,
     * reusing `sqrt(t)`, `ln(S/K)`, `exp(-r*t)`, and the converged `(d1, d2)` normal evaluations.
     */
    fun impliedVolatilityAndGreeks(price: Double): Pair<Double, BsEstimate>? {
        if (!spot.isFinite() || spot <= 0.0 || !strike.isFinite() || strike <= 0.0 ||
            !years.isFinite() || years <= 0.0 || !rate.isFinite() || !yieldRate.isFinite()
        ) return null
        val expYield = if (yieldRate == 0.0) 1.0 else exp(-yieldRate * years)
        val prepaid = spot * expYield
        if (!prepaid.isFinite() || prepaid <= 0.0) return null
        val solved = OptionsMath.impliedVolatilitySolved(right, prepaid, strike, years, price, rate)
            ?: return null
        val est = OptionsMath.greeksFromSolved(
            solved = solved,
            spot = spot,
            prepaid = prepaid,
            expYield = expYield,
            years = years,
            rate = rate,
            yieldRate = yieldRate
        ) ?: return null
        return solved.iv to est
    }

    /** Theoretical mark value, cleanly handling `spot == 0.0` for deferred legs. */
    fun mark(iv: Double): Double? = markAt(spot, iv, right, strike)

    /** Zero-allocation mark value evaluated at an arbitrary [spotPrice] without copying [BsModel]. */
    fun markAt(
        spotPrice: Double,
        iv: Double,
        rightOverride: OptionRight = right,
        strikeOverride: Double = strike
    ): Double? {
        if (!spotPrice.isFinite() || spotPrice < 0.0 || !strikeOverride.isFinite() || strikeOverride <= 0.0 ||
            !years.isFinite() || years <= 0.0 || !iv.isFinite() || iv <= 0.0 ||
            !rate.isFinite() || !yieldRate.isFinite()
        ) return null
        val discK = strikeOverride * exp(-rate * years)
        if (!discK.isFinite() || discK <= 0.0) return null
        if (spotPrice == 0.0) {
            return when (rightOverride) {
                OptionRight.CALL -> 0.0
                OptionRight.PUT -> discK
            }
        }
        val prepaid = if (yieldRate == 0.0) spotPrice else spotPrice * exp(-yieldRate * years)
        if (!prepaid.isFinite() || prepaid <= 0.0) return null
        val sqrtT = sqrt(years)
        val spread = iv * sqrtT
        if (!spread.isFinite() || spread <= 0.0) return null
        val d1 = (ln(prepaid / strikeOverride) + rate * years) / spread + 0.5 * spread
        val d2 = d1 - spread
        val theo = when (rightOverride) {
            OptionRight.CALL -> prepaid * OptionsMath.normalCdf(d1) - discK * OptionsMath.normalCdf(d2)
            OptionRight.PUT -> discK * OptionsMath.normalCdf(-d2) - prepaid * OptionsMath.normalCdf(-d1)
        }
        return if (theo.isFinite()) max(0.0, theo) else null
    }

    /**
     * Full Black-Scholes Greeks per underlying share:
     * - `theta` per calendar day (`/ 365`)
     * - `vega` & `rho` per 1 percentage point (`/ 100`)
     */
    fun greeks(iv: Double): BsEstimate? {
        if (!spot.isFinite() || spot <= 0.0 || !strike.isFinite() || strike <= 0.0 ||
            !years.isFinite() || years <= 0.0 || !iv.isFinite() || iv <= 0.0 ||
            !rate.isFinite() || !yieldRate.isFinite()
        ) return null
        val sqrtT = sqrt(years)
        val expYield = if (yieldRate == 0.0) 1.0 else exp(-yieldRate * years)
        val prepaid = spot * expYield
        val discK = strike * exp(-rate * years)
        if (!prepaid.isFinite() || prepaid <= 0.0 || !discK.isFinite() || discK <= 0.0) return null
        return OptionsMath.greeksPrecomputed(
            right = right,
            spot = spot,
            strike = strike,
            prepaid = prepaid,
            expYield = expYield,
            discK = discK,
            years = years,
            sqrtT = sqrtT,
            rT = rate * years,
            rate = rate,
            yieldRate = yieldRate,
            iv = iv
        )
    }
}

/**
 * Precomputed spot-invariant Black-Scholes leg constants (`sqrtT`, `exp(-r*t)`, `exp(-q*t)`,
 * `iv * sqrtT`, and combined log offset) for evaluating many spot prices along payoff, T+0,
 * calendar, or diagonal curves without redundant transcendental math.
 */
class PreparedMark private constructor(
    val right: OptionRight,
    val discQ: Double,
    val discountedStrike: Double,
    val sqrtT: Double,
    val width: Double,
    private val invWidth: Double,
    private val logConstOverWidth: Double
) {
    /** Evaluates the Black-Scholes theoretical mark at [spot] (`spot == 0.0` handled cleanly). */
    fun markAt(spot: Double): Double? {
        val v = markAtUnboxed(spot)
        return if (v.isNaN()) null else v
    }

    /** Zero-allocation unboxed evaluation returning `Double.NaN` on invalid inputs. */
    internal fun markAtUnboxed(spot: Double): Double {
        if (!spot.isFinite() || spot < 0.0) return Double.NaN
        if (spot == 0.0) {
            return if (right == OptionRight.CALL) 0.0 else discountedStrike
        }
        return markAtLogSpotUnboxed(spot, ln(spot))
    }

    /** Zero-allocation unboxed evaluation reusing a precomputed `logSpot = ln(spot)`. */
    internal fun markAtLogSpotUnboxed(spot: Double, logSpot: Double): Double {
        if (!spot.isFinite() || spot < 0.0) return Double.NaN
        if (spot == 0.0) {
            return if (right == OptionRight.CALL) 0.0 else discountedStrike
        }
        val prepaid = spot * discQ
        if (!prepaid.isFinite() || prepaid <= 0.0) return Double.NaN
        val d1 = logSpot * invWidth + logConstOverWidth
        val d2 = d1 - width
        val theo = if (right == OptionRight.CALL) {
            prepaid * OptionsMath.normalCdf(d1) - discountedStrike * OptionsMath.normalCdf(d2)
        } else {
            discountedStrike * OptionsMath.normalCdf(-d2) - prepaid * OptionsMath.normalCdf(-d1)
        }
        return if (theo.isFinite()) max(0.0, theo) else Double.NaN
    }

    companion object {
        fun create(
            model: BsModel,
            iv: Double,
            rightOverride: OptionRight = model.right,
            strikeOverride: Double = model.strike
        ): PreparedMark? {
            if (!strikeOverride.isFinite() || strikeOverride <= 0.0 ||
                !model.years.isFinite() || model.years <= 0.0 ||
                !iv.isFinite() || iv <= 0.0 ||
                !model.rate.isFinite() || !model.yieldRate.isFinite()
            ) return null
            val discQ = if (model.yieldRate == 0.0) 1.0 else exp(-model.yieldRate * model.years)
            val rT = model.rate * model.years
            val discountedStrike = strikeOverride * exp(-rT)
            val sqrtT = sqrt(model.years)
            val width = iv * sqrtT
            if (!discQ.isFinite() || discQ <= 0.0 ||
                !discountedStrike.isFinite() || discountedStrike <= 0.0 ||
                !width.isFinite() || width <= 0.0
            ) return null
            val invWidth = 1.0 / width
            val logConstOverWidth = (ln(discQ / strikeOverride) + rT) * invWidth + 0.5 * width
            if (!logConstOverWidth.isFinite()) return null
            return PreparedMark(
                right = rightOverride,
                discQ = discQ,
                discountedStrike = discountedStrike,
                sqrtT = sqrtT,
                width = width,
                invWidth = invWidth,
                logConstOverWidth = logConstOverWidth
            )
        }
    }
}

/** Prepared multi-leg evaluator for fast zero-allocation expiration & T+0 sweeps across spots. */
class PreparedPayoff private constructor(
    internal val strikes: DoubleArray,
    internal val rights: Array<OptionRight>,
    internal val quantities: DoubleArray,
    internal val marks: Array<PreparedMark?>,
    internal val hasDeferred: Boolean
) {
    val size: Int get() = strikes.size

    fun eval(netEntry: Double, multiplier: Double, spot: Double): Double? {
        val v = evalUnboxed(netEntry, multiplier, spot)
        return if (v.isNaN()) null else v
    }

    internal fun evalUnboxed(netEntry: Double, multiplier: Double, spot: Double): Double {
        if (strikes.isEmpty() || !spot.isFinite() || spot < 0.0 || !netEntry.isFinite() || multiplier <= 0.0) {
            return Double.NaN
        }
        val logSpot = if (hasDeferred && spot > 0.0) ln(spot) else Double.NEGATIVE_INFINITY
        return evalLogSpotUnboxed(netEntry, multiplier, spot, logSpot)
    }

    internal fun evalLogSpotUnboxed(
        netEntry: Double,
        multiplier: Double,
        spot: Double,
        logSpot: Double
    ): Double {
        var net = -netEntry
        for (i in strikes.indices) {
            val m = marks[i]
            val v = if (m != null) {
                m.markAtLogSpotUnboxed(spot, logSpot)
            } else {
                OptionsMath.intrinsic(rights[i], spot, strikes[i])
            }
            if (v.isNaN()) return Double.NaN
            net += v * quantities[i]
        }
        val pnl = net * multiplier
        return if (pnl.isFinite()) pnl else Double.NaN
    }

    companion object {
        fun fromPayoffLegs(legs: List<PayoffLeg>): PreparedPayoff? {
            if (legs.isEmpty()) return null
            val n = legs.size
            val strikes = DoubleArray(n)
            val rights = Array(n) { OptionRight.CALL }
            val quantities = DoubleArray(n)
            val marks = arrayOfNulls<PreparedMark>(n)
            var deferred = false
            for (i in 0 until n) {
                val leg = legs[i]
                if (leg.quantity == 0 || !leg.strike.isFinite() || leg.strike <= 0.0) return null
                strikes[i] = leg.strike
                rights[i] = leg.right
                quantities[i] = leg.quantity.toDouble()
                val rem = leg.remaining
                if (rem != null) {
                    deferred = true
                    marks[i] = PreparedMark.create(rem.first, rem.second, leg.right, leg.strike) ?: return null
                }
            }
            return PreparedPayoff(strikes, rights, quantities, marks, deferred)
        }

        fun fromT0Legs(legs: List<Triple<BsModel, Double, Int>>): PreparedPayoff? {
            if (legs.isEmpty()) return null
            val n = legs.size
            val strikes = DoubleArray(n)
            val rights = Array(n) { OptionRight.CALL }
            val quantities = DoubleArray(n)
            val marks = arrayOfNulls<PreparedMark>(n)
            for (i in 0 until n) {
                val (model, iv, qty) = legs[i]
                if (!model.strike.isFinite() || model.strike <= 0.0) return null
                strikes[i] = model.strike
                rights[i] = model.right
                quantities[i] = qty.toDouble()
                marks[i] = PreparedMark.create(model, iv) ?: return null
            }
            return PreparedPayoff(strikes, rights, quantities, marks, hasDeferred = true)
        }
    }
}

/** Standard normal density `φ(x)`, `Φ(x)`, and `Φ(-x)` evaluated from a single `exp()`. */
data class NormalPdfCdf(val pdf: Double, val cdf: Double, val negCdf: Double)

/** Converged Black-Scholes terms returned by the IV solver so Greeks need zero extra passes. */
data class SolvedIv(
    val iv: Double,
    val theoretical: Double,
    val delta: Double,
    val pdfD1: Double,
    val sqrtT: Double,
    val width: Double
)

data class BsPriced(val theoretical: Double, val delta: Double)

data class BsEstimate(
    val price: Double,
    val delta: Double,
    val gamma: Double,
    val theta: Double,
    val vega: Double,
    val rho: Double
)

/** One leg used for payoff calculation at front expiry. */
data class PayoffLeg(
    val strike: Double,
    val right: OptionRight,
    val quantity: Int,
    /** Non-null when this leg expires after the front expiry (calendar / diagonal spread). */
    val remaining: Pair<BsModel, Double>? = null
)

/**
 * Risk/reward summary of a multi-leg strategy at the front expiry.
 * - [netDebit]: positive means net debit, negative means net credit (per share).
 * - [maxProfit] / [maxLoss]: total dollars including multiplier; `null` means unbounded.
 * - [breakevens]: sorted, deduplicated spot prices where expiration P&L crosses zero.
 */
data class PayoffSummary(
    val netDebit: Double,
    val maxProfit: Double?,
    val maxLoss: Double?,
    val breakevens: List<Double>
)

/**
 * Pure Kotlin port of desktop `options::math` and `market_core::market::option_price`.
 */
object OptionsMath {
    const val RISK_FREE_RATE: Double = 0.04
    private const val DAY_MS: Double = 86_400_000.0
    private const val YEAR_MS: Double = 365.0 * DAY_MS
    internal const val INV_SQRT_2PI: Double = 0.3989422804014327
    private const val SQRT_2PI: Double = 2.5066282746310002
    private val NEW_YORK: ZoneId = ZoneId.of("America/New_York")
    private val CLOSE_TIME: LocalTime = LocalTime.of(16, 0)
    private val EXPIRY_CLOSE_CACHE = ConcurrentHashMap<Long, Long>()

    /**
     * Zero-allocation inline evaluator for standard normal `φ(x)`, `Φ(x)`, and `Φ(-x)`
     * (Abramowitz & Stegun 26.2.17, max error < 7.5e-8), sharing ONE `exp()` call and avoiding
     * `1.0 - Φ(x)` cancellation in deep-OTM put tails.
     */
    internal inline fun <R> evalNormalPdfCdfAndNeg(
        x: Double,
        block: (pdf: Double, cdf: Double, negCdf: Double) -> R
    ): R {
        val pdf: Double
        val cdf: Double
        val negCdf: Double
        if (x.isNaN()) {
            pdf = Double.NaN
            cdf = Double.NaN
            negCdf = Double.NaN
        } else if (!x.isFinite()) {
            pdf = 0.0
            if (x > 0.0) {
                cdf = 1.0
                negCdf = 0.0
            } else {
                cdf = 0.0
                negCdf = 1.0
            }
        } else {
            val absX = abs(x)
            if (absX >= 38.0) {
                pdf = 0.0
                if (x >= 0.0) {
                    cdf = 1.0
                    negCdf = 0.0
                } else {
                    cdf = 0.0
                    negCdf = 1.0
                }
            } else {
                pdf = exp(-0.5 * x * x) * INV_SQRT_2PI
                val t = 1.0 / (1.0 + 0.2316419 * absX)
                val poly = t * (
                    0.319381530 + t * (
                        -0.356563782 + t * (
                            1.781477937 + t * (
                                -1.821255978 + t * 1.330274429
                            )
                        )
                    )
                )
                val tail = pdf * poly
                if (x >= 0.0) {
                    cdf = 1.0 - tail
                    negCdf = tail
                } else {
                    cdf = tail
                    negCdf = 1.0 - tail
                }
            }
        }
        return block(pdf, cdf, negCdf)
    }

    /**
     * Standard normal density `φ(x)`, `Φ(x)`, and `Φ(-x)` sharing ONE `exp()` call and
     * avoiding `1.0 - Φ(x)` cancellation in deep-OTM put tails.
     */
    fun normalPdfCdfAndNeg(x: Double): NormalPdfCdf =
        evalNormalPdfCdfAndNeg(x) { pdf, cdf, negCdf -> NormalPdfCdf(pdf, cdf, negCdf) }

    /** Standard normal CDF `Φ(z)` (Abramowitz & Stegun 26.2.17, max error < 7.5e-8). */
    fun normalCdf(z: Double): Double {
        if (z.isNaN()) return Double.NaN
        if (!z.isFinite()) return if (z > 0.0) 1.0 else 0.0
        if (z >= 8.5) return 1.0
        if (z <= -38.0) return 0.0
        return evalNormalPdfCdfAndNeg(z) { _, cdf, _ -> cdf }
    }

    /** European Black-Scholes price and delta per share. */
    fun blackScholes(
        right: OptionRight,
        spot: Double,
        strike: Double,
        years: Double,
        volatility: Double,
        rate: Double = RISK_FREE_RATE
    ): BsPriced? {
        fun usable(v: Double) = v.isFinite() && v > 0.0
        if (!(usable(spot) && usable(strike) && usable(years) && usable(volatility) && rate.isFinite())) {
            return null
        }
        val spread = volatility * sqrt(years)
        if (!spread.isFinite() || spread <= 0.0) return null
        val d1 = (ln(spot / strike) + (rate + 0.5 * volatility * volatility) * years) / spread
        val d2 = d1 - spread
        val discounted = strike * exp(-rate * years)
        return evalNormalPdfCdfAndNeg(d1) { _, nD1, nNegD1 ->
            val theoretical: Double
            val delta: Double
            if (right == OptionRight.CALL) {
                theoretical = spot * nD1 - discounted * normalCdf(d2)
                delta = nD1
            } else {
                theoretical = discounted * normalCdf(-d2) - spot * nNegD1
                delta = -nNegD1
            }
            if (theoretical.isFinite() && delta.isFinite()) BsPriced(theoretical, delta) else null
        }
    }

    /** Computes full Black-Scholes Greeks from already-converged [SolvedIv] with zero extra BS passes. */
    internal fun greeksFromSolved(
        solved: SolvedIv,
        spot: Double,
        prepaid: Double,
        expYield: Double,
        years: Double,
        rate: Double,
        yieldRate: Double
    ): BsEstimate? {
        val price = max(0.0, solved.theoretical)
        val delta = solved.delta * expYield
        val gamma = solved.pdfD1 * expYield / (spot * solved.width)
        val vega = prepaid * solved.pdfD1 * solved.sqrtT / 100.0
        val rho = (spot * delta - price) * years / 100.0
        val ivSpot = solved.iv * spot
        val theta = (rate * price - (rate - yieldRate) * spot * delta - 0.5 * ivSpot * ivSpot * gamma) / 365.0
        return if (solved.theoretical.isFinite() && delta.isFinite() && gamma.isFinite() &&
            vega.isFinite() && theta.isFinite() && rho.isFinite()
        ) {
            BsEstimate(price, delta, gamma, theta, vega, rho)
        } else null
    }

    /** Fast Black-Scholes Greeks using precomputed chain invariants (zero redundant transcendental calls). */
    internal fun greeksPrecomputed(
        right: OptionRight,
        spot: Double,
        strike: Double,
        prepaid: Double,
        expYield: Double,
        discK: Double,
        years: Double,
        sqrtT: Double,
        rT: Double,
        rate: Double,
        yieldRate: Double,
        iv: Double,
        logPrepaidOverStrike: Double = ln(prepaid / strike)
    ): BsEstimate? {
        val width = iv * sqrtT
        if (!width.isFinite() || width <= 0.0) return null
        val d1 = (logPrepaidOverStrike + rT) / width + width * 0.5
        val d2 = d1 - width
        return evalNormalPdfCdfAndNeg(d1) { density, nD1, nNegD1 ->
            val rawTheo: Double
            val rawDelta: Double
            if (right == OptionRight.CALL) {
                rawTheo = prepaid * nD1 - discK * normalCdf(d2)
                rawDelta = nD1
            } else {
                rawTheo = discK * normalCdf(-d2) - prepaid * nNegD1
                rawDelta = -nNegD1
            }
            val price = max(0.0, rawTheo)
            val delta = rawDelta * expYield
            val gamma = density * expYield / (spot * width)
            val vega = prepaid * density * sqrtT / 100.0
            val rho = (spot * delta - price) * years / 100.0
            val ivSpot = iv * spot
            val theta = (rate * price - (rate - yieldRate) * spot * delta - 0.5 * ivSpot * ivSpot * gamma) / 365.0
            if (rawTheo.isFinite() && delta.isFinite() && gamma.isFinite() &&
                vega.isFinite() && theta.isFinite() && rho.isFinite()
            ) {
                BsEstimate(price, delta, gamma, theta, vega, rho)
            } else null
        }
    }

    /**
     * Solves implied volatility in `[0.001, 5.0]` and returns the converged Black-Scholes terms
     * ([SolvedIv]) in one pass so callers can compute all Greeks without re-running Black-Scholes.
     */
    fun impliedVolatilitySolved(
        right: OptionRight,
        spot: Double,
        strike: Double,
        years: Double,
        price: Double,
        rate: Double = RISK_FREE_RATE
    ): SolvedIv? {
        if (!price.isFinite() || price <= 0.0 ||
            !spot.isFinite() || spot <= 0.0 ||
            !strike.isFinite() || strike <= 0.0 ||
            !years.isFinite() || years <= 0.0 ||
            !rate.isFinite()
        ) return null
        val sqrtT = sqrt(years)
        val rT = rate * years
        val discK = strike * exp(-rT)
        return impliedVolatilitySolvedPrecomputed(right, spot, strike, years, sqrtT, rT, discK, price)
    }

    /**
     * Safeguarded Newton-Raphson implied volatility solver with guaranteed bisection fallback
     * in `[0.001, 5.0]` to `1e-7` precision (typically converges in 3–5 iterations vs 26 for bisection).
     */
    fun impliedVolatility(
        right: OptionRight,
        spot: Double,
        strike: Double,
        years: Double,
        price: Double,
        rate: Double = RISK_FREE_RATE
    ): Double? = impliedVolatilitySolved(right, spot, strike, years, price, rate)?.iv

    /** Fast IV solver sharing chain-level `sqrtT`, `rT`, `discK`, and optional `logSpotOverStrike`. */
    internal fun impliedVolatilityPrecomputed(
        right: OptionRight,
        spot: Double,
        strike: Double,
        years: Double,
        sqrtT: Double,
        rT: Double,
        discK: Double,
        price: Double,
        logSpotOverStrike: Double = ln(spot / strike)
    ): Double? = impliedVolatilitySolvedPrecomputed(
        right, spot, strike, years, sqrtT, rT, discK, price, logSpotOverStrike
    )?.iv

    private fun bsPricePrecomputed(
        isCall: Boolean,
        spot: Double,
        discK: Double,
        logTerm: Double,
        sqrtT: Double,
        vol: Double
    ): Double {
        val spread = vol * sqrtT
        val d1 = logTerm / spread + 0.5 * spread
        val d2 = d1 - spread
        return if (isCall) {
            spot * normalCdf(d1) - discK * normalCdf(d2)
        } else {
            discK * normalCdf(-d2) - spot * normalCdf(-d1)
        }
    }

    private fun solveAtPrecomputed(
        isCall: Boolean,
        spot: Double,
        discK: Double,
        logTerm: Double,
        sqrtT: Double,
        vol: Double
    ): SolvedIv? {
        val spread = vol * sqrtT
        if (!spread.isFinite() || spread <= 0.0) return null
        val d1 = logTerm / spread + 0.5 * spread
        val d2 = d1 - spread
        return evalNormalPdfCdfAndNeg(d1) { pdf1, nD1, nNegD1 ->
            val theo: Double
            val delta: Double
            if (isCall) {
                theo = spot * nD1 - discK * normalCdf(d2)
                delta = nD1
            } else {
                theo = discK * normalCdf(-d2) - spot * nNegD1
                delta = -nNegD1
            }
            if (theo.isFinite() && delta.isFinite()) {
                SolvedIv(vol, theo, delta, pdf1, sqrtT, spread)
            } else null
        }
    }

    private fun isWithinSolverBounds(
        isCall: Boolean,
        spot: Double,
        discK: Double,
        logTerm: Double,
        sqrtT: Double,
        price: Double,
        sawBelow: Boolean,
        checkedLow: Boolean,
        sawAbove: Boolean,
        checkedHigh: Boolean
    ): Boolean {
        if (!sawBelow && !checkedLow) {
            val lowP = bsPricePrecomputed(isCall, spot, discK, logTerm, sqrtT, 0.001)
            if (!lowP.isFinite() || price <= lowP) return false
        }
        if (!sawAbove && !checkedHigh) {
            val highP = bsPricePrecomputed(isCall, spot, discK, logTerm, sqrtT, 5.0)
            if (!highP.isFinite() || price >= highP) return false
        }
        return true
    }

    /**
     * Fused hybrid Newton-bisection IV solver returning converged [SolvedIv] terms in one pass.
     * Preserves exact safeguarded Newton-bisection (`iter < 12 && vega > 1e-12 && absDiff < prevAbsDiff * 0.99`,
     * 64-iter cap) and `isWithinSolverBounds()` plateau checks with zero per-call closure allocations.
     */
    internal fun impliedVolatilitySolvedPrecomputed(
        right: OptionRight,
        spot: Double,
        strike: Double,
        years: Double,
        sqrtT: Double,
        rT: Double,
        discK: Double,
        price: Double,
        logSpotOverStrike: Double = ln(spot / strike)
    ): SolvedIv? {
        if (!price.isFinite() || price <= 0.0 || !discK.isFinite() || discK <= 0.0) return null
        val logTerm = logSpotOverStrike + rT
        val isCall = right == OptionRight.CALL

        var low = 0.001
        var high = 5.0

        // Fast analytical no-arbitrage bounds before any Black-Scholes evaluation.
        val minBound = if (isCall) max(0.0, spot - discK) else max(0.0, discK - spot)
        val maxBound = if (isCall) spot else discK
        if (price <= minBound || price >= maxBound) return null

        // Initial guess: Brenner-Subrahmanyam near ATM, Manaster-Koehler inflection point away from ATM.
        val rawGuess = if (abs(logTerm) < 1e-4) {
            val callEquiv = if (isCall) price else price + spot - discK
            (callEquiv / spot) * (SQRT_2PI / sqrtT)
        } else {
            sqrt(2.0 * abs(logTerm) / years)
        }
        var sigma = if (rawGuess.isFinite()) rawGuess.coerceIn(low + 1e-5, high - 1e-5) else 0.3
        var sawBelow = false
        var sawAbove = false
        var checkedLow = false
        var checkedHigh = false

        var prevAbsDiff = Double.POSITIVE_INFINITY
        for (iter in 0 until 64) {
            val spread = sigma * sqrtT
            val d1 = logTerm / spread + 0.5 * spread
            val d2 = d1 - spread
            var pdf1 = 0.0
            var p = Double.NaN
            var delta = Double.NaN
            evalNormalPdfCdfAndNeg(d1) { pdf, nD1, nNegD1 ->
                pdf1 = pdf
                if (isCall) {
                    p = spot * nD1 - discK * normalCdf(d2)
                    delta = nD1
                } else {
                    p = discK * normalCdf(-d2) - spot * nNegD1
                    delta = -nNegD1
                }
            }
            if (!p.isFinite()) return null

            val diff = p - price
            if (diff < 0.0) {
                low = sigma
                sawBelow = true
            } else if (diff > 0.0) {
                high = sigma
                sawAbove = true
            } else {
                // Exact hit (or flat IEEE-754 plateau): verify strict interior bounds before returning.
                return if (isWithinSolverBounds(isCall, spot, discK, logTerm, sqrtT, price, sawBelow, checkedLow, sawAbove, checkedHigh)) {
                    SolvedIv(sigma, p, delta, pdf1, sqrtT, spread)
                } else null
            }

            val width = high - low
            if (width <= 1e-7) {
                return if (isWithinSolverBounds(isCall, spot, discK, logTerm, sqrtT, price, sawBelow, checkedLow, sawAbove, checkedHigh)) {
                    solveAtPrecomputed(isCall, spot, discK, logTerm, sqrtT, (low + high) * 0.5)
                } else null
            }

            val absDiff = abs(diff)
            val vega = spot * pdf1 * sqrtT
            // Safeguarded Newton-Raphson for the first 12 iterations when vega is healthy and making
            // rapid progress; fall back to guaranteed bisection on convex tails or slow convergence.
            val useNewton = iter < 12 && vega > 1e-12 && absDiff < prevAbsDiff * 0.99
            prevAbsDiff = absDiff

            if (useNewton) {
                val step = diff / vega
                if (abs(step) <= 1e-7) {
                    return if (isWithinSolverBounds(isCall, spot, discK, logTerm, sqrtT, price, sawBelow, checkedLow, sawAbove, checkedHigh)) {
                        SolvedIv(sigma, p, delta, pdf1, sqrtT, spread)
                    } else null
                }
                val next = sigma - step
                if (next <= low) {
                    if (!sawBelow && !checkedLow) {
                        checkedLow = true
                        val lowP = bsPricePrecomputed(isCall, spot, discK, logTerm, sqrtT, 0.001)
                        if (!lowP.isFinite() || price <= lowP) return null
                    }
                    sigma = (low + high) * 0.5
                } else if (next >= high) {
                    if (!sawAbove && !checkedHigh) {
                        checkedHigh = true
                        val highP = bsPricePrecomputed(isCall, spot, discK, logTerm, sqrtT, 5.0)
                        if (!highP.isFinite() || price >= highP) return null
                    }
                    sigma = (low + high) * 0.5
                } else {
                    sigma = next
                }
            } else {
                if (diff > 0.0 && !sawBelow && !checkedLow) {
                    checkedLow = true
                    val lowP = bsPricePrecomputed(isCall, spot, discK, logTerm, sqrtT, 0.001)
                    if (!lowP.isFinite() || price <= lowP) return null
                } else if (diff < 0.0 && !sawAbove && !checkedHigh) {
                    checkedHigh = true
                    val highP = bsPricePrecomputed(isCall, spot, discK, logTerm, sqrtT, 5.0)
                    if (!highP.isFinite() || price >= highP) return null
                }
                sigma = (low + high) * 0.5
            }
        }
        return if (isWithinSolverBounds(isCall, spot, discK, logTerm, sqrtT, price, sawBelow, checkedLow, sawAbove, checkedHigh)) {
            solveAtPrecomputed(isCall, spot, discK, logTerm, sqrtT, (low + high) * 0.5)
        } else null
    }

    /** Uncrossed quote midpoint; `null` if either side is missing, non-positive, or crossed. */
    fun midPrice(bid: Double?, ask: Double?): Double? {
        if (bid == null || ask == null) return null
        return if (bid.isFinite() && ask.isFinite() && bid > 0.0 && ask >= bid) {
            (bid + ask) * 0.5
        } else null
    }

    fun intrinsic(right: OptionRight, spot: Double, strike: Double): Double = when (right) {
        OptionRight.CALL -> max(0.0, spot - strike)
        OptionRight.PUT -> max(0.0, strike - spot)
    }

    fun breakEven(right: OptionRight, strike: Double, premium: Double): Double? {
        val price = when (right) {
            OptionRight.CALL -> strike + premium
            OptionRight.PUT -> strike - premium
        }
        return if (price.isFinite() && price >= 0.0 && premium >= 0.0 && strike > 0.0) price else null
    }

    /** 16:00 America/New_York close on [expiryDay] (days since 1970-01-01), in UTC epoch ms. */
    fun expiryCloseMs(expiryDay: Long): Long {
        EXPIRY_CLOSE_CACHE[expiryDay]?.let { return it }
        val date = LocalDate.ofEpochDay(expiryDay)
        val ms = date.atTime(CLOSE_TIME).atZone(NEW_YORK).toInstant().toEpochMilli()
        if (EXPIRY_CLOSE_CACHE.size > 1024) EXPIRY_CLOSE_CACHE.clear()
        EXPIRY_CLOSE_CACHE[expiryDay] = ms
        return ms
    }

    /** Calendar days in New York remaining until [expiryDay], or `null` after expiry close. */
    fun daysToExpiry(expiryDay: Long, nowMs: Long): Long? {
        if (nowMs >= expiryCloseMs(expiryDay)) return null
        val todayNy = java.time.Instant.ofEpochMilli(nowMs).atZone(NEW_YORK).toLocalDate().toEpochDay()
        return max(0L, expiryDay - todayNy)
    }

    /** Remaining years (on a 365-day year) from [nowMs] to the New York close of [expiryDay]. */
    fun yearsToExpiry(expiryDay: Long, nowMs: Long): Double =
        max(0L, expiryCloseMs(expiryDay) - nowMs).toDouble() / YEAR_MS

    /**
     * Standard US monthly equity options expire on the third Friday of the month (DOM 15..21).
     * Any other expiration date is a weekly (or non-standard) expiration.
     */
    fun isWeeklyExpiry(expiryDay: Long): Boolean {
        val date = LocalDate.ofEpochDay(expiryDay)
        val isThirdFriday = date.dayOfWeek == DayOfWeek.FRIDAY && date.dayOfMonth in 15..21
        return !isThirdFriday
    }

    /** Expiration P&L at the front expiry in dollars (including multiplier, excluding fees). */
    fun payoff(
        legs: List<PayoffLeg>,
        netEntry: Double,
        multiplier: Double,
        spot: Double
    ): Double? {
        if (legs.isEmpty() || !spot.isFinite() || spot < 0.0 || !netEntry.isFinite() || multiplier <= 0.0) {
            return null
        }
        var net = -netEntry
        for (i in legs.indices) {
            val leg = legs[i]
            if (leg.quantity == 0 || !leg.strike.isFinite() || leg.strike <= 0.0) return null
            val rem = leg.remaining
            val value = if (rem != null) {
                rem.first.markAt(spot, rem.second, leg.right, leg.strike) ?: return null
            } else {
                intrinsic(leg.right, spot, leg.strike)
            }
            net += value * leg.quantity.toDouble()
        }
        val pnl = net * multiplier
        return if (pnl.isFinite()) pnl else null
    }

    /** Fast zero-allocation unboxed payoff evaluation (`Double.NaN` on invalid input). */
    internal fun payoffUnboxed(
        prepared: PreparedPayoff,
        netEntry: Double,
        multiplier: Double,
        spot: Double
    ): Double = prepared.evalUnboxed(netEntry, multiplier, spot)

    /** Fast zero-allocation unboxed payoff evaluation reusing `logSpot = ln(spot)`. */
    internal fun payoffLogSpotUnboxed(
        prepared: PreparedPayoff,
        netEntry: Double,
        multiplier: Double,
        spot: Double,
        logSpot: Double
    ): Double = prepared.evalLogSpotUnboxed(netEntry, multiplier, spot, logSpot)

    /** Fast zero-allocation payoff evaluation using precomputed [PreparedPayoff]. */
    internal fun payoffFast(
        prepared: PreparedPayoff,
        netEntry: Double,
        multiplier: Double,
        spot: Double
    ): Double? = prepared.eval(netEntry, multiplier, spot)

    /** Theoretical Black-Scholes T+0 P&L at [spot] in dollars. */
    fun payoffT0(
        legs: List<Triple<BsModel, Double, Int>>,
        netEntry: Double,
        multiplier: Double,
        spot: Double
    ): Double? {
        if (legs.isEmpty() || !spot.isFinite() || spot < 0.0 || !netEntry.isFinite() || multiplier <= 0.0) {
            return null
        }
        var net = -netEntry
        for (i in legs.indices) {
            val (model, iv, qty) = legs[i]
            val mark = model.markAt(spot, iv) ?: return null
            net += mark * qty.toDouble()
        }
        val pnl = net * multiplier
        return if (pnl.isFinite()) pnl else null
    }

    /**
     * Exact max profit, max loss (with asymptotic `slopeInf` check), and sorted/deduped breakevens.
     */
    fun payoffSummary(
        legs: List<PayoffLeg>,
        netEntry: Double,
        multiplier: Double,
        spot: Double
    ): PayoffSummary? {
        if (legs.isEmpty() || !spot.isFinite() || spot <= 0.0 || !netEntry.isFinite() || multiplier <= 0.0) {
            return null
        }
        val prepared = PreparedPayoff.fromPayoffLegs(legs) ?: return null
        return payoffSummaryFast(prepared, netEntry, multiplier, spot)
    }

    internal fun payoffSummaryFast(
        prepared: PreparedPayoff,
        netEntry: Double,
        multiplier: Double,
        spot: Double
    ): PayoffSummary? {
        val legCount = prepared.size
        if (legCount == 0 || !spot.isFinite() || spot <= 0.0 || !netEntry.isFinite() || multiplier <= 0.0) {
            return null
        }
        var slopeInf = 0.0
        for (i in 0 until legCount) {
            if (prepared.rights[i] == OptionRight.CALL) slopeInf += prepared.quantities[i] * multiplier
        }

        if (prepared.hasDeferred) {
            var minK = spot
            var maxK = spot
            for (i in 0 until legCount) {
                val k = prepared.strikes[i]
                if (k < minK) minK = k
                if (k > maxK) maxK = k
            }
            val span = max(max(spot * 0.25, (maxK - minK) * 0.75), 1.0)
            val low = max(0.0, minK - span)
            val high = maxK + span
            val steps = 128
            val count = steps + 1 + if (low > 0.0) 1 else 0
            val xs = DoubleArray(count)
            val ys = DoubleArray(count)
            var idx = 0
            if (low > 0.0) {
                val y0 = prepared.evalLogSpotUnboxed(netEntry, multiplier, 0.0, Double.NEGATIVE_INFINITY)
                if (y0.isNaN()) return null
                xs[idx] = 0.0
                ys[idx] = y0
                idx++
            }
            val invSteps = (high - low) / steps.toDouble()
            for (i in 0..steps) {
                val x = low + i.toDouble() * invSteps
                val logX = if (x > 0.0) ln(x) else Double.NEGATIVE_INFINITY
                val y = prepared.evalLogSpotUnboxed(netEntry, multiplier, x, logX)
                if (y.isNaN()) return null
                xs[idx] = x
                ys[idx] = y
                idx++
            }
            var maxP = Double.NEGATIVE_INFINITY
            var minP = Double.POSITIVE_INFINITY
            for (i in 0 until idx) {
                val y = ys[i]
                if (y > maxP) maxP = y
                if (y < minP) minP = y
            }
            val rawBe = ArrayList<Double>(4)
            for (i in 0 until idx - 1) {
                val x1 = xs[i]
                val y1 = ys[i]
                val x2 = xs[i + 1]
                val y2 = ys[i + 1]
                if (abs(y1) < 1e-6 && x1 > 0.0) {
                    rawBe.add(x1)
                } else if ((y1 < 0.0 && y2 > 0.0) || (y1 > 0.0 && y2 < 0.0)) {
                    rawBe.add(x1 + (x2 - x1) * (-y1) / (y2 - y1))
                }
            }
            if (idx > 0) {
                val lastX = xs[idx - 1]
                val lastY = ys[idx - 1]
                if (abs(lastY) < 1e-6 && lastX > 0.0) {
                    rawBe.add(lastX)
                } else if (abs(slopeInf) > 1e-9 && lastY * slopeInf < 0.0) {
                    val cross = lastX - lastY / slopeInf
                    if (cross.isFinite() && cross > lastX) rawBe.add(cross)
                }
            }
            if (slopeInf > 1e-9) {
                maxP = Double.POSITIVE_INFINITY
            } else if (slopeInf < -1e-9) {
                minP = Double.NEGATIVE_INFINITY
            }
            return PayoffSummary(
                netDebit = netEntry,
                maxProfit = if (maxP.isFinite()) maxP else null,
                maxLoss = if (minP.isFinite()) minP else null,
                breakevens = sortAndDedup(rawBe, eps = 1e-3)
            )
        }

        // Single-expiry exact piecewise-linear analysis.
        val rawKnots = ArrayList<Double>(legCount + 1)
        rawKnots.add(0.0)
        for (i in 0 until legCount) rawKnots.add(prepared.strikes[i])
        val knots = sortAndDedup(rawKnots, eps = 1e-9)
        val ys = DoubleArray(knots.size)
        var maxP = Double.NEGATIVE_INFINITY
        var minP = Double.POSITIVE_INFINITY
        for (i in knots.indices) {
            val y = prepared.evalLogSpotUnboxed(netEntry, multiplier, knots[i], Double.NEGATIVE_INFINITY)
            if (y.isNaN()) return null
            ys[i] = y
            if (y > maxP) maxP = y
            if (y < minP) minP = y
        }

        val rawBe = ArrayList<Double>(4)
        for (i in 0 until knots.size - 1) {
            val x1 = knots[i]
            val y1 = ys[i]
            val x2 = knots[i + 1]
            val y2 = ys[i + 1]
            if (abs(y1) < 1e-6 && x1 > 0.0) {
                rawBe.add(x1)
            } else if ((y1 < 0.0 && y2 > 0.0) || (y1 > 0.0 && y2 < 0.0)) {
                rawBe.add(x1 + (x2 - x1) * (-y1) / (y2 - y1))
            }
        }
        if (knots.isNotEmpty()) {
            val lastX = knots[knots.size - 1]
            val lastY = ys[knots.size - 1]
            if (abs(lastY) < 1e-6 && lastX > 0.0) {
                rawBe.add(lastX)
            } else if (abs(slopeInf) > 1e-9 && lastY * slopeInf < 0.0) {
                val cross = lastX - lastY / slopeInf
                if (cross.isFinite() && cross > lastX) rawBe.add(cross)
            }
            if (slopeInf > 1e-9) {
                maxP = Double.POSITIVE_INFINITY
            } else if (slopeInf < -1e-9) {
                minP = Double.NEGATIVE_INFINITY
            }
        }

        return PayoffSummary(
            netDebit = netEntry,
            maxProfit = if (maxP.isFinite()) maxP else null,
            maxLoss = if (minP.isFinite()) minP else null,
            breakevens = sortAndDedup(rawBe, eps = 1e-4)
        )
    }

    internal fun sortAndDedup(values: List<Double>, eps: Double): List<Double> {
        if (values.isEmpty()) return emptyList()
        val sorted = values.sorted()
        val out = ArrayList<Double>(sorted.size)
        for (v in sorted) {
            if (out.isEmpty() || abs(v - out.last()) > eps) {
                out.add(v)
            }
        }
        return out
    }
}
