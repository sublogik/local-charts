package com.sublogik.localcharts.ui

import android.content.Context
import android.widget.AbsListView
import android.widget.ListView
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.visiblePreviews
import com.sublogik.localcharts.model.Series

/** Wait for a scroll to settle before leasing feeds. Repaint only attached rows.
 * A filtered/reordered list can change the symbols without changing indices. */
@android.annotation.SuppressLint("ViewConstructor") // Requires the adapter's source and demand callbacks.
internal class PreviewList(
    host: Context, private val at: (Int) -> List<Series>, private val changed: () -> Unit
) : ListView(host), AbsListView.OnScrollListener {
    private var active = false
    private var wanted = emptyList<Series>()
    private val quotes = mutableMapOf<String, QuoteState>()
    private val settle = Runnable { if (active && visible() != wanted) changed() }

    init { isVerticalScrollBarEnabled = false; setOnScrollListener(this) }

    fun quote(series: Series?) = series?.key?.let(quotes::get)

    private fun rows() = buildList {
        for (i in firstVisiblePosition..minOf(lastVisiblePosition, count - 1)) {
            if (i >= 0) addAll(at(i))
        }
    }

    private fun visible(rows: List<Series> = rows()) = visiblePreviews(rows).values.toList()

    fun sources(): List<Series> {
        active = true
        val rows = rows()
        wanted = visible(rows)
        val keys = wanted.mapTo(mutableSetOf()) { it.key }
        // Scrolling upward can push a still-attached cell past the PC or total cap.
        // Retiring just the subscription would leave the old price on that cell.
        val retired = rows.any { it.key !in keys && it.key in quotes }
        quotes.keys.retainAll(keys)
        if (retired) invalidateViews()
        return wanted
    }

    fun accept(event: QuoteState, update: (android.view.View) -> Unit) {
        if (event.series !in wanted || quotes[event.series.key] === event) return
        quotes[event.series.key] = event
        for (i in 0 until childCount) update(getChildAt(i))
    }

    fun pause() {
        active = false
        removeCallbacks(settle)
        wanted = emptyList()
        if (quotes.isNotEmpty()) {
            quotes.clear()
            invalidateViews()
        }
    }

    fun schedule() {
        if (!active) return
        removeCallbacks(settle)
        postDelayed(settle, 140)
    }

    override fun onScroll(view: AbsListView, first: Int, visible: Int, total: Int) = schedule()
    override fun onScrollStateChanged(view: AbsListView, state: Int) {
        if (state == AbsListView.OnScrollListener.SCROLL_STATE_IDLE) schedule() else removeCallbacks(settle)
    }
}
