package com.sublogik.localcharts.data

import com.sublogik.localcharts.model.Series
import okhttp3.OkHttpClient

/** Retained across a configuration change. The Activity detaches before destruction.
 * A real background event releases the socket immediately. */
class ChartSession internal constructor(cache: PreviewCache, client: OkHttpClient, shared: Timing?) : AutoCloseable {
    constructor(cache: PreviewCache, client: OkHttpClient) : this(cache, client, null)
    var listener: ((QuoteState) -> Unit)? = null
        set(value) {
            field = value
            if (value != null) last?.let(value)
        }
    private var last: QuoteState? = null
    private var subscribed: Series? = null
    private val feed = Feed(cache, client, ProviderLimits.shared, shared ?: Timing(), miniature = shared != null) { state ->
        if (state.series == subscribed) {
            last = state
            listener?.invoke(state)
        }
    }

    fun show(series: Series?, force: Boolean = false) {
        if (!force && subscribed == series) return
        if (last?.series != series) last = null
        subscribed = series
        if (series == null) feed.stop() else feed.start(series, again = force)
    }

    fun loadOlder(series: Series) = feed.older(series)
    internal fun awaitClosed(timeout: Long, unit: java.util.concurrent.TimeUnit) = feed.awaitClosed(timeout, unit)
    override fun close() {
        listener = null
        last = null
        subscribed = null
        feed.close()
    }
}
