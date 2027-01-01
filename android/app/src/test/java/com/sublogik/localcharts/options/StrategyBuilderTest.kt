package com.sublogik.localcharts.options

import org.junit.Assert.*
import org.junit.Test
import java.time.LocalDate
import kotlin.math.abs
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.sqrt

class StrategyBuilderTest {

    private val baseDay = LocalDate.of(2026, 11, 1).toEpochDay()
    private val nowMs = OptionsMath.expiryCloseMs(baseDay)
    private val frontDay = baseDay + 20
    private val backDay = baseDay + 50
    private val spot = 100.15

    private fun buildChain(expiryDay: Long, count: Int = 15, underlying: String = "TEST"): OptionChainData {
        val rows = (0 until count).map { i ->
            val strike = 100.0 + (i - count / 2) * 1.0
            fun make(right: OptionRight): OptionContractQuote {
                val years = (expiryDay - baseDay).toDouble() / 365.0
                val iv = 0.29 + (if (expiryDay == backDay) 0.01 else 0.0) + abs(strike - 100.0) * 0.003
                val g = BsModel(spot, strike, right, years, OptionsMath.RISK_FREE_RATE, 0.0).greeks(iv)!!
                val mid = Math.round(max(0.15, g.price) * 100.0) / 100.0
                val dateTag = if (expiryDay == frontDay) "261121" else "261221"
                val kTag = Math.round(strike * 1000.0).toString().padStart(8, '0')
                return OptionContractQuote(
                    symbol = "$underlying$dateTag${right.shortCode}$kTag",
                    underlying = underlying,
                    expiryDay = expiryDay,
                    right = right,
                    strike = strike,
                    last = mid + 0.01,
                    bid = max(0.05, mid - 0.05),
                    ask = mid + 0.05,
                    volume = 150L + i * 25L,
                    openInterest = 3000L + i * 110L,
                    impliedVolatility = iv,
                    inTheMoney = OptionsMath.intrinsic(right, spot, strike) > 0.0
                )
            }
            ChainRow(strike, make(OptionRight.CALL), make(OptionRight.PUT))
        }
        return OptionChainData(
            underlying = underlying,
            spot = spot,
            changePct = 0.85,
            expiries = listOf(frontDay, backDay),
            expiryDay = expiryDay,
            rows = rows,
            fetchedAtMs = nowMs
        )
    }

    @Test
    fun butterflyWidenKeepsCenterFixedAndScaleQtyPreservesRatio() {
        val front = buildChain(frontDay)
        val chains = mapOf(frontDay to front)
        var bfly = StrategyBasket.preset(StrategyPreset.BUTTERFLY, front, spot)!!
        assertEquals(listOf(1, -2, 1), bfly.legs.map { it.quantity })
        val strikes0 = bfly.legs.map { it.contract.strike }

        bfly = bfly.widenSpread(chains, 1)!!
        assertEquals(listOf(strikes0[0] - 1.0, strikes0[1], strikes0[2] + 1.0), bfly.legs.map { it.contract.strike })

        bfly = bfly.widenSpread(chains, -1)!!
        assertEquals(strikes0, bfly.legs.map { it.contract.strike })

        bfly = bfly.scaleQty(1)!!
        assertEquals(listOf(2, -4, 2), bfly.legs.map { it.quantity })

        bfly = bfly.scaleQty(-1)!!
        assertEquals(listOf(1, -2, 1), bfly.legs.map { it.quantity })

        assertNull("Cannot scale below base ratio 1", bfly.scaleQty(-1))
    }

    @Test
    fun straddleWidenPushesCallsUpAndPutsDown() {
        val front = buildChain(frontDay)
        val chains = mapOf(frontDay to front)
        val straddle = StrategyBasket.preset(StrategyPreset.STRADDLE, front, spot)!!
        assertEquals(straddle.legs[0].contract.strike, straddle.legs[1].contract.strike, 1e-9)

        val widened = straddle.widenSpread(chains, 1)!!
        val callStrike = widened.legs.first { it.contract.right == OptionRight.CALL }.contract.strike
        val putStrike = widened.legs.first { it.contract.right == OptionRight.PUT }.contract.strike
        assertEquals(straddle.legs[0].contract.strike + 1.0, callStrike, 1e-9)
        assertEquals(straddle.legs[1].contract.strike - 1.0, putStrike, 1e-9)
    }

