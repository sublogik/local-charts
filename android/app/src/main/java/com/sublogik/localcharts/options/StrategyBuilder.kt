package com.sublogik.localcharts.options

import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.sqrt

/** Built-in read-only option strategy presets matching desktop `options::math::Strategy`. */
enum class StrategyPreset(val legTemplates: List<Triple<Int, OptionRight, Int>>) {
    VERTICAL(
        listOf(
            Triple(0, OptionRight.CALL, 1),
            Triple(1, OptionRight.CALL, -1)
        )
    ),
    STRADDLE(
        listOf(
            Triple(0, OptionRight.CALL, 1),
            Triple(0, OptionRight.PUT, 1)
        )
    ),
    STRANGLE(
        listOf(
            Triple(-1, OptionRight.PUT, 1),
            Triple(1, OptionRight.CALL, 1)
        )
    ),
    IRON_CONDOR(
        listOf(
            Triple(-2, OptionRight.PUT, 1),
            Triple(-1, OptionRight.PUT, -1),
            Triple(1, OptionRight.CALL, -1),
            Triple(2, OptionRight.CALL, 1)
        )
    ),
    BUTTERFLY(
        listOf(
            Triple(-1, OptionRight.CALL, 1),
            Triple(0, OptionRight.CALL, -2),
            Triple(1, OptionRight.CALL, 1)
        )
    ),
    CALENDAR(
        listOf(
            Triple(0, OptionRight.CALL, -1),
            Triple(0, OptionRight.CALL, 1)
        )
    ),
    RISK_REVERSAL(
        listOf(
            Triple(-1, OptionRight.PUT, -1),
            Triple(1, OptionRight.CALL, 1)
        )
    ),
    CUSTOM(emptyList());

    companion object {
        val QUICK: List<StrategyPreset> = listOf(
            VERTICAL, STRADDLE, STRANGLE, IRON_CONDOR, BUTTERFLY, CALENDAR
        )
    }
}

/** One signed leg in the read-only strategy basket (`quantity > 0` = Buy, `quantity < 0` = Sell). */
data class StrategyLeg(
    val contract: OptionContractQuote,
    val quantity: Int
)

/** Aggregate net Greeks across a strategy basket (per share, matching leg conventions). */
data class StrategyGreeks(
    val delta: Double? = null,
    val theta: Double? = null,
    val gamma: Double? = null,
    val vega: Double? = null
)

/** Precomputed single-pass Strategy Builder analysis (summary, PoP, Greeks, payoff plot). */
internal data class StrategyAnalysis(
    val netEntry: Double?,
    val summary: PayoffSummary?,
    val pop: Double?,
    val extrinsic: Double?,
    val greeks: StrategyGreeks,
    val plot: PayoffPlotData?
)

/**
 * Single-entry revision cache for [StrategyAnalysis] so repeated UI renders, scrolls,
 * column toggles, or builder open/close events do zero Black-Scholes or quadrature work.
 * Publishes an immutable [Entry] through a single `@Volatile` reference (zero torn reads)
 * and keys on `frontChain` identity so updated chain snapshots never return stale PoP.
 */
internal class StrategyAnalysisCache {
    private class Entry(
        val basket: StrategyBasket,
        val frontChain: OptionChainData?,
        val spotBits: Long,
        val nowMs: Long,
        val analysis: StrategyAnalysis
    )

    @Volatile
    private var entry: Entry? = null

    fun getOrCompute(
        basket: StrategyBasket,
        frontChain: OptionChainData?,
        spot: Double?,
        nowMs: Long,
        frontAnalytics: ChainAnalytics? = null
    ): StrategyAnalysis {
        val spotBits = spot?.takeIf { it.isFinite() && it > 0.0 }?.toBits() ?: Long.MIN_VALUE
        val current = entry
        if (current != null &&
            current.frontChain === frontChain &&
            current.spotBits == spotBits &&
            current.nowMs == nowMs &&
            current.basket == basket
        ) {
            return current.analysis
        }
        val computed = basket.analyze(frontChain, spot, nowMs, frontAnalytics)
        entry = Entry(basket, frontChain, spotBits, nowMs, computed)
        return computed
    }

