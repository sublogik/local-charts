package com.sublogik.localcharts.data

import com.sublogik.localcharts.model.Interval
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.Timeout
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.util.PriorityQueue
import java.util.concurrent.AbstractExecutorService
import java.util.concurrent.Callable
import java.util.concurrent.Delayed
import java.util.concurrent.FutureTask
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.zip.GZIPOutputStream

/** A worker whose hours pass at once, on the thread that calls [run]. */
internal class VirtualTime(@Volatile var millis: Long) : AbstractExecutorService(), ScheduledExecutorService {
    private inner class Task(val at: Long, val order: Int, body: Runnable) :
        FutureTask<Any?>(body, null), ScheduledFuture<Any?> {
        override fun getDelay(unit: TimeUnit) = unit.convert(at - millis, TimeUnit.MILLISECONDS)
        override fun compareTo(other: Delayed) = compareValuesBy(this, other as Task, { it.at }, { it.order })
    }
    private val tasks = PriorityQueue<Task>()
    private var count = 0
    private var closed = false

    fun run(until: Long, each: () -> Unit = {}) {
        while (tasks.isNotEmpty() && tasks.peek()!!.at <= until) {
            val task = tasks.poll()!!
            if (task.isCancelled) continue
            millis = maxOf(millis, task.at)
            task.run()
            // A task may replace its own timer. Any other failure belongs to the test.
            if (!task.isCancelled) task.get()
            each()
        }
        millis = until
    }

    override fun schedule(command: Runnable, delay: Long, unit: TimeUnit): ScheduledFuture<*> =
        Task(millis + unit.toMillis(delay), count++, command).also(tasks::add)
    override fun execute(command: Runnable) { schedule(command, 0, TimeUnit.MILLISECONDS) }
    override fun <V> schedule(callable: Callable<V>, delay: Long, unit: TimeUnit) = throw UnsupportedOperationException()
    override fun scheduleAtFixedRate(c: Runnable, i: Long, p: Long, u: TimeUnit) = throw UnsupportedOperationException()
    override fun scheduleWithFixedDelay(c: Runnable, i: Long, d: Long, u: TimeUnit) = throw UnsupportedOperationException()
    override fun shutdown() { closed = true }
    override fun shutdownNow() = mutableListOf<Runnable>().also { closed = true }
    override fun isShutdown() = closed
    override fun isTerminated() = closed
    override fun awaitTermination(timeout: Long, unit: TimeUnit) = closed
}

/** Answers in virtual time and opens no connection. */
internal class FakeProvider(private val time: VirtualTime, private val answer: (HttpUrl) -> Reply) : OkHttpClient() {
    class Reply(val body: String, val code: Int = 200, val retryAfter: String? = null, val lost: Boolean = false) {
        /** As sent: Yahoo compresses all but the shortest answers. Headers are about 600 bytes. */
        val bytes: Int by lazy {
            600 + if (body.length < 2000) body.length else ByteArrayOutputStream().also { out ->
                GZIPOutputStream(out).use { it.write(body.toByteArray()) }
            }.size()
        }
    }
    class Asked(val at: Long, val url: HttpUrl, val reply: Reply?) {
        val short get() = short(url)
    }

    companion object {
        /** Complete intraday pages start four days back or more. */
        fun short(url: HttpUrl) =
            url.queryParameter("period2")!!.toLong() - url.queryParameter("period1")!!.toLong() < 3.9 * 86_400
    }

    val asked = mutableListOf<Asked>()
    val streams = mutableListOf<Long>()
    var latency = 150L
    var stream: (Socket) -> Unit = {}

    /** The most requests within [window] milliseconds. */
    fun peak(window: Long, of: List<Long> = asked.map { it.at }) = of.maxOfOrNull { at -> of.count { it in at until at + window } } ?: 0

    fun later(millis: Long, block: () -> Unit) { time.schedule(Runnable { block() }, millis, TimeUnit.MILLISECONDS) }

    override fun newCall(request: Request): Call = Asking(request)
    override fun newWebSocket(request: Request, listener: WebSocketListener): WebSocket {
        streams.add(time.millis)
        return Socket(request, listener).also(stream)
    }

    private inner class Asking(private val request: Request) : Call {
        private var canceled = false
        override fun enqueue(responseCallback: Callback) {
            val reply = answer(request.url)
            asked.add(Asked(time.millis, request.url, reply))
            later(latency) {
                if (canceled || reply.lost) responseCallback.onFailure(this, IOException())
                else responseCallback.onResponse(this, response(request, reply.code, reply.retryAfter, reply.body))
            }
        }
        override fun request() = request
        override fun execute() = throw UnsupportedOperationException()
        override fun cancel() { canceled = true }
        override fun isExecuted() = true
        override fun isCanceled() = canceled
        override fun timeout() = Timeout.NONE
        override fun clone(): Call = Asking(request)
    }

