package com.sublogik.localcharts.benchmarks

import com.sublogik.localcharts.model.Instrument
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

class BenchmarkMathTest {
    @Test fun catalogCoversAllEightIndustriesAndCommoditiesWithoutDeadSymbols() {
        for (industry in Industry.entries) {
            val count = BenchmarkCatalog.CATALOG.count { it.industry == industry }
            assertTrue("industry $industry should have >= 3 series", count >= 3)
            assertTrue(BenchmarkCatalog.categoriesFor(industry).isNotEmpty())
        }

        val forbidden = setOf("LBS=F", "^BDI", "UX=F", "LTH=F", "COB=F", "PRK=F")
        for (s in BenchmarkCatalog.CATALOG) {
            val src = s.source
            if (src is SourceSpec.Yahoo) {
                assertFalse("dead Yahoo symbol ${src.symbol} leaked into catalog", src.symbol in forbidden)
            }
            s.chartSymbol?.let { sym ->
                for (dead in forbidden) {
                    assertFalse("dead symbol $dead in chartSymbol for ${s.id}", dead in sym)
                }
            }
        }

        val move = BenchmarkCatalog.seriesById("yahoo_move")!!
        assertEquals("ICE BofA MOVE Index", move.name)

        val lumber = BenchmarkCatalog.seriesById("comm_lumber")!!
        assertEquals(SourceSpec.Yahoo("LBR=F"), lumber.source)
        assertEquals(Instrument(Instrument.YAHOO, "LBR=F"), lumber.directChartInstrument)

        // Formula spread chart symbols MUST NEVER create invalid single-ticker Android Instruments.
        val formulas = BenchmarkCatalog.CATALOG.filter { it.source is SourceSpec.YahooFormula }
        assertEquals(5, formulas.size)
        for (f in formulas) {
            assertNull("formula ${f.id} must not expose directChartInstrument", f.directChartInstrument)
        }

        // Display unit suffix must not duplicate '%' or 'bps' already included by formatValue().
        assertEquals("", BenchmarkCatalog.seriesById("ust_10y")!!.displayUnitSuffix())
        assertEquals("", BenchmarkCatalog.seriesById("ust_2s10s")!!.displayUnitSuffix())
        assertEquals("$/bbl", BenchmarkCatalog.seriesById("comm_wti")!!.displayUnitSuffix())

        // Dedicated Commodities universe covers all 9 groups and >= 40 contracts + 5 spreads.
        for (group in CommodityGroup.entries) {
            assertTrue(
                "commodity group $group must be non-empty",
                BenchmarkCatalog.commoditiesForGroup(group).isNotEmpty()
            )
        }
        assertTrue(BenchmarkCatalog.commoditySeries().size >= 40)
        assertEquals(5, BenchmarkCatalog.commoditiesForGroup(CommodityGroup.SPREADS).size)

        // Unique series IDs.
        val ids = BenchmarkCatalog.CATALOG.map { it.id }.toSet()
        assertEquals(BenchmarkCatalog.CATALOG.size, ids.size)
    }

