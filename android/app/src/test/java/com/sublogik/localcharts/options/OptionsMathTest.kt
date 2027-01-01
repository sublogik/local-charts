package com.sublogik.localcharts.options

import org.junit.Assert.*
import org.junit.Test
import java.time.LocalDate
import kotlin.math.abs
import kotlin.math.exp

class OptionsMathTest {

    private fun near(actual: Double, expected: Double, tol: Double = 2e-5) {
        assertTrue("Expected $expected but got $actual (diff=${abs(actual - expected)})", abs(actual - expected) < tol)
    }

    private fun vanilla(right: OptionRight) = BsModel(
        spot = 100.0,
        strike = 100.0,
        right = right,
        years = 1.0,
        rate = 0.05,
        yieldRate = 0.0
    )

    @Test
    fun knownBlackScholesValuesInTradersUnits() {
        data class Case(
            val right: OptionRight,
            val price: Double,
            val delta: Double,
            val theta: Double,
            val rho: Double
        )
        val cases = listOf(
            Case(OptionRight.CALL, 10.450584, 0.636831, -0.017573, 0.532325),
            Case(OptionRight.PUT, 5.573526, -0.363169, -0.004542, -0.418905)
        )
        for (c in cases) {
            val model = vanilla(c.right)
            val est = model.greeks(0.2)!!
            near(est.price, c.price)
            near(est.delta, c.delta)
            near(est.theta, c.theta)
            near(est.rho, c.rho)
            near(est.gamma, 0.018762)
            near(est.vega, 0.375240)
            near(model.impliedVolatility(c.price)!!, 0.2)
        }
    }

    @Test
    fun dividendsNegativeRatesAndPutCallParity() {
        for (rate in listOf(-0.02, 0.0, 0.05)) {
            val callModel = vanilla(OptionRight.CALL).copy(rate = rate, yieldRate = 0.02)
            val call = callModel.greeks(0.2)!!
            val put = callModel.copy(right = OptionRight.PUT).greeks(0.2)!!
            near(call.price - put.price, 100.0 * (exp(-0.02) - exp(-rate)))
            near(call.delta - put.delta, exp(-0.02))
            if (rate == 0.05) {
                near(call.price, 9.227006)
                near(call.delta, 0.586851)
                near(call.gamma, 0.018951)
                near(call.vega, 0.379012)
            }
        }
    }

    @Test
    fun nonAtmGreeksMatchReferenceIntegrals() {
        data class Ref(
            val right: OptionRight, val spot: Double, val strike: Double,
            val years: Double, val rate: Double, val yieldRate: Double, val iv: Double,
            val expected: DoubleArray
        )
        val refs = listOf(
            Ref(OptionRight.CALL, 102.0, 96.0, 0.4, 0.031, 0.017, 0.26,
                doubleArrayOf(10.184515467, 0.681494572, 0.021003185, -0.022036530, 0.227257824, 0.237311724)),
            Ref(OptionRight.PUT, 180.0, 190.0, 2.2, -0.01, 0.014, 0.25,
                doubleArrayOf(38.068105836, -0.524530070, 0.005765214, -0.023243643, 1.027361081, -2.914637405)),
            Ref(OptionRight.PUT, 6050.0, 6075.0, 1.0 / 365.0, 0.05, 0.005, 0.165,
                doubleArrayOf(35.213259427, -0.676831401, 0.006872043, -8.871172713, 1.137071333, -0.113151870))
        )
        for (r in refs) {
            val model = BsModel(r.spot, r.strike, r.right, r.years, r.rate, r.yieldRate)
            val g = model.greeks(r.iv)!!
            assertTrue(abs(g.price - r.expected[0]) < 1e-6 * (r.spot + r.strike))
            near(g.delta, r.expected[1])
            near(g.gamma, r.expected[2])
            near(g.theta, r.expected[3])
            near(g.vega, r.expected[4])
            near(g.rho, r.expected[5])
            near(model.impliedVolatility(r.expected[0])!!, r.iv)
        }
    }

    @Test
    fun invalidInputsReturnNull() {
        val model = vanilla(OptionRight.CALL)
        for (badPrice in listOf(0.0, 3.0, 100.0, Double.NaN, Double.POSITIVE_INFINITY)) {
            assertNull(model.impliedVolatility(badPrice))
        }
        for (bad in listOf(0.0, -1.0, Double.NaN, Double.POSITIVE_INFINITY)) {
            assertNull(model.copy(years = bad).greeks(0.2))
            assertNull(model.copy(spot = bad).greeks(0.2))
            assertNull(model.copy(strike = bad).greeks(0.2))
            assertNull(model.greeks(bad))
        }
        assertNull(model.copy(rate = Double.NaN).greeks(0.2))
        assertNull(model.copy(yieldRate = Double.POSITIVE_INFINITY).impliedVolatility(5.0))
    }

