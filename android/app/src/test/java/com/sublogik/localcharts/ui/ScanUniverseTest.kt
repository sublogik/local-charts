package com.sublogik.localcharts.ui

import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.link.LinkView
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.link.Phase
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.model.TradingDay
import com.sublogik.localcharts.sync.NamedList
import org.junit.Assert.*
import org.junit.Test

class ScanUniverseTest {
    private val open = TradingDay.DAY * 1000
    private fun bar(time: Long, price: Double) = Candle(time, price, price, price, price, null)

    private fun quote(
        series: Series,
        status: QuoteState.Status,
        note: Note? = null,
        asOf: Long = open + 350
    ): QuoteState {
        val bars = listOf(bar(open - 300, 100.0), bar(open, 101.0), bar(open + 300, 105.0))
        return QuoteState(series, History(series, bars, asOf, dayStart = open), status, note = note)
    }

    private fun connectedPc(trouble: Say? = null) = LinkView(
        phase = Phase.OPEN, paired = true, trouble = trouble
    )

    @Test fun refusesUnsuitableFeedsAndNeverPretendsToScanIbkrWithoutDesktop() {
        val ibkrPool = listOf(Instrument(Instrument.IBKR, "AAPL"), Instrument(Instrument.IBKR, "MSFT"))

        // Offline refuses every expanded preset.
        val offline = FeedAvailability(networkAvailable = false, link = connectedPc())
        for (kind in PresetKind.entries) {
            val resolved = ScanCatalog.resolve(ScanTarget.Preset(kind), emptyList(), emptyList(), ibkrPool, offline)
            assertEquals(ScanEligibility.Refused(UnsuitableReason.NO_NETWORK), resolved.eligibility)
            assertTrue(resolved.runnableSymbols.isEmpty())
        }

        // Rate-limited Yahoo refuses Yahoo presets without blocking Binance.
        val yahooLimited = FeedAvailability(networkAvailable = true, yahooBlockedMs = 60_000L)
        assertEquals(
            ScanEligibility.Refused(UnsuitableReason.FEED_RATE_LIMITED),
            ScanCatalog.resolve(ScanTarget.Preset(PresetKind.YAHOO_US_LARGE), emptyList(), emptyList(), ibkrPool, yahooLimited).eligibility
        )
        assertEquals(
            ScanEligibility.Ready,
            ScanCatalog.resolve(ScanTarget.Preset(PresetKind.BINANCE_USDT), emptyList(), emptyList(), ibkrPool, yahooLimited).eligibility
        )

        // Rate-limited Binance refuses Binance preset without blocking Yahoo.
        val binanceLimited = FeedAvailability(networkAvailable = true, binanceBlockedMs = 30_000L)
        assertEquals(
            ScanEligibility.Refused(UnsuitableReason.FEED_RATE_LIMITED),
            ScanCatalog.resolve(ScanTarget.Preset(PresetKind.BINANCE_USDT), emptyList(), emptyList(), ibkrPool, binanceLimited).eligibility
        )
        assertEquals(
            ScanEligibility.Ready,
            ScanCatalog.resolve(ScanTarget.Preset(PresetKind.YAHOO_US_SECTORS), emptyList(), emptyList(), ibkrPool, binanceLimited).eligibility
        )

        // IBKR desktop preset refuses when unpaired, offline, gateway closed, gateway signed out, or empty pool.
        val ibkrCases = listOf(
            FeedAvailability(link = LinkView(Phase.UNPAIRED, paired = false)) to UnsuitableReason.DESKTOP_NOT_PAIRED,
            FeedAvailability(link = LinkView(Phase.REFUSED, paired = true)) to UnsuitableReason.DESKTOP_NOT_PAIRED,
            FeedAvailability(link = LinkView(Phase.WAITING, paired = true, trouble = Say.PC_OFFLINE)) to UnsuitableReason.DESKTOP_OFFLINE,
            FeedAvailability(link = connectedPc(Say.GATEWAY_CLOSED)) to UnsuitableReason.GATEWAY_CLOSED,
            FeedAvailability(link = connectedPc(Say.GATEWAY_SIGNED_OUT)) to UnsuitableReason.GATEWAY_SIGNED_OUT
        )
        for ((avail, expectedReason) in ibkrCases) {
            val resolved = ScanCatalog.resolve(ScanTarget.Preset(PresetKind.IBKR_DESKTOP), emptyList(), emptyList(), ibkrPool, avail)
            assertEquals(ScanEligibility.Refused(expectedReason), resolved.eligibility)
            assertTrue(resolved.requiresDesktopForIbkr)
            assertTrue(resolved.runnableSymbols.isEmpty())
        }

        val readyPc = FeedAvailability(link = connectedPc())
        val emptyIbkr = ScanCatalog.resolve(ScanTarget.Preset(PresetKind.IBKR_DESKTOP), emptyList(), emptyList(), emptyList(), readyPc)
        assertEquals(ScanEligibility.Refused(UnsuitableReason.NO_SYMBOLS), emptyIbkr.eligibility)

        val validIbkr = ScanCatalog.resolve(ScanTarget.Preset(PresetKind.IBKR_DESKTOP), emptyList(), emptyList(), ibkrPool, readyPc)
        assertEquals(ScanEligibility.Ready, validIbkr.eligibility)
        assertEquals(2, validIbkr.runnableSymbols.size)
        assertTrue(validIbkr.requiresDesktopForIbkr)
    }