    inner class Socket(private val request: Request, private val listener: WebSocketListener) : WebSocket {
        var cancelled = false
        fun open() = listener.onOpen(this, response(request, 101))
        fun say(text: String) = listener.onMessage(this, text)
        fun drop() = listener.onFailure(this, IOException(), null)
        fun refuse(code: Int, retryAfter: String?) = listener.onFailure(this, IOException(), response(request, code, retryAfter))
        override fun request() = request
        override fun queueSize() = 0L
        override fun send(text: String) = true
        override fun send(bytes: ByteString) = true
        override fun close(code: Int, reason: String?) = true
        override fun cancel() { cancelled = true }
    }

    private fun response(request: Request, code: Int, retryAfter: String? = null, body: String = "") =
        Response.Builder().request(request).protocol(Protocol.HTTP_1_1).code(code).message("-")
            .apply { retryAfter?.let { header("Retry-After", it) } }.body(body.toResponseBody()).build()
}

/** A stock at Yahoo, with the habits seen in its answers of 28 December 2026: the
 * first intraday candle of a window lacks volume, the current minute can be empty,
 * and the latest row carries the time of the quote. */
internal class FakeYahoo(private val seed: Long, private val time: VirtualTime) {
    private val zone = ZoneId.of("America/New_York")
    private val now get() = time.millis / 1000
    /** From when, before which candle, prices are divided by two. */
    var split: Pair<Long, Long>? = null
    /** A dividend's date, and when Yahoo starts to show it. */
    var dividend: Pair<Long, Long>? = null
    /** From when, and which candle's volume is corrected. */
    val corrections = mutableListOf<Pair<Long, Long>>()
    var holidays = emptySet<LocalDate>()
    var empty: (HttpUrl) -> Boolean = { false }

    private fun trades(day: LocalDate) = day.dayOfWeek < DayOfWeek.SATURDAY && day !in holidays
    fun at(day: LocalDate, hour: Int, minute: Int = 0) = day.atTime(LocalTime.of(hour, minute)).atZone(zone).toEpochSecond()
    private fun date(at: Long) = Instant.ofEpochSecond(at).atZone(zone).toLocalDate()

    private fun random(at: Long, part: Int): Double {
        var x = seed * 31 + at * 1_000_003 + part
        x = (x xor (x ushr 33)) * -0xae502812aa7333L
        x = (x xor (x ushr 29)) * -0x3b314601e57a13adL
        return ((x xor (x ushr 32)) ushr 11) / (1L shl 53).toDouble()
    }

    private fun starts(interval: Interval, extended: Boolean, from: Long, until: Long): List<Pair<Long, Long>> {
        val rows = mutableListOf<Pair<Long, Long>>()
        var day = date(from)
        if (interval == Interval.WEEK) day = day.with(DayOfWeek.MONDAY)
        if (interval == Interval.MONTH) day = day.withDayOfMonth(1)
        while (at(day, 0) <= until) {
            val next = when (interval) {
                Interval.WEEK -> day.plusWeeks(1)
                Interval.MONTH -> day.plusMonths(1)
                else -> day.plusDays(1)
            }
            if (interval == Interval.WEEK || interval == Interval.MONTH) rows.add(at(day, 0) to at(next, 0))
            else if (trades(day)) {
                if (interval == Interval.DAY) rows.add(at(day, 9, 30) to at(day, 16))
                else {
                    val step = mapOf(Interval.MINUTE to 60L, Interval.FIVE to 300L, Interval.FIFTEEN to 900L,
                        Interval.THIRTY to 1800L, Interval.HOUR to 3600L).getValue(interval)
                    val close = if (extended) at(day, 20) else at(day, 16)
                    var bar = if (extended) at(day, 4) else at(day, 9, 30)
                    while (bar < close) {
                        // Some minutes of the extended hours have no trade.
                        if (!extended || interval != Interval.MINUTE || random(bar, 9) > .1) rows.add(bar to minOf(bar + step, close))
                        bar += step
                    }
                }
            }
            day = next
        }
        return rows.filter { (start, end) -> end > from && start <= until }
    }