    @Test
    fun normalCdfMatchesStandardQuantiles() {
        near(OptionsMath.normalCdf(0.0), 0.5, 1e-6)
        near(OptionsMath.normalCdf(1.96), 0.975002, 1e-4)
        near(OptionsMath.normalCdf(-1.96), 0.024998, 1e-4)
        assertEquals(1.0, OptionsMath.normalCdf(Double.POSITIVE_INFINITY), 0.0)
        assertEquals(0.0, OptionsMath.normalCdf(Double.NEGATIVE_INFINITY), 0.0)
    }

    @Test
    fun payoffSummaryHandlesBoundedUnboundedAndDeferredRatioCalendars() {
        // Bull call vertical: +1 100C / -1 105C for net debit $2.00
        val vertical = listOf(
            PayoffLeg(100.0, OptionRight.CALL, 1),
            PayoffLeg(105.0, OptionRight.CALL, -1)
        )
        val v = OptionsMath.payoffSummary(vertical, 2.0, 100.0, 101.0)!!
        near(v.netDebit, 2.0, 1e-9)
        near(v.maxProfit!!, 300.0, 1e-6)
        near(v.maxLoss!!, -200.0, 1e-6)
        assertEquals(1, v.breakevens.size)
        near(v.breakevens[0], 102.0, 1e-6)

        // Long straddle: unbounded profit, max loss -$600, B/E 94 & 106
        val straddle = listOf(
            PayoffLeg(100.0, OptionRight.CALL, 1),
            PayoffLeg(100.0, OptionRight.PUT, 1)
        )
        val st = OptionsMath.payoffSummary(straddle, 6.0, 100.0, 100.0)!!
        assertNull(st.maxProfit)
        near(st.maxLoss!!, -600.0, 1e-6)
        assertEquals(2, st.breakevens.size)
        near(st.breakevens[0], 94.0, 1e-6)
        near(st.breakevens[1], 106.0, 1e-6)

        // Short straddle: max profit +$600, unbounded max loss
        val shortStraddle = listOf(
            PayoffLeg(100.0, OptionRight.CALL, -1),
            PayoffLeg(100.0, OptionRight.PUT, -1)
        )
        val sh = OptionsMath.payoffSummary(shortStraddle, -6.0, 100.0, 100.0)!!
        near(sh.maxProfit!!, 600.0, 1e-6)
        assertNull(sh.maxLoss)

        // Long call butterfly: +1 95C / -2 100C / +1 105C for debit $1.50 -> max profit $350, max loss -$150
        val bfly = listOf(
            PayoffLeg(95.0, OptionRight.CALL, 1),
            PayoffLeg(100.0, OptionRight.CALL, -2),
            PayoffLeg(105.0, OptionRight.CALL, 1)
        )
        val bf = OptionsMath.payoffSummary(bfly, 1.5, 100.0, 100.0)!!
        near(bf.maxProfit!!, 350.0, 1e-6)
        near(bf.maxLoss!!, -150.0, 1e-6)
        assertEquals(2, bf.breakevens.size)
        near(bf.breakevens[0], 96.5, 1e-6)
        near(bf.breakevens[1], 103.5, 1e-6)

        // Deferred ratio calendar (-1 front 100C / +2 back 100C): slope_inf > 0 => unbounded upside, sorted breakevens
        val backModel = BsModel(100.0, 100.0, OptionRight.CALL, 30.0 / 365.0, 0.04, 0.0)
        val ratioCal = listOf(
            PayoffLeg(100.0, OptionRight.CALL, -1),
            PayoffLeg(100.0, OptionRight.CALL, 2, remaining = backModel to 0.30)
        )
        val cal = OptionsMath.payoffSummary(ratioCal, 4.0, 100.0, 100.0)!!
        assertNull("Net +1 call calendar has uncapped upside", cal.maxProfit)
        assertNotNull(cal.maxLoss)
        assertTrue(cal.breakevens.zipWithNext().all { (a, b) -> a < b })

        // Deferred put diagonal (-1 front 100P / +1 back 80P): low = 80 - 25 = 55 > 0,
        // worst downside loss occurs at spot = 0.0 (front put loses 100, back put recovers ~80*e^-rT).
        val backPutModel = BsModel(100.0, 80.0, OptionRight.PUT, 60.0 / 365.0, 0.04, 0.0)
        val putDiag = listOf(
            PayoffLeg(100.0, OptionRight.PUT, -1),
            PayoffLeg(80.0, OptionRight.PUT, 1, remaining = backPutModel to 0.30)
        )
        val diagSum = OptionsMath.payoffSummary(putDiag, -1.0, 100.0, 100.0)!!
        val pnlAtZero = OptionsMath.payoff(putDiag, -1.0, 100.0, 0.0)!!
        val pnlAtLow = OptionsMath.payoff(putDiag, -1.0, 100.0, 55.0)!!
        assertTrue("spot=0 loss ($pnlAtZero) should be strictly worse than low ($pnlAtLow)", pnlAtZero < pnlAtLow)
        near(diagSum.maxLoss!!, pnlAtZero, 1e-4)
    }

