package com.sublogik.localcharts.ui

import android.app.Activity
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.BaseAdapter
import android.widget.ListView
import android.widget.TextView
import androidx.core.view.isVisible
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.sync.NamedList
import java.util.Locale

/** Retained across rotation and chart visits. No Views or callbacks live here. */
internal class ScanSession {
    var origin = Page.HOME
    val scan = WatchScan()
    var listId: String? = null
        private set
    var filters = ScanFilter()
    var sort = ScanSort.CHANGE
    var descending = true
    var top = 0
    var offset = 0
    var scanned: List<Instrument>? = null

    fun carousel() = scan.results(sort, descending).map { it.series.instrument }

    fun reset() {
        scan.clear()
        scanned = null
        top = 0
        offset = 0
    }

    fun choose(id: String?) {
        if (id == listId) return
        listId = id
        reset()
    }
}

internal class ScreenerView(
    private val host: Activity, private val session: ScanSession, private val store: MobileState,
    private val open: (Instrument) -> Unit, private val back: () -> Unit,
    private val request: (Boolean) -> Unit
) {
    private val scan = session.scan
    private var lists = emptyList<NamedList>()
    private var names = emptyMap<String, String>()
    private val selected get() = lists.firstOrNull { it.id == session.listId }
    private val favorites = host.getString(R.string.sync_favorites)
    private val items get() = selected?.symbols ?: store.favorites
    private val numbers = ScanFilterText(host.resources.configuration.locales[0] ?: Locale.getDefault())
    private var appearance = store.watchAppearance.copy(last = true, change = true)
    private var matches = emptyList<QuoteState>()
    private val adapter = Results()
    private val run = host.button("") {
        if (scan.running) {
            stop()
            render()
            request(false)
        } else {
            pause()
            session.reset()
            val entries = items.toList()
            session.scanned = entries
            scan.run(entries, session.filters)
            render(restore = true)
            request(true)
        }
    }.fit(11, 15).apply { maxWidth = host.resources.displayMetrics.widthPixels / 3 }
    private val picker = control(R.drawable.lc_down, ::pickList)
    private val filters = control(R.drawable.lc_sliders) {
        host.scanFilters(session.filters, scan) { value ->
            if (session.filters != value) {
                session.filters = value
                scan.refine(value)
                session.top = 0
                session.offset = 0
                render(restore = true)
            }
        }
    }
    private val bounds = host.label(size = 13, strong = true).apply { pad(16, 4) }
    private val progress = host.label(size = 13, color = host.palette.muted).apply { pad(16, 6) }
    private val info = host.label(size = 13, color = host.palette.muted).apply { pad(16, 8) }
    private val hint = host.label(size = 15).apply { pad(16, 14) }
    private val columns = listOf(R.string.symbol, R.string.last_price, R.string.day_change)
    private val headings = host.box().apply {
        val layout = resources.configuration
        val separatePrices = layout.screenWidthDp - host.screenClass.rail >= 370 && layout.fontScale <= 1.14f
        pad(16)
        for (key in ScanSort.entries) {
            val heading = host.label(size = 13, strong = true).fit(10, 13).apply {
                gravity = Gravity.CENTER_VERTICAL or if (key == ScanSort.SYMBOL) Gravity.START else Gravity.END
                action {
                    session.descending = if (session.sort == key) !session.descending else key != ScanSort.SYMBOL
                    session.sort = key
                    session.top = 0
                    session.offset = 0
                    render(restore = true)
                }
            }
            // The two amounts stack in compact MarketRows. In that layout
            // sorting stays available as three equally sized actions.
            if (!separatePrices || key == ScanSort.SYMBOL) append(heading, 1f)
            else addView(heading, host.d(if (key == ScanSort.LAST) 76 else 78), -2)
        }
    }
    private val list = ListView(host).apply {
        divider = null
        isVerticalScrollBarEnabled = false
        addHeaderView(host.box(true).apply {
            append(bounds)
            append(info)
            append(hint)
            append(headings)
            line()
        }, null, false)
        adapter = this@ScreenerView.adapter
        setOnItemClickListener { _, view, position, _ ->
            val symbol = (view as? MarketRow)?.item
            if (symbol != null && matches.getOrNull(position - headerViewsCount)?.series?.instrument == symbol)
                open(symbol)
        }
    }
    val root = host.box(true).apply {
        append(host.box().apply {
            append(host.icon(R.drawable.lc_back, host.getString(R.string.back), back))
            append(host.label(host.getString(R.string.screener_title), 21, strong = true).fit(14, 21), 1f)
            append(run)
        })
        append(host.box().apply {
            append(picker, 1.1f)
            append(filters, 1f)
        })
        line()
        append(progress)
        append(list, 1f)
    }

    private fun control(icon: Int, click: () -> Unit) = host.label(strong = true).fit(11, 15).apply {
        pad(16)
        val glyph = host.getDrawable(icon)?.mutate()?.apply {
            setTint(host.palette.muted)
            setBounds(0, 0, host.d(17), host.d(17))
        }
        setCompoundDrawablesRelative(null, null, glyph, null)
        compoundDrawablePadding = host.d(6)
        action(click = click)
    }

    private fun pickList() {
        val sheet = BottomSheet(host, host.getString(R.string.watchlist), .82f, fitContent = true)
        fun option(id: String?, label: String) {
            sheet.body.append(host.choiceRow(label, id == session.listId) {
                sheet.close()
                if (session.listId != id) {
                    session.choose(id)
                    changed()
                }
            })
        }
        option(null, favorites)
        for (entry in lists) option(entry.id, entry.title)
        sheet.show()
    }

    private fun changed() {
        cancelCallbacks()
        render(restore = true)
        request(false)
    }

    fun show(shared: List<NamedList>, labels: Map<String, String>, restore: Boolean = false) {
        lists = shared
        names = labels
        appearance = store.watchAppearance.copy(last = true, change = true)
        val old = scan.batchId
        if (selected == null) session.choose(null)
        if (session.scanned?.let { it != items } == true) session.reset()
        if (old != scan.batchId) changed() else render(restore)
    }

    private fun criteria(): String {
        val f = session.filters
        fun range(title: Int, min: Double?, max: Double?, unit: String): String? {
            val low = numbers.display(min)
            val high = numbers.display(max)
            val value = when {
                min != null && max != null -> "$low$unit – $high$unit"
                min != null -> "≥ $low$unit"
                max != null -> "≤ $high$unit"
                else -> return null
            }
            return host.getString(title) + " " + value
        }
        return listOfNotNull(range(R.string.last_price, f.minPrice, f.maxPrice, ""),
            range(R.string.day_change, f.minChange, f.maxChange, "%")).joinToString("     ")
    }

    private fun render(restore: Boolean = false) {
        val started = session.scanned != null
        val partial = !scan.running && scan.checked < scan.total
        matches = scan.results(session.sort, session.descending)
        run.setText(if (scan.running) R.string.screener_stop else R.string.screener_run)
        run.isEnabled = started || items.isNotEmpty()
        run.setTextColor(if (run.isEnabled) host.palette.text else host.palette.muted)
        picker.text = selected?.title ?: favorites
        filters.text = host.getString(R.string.screener_filters, session.filters.count)
        bounds.text = criteria()
        bounds.isVisible = bounds.text.isNotEmpty()
        progress.isVisible = started
        progress.text = host.getString(R.string.screener_progress, matches.size, scan.checked, scan.total)
        info.text = listOfNotNull(
            if (partial) host.getString(R.string.screener_partial) else null,
            if (scan.skipped > 0) host.getString(R.string.screener_skipped, scan.skipped) else null,
            host.getString(R.string.screener_delayed)
        ).joinToString("\n")
        val message = when {
            !run.isEnabled -> R.string.screener_empty
            !started -> R.string.screener_start
            !scan.running && !partial && matches.isEmpty() && scan.skipped < scan.total -> R.string.screener_none
            else -> null
        }
        hint.isVisible = message != null
        if (message != null) hint.setText(message)
        headings.isVisible = started && (scan.running || matches.isNotEmpty())
        for (key in ScanSort.entries) {
            val heading = headings.getChildAt(key.ordinal) as TextView
            val name = host.getString(columns[key.ordinal])
            val order = if (session.descending) R.string.screener_descending else R.string.screener_ascending
            heading.isSelected = session.sort == key
            heading.setTextColor(if (heading.isSelected) host.palette.text else host.palette.muted)
            heading.text = if (!heading.isSelected) name else name + if (session.descending) " ↓" else " ↑"
            heading.contentDescription = if (!heading.isSelected) name else host.getString(order, name)
        }
        adapter.notifyDataSetChanged()
        if (restore) list.setSelectionFromTop(session.top, session.offset)
    }

    private var activeBatch = -1L
    private val update = Runnable {
        render()
        if (activeBatch != scan.batchId) request(scan.running)
    }
    private val deadline = Runnable {
        if (scan.running && activeBatch == scan.batchId) {
            scan.timeout()
            root.removeCallbacks(update)
            update.run()
        }
    }

    fun sources(): List<Series> {
        if (activeBatch != scan.batchId) {
            root.removeCallbacks(deadline)
            activeBatch = scan.batchId
            if (scan.running) root.postDelayed(deadline, scan.deadlineMillis())
        }
        return scan.sources()
    }

    fun data(state: QuoteState) {
        if (activeBatch != scan.batchId || !scan.accept(state)) return
        // display() may answer synchronously. Coalesce those updates, but never
        // wait for a slow final listing before showing the others.
        if (activeBatch != scan.batchId) root.removeCallbacks(deadline)
        root.removeCallbacks(update)
        root.postOnAnimation(update)
    }

    private fun cancelCallbacks() {
        activeBatch = -1L
        root.removeCallbacks(deadline)
        root.removeCallbacks(update)
    }

    fun pause() {
        cancelCallbacks()
        if (list.childCount > 0) {
            session.top = list.firstVisiblePosition
            session.offset = list.getChildAt(0).top
        }
    }

    fun stop() {
        pause()
        if (scan.running) scan.stop()
    }

    private inner class Results : BaseAdapter() {
        override fun getCount() = matches.size
        override fun getItem(position: Int) = matches[position]
        override fun getItemId(position: Int) = position.toLong()
        override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
            val quote = getItem(position)
            val item = quote.series.instrument
            return (convertView as? MarketRow ?: MarketRow(host)).apply {
                bind(item, (selected?.names ?: names)[item.key], quote, appearance = appearance, snapshot = true)
            }
        }
    }
}