    @Test
    fun closedFormExactPopMatchesAnalyticalNormalCdfForIronCondor() {
        val front = buildChain(frontDay)
        val ic = StrategyBasket.preset(StrategyPreset.IRON_CONDOR, front, spot)!!
        val net = ic.analysisNet()!!
        val pop = ic.pop(front, spot, nowMs, net)!!
        val summary = ic.payoffSummary(spot, nowMs, net)!!
        assertEquals(2, summary.breakevens.size)

        val iv = front.atmIv(nowMs)!!
        val years = max(1.0 / 365.0, OptionsMath.yearsToExpiry(frontDay, nowMs))
        val sigma = iv * sqrt(years)
        val drift = (OptionsMath.RISK_FREE_RATE - 0.5 * iv * iv) * years
        val zLo = (ln(summary.breakevens[0] / spot) - drift) / sigma
        val zHi = (ln(summary.breakevens[1] / spot) - drift) / sigma
        val inside = (OptionsMath.normalCdf(zHi) - OptionsMath.normalCdf(zLo)).coerceIn(0.0, 1.0)
        val outside = (1.0 - inside).coerceIn(0.0, 1.0)

        val midSpot = (summary.breakevens[0] + summary.breakevens[1]) * 0.5
        val midPnl = OptionsMath.payoff(ic.payoffLegs(spot, nowMs)!!, net, 100.0, midSpot)!!
        val analytical = if (midPnl > 0.0) inside else outside
        assertTrue("Exact PoP $pop vs analytical $analytical", abs(pop - analytical) < 1e-5)
    }

    @Test
    fun calendarPresetAndQuadraturePopAndT0CurveWork() {
        val front = buildChain(frontDay)
        val back = buildChain(backDay)
        val cal = StrategyBasket.preset(StrategyPreset.CALENDAR, front, spot, back)!!
        assertEquals(2, cal.legs.size)
        assertTrue(cal.legs[1].contract.expiryDay > cal.legs[0].contract.expiryDay)
        assertNull(StrategyBasket.preset(StrategyPreset.CALENDAR, front, spot, backChain = null))

        val net = cal.analysisNet()!!
        val pop = cal.pop(front, spot, nowMs, net)!!
        assertTrue("Calendar PoP should be in [0, 1], got $pop", pop in 0.0..1.0)
        assertNotNull(cal.extrinsic(spot, nowMs))
        val greeks = cal.greeks(spot, nowMs)
        assertNotNull(greeks.delta)
        assertNotNull(greeks.theta)
        assertNotNull(greeks.gamma)
        assertNotNull(greeks.vega)

        val plot = PayoffPlotData.build(cal, spot, nowMs, net)!!
        assertTrue(plot.expPoints.size > 20)
        assertTrue(plot.t0Points.size > 20)
    }