    @Test
    fun calendarMarksDeferredLegAtZeroSpotAndT0CurveEvaluates() {
        val backCall = BsModel(100.0, 100.0, OptionRight.CALL, 1.0, 0.05, 0.0)
        val calCall = listOf(
            PayoffLeg(100.0, OptionRight.CALL, -1),
            PayoffLeg(100.0, OptionRight.CALL, 1, remaining = backCall to 0.2)
        )
        near(OptionsMath.payoff(calCall, 5.0, 1.0, 100.0)!!, 5.450584)
        near(OptionsMath.payoff(calCall, 5.0, 1.0, 0.0)!!, -5.0, 1e-9)

        val calPut = listOf(
            PayoffLeg(100.0, OptionRight.PUT, -1),
            PayoffLeg(100.0, OptionRight.PUT, 1, remaining = backCall.copy(right = OptionRight.PUT) to 0.2)
        )
        near(OptionsMath.payoff(calPut, 5.0, 1.0, 0.0)!!, -100.0 - 5.0 + 100.0 * exp(-0.05))

        val t0 = OptionsMath.payoffT0(listOf(Triple(backCall, 0.2, 1)), 10.450584, 100.0, 100.0)!!
        assertTrue(abs(t0) < 0.01)
    }

    @Test
    fun weeklyExpiryAndNewYorkCloseDstWork() {
        // 2026-12-18 is 3rd Friday -> monthly; 2026-12-11 is 2nd Friday -> weekly
        val dec18 = LocalDate.of(2026, 12, 18).toEpochDay()
        val dec11 = LocalDate.of(2026, 12, 11).toEpochDay()
        assertFalse(OptionsMath.isWeeklyExpiry(dec18))
        assertTrue(OptionsMath.isWeeklyExpiry(dec11))

        // 16:00 EST = 21:00 UTC in December; 16:00 EDT = 20:00 UTC in July
        val dayMs = 86_400_000L
        val hourMs = 3_600_000L
        assertEquals(dec18 * dayMs + 21 * hourMs, OptionsMath.expiryCloseMs(dec18))
        val jul17 = LocalDate.of(2026, 7, 17).toEpochDay()
        assertEquals(jul17 * dayMs + 20 * hourMs, OptionsMath.expiryCloseMs(jul17))

        val close = OptionsMath.expiryCloseMs(dec18)
        assertEquals(0L, OptionsMath.daysToExpiry(dec18, close - 1))
        assertNull(OptionsMath.daysToExpiry(dec18, close))
        near(OptionsMath.yearsToExpiry(dec18, close - 365L * dayMs), 1.0, 1e-9)
    }

    @Test
    fun occParserAndContractQueryWork() {
        val call = OccParser.parse("AAPL261218C00200000")!!
        assertEquals("AAPL", call.root)
        assertEquals(LocalDate.of(2026, 12, 18).toEpochDay(), call.expiryDay)
        assertEquals(OptionRight.CALL, call.right)
        near(call.strike, 200.0, 1e-9)
        assertEquals("AAPL Dec 18 2026 200 Call", call.name())

        val put = OccParser.parse("spy270115p00452500")!!
        assertEquals("SPY Jan 15 2027 452.5 Put", put.name())

        for (bad in listOf("", "AAPL", "BRK-B", "^GSPC", "AAPL260230C00200000", "AAPL261218X00200000", "AAPL261218C00000000")) {
            assertNull("Expected null for $bad", OccParser.parse(bad))
        }

        assertEquals(ContractFilter.None, parseContractQuery(""))
        assertEquals(ContractFilter.Strike("135"), parseContractQuery("135"))
        assertEquals(ContractFilter.Strike("135"), parseContractQuery("$135"))
        assertEquals(ContractFilter.StrikeRight(135.5, OptionRight.CALL), parseContractQuery("135.5c"))
        assertEquals(ContractFilter.StrikeRight(200.0, OptionRight.PUT), parseContractQuery("200 P"))
        assertTrue(parseContractQuery("AAPL261218C00200000") is ContractFilter.Occ)
    }