    @Test fun watchlistGatingDisclosesIbkrDesktopRequirementAndAllowsMixedDirectSymbols() {
        val ibkrOnly = listOf(Instrument(Instrument.IBKR, "SPY"), Instrument(Instrument.IBKR, "QQQ"))
        val mixed = listOf(Instrument(Instrument.YAHOO, "AAPL"), Instrument(Instrument.IBKR, "SPY"))
        val unpaired = FeedAvailability(networkAvailable = true, link = LinkView(Phase.UNPAIRED, paired = false))

        // IBKR-only watchlist refuses honestly when PC is unpaired.
        val refusedList = ScanCatalog.resolve(ScanTarget.Watchlist(null), ibkrOnly, emptyList(), emptyList(), unpaired)
        assertEquals(ScanEligibility.Refused(UnsuitableReason.DESKTOP_NOT_PAIRED), refusedList.eligibility)
        assertTrue(refusedList.requiresDesktopForIbkr)
        assertEquals(2, refusedList.ibkrCount)

        // Mixed watchlist stays runnable for its direct Yahoo symbols while disclosing IBKR desktop requirement.
        val synced = listOf(NamedList("list-1", "Desk", mixed, emptyMap()))
        val mixedResolved = ScanCatalog.resolve(ScanTarget.Watchlist("list-1"), emptyList(), synced, emptyList(), unpaired)
        assertEquals(ScanEligibility.Ready, mixedResolved.eligibility)
        assertTrue(mixedResolved.requiresDesktopForIbkr)
        assertEquals(1, mixedResolved.ibkrCount)
        assertEquals(DelayKind.MIXED, mixedResolved.expectedDelay)
    }

    @Test fun presetCoverageReportsExactCountsAndCapsIbkrUniverse() {
        val online = FeedAvailability(networkAvailable = true, link = connectedPc())
        val usLarge = ScanCatalog.resolve(ScanTarget.Preset(PresetKind.YAHOO_US_LARGE), emptyList(), emptyList(), emptyList(), online)
        assertEquals(30, usLarge.symbols.size)
        assertEquals(DelayKind.DELAYED, usLarge.expectedDelay)
        assertFalse(usLarge.requiresDesktopForIbkr)

        val sectors = ScanCatalog.resolve(ScanTarget.Preset(PresetKind.YAHOO_US_SECTORS), emptyList(), emptyList(), emptyList(), online)
        assertEquals(11, sectors.symbols.size)
        assertEquals(DelayKind.DELAYED, sectors.expectedDelay)

        val crypto = ScanCatalog.resolve(ScanTarget.Preset(PresetKind.BINANCE_USDT), emptyList(), emptyList(), emptyList(), online)
        assertEquals(24, crypto.symbols.size)
        assertEquals(DelayKind.REAL_TIME, crypto.expectedDelay)

        // 55 IBKR symbols are capped cleanly at MAX_IBKR_SCAN (40) with honest truncation metadata.
        val bigPool = (1..55).map { Instrument(Instrument.IBKR, "SYM$it") }
        val ibkr = ScanCatalog.resolve(ScanTarget.Preset(PresetKind.IBKR_DESKTOP), emptyList(), emptyList(), bigPool, online)
        assertEquals(ScanCatalog.MAX_IBKR_SCAN, ibkr.symbols.size)
        assertEquals(55, ibkr.totalAvailable)
        assertEquals(15, ibkr.truncatedCount)
        assertEquals(ScanCatalog.MAX_IBKR_SCAN, ibkr.symbolLimit)
    }

