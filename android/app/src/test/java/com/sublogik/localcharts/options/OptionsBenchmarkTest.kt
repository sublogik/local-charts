package com.sublogik.localcharts.options

import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.util.Locale
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt

/**
 * Repeatable JVM Before-vs-After benchmark for Android Option Chain & Strategy Builder.
 *
 * Compares the exact pre-optimization `58604974a` algorithms ([LegacyBaseline]: bisection IV solver,
 * uncached per-contract `figures()` with uncached NY DST lookup, O(N²) `maxPain()`, redundant
 * Strategy Builder evaluations, and `BsModel.copy()` scrubbing) against the optimized
 * implementation in the same C2-warmed JVM.
 */
class OptionsBenchmarkTest {

    private val baseDay = LocalDate.of(2026, 11, 1).toEpochDay()
    private val nowMs = OptionsMath.expiryCloseMs(baseDay)
    private val frontDay = baseDay + 45
    private val backDay = baseDay + 75
    private val spot = 200.25

    private fun build200StrikeChain(expiryDay: Long, closedMarket: Boolean): OptionChainData {
        val strikeCount = 200
        val rows = (0 until strikeCount).map { i ->
            // Realistic tradeable 200-strike ladder ($0.50 increments spanning ~$150..$250 at 45 DTE).
            val strike = 150.0 + i * 0.5
            fun make(right: OptionRight): OptionContractQuote {
                val years = OptionsMath.yearsToExpiry(expiryDay, nowMs)
                val iv = (0.30 + abs(strike - spot) * 0.002 + if (expiryDay == backDay) 0.015 else 0.0)
                    .coerceIn(0.15, 0.90)
                val price = OptionsMath.blackScholes(right, spot, strike, years, iv, OptionsMath.RISK_FREE_RATE)!!
                    .theoretical
                val mark = max(0.05, Math.round(price * 100.0) / 100.0)
                val dateTag = if (expiryDay == frontDay) "261216" else "270115"
                val kTag = Math.round(strike * 1000.0).toString().padStart(8, '0')
                return OptionContractQuote(
                    symbol = "BENCH$dateTag${right.shortCode}$kTag",
                    underlying = "BENCH",
                    expiryDay = expiryDay,
                    right = right,
                    strike = strike,
                    last = mark,
                    bid = if (closedMarket) null else max(0.01, mark - 0.03),
                    ask = if (closedMarket) null else mark + 0.03,
                    volume = 100L + (i * 19L) % 4000L,
                    openInterest = 500L + (i * 73L) % 15_000L,
                    impliedVolatility = if (closedMarket) null else iv,
                    inTheMoney = OptionsMath.intrinsic(right, spot, strike) > 0.0
                )
            }
            ChainRow(strike, make(OptionRight.CALL), make(OptionRight.PUT))
        }
        return OptionChainData(
            underlying = "BENCH",
            spot = spot,
            changePct = 0.65,
            expiries = listOf(frontDay, backDay),
            expiryDay = expiryDay,
            rows = rows,
            fetchedAtMs = nowMs
        )
    }

    private fun measureUsPerOp(warmup: Int, iters: Int, block: () -> Double): Pair<Double, Double> {
        var sink = 0.0
        for (i in 0 until warmup) sink += block()
        val start = System.nanoTime()
        for (i in 0 until iters) sink += block()
        val elapsedNs = System.nanoTime() - start
        return (elapsedNs.toDouble() / iters.toDouble() / 1_000.0) to sink
    }