    @Test
    fun expectedMoveMaxPainAndRatiosComputeCorrectly() {
        val expiry = LocalDate.of(2026, 12, 18).toEpochDay()
        val today = expiry - 20
        val nowMs = OptionsMath.expiryCloseMs(today)
        val rows = listOf(95.0, 100.0, 105.0).map { k ->
            val call = OptionContractQuote(
                symbol = "TEST261218C00${(k * 1000).toInt().toString().padStart(6, '0')}",
                underlying = "TEST",
                expiryDay = expiry,
                right = OptionRight.CALL,
                strike = k,
                bid = if (k == 100.0) 3.9 else 1.0,
                ask = if (k == 100.0) 4.1 else 1.2,
                volume = 500L,
                openInterest = if (k == 100.0) 10_000L else 1_000L,
                impliedVolatility = 0.28
            )
            val put = OptionContractQuote(
                symbol = "TEST261218P00${(k * 1000).toInt().toString().padStart(6, '0')}",
                underlying = "TEST",
                expiryDay = expiry,
                right = OptionRight.PUT,
                strike = k,
                bid = if (k == 100.0) 3.7 else 1.0,
                ask = if (k == 100.0) 3.9 else 1.2,
                volume = 750L,
                openInterest = if (k == 100.0) 12_000L else 1_000L,
                impliedVolatility = 0.29
            )
            ChainRow(k, call, put)
        }
        val chain = OptionChainData(
            underlying = "TEST",
            spot = 100.0,
            changePct = 1.2,
            expiries = listOf(expiry),
            expiryDay = expiry,
            rows = rows,
            fetchedAtMs = nowMs
        )
        // ATM Call mid = 4.0, ATM Put mid = 3.8 => EM = 0.85 * 7.8 = 6.63
        val em = chain.expectedMove(today, nowMs)!!
        near(em.dollars, 6.63, 1e-6)
        near(em.percent, 6.63, 1e-6)
        assertEquals(100.0, chain.maxPain()!!, 1e-9)
        val ratios = chain.ratios()
        near(ratios.putCallOi!!, 14_000.0 / 12_000.0, 1e-6)
        near(ratios.putCallVol!!, 1.5, 1e-6)
        assertEquals(12_000L, chain.peakOpenInterest())
        assertFalse("Live bid/ask chain must not flag closed-market last-only", chain.isMarketClosedLastOnly)
    }