    fun clear() {
        entry = null
    }
}

/**
 * Immutable multi-leg read-only option strategy basket.
 * Strictly for analysis — zero order submission or broker account mutation.
 */
data class StrategyBasket(val legs: List<StrategyLeg> = emptyList()) {

    val isEmpty: Boolean get() = legs.isEmpty()

    fun quantityFor(symbol: String): Int? =
        legs.firstOrNull { it.contract.symbol == symbol }?.quantity

    fun allows(contract: OptionContractQuote, change: Int): Boolean {
        if (change == 0 || abs(change.toLong()) > MAX_QTY) return false
        val existing = legs.firstOrNull { it.contract.symbol == contract.symbol }
        if (existing != null) {
            return abs(existing.quantity.toLong() + change.toLong()) <= MAX_QTY
        }
        val firstUnderlying = legs.firstOrNull()?.contract?.underlying
        return legs.size < MAX_LEGS && (firstUnderlying == null || firstUnderlying == contract.underlying)
    }

    /** Opposite clicks reduce a leg's ratio and drop it at zero instead of adding duplicates. */
    fun adjust(contract: OptionContractQuote, change: Int): StrategyBasket? {
        if (!allows(contract, change)) return null
        val idx = legs.indexOfFirst { it.contract.symbol == contract.symbol }
        val next = legs.toMutableList()
        if (idx >= 0) {
            val updated = next[idx].quantity + change
            if (updated == 0) next.removeAt(idx) else next[idx] = next[idx].copy(quantity = updated)
        } else {
            next.add(StrategyLeg(contract, change))
        }
        return StrategyBasket(next)
    }

    fun removeAt(index: Int): StrategyBasket {
        if (index !in legs.indices) return this
        val next = legs.toMutableList()
        next.removeAt(index)
        return StrategyBasket(next)
    }

    fun flipAt(index: Int): StrategyBasket {
        if (index !in legs.indices) return this
        val next = legs.toMutableList()
        next[index] = next[index].copy(quantity = -next[index].quantity)
        return StrategyBasket(next)
    }

    /** Flips Buy <-> Sell across every leg. */
    fun invert(): StrategyBasket? {
        if (legs.isEmpty()) return null
        return StrategyBasket(legs.map { it.copy(quantity = -it.quantity) })
    }

    /**
     * Scales the strategy by `delta` whole ratio units using the GCD of leg quantities,
     * preserving ratio structures like `1:-2:1 <-> 2:-4:2` Butterflies.
     */
    fun scaleQty(delta: Int): StrategyBasket? {
        if (legs.isEmpty() || delta == 0) return null
        val mult = legs.map { abs(it.quantity) }.reduce(::gcd).coerceAtLeast(1)
        val nextMult = mult.toLong() + delta.toLong()
        if (nextMult <= 0L) return null
        val scaled = ArrayList<StrategyLeg>(legs.size)
        for (leg in legs) {
            val base = leg.quantity / mult
            val q = base.toLong() * nextMult
            if (q == 0L || abs(q) > MAX_QTY) return null
            scaled.add(leg.copy(quantity = q.toInt()))
        }
        return StrategyBasket(scaled)
    }

    /** Shifts every leg by [delta] strike steps (`+1` up, `-1` down) within its expiry chain. */
    fun shiftStrikes(chainsByExpiry: Map<Long, OptionChainData>, delta: Int): StrategyBasket? {
        if (legs.isEmpty() || delta == 0) return null
        val updated = ArrayList<StrategyLeg>(legs.size)
        for (leg in legs) {
            val chain = chainsByExpiry[leg.contract.expiryDay] ?: return null
            val idx = findStrikeIndex(chain, leg.contract.strike) ?: return null
            val nextIdx = idx + delta
            if (nextIdx !in chain.rows.indices) return null
            val nextContract = chain.rows[nextIdx].contract(leg.contract.right) ?: return null
            updated.add(StrategyLeg(nextContract, leg.quantity))
        }
        return StrategyBasket(updated)
    }

