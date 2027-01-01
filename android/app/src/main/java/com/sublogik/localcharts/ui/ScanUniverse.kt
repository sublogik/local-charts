package com.sublogik.localcharts.ui

import com.sublogik.localcharts.link.LinkView
import com.sublogik.localcharts.link.Phase
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.sync.NamedList

internal enum class PresetKind { YAHOO_US_LARGE, YAHOO_US_SECTORS, BINANCE_USDT, IBKR_DESKTOP }

internal sealed interface ScanTarget {
    data class Watchlist(val id: String?) : ScanTarget
    data class Preset(val kind: PresetKind) : ScanTarget
}

internal enum class DelayKind { REAL_TIME, DELAYED, END_OF_DAY, MIXED }

internal enum class UnsuitableReason {
    NO_NETWORK,
    FEED_RATE_LIMITED,
    DESKTOP_NOT_PAIRED,
    DESKTOP_OFFLINE,
    GATEWAY_CLOSED,
    GATEWAY_SIGNED_OUT,
    NO_SYMBOLS
}

internal sealed interface ScanEligibility {
    data object Ready : ScanEligibility
    data class Refused(val reason: UnsuitableReason) : ScanEligibility
}

/** Snapshot of feed readiness used to gate expanded screening universes honestly. */
internal data class FeedAvailability(
    val networkAvailable: Boolean = true,
    val yahooBlockedMs: Long = 0L,
    val binanceBlockedMs: Long = 0L,
    val link: LinkView = LinkView(phase = Phase.UNPAIRED, paired = false)
) {
    val yahooEligibility: ScanEligibility get() = when {
        !networkAvailable -> ScanEligibility.Refused(UnsuitableReason.NO_NETWORK)
        yahooBlockedMs > 0L -> ScanEligibility.Refused(UnsuitableReason.FEED_RATE_LIMITED)
        else -> ScanEligibility.Ready
    }

    val binanceEligibility: ScanEligibility get() = when {
        !networkAvailable -> ScanEligibility.Refused(UnsuitableReason.NO_NETWORK)
        binanceBlockedMs > 0L -> ScanEligibility.Refused(UnsuitableReason.FEED_RATE_LIMITED)
        else -> ScanEligibility.Ready
    }

    val ibkrEligibility: ScanEligibility get() = when {
        !link.paired || link.phase == Phase.UNPAIRED || link.phase == Phase.REFUSED ->
            ScanEligibility.Refused(UnsuitableReason.DESKTOP_NOT_PAIRED)
        !networkAvailable || link.phase == Phase.NO_NETWORK ->
            ScanEligibility.Refused(UnsuitableReason.NO_NETWORK)
        link.phase != Phase.OPEN ->
            ScanEligibility.Refused(UnsuitableReason.DESKTOP_OFFLINE)
        link.trouble == Say.GATEWAY_CLOSED ->
            ScanEligibility.Refused(UnsuitableReason.GATEWAY_CLOSED)
        link.trouble == Say.GATEWAY_SIGNED_OUT ->
            ScanEligibility.Refused(UnsuitableReason.GATEWAY_SIGNED_OUT)
        else -> ScanEligibility.Ready
    }

    val desktopReady: Boolean get() = ibkrEligibility is ScanEligibility.Ready
}

internal data class ResolvedUniverse(
    val target: ScanTarget,
    val symbols: List<Instrument>,
    val totalAvailable: Int,
    val symbolLimit: Int?,
    val feeds: Set<String>,
    val expectedDelay: DelayKind,
    val eligibility: ScanEligibility,
    val requiresDesktopForIbkr: Boolean,
    val ibkrCount: Int,
    val unsupportedCount: Int
) {
    val truncatedCount: Int get() = (totalAvailable - symbols.size).coerceAtLeast(0)
    val runnableSymbols: List<Instrument> get() = if (eligibility is ScanEligibility.Ready) symbols else emptyList()
}

internal data class ScanDisclosure(
    val universe: ResolvedUniverse,
    val delayKind: DelayKind,
    val maxDelayMinutes: Int,
    val priorSessionCount: Int,
    val liveCount: Int,
    val delayedCount: Int,
    val checkedCount: Int,
    val totalCount: Int,
    val desktopReady: Boolean
)