    @Test
    fun closedMarketLastPriceFallbackPopulatesIvGreeksAndKeepsBidAskMidSpreadHonest() {
        val expiry = LocalDate.of(2026, 12, 18).toEpochDay()
        val today = expiry - 30
        val nowMs = OptionsMath.expiryCloseMs(today)
        val spot = 200.0
        val years = OptionsMath.yearsToExpiry(expiry, nowMs)
        val trueIv = 0.28
        val callRef = BsModel(spot, 200.0, OptionRight.CALL, years, OptionsMath.RISK_FREE_RATE, 0.0).greeks(trueIv)!!
        val putRef = BsModel(spot, 200.0, OptionRight.PUT, years, OptionsMath.RISK_FREE_RATE, 0.0).greeks(trueIv)!!

        // After-hours / weekend quotes: bid = null, ask = null, impliedVolatility = null, last > 0.
        val call = OptionContractQuote(
            symbol = "AAPL261218C00200000",
            underlying = "AAPL",
            expiryDay = expiry,
            right = OptionRight.CALL,
            strike = 200.0,
            last = callRef.price,
            bid = null,
            ask = null,
            volume = 1200L,
            openInterest = 4800L,
            impliedVolatility = null
        )
        val put = OptionContractQuote(
            symbol = "AAPL261218P00200000",
            underlying = "AAPL",
            expiryDay = expiry,
            right = OptionRight.PUT,
            strike = 200.0,
            last = putRef.price,
            bid = null,
            ask = null,
            volume = 900L,
            openInterest = 5200L,
            impliedVolatility = null
        )

        val cFig = call.figures(spot, nowMs)
        assertNull("Bid stays honest null after hours", cFig.bid)
        assertNull("Ask stays honest null after hours", cFig.ask)
        assertNull("Mid stays strictly tied to (bid, ask)", cFig.mid)
        assertNull("Spread stays strictly tied to (bid, ask)", cFig.spread)
        assertFalse("wideSpread stays false without bid/ask", cFig.wideSpread)
        assertEquals(callRef.price, cFig.last!!, 1e-9)
        assertTrue(cFig.priceEstimated)
        assertTrue(cFig.ivEstimated)
        assertTrue(cFig.greeksEstimated)
        near(cFig.iv!!, trueIv, 1e-5)
        near(cFig.delta!!, callRef.delta, 1e-5)
        near(cFig.gamma!!, callRef.gamma, 1e-5)
        near(cFig.theta!!, callRef.theta, 1e-5)
        near(cFig.vega!!, callRef.vega, 1e-5)
        near(cFig.timeValue!!, callRef.price, 1e-6)
        near(cFig.breakEven!!, 200.0 + callRef.price, 1e-6)
        near(cFig.pop!!, 1.0 - abs(callRef.delta), 1e-5)

        val chain = OptionChainData(
            underlying = "AAPL",
            spot = spot,
            changePct = 0.0,
            expiries = listOf(expiry),
            expiryDay = expiry,
            rows = listOf(ChainRow(200.0, call, put)),
            fetchedAtMs = nowMs
        )
        assertTrue("Closed-market chain with last prices and no bid/ask must set flag", chain.isMarketClosedLastOnly)

        val analytics = chain.analytics(nowMs, today)
        assertTrue(analytics.isMarketClosedLastOnly)
        assertNotNull(analytics.expectedMove)
        near(analytics.expectedMove!!.dollars, 0.85 * (callRef.price + putRef.price), 1e-5)
        near(analytics.atmIv!!, trueIv, 1e-5)
        assertEquals(cFig, analytics.callFiguresAt(0))

        // Single-side after-hours ExpectedMove falls back to BS-solved ATM IV from last price.
        val callOnlyChain = chain.copy(rows = listOf(ChainRow(200.0, call, null)))
        val emFallback = callOnlyChain.expectedMove(today, nowMs)!!
        assertTrue(emFallback.estimated)
        assertTrue(emFallback.dollars > 0.0)

        // Default Standard preset always includes Last immediately beside Bid/Ask.
        assertTrue(OptionColumn.LAST in ColumnPreset.STANDARD.columns)
        assertEquals(listOf(OptionColumn.BID, OptionColumn.ASK, OptionColumn.LAST), ColumnPreset.STANDARD.columns.take(3))
    }

    @Test
    fun newtonRaphsonIvMatchesReferenceAcrossExtremeStrikesAndVols() {
        val cases = listOf(
            Triple(OptionRight.CALL, 100.0, 85.0) to Triple(0.05, 0.25, 0.04),
            Triple(OptionRight.CALL, 100.0, 140.0) to Triple(0.5, 0.65, 0.04),
            Triple(OptionRight.PUT, 100.0, 75.0) to Triple(0.02, 0.80, 0.04),
            Triple(OptionRight.PUT, 100.0, 130.0) to Triple(1.5, 0.22, 0.04),
            Triple(OptionRight.CALL, 500.0, 500.0) to Triple(1.0 / 365.0, 1.40, 0.04),
            Triple(OptionRight.PUT, 500.0, 500.0) to Triple(2.0, 0.05, 0.04)
        )
        for ((a, b) in cases) {
            val (right, spot, strike) = a
            val (years, iv, rate) = b
            val price = OptionsMath.blackScholes(right, spot, strike, years, iv, rate)!!.theoretical
            val solved = OptionsMath.impliedVolatility(right, spot, strike, years, price, rate)
            assertNotNull("Failed to solve IV for $a $b price=$price", solved)
            near(solved!!, iv, 1e-5)
        }

        // Deep-OTM convex tail where pure Newton stalls without bisection safeguard.
        val deepOtmYears = 30.0 / 365.0
        val deepOtmPrice = OptionsMath.blackScholes(OptionRight.PUT, 100.0, 10.0, deepOtmYears, 1.0, 0.04)!!.theoretical
        val deepOtmSolved = OptionsMath.impliedVolatility(OptionRight.PUT, 100.0, 10.0, deepOtmYears, deepOtmPrice, 0.04)
        assertNotNull("Deep-OTM convex tail must converge via hybrid Newton-bisection", deepOtmSolved)
        near(deepOtmSolved!!, 1.0, 1e-5)

        // Short-DTE deep-ITM IEEE-754 flat plateau at vol = 5.0 must return null (not 4.99999).
        val oneHour = 1.0 / (365.0 * 24.0)
        val plateau1 = OptionsMath.blackScholes(OptionRight.CALL, 50.0, 35.0, oneHour, 5.0, 0.04)!!.theoretical
        assertNull("Flat plateau at vol=5.0 must return null", OptionsMath.impliedVolatility(OptionRight.CALL, 50.0, 35.0, oneHour, plateau1, 0.04))

        val tenMin = 10.0 / (365.0 * 24.0 * 60.0)
        val plateau2 = OptionsMath.blackScholes(OptionRight.CALL, 500.0, 425.0, tenMin, 5.0, 0.04)!!.theoretical
        assertNull("Short-DTE flat plateau must return null", OptionsMath.impliedVolatility(OptionRight.CALL, 500.0, 425.0, tenMin, plateau2, 0.04))
    }