    @Test fun disclosureReflectsObservedRealTimeDelayedMinutesAndEndOfDayQuotes() {
        val avail = FeedAvailability(networkAvailable = true, link = connectedPc())
        val scan = WatchScan()

        // Binance live streaming -> REAL_TIME.
        val btc = Instrument(Instrument.BINANCE, "BTCUSDT")
        val cryptoUniverse = ScanCatalog.resolve(ScanTarget.Watchlist(null), listOf(btc), emptyList(), emptyList(), avail)
        scan.run(listOf(btc), ScanFilter())
        assertTrue(scan.accept(quote(btc.intraday(), QuoteState.Status.STREAMING)))
        val liveDisclosure = ScanCatalog.disclosure(cryptoUniverse, scan, avail)
        assertEquals(DelayKind.REAL_TIME, liveDisclosure.delayKind)
        assertEquals(1, liveDisclosure.liveCount)
        assertEquals(0, liveDisclosure.delayedCount)

        // IBKR delayed 15 min -> DELAYED with maxDelayMinutes = 15.
        val ibkr = Instrument(Instrument.IBKR, "AAPL")
        val ibkrUniverse = ScanCatalog.resolve(ScanTarget.Preset(PresetKind.IBKR_DESKTOP), emptyList(), emptyList(), listOf(ibkr), avail)
        scan.run(listOf(ibkr), ScanFilter())
        assertTrue(scan.accept(quote(ibkr.intraday(), QuoteState.Status.LATE, Note(Say.DELAYED, minutes = 15))))
        val delayedDisclosure = ScanCatalog.disclosure(ibkrUniverse, scan, avail)
        assertEquals(DelayKind.DELAYED, delayedDisclosure.delayKind)
        assertEquals(15, delayedDisclosure.maxDelayMinutes)

        // Closed market / prior session only -> END_OF_DAY.
        val yahoo = Instrument(Instrument.YAHOO, "MSFT")
        val yahooUniverse = ScanCatalog.resolve(ScanTarget.Watchlist(null), listOf(yahoo), emptyList(), emptyList(), avail)
        scan.run(listOf(yahoo), ScanFilter())
        assertTrue(scan.accept(quote(yahoo.intraday(), QuoteState.Status.DELAYED, asOf = open + 2 * TradingDay.DAY)))
        val eodDisclosure = ScanCatalog.disclosure(yahooUniverse, scan, avail)
        assertEquals(DelayKind.END_OF_DAY, eodDisclosure.delayKind)
        assertEquals(1, eodDisclosure.priorSessionCount)

        // Mixed Binance streaming + Yahoo delayed -> MIXED.
        val mixedItems = listOf(btc, yahoo)
        val mixedUniverse = ScanCatalog.resolve(ScanTarget.Watchlist(null), mixedItems, emptyList(), emptyList(), avail)
        scan.run(mixedItems, ScanFilter())
        assertTrue(scan.accept(quote(btc.intraday(), QuoteState.Status.STREAMING)))
        assertTrue(scan.accept(quote(yahoo.intraday(), QuoteState.Status.DELAYED)))
        val mixedDisclosure = ScanCatalog.disclosure(mixedUniverse, scan, avail)
        assertEquals(DelayKind.MIXED, mixedDisclosure.delayKind)
        assertEquals(1, mixedDisclosure.liveCount)
        assertEquals(1, mixedDisclosure.delayedCount)

        scan.clear()
        assertEquals(0, scan.liveCount)
        assertEquals(0, scan.delayedCount)
        assertEquals(0, scan.maxDelayMinutes)
        assertEquals(0, scan.priorSessionCount)
    }
}