/** Curated universes and honest feed-suitability gating. Never pretends to scan a full exchange
 * or IBKR symbols without a suitable connected feed. */
internal object ScanCatalog {
    const val MAX_IBKR_SCAN = 40

    val yahooUsLargeCap: List<Instrument> = listOf(
        "AAPL", "MSFT", "NVDA", "AMZN", "GOOGL", "META", "TSLA", "BRK-B", "AVGO", "JPM",
        "LLY", "V", "UNH", "XOM", "MA", "COST", "HD", "PG", "JNJ", "ABBV",
        "NFLX", "BAC", "ORCL", "CRM", "CVX", "KO", "AMD", "PEP", "MRK", "ADBE"
    ).map { Instrument(Instrument.YAHOO, it) }

    val yahooUsSectors: List<Instrument> = listOf(
        "XLK", "XLF", "XLE", "XLV", "XLP", "XLI", "XLU", "XLB", "XLRE", "XLY", "XLC"
    ).map { Instrument(Instrument.YAHOO, it) }

    val binanceUsdtSpot: List<Instrument> = listOf(
        "BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "XRPUSDT", "ADAUSDT", "DOGEUSDT", "AVAXUSDT",
        "LINKUSDT", "DOTUSDT", "LTCUSDT", "TRXUSDT", "ATOMUSDT", "UNIUSDT", "NEARUSDT", "SUIUSDT",
        "APTUSDT", "ARBUSDT", "OPUSDT", "INJUSDT", "FILUSDT", "AAVEUSDT", "RENDERUSDT", "HBARUSDT"
    ).map { Instrument(Instrument.BINANCE, it) }

    fun presetSymbols(kind: PresetKind, ibkrPool: List<Instrument>): List<Instrument> = when (kind) {
        PresetKind.YAHOO_US_LARGE -> yahooUsLargeCap
        PresetKind.YAHOO_US_SECTORS -> yahooUsSectors
        PresetKind.BINANCE_USDT -> binanceUsdtSpot
        PresetKind.IBKR_DESKTOP -> ibkrPool.asSequence()
            .filter { it.linked }
            .distinctBy { it.key }
            .toList()
    }

    fun resolve(
        target: ScanTarget,
        favorites: List<Instrument>,
        lists: List<NamedList>,
        ibkrPool: List<Instrument>,
        availability: FeedAvailability
    ): ResolvedUniverse {
        return when (target) {
            is ScanTarget.Preset -> resolvePreset(target, ibkrPool, availability)
            is ScanTarget.Watchlist -> resolveWatchlist(target, favorites, lists, availability)
        }
    }

    private fun resolvePreset(
        target: ScanTarget.Preset,
        ibkrPool: List<Instrument>,
        availability: FeedAvailability
    ): ResolvedUniverse {
        val all = presetSymbols(target.kind, ibkrPool)
        val limit = if (target.kind == PresetKind.IBKR_DESKTOP) MAX_IBKR_SCAN else null
        val capped = if (limit != null) all.take(limit) else all
        val (feed, delay, feedEligibility) = when (target.kind) {
            PresetKind.YAHOO_US_LARGE, PresetKind.YAHOO_US_SECTORS ->
                Triple(Instrument.YAHOO, DelayKind.DELAYED, availability.yahooEligibility)
            PresetKind.BINANCE_USDT ->
                Triple(Instrument.BINANCE, DelayKind.REAL_TIME, availability.binanceEligibility)
            PresetKind.IBKR_DESKTOP ->
                Triple(Instrument.IBKR, DelayKind.MIXED, availability.ibkrEligibility)
        }
        val eligibility = when {
            feedEligibility is ScanEligibility.Refused -> feedEligibility
            capped.isEmpty() -> ScanEligibility.Refused(UnsuitableReason.NO_SYMBOLS)
            else -> ScanEligibility.Ready
        }
        return ResolvedUniverse(
            target = target,
            symbols = capped,
            totalAvailable = all.size,
            symbolLimit = limit,
            feeds = setOf(feed),
            expectedDelay = delay,
            eligibility = eligibility,
            requiresDesktopForIbkr = target.kind == PresetKind.IBKR_DESKTOP,
            ibkrCount = if (target.kind == PresetKind.IBKR_DESKTOP) capped.size else 0,
            unsupportedCount = 0
        )
    }