    @Test
    fun benchmark200StrikeChainAndStrategyBuilderBeforeVsAfter() {
        val openFront = build200StrikeChain(frontDay, closedMarket = false)
        val closedFront = build200StrikeChain(frontDay, closedMarket = true)
        val closedBack = build200StrikeChain(backDay, closedMarket = true)

        // 1. IV Solver only (400 contracts in 200-strike closed-market chain).
        val years = OptionsMath.yearsToExpiry(frontDay, nowMs)
        val (ivBeforeUs, s1) = measureUsPerOp(warmup = 20, iters = 60) {
            var acc = 0.0
            for (row in closedFront.rows) {
                row.call?.let { c ->
                    acc += LegacyBaseline.bisectionIv(OptionRight.CALL, spot, c.strike, years, c.last!!) ?: 0.0
                }
                row.put?.let { p ->
                    acc += LegacyBaseline.bisectionIv(OptionRight.PUT, spot, p.strike, years, p.last!!) ?: 0.0
                }
            }
            acc
        }
        val (ivAfterUs, s2) = measureUsPerOp(warmup = 20, iters = 60) {
            var acc = 0.0
            val sqrtT = sqrt(years)
            val rT = OptionsMath.RISK_FREE_RATE * years
            val discFactor = exp(-rT)
            for (row in closedFront.rows) {
                row.call?.let { c ->
                    acc += OptionsMath.impliedVolatilityPrecomputed(
                        OptionRight.CALL, spot, c.strike, years, sqrtT, rT, c.strike * discFactor, c.last!!
                    ) ?: 0.0
                }
                row.put?.let { p ->
                    acc += OptionsMath.impliedVolatilityPrecomputed(
                        OptionRight.PUT, spot, p.strike, years, sqrtT, rT, p.strike * discFactor, p.last!!
                    ) ?: 0.0
                }
            }
            acc
        }

        // 2. 200-strike (400-contract) Open-Market chain render pass (all figures + EM + maxPain + ratios + peakOI).
        val (openBeforeUs, s3) = measureUsPerOp(warmup = 15, iters = 40) {
            LegacyBaseline.fullChainPass(openFront, baseDay, nowMs)
        }
        val (openColdUs, s4) = measureUsPerOp(warmup = 15, iters = 40) {
            val fresh = openFront.copy()
            val a = fresh.analytics(nowMs, baseDay)
            (a.maxPain ?: 0.0) + (a.expectedMove?.dollars ?: 0.0) + a.peakOpenInterest.toDouble() +
                (a.callFiguresAt(100)?.delta ?: 0.0)
        }
        openFront.analytics(nowMs, baseDay) // warm cache
        val (openWarmUs, s5) = measureUsPerOp(warmup = 300, iters = 5_000) {
            val a = openFront.analytics(nowMs, baseDay)
            var sum = (a.maxPain ?: 0.0) + (a.expectedMove?.dollars ?: 0.0)
            // Typical screen bind of 20 visible strike rows (40 contracts).
            for (i in 90 until 110) {
                sum += (a.callFiguresAt(i)?.delta ?: 0.0) + (a.putFiguresAt(i)?.delta ?: 0.0)
            }
            sum
        }

        // 3. 200-strike (400-contract) Closed-Market chain render pass (400 BS IV solves + Greeks + maxPain + EM).
        val (closedBeforeUs, s6) = measureUsPerOp(warmup = 10, iters = 25) {
            LegacyBaseline.fullChainPass(closedFront, baseDay, nowMs)
        }
        val (closedColdUs, s7) = measureUsPerOp(warmup = 10, iters = 25) {
            val fresh = closedFront.copy()
            val a = fresh.analytics(nowMs, baseDay)
            (a.maxPain ?: 0.0) + (a.expectedMove?.dollars ?: 0.0) + a.peakOpenInterest.toDouble() +
                (a.callFiguresAt(100)?.delta ?: 0.0)
        }
        closedFront.analytics(nowMs, baseDay) // warm cache
        val (closedWarmUs, s8) = measureUsPerOp(warmup = 300, iters = 5_000) {
            val a = closedFront.analytics(nowMs, baseDay)
            var sum = (a.maxPain ?: 0.0) + (a.expectedMove?.dollars ?: 0.0)
            for (i in 90 until 110) {
                sum += (a.callFiguresAt(i)?.delta ?: 0.0) + (a.putFiguresAt(i)?.delta ?: 0.0)
            }
            sum
        }

        // 4. Strategy Builder: 4-leg Iron Condor (closed market) + 2-leg Calendar Spread (closed market).
        val ic = StrategyBasket.preset(StrategyPreset.IRON_CONDOR, closedFront, spot)!!
        val cal = StrategyBasket.preset(StrategyPreset.CALENDAR, closedFront, spot, closedBack)!!
        val frontAnalytics = closedFront.analytics(nowMs, baseDay)

        val (icBeforeUs, s9) = measureUsPerOp(warmup = 200, iters = 500) {
            LegacyBaseline.strategyRender(ic, closedFront, spot, nowMs)
        }
        val (icColdUs, s10) = measureUsPerOp(warmup = 200, iters = 500) {
            val a = ic.analyze(closedFront, spot, nowMs, frontAnalytics)
            (a.pop ?: 0.0) + (a.summary?.maxProfit ?: 0.0) + (a.greeks.delta ?: 0.0)
        }
        val icCache = StrategyAnalysisCache()
        icCache.getOrCompute(ic, closedFront, spot, nowMs, frontAnalytics)
        val (icWarmUs, s11) = measureUsPerOp(warmup = 500, iters = 5_000) {
            val a = icCache.getOrCompute(ic, closedFront, spot, nowMs, frontAnalytics)
            (a.pop ?: 0.0) + (a.summary?.maxProfit ?: 0.0)
        }

        val (calBeforeUs, s12) = measureUsPerOp(warmup = 100, iters = 250) {
            LegacyBaseline.strategyRender(cal, closedFront, spot, nowMs)
        }
        val (calColdUs, s13) = measureUsPerOp(warmup = 100, iters = 250) {
            val a = cal.analyze(closedFront, spot, nowMs, frontAnalytics)
            (a.pop ?: 0.0) + (a.summary?.maxLoss ?: 0.0) + (a.greeks.delta ?: 0.0)
        }
        val calCache = StrategyAnalysisCache()
        calCache.getOrCompute(cal, closedFront, spot, nowMs, frontAnalytics)
        val (calWarmUs, s14) = measureUsPerOp(warmup = 500, iters = 5_000) {
            val a = calCache.getOrCompute(cal, closedFront, spot, nowMs, frontAnalytics)
            (a.pop ?: 0.0) + (a.summary?.maxLoss ?: 0.0)
        }

        // 5. PayoffChartView touch scrubbing (200 scrub moves on Calendar Spread).
        val calAnalysis = cal.analyze(closedFront, spot, nowMs, frontAnalytics)
        val plot = calAnalysis.plot!!
        assertNotNull(plot.t0Legs)
        val (scrubBeforeUs, s15) = measureUsPerOp(warmup = 100, iters = 250) {
            var acc = 0.0
            for (i in 0 until 200) {
                val x = plot.low + (plot.high - plot.low) * (i / 199.0)
                // Legacy onDraw evaluated payoff + payoffT0 twice per frame using BsModel.copy().
                acc += LegacyBaseline.payoffWithCopy(plot.legs, plot.netEntry, plot.multiplier, x) ?: 0.0
                acc += LegacyBaseline.payoffT0WithCopy(plot.t0Legs!!, plot.netEntry, plot.multiplier, x) ?: 0.0
                acc += LegacyBaseline.payoffWithCopy(plot.legs, plot.netEntry, plot.multiplier, x) ?: 0.0
                acc += LegacyBaseline.payoffT0WithCopy(plot.t0Legs!!, plot.netEntry, plot.multiplier, x) ?: 0.0
            }
            acc
        }
        val (scrubAfterUs, s16) = measureUsPerOp(warmup = 100, iters = 250) {
            var acc = 0.0
            for (i in 0 until 200) {
                val x = plot.low + (plot.high - plot.low) * (i / 199.0)
                acc += plot.evalExpAt(x) ?: 0.0
                acc += plot.evalT0At(x) ?: 0.0
            }
            acc
        }

        val table = buildString {
            appendLine()
            appendLine("=== Android Option Chain & Strategy Builder JVM Benchmark (200 strikes / 400 contracts) ===")
            appendLine(String.format(Locale.US, "%-46s | %10s | %10s | %10s", "Benchmark", "Before µs", "After µs", "Speedup"))
            appendLine("-".repeat(86))
            fun row(name: String, before: Double, after: Double) {
                appendLine(String.format(Locale.US, "%-46s | %10.1f | %10.2f | %9.1f×", name, before, after, before / after))
            }
            row("IV Solver (400 contracts, closed market)", ivBeforeUs, ivAfterUs)
            row("Open 200-strike chain (cold full pass)", openBeforeUs, openColdUs)
            row("Open 200-strike chain (warm render/scroll)", openBeforeUs, openWarmUs)
            row("Closed 200-strike chain (cold full pass)", closedBeforeUs, closedColdUs)
            row("Closed 200-strike chain (warm render/scroll)", closedBeforeUs, closedWarmUs)
            row("Strategy Iron Condor (cold recompute)", icBeforeUs, icColdUs)
            row("Strategy Iron Condor (warm cache hit)", icBeforeUs, icWarmUs)
            row("Strategy Calendar Spread (cold recompute)", calBeforeUs, calColdUs)
            row("Strategy Calendar Spread (warm cache hit)", calBeforeUs, calWarmUs)
            row("Payoff scrub 200 frames (Calendar)", scrubBeforeUs, scrubAfterUs)
            appendLine("=".repeat(86))
        }
        println(table)

        // Prevent dead-code elimination and assert deterministic correctness & cache invariants
        // (no flaky wall-clock ratio assertions under Idle/CI scheduling jitter).
        val totalSink = s1 + s2 + s3 + s4 + s5 + s6 + s7 + s8 + s9 + s10 + s11 + s12 + s13 + s14 + s15 + s16
        assertTrue(totalSink.isFinite())
        assertTrue("Newton IV sum must match bisection baseline across 400 contracts", abs(s2 - s1) < 1e-3)
        assertTrue("Measured timings must be positive", ivAfterUs > 0.0 && closedColdUs > 0.0 && closedWarmUs > 0.0)
        assertTrue("ChainAnalytics cache hit must return identical instance", openFront.analytics(nowMs, baseDay) === openFront.analytics(nowMs, baseDay))
        assertTrue("StrategyAnalysisCache hit must return identical instance", calCache.getOrCompute(cal, closedFront, spot, nowMs, frontAnalytics) === calCache.getOrCompute(cal, closedFront, spot, nowMs, frontAnalytics))
    }

