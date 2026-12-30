package com.sublogik.localcharts.ui

import android.app.Activity
import android.graphics.Rect
import android.view.View
import android.widget.LinearLayout
import com.sublogik.localcharts.MainActivity
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.visiblePreviews
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Series

/** A sheet temporarily owns display demand. On dismissal the underlying tab gets it back.
 * A watchlist result and a PC result with the same ticker are distinct instruments. */
internal class SearchPreview(
    private val host: Activity, private val sheet: BottomSheet, private val store: MobileState,
    private val actionTitle: Int
) {
    private val main = host as? MainActivity
    private val bounds = Rect()
    private val results = linkedMapOf<Series, Pair<View, (QuoteState?) -> Unit>>()
    private var wanted = emptySet<Series>()
    private var closed = false
    private val update = Runnable {
        if (closed) return@Runnable
        val visible = results.filterValues { (view, _) -> view.isShown && view.getLocalVisibleRect(bounds) }
        val next = visiblePreviews(visible.keys).values.toSet()
        if (next == wanted) return@Runnable
        for (old in wanted - next) results[old]?.second?.invoke(null)
        wanted = next
        main?.preview(MainActivity.SearchDemand(next.toList()) { state ->
            if (!closed && state.series in wanted) results[state.series]?.second?.invoke(state)
        })
    }

    init {
        sheet.onScroll { schedule() }
        sheet.body.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> schedule() }
    }

    private fun schedule() {
        sheet.body.removeCallbacks(update)
        if (!closed) sheet.body.postDelayed(update, 200)
    }

    fun reset() {
        if (closed) return
        wanted = emptySet()
        results.clear()
        main?.preview(MainActivity.SearchDemand(emptyList()) {})
        sheet.top()
        schedule()
    }

    fun close() {
        if (closed) return
        closed = true
        sheet.body.removeCallbacks(update)
        results.clear()
        main?.preview(null)
    }

    fun best(item: Instrument, detail: String? = null, open: () -> Unit) = with(host) {
        val name = label(detail ?: feedLabel(item.feed), 12, palette.muted)
        val chart = Overview(host, compact = true)
        val card = box(true).apply {
            background = plate(palette.base, 17, palette.edge)
            pad(14, 12)
            append(box().apply {
                append(mark(item.ticker))
                append(box(true).apply {
                    pad(9)
                    append(label(item.ticker, 16, strong = true).single())
                    append(name)
                }, 1f)
                if (actionTitle == R.string.open_chart) {
                    val star = icon(R.drawable.lc_star, getString(R.string.add_watch)) {}
                    fun updateStar() {
                        val on = item in store.favorites
                        star.isSelected = on
                        star.setImageResource(if (on) R.drawable.lc_star_on else R.drawable.lc_star)
                        star.contentDescription = getString(if (on) R.string.remove_watch else R.string.add_watch)
                        star.tooltipText = star.contentDescription
                    }
                    star.setOnClickListener {
                        if (item in store.favorites) store.favorites = store.favorites - item
                        else if (!store.addFavorites(listOf(item))) {
                            android.widget.Toast.makeText(host, R.string.sync_full, android.widget.Toast.LENGTH_LONG).show()
                        }
                        updateStar()
                    }
                    updateStar()
                    append(star)
                }
            })
            append(chart)
            append(button(getString(actionTitle), primary = true, click = open).apply {
                typeface = context.inter(strong = true)
                background = surface(palette.pill, 11)
            })
        }
        sheet.body.addView(lift(card), LinearLayout.LayoutParams(-1, -2).apply {
            marginStart = d(8)
            marginEnd = d(8)
            topMargin = d(10)
        })
        results[item.intraday()] = card to { state ->
            val history = state?.previewHistory()
            name.text = detail ?: listOfNotNull(history?.name, history?.venue?.takeIf { it.isNotBlank() }
                ?: feedLabel(item.feed)).joinToString(" · ")
            chart.bind(state)
        }
    }

    fun row(item: Instrument, open: () -> Unit) = with(host) {
        val row = MarketRow(host).apply {
            bind(item, null, null)
            action(click = open)
        }
        sheet.body.append(row)
        sheet.body.line()
        results[item.intraday()] = row to { state -> row.bind(item, null, state) }
    }
}