    private fun resolveWatchlist(
        target: ScanTarget.Watchlist,
        favorites: List<Instrument>,
        lists: List<NamedList>,
        availability: FeedAvailability
    ): ResolvedUniverse {
        val raw = if (target.id == null) favorites else lists.firstOrNull { it.id == target.id }?.symbols ?: emptyList()
        val unique = raw.distinctBy { it.key }
        val yahooCount = unique.count { it.feed == Instrument.YAHOO && it.direct }
        val binanceCount = unique.count { it.feed == Instrument.BINANCE && it.direct }
        val ibkrCount = unique.count { it.linked }
        val unsupportedCount = unique.count { !it.charted }
        val feeds = buildSet {
            if (yahooCount > 0) add(Instrument.YAHOO)
            if (binanceCount > 0) add(Instrument.BINANCE)
            if (ibkrCount > 0) add(Instrument.IBKR)
        }
        val expectedDelay = when {
            feeds == setOf(Instrument.BINANCE) -> DelayKind.REAL_TIME
            feeds == setOf(Instrument.YAHOO) -> DelayKind.DELAYED
            feeds.isEmpty() -> DelayKind.DELAYED
            else -> DelayKind.MIXED
        }
        val hasDirectYahoo = yahooCount > 0 && availability.yahooEligibility is ScanEligibility.Ready
        val hasDirectBinance = binanceCount > 0 && availability.binanceEligibility is ScanEligibility.Ready
        val hasReadyIbkr = ibkrCount > 0 && availability.desktopReady
        val eligibility = when {
            unique.isEmpty() -> ScanEligibility.Refused(UnsuitableReason.NO_SYMBOLS)
            hasDirectYahoo || hasDirectBinance || hasReadyIbkr -> ScanEligibility.Ready
            !availability.networkAvailable -> ScanEligibility.Refused(UnsuitableReason.NO_NETWORK)
            ibkrCount > 0 && yahooCount == 0 && binanceCount == 0 -> availability.ibkrEligibility
            yahooCount > 0 && availability.yahooEligibility is ScanEligibility.Refused -> availability.yahooEligibility
            binanceCount > 0 && availability.binanceEligibility is ScanEligibility.Refused -> availability.binanceEligibility
            else -> ScanEligibility.Refused(UnsuitableReason.NO_SYMBOLS)
        }
        return ResolvedUniverse(
            target = target,
            symbols = unique,
            totalAvailable = unique.size,
            symbolLimit = null,
            feeds = feeds,
            expectedDelay = expectedDelay,
            eligibility = eligibility,
            requiresDesktopForIbkr = ibkrCount > 0,
            ibkrCount = ibkrCount,
            unsupportedCount = unsupportedCount
        )
    }

    fun disclosure(universe: ResolvedUniverse, scan: WatchScan, availability: FeedAvailability): ScanDisclosure {
        val observedCount = scan.liveCount + scan.delayedCount
        val delay = when {
            observedCount == 0 -> universe.expectedDelay
            scan.priorSessionCount == observedCount && scan.liveCount == 0 -> DelayKind.END_OF_DAY
            scan.liveCount > 0 && scan.delayedCount == 0 && scan.priorSessionCount == 0 -> DelayKind.REAL_TIME
            scan.liveCount == 0 && scan.delayedCount > 0 -> DelayKind.DELAYED
            else -> DelayKind.MIXED
        }
        return ScanDisclosure(
            universe = universe,
            delayKind = delay,
            maxDelayMinutes = scan.maxDelayMinutes,
            priorSessionCount = scan.priorSessionCount,
            liveCount = scan.liveCount,
            delayedCount = scan.delayedCount,
            checkedCount = scan.checked,
            totalCount = if (scan.total > 0) scan.total else universe.symbols.size,
            desktopReady = availability.desktopReady
        )
    }
}