    /** Exact pre-optimization `58604974a` hot loops kept strictly inside this benchmark for apples-to-apples timing. */
    private object LegacyBaseline {
        private val NEW_YORK: ZoneId = ZoneId.of("America/New_York")
        private val CLOSE_TIME: LocalTime = LocalTime.of(16, 0)
        private const val YEAR_MS: Double = 365.0 * 86_400_000.0

        private fun uncachedYearsToExpiry(expiryDay: Long, nowMs: Long): Double {
            val closeMs = LocalDate.ofEpochDay(expiryDay).atTime(CLOSE_TIME).atZone(NEW_YORK).toInstant().toEpochMilli()
            return max(0L, closeMs - nowMs).toDouble() / YEAR_MS
        }

        private fun normalCdf(z: Double): Double {
            if (!z.isFinite()) return if (z > 0.0) 1.0 else 0.0
            val x = abs(z)
            val t = 1.0 / (1.0 + 0.2316419 * x)
            val poly = t * (0.319381530 + t * (-0.356563782 + t * (1.781477937 + t * (-1.821255978 + t * 1.330274429))))
            val tail = exp(-0.5 * x * x) / sqrt(2.0 * PI) * poly
            return (if (z >= 0.0) 1.0 - tail else tail).coerceIn(0.0, 1.0)
        }