    @Test
    fun nonPositiveAndNanQuotesStayClosedMarketAndNullSpread() {
        val expiry = LocalDate.of(2026, 12, 18).toEpochDay()
        val nowMs = OptionsMath.expiryCloseMs(expiry - 20)
        val qZero = OptionContractQuote("T261218C00100000", "T", expiry, OptionRight.CALL, 100.0, last = 3.5, bid = 0.0, ask = 0.0)
        val qBad = OptionContractQuote("T261218P00100000", "T", expiry, OptionRight.PUT, 100.0, last = 3.2, bid = Double.NaN, ask = -1.0)

        val fZero = qZero.figures(100.0, nowMs)
        assertNull("bid=0 must not produce a spread", fZero.spread)
        assertNull(fZero.mid)
        assertTrue(fZero.priceEstimated)

        val fBad = qBad.figures(100.0, nowMs)
        assertNull(fBad.spread)
        assertNull(fBad.mid)
        assertTrue(fBad.priceEstimated)

        val chain = OptionChainData(
            underlying = "T",
            spot = 100.0,
            changePct = 0.0,
            expiries = listOf(expiry),
            expiryDay = expiry,
            rows = listOf(ChainRow(100.0, qZero, qBad)),
            fetchedAtMs = nowMs
        )
        assertTrue("Zero/NaN/negative bid/ask with positive last must be closed-market last-only", chain.isMarketClosedLastOnly)
    }

    @Test
    fun linearMaxPainMatchesQuadraticAcrossLargeChain() {
        val expiry = LocalDate.of(2026, 12, 18).toEpochDay()
        val rows = (0 until 200).map { i ->
            val k = 100.0 + i * 0.5
            val callOi = ((i * 37 + 13) % 5000).toLong() + if (i == 92) 40_000L else 0L
            val putOi = ((i * 53 + 7) % 5000).toLong() + if (i == 92) 42_000L else 0L
            ChainRow(
                strike = k,
                call = OptionContractQuote("T261218C$i", "T", expiry, OptionRight.CALL, k, openInterest = callOi),
                put = OptionContractQuote("T261218P$i", "T", expiry, OptionRight.PUT, k, openInterest = putOi)
            )
        }
        val chain = OptionChainData("T", spot = 146.0, changePct = 0.0, expiries = listOf(expiry), expiryDay = expiry, rows = rows, fetchedAtMs = 1000L)

        // Independent quadratic reference
        var bestK = rows[0].strike
        var bestPayout = Double.POSITIVE_INFINITY
        for (c in rows) {
            var payout = 0.0
            for (r in rows) {
                payout += (r.call!!.openInterest!!).toDouble() * kotlin.math.max(0.0, c.strike - r.strike) +
                    (r.put!!.openInterest!!).toDouble() * kotlin.math.max(0.0, r.strike - c.strike)
            }
            if (payout < bestPayout) {
                bestPayout = payout
                bestK = c.strike
            }
        }
        assertEquals(bestK, chain.maxPain()!!, 1e-9)
    }

