package com.sublogik.localcharts.calendar

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

class CalendarMergeTest {

    private fun event(
        atMs: Long,
        country: String,
        name: String,
        unit: CalendarUnit = CalendarUnit(),
        actual: Double? = null,
        forecast: Double? = null,
        prior: Double? = null,
        exactTime: Boolean = true,
        importance: Importance = Importance.HIGH,
        sector: Sector? = Sector.JOBS
    ) = EconomicEvent(
        atMs = atMs,
        country = country,
        name = name,
        actual = actual,
        forecast = forecast,
        prior = prior,
        unit = unit,
        digits = 2,
        exactTime = exactTime,
        importance = importance,
        sector = sector
    )

    @Test
    fun dec31JoblessClaimsMatchesOnlyInitialClaimsNotContinuingOrAverage() {
        val json = """
            [
                {
                    "title": "Unemployment Claims",
                    "country": "USD",
                    "date": "2026-12-31T08:30:00-05:00",
                    "impact": "High",
                    "forecast": "188K",
                    "previous": "195K"
                }
            ]
        """.trimIndent()
        val entries = FairEconomyFallback.parse(json)
        assertNotNull(entries)
        assertEquals(1, entries!!.size)
        val atMs = CalendarClock.parseIso8601("2026-12-31T13:30:00Z")!!
        assertEquals(atMs, entries[0].atMs)
        assertEquals("us", entries[0].country)

        val k = CalendarUnit(percent = false, scale = 'K')
        val events = listOf(
            event(atMs, "us", "Initial Jobless Claims", k),
            event(atMs, "us", "Continuing Jobless Claims", k),
            event(atMs, "us", "Initial Jobless Claims 4-Week Average", k)
        )
        val (merged, updated) = FairEconomyFallback.fillMissing(events, entries)
        assertEquals(1, updated)
        assertEquals(188.0, merged[0].forecast!!, 1e-9)
        assertEquals(195.0, merged[0].prior!!, 1e-9)
        assertEquals("188K", merged[0].formatFigure(merged[0].forecast))
        assertEquals("195K", merged[0].formatFigure(merged[0].prior))

        assertNull(merged[1].forecast)
        assertNull(merged[1].prior)
        assertNull(merged[2].forecast)
        assertNull(merged[2].prior)
    }

    @Test
    fun simultaneousCpiVariantsNeverCrossMatch() {
        val json = """
            [
                {"title":"CPI m/m","country":"USD","date":"2026-12-10T08:30:00-05:00","forecast":"0.3%","previous":"0.2%"},
                {"title":"CPI y/y","country":"USD","date":"2026-12-10T08:30:00-05:00","forecast":"2.7%","previous":"2.6%"},
                {"title":"Core CPI m/m","country":"USD","date":"2026-12-10T08:30:00-05:00","forecast":"0.2%","previous":"0.3%"},
                {"title":"Core CPI y/y","country":"USD","date":"2026-12-10T08:30:00-05:00","forecast":"3.3%","previous":"3.2%"}
            ]
        """.trimIndent()
        val entries = FairEconomyFallback.parse(json)!!
        val atMs = CalendarClock.parseIso8601("2026-12-10T13:30:00Z")!!
        val pct = CalendarUnit(percent = true)
        val events = listOf(
            event(atMs, "us", "Inflation Rate MoM", pct),
            event(atMs, "us", "Inflation Rate YoY", pct),
            event(atMs, "us", "Core Inflation Rate MoM", pct),
            event(atMs, "us", "Core Inflation Rate YoY", pct)
        )
        val (merged, updated) = FairEconomyFallback.fillMissing(events, entries)
        assertEquals(4, updated)
        assertEquals(0.3 to 0.2, merged[0].forecast to merged[0].prior)
        assertEquals(2.7 to 2.6, merged[1].forecast to merged[1].prior)
        assertEquals(0.2 to 0.3, merged[2].forecast to merged[2].prior)
        assertEquals(3.3 to 3.2, merged[3].forecast to merged[3].prior)
    }