    @Test fun evolutionComputesAllTenHorizonsAndRespectsCadenceAndDepth() {
        val startDay = BenchmarkMath.daysFromCivil(2015, 1, 1)
        val endDay = BenchmarkMath.daysFromCivil(2026, 12, 31)
        val pts = ArrayList<DataPoint>()
        var d = startDay
        while (d <= endDay) {
            if (Math.floorMod(d + 4, 7) < 5) {
                pts.add(DataPoint(d, 100.0 + (d - startDay) * 0.05))
            }
            d++
        }
        val history = SeriesHistory.fromUnsorted(pts, 1_000L)
        val evo = BenchmarkMath.computeEvolution(history, Cadence.DAILY)
        for (h in Horizon.entries) {
            val v = evo.get(h)
            assertNotNull("horizon $h missing", v)
            assertTrue("horizon $h = $v", v!!.isFinite() && v > 0.0)
        }
        assertTrue(evo.get(Horizon.Y10)!! > evo.get(Horizon.Y7)!!)
        assertTrue(evo.get(Horizon.Y7)!! > evo.get(Horizon.Y5)!!)
        assertTrue(evo.get(Horizon.Y5)!! > evo.get(Horizon.Y3)!!)
        assertTrue(evo.get(Horizon.Y3)!! > evo.get(Horizon.Y1)!!)
        assertTrue(evo.get(Horizon.Y1)!! > evo.get(Horizon.M6)!!)
        assertTrue(evo.get(Horizon.M6)!! > evo.get(Horizon.M3)!!)
        assertTrue(evo.get(Horizon.M3)!! > evo.get(Horizon.M1)!!)
        assertTrue(evo.get(Horizon.M1)!! > evo.get(Horizon.D7)!!)

        // Monthly cadence: 7D must be null, 1M..10Y + All populated.
        val mPts = ArrayList<DataPoint>()
        for (year in 2015..2026) {
            for (month in 1..12) {
                mPts.add(DataPoint(BenchmarkMath.daysFromCivil(year, month, 1), 50.0 + ((year - 2015) * 12 + (month - 1))))
            }
        }
        val mHist = SeriesHistory.fromUnsorted(mPts, 1_000L)
        val mEvo = BenchmarkMath.computeEvolution(mHist, Cadence.MONTHLY)
        assertNull(mEvo.get(Horizon.D7))
        for (h in Horizon.GRAPH) {
            assertNotNull("monthly horizon $h should exist", mEvo.get(h))
        }

        // Short 2-year history: 7D..1Y + All present, 3Y..10Y null.
        val shortStart = BenchmarkMath.daysFromCivil(2025, 1, 1)
        val shortEnd = BenchmarkMath.daysFromCivil(2026, 12, 31)
        val shortPts = (shortStart..shortEnd).map { day -> DataPoint(day, 100.0 + (day - shortStart) * 0.1) }
        val shortEvo = BenchmarkMath.computeEvolution(SeriesHistory.fromUnsorted(shortPts, 1_000L), Cadence.DAILY)
        assertNotNull(shortEvo.get(Horizon.D7))
        assertNotNull(shortEvo.get(Horizon.Y1))
        assertNotNull(shortEvo.get(Horizon.ALL))
        assertNull(shortEvo.get(Horizon.Y3))
        assertNull(shortEvo.get(Horizon.Y5))
        assertNull(shortEvo.get(Horizon.Y7))
        assertNull(shortEvo.get(Horizon.Y10))
    }

