package com.sublogik.localcharts.data

import android.os.Handler
import android.os.Looper
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Series
import okhttp3.Call
import okhttp3.Callback
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONException
import java.io.Closeable
import java.io.IOException
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import kotlin.random.Random

data class QuoteState(
    val series: Series, val history: History? = null, val status: Status = Status.LOADING,
    val problem: Quotes.Failure? = null, val older: Boolean = false,
    val pagingError: Quotes.Failure? = null,
    /** What there is to say of a chart that comes from the PC. It takes the place of [problem]. */
    val note: Note? = null,
    /** The session the PC answered with, which can be another than the one asked for. */
    val hours: Hours? = null
) {
    enum class Status { LOADING, SAVED, REFRESHING, DELAYED, STREAMING, OFFLINE, QUIET, LATE }
}

/** One feed's thread, clock and chance, so that a test can run hours at once. */
internal class Timing(
    val clock: () -> Long = System::currentTimeMillis,
    val worker: ScheduledExecutorService = ScheduledThreadPoolExecutor(1).apply {
        removeOnCancelPolicy = true
        // execute() is a delayed task with no delay. Dropping delayed tasks on
        // shutdown would drop the one in stop() that closes the connection.
        setExecuteExistingDelayedTasksAfterShutdownPolicy(true)
    },
    val random: Random = Random,
    /** Of the feeds that share this worker. */
    val miniatures: LastMiniatures = LastMiniatures()
)

/** Only the visible screen owns a connection. All page, retry and tick operations
 * are serialized off the UI thread. A generation fences both callbacks and renders.
 */