    @Test
    fun adjustersUndoRedoAndSeriesSwitchClearHistory() {
        val front = buildChain(frontDay)
        val chains = mapOf(frontDay to front)
        val history = StrategyHistory()
        history.selectUnderlying("TEST")

        val vert = StrategyBasket.preset(StrategyPreset.VERTICAL, front, spot)!!
        history.commit(vert, StrategyPreset.VERTICAL)
        val strikes0 = history.basket.legs.map { it.contract.strike }

        val shifted = history.basket.shiftStrikes(chains, 1)!!
        history.commit(shifted)
        assertEquals(strikes0.map { it + 1.0 }, history.basket.legs.map { it.contract.strike })

        assertTrue(history.undo())
        assertEquals(strikes0, history.basket.legs.map { it.contract.strike })
        assertTrue(history.redo())
        assertEquals(strikes0.map { it + 1.0 }, history.basket.legs.map { it.contract.strike })

        // Nudge single leg & invert
        val nudged = history.basket.nudgeLegStrike(chains, 1, 1)!!
        assertEquals(strikes0[1] + 2.0, nudged.legs[1].contract.strike, 1e-9)
        val inverted = nudged.invert()!!
        assertEquals(listOf(-1, 1), inverted.legs.map { it.quantity })

        // Switching underlying series must clear basket, undo, and redo so old-series legs cannot return
        history.selectUnderlying("SPY")
        assertTrue(history.basket.isEmpty)
        assertFalse(history.canUndo)
        assertFalse(history.canRedo)
        assertFalse(history.undo())
        assertFalse(history.redo())
    }

    @Test
    fun closedMarketStrategyBuilderWorksUsingLastPricesAndCachesAnalysis() {
        val frontOpen = buildChain(frontDay)
        val backOpen = buildChain(backDay)
        fun closeOut(chain: OptionChainData): OptionChainData = chain.copy(
            rows = chain.rows.map { r ->
                ChainRow(
                    strike = r.strike,
                    call = r.call?.copy(bid = null, ask = null, impliedVolatility = null),
                    put = r.put?.copy(bid = null, ask = null, impliedVolatility = null)
                )
            }
        )
        val frontClosed = closeOut(frontOpen)
        val backClosed = closeOut(backOpen)
        assertTrue(frontClosed.isMarketClosedLastOnly)

        val ic = StrategyBasket.preset(StrategyPreset.IRON_CONDOR, frontClosed, spot)!!
        val analytics = frontClosed.analytics(nowMs, baseDay)
        val cache = StrategyAnalysisCache()
        val analysis = cache.getOrCompute(ic, frontClosed, spot, nowMs, analytics)
        assertNotNull(analysis.netEntry)
        assertNotNull(analysis.summary)
        assertNotNull(analysis.pop)
        assertNotNull(analysis.extrinsic)
        assertNotNull(analysis.greeks.delta)
        assertNotNull(analysis.greeks.gamma)
        assertNotNull(analysis.greeks.theta)
        assertNotNull(analysis.greeks.vega)
        assertNotNull(analysis.plot)

        // Exact cache hit returns the identical object instance.
        val cached = cache.getOrCompute(ic, frontClosed, spot, nowMs, analytics)
        assertSame(analysis, cached)

        // Matches standalone methods.
        val standalonePop = ic.pop(frontClosed, spot, nowMs, analysis.netEntry!!)!!
        assertTrue(abs(analysis.pop!! - standalonePop) < 1e-9)

        // Calendar spread also works cleanly after hours using last prices.
        val cal = StrategyBasket.preset(StrategyPreset.CALENDAR, frontClosed, spot, backClosed)!!
        val calAnalysis = cache.getOrCompute(cal, frontClosed, spot, nowMs, analytics)
        assertNotNull(calAnalysis.netEntry)
        assertNotNull(calAnalysis.summary)
        assertTrue(calAnalysis.pop!! in 0.0..1.0)
        assertNotNull(calAnalysis.plot)

        // Zero-allocation plot evaluation matches OptionsMath closely.
        val plot = calAnalysis.plot!!
        val midSpot = (plot.low + plot.high) * 0.5
        val expDirect = OptionsMath.payoff(plot.legs, plot.netEntry, plot.multiplier, midSpot)!!
        val t0Direct = OptionsMath.payoffT0(plot.t0Legs!!, plot.netEntry, plot.multiplier, midSpot)!!
        assertTrue(abs(plot.evalExpAt(midSpot)!! - expDirect) < 1e-6)
        assertTrue(abs(plot.evalT0At(midSpot)!! - t0Direct) < 0.5)
    }