    /**
     * Widens (`delta > 0`) or narrows (`delta < 0`) multi-leg spreads symmetrically around
     * the strike midpoint:
     * - Butterfly center strike stays anchored (`step = 0`) while wings move outward/inward.
     * - Single-strike Straddle pushes Calls up and Puts down.
     */
    fun widenSpread(chainsByExpiry: Map<Long, OptionChainData>, delta: Int): StrategyBasket? {
        if (legs.size < 2 || delta == 0) return null
        val minK = legs.minOf { it.contract.strike }
        val maxK = legs.maxOf { it.contract.strike }
        val midK = (minK + maxK) * 0.5
        val singleStrike = abs(maxK - minK) < 1e-9

        var next = StrategyBasket()
        for (leg in legs) {
            val chain = chainsByExpiry[leg.contract.expiryDay] ?: return null
            val idx = findStrikeIndex(chain, leg.contract.strike) ?: return null
            val step = when {
                singleStrike -> if (leg.contract.right == OptionRight.CALL) delta else -delta
                abs(leg.contract.strike - midK) < 1e-9 -> 0
                leg.contract.strike < midK -> -delta
                else -> delta
            }
            val nextIdx = idx + step
            if (nextIdx !in chain.rows.indices) return null
            val nextContract = chain.rows[nextIdx].contract(leg.contract.right) ?: return null
            next = next.adjust(nextContract, leg.quantity) ?: return null
        }
        return if (next.legs.size == legs.size) next else null
    }

    /** Nudges one leg's strike by [delta] steps without colliding with another existing leg. */
    fun nudgeLegStrike(
        chainsByExpiry: Map<Long, OptionChainData>,
        index: Int,
        delta: Int
    ): StrategyBasket? {
        if (index !in legs.indices || delta == 0) return null
        val leg = legs[index]
        val chain = chainsByExpiry[leg.contract.expiryDay] ?: return null
        val idx = findStrikeIndex(chain, leg.contract.strike) ?: return null
        val nextIdx = idx + delta
        if (nextIdx !in chain.rows.indices) return null
        val nextContract = chain.rows[nextIdx].contract(leg.contract.right) ?: return null
        if (legs.indices.any { it != index && legs[it].contract.symbol == nextContract.symbol }) {
            return null
        }
        val next = legs.toMutableList()
        next[index] = StrategyLeg(nextContract, leg.quantity)
        return StrategyBasket(next)
    }

    /** Signed net entry price per share using mid (falling back to last). Positive = debit, negative = credit. */
    fun analysisNet(): Double? {
        if (legs.isEmpty()) return null
        var net = 0.0
        for (leg in legs) {
            val mark = leg.contract.markPrice ?: return null
            net += mark * leg.quantity.toDouble()
        }
        return if (net.isFinite()) net else null
    }

    /** Total signed extrinsic (time) value per share across all legs. */
    fun extrinsic(spot: Double?, nowMs: Long): Double? {
        if (legs.isEmpty() || spot == null || !spot.isFinite() || spot <= 0.0) return null
        var sum = 0.0
        for (leg in legs) {
            val tv = leg.contract.figures(spot, nowMs).timeValue ?: return null
            sum += tv * leg.quantity.toDouble()
        }
        return if (sum.isFinite()) sum else null
    }

    /** Aggregate Greeks across all legs; any missing leg nullifies that Greek. */
    fun greeks(spot: Double?, nowMs: Long): StrategyGreeks {
        if (legs.isEmpty() || spot == null || !spot.isFinite() || spot <= 0.0) return StrategyGreeks()
        val computed = legs.map { it.quantity.toDouble() to it.contract.figures(spot, nowMs) }
        fun sumOf(extract: (ComputedFigures) -> Double?): Double? {
            var acc = 0.0
            for ((q, f) in computed) {
                val v = extract(f) ?: return null
                acc += v * q
            }
            return if (acc.isFinite()) acc else null
        }
        return StrategyGreeks(
            delta = sumOf { it.delta },
            theta = sumOf { it.theta },
            gamma = sumOf { it.gamma },
            vega = sumOf { it.vega }
        )
    }