        private fun bs(right: OptionRight, spot: Double, strike: Double, years: Double, vol: Double, rate: Double): BsPriced? {
            val spread = vol * sqrt(years)
            val d1 = (ln(spot / strike) + (rate + 0.5 * vol * vol) * years) / spread
            val d2 = d1 - spread
            val disc = strike * exp(-rate * years)
            val nd1 = normalCdf(d1)
            val theo = if (right == OptionRight.CALL) spot * nd1 - disc * normalCdf(d2) else disc * normalCdf(-d2) - spot * normalCdf(-d1)
            val delta = if (right == OptionRight.CALL) nd1 else nd1 - 1.0
            return BsPriced(theo, delta)
        }

        fun bisectionIv(right: OptionRight, spot: Double, strike: Double, years: Double, price: Double): Double? {
            var low = 0.001
            var high = 5.0
            val lowP = bs(right, spot, strike, years, low, OptionsMath.RISK_FREE_RATE)?.theoretical ?: return null
            val highP = bs(right, spot, strike, years, high, OptionsMath.RISK_FREE_RATE)?.theoretical ?: return null
            if (price <= lowP || price >= highP) return null
            while (high - low > 1e-7) {
                val mid = (low + high) * 0.5
                val midP = bs(right, spot, strike, years, mid, OptionsMath.RISK_FREE_RATE)?.theoretical ?: return null
                if (midP < price) low = mid else high = mid
            }
            return (low + high) * 0.5
        }