    @Test
    fun strategyAnalyzeAndCacheRejectStaleFrontAnalyticsAndUpdatedChainRows() {
        val front = buildChain(frontDay)
        val ic = StrategyBasket.preset(StrategyPreset.IRON_CONDOR, front, spot)!!
        val staleAnalytics = front.analytics(nowMs - 86_400_000L * 5, baseDay - 5)

        // Passing stale frontAnalytics with mismatched nowMs must NOT reuse stale figures or ATM IV.
        val withStale = ic.analyze(front, spot, nowMs, staleAnalytics)
        val fresh = ic.analyze(front, spot, nowMs, frontAnalytics = null)
        assertEquals(fresh.pop!!, withStale.pop!!, 1e-9)
        assertEquals(fresh.greeks.delta!!, withStale.greeks.delta!!, 1e-9)

        // Passing stale frontAnalytics computed for a different spot must NOT leak stale Greeks.
        val shiftedSpot = spot + 4.0
        val withStaleSpot = ic.analyze(front, shiftedSpot, nowMs, front.analytics(nowMs, baseDay))
        val freshShifted = ic.analyze(front, shiftedSpot, nowMs, frontAnalytics = null)
        assertEquals(freshShifted.greeks.delta!!, withStaleSpot.greeks.delta!!, 1e-9)

        // StrategyAnalysisCache must miss when a new OptionChainData instance shares
        // (underlying, expiryDay, fetchedAtMs) but has different row IVs.
        val cache = StrategyAnalysisCache()
        val a1 = cache.getOrCompute(ic, front, spot, nowMs)
        val higherIvChain = front.copy(
            rows = front.rows.map { r ->
                ChainRow(
                    r.strike,
                    r.call?.copy(impliedVolatility = 0.65),
                    r.put?.copy(impliedVolatility = 0.65)
                )
            }
        )
        val a2 = cache.getOrCompute(ic, higherIvChain, spot, nowMs)
        assertNotSame("Distinct chain snapshot must invalidate StrategyAnalysisCache", a1, a2)
        assertTrue("Updated ATM IV must change computed PoP", abs(a1.pop!! - a2.pop!!) > 1e-3)
    }

