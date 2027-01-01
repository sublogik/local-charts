package com.sublogik.localcharts.calendar

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

class BlsParserAndMathTest {

    private fun event(country: String, name: String, atMs: Long = 1_760_000_000_000L) = EconomicEvent(
        atMs = atMs,
        country = country,
        name = name,
        digits = 1,
        exactTime = true,
        importance = Importance.HIGH,
        sector = Sector.PRICES
    )

    private fun seriesJson(id: String, entries: List<Triple<Int, String, String>>): JSONObject {
        val data = JSONArray()
        for ((year, period, value) in entries) {
            data.put(
                JSONObject()
                    .put("year", year.toString())
                    .put("period", period)
                    .put("periodName", "Month")
                    .put("value", value)
            )
        }
        return JSONObject().put("seriesID", id).put("data", data)
    }

    private fun envelope(vararg series: JSONObject): String {
        val arr = JSONArray()
        for (s in series) arr.put(s)
        return JSONObject()
            .put("status", "REQUEST_SUCCEEDED")
            .put("Results", JSONObject().put("series", arr))
            .toString()
    }

    @Test
    fun matchesOnlyUsBlsReleasesAndRejectsForeignOrNonBlsEvents() {
        // Supported U.S. BLS releases
        assertEquals(BlsReport.CPI, matchBlsReport(event("us", "CPI y/y")))
        assertEquals(BlsReport.CPI, matchBlsReport(event("US", "Core CPI m/m")))
        assertEquals(BlsReport.CPI, matchBlsReport(event("us", "Consumer Price Index")))
        assertEquals(BlsReport.EMPLOYMENT, matchBlsReport(event("us", "Nonfarm Payrolls")))
        assertEquals(BlsReport.EMPLOYMENT, matchBlsReport(event("us", "Unemployment Rate")))
        assertEquals(BlsReport.EMPLOYMENT, matchBlsReport(event("us", "Average Hourly Earnings m/m")))
        assertEquals(BlsReport.EMPLOYMENT, matchBlsReport(event("us", "Labor Force Participation Rate")))
        assertEquals(BlsReport.EMPLOYMENT, matchBlsReport(event("us", "Average Weekly Hours")))
        assertEquals(BlsReport.EMPLOYMENT, matchBlsReport(event("us", "U-6 Unemployment Rate")))
        assertEquals(BlsReport.PPI, matchBlsReport(event("us", "PPI m/m")))
        assertEquals(BlsReport.PPI, matchBlsReport(event("us", "Core PPI y/y")))
        assertEquals(BlsReport.JOLTS, matchBlsReport(event("us", "JOLTS Job Openings")))
        assertEquals(BlsReport.JOLTS, matchBlsReport(event("us", "JOLTS Job Quits")))

        // Non-U.S. countries never match
        assertNull(matchBlsReport(event("eu", "CPI y/y")))
        assertNull(matchBlsReport(event("gb", "Unemployment Rate")))
        assertNull(matchBlsReport(event("ca", "PPI m/m")))
        assertNull(matchBlsReport(event("jp", "Consumer Price Index")))

        // Non-BLS U.S. releases never match
        assertNull(matchBlsReport(event("us", "ADP Employment Change")))
        assertNull(matchBlsReport(event("us", "ADP Nonfarm Employment Change")))
        assertNull(matchBlsReport(event("us", "Initial Jobless Claims")))
        assertNull(matchBlsReport(event("us", "Core PCE m/m")))
        assertNull(matchBlsReport(event("us", "GDP q/q")))
        assertNull(matchBlsReport(event("us", "Fed Interest Rate Decision")))
    }

