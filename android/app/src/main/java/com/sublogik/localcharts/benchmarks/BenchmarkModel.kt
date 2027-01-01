package com.sublogik.localcharts.benchmarks

import com.sublogik.localcharts.R
import com.sublogik.localcharts.model.Instrument
import java.util.Locale
import kotlin.math.abs
import kotlin.math.pow

/**
 * Pure domain model for Industry Benchmarks, Spot Prices, and Dedicated Commodities.
 *
 * Organized around the 8 live-verified industries (`Industry -> Category -> BenchmarkSeries`),
 * multi-horizon evolution (`7D..10Y | All`), per-item/category/industry hide/show preferences,
 * optional local Android-Keystore-encrypted BYO-key gating, and the separate Commodities universe
 * (never mixed with Stocks or Equities).
 */
internal enum class Industry(
    val key: String,
    val titleRes: Int,
    val shortTitleRes: Int
) {
    SEMICONDUCTORS("semiconductors", R.string.bench_ind_semiconductors, R.string.bench_ind_semiconductors_short),
    ENERGY("energy", R.string.bench_ind_energy, R.string.bench_ind_energy_short),
    METALS("metals", R.string.bench_ind_metals, R.string.bench_ind_metals_short),
    SHIPPING("shipping", R.string.bench_ind_shipping, R.string.bench_ind_shipping_short),
    FOOD("food", R.string.bench_ind_food, R.string.bench_ind_food_short),
    AGRICULTURE("agriculture", R.string.bench_ind_agriculture, R.string.bench_ind_agriculture_short),
    MACRO("macro", R.string.bench_ind_macro, R.string.bench_ind_macro_short),
    CRYPTO("crypto", R.string.bench_ind_crypto, R.string.bench_ind_crypto_short);

    companion object {
        fun fromKey(key: String): Industry? = entries.firstOrNull { it.key == key }
    }
}

/** Commodity sub-groups for the dedicated Commodities view & Screener Commodities tab. */
internal enum class CommodityGroup(val key: String, val titleRes: Int) {
    ENERGY("energy", R.string.bench_cg_energy),
    PRECIOUS("precious", R.string.bench_cg_precious),
    INDUSTRIAL("industrial", R.string.bench_cg_industrial),
    GRAINS("grains", R.string.bench_cg_grains),
    SOFTS("softs", R.string.bench_cg_softs),
    LIVESTOCK("livestock", R.string.bench_cg_livestock),
    DAIRY("dairy", R.string.bench_cg_dairy),
    FORESTRY("forestry", R.string.bench_cg_forestry),
    SPREADS("spreads", R.string.bench_cg_spreads);

    companion object {
        fun fromKey(key: String): CommodityGroup? = entries.firstOrNull { it.key == key }
    }
}

/** Update cadence of a benchmark series. Governs cache TTL, cadence badge, and valid horizons. */
internal enum class Cadence(val labelRes: Int, val cacheTtlMs: Long) {
    LIVE(R.string.bench_cadence_live, 10L * 60L * 1_000L),
    DAILY(R.string.bench_cadence_daily, 30L * 60L * 1_000L),
    WEEKLY(R.string.bench_cadence_weekly, 6L * 60L * 60L * 1_000L),
    MONTHLY(R.string.bench_cadence_monthly, 24L * 60L * 60L * 1_000L);

    /** Monthly series cannot compute a 7-day evolution and must render `—`. */
    fun supportsHorizon(horizon: Horizon): Boolean = !(this == MONTHLY && horizon == Horizon.D7)
}

/** Multi-horizon comparison windows (`7D` through `10Y` + `All`). */
internal enum class Horizon(val key: String, val label: String, val days: Long?) {
    D7("d7", "7D", 7L),
    M1("m1", "1M", 30L),
    M3("m3", "3M", 91L),
    M6("m6", "6M", 182L),
    Y1("y1", "1Y", 365L),
    Y3("y3", "3Y", 365L * 3L + 1L),
    Y5("y5", "5Y", 365L * 5L + 1L),
    Y7("y7", "7Y", 365L * 7L + 2L),
    Y10("y10", "10Y", 365L * 10L + 2L),
    ALL("all", "All", null);