class Feed internal constructor(
    private val cache: PreviewCache, private val http: OkHttpClient,
    private val limits: ProviderLimits, private val timing: Timing,
    /** Seconds to leave a provider alone after it could not give older candles. */
    private val pagingPause: Long = 10,
    /** Miniatures share one serial worker. They never evict or overwrite an open chart's cache. */
    private val miniature: Boolean = false,
    private val render: (QuoteState) -> Unit
) : Closeable {
    constructor(cache: PreviewCache, http: OkHttpClient, pagingPause: Long = 10, render: (QuoteState) -> Unit) :
        this(cache, http, ProviderLimits.shared, Timing(), pagingPause, render = render)

    private val main = Handler(Looper.getMainLooper())
    private val worker = timing.worker
    private val generation = AtomicLong()
    private var session: Session? = null
    private val recent = object : LinkedHashMap<String, History>(8, .75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, History>?) = size > 6
    }

    /** With [again] the user asks for it anew, whatever is remembered. */
    fun start(series: Series, again: Boolean = false) {
        val id = generation.incrementAndGet()
        runLater {
            session?.stop()
            if (generation.get() == id) {
                val next = Session(id, series)
                session = next
                next.begin(again)
            }
        }
    }

    fun stop() {
        generation.incrementAndGet()
        runLater {
            session?.stop()
            session = null
        }
    }

    fun older(series: Series) {
        runLater { session?.takeIf { it.series == series }?.more() }
    }

    override fun close() {
        stop()
        if (!miniature) worker.shutdown()
    }

    // Allows owners that need a durable hand-off to drain the worker off the main thread.
    internal fun awaitClosed(timeout: Long, unit: TimeUnit): Boolean {
        check(worker.isShutdown && Looper.myLooper() != Looper.getMainLooper())
        return worker.awaitTermination(timeout, unit)
    }

    private fun runLater(block: () -> Unit) {
        try {
            worker.execute(block)
        } catch (_: RejectedExecutionException) {
            // An in-flight socket can close after the Activity was destroyed.
        }
    }

    private inner class Session(val id: Long, val series: Series) {
        private var state = QuoteState(series)
        private val current get() = generation.get() == id
        private var ws: WebSocket? = null
        private var active: Call? = null
        private var prior: Call? = null
        private var timer: ScheduledFuture<*>? = null
        private var pagingTimer: ScheduledFuture<*>? = null
        private var lastWrite = 0L
        private var changed = false
        private var retries = 0
        private var oldest = false
        private var pagingRetryAt = 0L
        private var owed = false
        /** The last word of the stream on each candle since it opened, until the candles are read once more. */
        private var joining: java.util.TreeMap<Long, Candle>? = null
        private val provider = series.instrument.feed
        private val refresh = Refresh(series)
        private val now get() = timing.clock() / 1000

        /** When the provider last answered with the newest candles. */
        private var answeredAt = 0L

        fun begin(again: Boolean) {
            if (!series.instrument.direct) {
                publish(state.copy(status = QuoteState.Status.OFFLINE, problem = Quotes.Failure.UNSUPPORTED))
                return
            }
            val last = if (miniature && !again) timing.miniatures.of(series, now) else null
            if (last != null) {
                answeredAt = now + last.second - LastMiniatures.NORMAL
                publish(state.copy(history = last.first, status = QuoteState.Status.DELAYED))
                return after(last.second * 1000) { load(null) }
            }
            val preview = if (miniature) null else recent[series.key]?.takeIf { it.series == series } ?: cache.read(series)
            if (preview != null) {
                publish(state.copy(history = preview, status = QuoteState.Status.SAVED))
            }
            load(null)
        }

        fun stop() {
            timer?.cancel(false)
            pagingTimer?.cancel(false)
            ws?.cancel()
            active?.cancel()
            prior?.cancel()
            if (miniature) state.history?.let {
                // The stream has gone on until now.
                val at = if (state.status == QuoteState.Status.STREAMING) now else answeredAt
                if (state.problem == null) timing.miniatures.keep(it, at)
            } else state.history?.let {
                recent[series.key] = it
                if (changed && it.asOf > lastWrite) cache.write(it)
            }
        }

        private fun publish(next: QuoteState) {
            state = next
            main.post { if (current) render(next) }
        }

        private fun after(millis: Long, block: () -> Unit) {
            timer?.cancel(false)
            if (current) {
                try {
                    timer = worker.schedule({ if (current) block() }, millis, TimeUnit.MILLISECONDS)
                } catch (_: RejectedExecutionException) {
                    // Disposed while receiving the last packet.
                }
            }
        }

        private fun resumePaging(seconds: Long) {
            pagingTimer?.cancel(false)
            try {
                pagingTimer = worker.schedule({ if (current && owed) more() }, seconds, TimeUnit.SECONDS)
            } catch (_: RejectedExecutionException) {
                // Disposed while the chart still asked.
            }
        }

        fun more() {
            val history = state.history ?: return
            if (oldest || prior != null || !current || history.bars.size == History.MAX_BARS) return
            // The chart asks once for each first candle. Keep a request that
            // comes too early until the newest page is here, or the provider's
            // pause is over: a stream that stays connected brings no new page.
            val pause = pagingRetryAt - now
            owed = state.status == QuoteState.Status.SAVED || state.status == QuoteState.Status.OFFLINE ||
                pause > 0
            if (owed) {
                if (pause > 0) resumePaging(pause)
                return
            }
            publish(state.copy(older = true, pagingError = null))
            load(history.bars.first().time)
        }

        private fun load(before: Long?) {
            if (!current) return
            if (limits.remaining(provider) > 0) {
                failed(Quotes.Failure.RATE, before)
                return
            }
            val from = when {
                before != null -> null
                provider == Instrument.YAHOO -> refresh.start(state.history, now)
                joining != null -> state.history?.bars?.last()?.time
                else -> null
            }
            val url = try {
                if (miniature && before == null && from == null) Quotes.preview(series, now)
                else Quotes.page(series, now, before, from)
            } catch (e: Quotes.Rejected) {
                failed(e.problem, before)
                return
            }
            val request = Request.Builder().url(url).header("Accept", "application/json").build()
            val pending = http.newCall(request)
            if (before == null) active = pending else prior = pending
            // A stream that is lost takes the page it waited for along.
            fun awaited() = current && pending === (if (before == null) active else prior)
            pending.enqueue(object : Callback {
                override fun onFailure(call: Call, e: IOException) = runLater {
                    if (awaited()) failed(Quotes.Failure.NETWORK, before)
                }

                override fun onResponse(call: Call, response: Response) {
                    note(response)
                    if (!current) {
                        response.close()
                        return
                    }
                    try {
                        val page = response.use {
                            if (!it.isSuccessful) throw Quotes.Rejected(httpError(it.code, before != null))
                            val source = it.body?.source() ?: throw Quotes.Rejected(Quotes.Failure.EMPTY)
                            if (source.request(MAX_BYTES + 1L)) throw Quotes.Rejected(Quotes.Failure.PROVIDER)
                            Quotes.read(series, source.readUtf8(), now, before)
                        }
                        runLater { if (awaited()) loaded(page, before, from) }
                    } catch (e: Quotes.Rejected) {
                        runLater { if (awaited()) failed(e.problem, before, from) }
                    } catch (_: IOException) {
                        runLater { if (awaited()) failed(Quotes.Failure.NETWORK, before) }
                    } catch (_: JSONException) {
                        runLater { if (awaited()) failed(Quotes.Failure.PROVIDER, before) }
                    } catch (_: IllegalArgumentException) {
                        runLater { if (awaited()) failed(Quotes.Failure.PROVIDER, before) }
                    }
                }
            })
        }

        private fun note(response: Response) {
            if (httpError(response.code, false) == Quotes.Failure.RATE) {
                limits.refused(provider, retryAfter(response, timing.clock()))
            } else if (response.isSuccessful) limits.answered(provider)
        }

        private fun failed(problem: Quotes.Failure, before: Long?, from: Long? = null) {
            if (before != null) {
                prior = null
                oldest = problem == Quotes.Failure.OLDEST || problem == Quotes.Failure.SYMBOL
                pagingRetryAt = now + if (problem == Quotes.Failure.RATE) limits.remaining(provider) / 1000 + 1 else pagingPause
                publish(state.copy(older = false, pagingError = if (oldest) null else problem))
                return
            }
            active?.cancel()
            active = null
            if (provider == Instrument.YAHOO && from != null && (problem == Quotes.Failure.EMPTY || problem == Quotes.Failure.SYMBOL)) {
                // The complete page showed this symbol. The short request found nothing in it.
                refresh.unusable(now)
                refreshed(state.history)
                return
            }
            refresh.failed()
            ws?.cancel()
            ws = null
            joining = null
            publish(state.copy(status = QuoteState.Status.OFFLINE, problem = problem))
            val delay = when (problem) {
                Quotes.Failure.SYMBOL, Quotes.Failure.DENIED, Quotes.Failure.UNSUPPORTED -> return
                Quotes.Failure.RATE -> limits.turn(provider)
                else -> {
                    val pause = (2000L shl retries).coerceAtMost(90_000L)
                    retries = (retries + 1).coerceAtMost(6)
                    // Charts that lost one connection together do not come back together.
                    pause + timing.random.nextLong(pause / 2)
                }
            }
            // Reload the newest page after every disconnect to fill missed bars.
            after(delay) { load(null) }
        }

        private fun refreshed(history: History?) {
            publish(state.copy(history = history, status = QuoteState.Status.DELAYED, problem = null))
            retries = 0
            after(refresh.pause() * 1000) { load(null) }
        }

        private fun loaded(answer: Quotes.Page, before: Long?, from: Long?) {
            val page = answer.history
            val existing = state.history
            if (before != null) {
                prior = null
                if (existing == null || existing.bars.first().time != before) {
                    publish(state.copy(older = false))
                    return
                }
                val updated = Quotes.merge(existing, page, true)
                if (updated.bars.first().time >= before) oldest = true
                publish(state.copy(history = updated, older = false, pagingError = null))
                return
            }
            active = null
            answeredAt = now
            val streaming = provider == Instrument.BINANCE
            val updated = when {
                // Nothing of a short answer that does not fit is shown.
                !streaming && from != null && existing != null ->
                    refresh.merge(existing, answer, from, now) ?: return load(null)
                existing == null || from == null && existing.bars.last().time < page.bars.first().time -> page
                miniature && from == null -> page
                else -> Quotes.merge(existing, page, false)
            }
            val ticks = joining
            if (!streaming) {
                if (from == null) refresh.complete(answer, now)
                refreshed(updated)
            } else if (ticks == null) {
                // A miniature that shows its last answer goes on doing so until the stream is there.
                val shown = if (miniature && state.status == QuoteState.Status.DELAYED) state.status else QuoteState.Status.REFRESHING
                publish(state.copy(history = updated, status = shown, problem = null))
                openStream()
            } else {
                joining = null
                val joined = ticks.values.fold(updated) { history, tick ->
                    val last = history.bars.last()
                    // Volume only grows within a candle: the one with less of it is the older word.
                    if (tick.time == last.time && (tick.volume ?: 0.0) < (last.volume ?: 0.0)) history else history.tick(tick, now)
                }
                publish(state.copy(history = joined, status = QuoteState.Status.STREAMING, problem = null))
            }
            save(state.history!!)
            if (owed) more()
        }

        private fun save(history: History) {
            if (miniature) return
            changed = true
            if (history.asOf - lastWrite >= 30) {
                cache.write(history)
                lastWrite = history.asOf
            }
        }

        // A quiet pair can go minutes without a trade, so silence is not a fault.
        // The client's pings find a dead connection and report it as a failure.
        private fun openStream() {
            joining = null
            val request = Request.Builder().url(Quotes.stream(series)).build()
            ws = http.newWebSocket(request, object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) = runLater {
                    if (!current || ws !== webSocket) return@runLater
                    // A server that accepts and then drops keeps its longer pauses.
                    // Its first candle proves nothing, so only time clears them.
                    after(45_000) { retries = 0 }
                    // The stream says nothing of the time before it opened, in which the last candle can have
                    // closed and others passed. Only with those read too is the chart up to date.
                    joining = java.util.TreeMap()
                    load(null)
                }

                override fun onMessage(webSocket: WebSocket, text: String) = runLater {
                    if (!current || ws !== webSocket) return@runLater
                    val tick = try { Quotes.tick(series, text) } catch (_: JSONException) { null }
                    if (tick == null) return@runLater
                    joining?.let {
                        it[tick.time] = tick
                        return@runLater
                    }
                    val history = state.history ?: return@runLater
                    if (tick.time < history.bars.last().time) return@runLater
                    val next = history.tick(tick, now)
                    if (next !== history || state.status != QuoteState.Status.STREAMING) {
                        publish(state.copy(history = next, status = QuoteState.Status.STREAMING))
                        save(next)
                    }
                }

                override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                    webSocket.close(1000, null)
                    dropped(webSocket, Quotes.Failure.NETWORK)
                }

                override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                    response?.let(::note)
                    dropped(webSocket, response?.let { httpError(it.code, false) } ?: Quotes.Failure.NETWORK)
                }

                private fun dropped(webSocket: WebSocket, problem: Quotes.Failure) = runLater {
                    if (current && ws === webSocket) failed(problem, null)
                }
            })
        }
    }

    companion object {
        const val MAX_BYTES = 4L * 1024 * 1024

        /** Seconds. The header holds either a number or a date. */
        internal fun retryAfter(response: Response, clock: Long): Long? =
            response.header("Retry-After")?.trim()?.toLongOrNull()
                ?: response.headers.getDate("Retry-After")?.let { (it.time - clock + 999) / 1000 }

        internal fun httpError(code: Int, older: Boolean): Quotes.Failure = when (code) {
            401, 403, 451 -> Quotes.Failure.DENIED
            418, 429 -> Quotes.Failure.RATE
            400, 404, 422 -> if (older) Quotes.Failure.OLDEST else Quotes.Failure.SYMBOL
            else -> Quotes.Failure.PROVIDER
        }
    }
}
