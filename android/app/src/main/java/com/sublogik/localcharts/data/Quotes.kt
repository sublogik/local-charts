package com.sublogik.localcharts.data

import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.MarketEvent
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.model.TradingDay
import com.sublogik.localcharts.options.OccParser
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import org.json.JSONArray
import org.json.JSONObject
import java.time.Instant
import java.util.Locale
import kotlin.math.max
import kotlin.math.min

/** Only public chart endpoints. Neither a watchlist nor the rest of the layout is sent. */
object Quotes {
    private const val DAY = 86_400L
    private const val PAGE = 1000
    private const val EARLIEST = -2_208_988_800L
    private const val YAHOO_CHART = "https://query1.finance.yahoo.com/v8/finance/chart/"
    private const val BINANCE_PUBLIC = "https://data-api.binance.vision/api/v3/klines"

    enum class Failure { SYMBOL, RATE, DENIED, NETWORK, EMPTY, PROVIDER, UNSUPPORTED, OLDEST }

    class Rejected(val problem: Failure) : Exception()

    /** One answer: its candles, the time of the last trade and the hours of its session. */
    internal class Page(val history: History, val traded: Long = 0, val hours: Refresh.Hours? = null)

    /** The complete page that ends now or at [before], or only the candles from [from] on. */
    fun page(series: Series, now: Long, before: Long?, from: Long? = null): HttpUrl {
        val market = series.instrument
        if (!market.direct) throw Rejected(Failure.UNSUPPORTED)
        if (market.feed == Instrument.BINANCE) {
            return BINANCE_PUBLIC.toHttpUrl().newBuilder()
                .addQueryParameter("symbol", market.symbol)
                .addQueryParameter("interval", series.interval.binance)
                .addQueryParameter("limit", PAGE.toString())
                .apply {
                    before?.let { addQueryParameter("endTime", (it * 1000 - 1).toString()) }
                    from?.let { addQueryParameter("startTime", (it * 1000).toString()) }
                }
                .build()
        }
        val stop = before ?: (now + 1)
        val oldest = if (series.interval.intraday) now - series.interval.yahooDays * DAY else EARLIEST
        if (stop <= oldest + 60) throw Rejected(Failure.OLDEST)
        val isOption = OccParser.parse(market.symbol) != null
        val days = if (isOption) {
            when (series.interval) {
                Interval.MINUTE, Interval.FIVE, Interval.FIFTEEN, Interval.THIRTY -> series.interval.yahooDays
                Interval.HOUR -> min(365L, series.interval.yahooDays)
                else -> series.interval.yahooDays
            }
        } else {
            when (series.interval) {
                Interval.MINUTE -> 4L
                Interval.FIVE -> 14L
                Interval.FIFTEEN -> 30L
                Interval.THIRTY -> 58L
                Interval.HOUR -> 150L
                else -> series.interval.yahooDays
            }
        }
        val start = from ?: max(oldest, (stop / DAY - days) * DAY)
        return YAHOO_CHART.toHttpUrl().newBuilder()
            .addPathSegment(market.symbol)
            .addQueryParameter("interval", series.interval.yahoo)
            .addQueryParameter("period1", start.toString())
            .addQueryParameter("period2", stop.toString())
            .addQueryParameter("includePrePost", series.prePost.toString())
            .addQueryParameter("events", "div,splits")
            .build()
    }

    /** A miniature has no history pager. Include several sessions before the latest
     * one, even after a long weekend, but never ask for years of daily candles. */
    internal fun preview(series: Series, now: Long): HttpUrl {
        val url = page(series, now, null)
        return if (series.instrument.feed == Instrument.BINANCE) {
            url.newBuilder().setQueryParameter("limit", "576").build()
        } else {
            val isOption = OccParser.parse(series.instrument.symbol) != null
            val span = if (isOption && series.interval.intraday) {
                series.interval.yahooDays * DAY - 1
            } else {
                max(6 * DAY, series.interval.seconds * 150)
            }
            url.newBuilder().setQueryParameter("period1", (now - min(series.interval.yahooDays * DAY - 1, span)).toString()).build()
        }
    }

    fun stream(series: Series): String {
        require(series.instrument.feed == Instrument.BINANCE && series.instrument.direct)
        val pair = series.instrument.symbol.lowercase(Locale.ROOT)
        return "wss://data-stream.binance.vision/ws/${pair}@kline_${series.interval.binance}"
    }

