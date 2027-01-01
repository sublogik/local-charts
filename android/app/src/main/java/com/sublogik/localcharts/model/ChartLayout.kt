package com.sublogik.localcharts.model

/** Desktop timeframes and sessions travel as names. Keep unsupported values
 * until the user explicitly picks a replacement for this phone. */
internal data class LayoutSlot(
    val instrument: Instrument,
    val period: String,
    val session: String = REGULAR,
    /** Candles of a day and longer hold the extended hours too. As on the desktop this is a choice
     * of its own, and [session] is about the shorter ones. */
    val extendedDays: Boolean = false,
    /** The desktop's stable id, kept as text even when beyond a signed Long. */
    val chartId: String? = null,
    /** Supported desktop study settings projected for phone viewing without clobbering global defaults. */
    val ema: Int? = null,
    val volume: Boolean? = null,
    val scaleInverted: Boolean = false
) {
    val interval get() = Interval.parse(period)
    val hours: Hours? get() = when {
        extendedDays && interval?.intraday == false && Hours.EXTENDED_DAYS in choices -> Hours.EXTENDED_DAYS
        session == REGULAR -> Hours.REGULAR
        session == EXTENDED -> Hours.EXTENDED
        session == "Hours24" -> Hours.ALL
        session == "Hours23" -> Hours.EXCHANGES
        session == EXTENDED_DAYS -> Hours.EXTENDED_DAYS
        else -> null
    }
    private val choices get() = interval?.let { Series(instrument, it).choices }.orEmpty()

    /** Takes [hours] for candles of this length. The choice for the others stays. */
    fun choosing(hours: Hours) = if (interval?.intraday == false) copy(extendedDays = hours == Hours.EXTENDED_DAYS,
        session = if (session == EXTENDED_DAYS) REGULAR else session) else copy(session = name(hours))

    val supportsSession get() = choices.isNotEmpty()
    val series: Series? get() {
        val shown = interval?.takeIf { instrument.charted && it.offered(instrument) } ?: return null
        val wanted = hours
        if (!supportsSession) return Series(instrument, shown)
        return when {
            // The phone's own feeds have no night. The user picks what to show instead.
            wanted == null || (!instrument.linked && wanted > Hours.EXTENDED) -> null
            else -> Series(instrument, shown, wanted)
        }
    }

    companion object {
        const val REGULAR = "Regular"
        const val EXTENDED = "Extended"
        const val EXTENDED_DAYS = "ExtendedDays"

        fun desktop(symbol: Instrument, timeframe: String, hours: String, extendedDays: Boolean = false) = LayoutSlot(
            symbol, when (timeframe) {
                "Hour" -> "1h"
                "Day" -> "1D"
                "Week" -> "1W"
                "Month" -> "1M"
                "Quarter" -> "3M"
                "Year" -> "1Y"
                else -> timeframe
            }, hours, extendedDays
        )

        fun from(series: Series) =
            LayoutSlot(series.instrument, series.interval.label).choosing(series.shown)

        fun name(hours: Hours) = when (hours) {
            Hours.REGULAR -> REGULAR
            Hours.EXTENDED -> EXTENDED
            Hours.ALL -> "Hours24"
            Hours.EXCHANGES -> "Hours23"
            Hours.EXTENDED_DAYS -> EXTENDED_DAYS
        }
    }
}

internal data class ChartLayout(val id: String, val title: String, val slots: List<LayoutSlot>) {
    init {
        require(id.isNotBlank() && title.isNotBlank() && slots.isNotEmpty())
    }

    fun replacing(indices: Set<Int>, edit: (LayoutSlot) -> LayoutSlot) =
        copy(slots = slots.mapIndexed { index, slot -> if (index in indices) edit(slot) else slot })

    fun excluding(indices: Set<Int>): ChartLayout? {
        val remaining = slots.filterIndexed { index, _ -> index !in indices }
        return if (remaining.isEmpty()) null else copy(slots = remaining)
    }

    companion object {
        const val PAGE = 8
        const val MAX_CHARTS = 64
        const val MAX_LOCAL = 100
        fun fromWatchlist(symbols: List<Instrument>, interval: Interval, title: String): ChartLayout {
            require(symbols.size in 1..MAX_CHARTS)
            return ChartLayout("quick", title, symbols.map { LayoutSlot(it, interval.nearest(it).label) })
        }
    }
}