    @Test
    fun existingBiquoteValuesAreNeverOverwritten() {
        val json = """
            [{"title":"Non-Farm Employment Change","country":"USD","date":"2026-12-04T08:30:00-05:00","forecast":"200K","previous":"180K"}]
        """.trimIndent()
        val entries = FairEconomyFallback.parse(json)!!
        val atMs = CalendarClock.parseIso8601("2026-12-04T13:30:00Z")!!
        val k = CalendarUnit(scale = 'K')
        val nfp = event(atMs, "us", "Non Farm Payrolls", k, forecast = 215.0, prior = null)
        val (merged, updated) = FairEconomyFallback.fillMissing(listOf(nfp), entries)
        assertEquals(1, updated)
        assertEquals(215.0, merged[0].forecast!!, 1e-9)
        assertEquals(180.0, merged[0].prior!!, 1e-9)
    }

    @Test
    fun u6UnemploymentGdpSubcomponentsRateProjectionsAndDuplicatesNeverCrossMatch() {
        val atMs = CalendarClock.parseIso8601("2026-12-04T13:30:00Z")!!
        val pct = CalendarUnit(percent = true)

        // 1. U-6 Unemployment Rate must never inherit headline Unemployment Rate
        val nfpFeed = FairEconomyFallback.parse(
            """[{"title":"Unemployment Rate","country":"USD","date":"2026-12-04T08:30:00-05:00","forecast":"4.1%","previous":"4.2%"}]"""
        )!!
        val (nfpMerged, nfpUpdated) = FairEconomyFallback.fillMissing(
            listOf(
                event(atMs, "us", "Unemployment Rate", pct),
                event(atMs, "us", "U-6 Unemployment Rate", pct)
            ),
            nfpFeed
        )
        assertEquals(1, nfpUpdated)
        assertEquals(4.1 to 4.2, nfpMerged[0].forecast to nfpMerged[0].prior)
        assertNull(nfpMerged[1].forecast)
        assertNull(nfpMerged[1].prior)

        // 2. GDP subcomponents must never inherit headline GDP
        val gdpFeed = FairEconomyFallback.parse(
            """[{"title":"Final GDP q/q","country":"USD","date":"2026-12-04T08:30:00-05:00","forecast":"2.8%","previous":"3.0%"}]"""
        )!!
        val (gdpMerged, gdpUpdated) = FairEconomyFallback.fillMissing(
            listOf(
                event(atMs, "us", "GDP Growth Rate QoQ", pct),
                event(atMs, "us", "GDP Sales QoQ", pct),
                event(atMs, "us", "GDP Private Consumption QoQ", pct),
                event(atMs, "us", "GDP External Demand QoQ", pct)
            ),
            gdpFeed
        )
        assertEquals(1, gdpUpdated)
        assertEquals(2.8 to 3.0, gdpMerged[0].forecast to gdpMerged[0].prior)
        assertNull(gdpMerged[1].forecast)
        assertNull(gdpMerged[2].forecast)
        assertNull(gdpMerged[3].forecast)

        // 3. Plural rate projections never match PolicyRate
        val rateFeed = FairEconomyFallback.parse(
            """[{"title":"Federal Funds Rate","country":"USD","date":"2026-12-04T08:30:00-05:00","forecast":"4.50%","previous":"4.75%"}]"""
        )!!
        val (rateMerged, rateUpdated) = FairEconomyFallback.fillMissing(
            listOf(
                event(atMs, "us", "Fed Interest Rate Decision", pct),
                event(atMs, "us", "Federal Funds Rate Projections", pct)
            ),
            rateFeed
        )
        assertEquals(1, rateUpdated)
        assertEquals(4.5, rateMerged[0].forecast!!, 1e-9)
        assertNull(rateMerged[1].forecast)

        // 4. Biquote-side duplicate collision -> both skipped
        val (collidedMerged, collidedUpdated) = FairEconomyFallback.fillMissing(
            listOf(
                event(atMs, "us", "Advance GDP QoQ", pct),
                event(atMs, "us", "Prelim GDP QoQ", pct)
            ),
            gdpFeed
        )
        assertEquals(0, collidedUpdated)
        assertNull(collidedMerged[0].forecast)
        assertNull(collidedMerged[1].forecast)

        // 5. Fallback-side duplicate collision -> skipped
        val dupFallback = FairEconomyFallback.parse(
            """[
                {"title":"CPI m/m","country":"USD","date":"2026-12-10T13:30:00Z","forecast":"0.3%","previous":"0.2%"},
                {"title":"CPI m/m","country":"USD","date":"2026-12-10T13:30:00Z","forecast":"0.4%","previous":"0.2%"}
            ]"""
        )!!
        val cpiMs = CalendarClock.parseIso8601("2026-12-10T13:30:00Z")!!
        val (dupMerged, dupUpdated) = FairEconomyFallback.fillMissing(
            listOf(event(cpiMs, "us", "CPI MoM", pct)),
            dupFallback
        )
        assertEquals(0, dupUpdated)
        assertNull(dupMerged[0].forecast)
    }