    companion object {
        val GRAPH: List<Horizon> = listOf(M1, M3, M6, Y1, Y3, Y5, Y7, Y10, ALL)
        val COMPACT_GRAPH: List<Horizon> = listOf(M1, M6, Y1, Y5, Y10, ALL)
        fun fromKey(key: String): Horizon? = entries.firstOrNull { it.key == key }
    }
}

/** 3-mode view switcher for the Benchmarks panel. */
internal enum class ViewMode(val labelRes: Int) {
    TABLE(R.string.bench_mode_table),
    SPLIT(R.string.bench_mode_split),
    GRAPH(R.string.bench_mode_graph)
}

/** Top-level section tab inside Benchmarks: full 8-industry Benchmarks vs dedicated Commodities. */
internal enum class SectionTab(val labelRes: Int) {
    BENCHMARKS(R.string.bench_title),
    COMMODITIES(R.string.bench_commodities)
}

/** Optional Tier B providers whose keys are stored strictly locally in Android Keystore. */
internal enum class OptionalProvider(
    val key: String,
    val displayName: String,
    val host: String,
    val descriptionRes: Int
) {
    MEMORY_INDEX("memory_index", "MemoryIndex.io", "memoryindex.io", R.string.bench_provider_memory_desc),
    FRED("fred", "FRED API", "api.stlouisfed.org", R.string.bench_provider_fred_desc),
    EIA("eia", "EIA API v2", "api.eia.gov", R.string.bench_provider_eia_desc),
    ORNN("ornn", "Ornn OCPI", "api.ornnai.com", R.string.bench_provider_ornn_desc);

    companion object {
        fun fromKey(key: String): OptionalProvider? = entries.firstOrNull { it.key == key }
    }
}

internal sealed interface AccessTier {
    data object Keyless : AccessTier
    data class OptionalKey(val provider: OptionalProvider) : AccessTier
}

internal enum class DefiLlamaKind { STABLECOIN_TOTAL, DEFI_TVL }

/** Supported formula spreads computed from live Yahoo commodity legs. */
internal enum class FormulaKind(val legs: List<String>) {
    /** `(2 * RB=F * 42 + HO=F * 42 - 3 * CL=F) / 3` */
    CRACK_321(listOf("RB=F", "HO=F", "CL=F")),
    /** `CL=F - BZ=F` */
    WTI_BRENT(listOf("CL=F", "BZ=F")),
    /** `GC=F / SI=F` */
    GOLD_SILVER(listOf("GC=F", "SI=F")),
    /** `(HG=F / GC=F) * 1000` */
    COPPER_GOLD(listOf("HG=F", "GC=F")),
    /** `(ZM=F * 0.022 + ZL=F * 0.11) - (ZS=F / 100.0)` */
    SOYBEAN_CRUSH(listOf("ZM=F", "ZL=F", "ZS=F"))
}

/** Live data source specification for a benchmark series. */
internal sealed interface SourceSpec {
    data class Yahoo(val symbol: String) : SourceSpec
    data class YahooFormula(val formula: FormulaKind) : SourceSpec
    data class Bls(val seriesId: String) : SourceSpec
    data class BankOfCanada(val seriesId: String) : SourceSpec
    data class UsdaLmr(val reportId: Int, val field: String) : SourceSpec
    data class FaoFood(val column: String) : SourceSpec
    data class UsTreasury(val field: String) : SourceSpec
    data class DefiLlama(val kind: DefiLlamaKind) : SourceSpec
    data object AlternativeMeFng : SourceSpec
    data class UnitedCompute(val gpu: String) : SourceSpec
    data class MemoryIndex(val contract: String) : SourceSpec
    data class FredApi(val seriesId: String) : SourceSpec
    data class EiaV2(val route: String, val seriesId: String) : SourceSpec
    data class OrnnOcpi(val gpu: String) : SourceSpec