        private fun legacyGreeks(right: OptionRight, spot: Double, strike: Double, years: Double, iv: Double): BsEstimate {
            val priced = bs(right, spot, strike, years, iv, OptionsMath.RISK_FREE_RATE)!!
            val width = iv * sqrt(years)
            val d1 = (ln(spot / strike) + OptionsMath.RISK_FREE_RATE * years) / width + width * 0.5
            val density = exp(-0.5 * d1 * d1) / sqrt(2.0 * PI)
            val price = max(0.0, priced.theoretical)
            val delta = priced.delta
            val gamma = density / (spot * width)
            val vega = spot * density * sqrt(years) / 100.0
            val rho = (spot * delta - price) * years / 100.0
            val theta = (OptionsMath.RISK_FREE_RATE * price - OptionsMath.RISK_FREE_RATE * spot * delta - 0.5 * (iv * spot) * (iv * spot) * gamma) / 365.0
            return BsEstimate(price, delta, gamma, theta, vega, rho)
        }

        private fun legacyFigures(c: OptionContractQuote, spot: Double, nowMs: Long): Pair<Double?, BsEstimate?> {
            val ref = c.mid ?: c.last
            var iv = c.impliedVolatility
            val years = uncachedYearsToExpiry(c.expiryDay, nowMs)
            if (iv == null && ref != null && years > 0.0) {
                iv = bisectionIv(c.right, spot, c.strike, years, ref)
            }
            val g = if (iv != null && years > 0.0) legacyGreeks(c.right, spot, c.strike, years, iv) else null
            return iv to g
        }