    @Test
    fun unitConversionHandlesScalingAndRejectsIncompatibleUnits() {
        val atMs = CalendarClock.parseIso8601("2026-12-31T13:30:00Z")!!
        val entry = FairEconomyFallback.FallbackEntry(
            atMs = atMs,
            country = "us",
            title = "Unemployment Claims",
            forecast = FairEconomyFallback.parseFigure("188K"),
            prior = FairEconomyFallback.parseFigure("1.64M")
        )

        // Cross-scale M -> K
        val (scaled, u1) = FairEconomyFallback.fillMissing(
            listOf(event(atMs, "us", "Initial Jobless Claims", CalendarUnit(scale = 'K'))),
            listOf(entry)
        )
        assertEquals(1, u1)
        assertEquals(188.0, scaled[0].forecast!!, 1e-9)
        assertTrue(abs(scaled[0].prior!! - 1640.0) < 1e-6)

        // Bare target with no existing figures adopts scale
        val (bare, u2) = FairEconomyFallback.fillMissing(
            listOf(event(atMs, "us", "Initial Jobless Claims", CalendarUnit())),
            listOf(entry)
        )
        assertEquals(1, u2)
        assertEquals('K', bare[0].unit.scale)
        assertEquals(188.0, bare[0].forecast!!, 1e-9)

        // Bare target with actual=199 (already thousands) must NOT get 188_000
        val (alreadyK, u3) = FairEconomyFallback.fillMissing(
            listOf(event(atMs, "us", "Initial Jobless Claims", CalendarUnit(), actual = 199.0)),
            listOf(entry)
        )
        assertEquals(0, u3)
        assertNull(alreadyK[0].forecast)

        // Bare target with raw actual=199_000 rescales 188K -> 188_000
        val (rawCount, u4) = FairEconomyFallback.fillMissing(
            listOf(event(atMs, "us", "Initial Jobless Claims", CalendarUnit(), actual = 199_000.0)),
            listOf(entry)
        )
        assertEquals(1, u4)
        assertEquals(188_000.0, rawCount[0].forecast!!, 1e-9)

        // Percent vs K strictly rejected
        val pctEntry = entry.copy(forecast = FairEconomyFallback.parseFigure("2.5%"), prior = null)
        val (rejectedPct, u5) = FairEconomyFallback.fillMissing(
            listOf(event(atMs, "us", "Initial Jobless Claims", CalendarUnit(scale = 'K'))),
            listOf(pctEntry)
        )
        assertEquals(0, u5)
        assertNull(rejectedPct[0].forecast)

        // Bare non-zero against K target rejected
        val bareEntry = entry.copy(forecast = FairEconomyFallback.parseFigure("188"), prior = null)
        val (rejectedBare, u6) = FairEconomyFallback.fillMissing(
            listOf(event(atMs, "us", "Initial Jobless Claims", CalendarUnit(scale = 'K'))),
            listOf(bareEntry)
        )
        assertEquals(0, u6)
        assertNull(rejectedBare[0].forecast)
    }