    /** Builds [PayoffLeg] inputs for front-expiry payoff & summary calculation. */
    fun payoffLegs(spot: Double?, nowMs: Long): List<PayoffLeg>? {
        if (legs.isEmpty()) return null
        val frontExpiry = legs.minOf { it.contract.expiryDay }
        val result = ArrayList<PayoffLeg>(legs.size)
        for (leg in legs) {
            val c = leg.contract
            val remaining = if (c.expiryDay == frontExpiry) {
                null
            } else {
                val s = spot?.takeIf { it.isFinite() && it > 0.0 } ?: return null
                val iv = c.figures(s, nowMs).iv ?: return null
                val years = (c.expiryDay - frontExpiry).toDouble() / 365.0
                if (years <= 0.0) return null
                val model = BsModel(
                    spot = s,
                    strike = c.strike,
                    right = c.right,
                    years = years,
                    rate = OptionsMath.RISK_FREE_RATE,
                    yieldRate = 0.0
                )
                model to iv
            }
            result.add(PayoffLeg(c.strike, c.right, leg.quantity, remaining))
        }
        return result
    }

    /** Builds Black-Scholes T+0 curve leg inputs. */
    fun t0Legs(spot: Double?, nowMs: Long): List<Triple<BsModel, Double, Int>>? {
        val s = spot?.takeIf { it.isFinite() && it > 0.0 } ?: return null
        if (legs.isEmpty()) return null
        val out = ArrayList<Triple<BsModel, Double, Int>>(legs.size)
        for (leg in legs) {
            val c = leg.contract
            val iv = c.figures(s, nowMs).iv ?: return null
            val years = OptionsMath.yearsToExpiry(c.expiryDay, nowMs)
            if (years <= 0.0) return null
            val model = BsModel(
                spot = s,
                strike = c.strike,
                right = c.right,
                years = years,
                rate = OptionsMath.RISK_FREE_RATE,
                yieldRate = 0.0
            )
            out.add(Triple(model, iv, leg.quantity))
        }
        return out
    }

    fun payoffSummary(spot: Double?, nowMs: Long, netEntry: Double): PayoffSummary? {
        val s = spot?.takeIf { it.isFinite() && it > 0.0 } ?: return null
        val pLegs = payoffLegs(s, nowMs) ?: return null
        val multiplier = legs.firstOrNull()?.contract?.multiplier ?: 100.0
        return OptionsMath.payoffSummary(pLegs, netEntry, multiplier, s)
    }