        fun fullChainPass(chain: OptionChainData, todayDay: Long, nowMs: Long): Double {
            val s = chain.spot!!
            var acc = 0.0
            // 1. Uncached per-contract figures (all 400 contracts).
            for (row in chain.rows) {
                row.call?.let { acc += legacyFigures(it, s, nowMs).second?.delta ?: 0.0 }
                row.put?.let { acc += legacyFigures(it, s, nowMs).second?.delta ?: 0.0 }
            }
            // 2. O(N²) maxPain with Triple allocations.
            val strikes = chain.rows.map { r ->
                Triple(
                    r.strike,
                    (r.call?.openInterest ?: 0L).coerceAtLeast(0L).toDouble(),
                    (r.put?.openInterest ?: 0L).coerceAtLeast(0L).toDouble()
                )
            }
            var bestK = 0.0
            var minP = Double.POSITIVE_INFINITY
            for ((cand, _, _) in strikes) {
                var p = 0.0
                for ((k, coi, poi) in strikes) p += coi * max(0.0, cand - k) + poi * max(0.0, k - cand)
                if (p < minP) { minP = p; bestK = cand }
            }
            acc += bestK
            // 3. Ratios + peakOI + expectedMove.
            var peak = 0L
            for (row in chain.rows) {
                row.call?.openInterest?.let { if (it > peak) peak = it }
                row.put?.openInterest?.let { if (it > peak) peak = it }
            }
            val atm = chain.rows[chain.nearestStrikeIndex(s)]
            val em = 0.85 * ((atm.call?.markPrice ?: 0.0) + (atm.put?.markPrice ?: 0.0))
            return acc + peak.toDouble() + em + todayDay.toDouble() * 1e-6
        }

        fun payoffWithCopy(legs: List<PayoffLeg>, netEntry: Double, mult: Double, spot: Double): Double? {
            var net = -netEntry
            for (leg in legs) {
                val v = leg.remaining?.let { (model, iv) ->
                    val copied = model.copy(spot = spot, right = leg.right, strike = leg.strike)
                    if (spot == 0.0) {
                        if (leg.right == OptionRight.CALL) 0.0 else copied.strike * exp(-copied.rate * copied.years)
                    } else {
                        bs(copied.right, spot, copied.strike, copied.years, iv, copied.rate)?.theoretical?.let { max(0.0, it) }
                    }
                } ?: OptionsMath.intrinsic(leg.right, spot, leg.strike)
                net += v * leg.quantity.toDouble()
            }
            return net * mult
        }

        fun payoffT0WithCopy(legs: List<Triple<BsModel, Double, Int>>, netEntry: Double, mult: Double, spot: Double): Double? {
            var net = -netEntry
            for ((model, iv, qty) in legs) {
                val copied = model.copy(spot = spot)
                val v = if (spot == 0.0) {
                    if (copied.right == OptionRight.CALL) 0.0 else copied.strike * exp(-copied.rate * copied.years)
                } else {
                    bs(copied.right, spot, copied.strike, copied.years, iv, copied.rate)?.theoretical?.let { max(0.0, it) } ?: return null
                }
                net += v * qty.toDouble()
            }
            return net * mult
        }

        private fun legacyPayoffLegs(basket: StrategyBasket, spot: Double, nowMs: Long): List<PayoffLeg> {
            val front = basket.legs.minOf { it.contract.expiryDay }
            return basket.legs.map { leg ->
                val c = leg.contract
                val rem = if (c.expiryDay == front) null else {
                    val iv = legacyFigures(c, spot, nowMs).first!!
                    BsModel(spot, c.strike, c.right, (c.expiryDay - front).toDouble() / 365.0) to iv
                }
                PayoffLeg(c.strike, c.right, leg.quantity, rem)
            }
        }

        private fun legacyPayoffSummary(legs: List<PayoffLeg>, netEntry: Double, mult: Double, spot: Double): Double {
            if (legs.any { it.remaining != null }) {
                val minK = min(spot, legs.minOf { it.strike })
                val maxK = max(spot, legs.maxOf { it.strike })
                val span = max(max(spot * 0.25, (maxK - minK) * 0.75), 1.0)
                val low = max(0.0, minK - span)
                val high = maxK + span
                var maxP = Double.NEGATIVE_INFINITY
                for (i in 0..128) {
                    val x = low + (high - low) * (i / 128.0)
                    val y = payoffWithCopy(legs, netEntry, mult, x) ?: 0.0
                    if (y > maxP) maxP = y
                }
                return maxP
            }
            val knots = OptionsMath.sortAndDedup(listOf(0.0) + legs.map { it.strike }, 1e-9)
            return knots.maxOf { payoffWithCopy(legs, netEntry, mult, it) ?: 0.0 }
        }

