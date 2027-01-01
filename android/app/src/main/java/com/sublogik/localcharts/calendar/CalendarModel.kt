package com.sublogik.localcharts.calendar

import java.time.Instant
import java.time.LocalDate
import java.time.OffsetDateTime
import java.time.format.DateTimeParseException
import java.util.Locale

/** How much a calendar release matters, as rated by the provider. */
enum class Importance(val wire: String) {
    NONE("none"),
    LOW("low"),
    MEDIUM("medium"),
    HIGH("high");

    companion object {
        fun fromWire(value: String?): Importance = when (value?.trim()?.lowercase(Locale.ROOT)) {
            "high" -> HIGH
            "medium" -> MEDIUM
            "low" -> LOW
            else -> NONE
        }
    }
}

/** What an economic release is about. */
enum class Sector(val wire: String) {
    GDP("gdp"),
    JOBS("jobs"),
    PRICES("prices"),
    MONEY("money"),
    TRADE("trade"),
    GOVERNMENT("government"),
    BUSINESS("business"),
    CONSUMER("consumer"),
    HOUSING("housing"),
    MARKET("market"),
    HOLIDAYS("holidays");

    companion object {
        fun fromWire(value: String?): Sector? {
            val normalized = value?.trim()?.lowercase(Locale.ROOT) ?: return null
            return entries.firstOrNull { it.wire == normalized }
        }
    }
}

/** Report families matched from the provider's unlocalized English release name. */
enum class ReportFamily(val wire: String) {
    CPI("cpi"),
    PPI("ppi"),
    FOMC("fomc"),
    CLAIMS("claims"),
    PAYROLLS("payrolls"),
    PCE("pce"),
    GDP("gdp"),
    UNEMPLOYMENT("unemployment"),
    RETAIL_SALES("retail_sales"),
    PMI("pmi"),
    OPENINGS("openings"),
    EARNINGS("earnings"),
    ADP("adp"),
    CONFIDENCE("confidence"),
    HOUSING("housing"),
    OIL("oil");

    companion object {
        fun fromWire(value: String?): ReportFamily? {
            val normalized = value?.trim()?.lowercase(Locale.ROOT) ?: return null
            return entries.firstOrNull { it.wire == normalized }
        }

        /**
         * Matches full words in [name] so e.g. a mention of "Fed" alone does not turn a regional
         * survey into an FOMC meeting. Mirrors desktop `degenview_calendar::week::Report::of`.
         */
        fun of(name: String): ReportFamily? {
            val padded = padAsciiWords(name)
            fun has(vararg needles: String): Boolean = needles.any { padded.contains(it) }
            return when {
                has(" cpi ", " consumer price index ", " consumer prices index ") -> CPI
                has(" ppi ", " producer price index ", " producer prices index ") -> PPI
                has(
                    " fomc ",
                    " fed interest rate decision ",
                    " federal funds rate ",
                    " fed rate decision ",
                    " federal open market committee "
                ) -> FOMC
                has(
                    " jobless claims ",
                    " unemployment claims ",
                    " claims for unemployment "
                ) -> CLAIMS
                has(" adp ") -> ADP
                has(
                    " nfp ",
                    " nonfarm payrolls ",
                    " non farm payrolls ",
                    " nonfarm employment change ",
                    " non farm employment change "
                ) -> PAYROLLS
                has(" pce ", " personal consumption expenditures price ") -> PCE
                has(" gdp ", " gross domestic product ") -> GDP
                has(" unemployment rate ") -> UNEMPLOYMENT
                has(" retail sales ") -> RETAIL_SALES
                has(" pmi ", " purchasing managers index ") -> PMI
                has(" job openings ") -> OPENINGS
                has(" hourly earnings ") -> EARNINGS
                has(" consumer confidence ", " consumer sentiment ") -> CONFIDENCE
                has(" housing starts ", " building permits ", " home sales ") -> HOUSING
                has(" crude oil stocks ", " crude oil inventories ") -> OIL
                else -> null
            }
        }
    }
}

/** How a release's numeric figures are formatted. */
data class CalendarUnit(
    val percent: Boolean = false,
    val scale: Char? = null
)