    @Test
    fun requestBodyCoversAllCuratedSeriesWithinV1LimitAndIncludesWpsfd423() {
        for (report in BlsReport.entries) {
            val specs = report.specs()
            assertTrue("${report.name} exceeds BLS v1 25-series limit", specs.size <= 25)
            val parsed = JSONObject(report.requestBody(2026))
            assertEquals("2024", parsed.getString("startyear"))
            assertEquals("2026", parsed.getString("endyear"))
            val ids = parsed.getJSONArray("seriesid")
            assertEquals(specs.size, ids.length())
        }
        assertTrue(
            "PPI must include official Final Demand Trade Services series WPSFD423",
            BlsReport.PPI.specs().any { it.seriesId == "WPSFD423" && it.category == BlsCategory.PPI_TRADE_SERVICES }
        )
    }

    @Test
    fun parsesCpiSkipsM13AndComputesMomYoyAndTwelveMonthSparkline() {
        val payload = envelope(
            seriesJson(
                "CUSR0000SA0",
                listOf(
                    Triple(2026, "M13", "999.999"),
                    Triple(2026, "M11", "337.196"),
                    Triple(2026, "M10", "336.188"),
                    Triple(2026, "M09", "335.100"),
                    Triple(2026, "M08", "334.400"),
                    Triple(2026, "M07", "333.800"),
                    Triple(2026, "M06", "333.000"),
                    Triple(2026, "M05", "332.200"),
                    Triple(2026, "M04", "331.500"),
                    Triple(2026, "M03", "330.800"),
                    Triple(2026, "M02", "330.100"),
                    Triple(2026, "M01", "329.400"),
                    Triple(2025, "M12", "328.900"),
                    Triple(2025, "M11", "328.300"),
                    Triple(2025, "M10", "327.600"),
                    Triple(2025, "M09", "-")
                )
            ),
            seriesJson(
                "CUSR0000SA0L1E",
                listOf(
                    Triple(2026, "M11", "322.000"),
                    Triple(2026, "M10", "321.000"),
                    Triple(2025, "M11", "312.000")
                )
            )
        )

        val result = BlsParser.parseResponse(BlsReport.CPI, payload)
        assertTrue(result is BlsResult.Ok)
        val breakdown = (result as BlsResult.Ok).breakdown
        assertEquals(2026 to 11, breakdown.latestPeriod())
        val rows = breakdown.rows()
        assertEquals(BlsReport.CPI.specs().size, rows.size)

        val headline = rows[0]
        assertEquals(BlsCategory.CPI_ALL_ITEMS, headline.spec.category)
        assertEquals(MonthPoint(2026, 11, 337.196), headline.latest)
        assertTrue(abs(headline.mom!! - 0.30) < 0.01)
        assertTrue(abs(headline.yoy!! - 2.71) < 0.01)
        assertEquals("+0.3%", headline.primaryText())
        assertEquals("+2.7%", headline.yoyText())
        assertEquals(12, headline.sparkline.size)

        val core = rows[1]
        assertEquals(BlsCategory.CPI_CORE, core.spec.category)
        assertTrue(abs(core.mom!! - 0.3115) < 0.01)
        assertTrue(abs(core.yoy!! - 3.205) < 0.01)
    }

