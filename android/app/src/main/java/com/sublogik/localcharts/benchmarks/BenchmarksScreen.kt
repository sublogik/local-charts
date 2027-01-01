package com.sublogik.localcharts.benchmarks

import android.app.Activity
import android.content.res.ColorStateList
import android.text.InputType
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.view.isVisible
import com.sublogik.localcharts.R
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.ui.BottomSheet
import com.sublogik.localcharts.ui.action
import com.sublogik.localcharts.ui.append
import com.sublogik.localcharts.ui.box
import com.sublogik.localcharts.ui.button
import com.sublogik.localcharts.ui.changes
import com.sublogik.localcharts.ui.choiceRow
import com.sublogik.localcharts.ui.compactHeight
import com.sublogik.localcharts.ui.d
import com.sublogik.localcharts.ui.description
import com.sublogik.localcharts.ui.dp
import com.sublogik.localcharts.ui.field
import com.sublogik.localcharts.ui.fit
import com.sublogik.localcharts.ui.icon
import com.sublogik.localcharts.ui.inter
import com.sublogik.localcharts.ui.label
import com.sublogik.localcharts.ui.line
import com.sublogik.localcharts.ui.pad
import com.sublogik.localcharts.ui.palette
import com.sublogik.localcharts.ui.plate
import com.sublogik.localcharts.ui.screenClass
import com.sublogik.localcharts.ui.section
import com.sublogik.localcharts.ui.single
import com.sublogik.localcharts.ui.surface
import java.util.Locale

/**
 * Adaptive flat-monochrome Android UI for Industry Benchmarks / Spot Prices & Dedicated
 * Commodities. Zero blue chrome, full Dark/Light/Outdoor `Palette.kt` parity.
 *
 * Works in two modes:
 * - `commoditiesOnly = false`: standalone 8-industry Benchmarks + Commodities page with
 *   `Benchmarks | Commodities` switcher, back button, and industry/category filter chips.
 * - `commoditiesOnly = true`: embedded dedicated Commodities universe inside `ScreenerView`
 *   (strictly separated from Stocks/Equities).
 */