    @Test
    fun currencyMappingCoversEzEuAndRejectsInvalidFigures() {
        val json = """
            [
                {"title":"CPI y/y","country":"EUR","date":"2026-12-18T10:00:00Z","forecast":"2.1%","previous":"2.0%"},
                {"title":"Trade Balance","country":"JPY","date":"2026-12-18T10:00:00Z","forecast":"-110B","previous":"-95B"},
                {"title":"Other","country":"All","date":"2026-12-18T10:00:00Z","forecast":"1.0%","previous":""}
            ]
        """.trimIndent()
        val entries = FairEconomyFallback.parse(json)!!
        assertEquals(2, entries.size)
        val atMs = CalendarClock.parseIso8601("2026-12-18T10:00:00Z")!!
        val (merged, updated) = FairEconomyFallback.fillMissing(
            listOf(
                event(atMs, "ez", "CPI YoY", CalendarUnit(percent = true)),
                event(atMs, "jp", "Trade Balance", CalendarUnit(scale = 'B'))
            ),
            entries
        )
        assertEquals(2, updated)
        assertEquals(2.1, merged[0].forecast!!, 1e-9)
        assertEquals(-110.0, merged[1].forecast!!, 1e-9)

        assertNull(FairEconomyFallback.parse("<html>not json</html>"))
        for (bad in listOf("", " ", "-", "—", "N/A", "<0.1%", "0.50|0.40", "25bps", "abc")) {
            assertNull("Expected null for $bad", FairEconomyFallback.parseFigure(bad))
        }
    }

    @Test
    fun expectsFigureAndOneMinutePostReleaseWindowRules() {
        val now = 1_797_681_600_000L

        // Rated numeric release with blank forecast/prior triggers 1-minute polling within 30 min
        val claims = event(now - 60_000L, "us", "Initial Jobless Claims", importance = Importance.HIGH, sector = Sector.JOBS)
        assertTrue(CalendarClock.expectsFigure(claims))
        assertEquals(now + CalendarClock.AWAITING_MS, CalendarClock.nextDueMs(listOf(claims), now))

        // Upcoming in 2 min wakes 30s after scheduled time
        val upcoming = claims.copy(atMs = now + 120_000L)
        assertEquals(now + 150_000L, CalendarClock.nextDueMs(listOf(upcoming), now))

        // Once actual arrives or after 30-minute window -> standard 15 min cadence
        val printed = claims.copy(actual = 199.0)
        assertEquals(now + CalendarClock.FRESH_MS, CalendarClock.nextDueMs(listOf(printed), now))
        val stale = claims.copy(atMs = now - 2 * CalendarClock.AWAITED_FOR_MS)
        assertEquals(now + CalendarClock.FRESH_MS, CalendarClock.nextDueMs(listOf(stale), now))

        // Qualitative titles including plurals must NOT trigger 1-minute polling
        val qualitativeTitles = listOf(
            "FOMC Minutes" to Sector.MONEY,
            "Fed Chair Powell Speaks" to Sector.MONEY,
            "ECB President Lagarde Speech" to Sector.MONEY,
            "Fed Speeches" to Sector.MONEY,
            "FOMC Press Conference" to Sector.MONEY,
            "FOMC Statement" to Sector.MONEY,
            "Fed Beige Book" to Sector.BUSINESS,
            "OPEC Meetings" to Sector.BUSINESS,
            "G7 Meetings" to Sector.GOVERNMENT,
            "G20 Meetings" to Sector.GOVERNMENT,
            "Eurogroup Meetings" to Sector.GOVERNMENT,
            "US Bank Holiday" to Sector.HOLIDAYS,
            "New Year's Day" to Sector.HOLIDAYS
        )
        for ((title, sector) in qualitativeTitles) {
            val ev = event(now - 60_000L, "us", title, importance = Importance.HIGH, sector = sector)
            assertFalse("$title should not expect numeric figure", CalendarClock.expectsFigure(ev))
            assertEquals(
                "$title should use normal 15m cadence",
                now + CalendarClock.FRESH_MS,
                CalendarClock.nextDueMs(listOf(ev), now)
            )
        }
    }