    @Test fun tightenedToleranceAndZeroNonFiniteFormatting() {
        assertEquals(3L, BenchmarkMath.toleranceDays(Cadence.DAILY, 7L))
        assertEquals(7L, BenchmarkMath.toleranceDays(Cadence.DAILY, 30L))
        assertEquals(7L, BenchmarkMath.toleranceDays(Cadence.DAILY, 91L))
        assertEquals(15L, BenchmarkMath.toleranceDays(Cadence.DAILY, 365L))
        assertEquals(22L, BenchmarkMath.toleranceDays(Cadence.MONTHLY, 91L))

        val d0 = BenchmarkMath.daysFromCivil(2026, 1, 1)
        val hist = SeriesHistory.fromUnsorted(
            listOf(
                DataPoint(d0, 0.0),
                DataPoint(d0 + 10, Double.NaN),
                DataPoint(d0 + 15, Double.POSITIVE_INFINITY),
                DataPoint(d0 + 30, 12.5)
            ),
            0L
        )
        assertEquals(2, hist.points.size)
        val evo = BenchmarkMath.computeEvolution(hist, Cadence.DAILY)
        for (h in Horizon.entries) {
            assertNull("zero base must yield null, never Inf/NaN", evo.get(h))
        }

        // Percentage formatting: no NaN/Inf, no signed zero, 0.0% for |v| < 0.05.
        assertEquals("—", BenchmarkMath.formatPct(Double.NaN))
        assertEquals("—", BenchmarkMath.formatPct(Double.POSITIVE_INFINITY))
        assertEquals("—", BenchmarkMath.formatPct(null))
        assertEquals("0.0%", BenchmarkMath.formatPct(-0.04))
        assertEquals("0.0%", BenchmarkMath.formatPct(0.04))
        assertEquals("0.0%", BenchmarkMath.formatPct(-0.0))
        assertEquals("+12.4%", BenchmarkMath.formatPct(12.44))
        assertEquals("-3.1%", BenchmarkMath.formatPct(-3.12))
        assertEquals("+142%", BenchmarkMath.formatPct(142.3))

        // Negative currency formatting puts minus sign before `$` and normalizes -0.00.
        val spread = BenchmarkCatalog.seriesById("spread_wti_brent")!!
        assertEquals("-$3.83", spread.formatValue(-3.83))
        assertEquals("$0.00", spread.formatValue(-0.001))
        assertEquals("—", spread.formatValue(Double.NaN))

        val stables = BenchmarkCatalog.seriesById("defillama_stables")!!
        assertEquals("$205.00B", stables.formatValue(205_000_000_000.0))

        // 2-day history must NOT populate 7D; 2-month monthly history must NOT populate 3M.
        val twoDay = SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 10.0), DataPoint(d0 + 2, 11.0)), 0L)
        assertNull(BenchmarkMath.computeEvolution(twoDay, Cadence.DAILY).get(Horizon.D7))

        val twoMonth = SeriesHistory.fromUnsorted(
            listOf(
                DataPoint(BenchmarkMath.daysFromCivil(2026, 10, 1), 100.0),
                DataPoint(BenchmarkMath.daysFromCivil(2026, 11, 1), 102.0),
                DataPoint(BenchmarkMath.daysFromCivil(2026, 12, 1), 105.0)
            ),
            0L
        )
        val mEvo = BenchmarkMath.computeEvolution(twoMonth, Cadence.MONTHLY)
        assertNotNull(mEvo.get(Horizon.M1))
        assertNull(mEvo.get(Horizon.M3))
    }

    @Test fun formulaSpreadsAndNormalizedOverlaysMatchExactMath() {
        val d0 = BenchmarkMath.daysFromCivil(2026, 1, 1)
        val d1 = BenchmarkMath.daysFromCivil(2026, 1, 2)
        val legs = mapOf(
            "RB=F" to SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 2.0), DataPoint(d1, 2.2)), 0L),
            "HO=F" to SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 2.5), DataPoint(d1, 2.6)), 0L),
            "CL=F" to SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 70.0), DataPoint(d1, 72.0)), 0L),
            "BZ=F" to SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 73.83), DataPoint(d1, 75.0)), 0L),
            "GC=F" to SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 2500.0), DataPoint(d1, 2600.0)), 0L),
            "SI=F" to SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 25.0), DataPoint(d1, 26.0)), 0L),
            "HG=F" to SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 4.5), DataPoint(d1, 5.2)), 0L),
            "ZM=F" to SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 300.0), DataPoint(d1, 310.0)), 0L),
            "ZL=F" to SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 45.0), DataPoint(d1, 46.0)), 0L),
            "ZS=F" to SeriesHistory.fromUnsorted(listOf(DataPoint(d0, 1000.0), DataPoint(d1, 1020.0)), 0L)
        )

        val crack = BenchmarkMath.evaluateFormula(FormulaKind.CRACK_321, legs, 123L)!!
        assertTrue(abs(crack.points[0].value - 21.0) < 1e-9)
        assertTrue(abs(crack.points[1].value - 26.0) < 1e-9)

        val wtiBrent = BenchmarkMath.evaluateFormula(FormulaKind.WTI_BRENT, legs, 123L)!!
        assertTrue(abs(wtiBrent.points[0].value - (-3.83)) < 1e-9)

        val gcSi = BenchmarkMath.evaluateFormula(FormulaKind.GOLD_SILVER, legs, 123L)!!
        assertTrue(abs(gcSi.points[0].value - 100.0) < 1e-9)

        val hgGc = BenchmarkMath.evaluateFormula(FormulaKind.COPPER_GOLD, legs, 123L)!!
        assertTrue(abs(hgGc.points[0].value - 1.8) < 1e-9)

        val crush = BenchmarkMath.evaluateFormula(FormulaKind.SOYBEAN_CRUSH, legs, 123L)!!
        // (300*0.022 + 45*0.11) - 1000/100 = (6.6 + 4.95) - 10.0 = 1.55
        assertTrue(abs(crush.points[0].value - 1.55) < 1e-9)

        val norm = BenchmarkMath.normalizeToPct("crack", "3-2-1", crack, Horizon.ALL)!!
        assertTrue(abs(norm.points[0].value) < 1e-9)
        assertTrue(abs(norm.latestPct!! - ((26.0 - 21.0) / 21.0 * 100.0)) < 1e-6)
    }
}