/** One economic calendar release or event of an economy. */
data class EconomicEvent(
    val atMs: Long,
    /** Economy two-letter code in lower case (e.g. `us`, `eu`). */
    val country: String,
    /** Provider's English event title; data, not translated. */
    val name: String,
    val actual: Double? = null,
    val forecast: Double? = null,
    /** Revised prior figure if present, otherwise previous. */
    val prior: Double? = null,
    val unit: CalendarUnit = CalendarUnit(),
    /** Decimals the figures are published with (clamped to 0..6). */
    val digits: Int = 2,
    /** True when the time of day is known; false when date-only (`timeMode == "date"`). */
    val exactTime: Boolean = true,
    val importance: Importance = Importance.NONE,
    val sector: Sector? = null
) {
    /** Formats [value] cleanly (`2.9%`, `181K`, `1.191M`), or `—` when absent/non-finite. */
    fun formatFigure(value: Double?): String {
        if (value == null || !value.isFinite()) return "—"
        val precision = digits.coerceIn(0, 6)
        var text = String.format(Locale.US, "%.${precision}f", value)
        if ('.' in text) {
            text = text.trimEnd('0').trimEnd('.')
        }
        if (text == "-0") {
            text = "0"
        }
        val sb = StringBuilder(text.length + 2)
        sb.append(text)
        unit.scale?.let { sb.append(it) }
        if (unit.percent) sb.append('%')
        return sb.toString()
    }
}

/** An economy carried by the calendar feed. */
data class CalendarCountry(
    val code: String,
    val name: String
)

/** Releases grouped under one local calendar day (epoch day since 1970-01-01). */
data class DayGroup(
    val epochDay: Long,
    val events: List<EconomicEvent>
)

internal fun splitAsciiWords(text: String): List<String> {
    val words = ArrayList<String>()
    val current = StringBuilder()
    for (ch in text) {
        if ((ch in 'a'..'z') || (ch in 'A'..'Z') || (ch in '0'..'9')) {
            current.append(ch.lowercaseChar())
        } else if (current.isNotEmpty()) {
            words.add(current.toString())
            current.setLength(0)
        }
    }
    if (current.isNotEmpty()) {
        words.add(current.toString())
    }
    return words
}

internal fun padAsciiWords(text: String): String {
    val sb = StringBuilder(text.length + 2)
    sb.append(' ')
    var inWord = false
    for (ch in text) {
        if ((ch in 'a'..'z') || (ch in 'A'..'Z') || (ch in '0'..'9')) {
            sb.append(ch.lowercaseChar())
            inWord = true
        } else if (inWord) {
            sb.append(' ')
            inWord = false
        }
    }
    if (inWord) sb.append(' ')
    return sb.toString()
}

/** Pure time, grouping, and post-release refresh cadence rules (mirrors desktop `crates/calendar`). */
object CalendarClock {
    const val DAY_MS: Long = 86_400_000L
    /** Normal cache lifetime for weekly calendar responses (15 minutes). */
    const val FRESH_MS: Long = 15 * 60_000L
    /** Polling interval while a released numeric event still lacks its actual figure (1 minute). */
    const val AWAITING_MS: Long = 60_000L
    /** Post-release window during which an event without `actual` is actively polled (30 minutes). */
    const val AWAITED_FOR_MS: Long = 30 * 60_000L
    /** Retry interval after a failed calendar fetch (1 minute). */
    const val RETRY_MS: Long = 60_000L

    /**
     * Qualitative calendar entries (speeches, minutes, meetings, holidays, press conferences)
     * that never publish a numeric `actual` figure and must not trigger 1-minute polling.
     */
    private val NON_NUMERIC_TITLES: Array<String> = arrayOf(
        " speech ",
        " speeches ",
        " speaks ",
        " remarks ",
        " testimony ",
        " testifies ",
        " interview ",
        " address ",
        " panel ",
        " lecture ",
        " fireside ",
        " minutes ",
        " press conference ",
        " conferences ",
        " statement ",
        " statements ",
        " beige book ",
        " monetary policy report ",
        " economic projections ",
        " summary of economic ",
        " financial stability report ",
        " holiday ",
        " holidays ",
        " daylight saving ",
        " market closed ",
        " early close ",
        " summit ",
        " summits ",
        " meeting ",
        " meetings ",
        " forum ",
        " forums ",
        " symposium ",
        " hearing ",
        " hearings "
    )

    /** Local epoch day for [atMs] given UTC offset in seconds at that instant. */
    fun localDay(atMs: Long, offsetSecs: (Long) -> Long): Long {
        val offsetMs = offsetSecs(atMs) * 1_000L
        return Math.floorDiv(atMs + offsetMs, DAY_MS)
    }