    @Test
    fun biquoteParserHandlesRevisedPriorMultipliersDedupAndPaginationSplit() {
        val raw = """
            [
                {
                    "id": "ev-1",
                    "time": "2026-12-31T13:30:00Z",
                    "countryCode": "US",
                    "name": "Initial Jobless Claims",
                    "importance": "high",
                    "unit": "",
                    "multiplier": "thousands",
                    "digits": 0,
                    "actual": 199,
                    "forecast": null,
                    "previous": 205,
                    "revisedPrevious": 207,
                    "timeMode": "exact",
                    "sector": "jobs"
                },
                {
                    "id": "ev-1",
                    "time": "2026-12-31T13:30:00Z",
                    "countryCode": "US",
                    "name": "Duplicate ID ignored",
                    "importance": "high"
                },
                {
                    "id": "ev-2",
                    "time": "2027-01-01T00:00:00Z",
                    "countryCode": "US",
                    "name": "New Year's Day",
                    "importance": "none",
                    "timeMode": "date",
                    "sector": "holidays"
                }
            ]
        """.trimIndent()
        val parsed = BiquoteCalendar.parseEventsJson(raw)!!
        assertEquals(2, parsed.size)
        assertEquals("us", parsed[0].country)
        assertEquals(207.0, parsed[0].prior!!, 1e-9)
        assertEquals('K', parsed[0].unit.scale)
        assertEquals("199K", parsed[0].formatFigure(parsed[0].actual))
        assertEquals("—", parsed[0].formatFigure(parsed[0].forecast))
        assertTrue(parsed[0].exactTime)
        assertEquals(Importance.HIGH, parsed[0].importance)
        assertEquals(Sector.JOBS, parsed[0].sector)

        assertFalse(parsed[1].exactTime)
        assertEquals(Importance.NONE, parsed[1].importance)
        assertEquals(Sector.HOLIDAYS, parsed[1].sector)
    }

    @Test
    fun filterPersistenceAndLocalDayGroupingWorkAcrossTimeZones() {
        val original = CalendarFilter(
            impacts = setOf(Importance.HIGH, Importance.MEDIUM),
            reports = setOf(ReportFamily.CPI, ReportFamily.PAYROLLS),
            topEconomies = false,
            countries = setOf("us", "eu"),
            sectors = setOf(Sector.PRICES, Sector.JOBS)
        )
        val roundTripped = CalendarFilter.fromJson(original.toJson())
        assertEquals(original, roundTripped)

        // Corrupt JSON falls back cleanly to United States default
        assertEquals(CalendarFilter.unitedStates(), CalendarFilter.fromJson("{not json"))
        assertEquals(CalendarFilter.unitedStates(), CalendarFilter.fromJson(null))

        // US Highlights preset
        val highlights = CalendarFilter.usHighlights()
        assertTrue(highlights.isUsHighlights())
        val cpiUs = event(CalendarClock.parseIso8601("2026-12-10T13:30:00Z")!!, "us", "CPI YoY", sector = Sector.PRICES)
        val cpiEu = event(CalendarClock.parseIso8601("2026-12-10T13:30:00Z")!!, "eu", "CPI YoY", sector = Sector.PRICES)
        val housingUs = event(CalendarClock.parseIso8601("2026-12-10T15:00:00Z")!!, "us", "Housing Starts", sector = Sector.HOUSING)
        assertTrue(highlights.matches(cpiUs))
        assertFalse(highlights.matches(cpiEu))
        assertFalse(highlights.matches(housingUs))

        // Local day grouping: UTC+9 pushes 2026-12-10T18:00:00Z to Dec 11, while date-only stays Dec 10
        val lateUtc = event(CalendarClock.parseIso8601("2026-12-10T18:00:00Z")!!, "us", "Late Release", exactTime = true)
        val dateOnly = event(CalendarClock.parseIso8601("2026-12-10T00:00:00Z")!!, "us", "Holiday", exactTime = false)
        val dec10Day = Math.floorDiv(CalendarClock.parseIso8601("2026-12-10T00:00:00Z")!!, CalendarClock.DAY_MS)
        val monday = CalendarClock.mondayOf(dec10Day)
        val groups = CalendarClock.groupByLocalDay(
            listOf(lateUtc, dateOnly),
            monday,
            CalendarFilter.unitedStates()
        ) { 9L * 3600L }
        assertEquals(2, groups.size)
        assertEquals(dec10Day, groups[0].epochDay)
        assertEquals("Holiday", groups[0].events[0].name)
        assertEquals(dec10Day + 1L, groups[1].epochDay)
        assertEquals("Late Release", groups[1].events[0].name)
    }