    @Test
    fun parsesEmploymentPpiWithWpsfd423AndJoltsAccurately() {
        // Employment
        val empPayload = envelope(
            seriesJson(
                "CES0000000001",
                listOf(
                    Triple(2026, "M11", "159288"),
                    Triple(2026, "M10", "159061"),
                    Triple(2025, "M11", "157148")
                )
            ),
            seriesJson(
                "LNS14000000",
                listOf(
                    Triple(2026, "M11", "4.2"),
                    Triple(2026, "M10", "4.1"),
                    Triple(2025, "M11", "3.8")
                )
            ),
            seriesJson(
                "CES0500000003",
                listOf(
                    Triple(2026, "M11", "35.61"),
                    Triple(2026, "M10", "35.47"),
                    Triple(2025, "M11", "34.24")
                )
            ),
            seriesJson(
                "CES0500000002",
                listOf(
                    Triple(2026, "M11", "34.3"),
                    Triple(2026, "M10", "34.2"),
                    Triple(2025, "M11", "34.4")
                )
            )
        )
        val emp = (BlsParser.parseResponse(BlsReport.EMPLOYMENT, empPayload) as BlsResult.Ok).breakdown
        val empRows = emp.rows()
        val nfp = empRows.first { it.spec.category == BlsCategory.EMP_TOTAL_NONFARM }
        assertEquals(227.0, nfp.mom!!, 1e-9)
        assertEquals(2140.0, nfp.yoy!!, 1e-9)
        assertEquals("+227K", nfp.primaryText())
        assertEquals("+2.14M", nfp.yoyText())

        val u3 = empRows.first { it.spec.category == BlsCategory.EMP_UNEMPLOYMENT_U3 }
        assertEquals("4.2%", u3.primaryText())
        assertEquals("+0.1 pp", u3.momText())
        assertEquals("+0.4 pp", u3.yoyText())

        val ahe = empRows.first { it.spec.category == BlsCategory.EMP_AVERAGE_HOURLY_EARNINGS }
        assertEquals("$35.61", ahe.latestRawText())
        assertEquals("+0.4%", ahe.primaryText())
        assertEquals("+4.0%", ahe.yoyText())

        val hours = empRows.first { it.spec.category == BlsCategory.EMP_AVERAGE_WEEKLY_HOURS }
        assertEquals("34.3h", hours.primaryText())
        assertEquals("+0.1h", hours.momText())
        assertEquals("-0.1h", hours.yoyText())

        // PPI including WPSFD423
        val ppiPayload = envelope(
            seriesJson(
                "WPSFD4",
                listOf(
                    Triple(2026, "M11", "146.2"),
                    Triple(2026, "M10", "145.6"),
                    Triple(2025, "M11", "142.0")
                )
            ),
            seriesJson(
                "WPSFD423",
                listOf(
                    Triple(2026, "M11", "151.5"),
                    Triple(2026, "M10", "150.0"),
                    Triple(2025, "M11", "147.0")
                )
            )
        )
        val ppi = (BlsParser.parseResponse(BlsReport.PPI, ppiPayload) as BlsResult.Ok).breakdown
        val ppiRows = ppi.rows()
        assertEquals("+0.4%", ppiRows[0].primaryText())
        assertEquals("+3.0%", ppiRows[0].yoyText())
        val trade = ppiRows.first { it.spec.category == BlsCategory.PPI_TRADE_SERVICES }
        assertEquals("WPSFD423", trade.spec.seriesId)
        assertEquals("+1.0%", trade.primaryText())

        // JOLTS
        val joltsPayload = envelope(
            seriesJson(
                "JTS000000000000000JOL",
                listOf(
                    Triple(2026, "M10", "7744"),
                    Triple(2026, "M09", "7372"),
                    Triple(2025, "M10", "8844")
                )
            ),
            seriesJson(
                "JTS000000000000000QUR",
                listOf(
                    Triple(2026, "M10", "2.1"),
                    Triple(2026, "M09", "1.9"),
                    Triple(2025, "M10", "2.3")
                )
            )
        )
        val jolts = (BlsParser.parseResponse(BlsReport.JOLTS, joltsPayload) as BlsResult.Ok).breakdown
        val joltsRows = jolts.rows()
        assertEquals("7.74M", joltsRows[0].primaryText())
        assertEquals("+372K", joltsRows[0].momText())
        assertEquals("-1.10M", joltsRows[0].yoyText())
        val quits = joltsRows.first { it.spec.category == BlsCategory.JOLTS_QUITS_RATE }
        assertEquals("2.1%", quits.primaryText())
        assertEquals("-0.2 pp", quits.yoyText())
    }