    @Test
    fun normalPdfCdfAndNegSharesSingleExpAndAvoidsDeepTailCancellation() {
        val zero = OptionsMath.normalPdfCdfAndNeg(0.0)
        near(zero.pdf, OptionsMath.INV_SQRT_2PI, 1e-12)
        near(zero.cdf, 0.5, 1e-7)
        near(zero.negCdf, 0.5, 1e-7)

        for (x in listOf(-3.5, -1.96, -0.5, 0.5, 1.96, 3.5, 6.0)) {
            val pos = OptionsMath.normalPdfCdfAndNeg(x)
            val neg = OptionsMath.normalPdfCdfAndNeg(-x)
            near(pos.pdf, exp(-0.5 * x * x) * OptionsMath.INV_SQRT_2PI, 1e-12)
            near(pos.pdf, neg.pdf, 1e-12)
            near(pos.cdf, neg.negCdf, 1e-12)
            near(pos.negCdf, neg.cdf, 1e-12)
            near(pos.cdf + pos.negCdf, 1.0, 1e-12)
        }

        // Deep-OTM put tails: Φ(x) rounds to 1.0 in IEEE-754 so naive 1.0 - Φ(x) cancels to 0.0,
        // while normalPdfCdfAndNeg(x).negCdf computes the tail directly with zero cancellation.
        for (x in listOf(9.0, 12.0, 20.0)) {
            val ev = OptionsMath.normalPdfCdfAndNeg(x)
            assertEquals(1.0, ev.cdf, 0.0)
            assertTrue("negCdf($x) must stay strictly positive without 1 - Φ(x) cancellation", ev.negCdf > 0.0)
            near(ev.negCdf, OptionsMath.normalCdf(-x), 1e-30)
        }

        // Deep-OTM put delta uses -negCdf(d1) directly instead of nd1 - 1.0.
        val deepPut = OptionsMath.blackScholes(OptionRight.PUT, 300.0, 100.0, 0.1, 0.25, 0.04)!!
        assertTrue("Deep-OTM put delta must remain negative and finite", deepPut.delta < 0.0 && deepPut.delta > -1e-10)

        assertEquals(NormalPdfCdf(0.0, 1.0, 0.0), OptionsMath.normalPdfCdfAndNeg(Double.POSITIVE_INFINITY))
        assertEquals(NormalPdfCdf(0.0, 0.0, 1.0), OptionsMath.normalPdfCdfAndNeg(Double.NEGATIVE_INFINITY))
        assertEquals(NormalPdfCdf(0.0, 1.0, 0.0), OptionsMath.normalPdfCdfAndNeg(40.0))
        assertEquals(NormalPdfCdf(0.0, 0.0, 1.0), OptionsMath.normalPdfCdfAndNeg(-40.0))

        // NaN must propagate NaN across pdf/cdf/negCdf and normalCdf (never conflated with -Infinity).
        val nanEval = OptionsMath.normalPdfCdfAndNeg(Double.NaN)
        assertTrue(nanEval.pdf.isNaN())
        assertTrue(nanEval.cdf.isNaN())
        assertTrue(nanEval.negCdf.isNaN())
        assertTrue(OptionsMath.normalCdf(Double.NaN).isNaN())

        // Subnormal spread underflow in blackScholes & BsModel.markAt must return null (never -100.0).
        assertNull(OptionsMath.blackScholes(OptionRight.PUT, 100.0, 100.0, 1e-250, 1e-200, 0.0))
        assertNull(OptionsMath.blackScholes(OptionRight.CALL, 100.0, 100.0, 1e-250, 1e-200, 0.0))
        assertNull(BsModel(100.0, 100.0, OptionRight.PUT, 1e-250, 0.0, 0.0).markAt(100.0, 1e-200))
    }