    /**
     * Single-pass Strategy Builder analysis:
     * - Computes each leg's [ComputedFigures] ONCE (reusing [frontAnalytics] when in [frontChain])
     * - Builds [PayoffLeg], [PreparedPayoff], and T+0 legs ONCE
     * - Evaluates [PayoffSummary], exact/quadrature [pop], and [PayoffPlotData] without redundant passes
     */
    internal fun analyze(
        frontChain: OptionChainData?,
        spot: Double?,
        nowMs: Long,
        frontAnalytics: ChainAnalytics? = null
    ): StrategyAnalysis {
        if (legs.isEmpty()) {
            return StrategyAnalysis(null, null, null, null, StrategyGreeks(), null)
        }
        val netEntry = analysisNet()
        val s = spot?.takeIf { it.isFinite() && it > 0.0 }
        if (netEntry == null || s == null) {
            return StrategyAnalysis(netEntry, null, null, null, StrategyGreeks(), null)
        }

        val usableFrontAnalytics = if (frontChain != null &&
            frontAnalytics != null &&
            frontAnalytics.nowMs == nowMs &&
            frontChain.spot == s
        ) frontAnalytics else null

        val legCount = legs.size
        val legFigures = Array(legCount) { i ->
            val c = legs[i].contract
            val cachedFig = if (frontChain != null &&
                usableFrontAnalytics != null &&
                c.expiryDay == frontChain.expiryDay &&
                c.underlying.equals(frontChain.underlying, ignoreCase = true)
            ) {
                frontChain.findStrikeIndex(c.strike)?.let { idx ->
                    val rowContract = frontChain.rows[idx].contract(c.right)
                    if (rowContract == c) usableFrontAnalytics.figuresAt(idx, c.right) else null
                }
            } else null
            cachedFig ?: c.figures(s, nowMs)
        }

        var extSum = 0.0
        var extValid = true
        var dSum = 0.0
        var dValid = true
        var tSum = 0.0
        var tValid = true
        var gSum = 0.0
        var gValid = true
        var vSum = 0.0
        var vValid = true

        var frontExpiry = Long.MAX_VALUE
        for (i in 0 until legCount) {
            val q = legs[i].quantity.toDouble()
            val expDay = legs[i].contract.expiryDay
            if (expDay < frontExpiry) frontExpiry = expDay
            val f = legFigures[i]
            val tv = f.timeValue
            if (tv != null) extSum += tv * q else extValid = false
            val d = f.delta
            if (d != null) dSum += d * q else dValid = false
            val th = f.theta
            if (th != null) tSum += th * q else tValid = false
            val gm = f.gamma
            if (gm != null) gSum += gm * q else gValid = false
            val vg = f.vega
            if (vg != null) vSum += vg * q else vValid = false
        }

        val extrinsic = if (extValid && extSum.isFinite()) extSum else null
        val greeks = StrategyGreeks(
            delta = if (dValid && dSum.isFinite()) dSum else null,
            theta = if (tValid && tSum.isFinite()) tSum else null,
            gamma = if (gValid && gSum.isFinite()) gSum else null,
            vega = if (vValid && vSum.isFinite()) vSum else null
        )

        val pLegs = ArrayList<PayoffLeg>(legCount)
        var pLegsOk = true
        val t0LegsList = ArrayList<Triple<BsModel, Double, Int>>(legCount)
        var t0Ok = true

        for (i in 0 until legCount) {
            val leg = legs[i]
            val c = leg.contract
            val iv = legFigures[i].iv
            val remaining = if (c.expiryDay == frontExpiry) {
                null
            } else {
                val yearsRem = (c.expiryDay - frontExpiry).toDouble() / 365.0
                if (iv == null || yearsRem <= 0.0) {
                    pLegsOk = false
                    null
                } else {
                    BsModel(
                        spot = s,
                        strike = c.strike,
                        right = c.right,
                        years = yearsRem,
                        rate = OptionsMath.RISK_FREE_RATE,
                        yieldRate = 0.0
                    ) to iv
                }
            }
            if (pLegsOk) {
                pLegs.add(PayoffLeg(c.strike, c.right, leg.quantity, remaining))
            }
            if (t0Ok) {
                val years = OptionsMath.yearsToExpiry(c.expiryDay, nowMs)
                if (iv == null || years <= 0.0) {
                    t0Ok = false
                } else {
                    t0LegsList.add(
                        Triple(
                            BsModel(
                                spot = s,
                                strike = c.strike,
                                right = c.right,
                                years = years,
                                rate = OptionsMath.RISK_FREE_RATE,
                                yieldRate = 0.0
                            ),
                            iv,
                            leg.quantity
                        )
                    )
                }
            }
        }

        if (!pLegsOk) {
            return StrategyAnalysis(netEntry, null, null, extrinsic, greeks, null)
        }

        val multiplier = legs[0].contract.multiplier
        val prepared = PreparedPayoff.fromPayoffLegs(pLegs)
        val summary = prepared?.let { OptionsMath.payoffSummaryFast(it, netEntry, multiplier, s) }
        val atmIv = frontChain?.takeIf { it.expiryDay == frontExpiry }?.let { fc ->
            usableFrontAnalytics?.atmIv ?: fc.atmIv(nowMs)
        } ?: legFigures[0].iv

        val popVal = if (prepared != null && atmIv != null && atmIv.isFinite() && atmIv > 0.0) {
            computePopFast(pLegs, prepared, summary, frontExpiry, atmIv, s, nowMs, netEntry, multiplier)
        } else null

        val plot = PayoffPlotData.buildFromPrecomputed(
            legs = pLegs,
            prepared = prepared,
            t0Legs = if (t0Ok) t0LegsList else null,
            netEntry = netEntry,
            multiplier = multiplier,
            spot = s,
            breakevens = summary?.breakevens.orEmpty()
        )

        return StrategyAnalysis(
            netEntry = netEntry,
            summary = summary,
            pop = popVal,
            extrinsic = extrinsic,
            greeks = greeks,
            plot = plot
        )
    }