    @Test
    fun enforcesYearBounds1900To2200AndNanInfZeroDenominatorGuards() {
        val payload = envelope(
            seriesJson(
                "CUSR0000SA0",
                listOf(
                    Triple(Int.MAX_VALUE, "M12", "500.0"),
                    Triple(Int.MIN_VALUE, "M01", "100.0"),
                    Triple(1899, "M06", "20.0"),
                    Triple(2201, "M06", "900.0"),
                    Triple(1900, "M01", "10.0"),
                    Triple(2200, "M12", "400.0"),
                    Triple(2026, "M11", "NaN"),
                    Triple(2026, "M10", "Infinity"),
                    Triple(2026, "M09", "-Infinity")
                )
            )
        )
        val parsed = (BlsParser.parseResponse(BlsReport.CPI, payload) as BlsResult.Ok).breakdown
        val pts = parsed.series[0].points
        assertEquals(2, pts.size)
        assertEquals(1900, pts[0].year)
        assertEquals(2200, pts[1].year)

        // Zero-denominator, NaN, and Infinity guards in BlsMath.change
        assertNull(BlsMath.change(BlsSeriesKind.INDEX, 0.0, 100.0))
        assertNull(BlsMath.change(BlsSeriesKind.WAGE, 0.0, 35.0))
        assertNull(BlsMath.change(BlsSeriesKind.INDEX, Double.NaN, 100.0))
        assertNull(BlsMath.change(BlsSeriesKind.INDEX, 100.0, Double.POSITIVE_INFINITY))
        assertNull(BlsMath.change(BlsSeriesKind.RATE, Double.NEGATIVE_INFINITY, 4.1))
        assertEquals("—", BlsMath.formatSignedPercent(Double.NaN))
        assertEquals("—", BlsMath.formatSignedThousands(Double.POSITIVE_INFINITY))
        assertEquals("—", BlsMath.formatLevelThousands(Double.NaN))
    }

    @Test
    fun detectsRateLimitsInvalidEnvelopesAndReplayCutoffs() {
        val notProcessed = """
            {
                "status": "REQUEST_NOT_PROCESSED",
                "message": ["Request could not be serviced, as the daily threshold for total number of requests has been reached"]
            }
        """.trimIndent()
        assertEquals(BlsResult.Err(BlsError.RateLimited), BlsParser.parseResponse(BlsReport.CPI, notProcessed))

        val emptyLimit = """
            {
                "status": "REQUEST_SUCCEEDED",
                "message": ["Daily limit exceeded for v1 requests"],
                "Results": {"series": []}
            }
        """.trimIndent()
        assertEquals(BlsResult.Err(BlsError.RateLimited), BlsParser.parseResponse(BlsReport.PPI, emptyLimit))

        val serverMsg = """{"status": "REQUEST_FAILED", "message": ["Invalid Series ID"]}"""
        assertEquals(
            BlsResult.Err(BlsError.Fetch("Invalid Series ID")),
            BlsParser.parseResponse(BlsReport.JOLTS, serverMsg)
        )
        assertEquals(BlsResult.Err(BlsError.Unreadable), BlsParser.parseResponse(BlsReport.CPI, "not json"))

        // Replay lag cutoff check for CPI & JOLTS
        val cpiPayload = envelope(
            seriesJson(
                "CUSR0000SA0",
                listOf(
                    Triple(2026, "M06", "333.0"),
                    Triple(2026, "M05", "332.0"),
                    Triple(2026, "M04", "331.0")
                )
            )
        )
        val cpi = (BlsParser.parseResponse(BlsReport.CPI, cpiPayload) as BlsResult.Ok).breakdown
        assertEquals(2026 to 4, cpi.latestPeriod(CalendarClock.parseIso8601("2026-06-10T12:00:00Z")!!))
        assertEquals(2026 to 5, cpi.latestPeriod(CalendarClock.parseIso8601("2026-06-18T12:00:00Z")!!))
    }