    fun tick(series: Series, text: String): Candle? {
        if (text.length > 32_768) return null
        val row = JSONObject(text).optJSONObject("k") ?: return null
        if (row.optString("s") != series.instrument.symbol ||
            row.optString("i") != series.interval.binance) return null
        return Candle(row.getLong("t") / 1000, row.getDouble("o"), row.getDouble("h"),
            row.getDouble("l"), row.getDouble("c"), row.getDouble("v")).takeIf(Candle::valid)
    }

    fun parse(series: Series, body: String, now: Long, before: Long? = null): History =
        read(series, body, now, before).history

    internal fun read(series: Series, body: String, now: Long, before: Long? = null): Page {
        if (!series.instrument.direct) throw Rejected(Failure.UNSUPPORTED)
        val result = if (series.instrument.feed == Instrument.BINANCE) {
            val rows = JSONArray(body)
            val bars = History.normalize(sequence {
                for (i in 0 until rows.length()) {
                    val item = rows.optJSONArray(i) ?: continue
                    if (item.length() < 6 || item.optLong(0) <= 0) continue
                    yield(Candle(item.optLong(0) / 1000, item.optDouble(1), item.optDouble(2),
                        item.optDouble(3), item.optDouble(4), item.optDouble(5)))
                }
            })
            if (bars.isEmpty()) throw Rejected(if (before == null) Failure.EMPTY else Failure.OLDEST)
            Page(History(series, bars, now, venue = "Binance"))
        } else {
            yahoo(series, body, now, before != null)
        }
        if (before == null) return result
        val prior = result.history.bars.takeWhile { it.time < before }
        if (prior.isEmpty()) throw Rejected(Failure.OLDEST)
        return Page(result.history.copy(bars = prior))
    }

    private fun yahoo(series: Series, body: String, now: Long, older: Boolean): Page {
        val chart = JSONObject(body).getJSONObject("chart")
        val page = chart.optJSONArray("result")?.optJSONObject(0)
            ?: throw Rejected(if (older) Failure.OLDEST else Failure.SYMBOL)
        val meta = page.getJSONObject("meta")
        val symbol = meta.getString("symbol")
        if (!symbol.equals(series.instrument.symbol, true)) throw Rejected(Failure.SYMBOL)
        val time = page.optJSONArray("timestamp") ?: throw Rejected(if (older) Failure.OLDEST else Failure.EMPTY)
        val quotes = page.getJSONObject("indicators").getJSONArray("quote").getJSONObject(0)
        val open = quotes.getJSONArray("open")
        val high = quotes.getJSONArray("high")
        val low = quotes.getJSONArray("low")
        val close = quotes.getJSONArray("close")
        val volume = quotes.optJSONArray("volume")
        fun field(name: String, max: Int): String? = (meta.opt(name) as? String)
            ?.takeIf { it.isNotBlank() && it.length <= max && it.none(Char::isISOControl) }
        // UTC is a safe axis fallback, but not evidence of a listing's trading day.
        val zone = field("exchangeTimezoneName", 60).orEmpty()
        val bars = foldLatest(series.interval, zone, History.normalize(sequence {
            for (i in 0 until time.length()) {
                if (time.isNull(i)) continue
                val value = volume?.optDouble(i)?.takeIf { it.isFinite() && it >= 0 }
                yield(Candle(time.optLong(i, Long.MIN_VALUE), open.optDouble(i), high.optDouble(i), low.optDouble(i),
                    close.optDouble(i), value))
            }
        }))
        if (bars.isEmpty()) throw Rejected(if (older) Failure.OLDEST else Failure.EMPTY)
        val events = page.optJSONObject("events")
        val changes = mutableListOf<MarketEvent>()
        for ((key, kind) in listOf("dividends" to MarketEvent.Kind.DIVIDEND, "splits" to MarketEvent.Kind.SPLIT)) {
            val dates = events?.optJSONObject(key) ?: continue
            for (date in dates.keys()) {
                val event = dates.optJSONObject(date) ?: continue
                val at = event.optLong("date")
                val value = if (key == "dividends") event.optDouble("amount").takeIf(Double::isFinite)?.toString()
                    else event.optString("splitRatio").takeIf { it.length in 1..24 }
                if (at in EARLIEST..253402300799L && !event.isNull("date") && !value.isNullOrBlank()) changes.add(MarketEvent(at, kind, value))
            }
        }
        val day = tradingDay(meta)
        val name = field("shortName", 128) ?: field("longName", 128)
        val history = History(series, bars, now,
            field("currency", 12).orEmpty(), field("exchangeName", 36).orEmpty(),
            zone, changes.sortedBy(MarketEvent::time).takeLast(History.MAX_EVENTS),
            tradingDay = day, name = name)
        return Page(history, meta.optLong("regularMarketTime"), hours(series, meta, zone))
    }

