package com.sublogik.localcharts.model

import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlin.math.abs

/** Unix seconds, straight from the listing. A Friday close says nothing about Monday. */
data class TradingDay(
    val open: Long, val close: Long, val pre: Long? = null, val post: Long? = null,
    val followingOpen: Long? = null
) {
    fun status(now: Long): MarketStatus? = when {
        now < open && open - now <= 7 * DAY -> MarketStatus(false, open)
        now in open until close -> MarketStatus(true, close)
        now >= close && followingOpen != null -> if (now < followingOpen) MarketStatus(false, followingOpen) else null
        now in close until open + DAY -> MarketStatus(false, null)
        else -> null
    }

    companion object {
        const val DAY = 86400L
        fun of(open: Long, close: Long, pre: Long, post: Long): TradingDay? {
            if (open !in 1..253402214399L || close !in open + 1..open + DAY) return null
            return TradingDay(open, close, pre.takeIf { it > 0 && it in close - DAY until open },
                post.takeIf { it in close + 1..open + DAY })
        }
    }
}

data class MarketStatus(val open: Boolean, val next: Long?)

/** What the number beside the price is counted from. Full-size and tiled charts share it. At rest an
 * intraday chart shows the day's change or nothing: hours other than the regular ones have no close of
 * the day before to count from. Under the crosshair the change is bar-to-bar. */
internal fun History.changeReference(selected: Int? = null, hours: Hours = series.shown): Double? {
    if (selected == null && series.interval.intraday) return MarketDay.of(this, hours)?.previous
    return bars.getOrNull((selected ?: bars.lastIndex) - 1)?.close?.takeIf { it != 0.0 }
}

/** Names the candle that the change is of, where it is not the day's. */
internal fun History.changeSpan(selected: Int? = null): String? =
    series.interval.label.takeIf { series.interval != Interval.DAY && (selected != null || !series.interval.intraday) }

private const val HOUR = 3600L
private val newYork: ZoneId = ZoneId.of("America/New_York")

/** When the trading day that holds [time] opened, or null where nobody said so and midnight would be a guess. */
private fun History.opening(time: Long, zone: ZoneId): Long? {
    val market = series.instrument
    dayStart?.takeIf { time - it in 0 until 26 * HOUR }?.let { return it }
    val midnight = Instant.ofEpochSecond(time).atZone(zone).toLocalDate().atStartOfDay(zone).toEpochSecond()
    val session = tradingDay?.takeIf { time in it.open..it.close }
    // Yahoo says midnight to 23:59 of whatever it has no hours of, futures and pairs too.
    val placeholder = session != null && session.open == midnight && session.close - session.open >= 23 * HOUR
    if (session != null && !placeholder) return session.open
    if (market.linked) {
        // A PC from before it sent the day. It says UTC of an exchange whose clock it does not know.
        val placed = zone.id != "UTC" || market.contract?.kind == Contract.Kind.CRYPTO
        return midnight.takeIf { placed && !market.overnight }
    }
    if (market.overnight) return rollover(time, if (market.symbol.endsWith("=X")) 17 else 18)
    // Only a coin's day is really cut there.
    return midnight.takeUnless { placeholder && zone.id != "UTC" }
}

/** Futures open at 18:00 in New York and pairs at 17:00, both for the date after. Nothing opens on a Friday
 * or Saturday evening: a last price stamped after the close still belongs to Friday. */
private fun rollover(time: Long, hour: Int): Long {
    val local = Instant.ofEpochSecond(time).atZone(newYork)
    var day = local.toLocalDate()
    if (local.hour < hour) day = day.minusDays(1)
    while (day.dayOfWeek == DayOfWeek.FRIDAY || day.dayOfWeek == DayOfWeek.SATURDAY) day = day.minusDays(1)
    return day.atTime(hour, 0).atZone(newYork).toEpochSecond()
}

/** The day's last price against the preceding session's close, never the first open
 * or the previous five-minute candle. Keep both the overnight gap and the sign. */
internal class MarketDay(
    val date: LocalDate, val bars: List<Candle>, val previous: Double?, val earlier: Boolean
) {
    val last = bars.last().close
    val change = previous?.let { last - it }?.takeIf(Double::isFinite)
    val percent = change?.let { it / abs(requireNotNull(previous)) * 100 }?.takeIf(Double::isFinite)

    companion object {
        fun of(history: History, hours: Hours = history.series.shown): MarketDay? {
            val zone = runCatching { ZoneId.of(history.zone) }.getOrNull() ?: return null
            val bars = history.bars
            val latest = bars.last()
            if (!history.series.interval.intraday || latest.time > history.asOf || hours != Hours.REGULAR) return null
            // A session can cross midnight. An upcoming session says nothing
            // about the last session's open, so only use a matching window.
            val opened = history.opening(latest.time, zone)
            // Twelve hours in is the session's own date, whether it opened in the morning or the evening before.
            val date = Instant.ofEpochSecond(opened?.plus(12 * HOUR) ?: latest.time).atZone(zone).toLocalDate()
            val start = opened ?: date.atStartOfDay(zone).toEpochSecond()
            val from = bars.binarySearchBy(start) { it.time }.let { if (it < 0) -it - 1 else it }
            val prior = bars.getOrNull(from - 1)
            // Do not compare across a hole in history, or over a split with no adjustment.
            val reference = prior?.close?.takeIf {
                opened != null && it != 0.0 && start - prior.time <= 7 * TradingDay.DAY &&
                    history.events.none { e -> e.kind == MarketEvent.Kind.SPLIT && e.time in (prior.time + 1)..latest.time }
            }
            val received = Instant.ofEpochSecond(history.asOf.coerceAtMost(253402300799L)).atZone(zone).toLocalDate()
            return MarketDay(date, bars.subList(from, bars.size), reference, date < received)
        }
    }
}