    val accessTier: AccessTier
        get() = when (this) {
            is MemoryIndex -> AccessTier.OptionalKey(OptionalProvider.MEMORY_INDEX)
            is FredApi -> AccessTier.OptionalKey(OptionalProvider.FRED)
            is EiaV2 -> AccessTier.OptionalKey(OptionalProvider.EIA)
            is OrnnOcpi -> AccessTier.OptionalKey(OptionalProvider.ORNN)
            else -> AccessTier.Keyless
        }

    val optionalProvider: OptionalProvider?
        get() = (accessTier as? AccessTier.OptionalKey)?.provider

    val sourceName: String
        get() = when (this) {
            is Yahoo, is YahooFormula -> "Yahoo Finance"
            is Bls -> "U.S. BLS"
            is BankOfCanada -> "Bank of Canada"
            is UsdaLmr -> "USDA AMS"
            is FaoFood -> "FAO"
            is UsTreasury -> "U.S. Treasury"
            is DefiLlama -> "DeFiLlama"
            AlternativeMeFng -> "Alternative.me"
            is UnitedCompute -> "United Compute"
            is MemoryIndex -> "MemoryIndex.io"
            is FredApi -> "FRED"
            is EiaV2 -> "U.S. EIA"
            is OrnnOcpi -> "Ornn OCPI"
        }
}

/** Static catalog descriptor for a single benchmark or commodity series. */
internal data class BenchmarkSeries(
    val id: String,
    val name: String,
    val shortCode: String,
    val industry: Industry,
    val category: String,
    val commodityGroup: CommodityGroup?,
    val unit: String,
    val decimals: Int,
    val cadence: Cadence,
    val source: SourceSpec,
    val chartSymbol: String?,
    val whyWatched: String
) {
    val isCommodity: Boolean get() = commodityGroup != null

    /** Direct chartable Yahoo instrument on Android (null for formulas and non-Yahoo series). */
    val directChartInstrument: Instrument?
        get() = if (source is SourceSpec.YahooFormula) null
            else chartSymbol?.let { Instrument.typed(it, Instrument.YAHOO) }

    /** Suffix shown next to [formatValue] without duplicating `%` or `bps` already embedded in the value. */
    fun displayUnitSuffix(): String = when (unit) {
        "%", "bps" -> ""
        else -> unit
    }

    /**
     * Formats a finite numeric value cleanly with unit-aware precision (zero NaN/Inf).
     * Places any negative sign before currency symbols (`-$3.83`, never `$-3.83`) and normalizes
     * signed zero (`-0.00` -> `$0.00`).
     */
    fun formatValue(value: Double): String {
        if (!value.isFinite()) return "—"
        val d = decimals.coerceAtLeast(0)
        val threshold = 0.5 * 10.0.pow(-d)
        val clean = if (abs(value) < threshold) 0.0 else value
        val neg = clean < 0.0
        val mag = abs(clean)
        val sign = if (neg) "-" else ""
        val num = when {
            mag >= 1_000_000_000_000.0 -> String.format(Locale.US, "%.2fT", mag / 1_000_000_000_000.0)
            mag >= 1_000_000_000.0 -> String.format(Locale.US, "%.2fB", mag / 1_000_000_000.0)
            mag >= 1_000_000.0 -> String.format(Locale.US, "%.2fM", mag / 1_000_000.0)
            else -> String.format(Locale.US, "%.${d}f", mag)
        }
        return when (unit) {
            "$", "$/bbl", "$/MMBtu", "$/oz", "$/lb", "$/ton", "$/gal", "$/bu", "$/cwt",
            "$/kWh", "$/GPU-hr", "$/unit", "$/1k bf", "$/doz", "$/MT" -> "$sign$$num"
            "%" -> "$sign$num%"
            "bps" -> "$sign$num bps"
            "¢/bu", "¢/lb" -> "$sign$num¢"
            else -> "$sign$num"
        }
    }
}

/** One historical observation at UTC Gregorian day number (`BenchmarkMath.daysFromCivil`). */
internal data class DataPoint(val day: Long, val value: Double)