    @Test
    fun blsCacheEntrySupportsNormalAndOneMinutePostReleaseTtlAndBackoff() {
        val now = 1_797_681_600_000L
        val entry = BlsCacheEntry()
        assertTrue(entry.isDue(now, postRelease = false))
        assertTrue(entry.canManualRefresh(now))

        val sample = BlsBreakdown(BlsReport.CPI, emptyList())
        entry.record(BlsResult.Ok(sample), now)
        assertNotNull(entry.data)
        assertNull(entry.error)
        // Normal TTL is 60 min: not due at +2 min
        assertFalse(entry.isDue(now + 120_000L, postRelease = false))
        assertTrue(entry.isDue(now + BlsCacheEntry.NORMAL_TTL_MS, postRelease = false))
        // Post-release TTL is 1 min: due at +60s
        assertFalse(entry.isDue(now + 30_000L, postRelease = true))
        assertTrue(entry.isDue(now + BlsCacheEntry.POST_RELEASE_TTL_MS, postRelease = true))
        // Manual refresh throttled for 10s
        assertFalse(entry.canManualRefresh(now + 5_000L))
        assertTrue(entry.canManualRefresh(now + BlsCacheEntry.MIN_MANUAL_REFRESH_GAP_MS))

        // Post-release window helper checks 45-min window after matching U.S. BLS release
        val cpiEvent = event("us", "CPI YoY", atMs = now - 5 * 60_000L)
        assertTrue(inBlsPostReleaseWindow(listOf(cpiEvent), BlsReport.CPI, now))
        assertFalse(inBlsPostReleaseWindow(listOf(cpiEvent), BlsReport.PPI, now))
        assertFalse(inBlsPostReleaseWindow(listOf(cpiEvent), BlsReport.CPI, now + 50 * 60_000L))

        // Error preserves previously cached breakdown and backs off
        entry.record(BlsResult.Err(BlsError.RateLimited), now + 60_000L)
        assertNotNull(entry.data)
        assertEquals(BlsError.RateLimited, entry.error)
        assertFalse(entry.isDue(now + 60_000L + 10 * 60_000L, postRelease = true))
        assertTrue(entry.isDue(now + 60_000L + BlsCacheEntry.BASE_RATE_LIMIT_BACKOFF_MS, postRelease = true))

        // Disk-seeded BLS cache honors normal 60-min TTL so relaunches never burn daily quota
        val seeded = BlsCacheEntry()
        seeded.seed(sample, fetchedAt = now - 15 * 60_000L)
        assertFalse(seeded.isDue(now, postRelease = false))
        assertTrue(seeded.isDue(now + 46 * 60_000L, postRelease = false))
        assertTrue(seeded.isDue(now, postRelease = true))
    }

    @Test
    fun blsParserSkipsJsonNullsInMessagesAndSeries() {
        val withNullMsg = """{"status": "REQUEST_FAILED", "message": [null, "Invalid Series ID"]}"""
        assertEquals(
            BlsResult.Err(BlsError.Fetch("Invalid Series ID")),
            BlsParser.parseResponse(BlsReport.JOLTS, withNullMsg)
        )
        val withNullSeries = """
            {
                "status": "REQUEST_SUCCEEDED",
                "Results": {
                    "series": [
                        {"seriesID": null, "data": [{"year": "2026", "period": "M10", "value": "100"}]},
                        {"seriesID": "WPSFD423", "data": [
                            {"year": null, "period": "M10", "value": "150.0"},
                            {"year": "2026", "period": "M11", "value": "151.5"}
                        ]}
                    ]
                }
            }
        """.trimIndent()
        val parsed = (BlsParser.parseResponse(BlsReport.PPI, withNullSeries) as BlsResult.Ok).breakdown
        val trade = parsed.series.first { it.spec.seriesId == "WPSFD423" }
        assertEquals(1, trade.points.size)
        assertEquals(MonthPoint(2026, 11, 151.5), trade.points[0])
    }
}