        fun strategyRender(basket: StrategyBasket, chain: OptionChainData, spot: Double, nowMs: Long): Double {
            val net = basket.analysisNet()!!
            val mult = basket.legs.first().contract.multiplier
            // Mirrors legacy renderBuilder(): 5 redundant passes over legs + 3 payoffSummary + 600-step quad + plot build.
            var acc = 0.0
            val p1 = legacyPayoffLegs(basket, spot, nowMs)
            acc += legacyPayoffSummary(p1, net, mult, spot)
            // PoP
            val p2 = legacyPayoffLegs(basket, spot, nowMs)
            val frontExpiry = basket.legs.minOf { it.contract.expiryDay }
            val iv = legacyFigures(chain.rows[chain.nearestStrikeIndex(spot)].call!!, spot, nowMs).first!!
            val years = max(1.0 / 365.0, uncachedYearsToExpiry(frontExpiry, nowMs))
            val sigma = iv * sqrt(years)
            val drift = (OptionsMath.RISK_FREE_RATE - 0.5 * iv * iv) * years
            if (p2.any { it.remaining != null }) {
                val steps = 600
                val dz = 10.0 / steps
                var prevZ = -5.0
                var prevPnl = payoffWithCopy(p2, net, mult, spot * exp(drift + sigma * prevZ)) ?: 0.0
                for (i in 1..steps) {
                    val z = -5.0 + i * dz
                    val pnl = payoffWithCopy(p2, net, mult, spot * exp(drift + sigma * z)) ?: 0.0
                    if (prevPnl > 0.0 && pnl > 0.0) {
                        acc += normalCdf(z) - normalCdf(prevZ)
                    } else if (prevPnl > 0.0 && pnl <= 0.0) {
                        acc += normalCdf(prevZ + (prevPnl / (prevPnl - pnl)) * dz) - normalCdf(prevZ)
                    } else if (prevPnl <= 0.0 && pnl > 0.0) {
                        acc += normalCdf(z) - normalCdf(prevZ + (-prevPnl / (pnl - prevPnl)) * dz)
                    }
                    prevZ = z
                    prevPnl = pnl
                }
            } else {
                acc += legacyPayoffSummary(p2, net, mult, spot) * 1e-6
            }
            // Extrinsic + Greeks (separate passes)
            for (leg in basket.legs) acc += legacyFigures(leg.contract, spot, nowMs).second?.delta ?: 0.0
            for (leg in basket.legs) acc += legacyFigures(leg.contract, spot, nowMs).second?.gamma ?: 0.0
            // Plot build (3rd payoffLegs + t0Legs + 3rd summary + 49 T0 points + 64 exp points)
            val p3 = legacyPayoffLegs(basket, spot, nowMs)
            val t0 = basket.legs.map { leg ->
                val c = leg.contract
                val liv = legacyFigures(c, spot, nowMs).first!!
                Triple(BsModel(spot, c.strike, c.right, uncachedYearsToExpiry(c.expiryDay, nowMs)), liv, leg.quantity)
            }
            val low = max(0.0, spot * 0.9)
            val high = spot * 1.1
            if (p3.any { it.remaining != null }) {
                for (i in 0..64) acc += (payoffWithCopy(p3, net, mult, low + (high - low) * (i / 64.0)) ?: 0.0) * 1e-6
            }
            for (i in 0..48) acc += (payoffT0WithCopy(t0, net, mult, low + (high - low) * (i / 48.0)) ?: 0.0) * 1e-6
            acc += legacyPayoffSummary(p3, net, mult, spot) * 1e-6
            return acc
        }
    }
}