    /**
     * Estimated Probability of Profit (`0.0..1.0`) at the front expiry:
     * - Single-expiry strategies: exact closed-form `normalCdf` integration over positive intervals.
     * - Calendar / diagonal strategies: 600-step high-resolution normal quadrature with sub-bin linear
     *   interpolation across zero crossings.
     */
    fun pop(frontChain: OptionChainData?, spot: Double?, nowMs: Long, netEntry: Double): Double? {
        val s = spot?.takeIf { it.isFinite() && it > 0.0 } ?: return null
        if (legs.isEmpty()) return null
        val frontExpiry = legs.minOf { it.contract.expiryDay }
        val iv = frontChain?.takeIf { it.expiryDay == frontExpiry }?.atmIv(nowMs)
            ?: legs.first().contract.figures(s, nowMs).iv
            ?: return null
        if (!iv.isFinite() || iv <= 0.0) return null

        val pLegs = payoffLegs(s, nowMs) ?: return null
        val prepared = PreparedPayoff.fromPayoffLegs(pLegs) ?: return null
        val multiplier = legs.first().contract.multiplier
        val summary = if (!prepared.hasDeferred) {
            OptionsMath.payoffSummaryFast(prepared, netEntry, multiplier, s) ?: return null
        } else null
        return computePopFast(pLegs, prepared, summary, frontExpiry, iv, s, nowMs, netEntry, multiplier)
    }