internal class BenchmarksScreen(
    private val host: Activity,
    private val session: BenchmarkSession,
    private val ui: BenchmarksUiState,
    private val commoditiesOnly: Boolean,
    private val onBack: (() -> Unit)?,
    private val onOpenChart: (Instrument) -> Unit
) {
    private val colors = host.palette
    private val locale: Locale get() = host.resources.configuration.locales[0] ?: Locale.getDefault()

    private val sectionStrip = host.box()
    private val modeStrip = host.box()
    private val searchToggleBtn: View
    private val searchField: EditText
    private val searchBar: LinearLayout
    private val manageBtn: TextView
    private val keysBtn: TextView
    private val refreshBtn: View
    private val loadingNote = host.label(size = 11, color = colors.muted)

    private val filterStrip = host.box()
    private val bodyHost = FrameLayout(host)

    // Reusable Table containers (pinned header + vertically scrolling body inside single HorizontalScrollView)
    private val tableHScroll = HorizontalScrollView(host).apply {
        isHorizontalScrollBarEnabled = true
        isFillViewport = true
    }
    private val tableHeaderRow = host.box()
    private val tableRowsBox = host.box(true)
    private val tableVScroll = ScrollView(host).apply {
        isVerticalScrollBarEnabled = true
        addView(tableRowsBox, FrameLayout.LayoutParams(-1, -2))
    }
    private val tableEmptyBox = host.box(true).apply {
        gravity = Gravity.CENTER
        pad(20, 32)
    }
    private val tableContainer = host.box(true).apply {
        append(tableHeaderRow)
        line()
        append(tableEmptyBox)
        append(tableVScroll, 1f)
    }.also {
        tableHScroll.addView(it, FrameLayout.LayoutParams(-2, -1))
    }

    // Reusable Graph container
    private val graphHeaderBox = host.box(true).apply { pad(12, 8) }
    private val graphHorizonStrip = host.box()
    private val graphOverlayStrip = host.box()
    private val graphPlot = BenchmarkGraphView(host)
    private val graphStatusBox = host.box(true).apply {
        gravity = Gravity.CENTER
        pad(20, 24)
    }
    private val graphContainer = host.box(true).apply {
        append(graphHeaderBox)
        append(HorizontalScrollView(host).apply {
            isHorizontalScrollBarEnabled = false
            pad(12, 4)
            addView(graphHorizonStrip)
        })
        append(HorizontalScrollView(host).apply {
            isHorizontalScrollBarEnabled = false
            pad(12, 2)
            addView(graphOverlayStrip)
        })
        line()
        append(FrameLayout(host).apply {
            addView(graphPlot, FrameLayout.LayoutParams(-1, -1))
            addView(graphStatusBox, FrameLayout.LayoutParams(-1, -1))
        }, 1f)
    }

    private var activeSnapshot: BenchmarksSnapshot = session.snapshot()
    private var activeFiltered: List<SeriesRow> = emptyList()
    private var searchOpen = ui.search.isNotEmpty()
    private var lastMode: ViewMode? = null
    private var lastWideSplit: Boolean? = null
    private var activeSheet: BottomSheet? = null
    private val listener: () -> Unit = { render() }

    val root: LinearLayout = host.box(true).apply {
        setBackgroundColor(colors.base)
    }

    init {
        if (commoditiesOnly) ui.section = SectionTab.COMMODITIES

        searchField = host.field(host.getString(R.string.bench_filter_hint)).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            imeOptions = EditorInfo.IME_ACTION_SEARCH
            setText(ui.search)
            changes { text ->
                if (ui.search != text) {
                    ui.search = text
                    render()
                    requestActive(force = false)
                }
            }
        }
        searchBar = host.box().apply {
            pad(12, 4)
            append(searchField, 1f)
            append(host.icon(R.drawable.lc_close, host.getString(R.string.close_label)) {
                searchField.setText("")
                ui.search = ""
                searchOpen = false
                isVisible = false
                render()
            })
            isVisible = searchOpen
        }

        searchToggleBtn = host.icon(R.drawable.lc_search, host.getString(R.string.bench_filter_hint)) {
            searchOpen = !searchOpen
            searchBar.isVisible = searchOpen
            if (searchOpen) searchField.requestFocus()
        }
        manageBtn = compactPillButton(host.getString(R.string.bench_manage_items)) { showManageSheet() }
        keysBtn = compactPillButton(host.getString(R.string.bench_api_keys)) { showKeysSheet() }
        refreshBtn = host.icon(R.drawable.lc_refresh, host.getString(R.string.bench_refresh)) {
            requestActive(force = true)
        }

        // Top app header bar (only when standalone Benchmarks page)
        if (!commoditiesOnly) {
            root.append(host.box().apply {
                if (onBack != null) {
                    append(host.icon(R.drawable.lc_back, host.getString(R.string.back), onBack))
                }
                append(host.label(host.getString(R.string.bench_title), 20, strong = true).fit(14, 20).apply {
                    if (onBack == null) pad(16, 0)
                }, 1f)
                append(searchToggleBtn)
                append(refreshBtn)
            })
        }

        // Controls row: (Benchmarks | Commodities) + (Table | Split | Graph) + Manage + API keys (+ Search/Refresh when embedded)
        val controlsRow = host.box().apply {
            pad(12, 6)
            if (!commoditiesOnly) {
                addView(sectionStrip, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = host.d(8) })
            }
            addView(modeStrip, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = host.d(8) })
            addView(manageBtn, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = host.d(6) })
            addView(keysBtn, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = host.d(6) })
            if (commoditiesOnly) {
                addView(searchToggleBtn, LinearLayout.LayoutParams(-2, -2))
                addView(refreshBtn, LinearLayout.LayoutParams(-2, -2))
            }
            addView(loadingNote.apply { pad(6, 0) }, LinearLayout.LayoutParams(-2, -2))
        }
        root.append(HorizontalScrollView(host).apply {
            isHorizontalScrollBarEnabled = false
            addView(controlsRow)
        })
        root.append(searchBar)
        root.line()

        // Filter chip row: Industry -> Category (or CommodityGroup in Commodities mode)
        root.append(HorizontalScrollView(host).apply {
            isHorizontalScrollBarEnabled = false
            pad(12, 6)
            addView(filterStrip)
        })
        root.line()

        // Adaptive body host (Table / Split / Graph)
        root.append(bodyHost, 1f)
        render()
    }

    fun start() {
        session.watch(listener)
        render()
        requestActive(force = false)
    }

    fun pause() {
        session.unwatch(listener)
        activeSheet?.close()
        activeSheet = null
    }

    private fun requestActive(force: Boolean) {
        val snap = session.snapshot()
        val ids = ui.activeFetchIds(snap, commoditiesOnly)
        session.requestSeries(ids, force = force)
    }

    private fun useSideBySideSplit(): Boolean {
        val cfg = host.resources.configuration
        val availWidthDp = cfg.screenWidthDp - host.screenClass.rail
        return host.screenClass.combined || availWidthDp >= 600
    }

    private fun effectiveCommodities(): Boolean =
        commoditiesOnly || ui.section == SectionTab.COMMODITIES

    fun render() {
        val snap = session.snapshot()
        activeSnapshot = snap
        // Clear active industry/category filters if hidden via Manage items.
        val curInd = ui.industry
        if (curInd != null && snap.prefs.isIndustryHidden(curInd)) {
            ui.industry = null
            ui.category = null
        } else if (curInd != null) {
            val curCat = ui.category
            if (curCat != null && snap.prefs.isCategoryHidden(curInd, curCat)) {
                ui.category = null
            }
        }
        val filtered = ui.filteredRows(snap, commoditiesOnly)
        activeFiltered = filtered

        if (filtered.isNotEmpty() && filtered.none { it.series.id == ui.selectedId }) {
            ui.selectedId = filtered.first().series.id
        }

        renderTopControls(snap)
        renderFilterChips(snap)
        ensureBodyLayout()

        when (ui.mode) {
            ViewMode.TABLE -> renderTable(snap, filtered)
            ViewMode.GRAPH -> renderGraph(snap, filtered)
            ViewMode.SPLIT -> {
                renderTable(snap, filtered)
                renderGraph(snap, filtered)
            }
        }
    }

    private fun renderTopControls(snap: BenchmarksSnapshot) {
        if (!commoditiesOnly) {
            rebuildSegmented(
                sectionStrip,
                listOf(
                    SectionTab.BENCHMARKS to host.getString(SectionTab.BENCHMARKS.labelRes),
                    SectionTab.COMMODITIES to host.getString(SectionTab.COMMODITIES.labelRes)
                ),
                ui.section
            ) { next ->
                if (ui.section != next) {
                    ui.section = next
                    ui.selectedId = BenchmarksUiState.firstVisibleOrDefault(snap.prefs, next == SectionTab.COMMODITIES)
                    render()
                    requestActive(force = false)
                }
            }
        }

        rebuildSegmented(
            modeStrip,
            ViewMode.entries.map { it to host.getString(it.labelRes) },
            ui.mode
        ) { next ->
            if (ui.mode != next) {
                ui.mode = next
                render()
            }
        }

        val hiddenN = if (effectiveCommodities()) snap.prefs.hiddenCommoditiesCount() else snap.prefs.hiddenSeriesCount()
        manageBtn.text = if (hiddenN > 0) host.getString(R.string.bench_hidden_count, hiddenN)
            else host.getString(R.string.bench_manage_items)

        val keyN = snap.keys.configuredCount
        keysBtn.text = if (keyN > 0) host.getString(R.string.bench_keys_count, keyN)
            else host.getString(R.string.bench_api_keys)

        loadingNote.isVisible = snap.loadingCount > 0
        if (snap.loadingCount > 0) {
            loadingNote.text = host.getString(R.string.bench_updating_count, snap.loadingCount)
        }
    }

    private fun renderFilterChips(snap: BenchmarksSnapshot) {
        filterStrip.removeAllViews()
        if (effectiveCommodities()) {
            addChip(filterStrip, host.getString(R.string.bench_all), ui.commodityGroup == null) {
                ui.commodityGroup = null
                render()
                requestActive(force = false)
            }
            for (group in CommodityGroup.entries) {
                val active = ui.commodityGroup == group
                addChip(filterStrip, host.getString(group.titleRes), active) {
                    ui.commodityGroup = if (active) null else group
                    render()
                    requestActive(force = false)
                }
            }
        } else {
            addChip(filterStrip, host.getString(R.string.bench_all), ui.industry == null) {
                ui.industry = null
                ui.category = null
                render()
                requestActive(force = false)
            }
            for (ind in Industry.entries) {
                if (snap.prefs.isIndustryHidden(ind)) continue
                val active = ui.industry == ind
                addChip(filterStrip, host.getString(ind.shortTitleRes), active) {
                    if (active) {
                        ui.industry = null
                        ui.category = null
                    } else {
                        ui.industry = ind
                        ui.category = null
                    }
                    render()
                    requestActive(force = false)
                }
            }
            val selectedInd = ui.industry
            if (selectedInd != null) {
                val catLabel = ui.category ?: host.getString(R.string.bench_all_categories)
                addChip(filterStrip, "$catLabel ▾", ui.category != null) {
                    showCategorySheet(selectedInd)
                }
            }
        }
    }

    private fun ensureBodyLayout() {
        val sideBySide = useSideBySideSplit()
        if (lastMode == ui.mode && (ui.mode != ViewMode.SPLIT || lastWideSplit == sideBySide)) return
        lastMode = ui.mode
        lastWideSplit = sideBySide

        detachFromParent(tableHScroll)
        detachFromParent(graphContainer)
        bodyHost.removeAllViews()

        when (ui.mode) {
            ViewMode.TABLE -> bodyHost.addView(tableHScroll, FrameLayout.LayoutParams(-1, -1))
            ViewMode.GRAPH -> bodyHost.addView(graphContainer, FrameLayout.LayoutParams(-1, -1))
            ViewMode.SPLIT -> {
                val split = host.box(vertical = !sideBySide)
                if (sideBySide) {
                    split.append(tableHScroll, 0.56f, fill = true)
                    split.addView(View(host).apply { setBackgroundColor(colors.line) },
                        LinearLayout.LayoutParams(1, -1))
                    split.append(graphContainer, 0.44f, fill = true)
                } else {
                    split.append(tableHScroll, 0.52f, fill = true)
                    split.line()
                    split.append(graphContainer, 0.48f, fill = true)
                }
                bodyHost.addView(split, FrameLayout.LayoutParams(-1, -1))
            }
        }
    }

    private fun detachFromParent(view: View) {
        (view.parent as? android.view.ViewGroup)?.removeView(view)
    }

    private fun renderTable(snap: BenchmarksSnapshot, rows: List<SeriesRow>) {
        val nameW = host.d(178)
        val lastW = host.d(94)
        val sparkW = host.d(64)
        val horizonW = host.d(62)
        val actionW = host.d(38)

        tableEmptyBox.isVisible = rows.isEmpty()
        tableVScroll.isVisible = rows.isNotEmpty()

        // Column header row
        tableHeaderRow.removeAllViews()
        tableHeaderRow.setBackgroundColor(colors.panel)
        tableHeaderRow.addView(
            headerCell(host.getString(R.string.bench_col_series), SortColumn.Name, Gravity.START, nameW)
        )
        tableHeaderRow.addView(
            headerCell(host.getString(R.string.bench_col_last), SortColumn.Last, Gravity.END, lastW)
        )
        tableHeaderRow.addView(
            host.label(host.getString(R.string.bench_col_trend), 11, colors.muted, true).apply {
                gravity = Gravity.CENTER
                layoutParams = LinearLayout.LayoutParams(sparkW, host.d(34))
            }
        )
        for (h in Horizon.entries) {
            tableHeaderRow.addView(
                headerCell(h.label, SortColumn.HorizonCol(h), Gravity.END, horizonW)
            )
        }
        tableHeaderRow.addView(View(host), LinearLayout.LayoutParams(actionW, host.d(34)))

        if (rows.isEmpty()) {
            tableEmptyBox.removeAllViews()
            tableEmptyBox.append(host.label(host.getString(R.string.bench_no_matches), 14, colors.muted, true).apply {
                gravity = Gravity.CENTER
            })
            if (snap.prefs.hasAnyHidden()) {
                tableEmptyBox.addView(
                    host.button(host.getString(R.string.bench_manage_items)) { showManageSheet() },
                    LinearLayout.LayoutParams(-2, -2).apply { topMargin = host.d(10) }
                )
            }
            return
        }

        tableRowsBox.removeAllViews()
        var lastCategory: String? = null
        for (row in rows) {
            if (ui.sortCol == SortColumn.Name && ui.sortAsc && lastCategory != row.series.category) {
                lastCategory = row.series.category
                tableRowsBox.append(buildCategoryBand(row))
            }
            tableRowsBox.append(buildSeriesRow(row, nameW, lastW, sparkW, horizonW, actionW))
            tableRowsBox.addView(
                View(host).apply { setBackgroundColor(colors.grid) },
                LinearLayout.LayoutParams(-1, 1)
            )
        }
    }

    private fun headerCell(caption: String, col: SortColumn, align: Int, widthPx: Int): TextView {
        val active = ui.sortCol == col
        val text = if (!active) caption else caption + if (ui.sortAsc) " ↑" else " ↓"
        return host.label(text, 11, if (active) colors.text else colors.muted, active).apply {
            gravity = Gravity.CENTER_VERTICAL or align
            setPadding(host.d(8), 0, host.d(8), 0)
            layoutParams = LinearLayout.LayoutParams(widthPx, host.d(34))
            action {
                if (ui.sortCol == col) {
                    ui.sortAsc = !ui.sortAsc
                } else {
                    ui.sortCol = col
                    ui.sortAsc = col == SortColumn.Name
                }
                render()
            }
        }
    }

    private fun buildCategoryBand(row: SeriesRow): View {
        val title = "${host.getString(row.series.industry.shortTitleRes)} · ${row.series.category}"
        return host.box().apply {
            setBackgroundColor(colors.panel)
            minimumHeight = host.d(30)
            setPadding(host.d(10), 0, host.d(6), 0)
            append(host.label(title, 11, colors.muted, true).single(), 1f)
            append(ImageView(host).apply {
                setImageResource(R.drawable.lc_eye_off)
                imageTintList = ColorStateList.valueOf(colors.muted)
                scaleType = ImageView.ScaleType.CENTER
                val desc = host.getString(R.string.bench_hide_category)
                contentDescription = desc
                tooltipText = desc
                setOnClickListener {
                    session.updatePrefs { it.hideCategory(row.series.industry, row.series.category) }
                }
            }.apply {
                layoutParams = LinearLayout.LayoutParams(host.d(32), host.d(30))
            })
        }
    }

    private fun buildSeriesRow(
        row: SeriesRow,
        nameW: Int,
        lastW: Int,
        sparkW: Int,
        horizonW: Int,
        actionW: Int
    ): View {
        val selected = ui.selectedId == row.series.id
        val container = host.box().apply {
            minimumHeight = host.d(50)
            setBackgroundColor(if (selected) colors.fill else colors.base)
        }

        // Left selection accent (flat monochrome palette.text, never blue)
        container.addView(
            View(host).apply { setBackgroundColor(if (selected) colors.text else 0) },
            LinearLayout.LayoutParams(host.d(3), -1)
        )

        // Col 1: Name + metadata subtitle
        val updatedText = row.updatedDay?.let { BenchmarkMath.formatIsoDay(it) } ?: "—"
        val subtitle = "${row.series.shortCode} · ${host.getString(row.series.cadence.labelRes)} · ${row.series.source.sourceName} · $updatedText"
        val nameBox = host.box(true).apply {
            setPadding(host.d(8), host.d(6), host.d(6), host.d(6))
            append(host.label(row.series.name, 13, colors.text, selected).single())
            append(host.label(subtitle, 10, colors.muted).single().apply {
                setPadding(0, host.d(2), 0, 0)
            })
        }
        container.addView(nameBox, LinearLayout.LayoutParams(nameW - host.d(3), -2))

        // Col 2: Last value / Key optional / Loading
        val lastBox = host.box(true).apply {
            gravity = Gravity.END or Gravity.CENTER_VERTICAL
            setPadding(host.d(4), host.d(6), host.d(8), host.d(6))
        }
        when (row.state) {
            is RowState.KeyRequired -> {
                val badge = host.label(host.getString(R.string.bench_key_optional), 10, colors.muted, true).apply {
                    background = host.plate(colors.fill, 6, colors.edge)
                    pad(6, 3)
                    setOnClickListener { showKeysSheet() }
                }
                lastBox.addView(badge, LinearLayout.LayoutParams(-2, -2))
            }
            RowState.Loading -> if (row.latest == null) {
                lastBox.addView(host.label("…", 13, colors.muted))
            } else {
                addLastPriceLabels(lastBox, row)
            }
            else -> addLastPriceLabels(lastBox, row)
        }
        container.addView(lastBox, LinearLayout.LayoutParams(lastW, -2))

        // Col 3: Inline sparkline
        val spark = BenchmarkSparkView(host).apply { setValues(row.sparkline) }
        container.addView(spark, LinearLayout.LayoutParams(sparkW, host.d(28)).apply {
            gravity = Gravity.CENTER_VERTICAL
        })

        // Cols 4..13: All 10 evolution horizons
        for (h in Horizon.entries) {
            val pct = row.evolution.get(h)
            val color = when {
                pct == null -> colors.muted
                pct > 0.05 -> colors.positive
                pct < -0.05 -> colors.negative
                else -> colors.muted
            }
            val cell = host.label(BenchmarkMath.formatPct(pct), 12, color, pct != null).apply {
                gravity = Gravity.END or Gravity.CENTER_VERTICAL
                setPadding(host.d(4), 0, host.d(8), 0)
            }
            container.addView(cell, LinearLayout.LayoutParams(horizonW, host.d(50)))
        }

        // Trailing quick menu trigger
        val moreBtn = ImageView(host).apply {
            setImageResource(R.drawable.lc_options)
            imageTintList = ColorStateList.valueOf(colors.muted)
            scaleType = ImageView.ScaleType.CENTER
            contentDescription = row.series.name
            setOnClickListener { showRowActionsSheet(row) }
        }
        container.addView(moreBtn, LinearLayout.LayoutParams(actionW, host.d(50)))

        container.setOnClickListener {
            ui.selectedId = row.series.id
            if (ui.mode == ViewMode.TABLE) ui.mode = ViewMode.GRAPH
            render()
            requestActive(force = false)
        }
        container.setOnLongClickListener {
            showRowActionsSheet(row)
            true
        }
        return container
    }

    private fun addLastPriceLabels(lastBox: LinearLayout, row: SeriesRow) {
        val valStr = row.latest?.let { row.series.formatValue(it) } ?: "—"
        lastBox.addView(host.label(valStr, 13, colors.text, true).single().apply {
            gravity = Gravity.END
        })
        lastBox.addView(host.label(row.series.unit, 10, colors.muted).single().apply {
            gravity = Gravity.END
        })
    }

    private fun renderGraph(snap: BenchmarksSnapshot, visibleRows: List<SeriesRow>) {
        val primary = visibleRows.firstOrNull { it.series.id == ui.selectedId } ?: visibleRows.firstOrNull()
        graphHeaderBox.removeAllViews()
        graphHorizonStrip.removeAllViews()
        graphOverlayStrip.removeAllViews()
        graphStatusBox.removeAllViews()

        if (primary == null) {
            graphPlot.isVisible = false
            graphStatusBox.isVisible = true
            graphStatusBox.append(host.label(host.getString(R.string.bench_select_series), 14, colors.muted, true).apply {
                gravity = Gravity.CENTER
            })
            return
        }

        val series = primary.series
        val history = snap.history(series.id)

        // Row 1: Series Title + Badges + Compare % + Open chart (when chartable)
        val titleRow = host.box().apply {
            append(host.box(true).apply {
                append(host.label(series.name, 16, colors.text, true).apply {
                    maxLines = 1
                    ellipsize = TextUtils.TruncateAt.END
                })
                val meta = "${series.shortCode} · ${host.getString(series.cadence.labelRes)} · ${series.source.sourceName}"
                append(host.label(meta, 11, colors.muted).single().apply {
                    setPadding(0, host.d(2), 0, 0)
                })
            }, 1f)
            val candidates = visibleRows.filter {
                it.series.id != series.id && snap.history(it.series.id)?.points?.size.orZero() >= 2
            }
            if (candidates.isNotEmpty() || ui.overlays.isNotEmpty()) {
                addView(
                    compactPillButton(host.getString(R.string.bench_compare_pct)) {
                        showCompareOverlaySheet(series, candidates)
                    },
                    LinearLayout.LayoutParams(-2, -2).apply { marginStart = host.d(6) }
                )
            }
            val chartInst = series.directChartInstrument
            if (chartInst != null) {
                addView(
                    compactPillButton(host.getString(R.string.open_chart)) { onOpenChart(chartInst) },
                    LinearLayout.LayoutParams(-2, -2).apply { marginStart = host.d(6) }
                )
            }
        }
        graphHeaderBox.append(titleRow)

        // Row 2: Latest price + unit + horizon delta + updated date
        val valueRow = host.box().apply {
            setPadding(0, host.d(4), 0, 0)
            if (primary.latest != null) {
                append(host.label(series.formatValue(primary.latest), 20, colors.text, true))
                val suffix = series.displayUnitSuffix()
                if (suffix.isNotEmpty()) {
                    append(host.label(" $suffix", 12, colors.muted).apply {
                        setPadding(host.d(4), 0, host.d(8), 0)
                    })
                } else {
                    append(View(host).apply { layoutParams = LinearLayout.LayoutParams(host.d(8), 1) })
                }
            }
            val periodPct = history?.let { h ->
                val sliced = BenchmarkMath.sliceForHorizon(h, ui.graphHorizon)
                val first = sliced.firstOrNull()?.value
                val last = sliced.lastOrNull()?.value
                if (first != null && last != null) BenchmarkMath.pctChange(first, last) else null
            }
            if (periodPct != null) {
                val col = when {
                    periodPct > 0.05 -> colors.positive
                    periodPct < -0.05 -> colors.negative
                    else -> colors.muted
                }
                append(host.label("${BenchmarkMath.formatPct(periodPct)} (${ui.graphHorizon.label})", 13, col, true))
            }
            val updated = primary.updatedDay?.let { BenchmarkMath.formatShortDay(it, locale) } ?: "—"
            append(host.label(" · $updated", 11, colors.muted).single())
        }
        graphHeaderBox.append(valueRow)

        // Why watched (hide in compact landscape split to preserve plot height)
        if (series.whyWatched.isNotEmpty() && !(host.compactHeight && ui.mode == ViewMode.SPLIT)) {
            graphHeaderBox.append(host.label(series.whyWatched, 11, colors.muted).apply {
                maxLines = 2
                ellipsize = TextUtils.TruncateAt.END
                setPadding(0, host.d(3), 0, 0)
            })
        }

        // Horizon selector (`1M | 3M | 6M | 1Y | 3Y | 5Y | 7Y | 10Y | All`)
        for (h in Horizon.GRAPH) {
            val active = ui.graphHorizon == h
            addChip(graphHorizonStrip, h.label, active) {
                if (ui.graphHorizon != h) {
                    ui.graphHorizon = h
                    render()
                }
            }
        }

        // Active normalized % overlay legend chips
        val activeOverlayPairs = ui.overlays.mapNotNull { ovId ->
            val ovS = BenchmarkCatalog.seriesById(ovId) ?: return@mapNotNull null
            val ovH = snap.history(ovId)?.takeIf { it.points.size >= 2 } ?: return@mapNotNull null
            ovS to ovH
        }
        (graphOverlayStrip.parent as View).isVisible = activeOverlayPairs.isNotEmpty()
        if (activeOverlayPairs.isNotEmpty()) {
            graphOverlayStrip.append(host.label(host.getString(R.string.bench_normalized_pct), 11, colors.muted, true).apply {
                setPadding(0, 0, host.d(6), 0)
            })
            addOverlayChip(series.shortCode, graphPlot.overlayColor(0), removable = false) {}
            activeOverlayPairs.forEachIndexed { idx, (ovS, _) ->
                addOverlayChip(ovS.shortCode, graphPlot.overlayColor(idx + 1), removable = true) {
                    ui.overlays.remove(ovS.id)
                    render()
                }
            }
        }

        // Plot body or state card
        when (val st = primary.state) {
            is RowState.KeyRequired -> {
                graphPlot.isVisible = false
                graphStatusBox.isVisible = true
                graphStatusBox.append(host.label(host.getString(R.string.bench_key_required_title), 15, colors.text, true).apply {
                    gravity = Gravity.CENTER
                })
                graphStatusBox.append(host.label(host.getString(st.provider.descriptionRes), 13, colors.muted).apply {
                    gravity = Gravity.CENTER
                    setPadding(0, host.d(6), 0, host.d(12))
                })
                graphStatusBox.addView(
                    host.button(host.getString(R.string.bench_configure_key), primary = true) { showKeysSheet() },
                    LinearLayout.LayoutParams(-2, -2)
                )
            }
            RowState.Loading -> if (history == null || history.points.size < 2) {
                graphPlot.isVisible = false
                graphStatusBox.isVisible = true
                graphStatusBox.append(host.label(host.getString(R.string.bench_loading_series), 14, colors.muted, true).apply {
                    gravity = Gravity.CENTER
                })
            } else {
                graphPlot.isVisible = true
                graphStatusBox.isVisible = false
                graphPlot.bind(series, history, ui.graphHorizon, activeOverlayPairs)
            }
            is RowState.Error -> if (history == null || history.points.size < 2) {
                graphPlot.isVisible = false
                graphStatusBox.isVisible = true
                graphStatusBox.append(host.label(host.getString(R.string.bench_load_failed), 15, colors.text, true).apply {
                    gravity = Gravity.CENTER
                })
                graphStatusBox.append(host.label(st.message, 12, colors.muted).apply {
                    gravity = Gravity.CENTER
                    setPadding(0, host.d(4), 0, host.d(12))
                })
                graphStatusBox.addView(
                    host.button(host.getString(R.string.retry)) { session.requestSeries(listOf(series.id), force = true) },
                    LinearLayout.LayoutParams(-2, -2)
                )
            } else {
                graphPlot.isVisible = true
                graphStatusBox.isVisible = false
                graphPlot.bind(series, history, ui.graphHorizon, activeOverlayPairs)
            }
            else -> if (history == null || history.points.size < 2) {
                graphPlot.isVisible = false
                graphStatusBox.isVisible = true
                graphStatusBox.append(host.label(host.getString(R.string.bench_no_history), 14, colors.muted, true).apply {
                    gravity = Gravity.CENTER
                })
            } else {
                graphPlot.isVisible = true
                graphStatusBox.isVisible = false
                graphPlot.bind(series, history, ui.graphHorizon, activeOverlayPairs)
            }
        }
    }

    // ---- Bottom Sheets ----

    private fun showCategorySheet(industry: Industry) {
        activeSheet?.close()
        val sheet = BottomSheet(host, host.getString(industry.titleRes), 0.72f, fitContent = true)
        val cats = BenchmarkCatalog.categoriesFor(industry)
        sheet.body.append(host.choiceRow(host.getString(R.string.bench_all_categories), ui.category == null) {
            ui.category = null
            sheet.close()
            render()
            requestActive(force = false)
        })
        for (cat in cats) {
            sheet.body.append(host.choiceRow(cat, ui.category == cat) {
                ui.category = cat
                sheet.close()
                render()
                requestActive(force = false)
            })
        }
        activeSheet = sheet
        sheet.onClose { if (activeSheet === sheet) activeSheet = null }
        sheet.show()
    }

    private fun showRowActionsSheet(row: SeriesRow) {
        activeSheet?.close()
        val sheet = BottomSheet(host, row.series.name, 0.72f, fitContent = true)
        val selected = ui.selectedId == row.series.id
        val overlaid = row.series.id in ui.overlays

        sheet.body.append(host.choiceRow(host.getString(R.string.bench_view_in_graph), false) {
            ui.selectedId = row.series.id
            ui.mode = ViewMode.GRAPH
            sheet.close()
            render()
            requestActive(force = false)
        })
        if (!selected && row.state is RowState.Ready) {
            val lbl = host.getString(if (overlaid) R.string.bench_remove_overlay else R.string.bench_compare_on_graph)
            sheet.body.append(host.choiceRow(lbl, overlaid) {
                ui.toggleOverlay(row.series.id)
                sheet.close()
                render()
            })
        }
        val inst = row.series.directChartInstrument
        if (inst != null) {
            sheet.body.append(host.choiceRow(host.getString(R.string.open_chart), false, row.series.shortCode) {
                sheet.close()
                onOpenChart(inst)
            })
        }
        sheet.body.line()
        sheet.body.append(host.choiceRow(host.getString(R.string.bench_hide_series), false) {
            session.updatePrefs { it.hideSeries(row.series.id) }
            sheet.close()
        })
        sheet.body.append(host.choiceRow(host.getString(R.string.bench_hide_category), false, row.series.category) {
            session.updatePrefs { it.hideCategory(row.series.industry, row.series.category) }
            sheet.close()
        })
        activeSheet = sheet
        sheet.onClose { if (activeSheet === sheet) activeSheet = null }
        sheet.show()
    }

    private fun showCompareOverlaySheet(primary: BenchmarkSeries, candidates: List<SeriesRow>) {
        activeSheet?.close()
        val sheet = BottomSheet(host, host.getString(R.string.bench_compare_pct), 0.78f)
        sheet.body.append(host.description(host.getString(R.string.bench_compare_hint, primary.shortCode)))
        for (cand in candidates) {
            val active = cand.series.id in ui.overlays
            sheet.body.append(host.choiceRow(cand.series.name, active, cand.series.shortCode) {
                ui.toggleOverlay(cand.series.id)
                sheet.close()
                render()
            })
        }
        activeSheet = sheet
        sheet.onClose { if (activeSheet === sheet) activeSheet = null }
        sheet.show()
    }

    private fun showManageSheet() {
        activeSheet?.close()
        val sheet = BottomSheet(host, host.getString(R.string.bench_manage_title), 0.84f)
        fun rebuild() {
            sheet.body.removeAllViews()
            val prefs = session.snapshot().prefs
            if (prefs.hasAnyHidden()) {
                val restoreBtn = host.button(host.getString(R.string.bench_restore_all), primary = true) {
                    session.updatePrefs { it.restoreAll() }
                    rebuild()
                }
                sheet.body.addView(restoreBtn, LinearLayout.LayoutParams(-2, -2).apply {
                    setMargins(host.d(16), host.d(8), host.d(16), host.d(8))
                })
            }

            if (!effectiveCommodities()) {
                sheet.body.append(host.section(host.getString(R.string.bench_industries_section)))
                for (ind in Industry.entries) {
                    val visible = !prefs.isIndustryHidden(ind)
                    sheet.body.append(host.choiceRow(host.getString(ind.titleRes), visible) {
                        session.updatePrefs { if (visible) it.hideIndustry(ind) else it.showIndustry(ind) }
                        rebuild()
                    })
                }
                sheet.body.line()
            }

            if (prefs.hiddenCategories.isNotEmpty()) {
                sheet.body.append(host.section(host.getString(R.string.bench_hidden_categories)))
                for (ind in Industry.entries) {
                    for (cat in BenchmarkCatalog.categoriesFor(ind)) {
                        if (prefs.isCategoryHidden(ind, cat)) {
                            val title = "${host.getString(ind.shortTitleRes)} · $cat"
                            sheet.body.append(host.choiceRow(title, false, host.getString(R.string.bench_tap_restore)) {
                                session.updatePrefs { it.showCategory(ind, cat) }
                                rebuild()
                            })
                        }
                    }
                }
                sheet.body.line()
            }

            val hiddenItems = BenchmarkCatalog.CATALOG.filter { it.id in prefs.hiddenSeries }
            if (hiddenItems.isNotEmpty()) {
                sheet.body.append(host.section(host.getString(R.string.bench_hidden_series)))
                for (s in hiddenItems) {
                    sheet.body.append(host.choiceRow("${s.name} (${s.shortCode})", false, host.getString(R.string.bench_tap_restore)) {
                        session.updatePrefs { it.showSeries(s.id) }
                        rebuild()
                    })
                }
            } else if (!prefs.hasAnyHidden()) {
                sheet.body.append(host.description(host.getString(R.string.bench_all_visible_hint)))
            }
        }
        rebuild()
        activeSheet = sheet
        sheet.onClose { if (activeSheet === sheet) activeSheet = null }
        sheet.show()
    }

    private fun showKeysSheet() {
        activeSheet?.close()
        val sheet = BottomSheet(host, host.getString(R.string.bench_api_keys_title), 0.88f, secure = true)
        // Prevent screenshots/recents of sensitive API key entry.
        val statusMessages = mutableMapOf<OptionalProvider, Pair<String, Boolean>>()
        val drafts = mutableMapOf<OptionalProvider, String>()

        fun rebuild() {
            sheet.body.removeAllViews()
            val keys = session.snapshot().keys
            sheet.body.append(host.description(host.getString(R.string.bench_keys_privacy_note)))
            for (provider in OptionalProvider.entries) {
                val configured = keys.isConfigured(provider)
                val card = host.box(true).apply {
                    background = host.plate(colors.panel, 12, colors.line)
                    pad(12, 10)
                }
                card.append(host.box().apply {
                    append(host.label(provider.displayName, 15, colors.text, true), 1f)
                    val badgeText = host.getString(if (configured) R.string.bench_configured else R.string.bench_key_optional)
                    val badgeColor = if (configured) colors.positive else colors.muted
                    append(host.label(badgeText, 11, badgeColor, true).apply {
                        background = host.plate(colors.fill, 6, colors.edge)
                        pad(7, 3)
                    })
                })
                card.append(host.label(provider.host, 11, colors.muted).apply {
                    setPadding(0, host.d(2), 0, 0)
                })
                card.append(host.label(host.getString(provider.descriptionRes), 12, colors.muted).apply {
                    setPadding(0, host.d(4), 0, host.d(8))
                })

                val input = EditText(host).apply {
                    hint = host.getString(if (configured) R.string.bench_key_replace_hint else R.string.bench_key_paste_hint)
                    setSingleLine()
                    inputType = InputType.TYPE_CLASS_TEXT or
                        InputType.TYPE_TEXT_VARIATION_PASSWORD or
                        InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                    imeOptions = EditorInfo.IME_ACTION_DONE
                    setTextColor(colors.text)
                    setHintTextColor(colors.muted)
                    textSize = 14f
                    background = host.surface(colors.fill, 8)
                    pad(10, 8)
                    minimumHeight = host.d(44)
                    setText(drafts[provider].orEmpty())
                    changes { drafts[provider] = it }
                }
                card.append(input)

                val actions = host.box().apply {
                    setPadding(0, host.d(8), 0, 0)
                    append(host.button(host.getString(R.string.bench_save), primary = true) {
                        val raw = drafts[provider].orEmpty().trim()
                        if (raw.isEmpty()) return@button
                        drafts[provider] = ""
                        session.saveOptionalKey(provider, raw) { ok, err ->
                            statusMessages[provider] = if (err != null) err to true
                                else host.getString(if (ok) R.string.bench_key_saved else R.string.bench_key_removed) to false
                            rebuild()
                        }
                    })
                    if (configured) {
                        addView(
                            host.button(host.getString(R.string.remove)) {
                                drafts[provider] = ""
                                session.saveOptionalKey(provider, "") { _, err ->
                                    statusMessages[provider] = if (err != null) err to true
                                        else host.getString(R.string.bench_key_removed) to false
                                    rebuild()
                                }
                            },
                            LinearLayout.LayoutParams(-2, -2).apply { marginStart = host.d(8) }
                        )
                    }
                }
                card.append(actions)

                statusMessages[provider]?.let { (msg, isErr) ->
                    card.append(host.label(msg, 12, if (isErr) colors.negative else colors.positive, true).apply {
                        setPadding(0, host.d(6), 0, 0)
                    })
                }

                sheet.body.addView(card, LinearLayout.LayoutParams(-1, -2).apply {
                    setMargins(host.d(14), host.d(4), host.d(14), host.d(6))
                })
            }
        }
        rebuild()
        activeSheet = sheet
        host.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        sheet.onClose {
            host.window?.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
            if (activeSheet === sheet) activeSheet = null
        }
        sheet.show()
    }

    // ---- Styling helpers (flat monochrome, zero blue) ----

    private fun <T> rebuildSegmented(
        strip: LinearLayout,
        items: List<Pair<T, String>>,
        selected: T,
        onSelect: (T) -> Unit
    ) {
        strip.removeAllViews()
        strip.background = host.plate(colors.panel, 8, colors.line)
        strip.pad(2, 2)
        for ((value, title) in items) {
            val active = value == selected
            val cell = host.label(title, 12, if (active) colors.inverseText else colors.muted, active).apply {
                gravity = Gravity.CENTER
                pad(10, 6)
                minimumHeight = host.d(30)
                background = if (active) host.surface(colors.text, 6) else null
                setOnClickListener { if (!active) onSelect(value) }
            }
            strip.addView(cell, LinearLayout.LayoutParams(-2, -2))
        }
    }

    private fun compactPillButton(caption: String, click: () -> Unit): TextView =
        host.label(caption, 12, colors.text, true).apply {
            gravity = Gravity.CENTER
            pad(10, 6)
            minimumHeight = host.d(32)
            background = host.plate(colors.panel, 8, colors.edge)
            setOnClickListener { click() }
        }

    private fun addChip(strip: LinearLayout, caption: String, active: Boolean, click: () -> Unit) {
        val chip = host.label(caption, 12, if (active) colors.inverseText else colors.muted, active).apply {
            gravity = Gravity.CENTER
            pad(10, 5)
            minimumHeight = host.d(30)
            background = if (active) host.surface(colors.text, 7) else host.plate(colors.panel, 7, colors.line)
            setOnClickListener { click() }
        }
        strip.addView(chip, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = host.d(6) })
    }

    private fun addOverlayChip(shortCode: String, dotColor: Int, removable: Boolean, click: () -> Unit) {
        val chip = host.box().apply {
            background = host.plate(colors.panel, 6, colors.edge)
            pad(7, 3)
            addView(View(host).apply {
                background = host.surface(dotColor, 50)
            }, LinearLayout.LayoutParams(host.d(7), host.d(7)).apply { marginEnd = host.d(5) })
            append(host.label(if (removable) "$shortCode ×" else shortCode, 11, colors.text, true))
            if (removable) setOnClickListener { click() }
        }
        graphOverlayStrip.addView(chip, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = host.d(6) })
    }

    private fun Int?.orZero(): Int = this ?: 0
}
