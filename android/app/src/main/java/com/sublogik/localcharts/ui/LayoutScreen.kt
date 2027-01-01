package com.sublogik.localcharts.ui

import android.app.Activity
import android.app.AlertDialog
import android.text.InputFilter
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.core.view.isNotEmpty
import androidx.core.view.isVisible
import android.view.ViewGroup
import android.widget.BaseAdapter
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.LayoutChartRef
import com.sublogik.localcharts.data.LayoutLibrary
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.model.ChartLayout
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.LayoutSlot
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.sync.LayoutChange
import com.sublogik.localcharts.sync.LayoutVersion
import com.sublogik.localcharts.sync.WorkspaceLayout

internal class LayoutScreen(
    private val host: Activity, private val store: MobileState, private val library: LayoutLibrary,
    private val pc: PcCharts, private val addPc: () -> Unit,
    private val connect: () -> Unit, private val chooseWatchlist: () -> Unit,
    private val openChart: (Series, LayoutChartRef?) -> Unit, private val refresh: () -> Unit
) {
    var layoutVersions: () -> Map<String, LayoutVersion> = { emptyMap() }
    var editLayout: ((LayoutChange, () -> Unit) -> Unit)? = null
    val root = host.box(true)
    private val header = host.box(true)
    private val body = host.box(true)
    private val scroller = host.scroll(body).apply { id = R.id.layouts_scroll; isFillViewport = true }
    private val tiles = linkedMapOf<Int, ChartTile>()
    private var desktop: List<ChartLayout> = emptyList()
    private var paired = false
    private var onDesktop = false
    private var cards = emptyList<ChartLayout>()
    private val catalog = PreviewList(host, { index ->
        cards.getOrNull(index)?.slots?.take(LayoutCard.PREVIEW)?.mapNotNull { it.series }.orEmpty()
    }, refresh).apply {
        divider = null
        isVerticalScrollBarEnabled = false
        setPadding(0, host.d(5), 0, host.d(8))
        clipToPadding = false
    }

    init {
        root.append(header)
        root.line()
        root.append(scroller, 1f)
        root.append(catalog, 1f)
    }

    fun syncChanged(shared: List<ChartLayout>, enabled: Boolean) {
        if (!enabled && library.synced) {
            library.open(null)
            desktop = emptyList()
            paired = false
            rebuild()
            return
        }
        val current = library.current
        if (shared == desktop && paired == enabled) return
        desktop = shared
        paired = enabled
        if (current == null) {
            rebuild()
        } else if (library.synced) {
            val updated = shared.find { it.id == current.id }
            if (updated == null) {
                library.open(null)
            } else if (updated != current) {
                library.syncUpdate(updated)
            }
            rebuild()
        }
    }

    fun sources() = if (library.current == null) catalog.sources() else tiles.values.mapNotNull { it.slot.series }

    fun pause() = catalog.pause()

    fun data(event: QuoteState) {
        if (library.current == null) catalog.accept(event) { (it as? LayoutCard)?.data(event) }
        else for (tile in tiles.values) if (tile.slot.series?.key == event.series.key) tile.update(event)
    }

    fun replace(layout: ChartLayout, open: () -> Unit) {
        leaving {
            library.open(layout)
            render()
            open()
        }
    }

    fun back(): Boolean {
        if (library.current == null) return false
        if (library.selecting) {
            library.selectMode(false)
            selection()
        } else leaving {
            library.open(null)
            rebuild()
        }
        return true
    }

    private fun leaving(action: () -> Unit) {
        if (!library.dirty) return action()
        AlertDialog.Builder(host)
            .setTitle(R.string.layout_discard)
            .setMessage(R.string.layout_discard_help)
            .setNegativeButton(R.string.cancel, null)
            .setNeutralButton(R.string.layout_leave) { _, _ -> action() }
            .setPositiveButton(R.string.save) { _, _ -> nameLayout(false, action) }
            .show()
    }

    private fun rebuild() {
        render()
        refresh()
    }

    private var renderedOptions: com.sublogik.localcharts.model.ChartOptions? = null

    fun ensureRendered() {
        if (store.options != renderedOptions) render()
    }

    private fun render() {
        renderedOptions = store.options
        tiles.clear()
        header.removeAllViews()
        body.removeAllViews()
        val layout = library.current
        catalog.pause()
        catalog.isVisible = layout == null
        scroller.isVisible = layout != null
        if (layout == null) catalog() else grid(layout)
        scroller.scrollTo(0, 0)
    }

    private fun title(text: String, size: Int = 18) = host.label(text, size, strong = true).apply {
        setSingleLine()
        ellipsize = TextUtils.TruncateAt.END
        tooltipText = text
    }

    private fun openLayout(layout: ChartLayout) {
        library.open(layout)
        rebuild()
    }

    /** Open one chart (or the layout grid) with its synced layout/chart scope when synced. */
    private fun cardMenu(layout: ChartLayout) = with(host) {
        val sheet = BottomSheet(host, layout.title)
        val syncedLayoutId = layout.id.takeIf { it.startsWith("layout.") }?.removePrefix("layout.")
        sheet.body.append(row(getString(R.string.layout_open), image = R.drawable.lc_grid) {
            sheet.close()
            openLayout(layout)
        })
        for (slot in layout.slots) {
            val series = slot.series ?: continue
            sheet.body.line()
            sheet.body.append(row(slot.instrument.ticker, getString(R.string.format_details,
                feedLabel(slot.instrument.feed), slot.period), R.drawable.lc_forward) {
                sheet.close()
                openChart(series, syncedLayoutId?.let { LayoutChartRef(it, slot.chartId) })
            })
        }
        sheet.show()
    }

    private fun catalog() = with(host) {
        header.append(box().apply {
            append(pageTitle(getString(R.string.layouts)), 1f)
            append(icon(R.drawable.lc_list, getString(R.string.layout_choose), chooseWatchlist))
            append(icon(R.drawable.lc_plus, getString(R.string.layout_add)) { add(null) })
        })
        header.append(tabs(listOf(getString(R.string.on_device), getString(R.string.desktop)),
            if (onDesktop) 1 else 0) {
            onDesktop = it == 1
            rebuild()
        }.apply { pad(12) })
        cards = if (onDesktop) desktop else library.local
        val options = store.options
        catalog.adapter = object : BaseAdapter() {
            override fun getCount() = cards.size + if (cards.isEmpty()) 1 else 0
            override fun getItem(index: Int) = cards.getOrNull(index)
            override fun getItemId(index: Int) = index.toLong()
            override fun getView(index: Int, recycled: View?, parent: ViewGroup): View {
                val item = getItem(index)
                if (item != null) return (recycled as? LayoutCard ?: LayoutCard(host, options,
                    ::openLayout, ::cardMenu)).apply { bind(item, catalog::quote) }
                return box(true).apply {
                    if (onDesktop) {
                        append(description(getString(R.string.layout_empty)))
                        append(row(getString(if (paired) R.string.sync_devices else R.string.pair_device),
                            image = R.drawable.lc_forward, click = connect))
                    } else {
                        append(description(getString(if (library.unreadable) R.string.layout_unreadable else R.string.layout_first)))
                        append(row(getString(R.string.layout_add), image = R.drawable.lc_plus) { add(null) })
                        append(row(getString(R.string.layout_choose), image = R.drawable.lc_list, click = chooseWatchlist))
                    }
                }
            }
        }
    }

    private fun grid(layout: ChartLayout) = with(host) {
        val indices = library.indices()
        val w = resources.configuration.screenWidthDp - if (useRail) 112 else 0
        val h = resources.configuration.screenHeightDp
        val minWidth = (169 * resources.configuration.fontScale.coerceAtLeast(1f)).toInt()
        val maxColumns = (w / minWidth).coerceIn(1, 4)
        val count = indices.count()
        val columns = when {
            count == 2 && w < h -> 1
            count == 4 && maxColumns == 3 -> 2
            else -> minOf(count, maxColumns)
        }
        // Each row shares the actual space below the headers. Under a large
        // system font the plots keep a usable minimum and the grid scrolls.
        val rowMinimum = d(104 + (82 * resources.configuration.fontScale).toInt())
        val options = store.options
        for (block in indices.toList().chunked(columns)) {
            val line = box()
            for (i in block) {
                val slot = layout.slots[i]
                val tile = ChartTile(host, slot, options, {
                    if (library.selecting) toggle(i) else openSlot(i, slot)
                }, { toggle(i) })
                tiles[i] = tile
                val parent = FrameLayout(host).apply {
                    addView(tile.root, FrameLayout.LayoutParams(-1, -1))
                }
                if (line.isNotEmpty()) line.addView(View(host).apply { setBackgroundColor(host.palette.line) },
                    LinearLayout.LayoutParams(1, -1))
                line.append(parent, 1f, fill = true)
            }
            body.addView(line, LinearLayout.LayoutParams(-1, rowMinimum, 1f))
            body.line()
        }
        if (!library.selecting && !library.onPhone) {
            val help = when {
                library.synced -> R.string.layout_synced_details
                library.dirty -> R.string.layout_preview
                else -> R.string.layout_details
            }
            body.append(description(getString(help)))
        }
        selection()
    }

    private fun toggle(i: Int) {
        library.choose(i)
        selection()
    }

    private fun selection(): Unit = with(host) {
        val layout = library.current ?: return@with
        val selected = library.selected
        val picking = library.selecting
        for ((index, tile) in tiles) tile.selection(picking, index in selected)
        header.removeAllViews()
        header.append(box().apply {
            append(icon(R.drawable.lc_back, getString(R.string.back)) { back() })
            val name = if (picking) getString(R.string.edit_counts, selected.size) else layout.title
            append(title(name, 17).fit(11, 17), 1f)
            append(icon(if (picking) R.drawable.lc_check else R.drawable.lc_select,
                getString(if (picking) R.string.done else R.string.select)) {
                library.selectMode(!picking)
                selection()
            })
            if (!picking) append(icon(R.drawable.lc_options, getString(R.string.layout_menu)) { menu(layout) })
        })
        if (picking) {
            header.append(box().apply {
                append(button(getString(if (selected.size == layout.slots.size) R.string.deselect else R.string.select_all)) {
                    library.selectAll()
                    selection()
                }, 1f)
                append(button(getString(R.string.layout_edit)) { edit(layout) }.apply {
                    isEnabled = selected.isNotEmpty()
                    actionLabel(R.string.layout_edit, R.drawable.lc_sliders, if (isEnabled) palette.text else palette.muted)
                }, if (narrowActions) 0f else 1f)
                if (!library.synced) {
                    append(button(getString(R.string.remove)) { remove(layout) }.apply {
                        isEnabled = selected.isNotEmpty()
                        actionLabel(R.string.remove, R.drawable.lc_remove, if (isEnabled) palette.negative else palette.muted)
                    }, if (narrowActions) 0f else 1f)
                }
            })
        }
        if (layout.slots.size > ChartLayout.PAGE) {
            val pages = (layout.slots.size + ChartLayout.PAGE - 1) / ChartLayout.PAGE
            header.append(box().apply {
                fun arrow(image: Int, name: Int, target: Int) {
                    append(icon(image, getString(name)) {
                        library.showPage(target)
                        rebuild()
                    }.apply {
                        isEnabled = target in 0 until pages
                        alpha = if (isEnabled) 1f else .4f
                    })
                }
                arrow(R.drawable.lc_prev, R.string.layout_previous, library.page - 1)
                append(label(getString(R.string.layout_page, library.page + 1, pages), color = host.palette.muted)
                    .apply { gravity = Gravity.CENTER }, 1f)
                arrow(R.drawable.lc_forward, R.string.layout_next, library.page + 1)
            })
        }
    }

    private fun add(layout: ChartLayout?) = with(host) {
        showSearch(store, pc, title = R.string.layout_add_chart, addPc = addPc) { item ->
            val latest = store.current
            val slot = LayoutSlot.from(Series(item, (latest?.interval ?: Interval.DAY).nearest(item),
                latest?.hours ?: Hours.REGULAR))
            if (layout == null) {
                if (onDesktop && paired && editLayout != null) {
                    createSyncedLayout(slot)
                } else {
                    library.open(ChartLayout("quick", item.ticker, listOf(slot)))
                    nameLayout(false)
                    rebuild()
                }
            } else if (!library.synced && layout.slots.size < ChartLayout.MAX_CHARTS) {
                library.change(layout.copy(slots = layout.slots + slot))
                library.showPage(layout.slots.size / ChartLayout.PAGE)
                rebuild()
            }
        }
    }

    private fun createSyncedLayout(slot: LayoutSlot) = with(host) {
        val editor = editLayout ?: return@with
        val panel = Panel(host, getString(R.string.layout_add))
        val input = field(getString(R.string.layout_name)).apply {
            filters = arrayOf(InputFilter.LengthFilter(96))
            setText(slot.instrument.ticker)
            setSelectAllOnFocus(true)
            contentDescription = getString(R.string.layout_name)
            imeOptions = EditorInfo.IME_ACTION_DONE
        }
        panel.body.pad(16, 16)
        panel.body.append(input)
        fun save() {
            val name = input.text.toString().trim()
            if (name.isBlank()) return
            val id = WorkspaceLayout.newId()
            panel.close()
            editor(LayoutChange.Create(id, name, listOf(slot))) { rebuild() }
        }
        val save = button(getString(R.string.save), true) { save() }
        input.changes { save.isEnabled = it.isNotBlank(); save.alpha = if (save.isEnabled) 1f else .4f }
        input.setOnEditorActionListener { _, action, _ ->
            if (action == EditorInfo.IME_ACTION_DONE) { save(); true } else false
        }
        panel.footer.pad(16, 8)
        panel.footer.append(save)
        panel.show(input)
    }

    private fun openSlot(index: Int, slot: LayoutSlot) {
        val current = library.current ?: return
        val series = slot.series
        val ref = current.id.takeIf { it.startsWith("layout.") }
            ?.let { LayoutChartRef(it.removePrefix("layout."), slot.chartId) }
        when {
            series != null -> openChart(series, ref)
            !slot.instrument.charted -> replaceSymbol(current, index)
            slot.interval?.offered(slot.instrument) != true -> interval(current, setOf(index))
            else -> session(current, setOf(index))
        }
    }

    private fun commitSyncedSlots(layout: ChartLayout, indices: Set<Int>, transform: (LayoutSlot) -> LayoutSlot) {
        val version = layoutVersions()[layout.id] ?: return
        val editor = editLayout ?: return
        val updates = linkedMapOf<String, LayoutSlot>()
        for (i in indices) {
            val old = layout.slots.getOrNull(i) ?: continue
            val chartId = old.chartId ?: continue
            updates[chartId] = transform(old)
        }
        if (updates.isEmpty()) return
        editor(LayoutChange.UpdateSlots(layout.id, version, updates)) { rebuild() }
    }

    private fun replaceSymbol(layout: ChartLayout, index: Int) = with(host) {
        val item = layout.slots[index].instrument
        showSearch(store, pc, initial = item.ticker,
            startFeed = item.feed.takeIf { it in feeds || it == Instrument.IBKR } ?: store.preferred,
            title = if (item.charted) R.string.layout_change else R.string.open_another, addPc = addPc) { next ->
            if (library.synced && editLayout != null) {
                commitSyncedSlots(layout, setOf(index)) { old ->
                    val period = old.interval?.nearest(next)?.label ?: old.period
                    old.copy(instrument = next, period = period)
                }
            } else {
                library.change(layout.replacing(setOf(index)) { old ->
                    val period = old.interval?.nearest(next)?.label ?: old.period
                    old.copy(instrument = next, period = period)
                })
                rebuild()
            }
        }
    }

    private fun choices(heading: String, actions: List<Pair<String, () -> Unit>>) {
        AlertDialog.Builder(host).setTitle(heading)
            .setItems(actions.map { it.first }.toTypedArray()) { _, i -> actions[i].second() }
            .setNegativeButton(R.string.cancel, null).show()
    }

    private fun menu(layout: ChartLayout) = with(host) {
        choices(layout.title, buildList {
            if (!library.synced && layout.slots.size < ChartLayout.MAX_CHARTS) {
                add(getString(R.string.layout_add_chart) to { add(layout) })
            }
            add(getString(if (library.onPhone || library.synced) R.string.layout_copy else R.string.layout_save) to {
                nameLayout(false)
            })
            if (library.onPhone || (library.synced && editLayout != null)) {
                add(getString(R.string.layout_rename) to { nameLayout(true) })
                add(getString(R.string.layout_delete) to { remove(layout, all = true) })
            }
        })
    }

    private fun nameLayout(rename: Boolean, next: () -> Unit = { rebuild() }) = with(host) {
        val layout = library.current ?: return@with
        if (!rename && (library.unreadable || library.local.size >= ChartLayout.MAX_LOCAL)) {
            Toast.makeText(host, if (library.unreadable) R.string.layout_unreadable else R.string.layout_limit,
                Toast.LENGTH_LONG).show()
            return@with
        }
        val title = getString(if (rename) R.string.layout_rename else R.string.layout_save)
        val panel = Panel(host, title)
        val input = field(getString(R.string.layout_name)).apply {
            filters = arrayOf(InputFilter.LengthFilter(96))
            setText(layout.title)
            setSelectAllOnFocus(true)
            contentDescription = getString(R.string.layout_name)
            imeOptions = EditorInfo.IME_ACTION_DONE
        }
        panel.body.pad(16, 16)
        panel.body.append(input)
        fun save() {
            val name = input.text.toString().trim()
            if (name.isBlank()) return
            if (rename && library.synced) {
                val version = layoutVersions()[layout.id] ?: return
                val editor = editLayout ?: return
                panel.close()
                editor(LayoutChange.Rename(layout.id, version, name)) { next() }
                return
            }
            if (rename) library.change(layout.copy(title = name)) else if (!library.saveCopy(name)) return
            panel.close()
            Toast.makeText(host, R.string.layout_saved, Toast.LENGTH_SHORT).show()
            next()
        }
        val save = button(getString(R.string.save), true) { save() }
        input.changes { save.isEnabled = it.isNotBlank(); save.alpha = if (save.isEnabled) 1f else .4f }
        input.setOnEditorActionListener { _, action, _ ->
            if (action == EditorInfo.IME_ACTION_DONE) { save(); true } else false
        }
        panel.footer.pad(16, 8)
        panel.footer.append(save)
        panel.show(input)
    }

    private fun remove(layout: ChartLayout, all: Boolean = false) {
        if (library.synced && all) {
            val version = layoutVersions()[layout.id] ?: return
            val editor = editLayout ?: return
            AlertDialog.Builder(host)
                .setTitle(R.string.layout_delete)
                .setMessage(R.string.layout_delete_synced_warning)
                .setNegativeButton(R.string.cancel, null)
                .setPositiveButton(R.string.remove) { _, _ ->
                    editor(LayoutChange.Delete(layout.id, version)) { rebuild() }
                }.show()
            return
        }
        val selected = if (all) layout.slots.indices.toSet() else library.selected.toSet()
        val delete = selected.size == layout.slots.size && library.onPhone
        AlertDialog.Builder(host)
            .setTitle(if (delete) R.string.layout_delete else R.string.layout_remove)
            .setMessage(if (delete) R.string.layout_delete_warning else R.string.layout_remove_help)
            .setNegativeButton(R.string.cancel, null)
            .setPositiveButton(R.string.remove) { _, _ ->
                library.change(layout.excluding(selected))
                rebuild()
            }.show()
    }

    private fun edit(layout: ChartLayout) = with(host) {
        val selected = library.selected.toSet()
        choices(getString(R.string.edit_counts, selected.size), buildList {
            if (selected.size == 1) {
                add(getString(R.string.layout_change) to { replaceSymbol(layout, selected.first()) })
            }
            add(getString(R.string.interval) to { interval(layout, selected) })
            if (selected.any { layout.slots[it].supportsSession }) {
                add(getString(R.string.session) to { session(layout, selected) })
            }
        })
    }

    private fun interval(layout: ChartLayout, selected: Set<Int>) = with(host) {
        val current = selected.map { layout.slots[it].interval }.distinct().singleOrNull()
        // What every one of them has.
        val offered = Interval.entries.filter { each -> selected.all { each.offered(layout.slots[it].instrument) } }
        AlertDialog.Builder(host)
            .setTitle(getString(R.string.list_title_count, getString(R.string.interval), selected.size))
            .setSingleChoiceItems(offered.map { it.label }.toTypedArray(), offered.indexOf(current)) { d, i ->
                d.dismiss()
                if (library.synced && editLayout != null) {
                    commitSyncedSlots(layout, selected) { it.copy(period = offered[i].label) }
                } else {
                    library.change(layout.replacing(selected) { it.copy(period = offered[i].label) })
                    rebuild()
                }
            }
            .setNegativeButton(R.string.cancel, null).show()
    }

    private fun session(layout: ChartLayout, selected: Set<Int>) = with(host) {
        val supported = selected.filterTo(mutableSetOf()) { layout.slots[it].supportsSession }
        if (supported.isEmpty()) return@with
        val offers = supported.map { i -> layout.slots[i].let { Series(it.instrument, it.interval!!).choices } }
        val values = offers.reduce { all, next -> all.filter { it in next } }
        val current = supported.map { layout.slots[it].series?.shown }.distinct().singleOrNull()
        val rows = values.map { name(it) }.toTypedArray()
        AlertDialog.Builder(host)
            .setTitle(getString(R.string.layout_session_count, supported.size))
            .setSingleChoiceItems(rows, values.indexOf(current)) { d, i ->
                d.dismiss()
                if (library.synced && editLayout != null) {
                    commitSyncedSlots(layout, supported) { it.choosing(values[i]) }
                } else {
                    library.change(layout.replacing(supported) { it.choosing(values[i]) })
                    rebuild()
                }
            }
            .setNegativeButton(R.string.cancel, null).show()
    }
}