/** Chronologically sorted, deduplicated, strictly finite time series. */
internal data class SeriesHistory(
    val points: List<DataPoint>,
    val updatedDay: Long?,
    val fetchedAtMs: Long
) {
    fun latest(): DataPoint? = points.lastOrNull()
    fun earliest(): DataPoint? = points.firstOrNull()
    fun isEmpty(): Boolean = points.isEmpty()

    companion object {
        fun fromUnsorted(raw: Iterable<DataPoint>, fetchedAtMs: Long): SeriesHistory {
            val byDay = sortedMapOf<Long, Double>()
            for (pt in raw) {
                if (pt.value.isFinite()) byDay[pt.day] = pt.value
            }
            val pts = byDay.entries.map { DataPoint(it.key, it.value) }
            return SeriesHistory(pts, pts.lastOrNull()?.day, fetchedAtMs)
        }
    }
}

/** Computed percentage changes for all 10 horizons (`7D | 1M | 3M | 6M | 1Y | 3Y | 5Y | 7Y | 10Y | All`). */
internal data class Evolution(val values: List<Double?>) {
    init {
        require(values.size == Horizon.entries.size)
    }

    fun get(horizon: Horizon): Double? = values[horizon.ordinal]

    companion object {
        val EMPTY = Evolution(List(Horizon.entries.size) { null })
    }
}

/** Sortable column in the Benchmarks / Commodities table. */
internal sealed interface SortColumn {
    data object Name : SortColumn
    data object Last : SortColumn
    data class HorizonCol(val horizon: Horizon) : SortColumn
    data object Updated : SortColumn
}

/** Live fetch state of one series. */
internal sealed interface RowState {
    data object Idle : RowState
    data object Loading : RowState
    data object Ready : RowState
    data class KeyRequired(val provider: OptionalProvider) : RowState
    data class Error(val message: String) : RowState
}

/** Snapshot of one series ready for rendering. */
internal data class SeriesRow(
    val series: BenchmarkSeries,
    val state: RowState,
    val latest: Double?,
    val updatedDay: Long?,
    val evolution: Evolution,
    val sparkline: List<Double>,
    val fromCache: Boolean = false
) {
    companion object {
        fun empty(series: BenchmarkSeries, state: RowState): SeriesRow =
            SeriesRow(series, state, null, null, Evolution.EMPTY, emptyList(), false)

        fun fromHistory(
            series: BenchmarkSeries,
            history: SeriesHistory,
            state: RowState,
            fromCache: Boolean
        ): SeriesRow = SeriesRow(
            series = series,
            state = state,
            latest = history.latest()?.value,
            updatedDay = history.updatedDay ?: history.latest()?.day,
            evolution = BenchmarkMath.computeEvolution(history, series.cadence),
            sparkline = BenchmarkMath.sparklinePoints(history, 42),
            fromCache = fromCache
        )
    }
}

/** Configured state of each optional Tier B local API key. */
internal data class KeyStatus(
    val memoryIndex: Boolean = false,
    val fred: Boolean = false,
    val eia: Boolean = false,
    val ornn: Boolean = false
) {
    fun isConfigured(provider: OptionalProvider): Boolean = when (provider) {
        OptionalProvider.MEMORY_INDEX -> memoryIndex
        OptionalProvider.FRED -> fred
        OptionalProvider.EIA -> eia
        OptionalProvider.ORNN -> ornn
    }

    val configuredCount: Int
        get() = OptionalProvider.entries.count(::isConfigured)
}

/** Immutable snapshot rendered by `BenchmarksScreen` and Screener Commodities tab. */
internal data class BenchmarksSnapshot(
    val rows: List<SeriesRow>,
    val histories: Map<String, SeriesHistory>,
    val prefs: BenchmarkPrefs,
    val keys: KeyStatus,
    val loadingCount: Int
) {
    fun row(id: String): SeriesRow? = rows.firstOrNull { it.series.id == id }
    fun history(id: String): SeriesHistory? = histories[id]
}