    /** Day under which [event] is listed: local day for exact-time events, UTC date for date-only. */
    fun dayOf(event: EconomicEvent, offsetSecs: (Long) -> Long): Long =
        if (event.exactTime) localDay(event.atMs, offsetSecs)
        else Math.floorDiv(event.atMs, DAY_MS)

    /** Monday (epoch day) of the ISO week containing [epochDay]. 1970-01-01 was Thursday. */
    fun mondayOf(epochDay: Long): Long = epochDay - Math.floorMod(epochDay + 3L, 7L)

    /** Parses ISO-8601 timestamps with `Z` or `±HH:MM` offsets into epoch milliseconds. */
    fun parseIso8601(text: String): Long? {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return null
        return try {
            OffsetDateTime.parse(trimmed).toInstant().toEpochMilli()
        } catch (_: DateTimeParseException) {
            try {
                Instant.parse(trimmed).toEpochMilli()
            } catch (_: DateTimeParseException) {
                null
            }
        }
    }

    /** Formats an epoch day as `YYYY-MM-DD`. */
    fun formatIsoDate(epochDay: Long): String = LocalDate.ofEpochDay(epochDay).toString()

    /**
     * Whether [event] is expected to print a numeric `actual` figure after its scheduled time.
     * Rated exact-time events with blank `forecast` and `prior` (such as Initial Jobless Claims)
     * still qualify unless their title is a known qualitative entry (speeches, plural meetings,
     * minutes, press conferences, holidays).
     */
    fun expectsFigure(event: EconomicEvent): Boolean {
        if (event.forecast != null || event.prior != null) return true
        if (!event.exactTime || event.importance == Importance.NONE || event.sector == Sector.HOLIDAYS) {
            return false
        }
        val padded = padAsciiWords(event.name)
        return NON_NUMERIC_TITLES.none { padded.contains(it) }
    }

    /**
     * Next automatic refresh timestamp in epoch ms:
     * - 1 minute ([AWAITING_MS]) while any expected-numeric event is within [AWAITED_FOR_MS] after
     *   its scheduled time and still lacks `actual`.
     * - 30 seconds after the next scheduled expected-numeric event, if sooner than [FRESH_MS].
     * - Otherwise [FRESH_MS] (15 minutes).
     */
    fun nextDueMs(events: List<EconomicEvent>, nowMs: Long): Long {
        val awaiting = events.any { event ->
            expectsFigure(event) &&
                event.exactTime &&
                event.actual == null &&
                event.atMs <= nowMs &&
                nowMs - event.atMs < AWAITED_FOR_MS
        }
        if (awaiting) return nowMs + AWAITING_MS
        val nextScheduled = events
            .asSequence()
            .filter { expectsFigure(it) && it.exactTime && it.atMs > nowMs }
            .map { it.atMs + AWAITING_MS / 2L }
            .minOrNull()
        val standard = nowMs + FRESH_MS
        return if (nextScheduled != null) minOf(nextScheduled, standard) else standard
    }

    /** Filters and groups [events] into chronological [DayGroup]s for the week starting at [monday]. */
    fun groupByLocalDay(
        events: List<EconomicEvent>,
        monday: Long,
        filter: CalendarFilter,
        offsetSecs: (Long) -> Long
    ): List<DayGroup> {
        val weekEndExclusive = monday + 7L
        val listed = events
            .asSequence()
            .filter { filter.matches(it) }
            .map { event -> dayOf(event, offsetSecs) to event }
            .filter { (day, _) -> day in monday until weekEndExclusive }
            .toMutableList()
        // Kotlin's sortBy is stable (TimSort): releases at the same instant keep provider order.
        listed.sortWith(compareBy<Pair<Long, EconomicEvent>>({ it.first }, { it.second.atMs }))
        val groups = ArrayList<DayGroup>()
        var currentDay: Long? = null
        var bucket = ArrayList<EconomicEvent>()
        for ((day, event) in listed) {
            if (currentDay != day) {
                if (currentDay != null) {
                    groups.add(DayGroup(currentDay, bucket))
                    bucket = ArrayList()
                }
                currentDay = day
            }
            bucket.add(event)
        }
        if (currentDay != null) {
            groups.add(DayGroup(currentDay, bucket))
        }
        return groups
    }
}
