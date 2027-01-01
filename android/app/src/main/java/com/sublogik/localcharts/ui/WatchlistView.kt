package com.sublogik.localcharts.ui

import android.app.Activity
import android.app.AlertDialog
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.InputMethodManager
import android.widget.BaseAdapter
import android.widget.LinearLayout
import androidx.core.view.isVisible
import androidx.core.graphics.drawable.toDrawable
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.WatchAppearance
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.link.Phase
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.sync.ListChange
import com.sublogik.localcharts.sync.NamedList

/** The filtered list and the selection are independent so multi-editing survives
 * clearing a filter. Only the rows on screen own Views. */
internal class WatchlistView(
    private val activity: Activity, private val store: MobileState, private val pc: PcCharts,
    private val addPc: () -> Unit,
    private val open: (Instrument) -> Unit
) {
    private val titleBar = activity.box()
    var screenList: (String?) -> Unit = {}
    var editList: ((ListChange) -> Unit)? = null
    private val scan = activity.icon(R.drawable.lc_screener, activity.getString(R.string.screener_title)) {
        screenList(listId)
    }
    val root: LinearLayout = object : LinearLayout(activity) {
        init { orientation = VERTICAL }

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            // With a landscape keyboard keep the filter and the results together.
            val available = MeasureSpec.getSize(heightMeasureSpec)
            val editing = filterBar.isVisible && available < activity.d(278)
            titleBar.isVisible = !editing
            controls.isVisible = selecting && (!editing || available >= activity.d(204))
            note.isVisible = !editing && selectedList?.let { it.tag == null } == true && !selecting
            columns.isVisible = !editing && !selecting && visible.isNotEmpty() && !activity.compactHeight &&
                resources.configuration.screenWidthDp - activity.screenClass.rail >= 370 &&
                resources.configuration.fontScale <= 1.14f
            super.onMeasure(widthMeasureSpec, heightMeasureSpec)
        }
    }
    /** Keep identity across configuration changes. Never restore selections by position. */
    class Selection(val list: String?, val symbols: Set<Instrument>)
    val selection get() = if (selecting) Selection(listId, marked.toSet()) else null
    private var pending: android.os.Bundle? = null
    private var shared: List<NamedList> = emptyList()
    private var names: Map<String, String> = emptyMap()
    private var listId: String? = null
    private val selectedList get() = shared.firstOrNull { it.id == listId }
    fun carousel(lists: List<NamedList>): List<Instrument> =
        lists.firstOrNull { it.id == listId }?.symbols ?: store.favorites

    private val heading = activity.pageTitle(activity.getString(R.string.watchlist))
    private val note = activity.description(activity.getString(R.string.sync_blocked))
    private val tabBar = activity.box().apply { pad(12) }
    private val columns = activity.box()
    private var appearance = store.watchAppearance
    private var lastTabs: Pair<List<String>, Int>? = null
    private lateinit var addButton: View
    private val select = activity.icon(R.drawable.lc_select, activity.getString(R.string.select)) {
        pending = null
        selecting = !selecting
        marked.clear()
        update()
    }
    private val filter = activity.field(activity.getString(R.string.filter_watchlist))
    private val filterBar = activity.box().apply {
        pad(12, 5)
        append(filter, 1f)
        append(activity.icon(R.drawable.lc_close, activity.getString(R.string.close_label)) { toggleFilter() })
        isVisible = false
    }
    private val filterAction = activity.icon(R.drawable.lc_filter, activity.getString(R.string.filter_watchlist), ::toggleFilter)
    private val controls = activity.box()
    private val all: android.widget.TextView = activity.button("") {
        if (visible.all { it in marked }) marked.removeAll(visible.toSet()) else marked.addAll(visible)
        update()
    }
    private val favorite = activity.icon(R.drawable.lc_star, activity.getString(R.string.sync_add)) {
        if (marked.isNotEmpty() && selectedList != null) {
            if (store.addFavorites(rows.filter { it in marked })) choose(null) else showFull()
        }
    }
    private val remove: android.widget.TextView = activity.button(activity.getString(R.string.remove)) {
        if (marked.isEmpty()) return@button
        val victims = marked.toSet()
        val source = selectedList
        if (listId != null && source == null) return@button
        AlertDialog.Builder(activity)
            .setTitle(activity.getString(R.string.list_title_count, activity.getString(R.string.remove), victims.size))
            .setMessage(R.string.remove_selected)
            .setNegativeButton(R.string.cancel, null)
            .setPositiveButton(R.string.remove) { _, _ ->
                if (source != null) {
                    editList?.invoke(ListChange(source, remove = victims))
                } else {
                    store.favorites = store.favorites.filterNot { it in victims }
                }
                if (listId != source?.id) return@setPositiveButton
                marked.clear()
                selecting = false
                refresh()
            }.show()
    }
    var compare: ((List<Instrument>) -> Unit)? = null
    private val charts = activity.button(activity.getString(R.string.layout_open)) {
        if (marked.size > com.sublogik.localcharts.model.ChartLayout.MAX_CHARTS) {
            android.widget.Toast.makeText(activity, R.string.layout_count, android.widget.Toast.LENGTH_LONG).show()
        } else if (marked.isNotEmpty()) compare?.invoke(rows.filter { it in marked })
    }
    private val blank = activity.description("")
    private val adapter = Symbols()
    var demand: () -> Unit = {}
    private val list = PreviewList(activity, { listOfNotNull(visible.getOrNull(it)?.intraday()) }, { demand() }).apply {
        id = R.id.watchlist_scroll
    }
    private var selecting = false
    private val marked = mutableSetOf<Instrument>()
    private var rows = emptyList<Instrument>()
    private var visible = emptyList<Instrument>()
    private var current: Instrument? = null

    init {
        with(activity) {
            root.append(titleBar.apply {
                append(heading.fit(14, 26), 1f)
                append(scan)
                append(select)
                append(filterAction)
                addButton = icon(R.drawable.lc_plus, getString(R.string.add_symbol)) {
                    val destination = selectedList
                    if (listId != null && destination == null) return@icon
                    val title = if (destination == null) R.string.add_symbol else R.string.add_watch
                    showSearch(store, pc, title = title, addPc = addPc) {
                        if (destination != null) {
                            editList?.invoke(ListChange(destination, add = listOf(it)))
                            if (listId == destination.id) filter.text.clear()
                            return@showSearch
                        }
                        if (!store.addFavorites(listOf(it))) {
                            showFull()
                            return@showSearch
                        }
                        filter.text.clear()
                        refresh()
                        list.setSelection(rows.indexOf(it))
                    }
                }
                append(addButton)
            })
            root.append(tabBar)
            root.line()
            root.append(note)
            root.append(filterBar)
            controls.append(all, 1f)
            val weight = if (narrowActions) 0f else 1f
            controls.append(charts, weight)
            controls.append(favorite)
            controls.append(remove, weight)
            root.append(controls)
            root.append(columns.apply {
                minimumHeight = d(35)
                pad(16, 4)
                fun column(text: String, width: Int, align: Int) {
                    val title = label(text, 12, palette.muted).apply { gravity = align }
                    addView(title, LinearLayout.LayoutParams(d(width), -2, if (width == 0) 1f else 0f))
                }
                column(getString(R.string.symbol), 0, Gravity.START)
                column(Interval.DAY.label, 66, Gravity.CENTER)
                column(getString(R.string.last_price), 76, Gravity.END)
                column(getString(R.string.day_change), 78, Gravity.END)
            })
            showColumns()
            root.line()
            root.append(blank)
            root.append(list, 1f)
            list.divider = android.graphics.drawable.InsetDrawable(palette.line.toDrawable(), d(16), 0, d(16), 0)
            list.dividerHeight = 1
            list.adapter = adapter
            list.setOnItemClickListener { _, view, i, _ ->
                val item = (view as MarketRow).item ?: return@setOnItemClickListener
                if (item != visible.getOrNull(i)) return@setOnItemClickListener
                if (selecting) {
                    if (!marked.add(item)) marked.remove(item)
                    update()
                } else {
                    getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(filter.windowToken, 0)
                    open(item)
                }
            }
            list.setOnItemLongClickListener { _, view, i, _ ->
                val item = (view as MarketRow).item ?: return@setOnItemLongClickListener false
                if (item != visible.getOrNull(i)) return@setOnItemLongClickListener false
                pending = null
                selecting = true
                marked.add(item)
                update()
                true
            }
            filter.inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            filter.imeOptions = filter.imeOptions or android.view.inputmethod.EditorInfo.IME_FLAG_NO_EXTRACT_UI
            filter.setOnEditorActionListener { _, action, _ ->
                if (action != android.view.inputmethod.EditorInfo.IME_ACTION_SEARCH) false
                else getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(filter.windowToken, 0)
            }
            filter.changes { rebuild(it.trim()) }
            refresh()
        }
    }

    fun save(out: android.os.Bundle) {
        if (pending != null) {
            out.putAll(pending)
            return
        }
        out.putString("list", listId)
        out.putString("filter", filter.text.toString())
        out.putBoolean("filterOpen", filterBar.isVisible)
        out.putInt("watchTop", list.firstVisiblePosition)
        out.putInt("watchOffset", list.getChildAt(0)?.top ?: 0)
    }

    fun restore(
        saved: android.os.Bundle?, lists: List<NamedList>, labels: Map<String, String>, previous: Selection? = null
    ) {
        val id = saved?.getString("list")
        // On process recreation the saved workspace loads asynchronously.
        // A filter for a desktop list must never be applied to Favorites.
        if (id != null && lists.isEmpty() && store.workspace != null) {
            pending = saved
            showLists(lists, labels)
            return
        }
        listId = id
        showLists(lists, labels)
        if (saved != null && id == listId) {
            if (previous != null && previous.list == id && rows.isNotEmpty()) {
                selecting = true
                marked.addAll(previous.symbols.intersect(rows.toSet()))
            }
            filterBar.isVisible = saved.getBoolean("filterOpen")
            filter.setText(saved.getString("filter"))
            list.setSelectionFromTop(saved.getInt("watchTop"), saved.getInt("watchOffset"))
        }
    }

    fun beginSelection() {
        if (rows.isEmpty()) return
        pending = null
        selecting = true
        marked.clear()
        update()
    }

    fun cancelSelection(): Boolean {
        if (!selecting) return false
        selecting = false
        marked.clear()
        update()
        return true
    }

    private fun showFull() {
        android.widget.Toast.makeText(activity, R.string.sync_full, android.widget.Toast.LENGTH_LONG).show()
    }

    fun showLists(lists: List<NamedList>, favorites: Map<String, String> = emptyMap()) {
        val saved = pending
        if (saved != null && (lists.isNotEmpty() || store.workspace == null)) {
            pending = null
            if (lists.isNotEmpty()) return restore(saved, lists, favorites)
        }
        shared = lists
        names = favorites
        if (listId != null && selectedList == null) {
            listId = null
            selecting = false
            marked.clear()
            filter.text.clear()
        }
        refresh()
    }

    fun choose(id: String?) {
        pending = null
        listId = id
        selecting = false
        marked.clear()
        filterBar.isVisible = false
        filter.text.clear()
        refresh()
        list.setSelection(0)
    }

    private fun tabs() = with(activity) {
        val labels = listOf(getString(R.string.sync_favorites)) + shared.map { it.title }
        val selected = shared.indexOfFirst { it.id == listId } + 1
        val key = labels to selected
        if (key == lastTabs) return@with
        lastTabs = key
        tabBar.removeAllViews()
        tabBar.append(tabs(labels, selected) { choose(shared.getOrNull(it - 1)?.id) }, 1f)
        tabBar.append(icon(R.drawable.lc_sliders, getString(R.string.watch_appearance), ::editAppearance))
        tabBar.append(icon(R.drawable.lc_filter, getString(R.string.filter_watchlist), ::toggleFilter))
    }

    private fun showColumns() {
        columns.getChildAt(1).isVisible = appearance.sparks
        columns.getChildAt(2).isVisible = appearance.last
        columns.getChildAt(3).isVisible = appearance.change
    }

    private fun rename(source: NamedList) = with(activity) {
        val panel = Panel(activity, getString(R.string.watch_rename))
        val input = field(getString(R.string.watch_name)).apply {
            setText(source.title)
            setSelectAllOnFocus(true)
            contentDescription = getString(R.string.watch_name)
            imeOptions = android.view.inputmethod.EditorInfo.IME_ACTION_DONE
        }
        panel.body.pad(16, 16)
        panel.body.append(input)
        val save = button(getString(R.string.save), true) {
            val title = input.text.toString().trim()
            if (title != source.title) editList?.invoke(ListChange(source, rename = title))
            panel.close()
        }
        input.changes {
            val title = it.trim()
            save.isEnabled = title.isNotEmpty() && title.codePointCount(0, title.length) <= 200 &&
                title.none(Char::isISOControl)
            save.alpha = if (save.isEnabled) 1f else .4f
        }
        input.setOnEditorActionListener { _, action, _ ->
            action == android.view.inputmethod.EditorInfo.IME_ACTION_DONE && save.isEnabled && save.performClick()
        }
        panel.footer.pad(16, 8)
        panel.footer.append(save)
        panel.show(input)
    }

    private fun editAppearance() = with(activity) {
        val sheet = BottomSheet(activity, getString(R.string.watch_appearance), .83f, fitContent = true)
        selectedList?.takeIf { it.tag != null && editList != null }?.let { source ->
            sheet.body.append(row(getString(R.string.watch_rename), source.title) {
                sheet.close()
                rename(source)
            })
            sheet.body.line()
        }
        val example = visible.getOrNull(list.firstVisiblePosition) ?: visible.firstOrNull()
        val preview = example?.let { item ->
            MarketRow(activity).also { row ->
                bind(row, item)
                sheet.body.append(row)
                sheet.body.line()
            }
        }
        fun save(next: WatchAppearance) {
            if (appearance == next) return
            appearance = next
            store.watchAppearance = next
            showColumns()
            if (example != null && preview != null) bind(preview, example)
            adapter.notifyDataSetChanged()
        }
        val options = box(true).apply { pad(16, 4) }
        sheet.body.append(options)
        fun rows() {
            options.removeAllViews()
            fun option(title: Int, value: Boolean, update: (Boolean) -> WatchAppearance) {
                options.append(toggle(getString(title), value) { save(update(it)) })
            }
            option(R.string.watch_logos, appearance.logos) { appearance.copy(logos = it) }
            option(R.string.watch_names, appearance.names) { appearance.copy(names = it) }
            option(R.string.watch_sparks, appearance.sparks) { appearance.copy(sparks = it) }
            option(R.string.watch_last_price, appearance.last) { appearance.copy(last = it) }
            option(R.string.watch_day_change, appearance.change) { appearance.copy(change = it) }
        }
        rows()
        sheet.body.line()
        sheet.body.append(label(getString(R.string.restore), 14, palette.muted).apply {
            gravity = Gravity.CENTER
            action { save(WatchAppearance()); rows() }
        })
        sheet.show()
    }

    private fun toggleFilter(): Unit = with(activity) {
        pending = null
        val keyboard = getSystemService(InputMethodManager::class.java)
        filterBar.isVisible = !filterBar.isVisible
        if (filterBar.isVisible) {
            filter.requestFocus()
            filter.post { keyboard.showSoftInput(filter, InputMethodManager.SHOW_IMPLICIT) }
        } else {
            keyboard.hideSoftInputFromWindow(filter.windowToken, 0)
            filter.text.clear()
        }
        update()
    }

    fun sources() = list.sources()
    fun pause() = list.pause()
    fun data(event: QuoteState) = list.accept(event) { child ->
        val row = child as MarketRow
        if (row.item == event.series.instrument) bind(row, event.series.instrument)
    }

    fun refresh() {
        rows = selectedList?.symbols ?: store.favorites
        current = store.current?.instrument
        marked.retainAll(rows.toSet())
        if (rows.isEmpty()) selecting = false
        rebuild(filter.text.toString().trim())
    }

    private fun rebuild(query: String) {
        visible = if (query.isBlank()) rows else rows.filter {
            it.key.contains(query, true) || feedLabel(it.feed).contains(query, true) ||
                name(it)?.contains(query, true) == true
        }
        update()
    }

    /** What the list calls it, else what the PC's search did. */
    private fun name(item: Instrument): String? = (selectedList?.names ?: names)[item.key]
        ?: if (item.linked) pc.names[item.symbol]?.name?.takeIf { it.isNotBlank() && it != item.ticker } else null

    private fun update(): Unit = with(activity) {
        val remote = selectedList != null
        tabs()
        tabBar.isVisible = !selecting && !filterBar.isVisible
        filterAction.isVisible = selecting && !filterBar.isVisible
        scan.isVisible = !selecting
        val editable = listId == null || (selectedList?.tag != null && editList != null)
        addButton.isVisible = editable && !selecting
        heading.text = if (selecting) getString(R.string.edit_counts, marked.size) else getString(R.string.watchlist)
        select.setImageResource(if (selecting) R.drawable.lc_check else R.drawable.lc_select)
        select.contentDescription = getString(if (selecting) R.string.done else R.string.select)
        select.tooltipText = select.contentDescription
        select.visibility = if (rows.isEmpty()) View.GONE else View.VISIBLE
        blank.visibility = if (visible.isEmpty()) View.VISIBLE else View.GONE
        blank.text = getString(when {
            rows.isNotEmpty() -> R.string.no_results
            remote -> R.string.sync_no_symbols
            else -> R.string.empty_watchlist
        })
        all.text = getString(if (visible.isNotEmpty() && visible.all { it in marked }) R.string.deselect else R.string.select_all)
        all.isEnabled = visible.isNotEmpty()
        charts.isEnabled = marked.isNotEmpty()
        charts.actionLabel(R.string.layout_open, R.drawable.lc_grid, if (charts.isEnabled) palette.text else palette.muted)
        favorite.isVisible = remote
        favorite.isEnabled = marked.isNotEmpty()
        favorite.alpha = if (favorite.isEnabled) 1f else .4f
        remove.isVisible = editable
        remove.isEnabled = marked.isNotEmpty() && editable
        remove.actionLabel(R.string.remove, R.drawable.lc_remove,
            if (remove.isEnabled) palette.negative else palette.muted)
        root.requestLayout()
        adapter.notifyDataSetChanged()
        list.schedule()
    }

    private fun bind(row: MarketRow, item: Instrument) {
        val fallback = when {
            item.linked && pc.view.phase == Phase.UNPAIRED -> activity.getString(R.string.say_unpaired)
            item.contract?.exchange != null -> activity.getString(R.string.format_details, "IBKR", item.contract?.exchange)
            else -> feedLabel(item.feed)
        }
        val highlighted = if (selecting) item in marked else item == current
        val quote = list.quote(item.intraday()) ?: if (item.linked && pc.view.phase == Phase.UNPAIRED)
            QuoteState(item.intraday(), note = Note(Say.UNPAIRED)) else null
        row.bind(item, name(item), quote, fallback, selecting, highlighted, appearance)
    }

    private inner class Symbols : BaseAdapter() {
        override fun getCount() = visible.size
        override fun getItem(index: Int) = visible[index]
        override fun getItemId(index: Int) = index.toLong()
        override fun getView(index: Int, reusable: View?, parent: ViewGroup): View {
            val row = reusable as? MarketRow ?: MarketRow(parent.context)
            bind(row, visible[index])
            return row
        }
    }
}