    /** Yahoo can include a dated schedule alongside the current period. Only a
     * separate, valid regular interval can tell us the next opening time. */
    private fun tradingDay(meta: JSONObject): TradingDay? {
        fun JSONObject.second(key: String): Long {
            val value = opt(key) as? Number ?: return 0
            return value.toLong().takeIf { it.toDouble() == value.toDouble() } ?: 0
        }
        val sessions = meta.optJSONObject("currentTradingPeriod") ?: return null
        val regular = sessions.optJSONObject("regular") ?: return null
        val day = TradingDay.of(regular.second("start"), regular.second("end"),
            sessions.optJSONObject("pre")?.second("start") ?: 0,
            sessions.optJSONObject("post")?.second("end") ?: 0) ?: return null
        val periods = meta.optJSONArray("tradingPeriods")
            ?: meta.optJSONObject("tradingPeriods")?.optJSONArray("regular") ?: return day
        var next: Long? = null
        for (i in 0 until periods.length()) {
            val windows = periods.optJSONArray(i) ?: continue
            for (j in 0 until windows.length()) {
                val window = windows.optJSONObject(j) ?: continue
                val start = window.second("start")
                if (start <= day.close || start > day.close + 7 * DAY) continue
                if (TradingDay.of(start, window.second("end"), 0, 0) == null) continue
                if (next == null || start < next) next = start
            }
        }
        return day.copy(followingOpen = next)
    }

    private fun hours(series: Series, meta: JSONObject, zone: String): Refresh.Hours? {
        val sessions = meta.optJSONObject("currentTradingPeriod") ?: return null
        val open = sessions.optJSONObject(if (series.prePost) "pre" else "regular")?.optLong("start") ?: 0
        val close = sessions.optJSONObject(if (series.prePost) "post" else "regular")?.optLong("end") ?: 0
        return if (open > 0 && close > 0) Refresh.Hours(open, close, zone) else null
    }

    /** Yahoo ends its monthly rows with the latest session on its own, after the
     * row of the month it belongs to. That is one candle, not two. While the
     * session trades, the month still ends at the previous close and lacks the
     * session's volume. Once it is counted, both rows have the same close. */
    private fun foldLatest(interval: Interval, zone: String, bars: List<Candle>): List<Candle> {
        if (interval != Interval.WEEK && interval != Interval.MONTH || bars.size < 2) return bars
        val (period, latest) = bars.takeLast(2)
        val exchange = Refresh.zone(zone)
        fun date(bar: Candle) = Instant.ofEpochSecond(bar.time).atZone(exchange).toLocalDate()
        val start = date(period)
        val next = if (interval == Interval.WEEK) start.plusWeeks(1) else start.plusMonths(1)
        if (date(latest) >= next) return bars
        val counted = period.close == latest.close && latest.high <= period.high && latest.low >= period.low
        val volume = if (counted) period.volume ?: latest.volume
            else listOfNotNull(period.volume, latest.volume).reduceOrNull { a, b -> a + b }
        return bars.dropLast(2) + period.copy(
            high = max(period.high, latest.high), low = min(period.low, latest.low),
            close = latest.close, volume = volume
        )
    }

    fun merge(current: History, incoming: History, older: Boolean): History {
        require(incoming.series == current.series)
        val first = if (older) incoming else current
        val last = if (older) current else incoming
        // The refreshed slice is authoritative. Keep the older prefix, replacing
        // the whole overlap (a feed can withdraw a preliminary timestamp).
        val prefix = first.bars.takeWhile { it.time < last.bars.first().time }
        val bars = (prefix + last.bars).takeLast(History.MAX_BARS)
        val events = (last.events + first.events.filter { it.time < last.bars.first().time }).distinctBy { it.time to it.kind }
            .sortedBy(MarketEvent::time).takeLast(History.MAX_EVENTS)
        return last.copy(bars = bars, events = events)
    }
}