    private fun computePopFast(
        pLegs: List<PayoffLeg>,
        prepared: PreparedPayoff,
        summary: PayoffSummary?,
        frontExpiry: Long,
        iv: Double,
        s: Double,
        nowMs: Long,
        netEntry: Double,
        multiplier: Double
    ): Double? {
        val years = max(1.0 / 365.0, OptionsMath.yearsToExpiry(frontExpiry, nowMs))
        val sigma = iv * sqrt(years)
        val drift = (OptionsMath.RISK_FREE_RATE - 0.5 * iv * iv) * years
        fun cdfSpot(x: Double): Double =
            if (x <= 0.0) 0.0 else OptionsMath.normalCdf((ln(x / s) - drift) / sigma)

        if (!prepared.hasDeferred) {
            val resolved = summary ?: OptionsMath.payoffSummaryFast(prepared, netEntry, multiplier, s) ?: return null
            val rawCuts = ArrayList<Double>(pLegs.size + resolved.breakevens.size + 1)
            rawCuts.add(0.0)
            for (i in pLegs.indices) rawCuts.add(pLegs[i].strike)
            rawCuts.addAll(resolved.breakevens)
            val cuts = OptionsMath.sortAndDedup(rawCuts, eps = 1e-6)

            var prob = 0.0
            for (i in 0 until cuts.size - 1) {
                val a = cuts[i]
                val b = cuts[i + 1]
                val mid = (a + b) * 0.5
                val pnl = OptionsMath.payoffFast(prepared, netEntry, multiplier, mid)
                if (pnl != null && pnl > 0.0) {
                    prob += max(0.0, cdfSpot(b) - cdfSpot(a))
                }
            }
            if (cuts.isNotEmpty()) {
                val last = cuts[cuts.size - 1]
                var slopeInf = 0.0
                for (i in 0 until prepared.size) {
                    if (prepared.rights[i] == OptionRight.CALL) slopeInf += prepared.quantities[i] * multiplier
                }
                val tailPositive = if (abs(slopeInf) > 1e-9) {
                    slopeInf > 0.0
                } else {
                    (OptionsMath.payoffFast(prepared, netEntry, multiplier, last + max(s, 1.0)) ?: 0.0) > 0.0
                }
                if (tailPositive) {
                    prob += max(0.0, 1.0 - cdfSpot(last))
                }
            }
            return prob.coerceIn(0.0, 1.0)
        }

        // Deferred / calendar strategies: 600-step high-resolution normal quadrature
        // with precomputed static CDF table, multiplicative spot, and additive log-spot
        // (zero exp(), zero ln(), zero normalCdf(z), zero heap boxing inside the 600-step loop).
        val steps = QUAD_STEPS
        val zMax = QUAD_Z_MAX
        val dz = QUAD_DZ
        val dLogSpot = sigma * dz
        val spotMult = exp(dLogSpot)
        val cdfTable = QUAD_CDF_600
        var prob = 0.0
        var prevZ = -zMax
        var prevCdf = cdfTable[0]
        var curLogSpot = ln(s) + drift + sigma * prevZ
        var curSpot = exp(curLogSpot)
        var prevPnl = OptionsMath.payoffLogSpotUnboxed(prepared, netEntry, multiplier, curSpot, curLogSpot)
        if (prevPnl.isNaN()) return null
        for (i in 1..steps) {
            val z = -zMax + i.toDouble() * dz
            val cdf = cdfTable[i]
            curLogSpot += dLogSpot
            curSpot *= spotMult
            val pnl = OptionsMath.payoffLogSpotUnboxed(prepared, netEntry, multiplier, curSpot, curLogSpot)
            if (pnl.isNaN()) return null
            if (prevPnl > 0.0 && pnl > 0.0) {
                prob += cdf - prevCdf
            } else if (prevPnl > 0.0 && pnl <= 0.0) {
                val frac = prevPnl / (prevPnl - pnl)
                val zCross = prevZ + frac * dz
                prob += max(0.0, OptionsMath.normalCdf(zCross) - prevCdf)
            } else if (prevPnl <= 0.0 && pnl > 0.0) {
                val frac = (-prevPnl) / (pnl - prevPnl)
                val zCross = prevZ + frac * dz
                prob += max(0.0, cdf - OptionsMath.normalCdf(zCross))
            }
            prevZ = z
            prevCdf = cdf
            prevPnl = pnl
        }
        return prob.coerceIn(0.0, 1.0)
    }

    /** Refreshes existing legs' quotes from the latest loaded chain snapshots (preserving quantities). */
    fun refreshQuotes(chainsByExpiry: Map<Long, OptionChainData>): StrategyBasket {
        if (legs.isEmpty()) return this
        var changed = false
        val updated = legs.map { leg ->
            val chain = chainsByExpiry[leg.contract.expiryDay]
            val fresh = chain?.findStrikeIndex(leg.contract.strike)
                ?.let { chain.rows[it].contract(leg.contract.right) }
                ?.takeIf { it.symbol == leg.contract.symbol }
            if (fresh != null && fresh != leg.contract) {
                changed = true
                leg.copy(contract = fresh)
            } else leg
        }
        return if (changed) StrategyBasket(updated) else this
    }

