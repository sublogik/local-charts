package com.sublogik.localcharts.benchmarks

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

class BenchmarkParsersTest {
    private val nowMs = BenchmarkMath.daysFromCivil(2026, 12, 31) * BenchmarkMath.DAY_MS

    private fun <T> expectOk(res: FetchResult<T>): T {
        assertTrue("expected Ok, got $res", res is FetchResult.Ok)
        return (res as FetchResult.Ok).value
    }

    @Test fun parsesAllTierAAndTierBSourcesAccurately() {
        // 1. Yahoo v8 chart JSON
        val yahoo = """{"chart":{"result":[{"timestamp":[1704067200,1704153600,1704240000],"indicators":{"quote":[{"close":[71.25,null,73.50]}]}}]}}"""
        val y = expectOk(BenchmarkParsers.parseYahooChart(yahoo, nowMs))
        assertEquals(2, y.points.size)
        assertEquals(71.25, y.points[0].value, 1e-9)
        assertEquals(73.50, y.points[1].value, 1e-9)

        // 2. BLS Public Data API v1 JSON (skips M13 annual average and out-of-range years)
        val bls = """{"status":"REQUEST_SUCCEEDED","Results":{"series":[{"seriesID":"PCU334413334413","data":[{"year":"2026","period":"M11","value":"58.4"},{"year":"2026","period":"M10","value":"57.9"},{"year":"2026","period":"M13","value":"58.1"},{"year":"1899","period":"M01","value":"10.0"},{"year":"2101","period":"M01","value":"99.0"}]}]}}"""
        val b = expectOk(BenchmarkParsers.parseBlsV1(bls, "PCU334413334413", nowMs))
        assertEquals(2, b.points.size)
        assertEquals(58.4, b.points[1].value, 1e-9)

        // BLS rate-limit signal maps cleanly to FetchError.RateLimited
        val blsLimited = """{"status":"REQUEST_NOT_PROCESSED","message":["Threshold reached"]}"""
        assertEquals(FetchResult.Err(FetchError.RateLimited), BenchmarkParsers.parseBlsV1(blsLimited, "X", nowMs))

        // 3. Bank of Canada Valet JSON
        val boc = """{"observations":[{"d":"2026-12-16","W.ENER":{"v":"612.4"}},{"d":"2026-12-23","W.ENER":{"v":"624.8"}}]}"""
        val v = expectOk(BenchmarkParsers.parseBocValet(boc, "W.ENER", nowMs))
        assertEquals(2, v.points.size)
        assertEquals(624.8, v.latest()!!.value, 1e-9)

        // 4. USDA AMS LMR Datamart JSON (filters to Choice when grade present)
        val usda = """{"results":[{"report_date":"12/29/2026","grade":"Choice","current_cutout_value":"318.45"},{"report_date":"12/29/2026","grade":"Select","current_cutout_value":"290.10"},{"report_date":"12/30/2026","grade":"Choice","current_cutout_value":"321.10"}]}"""
        val u = expectOk(BenchmarkParsers.parseUsdaLmr(usda, "current_cutout_value", nowMs))
        assertEquals(2, u.points.size)
        assertEquals(321.10, u.latest()!!.value, 1e-9)

        // 5. UN FAO Food Price Index CSV
        val fao = "FAO Food Price Index\n\nDate,Food Price Index,Meat,Dairy,Cereals,Oils,Sugar\n2026-10,126.4,119.1,139.1,114.4,152.7,129.6\n2026-11,127.5,118.1,139.9,111.4,164.1,126.4\n"
        val f = expectOk(BenchmarkParsers.parseFaoCsv(fao, "Food Price Index", nowMs))
        assertEquals(2, f.points.size)
        assertEquals(127.5, f.latest()!!.value, 1e-9)

        // 6. U.S. Treasury XML (nominal + derived SPREAD_2S10S in bps)
        val xml = """<feed><entry><content><m:properties><d:NEW_DATE>2026-12-30T00:00:00</d:NEW_DATE><d:BC_2YEAR>4.10</d:BC_2YEAR><d:BC_10YEAR>4.45</d:BC_10YEAR></m:properties></content></entry></feed>"""
        val t10 = expectOk(BenchmarkParsers.parseTreasuryXml(xml, "BC_10YEAR", nowMs))
        assertTrue(abs(t10.latest()!!.value - 4.45) < 1e-9)
        val spread = expectOk(BenchmarkParsers.parseTreasuryXml(xml, "SPREAD_2S10S", nowMs))
        assertTrue(abs(spread.latest()!!.value - 35.0) < 1e-6)

        // 7. DeFiLlama stablecoins & TVL
        val stables = """[{"date":"1735516800","totalCirculatingUSD":{"peggedUSD":205000000000.0}}]"""
        val st = expectOk(BenchmarkParsers.parseDefiLlamaStablecoins(stables, nowMs))
        assertEquals(205_000_000_000.0, st.latest()!!.value, 1e-3)

        val tvl = """[{"date":1735516800,"tvl":125000000000.0}]"""
        val tv = expectOk(BenchmarkParsers.parseDefiLlamaTvl(tvl, nowMs))
        assertEquals(125_000_000_000.0, tv.latest()!!.value, 1e-3)

        // 8. Alternative.me Fear & Greed
        val fng = """{"data":[{"value":"68","timestamp":"1735516800"},{"value":"62","timestamp":"1735430400"}]}"""
        val fg = expectOk(BenchmarkParsers.parseAlternativeFng(fng, nowMs))
        assertEquals(2, fg.points.size)
        assertEquals(68.0, fg.latest()!!.value, 1e-9)

        // 9. United Compute GPU Spot
        val uc = """{"history":[{"date":"2026-12-29","H100":2.18},{"date":"2026-12-30","H100":2.24}]}"""
        val gpu = expectOk(BenchmarkParsers.parseUnitedCompute(uc, "H100", nowMs))
        assertEquals(2.24, gpu.latest()!!.value, 1e-9)

        // 10. Optional Tier B: MemoryIndex.io JSON (history + snapshot)
        val mi = """{"history":[{"date":"2026-11-30","price":5.10},{"date":"2026-12-30","price":5.65}]}"""
        val mem = expectOk(BenchmarkParsers.parseMemoryIndex(mi, "ddr5-16g", nowMs))
        assertEquals(5.65, mem.latest()!!.value, 1e-9)

        val miSnap = """{"prices":[{"id":"hbm3e-36","price":385.0,"updated":"2026-12-30"}]}"""
        val memSnap = expectOk(BenchmarkParsers.parseMemoryIndex(miSnap, "hbm3e-36", nowMs))
        assertEquals(385.0, memSnap.latest()!!.value, 1e-9)

        // 11. Optional Tier B: Official FRED JSON API (drops "." missing entries)
        val fred = """{"observations":[{"date":"2026-12-29","value":"."},{"date":"2026-12-30","value":"3.14"}]}"""
        val fr = expectOk(BenchmarkParsers.parseFredJson(fred, nowMs))
        assertEquals(1, fr.points.size)
        assertEquals(3.14, fr.latest()!!.value, 1e-9)

        // 12. Optional Tier B: EIA API v2 JSON
        val eia = """{"response":{"data":[{"period":"2026-12-19","value":"421.5"},{"period":"2026-12-26","value":"418.2"}]}}"""
        val ei = expectOk(BenchmarkParsers.parseEiaV2(eia, nowMs))
        assertEquals(2, ei.points.size)
        assertEquals(418.2, ei.latest()!!.value, 1e-9)

        // 13. Optional Tier B: Ornn OCPI JSON
        val ornn = """{"data":[{"date":"2026-12-29","ocpi":2.41},{"date":"2026-12-30","ocpi":2.48}]}"""
        val or = expectOk(BenchmarkParsers.parseOrnnOcpi(ornn, nowMs))
        assertEquals(2, or.points.size)
        assertEquals(2.48, or.latest()!!.value, 1e-9)
    }

    @Test fun invalidPayloadsReturnParseErrorsCleanly() {
        assertTrue(BenchmarkParsers.parseYahooChart("{not json", nowMs) is FetchResult.Err)
        assertTrue(BenchmarkParsers.parseFredJson("""{"observations":[{"date":"2026-12-29","value":"."}]}""", nowMs) is FetchResult.Err)
        assertTrue(BenchmarkParsers.parseFaoCsv("Date,Other\n2026-10,10.0\n", "Cereals", nowMs) is FetchResult.Err)
        assertTrue(BenchmarkParsers.parseTreasuryXml("<feed></feed>", "BC_10YEAR", nowMs) is FetchResult.Err)
    }
}