    @Test
    fun fusedImpliedVolatilityAndGreeksMatchesStandaloneAcrossRegimes() {
        data class Case(
            val right: OptionRight,
            val spot: Double,
            val strike: Double,
            val years: Double,
            val rate: Double,
            val yieldRate: Double,
            val iv: Double
        )
        val cases = listOf(
            Case(OptionRight.CALL, 100.0, 100.0, 1.0, 0.05, 0.0, 0.20),
            Case(OptionRight.PUT, 100.0, 100.0, 1.0, 0.05, 0.0, 0.20),
            Case(OptionRight.CALL, 102.0, 96.0, 0.4, 0.031, 0.017, 0.26),
            Case(OptionRight.PUT, 180.0, 190.0, 2.2, -0.01, 0.014, 0.25),
            Case(OptionRight.PUT, 6050.0, 6075.0, 1.0 / 365.0, 0.05, 0.005, 0.165),
            Case(OptionRight.CALL, 500.0, 560.0, 30.0 / 365.0, 0.04, 0.0, 0.55),
            Case(OptionRight.PUT, 100.0, 10.0, 30.0 / 365.0, 0.04, 0.0, 1.0)
        )
        for (c in cases) {
            val model = BsModel(c.spot, c.strike, c.right, c.years, c.rate, c.yieldRate)
            val target = model.greeks(c.iv)!!
            val fused = model.impliedVolatilityAndGreeks(target.price)
            assertNotNull("Fused IV+Greeks must converge for $c", fused)
            val (iv, est) = fused!!
            near(iv, c.iv, 1e-5)

            // Exact consistency: fused Greeks must match standalone greeks(iv) to machine epsilon.
            val refAtSolved = model.greeks(iv)!!
            near(est.price, refAtSolved.price, 1e-12)
            near(est.delta, refAtSolved.delta, 1e-12)
            near(est.gamma, refAtSolved.gamma, 1e-12)
            near(est.theta, refAtSolved.theta, 1e-12)
            near(est.vega, refAtSolved.vega, 1e-12)
            near(est.rho, refAtSolved.rho, 1e-12)
        }

        // Invalid prices and IEEE-754 flat plateau at vol=5.0 must still return null.
        val m = vanilla(OptionRight.CALL)
        for (bad in listOf(0.0, 3.0, 100.0, Double.NaN, Double.POSITIVE_INFINITY)) {
            assertNull(m.impliedVolatilityAndGreeks(bad))
        }
        val oneHour = 1.0 / (365.0 * 24.0)
        val plateauPrice = OptionsMath.blackScholes(OptionRight.CALL, 50.0, 35.0, oneHour, 5.0, 0.04)!!.theoretical
        assertNull(BsModel(50.0, 35.0, OptionRight.CALL, oneHour, 0.04, 0.0).impliedVolatilityAndGreeks(plateauPrice))
    }

    @Test
    fun preparedMarkAndPreparedPayoffMatchDirectEvaluation() {
        val models = listOf(
            BsModel(100.0, 100.0, OptionRight.CALL, 45.0 / 365.0, 0.04, 0.0) to 0.30,
            BsModel(100.0, 105.0, OptionRight.PUT, 45.0 / 365.0, 0.04, 0.0) to 0.35,
            BsModel(150.0, 140.0, OptionRight.CALL, 0.8, 0.05, 0.02) to 0.25,
            BsModel(180.0, 190.0, OptionRight.PUT, 1.5, -0.01, 0.015) to 0.40
        )
        val spots = listOf(0.0, 10.0, 75.0, 99.5, 100.0, 105.0, 150.0, 220.0, 400.0)
        for ((model, iv) in models) {
            val prepared = PreparedMark.create(model, iv)!!
            for (s in spots) {
                val expected = model.markAt(s, iv)!!
                val actual = prepared.markAt(s)!!
                near(actual, expected, 1e-11)
            }
            assertNull(prepared.markAt(-1.0))
            assertNull(prepared.markAt(Double.NaN))
        }

        // Invalid creation inputs return null.
        assertNull(PreparedMark.create(vanilla(OptionRight.CALL), 0.0))
        assertNull(PreparedMark.create(vanilla(OptionRight.CALL).copy(years = 0.0), 0.25))
        assertNull(PreparedMark.create(vanilla(OptionRight.CALL).copy(strike = -5.0), 0.25))

        // PreparedPayoff matches OptionsMath.payoff & OptionsMath.payoffT0 for diagonal & T+0 sweeps.
        val backModel = BsModel(100.0, 105.0, OptionRight.CALL, 60.0 / 365.0, 0.04, 0.01)
        val diagLegs = listOf(
            PayoffLeg(100.0, OptionRight.CALL, -1),
            PayoffLeg(105.0, OptionRight.CALL, 1, remaining = backModel to 0.32)
        )
        val prepDiag = PreparedPayoff.fromPayoffLegs(diagLegs)!!
        for (s in spots) {
            near(prepDiag.eval(2.5, 100.0, s)!!, OptionsMath.payoff(diagLegs, 2.5, 100.0, s)!!, 1e-9)
        }

        val t0Legs = listOf(
            Triple(BsModel(100.0, 95.0, OptionRight.PUT, 30.0 / 365.0, 0.04, 0.0), 0.28, -1),
            Triple(BsModel(100.0, 105.0, OptionRight.CALL, 30.0 / 365.0, 0.04, 0.0), 0.26, 1)
        )
        val prepT0 = PreparedPayoff.fromT0Legs(t0Legs)!!
        for (s in spots) {
            near(prepT0.eval(1.2, 100.0, s)!!, OptionsMath.payoffT0(t0Legs, 1.2, 100.0, s)!!, 1e-9)
        }
    }
}