    fun answer(url: HttpUrl): FakeProvider.Reply {
        val interval = Interval.entries.first { it.yahoo == url.queryParameter("interval") }
        val extended = url.queryParameter("includePrePost") == "true"
        val from = url.queryParameter("period1")!!.toLong()
        val until = minOf(url.queryParameter("period2")!!.toLong(), now)
        val times = mutableListOf<Long>()
        val columns = List(5) { mutableListOf<String>() }
        fun row(at: Long, values: List<Double>?, volume: Long) {
            times.add(at)
            for (i in 0..3) columns[i].add(values?.get(i)?.toFloat()?.toDouble()?.toString() ?: "null")
            columns[4].add(if (values == null) "null" else volume.toString())
        }
        val rows = if (empty(url)) emptyList() else starts(interval, extended, from, until)
        for ((i, bar) in rows.withIndex()) {
            val (start, end) = bar
            val live = start <= now && now < end
            val done = ((minOf(now, end) - start).toDouble() / (end - start)).coerceAtLeast(.01)
            if (live && interval == Interval.MINUTE && now - start < 20) {
                row(start, null, 0)
            } else {
                val scale = split?.takeIf { now >= it.first && start < it.second }?.let { .5 } ?: 1.0
                val open = 100 + 10 * random(start, 1)
                val close = open + (random(start, 2) - .5) * done
                var volume = (random(start, 3) * 90_000 * done).toLong() + 100
                if (corrections.any { now >= it.first && it.second == start }) volume += 7
                if (i == 0 && interval.intraday && start != at(date(start), if (extended) 4 else 9, if (extended) 0 else 30)) volume = 0
                row(start, listOf(open, maxOf(open, close) + done * random(start, 4), minOf(open, close) - done * random(start, 5), close)
                    .map { it * scale }, volume)
            }
            if (live && i == rows.lastIndex && (interval.intraday || interval == Interval.MONTH) && now > start) {
                val price = 100 + 10 * random(now, 6)
                row(now, listOf(price, price, price, price), if (interval.intraday) 0 else 50)
            }
        }
        var day = date(now)
        while (!trades(day)) day = day.minusDays(1)
        val traded = if (now >= at(day, 9, 30)) minOf(now, at(day, 16)) else {
            var prior = day.minusDays(1)
            while (!trades(prior)) prior = prior.minusDays(1)
            at(prior, 16)
        }
        val offset = zone.rules.getOffset(Instant.ofEpochSecond(now)).totalSeconds
        fun period(start: Long, end: Long) = """{"timezone":"EST","start":$start,"end":$end,"gmtoffset":$offset}"""
        val meta = """{"currency":"USD","symbol":"${url.pathSegments.last()}","exchangeName":"NMS","isCMEFuture":false,"fullExchangeName":"NasdaqGS","instrumentType":"EQUITY","firstTradeDate":345479400,"regularMarketTime":$traded,"hasPrePostMarketData":true,"gmtoffset":$offset,"timezone":"EST","exchangeTimezoneName":"America/New_York","regularMarketPrice":100.73,"regularMarketChangePercent":-0.272,"fulldayPrice":100.73,"fulldayChange":3.1,"fulldayChangePercent":0.905,"fiftyTwoWeekHigh":110.83,"fiftyTwoWeekLow":90.42,"regularMarketDayHigh":107.99,"regularMarketDayLow":102.71,"regularMarketVolume":11611384,"longName":"Example Incorporated","shortName":"Example Inc.","chartPreviousClose":98.65,"priceHint":2,"currentTradingPeriod":{"pre":${period(at(day, 4), at(day, 9, 30))},"regular":${period(at(day, 9, 30), at(day, 16))},"post":${period(at(day, 16), at(day, 20))}},"dataGranularity":"${interval.yahoo}","range":"","validRanges":["1d","5d","1mo","3mo","6mo","1y","2y","5y","10y","ytd","max"]}"""
        val events = dividend?.takeIf { (date, shown) -> now >= shown && date >= from && date <= until }
            ?.let { (date, _) -> """"events":{"dividends":{"$date":{"amount":0.27,"date":$date}}},""" } ?: ""
        val stamps = if (times.isEmpty()) "" else """"timestamp":[${times.joinToString(",")}],"""
        val quote = if (times.isEmpty()) "{}" else listOf("open", "high", "low", "close", "volume").withIndex()
            .joinToString(",", "{", "}") { (i, name) -> "\"$name\":[${columns[i].joinToString(",")}]" }
        val adjusted = if (interval.intraday || times.isEmpty()) "" else ""","adjclose":[{"adjclose":[${columns[3].joinToString(",")}]}]"""
        return FakeProvider.Reply("""{"chart":{"result":[{"meta":$meta,$stamps$events"indicators":{"quote":[$quote]$adjusted}}],"error":null}}""")
    }
}