    @Test
    fun weekCachePreservesLastKnownEventsOnFetchFailure() {
        val now = 1_797_681_600_000L
        val cache = WeekCacheEntry()
        assertFalse(cache.answered)
        assertTrue(cache.isDue(now))
        val ev = event(now - 7_200_000L, "us", "CPI YoY", actual = 2.7, forecast = 2.6)
        cache.take(CalendarFetchResult.Ok(listOf(ev)), now)
        assertTrue(cache.answered)
        assertEquals(1, cache.events.size)
        assertNull(cache.error)

        cache.take(CalendarFetchResult.Err(CalendarError.Unreadable), now + 1000L)
        assertEquals(1, cache.events.size)
        assertEquals(CalendarError.Unreadable, cache.error)
        assertEquals(now + 1000L + CalendarClock.RETRY_MS, cache.dueMs)
    }

    @Test
    fun jsonNullFieldsAreSkippedAndDiskSeededWeekHonorsTtl() {
        val biquoteNulls = """
            [
                {"id": null, "time": "2026-12-31T13:30:00Z", "countryCode": "US", "name": "Valid"},
                {"id": "ok-1", "time": "2026-12-31T13:30:00Z", "countryCode": "US", "name": null},
                {"id": "ok-2", "time": "2026-12-31T13:30:00Z", "countryCode": "US", "name": "Real Event", "importance": "high"}
            ]
        """.trimIndent()
        val parsed = BiquoteCalendar.parseEventsJson(biquoteNulls)!!
        assertEquals(1, parsed.size)
        assertEquals("Real Event", parsed[0].name)

        val feNulls = """
            [
                {"title": null, "country": "USD", "date": "2026-12-31T08:30:00-05:00", "forecast": "188K"},
                {"title": "Unemployment Claims", "country": "USD", "date": "2026-12-31T08:30:00-05:00", "forecast": null, "previous": "195K"}
            ]
        """.trimIndent()
        val feEntries = FairEconomyFallback.parse(feNulls)!!
        assertEquals(1, feEntries.size)
        assertNull(feEntries[0].forecast)
        assertEquals(195.0, feEntries[0].prior!!.value, 1e-9)

        // Disk-seeded week entry within FRESH_MS must NOT be due for network fetch
        val now = 1_797_681_600_000L
        val seeded = WeekCacheEntry()
        val settledEvent = event(now - 7_200_000L, "us", "CPI YoY", actual = 2.7)
        seeded.seed(listOf(settledEvent), savedAtMs = now - 5 * 60_000L)
        assertFalse(seeded.isDue(now))
        assertTrue(seeded.isDue(now + CalendarClock.FRESH_MS))
    }
}
