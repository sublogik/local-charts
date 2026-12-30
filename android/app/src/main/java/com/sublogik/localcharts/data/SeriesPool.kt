package com.sublogik.localcharts.data

import com.sublogik.localcharts.model.ChartLayout
import com.sublogik.localcharts.model.Series

/** Charts that come from the user's PC. They share one connection, so they are told of together. */
internal interface LinkedCharts {
    /** Called on the main thread. */
    var sink: (QuoteState) -> Unit
    /** With [small] these are rows of a list, which may be more than the PC follows at once. */
    fun display(series: List<Series>, force: Boolean, small: Boolean)
    fun older(series: Series)
}

/** A visible chart owns one lease on its provider series. Repeated tiles
 * and the focused view share one feed. Changing density or activity does
 * not restart an unchanged connection. */
internal class SeriesPool(
    private val linked: LinkedCharts? = null,
    private val preview: (() -> ChartSession)? = null,
    private val create: () -> ChartSession
) : AutoCloseable {
    private val active = mutableMapOf<String, ChartSession>()
    private val miniatures = mutableMapOf<String, ChartSession>()
    private var spare: ChartSession? = null
    private var listener: ((QuoteState) -> Unit)? = null

    private var shared: List<Series> = emptyList()

    init { linked?.sink = { state -> if (state.series in shared) listener?.invoke(state) } }

    /** Lets go of the phone's own feeds. The PC's stays a moment: the link ends it by itself. */
    fun rest() {
        direct(emptyMap(), false)
        showPreviews(emptyMap(), false)
    }

    fun display(series: Collection<Series>, force: Boolean = false, small: Boolean = false, deliver: (QuoteState) -> Unit) {
        val wanted = if (small) visiblePreviews(series) else series.associateBy { it.key }
        require(small || wanted.size <= ChartLayout.PAGE)
        detach()
        listener = deliver
        val (far, near) = wanted.values.partition { it.instrument.linked }
        if (linked != null) {
            shared = far
            linked.display(far, force, small)
        }
        val sources = near.associateBy { it.key }
        direct(if (small) emptyMap() else sources, force)
        showPreviews(if (small) sources else emptyMap(), force)
    }

    private fun showPreviews(wanted: Map<String, Series>, force: Boolean) {
        for (key in miniatures.keys - wanted.keys) miniatures.remove(key)?.close()
        for ((key, series) in wanted) {
            val session = miniatures.getOrPut(key) { checkNotNull(preview).invoke() }
            session.show(series, force)
            session.listener = { state -> if (state.series.key == key) listener?.invoke(state) }
        }
    }

    private fun direct(wanted: Map<String, Series>, force: Boolean) {
        val idle = (active.keys - wanted.keys).mapNotNull(active::remove).toMutableList()
        if (wanted.isEmpty() && idle.isEmpty()) return
        spare?.let(idle::add)
        spare = null
        for ((key, next) in wanted) {
            val session = active.getOrPut(key) { idle.removeLastOrNull() ?: create() }
            session.show(next, force)
            session.listener = { state ->
                if (state.series.key == key) listener?.invoke(state)
            }
        }
        // Keep a single warm history cache between visits, with no network or timers.
        if (wanted.isEmpty()) spare = idle.removeFirstOrNull()?.apply { show(null) }
        idle.forEach { it.close() }
    }

    fun older(series: Series) {
        if (series.instrument.linked) linked?.older(series) else active[series.key]?.loadOlder(series)
    }

    fun detach() {
        listener = null
        active.values.forEach { it.listener = null }
        miniatures.values.forEach { it.listener = null }
    }

    override fun close() {
        detach()
        active.values.forEach { it.close() }
        active.clear()
        miniatures.values.forEach { it.close() }
        miniatures.clear()
        spare?.close()
        spare = null
    }
}


/** The first rows in visual order. Those of the PC take turns within its limit, see `PcLink.turn`. */
internal fun visiblePreviews(series: Collection<Series>): Map<String, Series> = buildMap {
    for (item in series) {
        if (!item.instrument.charted || containsKey(item.key)) continue
        put(item.key, item)
        if (size == 24) break
    }
}