    @Test
    fun withUpdatedSpotPreservesInvariantsAndInvalidatesCachesCleanly() {
        val front = buildChain(frontDay)
        val initialAnalytics = front.analytics(nowMs, baseDay)
        val ic = StrategyBasket.preset(StrategyPreset.IRON_CONDOR, front, spot)!!
        val cache = StrategyAnalysisCache()
        val initialStrat = cache.getOrCompute(ic, front, spot, nowMs, initialAnalytics)

        // Identical spot & changePct returns the exact same instance (zero allocation, hot caches).
        val unchanged = front.withUpdatedSpot(spot, front.changePct)
        assertSame(front, unchanged)
        assertSame(initialAnalytics, unchanged.analytics(nowMs, baseDay))
        assertSame(initialStrat, cache.getOrCompute(ic, unchanged, spot, nowMs, initialAnalytics))

        // ChangePct-only update carries over both structural metrics and ChainAnalytics.
        val chgOnly = front.withUpdatedSpot(spot, 2.45)
        assertNotSame(front, chgOnly)
        assertSame("Rows list must not be rebuilt on spot/change update", front.rows, chgOnly.rows)
        assertEquals(2.45, chgOnly.changePct!!, 1e-9)
        assertSame(
            "ChainAnalytics must stay warm when spot is unchanged",
            initialAnalytics,
            chgOnly.analytics(nowMs, baseDay)
        )
        assertEquals(front.maxPain(), chgOnly.maxPain())
        assertEquals(front.ratios(), chgOnly.ratios())
        assertEquals(front.peakOpenInterest(), chgOnly.peakOpenInterest())

        // Spot tick reuses rows & spot-invariant structural metrics, updates atmIndex, and
        // cleanly invalidates both ChainAnalytics and StrategyAnalysisCache.
        val shiftedSpot = spot + 3.0
        val spotUpdated = front.withUpdatedSpot(shiftedSpot, 3.85)
        assertNotSame(front, spotUpdated)
        assertSame("Rows list must not be rebuilt on live spot tick", front.rows, spotUpdated.rows)
        assertEquals(shiftedSpot, spotUpdated.spot!!, 1e-9)
        assertEquals(front.maxPain(), spotUpdated.maxPain())
        assertEquals(front.ratios(), spotUpdated.ratios())
        assertEquals(front.peakOpenInterest(), spotUpdated.peakOpenInterest())
        assertEquals(spotUpdated.nearestStrikeIndex(shiftedSpot), spotUpdated.analytics(nowMs, baseDay).atmIndex)
        assertNotEquals(initialAnalytics.atmIndex, spotUpdated.analytics(nowMs, baseDay).atmIndex)

        val nextAnalytics = spotUpdated.analytics(nowMs, baseDay)
        assertNotSame("Spot tick must invalidate ChainAnalytics", initialAnalytics, nextAnalytics)
        val nextStrat = cache.getOrCompute(ic, spotUpdated, shiftedSpot, nowMs, nextAnalytics)
        assertNotSame("Spot tick must invalidate StrategyAnalysisCache", initialStrat, nextStrat)
        assertTrue(
            "Shifted spot must update strategy delta",
            abs(initialStrat.greeks.delta!! - nextStrat.greeks.delta!!) > 1e-3
        )

        // Non-finite or non-positive spot/changePct must be sanitized to null and never poison the chain.
        for (badSpot in listOf(Double.NaN, 0.0, -10.0, Double.POSITIVE_INFINITY, Double.NEGATIVE_INFINITY)) {
            val sanitized = front.withUpdatedSpot(badSpot, Double.NaN)
            assertNull("Invalid spot $badSpot must sanitize to null", sanitized.spot)
            assertNull("Invalid changePct must sanitize to null", sanitized.changePct)
            assertSame("Rows list stays shared", front.rows, sanitized.rows)
            assertNotSame("Clearing spot must invalidate ChainAnalytics", initialAnalytics, sanitized.analytics(nowMs, baseDay))
        }
    }

    @Test
    fun spotHeaderRenderStateHandlesInitialNullAndNegativeZeroTransitions() {
        val state = SpotHeaderRenderState()

        // Initial (null, null) must trigger render so changeLabel is hidden on initial load.
        val initNull = state.update(null, null)
        assertTrue(initNull.spotChanged)
        assertNull(initNull.spotValue)
        assertTrue(initNull.changeChanged)
        assertNull(initNull.changeValue)

        // Repeated (null, null) is a clean no-op.
        val repeatNull = state.update(null, null)
        assertFalse(repeatNull.spotChanged)
        assertFalse(repeatNull.changeChanged)

        // Transition 1.25 -> -0.0 -> null must NOT collide with Long.MIN_VALUE sentinel.
        val d1 = state.update(200.0, 1.25)
        assertTrue(d1.spotChanged && d1.changeChanged)
        assertEquals(1.25, d1.changeValue!!, 0.0)

        val dNegZero = state.update(200.0, -0.0)
        assertFalse(dNegZero.spotChanged)
        assertTrue(dNegZero.changeChanged)
        assertEquals(0.0, dNegZero.changeValue!!, 0.0)
        assertEquals(0L, dNegZero.changeValue!!.toBits())

        val dBackNull = state.update(200.0, null)
        assertFalse(dBackNull.spotChanged)
        assertTrue("Transition -0.0 -> null must mark changeChanged to hide label", dBackNull.changeChanged)
        assertNull(dBackNull.changeValue)

        // Initial load directly with -0.0 must also render visibly as +0.00%.
        val fresh = SpotHeaderRenderState()
        val dInitNegZero = fresh.update(150.0, -0.0)
        assertTrue(dInitNegZero.spotChanged)
        assertTrue(dInitNegZero.changeChanged)
        assertEquals(0L, dInitNegZero.changeValue!!.toBits())
    }
}