    companion object {
        const val MAX_LEGS: Int = 8
        const val MAX_QTY: Long = 999L
        private const val QUAD_STEPS: Int = 600
        private const val QUAD_Z_MAX: Double = 5.0
        private const val QUAD_DZ: Double = (2.0 * QUAD_Z_MAX) / QUAD_STEPS.toDouble()
        private val QUAD_CDF_600: DoubleArray = DoubleArray(QUAD_STEPS + 1) { i ->
            OptionsMath.normalCdf(-QUAD_Z_MAX + i.toDouble() * QUAD_DZ)
        }

        /** Builds a strategy preset from real contracts in [frontChain] (and [backChain] for Calendar). */
        fun preset(
            strategy: StrategyPreset,
            frontChain: OptionChainData,
            spot: Double,
            backChain: OptionChainData? = null
        ): StrategyBasket? {
            if (!spot.isFinite() || spot <= 0.0 || frontChain.rows.isEmpty()) return null
            if (strategy == StrategyPreset.CUSTOM) return StrategyBasket()
            val atm = frontChain.nearestStrikeIndex(spot)
            var basket = StrategyBasket()
            for ((offset, right, qty) in strategy.legTemplates) {
                val idx = atm + offset
                if (idx !in frontChain.rows.indices) return null
                var row = frontChain.rows[idx]
                if (strategy == StrategyPreset.CALENDAR && qty > 0) {
                    val back = backChain?.takeIf {
                        it.expiryDay > frontChain.expiryDay && it.underlying == frontChain.underlying
                    } ?: return null
                    row = back.rows.firstOrNull { abs(it.strike - row.strike) < 1e-4 } ?: return null
                }
                val contract = row.contract(right) ?: return null
                basket = basket.adjust(contract, qty) ?: return null
            }
            return if (basket.legs.size == strategy.legTemplates.size) basket else null
        }

        private fun findStrikeIndex(chain: OptionChainData, strike: Double): Int? =
            chain.findStrikeIndex(strike)

        private fun gcd(a0: Int, b0: Int): Int {
            var a = abs(a0)
            var b = abs(b0)
            while (b != 0) {
                val t = a % b
                a = b
                b = t
            }
            return a.coerceAtLeast(1)
        }
    }
}

/**
 * Stateful Strategy Builder controller with bounded 32-step Undo/Redo history and
 * automatic clearing on underlying series switches so Undo never resurrects old-series legs.
 */
class StrategyHistory {
    private val undoStack = ArrayDeque<StrategyBasket>()
    private val redoStack = ArrayDeque<StrategyBasket>()

    var underlying: String = ""
        private set
    var basket: StrategyBasket = StrategyBasket()
        private set
    var activePreset: StrategyPreset? = null
        private set

    val canUndo: Boolean get() = undoStack.isNotEmpty()
    val canRedo: Boolean get() = redoStack.isNotEmpty()

    /** Clears basket and both Undo/Redo stacks when switching to a different underlying series. */
    fun selectUnderlying(nextUnderlying: String) {
        val normalized = nextUnderlying.trim().uppercase()
        if (normalized == underlying) return
        underlying = normalized
        basket = StrategyBasket()
        activePreset = null
        undoStack.clear()
        redoStack.clear()
    }

    /** Commits [next] onto the undo stack and clears redo. */
    fun commit(next: StrategyBasket, preset: StrategyPreset? = null) {
        if (next == basket && preset == activePreset) return
        if (next != basket) {
            if (undoStack.lastOrNull() != basket) {
                undoStack.addLast(basket)
                if (undoStack.size > MAX_HISTORY) undoStack.removeFirst()
            }
            redoStack.clear()
            basket = next
        }
        activePreset = preset
    }

    /** Updates contract quote figures in place without polluting Undo/Redo. */
    fun refreshQuotes(chainsByExpiry: Map<Long, OptionChainData>) {
        basket = basket.refreshQuotes(chainsByExpiry)
    }

    fun undo(): Boolean {
        val prev = undoStack.removeLastOrNull() ?: return false
        redoStack.addLast(basket)
        basket = prev
        activePreset = null
        return true
    }

    fun redo(): Boolean {
        val next = redoStack.removeLastOrNull() ?: return false
        undoStack.addLast(basket)
        basket = next
        activePreset = null
        return true
    }

    fun clear() {
        if (basket.isEmpty) {
            activePreset = null
            return
        }
        commit(StrategyBasket(), preset = null)
    }

    companion object {
        const val MAX_HISTORY: Int = 32
    }
}
