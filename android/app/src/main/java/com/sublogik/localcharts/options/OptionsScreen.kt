package com.sublogik.localcharts.options

import android.app.Activity
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.drawable.Drawable
import android.graphics.drawable.RippleDrawable
import android.os.Handler
import android.os.Looper
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.BaseAdapter
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ProgressBar
import android.widget.TextView
import androidx.core.graphics.ColorUtils
import androidx.core.view.isVisible
import com.sublogik.localcharts.R
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.ui.BottomSheet
import com.sublogik.localcharts.ui.append
import com.sublogik.localcharts.ui.box
import com.sublogik.localcharts.ui.button
import com.sublogik.localcharts.ui.changes
import com.sublogik.localcharts.ui.choiceRow
import com.sublogik.localcharts.ui.d
import com.sublogik.localcharts.ui.dp
import com.sublogik.localcharts.ui.field
import com.sublogik.localcharts.ui.icon
import com.sublogik.localcharts.ui.inter
import com.sublogik.localcharts.ui.label
import com.sublogik.localcharts.ui.line
import com.sublogik.localcharts.ui.mark
import com.sublogik.localcharts.ui.pad
import com.sublogik.localcharts.ui.palette
import com.sublogik.localcharts.ui.plate
import com.sublogik.localcharts.ui.scroll
import com.sublogik.localcharts.ui.section
import com.sublogik.localcharts.ui.setMark
import com.sublogik.localcharts.ui.single
import com.sublogik.localcharts.ui.surface
import com.sublogik.localcharts.ui.tick
import okhttp3.OkHttpClient
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlin.math.abs

/** Retained across rotation & tab switches inside `MainActivity.Workspace`. Holds zero Views. */
internal class OptionsSession {
    var underlying: String = "AAPL"
    var selectedExpiryDay: Long? = null
    var sides: ChainSides? = null
    var strikeCount: StrikeCount = StrikeCount.TWENTY
    var preset: ColumnPreset = ColumnPreset.STANDARD
    var priorNonGreeksPreset: ColumnPreset = ColumnPreset.STANDARD
    var builderOpen: Boolean = false
    var paused: Boolean = false
    var filterQuery: String = ""
    val strategy: StrategyHistory = StrategyHistory()
    val cache: OptionsChainCache = OptionsChainCache(12)
    var currentChain: OptionChainData? = null
    var lastIssue: OptionsFetchResult? = null
    var initializedFromChart: Boolean = false
}

/**
 * Pure spot/change header diff tracker avoiding `Long.MIN_VALUE` bit-sentinel collisions
 * with IEEE-754 `-0.0` (`(-0.0).toBits() == Long.MIN_VALUE`) and ensuring initial `null`
 * renders always apply `changeLabel.isVisible = false`.
 */
internal class SpotHeaderRenderState {
    data class Diff(
        val spotChanged: Boolean,
        val spotValue: Double?,
        val changeChanged: Boolean,
        val changeValue: Double?
    )

    private var hasRenderedSpot = false
    private var renderedSpot: Double? = null
    private var hasRenderedChange = false
    private var renderedChange: Double? = null

    fun update(spot: Double?, changePct: Double?): Diff {
        val validSpot = spot?.takeIf { it.isFinite() && it > 0.0 }
        val validChg = changePct?.takeIf { it.isFinite() }?.let { if (it == 0.0) 0.0 else it }

        val spotChanged = !hasRenderedSpot || renderedSpot != validSpot
        if (spotChanged) {
            hasRenderedSpot = true
            renderedSpot = validSpot
        }
        val changeChanged = !hasRenderedChange || renderedChange != validChg
        if (changeChanged) {
            hasRenderedChange = true
            renderedChange = validChg
        }
        return Diff(spotChanged, validSpot, changeChanged, validChg)
    }
}

/**
 * Institutional Option Chain + Strictly Read-Only Strategy Builder for Android.
 * Flat monochrome aesthetic (zero blue), Dark/Light/Outdoor palette parity,
 * responsive across Phone Portrait, Phone Landscape, and Tablet.
 */
internal class OptionsScreen(
    private val host: Activity,
    private val session: OptionsSession,
    http: OkHttpClient,
    private val favorites: () -> List<Instrument>,
    private val openContractChart: (Instrument) -> Unit
) {
    private val client = OptionsClient(http, session.cache)
    private val main = Handler(Looper.getMainLooper())
    private val colors = host.palette
    private val isWideLayout = host.resources.configuration.screenWidthDp >= 720

    private var activeScreen = false
    private var loading = false
    private var fetchGen: Long = 0L
    private var pendingCalendarBackExpiry: Long? = null

    /** Wraps [face] inside a RippleDrawable so backgrounds are never wiped and compact sizing is preserved. */
    private fun View.pillAction(
        face: Drawable?,
        radiusDp: Int = 8,
        description: String? = null,
        minWidthDp: Int = 44,
        minHeightDp: Int = 36,
        click: () -> Unit
    ) {
        background = RippleDrawable(
            ColorStateList.valueOf(colors.ripple),
            face,
            host.surface(-1, radiusDp)
        )
        minimumWidth = host.d(minWidthDp)
        minimumHeight = host.d(minHeightDp)
        if (description != null) {
            contentDescription = description
            tooltipText = description
        }
        isFocusable = true
        setOnClickListener { click() }
    }

    private fun View.setPillFace(face: Drawable?, radiusDp: Int = 8) {
        background = RippleDrawable(
            ColorStateList.valueOf(colors.ripple),
            face,
            host.surface(-1, radiusDp)
        )
    }

    private val autoRefreshRunnable = Runnable {
        if (activeScreen && !session.paused) {
            fetchCurrent(forceRefresh = true)
        }
    }

    val root: LinearLayout = host.box(true).apply {
        setBackgroundColor(colors.base)
        isMotionEventSplittingEnabled = false
    }

    // Header widgets
    private val tickerMark = host.mark(session.underlying, 30)
    private val tickerLabel = host.label(session.underlying, 17, strong = true).single()
    private val spotLabel = host.label("—", 16, strong = true).single()
    private val changeLabel = host.label("", 13, colors.muted, strong = true).single()
    private val builderTogglePill = host.label("", 12, colors.text, strong = true)
    private val pauseButton = host.icon(R.drawable.lc_eye, host.getString(R.string.options_pause)) {
        togglePause()
    }
    private val metricsStrip = host.box()
    private val expiryStrip = host.box()
    private val expiryScroll = HorizontalScrollView(host).apply {
        isHorizontalScrollBarEnabled = false
        addView(expiryStrip)
    }

    // Filter / control strip widgets
    private val callsBtn = host.label(host.getString(R.string.options_calls), 12, strong = true)
    private val bothBtn = host.label(host.getString(R.string.options_both), 12, strong = true)
    private val putsBtn = host.label(host.getString(R.string.options_puts), 12, strong = true)
    private val strikesBtn = host.label("", 12, colors.text, strong = true)
    private val greeksBtn = host.label(host.getString(R.string.options_greeks), 12, strong = true)
    private val filterField = host.field(host.getString(R.string.options_filter_hint)).apply {
        textSize = 13f
        minimumHeight = host.d(36)
        setPadding(host.d(10), host.d(4), host.d(10), host.d(4))
        imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
    }
    private val filterClear = host.icon(R.drawable.lc_close, host.getString(R.string.clear_search)) {
        filterField.setText("")
    }.apply {
        minimumWidth = host.d(36)
        minimumHeight = host.d(36)
        isVisible = false
    }
    private val occJumpBtn = host.label("", 12, colors.inverseText, strong = true).apply {
        isVisible = false
        pad(10, 6)
        gravity = Gravity.CENTER
    }

    // Table & body widgets
    private val workspaceSplit = host.box(vertical = !isWideLayout)
    private val tableFrame = FrameLayout(host)
    private val tableHeaderRow = host.box()
    private val tableAdapter = ChainAdapter()
    private val tableList = ListView(host).apply {
        divider = null
        dividerHeight = 0
        isVerticalScrollBarEnabled = false
        adapter = tableAdapter
    }
    private val tableColumnContainer = host.box(true).apply {
        append(tableHeaderRow)
        line()
        addView(tableList, LinearLayout.LayoutParams(-1, 0, 1f))
    }
    private val tableHScroll = HorizontalScrollView(host).apply {
        isHorizontalScrollBarEnabled = false
        isFillViewport = true
        addView(tableColumnContainer, FrameLayout.LayoutParams(-2, -1))
    }

    // Loading / empty / unsupported state overlay
    private val progressSpinner = ProgressBar(host).apply {
        indeterminateTintList = ColorStateList.valueOf(colors.muted)
    }
    private val stateText = host.label("", 14, colors.muted).apply {
        gravity = Gravity.CENTER
        pad(24, 10)
    }
    private val stateRetryBtn = host.button(host.getString(R.string.retry)) {
        fetchCurrent(forceRefresh = true)
    }
    private val stateBox = host.box(true).apply {
        gravity = Gravity.CENTER
        addView(progressSpinner, LinearLayout.LayoutParams(host.d(28), host.d(28)))
        append(stateText)
        addView(stateRetryBtn)
        isVisible = false
    }

    // Strategy Builder container (strictly read-only)
    private val builderDivider = View(host).apply { setBackgroundColor(colors.line) }
    private val builderPanel = host.box(true).apply {
        setBackgroundColor(colors.panel)
        isVisible = false
    }
    private val builderUndoBtn = host.icon(R.drawable.lc_undo, host.getString(R.string.draw_undo)) {
        if (session.strategy.undo()) renderBuilderAndRows()
    }
    private val builderRedoBtn = host.icon(R.drawable.lc_redo, host.getString(R.string.draw_redo)) {
        if (session.strategy.redo()) renderBuilderAndRows()
    }
    private val builderClearBtn = host.icon(R.drawable.lc_remove, host.getString(R.string.options_adj_clear)) {
        session.strategy.clear()
        renderBuilderAndRows()
    }
    private val presetsStrip = host.box()
    private val adjustersStrip = host.box()
    private val legChipsStrip = host.box()
    private val builderSummaryLine1 = host.label("", 13, colors.text, strong = true)
    private val builderSummaryLine2 = host.label("", 12, colors.muted)
    private val builderEmptyLabel = host.label(
        host.getString(R.string.options_builder_empty), 13, colors.muted
    ).apply {
        gravity = Gravity.CENTER
        pad(16, 14)
    }
    private val payoffChart = PayoffChartView(host)

    // Precomputed palette tints (allocated once instead of per row/bind).
    private val itmBgColor = ColorUtils.setAlphaComponent(colors.text, if (colors.dark) 18 else 12)
    private val emBorderActiveColor = ColorUtils.setAlphaComponent(colors.amber, 140)
    private val callOiBarColor = ColorUtils.setAlphaComponent(colors.negative, 38)
    private val putOiBarColor = ColorUtils.setAlphaComponent(colors.positive, 38)
    private val buyChipBgColor = ColorUtils.setAlphaComponent(colors.positive, 26)
    private val buyChipBorderColor = ColorUtils.setAlphaComponent(colors.positive, 140)
    private val sellChipBgColor = ColorUtils.setAlphaComponent(colors.negative, 26)
    private val sellChipBorderColor = ColorUtils.setAlphaComponent(colors.negative, 140)

    // Cached chain & strategy analytics + view pools (avoid view re-inflation and recomputation).
    private var currentAnalytics: ChainAnalytics? = null
    private val strategyAnalysisCache = StrategyAnalysisCache()
    private var visibleColumns: List<OptionColumn> = session.preset.columns
    private var renderedItems: List<ChainItem> = emptyList()
    private var currentPeakOi: Long = 0L
    private var currentMaxPain: Double? = null
    private var currentEm: ExpectedMove? = null
    private var effectiveSides: ChainSides = resolveSides()
    private var lastHeaderSig: String = ""
    private var currentRowLayoutSig: String = ""
    private var renderedTickerSym: String? = null
    private val spotHeaderState = SpotHeaderRenderState()
    private var renderedBuilderLegCount: Int = -1
    private var renderedBuilderOpen: Boolean? = null
    private var renderedControlsSig: String = ""

    private val metricChipPool = ArrayList<TextView>(8)
    private var lastMetricSpecs: List<Pair<String, Int>> = emptyList()

    private class ExpiryChipHolder(
        val container: LinearLayout,
        val mainLabel: TextView,
        val weeklyBadge: TextView,
        var expiryDay: Long = 0L,
        var selected: Boolean = false
    )
    private val expiryChipPool = ArrayList<ExpiryChipHolder>(24)
    private var renderedExpiries: List<Long> = emptyList()
    private var renderedSelectedExpiry: Long? = null
    private var renderedExpiryTodayDay: Long = Long.MIN_VALUE

    private enum class AdjusterKind {
        SHIFT_UP, SHIFT_DOWN, WIDEN, NARROW, QTY_UP, QTY_DOWN, FLIP
    }
    private val presetButtons = ArrayList<Pair<StrategyPreset, TextView>>(StrategyPreset.QUICK.size)
    private var renderedActivePreset: StrategyPreset? = null
    private val adjusterButtons = ArrayList<Pair<AdjusterKind, TextView>>(AdjusterKind.entries.size)
    private var renderedAdjHasLegs: Boolean? = null
    private var renderedAdjMultiLeg: Boolean? = null

    private class LegChipHolder(
        val container: LinearLayout,
        val minusBtn: TextView,
        val labelBtn: TextView,
        val plusBtn: TextView,
        val removeBtn: TextView,
        var boundIndex: Int = -1
    )
    private val legChipPool = ArrayList<LegChipHolder>(StrategyBasket.MAX_LEGS)
    private var renderedLegs: List<StrategyLeg>? = null

    private sealed class ChainItem {
        data class StrikeRow(
            val rowIndex: Int,
            val row: ChainRow,
            val nearUpperEm: Boolean,
            val nearLowerEm: Boolean
        ) : ChainItem()

        data class SpotDivider(val spot: Double) : ChainItem()
    }

    init {
        session.strategy.selectUnderlying(session.underlying)
        buildLayout()
        if (session.filterQuery.isNotEmpty()) {
            filterField.setText(session.filterQuery)
        }
        renderAll()
    }

    /** Optionally seeds initial underlying from the active chart if user hasn't picked one yet. */
    fun seedFromChart(instrument: Instrument?) {
        if (session.initializedFromChart || instrument == null) return
        session.initializedFromChart = true
        if (instrument.feed == Instrument.YAHOO &&
            OptionsJsonParser.preflightUnsupported(instrument.symbol) == null &&
            OccParser.parse(instrument.symbol) == null
        ) {
            if (!session.underlying.equals(instrument.symbol, ignoreCase = true)) {
                switchUnderlying(instrument.symbol, fetchNow = false)
            }
        }
    }

    fun active() {
        activeScreen = true
        val chain = session.currentChain
        val stale = chain == null ||
            !chain.underlying.equals(session.underlying, ignoreCase = true) ||
            (System.currentTimeMillis() - chain.fetchedAtMs) > AUTO_REFRESH_MS
        if (!session.paused && stale) {
            fetchCurrent(forceRefresh = false)
        } else {
            renderAll()
            scheduleNextRefresh()
        }
    }

    fun pause() {
        activeScreen = false
        fetchGen++
        loading = false
        pendingCalendarBackExpiry = null
        main.removeCallbacks(autoRefreshRunnable)
        client.cancelPending()
    }

    fun close() {
        pause()
        client.close()
    }

    private fun resolveSides(): ChainSides {
        session.sides?.let { return it }
        return if (host.resources.configuration.screenWidthDp >= 600) ChainSides.BOTH else ChainSides.CALLS
    }

    private fun buildLayout() = with(host) {
        // Row 1: Top ticker + live spot + action buttons
        val tickerPicker = box().apply {
            pad(8, 4)
            append(tickerMark)
            append(tickerLabel.apply {
                setPaddingRelative(d(8), 0, d(4), 0)
                setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.lc_down, 0)
                compoundDrawableTintList = ColorStateList.valueOf(colors.muted)
                compoundDrawablePadding = d(2)
            })
            pillAction(
                face = plate(colors.panel, 10, colors.line),
                radiusDp = 10,
                description = getString(R.string.options_ticker_title),
                minHeightDp = 44
            ) { showTickerSheet() }
        }

        val spotBox = box(true).apply {
            setPaddingRelative(d(10), 0, d(6), 0)
            append(spotLabel)
            append(changeLabel)
        }

        builderTogglePill.apply {
            gravity = Gravity.CENTER
            pad(10, 6)
            pillAction(
                face = plate(colors.panel, 8, colors.line),
                radiusDp = 8,
                description = getString(R.string.options_builder_title),
                minHeightDp = 40
            ) {
                session.builderOpen = !session.builderOpen
                renderAll()
            }
        }

        val columnsBtn = icon(R.drawable.lc_list, getString(R.string.options_columns)) {
            showColumnsSheet()
        }
        val refreshBtn = icon(R.drawable.lc_refresh, getString(R.string.refresh)) {
            fetchCurrent(forceRefresh = true)
        }

        val topBar = box().apply {
            pad(10, 6)
            append(tickerPicker)
            append(spotBox, 1f)
            append(builderTogglePill)
            append(pauseButton)
            append(columnsBtn)
            append(refreshBtn)
        }
        root.append(topBar)

        // Row 2: Metrics summary strip (EM, P/C OI, P/C Vol, Max Pain, Delayed)
        val metricsScroll = HorizontalScrollView(host).apply {
            isHorizontalScrollBarEnabled = false
            addView(metricsStrip.apply { setPadding(d(10), d(2), d(10), d(4)) })
        }
        root.append(metricsScroll)

        // Row 3: Horizontal expiry chips
        expiryStrip.setPadding(d(10), d(2), d(10), d(6))
        root.append(expiryScroll)

        // Row 4: Controls strip (Calls|Both|Puts, Strike count, Greeks toggle, Strike/OCC filter)
        fun styleSegBtn(btn: TextView, side: ChainSides) {
            btn.gravity = Gravity.CENTER
            btn.pad(10, 6)
            btn.pillAction(face = null, radiusDp = 7, description = btn.text.toString(), minWidthDp = 44, minHeightDp = 36) {
                session.sides = side
                effectiveSides = side
                renderControls()
                renderTable(recenterOnStrike = side == ChainSides.BOTH)
            }
        }
        styleSegBtn(callsBtn, ChainSides.CALLS)
        styleSegBtn(bothBtn, ChainSides.BOTH)
        styleSegBtn(putsBtn, ChainSides.PUTS)

        val sidesGroup = box().apply {
            background = plate(colors.panel, 9, colors.line)
            pad(2, 2)
            append(callsBtn)
            append(bothBtn)
            append(putsBtn)
        }

        strikesBtn.apply {
            gravity = Gravity.CENTER
            pad(10, 6)
            pillAction(
                face = plate(colors.panel, 8, colors.line),
                radiusDp = 8,
                description = getString(R.string.options_col_strike),
                minWidthDp = 44,
                minHeightDp = 36
            ) { showStrikeCountSheet() }
        }

        greeksBtn.apply {
            gravity = Gravity.CENTER
            pad(10, 6)
            pillAction(
                face = plate(colors.panel, 8, colors.line),
                radiusDp = 8,
                description = getString(R.string.options_greeks),
                minWidthDp = 48,
                minHeightDp = 36
            ) { toggleGreeksQuick() }
        }

        val filterBox = box().apply {
            background = plate(colors.panel, 9, colors.line)
            setPaddingRelative(d(4), 0, d(2), 0)
            filterField.background = null
            addView(filterField, LinearLayout.LayoutParams(d(138), d(36)))
            append(filterClear)
        }
        filterField.changes { text ->
            session.filterQuery = text
            filterClear.isVisible = text.isNotEmpty()
            updateOccJumpChip(text)
            renderTable(recenterOnStrike = false)
        }

        val controlsInner = box().apply {
            setPadding(d(10), d(2), d(10), d(6))
            addView(sidesGroup, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = d(6) })
            addView(strikesBtn, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = d(6) })
            addView(greeksBtn, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = d(6) })
            addView(filterBox, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = d(6) })
            addView(occJumpBtn, LinearLayout.LayoutParams(-2, -2))
        }
        root.append(HorizontalScrollView(host).apply {
            isHorizontalScrollBarEnabled = false
            addView(controlsInner)
        })
        root.line()

        // Main split workspace: Chain Table + Strategy Builder (bottom drawer on portrait, side sheet on wide)
        tableFrame.addView(tableHScroll, FrameLayout.LayoutParams(-1, -1))
        tableFrame.addView(stateBox, FrameLayout.LayoutParams(-1, -1))

        buildStrategyBuilderPanel()

        if (isWideLayout) {
            workspaceSplit.addView(tableFrame, LinearLayout.LayoutParams(0, -1, 1.35f))
            workspaceSplit.addView(builderDivider, LinearLayout.LayoutParams(1, -1))
            workspaceSplit.addView(builderPanel, LinearLayout.LayoutParams(0, -1, 1f))
        } else {
            workspaceSplit.addView(tableFrame, LinearLayout.LayoutParams(-1, 0, 1f))
            workspaceSplit.addView(builderDivider, LinearLayout.LayoutParams(-1, 1))
            workspaceSplit.addView(builderPanel, LinearLayout.LayoutParams(-1, -2))
        }
        root.addView(workspaceSplit, LinearLayout.LayoutParams(-1, 0, 1f))
    }

    private fun buildStrategyBuilderPanel() = with(host) {
        val headerRow = box().apply {
            setPaddingRelative(d(12), d(4), d(4), d(2))
            append(box(true).apply {
                append(label(getString(R.string.options_builder_title), 14, colors.text, strong = true))
                append(label(getString(R.string.options_read_only), 11, colors.muted))
            }, 1f)
            append(builderUndoBtn)
            append(builderRedoBtn)
            append(builderClearBtn)
            append(icon(R.drawable.lc_close, getString(R.string.close_label)) {
                session.builderOpen = false
                renderAll()
            })
        }

        val presetsScroll = HorizontalScrollView(host).apply {
            isHorizontalScrollBarEnabled = false
            addView(presetsStrip.apply { setPadding(d(10), d(4), d(10), d(4)) })
        }
        for (preset in StrategyPreset.QUICK) {
            val title = presetTitle(preset)
            val pill = label(title, 12, colors.text, strong = false).apply {
                gravity = Gravity.CENTER
                pad(10, 6)
                pillAction(
                    face = plate(colors.base, 8, colors.line),
                    radiusDp = 8,
                    description = title,
                    minHeightDp = 36
                ) {
                    tick()
                    applyPreset(preset)
                }
            }
            presetsStrip.addView(pill, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = d(6) })
            presetButtons.add(preset to pill)
        }

        val adjustersScroll = HorizontalScrollView(host).apply {
            isHorizontalScrollBarEnabled = false
            addView(adjustersStrip.apply { setPadding(d(10), d(2), d(10), d(4)) })
        }
        fun createAdjButton(kind: AdjusterKind, labelRes: Int) {
            val title = getString(labelRes)
            val pill = label(title, 11, colors.muted, strong = true).apply {
                gravity = Gravity.CENTER
                pad(9, 5)
                alpha = 0.42f
                isEnabled = false
                pillAction(
                    face = plate(colors.base, 7, colors.line),
                    radiusDp = 7,
                    description = title,
                    minWidthDp = 40,
                    minHeightDp = 34
                ) {
                    if (!isEnabled) return@pillAction
                    val next = runAdjuster(kind) ?: return@pillAction
                    tick()
                    session.strategy.commit(next, preset = null)
                    renderBuilderAndRows()
                }
            }
            adjustersStrip.addView(pill, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = d(6) })
            adjusterButtons.add(kind to pill)
        }
        createAdjButton(AdjusterKind.SHIFT_UP, R.string.options_adj_shift_up)
        createAdjButton(AdjusterKind.SHIFT_DOWN, R.string.options_adj_shift_down)
        createAdjButton(AdjusterKind.WIDEN, R.string.options_adj_widen)
        createAdjButton(AdjusterKind.NARROW, R.string.options_adj_narrow)
        createAdjButton(AdjusterKind.QTY_UP, R.string.options_adj_qty_up)
        createAdjButton(AdjusterKind.QTY_DOWN, R.string.options_adj_qty_down)
        createAdjButton(AdjusterKind.FLIP, R.string.options_adj_flip)

        val legsScroll = HorizontalScrollView(host).apply {
            isHorizontalScrollBarEnabled = false
            addView(legChipsStrip.apply { setPadding(d(10), d(2), d(10), d(4)) })
        }

        val summaryBox = box(true).apply {
            pad(12, 4)
            append(builderSummaryLine1.apply { maxLines = 2 })
            append(builderSummaryLine2.apply {
                maxLines = 2
                setPadding(0, d(2), 0, 0)
            })
        }

        val chartHeight = d(if (isWideLayout) 176 else 132)
        val innerContent = box(true).apply {
            append(presetsScroll)
            append(adjustersScroll)
            append(legsScroll)
            append(builderEmptyLabel)
            append(summaryBox)
            addView(payoffChart, LinearLayout.LayoutParams(-1, chartHeight).apply {
                setMargins(d(10), d(4), d(10), d(10))
            })
        }

        builderPanel.append(headerRow)
        builderPanel.line()
        if (isWideLayout) {
            builderPanel.addView(scroll(innerContent), LinearLayout.LayoutParams(-1, 0, 1f))
        } else {
            val maxDrawerH = (resources.displayMetrics.heightPixels * 0.44f).toInt().coerceAtLeast(d(260))
            val scroller = scroll(innerContent)
            builderPanel.addView(scroller, LinearLayout.LayoutParams(-1, -2).apply {
                // Constrain drawer on compact portrait phones so the option chain remains visible.
                if (resources.configuration.screenHeightDp < 720) {
                    height = minOf(maxDrawerH, d(290))
                }
            })
        }
    }

    private fun togglePause() {
        session.paused = !session.paused
        if (session.paused) {
            fetchGen++
            loading = false
            pendingCalendarBackExpiry = null
            main.removeCallbacks(autoRefreshRunnable)
            client.cancelPending()
            renderStateOverlay()
        } else if (activeScreen) {
            fetchCurrent(forceRefresh = true)
        }
        renderMetrics()
        renderControls()
    }

    private fun toggleGreeksQuick() {
        if (session.preset == ColumnPreset.GREEKS) {
            session.preset = session.priorNonGreeksPreset
        } else {
            session.priorNonGreeksPreset = session.preset
            session.preset = ColumnPreset.GREEKS
        }
        renderControls()
        renderTable(recenterOnStrike = false)
    }

    private fun switchUnderlying(symbol: String, targetExpiry: Long? = null, fetchNow: Boolean = true) {
        val cleaned = symbol.trim().uppercase(Locale.US)
        if (cleaned.isEmpty()) return
        fetchGen++
        val changed = !cleaned.equals(session.underlying, ignoreCase = true)
        session.underlying = cleaned
        if (changed) {
            session.selectedExpiryDay = targetExpiry
            session.currentChain = null
            session.lastIssue = null
            session.strategy.selectUnderlying(cleaned)
        } else if (targetExpiry != null) {
            session.selectedExpiryDay = targetExpiry
        }
        pendingCalendarBackExpiry = null
        if (fetchNow) fetchCurrent(forceRefresh = false) else renderAll()
    }

    private fun selectExpiry(expiryDay: Long) {
        if (session.selectedExpiryDay == expiryDay && session.currentChain?.expiryDay == expiryDay) return
        fetchGen++
        session.selectedExpiryDay = expiryDay
        pendingCalendarBackExpiry = null
        fetchCurrent(forceRefresh = false)
    }

    private fun fetchCurrent(forceRefresh: Boolean) {
        main.removeCallbacks(autoRefreshRunnable)
        val gen = ++fetchGen
        val sym = session.underlying
        val exp = session.selectedExpiryDay
        loading = true
        session.lastIssue = null
        renderHeader()
        renderStateOverlay()

        client.fetch(sym, exp, forceRefresh) { result ->
            main.post {
                if (gen != fetchGen || !activeScreen || session.paused) return@post
                loading = false
                when (result) {
                    is OptionsFetchResult.Success -> {
                        session.currentChain = result.chain
                        session.selectedExpiryDay = result.chain.expiryDay
                        session.lastIssue = null
                        session.strategy.selectUnderlying(result.chain.underlying)
                        session.strategy.refreshQuotes(session.cache.snapshotFor(result.chain.underlying))
                        renderAll()
                        scheduleNextRefresh()
                        if (activeScreen && !session.paused) {
                            client.prefetchAdjacent(result.chain)
                        }
                    }
                    is OptionsFetchResult.Unsupported -> {
                        session.currentChain = null
                        session.lastIssue = result
                        renderAll()
                    }
                    is OptionsFetchResult.Failure -> {
                        session.lastIssue = result
                        renderAll()
                    }
                }
            }
        }
    }

    private fun scheduleNextRefresh() {
        main.removeCallbacks(autoRefreshRunnable)
        if (activeScreen && !session.paused && session.currentChain != null) {
            main.postDelayed(autoRefreshRunnable, AUTO_REFRESH_MS)
        }
    }

    private fun updateOccJumpChip(raw: String) {
        val parsed = parseContractQuery(raw)
        if (parsed is ContractFilter.Occ) {
            val occ = parsed.contract
            occJumpBtn.text = host.getString(R.string.options_occ_jump, occ.root)
            occJumpBtn.isVisible = true
            occJumpBtn.pillAction(
                face = host.surface(colors.pill, 8),
                radiusDp = 8,
                description = occ.name(),
                minHeightDp = 36
            ) {
                val occSymbol = raw.trim().uppercase(Locale.US)
                openContractChart(Instrument(Instrument.YAHOO, occSymbol))
            }
            if (!occ.root.equals(session.underlying, ignoreCase = true) ||
                session.selectedExpiryDay != occ.expiryDay
            ) {
                // Allow jumping the chain straight to the OCC contract's expiry if user presses Enter.
                filterField.setOnEditorActionListener { _, actionId, _ ->
                    if (actionId == EditorInfo.IME_ACTION_DONE) {
                        switchUnderlying(occ.root, targetExpiry = occ.expiryDay, fetchNow = true)
                        true
                    } else false
                }
            } else {
                filterField.setOnEditorActionListener(null)
            }
        } else {
            occJumpBtn.isVisible = false
            filterField.setOnEditorActionListener(null)
        }
    }

    /**
     * Live spot-tick fast path mirroring PC `OptionChainHost::update_snapshot_meta`:
     * updates underlying `spot` / `changePct` in place without rebuilding `rows`, rescanning
     * spot-invariant structural metrics (`ratios`, `maxPain`, `peakOpenInterest`), or redrawing
     * unchanged header/expiry/control widgets, while cleanly invalidating `ChainAnalytics` and
     * `StrategyAnalysisCache` whenever `spot` actually changes.
     */
    fun updateUnderlyingSpot(spot: Double?, changePct: Double? = null) {
        if (session.paused) return
        val chain = session.currentChain ?: return
        val nextSpot = spot?.takeIf { it.isFinite() && it > 0.0 } ?: chain.spot
        val nextChange = changePct?.takeIf { it.isFinite() } ?: chain.changePct
        val updated = chain.withUpdatedSpot(nextSpot, nextChange)
        if (updated === chain) return

        val spotChanged = updated.spot?.toBits() != chain.spot?.toBits()
        session.currentChain = updated
        session.cache.put(updated)

        renderSpotAndChange(updated.spot, updated.changePct)
        if (!spotChanged) return

        renderMetrics()
        renderTable(recenterOnStrike = false)
        renderBuilder()
    }

    private fun renderAll() {
        effectiveSides = resolveSides()
        renderHeader()
        renderMetrics()
        renderExpiries()
        renderControls()
        renderStateOverlay()
        renderTable(recenterOnStrike = false)
        renderBuilder()
    }

    private fun renderBuilderAndRows() {
        renderHeader()
        tableAdapter.notifyDataSetChanged()
        renderBuilder()
    }

    private fun renderSpotAndChange(spot: Double?, chg: Double?) {
        val diff = spotHeaderState.update(spot, chg)
        if (diff.spotChanged) {
            spotLabel.text = diff.spotValue?.let { formatMoney(it) } ?: "—"
        }
        if (diff.changeChanged) {
            val validChg = diff.changeValue
            if (validChg != null) {
                changeLabel.text = String.format(Locale.US, "%+.2f%%", validChg)
                changeLabel.setTextColor(colors.movement(validChg))
                changeLabel.isVisible = true
            } else {
                changeLabel.text = ""
                changeLabel.isVisible = false
            }
        }
    }

    private fun renderHeader() {
        val chain = session.currentChain
        val sym = chain?.underlying ?: session.underlying
        if (sym != renderedTickerSym) {
            renderedTickerSym = sym
            tickerMark.setMark(sym)
            tickerLabel.text = sym
        }

        renderSpotAndChange(chain?.spot, chain?.changePct)

        val legCount = session.strategy.basket.legs.size
        val open = session.builderOpen
        if (legCount != renderedBuilderLegCount || open != renderedBuilderOpen) {
            renderedBuilderLegCount = legCount
            renderedBuilderOpen = open
            val baseTitle = host.getString(R.string.options_builder)
            builderTogglePill.text = if (legCount > 0) "$baseTitle ($legCount)" else baseTitle
            builderTogglePill.setTextColor(if (open) colors.inverseText else colors.text)
            builderTogglePill.setPillFace(
                if (open) host.surface(colors.pill, 8)
                else host.plate(colors.panel, 8, colors.line),
                radiusDp = 8
            )
        }
    }

    private fun renderMetrics() = with(host) {
        val chain = session.currentChain
        if (chain == null) {
            currentAnalytics = null
            currentEm = null
            currentMaxPain = null
            currentPeakOi = 0L
            if (lastMetricSpecs.isNotEmpty()) {
                lastMetricSpecs = emptyList()
                for (i in metricChipPool.indices) metricChipPool[i].isVisible = false
            }
            return@with
        }
        val todayNy = LocalDate.now(ZoneId.of("America/New_York")).toEpochDay()
        val analytics = chain.analytics(chain.fetchedAtMs, todayNy)
        currentAnalytics = analytics
        val em = analytics.expectedMove
        val ratios = analytics.ratios
        val mp = analytics.maxPain
        currentEm = em
        currentMaxPain = mp
        currentPeakOi = analytics.peakOpenInterest

        val specs = ArrayList<Pair<String, Int>>(6)
        if (analytics.isMarketClosedLastOnly) {
            specs.add(getString(R.string.options_market_closed_last) to colors.muted)
        }
        if (em != null) {
            specs.add(
                getString(
                    R.string.options_em_label,
                    formatMoney(em.dollars),
                    String.format(Locale.US, "%.1f", em.percent)
                ) to colors.text
            )
        }
        ratios.putCallOi?.let {
            specs.add(getString(R.string.options_pc_oi, String.format(Locale.US, "%.2f", it)) to colors.text)
        }
        ratios.putCallVol?.let {
            specs.add(getString(R.string.options_pc_vol, String.format(Locale.US, "%.2f", it)) to colors.text)
        }
        mp?.let {
            specs.add(getString(R.string.options_max_pain, "$" + OccParser.strikeText(it)) to colors.text)
        }
        specs.add(
            (if (session.paused) getString(R.string.options_paused) else getString(R.string.options_delayed_note)) to
                (if (session.paused) colors.amber else colors.muted)
        )

        if (specs == lastMetricSpecs) return@with
        lastMetricSpecs = specs

        for (i in specs.indices) {
            val (text, accent) = specs[i]
            val chip = if (i < metricChipPool.size) {
                metricChipPool[i]
            } else {
                label("", 11, colors.text, strong = false).apply {
                    pad(8, 4)
                    background = plate(colors.panel, 7, colors.line)
                    metricsStrip.addView(this, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = d(6) })
                    metricChipPool.add(this)
                }
            }
            chip.text = text
            chip.setTextColor(accent)
            chip.isVisible = true
        }
        for (i in specs.size until metricChipPool.size) {
            metricChipPool[i].isVisible = false
        }
    }

    private fun styleExpiryChip(holder: ExpiryChipHolder, on: Boolean) = with(host) {
        if (holder.selected == on && holder.container.background != null) return@with
        holder.selected = on
        holder.mainLabel.setTextColor(if (on) colors.inverseText else colors.text)
        holder.mainLabel.typeface = inter(on)
        holder.weeklyBadge.setTextColor(if (on) colors.inverseText else colors.muted)
        holder.container.setPillFace(
            if (on) surface(colors.pill, 8) else plate(colors.panel, 8, colors.line),
            radiusDp = 8
        )
    }

    private fun renderExpiries() = with(host) {
        val chain = session.currentChain
        if (chain == null) {
            if (renderedExpiries.isNotEmpty()) {
                renderedExpiries = emptyList()
                renderedSelectedExpiry = null
                for (i in expiryChipPool.indices) expiryChipPool[i].container.isVisible = false
            }
            return@with
        }
        val todayNy = LocalDate.now(ZoneId.of("America/New_York")).toEpochDay()
        val selected = session.selectedExpiryDay ?: chain.expiryDay

        // Fast diff path: same expiries & day -> only update the 1–2 chips whose selection changed.
        if (chain.expiries == renderedExpiries && todayNy == renderedExpiryTodayDay) {
            if (selected == renderedSelectedExpiry) return@with
            val prev = renderedSelectedExpiry
            renderedSelectedExpiry = selected
            for (i in chain.expiries.indices) {
                val h = expiryChipPool[i]
                if (h.expiryDay == prev) styleExpiryChip(h, on = false)
                else if (h.expiryDay == selected) styleExpiryChip(h, on = true)
            }
            return@with
        }

        renderedExpiries = chain.expiries
        renderedSelectedExpiry = selected
        renderedExpiryTodayDay = todayNy

        for (i in chain.expiries.indices) {
            val day = chain.expiries[i]
            val on = day == selected
            val dte = (day - todayNy).coerceAtLeast(0L)
            val dateStr = LocalDate.ofEpochDay(day).format(EXPIRY_CHIP_FMT)
            val text = getString(R.string.options_expiry_days, dateStr, dte)
            val weekly = OptionsMath.isWeeklyExpiry(day)

            val holder = if (i < expiryChipPool.size) {
                expiryChipPool[i]
            } else {
                val mainLbl = label("", 12, colors.text, strong = false)
                val wkBadge = label(getString(R.string.options_weekly_badge), 10, colors.muted, strong = true).apply {
                    setPaddingRelative(d(5), 0, 0, 0)
                }
                val boxView = box().apply {
                    gravity = Gravity.CENTER
                    pad(10, 6)
                    append(mainLbl)
                    append(wkBadge)
                }
                val h = ExpiryChipHolder(boxView, mainLbl, wkBadge)
                boxView.pillAction(
                    face = plate(colors.panel, 8, colors.line),
                    radiusDp = 8,
                    description = text,
                    minHeightDp = 36
                ) {
                    boxView.tick()
                    selectExpiry(h.expiryDay)
                }
                expiryStrip.addView(boxView, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = d(6) })
                expiryChipPool.add(h)
                h
            }
            holder.expiryDay = day
            holder.mainLabel.text = text
            holder.weeklyBadge.isVisible = weekly
            holder.container.contentDescription = text
            holder.container.tooltipText = text
            holder.container.isVisible = true
            holder.selected = !on // Force initial style sync when rebound.
            styleExpiryChip(holder, on)
        }
        for (i in chain.expiries.size until expiryChipPool.size) {
            expiryChipPool[i].container.isVisible = false
        }
    }

    private fun renderControls() = with(host) {
        val greeksOn = session.preset == ColumnPreset.GREEKS
        val sig = "${effectiveSides.name}:${session.strikeCount.name}:$greeksOn:${session.paused}"
        if (sig == renderedControlsSig) return@with
        renderedControlsSig = sig

        fun styleSeg(btn: TextView, active: Boolean) {
            btn.setTextColor(if (active) colors.inverseText else colors.muted)
            btn.setPillFace(if (active) surface(colors.pill, 7) else null, radiusDp = 7)
        }
        styleSeg(callsBtn, effectiveSides == ChainSides.CALLS)
        styleSeg(bothBtn, effectiveSides == ChainSides.BOTH)
        styleSeg(putsBtn, effectiveSides == ChainSides.PUTS)

        strikesBtn.text = session.strikeCount.limit?.toString() ?: getString(R.string.options_all)
        strikesBtn.setPillFace(plate(colors.panel, 8, colors.line), radiusDp = 8)

        greeksBtn.setTextColor(if (greeksOn) colors.inverseText else colors.text)
        greeksBtn.setPillFace(
            if (greeksOn) surface(colors.pill, 8) else plate(colors.panel, 8, colors.line),
            radiusDp = 8
        )

        pauseButton.setImageResource(if (session.paused) R.drawable.lc_eye_off else R.drawable.lc_eye)
        pauseButton.imageTintList = ColorStateList.valueOf(if (session.paused) colors.amber else colors.text)
        pauseButton.contentDescription = getString(
            if (session.paused) R.string.options_resume else R.string.options_pause
        )
        pauseButton.tooltipText = pauseButton.contentDescription
    }

    private fun renderStateOverlay() {
        val chain = session.currentChain
        val issue = session.lastIssue
        when {
            loading && chain == null -> {
                stateBox.isVisible = true
                progressSpinner.isVisible = true
                stateText.text = host.getString(R.string.options_loading)
                stateRetryBtn.isVisible = false
                tableHScroll.isVisible = false
            }
            chain == null && issue is OptionsFetchResult.Unsupported -> {
                stateBox.isVisible = true
                progressSpinner.isVisible = false
                stateText.text = unsupportedMessage(issue)
                stateRetryBtn.isVisible = false
                tableHScroll.isVisible = false
            }
            chain == null && issue is OptionsFetchResult.Failure -> {
                stateBox.isVisible = true
                progressSpinner.isVisible = false
                stateText.text = errorMessage(issue.kind)
                stateRetryBtn.isVisible = true
                tableHScroll.isVisible = false
            }
            else -> {
                stateBox.isVisible = false
                tableHScroll.isVisible = true
            }
        }
    }

    private fun renderTable(recenterOnStrike: Boolean) {
        val chain = session.currentChain ?: return
        visibleColumns = session.preset.columns

        val indices = chain.visibleRowIndices(session.filterQuery, session.strikeCount)
        val spot = chain.spot
        val em = currentEm
        val upperEm = if (spot != null && em != null) spot + em.dollars else null
        val lowerEm = if (spot != null && em != null) spot - em.dollars else null

        val upperEmIdx = if (upperEm != null && indices.isNotEmpty()) {
            indices.minByOrNull { abs(chain.rows[it].strike - upperEm) }
        } else null
        val lowerEmIdx = if (lowerEm != null && indices.isNotEmpty()) {
            indices.minByOrNull { abs(chain.rows[it].strike - lowerEm) }
        } else null

        val items = ArrayList<ChainItem>(indices.size + 1)
        var spotInserted = false
        for (idx in indices) {
            val row = chain.rows[idx]
            if (!spotInserted && spot != null && row.strike > spot && items.isNotEmpty()) {
                items.add(ChainItem.SpotDivider(spot))
                spotInserted = true
            }
            items.add(
                ChainItem.StrikeRow(
                    rowIndex = idx,
                    row = row,
                    nearUpperEm = idx == upperEmIdx,
                    nearLowerEm = idx == lowerEmIdx
                )
            )
        }
        renderedItems = items

        val sig = "${effectiveSides.name}:${visibleColumns.joinToString(",")}"
        currentRowLayoutSig = sig
        if (sig != lastHeaderSig) {
            lastHeaderSig = sig
            rebuildTableHeader()
        }
        tableAdapter.notifyDataSetChanged()

        if (items.isEmpty() && !loading) {
            stateBox.isVisible = true
            progressSpinner.isVisible = false
            stateText.text = host.getString(R.string.options_empty)
            stateRetryBtn.isVisible = false
            tableHScroll.isVisible = false
        } else if (!loading) {
            stateBox.isVisible = false
            tableHScroll.isVisible = true
        }

        if (recenterOnStrike && effectiveSides == ChainSides.BOTH) {
            tableHScroll.post {
                val callsW = visibleColumns.sumOf { colWidthPx(it) }
                val targetX = (callsW + strikeColWidthPx() / 2 - tableHScroll.width / 2).coerceAtLeast(0)
                tableHScroll.scrollTo(targetX, 0)
            }
        }
    }

    private fun rebuildTableHeader() = with(host) {
        tableHeaderRow.removeAllViews()
        tableHeaderRow.setBackgroundColor(colors.panel)
        val headerH = d(32)

        fun addHeaderCell(text: String, widthPx: Int, align: Int = Gravity.END or Gravity.CENTER_VERTICAL) {
            val cell = label(text, 11, colors.muted, strong = true).apply {
                gravity = align
                setPadding(d(6), 0, d(6), 0)
                single()
            }
            tableHeaderRow.addView(cell, LinearLayout.LayoutParams(widthPx, headerH))
        }

        when (effectiveSides) {
            ChainSides.CALLS -> {
                addHeaderCell(getString(R.string.options_col_strike), strikeColWidthPx(), Gravity.CENTER)
                for (col in visibleColumns) {
                    addHeaderCell(columnTitle(col), colWidthPx(col))
                }
            }
            ChainSides.PUTS -> {
                addHeaderCell(getString(R.string.options_col_strike), strikeColWidthPx(), Gravity.CENTER)
                for (col in visibleColumns) {
                    addHeaderCell(columnTitle(col), colWidthPx(col))
                }
            }
            ChainSides.BOTH -> {
                // Mirror desktop straddle: Calls outer-to-inner | Strike | Puts inner-to-outer
                for (col in visibleColumns.asReversed()) {
                    addHeaderCell(columnTitle(col), colWidthPx(col))
                }
                addHeaderCell(getString(R.string.options_col_strike), strikeColWidthPx(), Gravity.CENTER)
                for (col in visibleColumns) {
                    addHeaderCell(columnTitle(col), colWidthPx(col))
                }
            }
        }
    }

    private fun runAdjuster(kind: AdjusterKind): StrategyBasket? {
        val basket = session.strategy.basket
        val chainMap = session.cache.snapshotFor(session.underlying)
        return when (kind) {
            AdjusterKind.SHIFT_UP -> basket.shiftStrikes(chainMap, 1)
            AdjusterKind.SHIFT_DOWN -> basket.shiftStrikes(chainMap, -1)
            AdjusterKind.WIDEN -> basket.widenSpread(chainMap, 1)
            AdjusterKind.NARROW -> basket.widenSpread(chainMap, -1)
            AdjusterKind.QTY_UP -> basket.scaleQty(1)
            AdjusterKind.QTY_DOWN -> basket.scaleQty(-1)
            AdjusterKind.FLIP -> basket.invert()
        }
    }

    private fun renderBuilder() = with(host) {
        val open = session.builderOpen
        builderPanel.isVisible = open
        builderDivider.isVisible = open
        if (!open) return@with

        builderUndoBtn.isEnabled = session.strategy.canUndo
        builderUndoBtn.alpha = if (session.strategy.canUndo) 1f else 0.35f
        builderRedoBtn.isEnabled = session.strategy.canRedo
        builderRedoBtn.alpha = if (session.strategy.canRedo) 1f else 0.35f
        val basket = session.strategy.basket
        val hasLegs = !basket.isEmpty
        builderClearBtn.isEnabled = hasLegs
        builderClearBtn.alpha = if (hasLegs) 1f else 0.35f

        // Update pre-built Strategy Preset pills in place (zero view re-inflation).
        val activePreset = session.strategy.activePreset
        if (activePreset != renderedActivePreset) {
            renderedActivePreset = activePreset
            for (i in presetButtons.indices) {
                val (preset, pill) = presetButtons[i]
                val active = activePreset == preset
                pill.setTextColor(if (active) colors.inverseText else colors.text)
                pill.typeface = inter(active)
                pill.setPillFace(
                    if (active) surface(colors.pill, 8) else plate(colors.base, 8, colors.line),
                    radiusDp = 8
                )
            }
        }

        // Update pre-built Adjuster pills in place (zero view re-inflation).
        val multiLeg = basket.legs.size >= 2
        if (hasLegs != renderedAdjHasLegs || multiLeg != renderedAdjMultiLeg) {
            renderedAdjHasLegs = hasLegs
            renderedAdjMultiLeg = multiLeg
            for (i in adjusterButtons.indices) {
                val (kind, pill) = adjusterButtons[i]
                val enabled = when (kind) {
                    AdjusterKind.WIDEN, AdjusterKind.NARROW -> multiLeg
                    else -> hasLegs
                }
                pill.isEnabled = enabled
                pill.alpha = if (enabled) 1f else 0.42f
                pill.setTextColor(if (enabled) colors.text else colors.muted)
            }
        }

        // Recycle leg chip views via pool, rebinding only when basket legs changed.
        if (basket.legs != renderedLegs) {
            renderedLegs = basket.legs
            for (idx in basket.legs.indices) {
                val leg = basket.legs[idx]
                val buy = leg.quantity > 0
                val sideColor = if (buy) colors.positive else colors.negative
                val tag = if (buy) "B${leg.quantity}" else "S${abs(leg.quantity)}"
                val legText = "$tag ${OccParser.strikeText(leg.contract.strike)}${leg.contract.right.shortCode}"

                val holder = if (idx < legChipPool.size) {
                    legChipPool[idx]
                } else {
                    val minusBtn = label("−", 14, colors.text, strong = true).apply { gravity = Gravity.CENTER }
                    val labelBtn = label("", 12, colors.text, strong = true).apply {
                        gravity = Gravity.CENTER
                        pad(6, 4)
                    }
                    val plusBtn = label("+", 14, colors.text, strong = true).apply { gravity = Gravity.CENTER }
                    val removeBtn = label("×", 14, colors.muted, strong = true).apply { gravity = Gravity.CENTER }
                    val chip = box().apply {
                        setPadding(d(6), d(2), d(4), d(2))
                        append(minusBtn)
                        append(labelBtn)
                        append(plusBtn)
                        append(removeBtn)
                    }
                    val h = LegChipHolder(chip, minusBtn, labelBtn, plusBtn, removeBtn)
                    minusBtn.pillAction(
                        face = null, radiusDp = 6,
                        description = getString(R.string.options_leg_nudge_down),
                        minWidthDp = 28, minHeightDp = 32
                    ) {
                        val map = session.cache.snapshotFor(session.underlying)
                        val next = session.strategy.basket.nudgeLegStrike(map, h.boundIndex, -1) ?: return@pillAction
                        minusBtn.tick()
                        session.strategy.commit(next, preset = null)
                        renderBuilderAndRows()
                    }
                    labelBtn.pillAction(
                        face = null, radiusDp = 6,
                        description = "",
                        minWidthDp = 36, minHeightDp = 32
                    ) {
                        labelBtn.tick()
                        session.strategy.commit(session.strategy.basket.flipAt(h.boundIndex), preset = null)
                        renderBuilderAndRows()
                    }
                    plusBtn.pillAction(
                        face = null, radiusDp = 6,
                        description = getString(R.string.options_leg_nudge_up),
                        minWidthDp = 28, minHeightDp = 32
                    ) {
                        val map = session.cache.snapshotFor(session.underlying)
                        val next = session.strategy.basket.nudgeLegStrike(map, h.boundIndex, 1) ?: return@pillAction
                        plusBtn.tick()
                        session.strategy.commit(next, preset = null)
                        renderBuilderAndRows()
                    }
                    removeBtn.pillAction(
                        face = null, radiusDp = 6,
                        description = getString(R.string.options_leg_remove),
                        minWidthDp = 28, minHeightDp = 32
                    ) {
                        removeBtn.tick()
                        session.strategy.commit(session.strategy.basket.removeAt(h.boundIndex), preset = null)
                        renderBuilderAndRows()
                    }
                    legChipsStrip.addView(chip, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = d(6) })
                    legChipPool.add(h)
                    h
                }
                holder.boundIndex = idx
                holder.container.background = plate(
                    if (buy) buyChipBgColor else sellChipBgColor,
                    8,
                    if (buy) buyChipBorderColor else sellChipBorderColor
                )
                holder.labelBtn.text = legText
                holder.labelBtn.setTextColor(sideColor)
                holder.labelBtn.contentDescription = legText
                holder.labelBtn.tooltipText = legText
                holder.container.isVisible = true
            }
            for (i in basket.legs.size until legChipPool.size) {
                legChipPool[i].container.isVisible = false
            }
        }

        // Summary + Dual-Curve Payoff Canvas (cached per basket + chain + spot revision).
        builderEmptyLabel.isVisible = basket.isEmpty
        builderSummaryLine1.isVisible = !basket.isEmpty
        builderSummaryLine2.isVisible = !basket.isEmpty
        payoffChart.isVisible = !basket.isEmpty

        if (basket.isEmpty) {
            payoffChart.setPlot(null)
            return@with
        }

        val chain = session.currentChain
        val spot = chain?.spot
        val nowMs = chain?.fetchedAtMs ?: System.currentTimeMillis()
        val analysis = strategyAnalysisCache.getOrCompute(basket, chain, spot, nowMs, currentAnalytics)
        val netEntry = analysis.netEntry

        if (netEntry == null || spot == null) {
            builderSummaryLine1.text = getString(R.string.options_waiting_quotes)
            builderSummaryLine2.text = ""
            payoffChart.setPlot(null)
            return@with
        }

        val summary = analysis.summary
        val pop = analysis.pop
        val ext = analysis.extrinsic
        val greeks = analysis.greeks

        val line1Parts = ArrayList<String>(4)
        line1Parts.add(
            if (netEntry >= 0.0) getString(R.string.options_net_debit, formatMoney(netEntry))
            else getString(R.string.options_net_credit, formatMoney(abs(netEntry)))
        )
        if (summary != null) {
            val maxPStr = summary.maxProfit?.let { formatWholeDollar(it) }
                ?: getString(R.string.options_unlimited)
            val maxLStr = summary.maxLoss?.let { formatWholeDollar(it) }
                ?: getString(R.string.options_unlimited)
            line1Parts.add(getString(R.string.options_max_profit, maxPStr))
            line1Parts.add(getString(R.string.options_max_loss, maxLStr))
            if (summary.breakevens.isNotEmpty()) {
                val bes = summary.breakevens.joinToString(" / ") { formatMoney(it) }
                line1Parts.add(getString(R.string.options_breakeven, bes))
            }
        }
        builderSummaryLine1.text = line1Parts.joinToString("  ·  ")

        val line2Parts = ArrayList<String>(6)
        pop?.let { line2Parts.add(String.format(Locale.US, "PoP %.0f%%", it * 100.0)) }
        ext?.let { line2Parts.add(String.format(Locale.US, "EXT %+.2f", it)) }
        greeks.delta?.let { line2Parts.add(String.format(Locale.US, "Δ %.2f", cleanZero(it, 0.005))) }
        greeks.theta?.let { line2Parts.add(String.format(Locale.US, "Θ %.3f", cleanZero(it, 0.0005))) }
        greeks.gamma?.let { line2Parts.add(String.format(Locale.US, "Γ %.3f", cleanZero(it, 0.0005))) }
        greeks.vega?.let { line2Parts.add(String.format(Locale.US, "ν %.3f", cleanZero(it, 0.0005))) }
        builderSummaryLine2.text = line2Parts.joinToString("  ·  ")

        payoffChart.setPlot(analysis.plot)
    }

    private fun applyPreset(preset: StrategyPreset) {
        val front = session.currentChain ?: return
        val spot = front.spot ?: return
        if (preset == StrategyPreset.CALENDAR) {
            val nextExpiry = front.expiries.firstOrNull { it > front.expiryDay } ?: return
            val cachedBack = session.cache.get(front.underlying, nextExpiry)
            if (cachedBack != null) {
                val built = StrategyBasket.preset(preset, front, spot, cachedBack) ?: return
                session.strategy.commit(built, preset = preset)
                renderBuilderAndRows()
            } else {
                pendingCalendarBackExpiry = nextExpiry
                val calGen = fetchGen
                val calUnderlying = front.underlying
                client.fetchAuxiliary(front.underlying, nextExpiry) { result ->
                    main.post {
                        if (calGen != fetchGen || !activeScreen || session.paused ||
                            pendingCalendarBackExpiry != nextExpiry ||
                            !session.underlying.equals(calUnderlying, ignoreCase = true)
                        ) {
                            return@post
                        }
                        pendingCalendarBackExpiry = null
                        if (result is OptionsFetchResult.Success) {
                            val currentFront = session.currentChain ?: return@post
                            val currentSpot = currentFront.spot ?: return@post
                            val built = StrategyBasket.preset(preset, currentFront, currentSpot, result.chain)
                                ?: return@post
                            session.strategy.commit(built, preset = preset)
                            renderBuilderAndRows()
                        }
                    }
                }
            }
            return
        }
        val built = StrategyBasket.preset(preset, front, spot, backChain = null) ?: return
        session.strategy.commit(built, preset = preset)
        renderBuilderAndRows()
    }

    private fun handleContractCellTap(contract: OptionContractQuote, column: OptionColumn) {
        if (session.builderOpen && (column == OptionColumn.ASK || column == OptionColumn.BID)) {
            val delta = if (column == OptionColumn.ASK) 1 else -1
            val next = session.strategy.basket.adjust(contract, delta) ?: return
            root.tick()
            session.strategy.commit(next, preset = null)
            renderBuilderAndRows()
            return
        }
        showContractSheet(contract)
    }

    private fun showContractSheet(contract: OptionContractQuote) = with(host) {
        val occ = OccParser.parse(contract.symbol)
        val title = occ?.name() ?: "${contract.underlying} ${OccParser.strikeText(contract.strike)} ${contract.right.word}"
        val sheet = BottomSheet(this, title, fitContent = true)
        val chain = session.currentChain
        val fig = chain?.takeIf { it.expiryDay == contract.expiryDay }
            ?.findStrikeIndex(contract.strike)
            ?.let { currentAnalytics?.figuresAt(it, contract.right) }
            ?: contract.figures(chain?.spot, chain?.fetchedAtMs ?: System.currentTimeMillis())

        val detailGrid = box(true).apply {
            pad(16, 6)
            val lineA = listOf(
                "${getString(R.string.options_col_bid)} ${formatCell(OptionColumn.BID, fig.bid)}",
                "${getString(R.string.options_col_ask)} ${formatCell(OptionColumn.ASK, fig.ask)}",
                "${getString(R.string.options_col_last)} ${formatCell(OptionColumn.LAST, fig.last)}",
                "${getString(R.string.options_col_mid)} ${formatCell(OptionColumn.MID, fig.mid)}",
                "${getString(R.string.options_col_iv)} ${formatCell(OptionColumn.IV, fig.iv)}"
            ).joinToString("  ·  ")
            val lineB = listOf(
                "Δ ${formatCell(OptionColumn.DELTA, fig.delta)}",
                "Γ ${formatCell(OptionColumn.GAMMA, fig.gamma)}",
                "Θ ${formatCell(OptionColumn.THETA, fig.theta)}",
                "ν ${formatCell(OptionColumn.VEGA, fig.vega)}"
            ).joinToString("  ·  ")
            val lineC = listOf(
                "${getString(R.string.options_col_vol)} ${formatCell(OptionColumn.VOLUME, fig.volume?.toDouble())}",
                "${getString(R.string.options_col_oi)} ${formatCell(OptionColumn.OPEN_INTEREST, fig.openInterest?.toDouble())}",
                "${getString(R.string.options_col_be)} ${formatCell(OptionColumn.BREAK_EVEN, fig.breakEven)}"
            ).joinToString("  ·  ")
            append(label(lineA, 13, colors.text, strong = true))
            append(label(lineB, 12, colors.muted).apply { setPadding(0, d(4), 0, 0) })
            append(label(lineC, 12, colors.muted).apply { setPadding(0, d(4), 0, 0) })
        }
        sheet.body.append(detailGrid)
        sheet.body.line()

        val actionsRow = box().apply {
            pad(14, 10)
            val chartBtn = button(getString(R.string.options_open_contract_chart), primary = true) {
                sheet.close()
                openContractChart(Instrument(Instrument.YAHOO, contract.symbol))
            }
            val buyBtn = label(getString(R.string.options_buy_leg), 13, colors.positive, strong = true).apply {
                gravity = Gravity.CENTER
                pad(12, 8)
                pillAction(
                    face = plate(ColorUtils.setAlphaComponent(colors.positive, 24), 8, colors.positive),
                    radiusDp = 8,
                    description = getString(R.string.options_buy_leg),
                    minHeightDp = 44
                ) {
                    val next = session.strategy.basket.adjust(contract, 1)
                    if (next != null) {
                        session.strategy.commit(next, preset = null)
                        session.builderOpen = true
                        renderAll()
                    }
                    sheet.close()
                }
            }
            val sellBtn = label(getString(R.string.options_sell_leg), 13, colors.negative, strong = true).apply {
                gravity = Gravity.CENTER
                pad(12, 8)
                pillAction(
                    face = plate(ColorUtils.setAlphaComponent(colors.negative, 24), 8, colors.negative),
                    radiusDp = 8,
                    description = getString(R.string.options_sell_leg),
                    minHeightDp = 44
                ) {
                    val next = session.strategy.basket.adjust(contract, -1)
                    if (next != null) {
                        session.strategy.commit(next, preset = null)
                        session.builderOpen = true
                        renderAll()
                    }
                    sheet.close()
                }
            }
            append(chartBtn, 1.4f)
            addView(buyBtn, LinearLayout.LayoutParams(0, -2, 0.9f).apply { marginStart = d(8) })
            addView(sellBtn, LinearLayout.LayoutParams(0, -2, 0.9f).apply { marginStart = d(8) })
        }
        sheet.body.append(actionsRow)
        sheet.show()
    }

    private fun showTickerSheet() = with(host) {
        val sheet = BottomSheet(this, getString(R.string.options_ticker_title), fraction = 0.72f)
        val input = field(getString(R.string.options_ticker_hint)).apply {
            setText(session.underlying)
            setSelection(length())
            imeOptions = EditorInfo.IME_ACTION_GO or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        }
        fun submit() {
            val raw = input.text?.toString().orEmpty().trim()
            if (raw.isEmpty()) return
            sheet.close()
            switchUnderlying(raw, targetExpiry = null, fetchNow = true)
        }
        input.setOnEditorActionListener { _, actionId, _ ->
            if (actionId == EditorInfo.IME_ACTION_GO || actionId == EditorInfo.IME_ACTION_SEARCH) {
                submit()
                true
            } else false
        }
        val inputRow = box().apply {
            pad(16, 8)
            append(input, 1f)
            addView(button(getString(R.string.options_open_ticker), primary = true) { submit() },
                LinearLayout.LayoutParams(-2, -2).apply { marginStart = d(8) })
        }
        sheet.header.append(inputRow)

        val candidates = linkedSetOf("AAPL", "NVDA", "SPY", "QQQ", "TSLA", "MSFT", "AMZN", "META", "AMD")
        for (fav in favorites()) {
            if (fav.feed == Instrument.YAHOO && OptionsJsonParser.preflightUnsupported(fav.symbol) == null &&
                OccParser.parse(fav.symbol) == null
            ) {
                candidates.add(fav.symbol)
            }
        }
        sheet.body.append(section(getString(R.string.options_ticker_popular)))
        for (sym in candidates) {
            sheet.body.append(choiceRow(sym, sym.equals(session.underlying, ignoreCase = true)) {
                sheet.close()
                switchUnderlying(sym, targetExpiry = null, fetchNow = true)
            })
        }
        sheet.show(focus = input)
    }

    private fun showColumnsSheet() = with(host) {
        val sheet = BottomSheet(this, getString(R.string.options_columns), fitContent = true)
        for (preset in ColumnPreset.entries) {
            val detail = preset.columns.joinToString(" · ") { columnTitle(it) }
            sheet.body.append(choiceRow(columnPresetTitle(preset), preset == session.preset, detail) {
                session.preset = preset
                if (preset != ColumnPreset.GREEKS) session.priorNonGreeksPreset = preset
                sheet.close()
                renderControls()
                renderTable(recenterOnStrike = false)
            })
        }
        sheet.show()
    }

    private fun showStrikeCountSheet() = with(host) {
        val sheet = BottomSheet(this, getString(R.string.options_col_strike), fitContent = true)
        for (count in StrikeCount.entries) {
            val label = count.limit?.toString() ?: getString(R.string.options_all)
            sheet.body.append(choiceRow(label, count == session.strikeCount) {
                session.strikeCount = count
                sheet.close()
                renderControls()
                renderTable(recenterOnStrike = false)
            })
        }
        sheet.show()
    }

    private class SpotDividerHolder(
        val root: LinearLayout,
        val pill: TextView
    )

    private class StrikeRowHolder(
        val sig: String,
        val root: LinearLayout,
        val emBar: View,
        val strikeCell: StrikeCellView,
        val callCells: Array<OptionCellView>,
        val callCols: Array<OptionColumn>,
        val putCells: Array<OptionCellView>,
        val putCols: Array<OptionColumn>,
        var boundRow: ChainRow? = null
    )

    private inner class ChainAdapter : BaseAdapter() {
        override fun getCount(): Int = renderedItems.size
        override fun getItem(position: Int): ChainItem = renderedItems[position]
        override fun getItemId(position: Int): Long = position.toLong()
        override fun getViewTypeCount(): Int = 2
        override fun getItemViewType(position: Int): Int =
            if (renderedItems[position] is ChainItem.SpotDivider) 1 else 0

        override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
            return when (val item = renderedItems[position]) {
                is ChainItem.SpotDivider -> bindSpotDivider(item.spot, convertView)
                is ChainItem.StrikeRow -> bindStrikeRow(item, convertView)
            }
        }

        private fun bindSpotDivider(spot: Double, convertView: View?): View = with(host) {
            val holder = (convertView?.tag as? SpotDividerHolder) ?: run {
                val pill = label("", 11, colors.inverseText, strong = true).apply {
                    gravity = Gravity.CENTER
                    pad(10, 3)
                    background = surface(colors.pill, 10)
                }
                val container = box().apply {
                    gravity = Gravity.CENTER
                    minimumHeight = d(28)
                    setPadding(d(12), d(3), d(12), d(3))
                    setBackgroundColor(colors.base)
                    addView(View(host).apply { setBackgroundColor(colors.edge) }, LinearLayout.LayoutParams(0, 1, 1f))
                    addView(pill, LinearLayout.LayoutParams(-2, -2).apply {
                        marginStart = d(8)
                        marginEnd = d(8)
                    })
                    addView(View(host).apply { setBackgroundColor(colors.edge) }, LinearLayout.LayoutParams(0, 1, 1f))
                }
                SpotDividerHolder(container, pill).also { container.tag = it }
            }
            holder.pill.text = getString(R.string.options_spot_divider, formatMoney(spot))
            holder.root
        }

        private fun bindStrikeRow(item: ChainItem.StrikeRow, convertView: View?): View = with(host) {
            val chain = session.currentChain
            val spot = chain?.spot
            val row = item.row
            val analytics = currentAnalytics
            val callFig = analytics?.callFiguresAt(item.rowIndex)
                ?: row.call?.figures(spot, chain?.fetchedAtMs ?: System.currentTimeMillis())
            val putFig = analytics?.putFiguresAt(item.rowIndex)
                ?: row.put?.figures(spot, chain?.fetchedAtMs ?: System.currentTimeMillis())

            val sig = currentRowLayoutSig
            val existing = convertView?.tag as? StrikeRowHolder
            val holder = if (existing != null && existing.sig == sig) {
                existing
            } else {
                createStrikeRowHolder(sig)
            }
            holder.boundRow = row

            val callItm = spot != null && row.strike < spot
            val putItm = spot != null && row.strike > spot

            holder.emBar.setBackgroundColor(
                if (item.nearUpperEm || item.nearLowerEm) emBorderActiveColor else colors.grid
            )

            val isMp = currentMaxPain != null && abs(currentMaxPain!! - row.strike) < 1e-4
            val basket = session.strategy.basket
            val callQty = row.call?.let { basket.quantityFor(it.symbol) }
            val putQty = row.put?.let { basket.quantityFor(it.symbol) }
            holder.strikeCell.bind(
                strikeText = OccParser.strikeText(row.strike),
                isMaxPain = isMp,
                callLegQty = callQty,
                putLegQty = putQty
            )

            val alignCallOiRight = effectiveSides == ChainSides.BOTH
            val callBg = if (callItm) itmBgColor else 0
            for (i in holder.callCells.indices) {
                val col = holder.callCols[i]
                val cell = holder.callCells[i]
                val value = callFig?.valueOf(col)
                val oiFrac = if (col == OptionColumn.OPEN_INTEREST && currentPeakOi > 0L && value != null) {
                    (value / currentPeakOi.toDouble()).toFloat().coerceIn(0f, 1f)
                } else 0f
                cell.bind(
                    text = formatCell(col, value),
                    primaryTone = col == OptionColumn.BID || col == OptionColumn.ASK || col == OptionColumn.LAST || col == OptionColumn.MID,
                    dimmed = value == null,
                    bgColor = callBg,
                    oiFraction = oiFrac,
                    oiBarColor = callOiBarColor,
                    alignOiRight = alignCallOiRight,
                    wideSpreadDot = col == OptionColumn.SPREAD && callFig?.wideSpread == true
                )
            }

            val putBg = if (putItm) itmBgColor else 0
            for (i in holder.putCells.indices) {
                val col = holder.putCols[i]
                val cell = holder.putCells[i]
                val value = putFig?.valueOf(col)
                val oiFrac = if (col == OptionColumn.OPEN_INTEREST && currentPeakOi > 0L && value != null) {
                    (value / currentPeakOi.toDouble()).toFloat().coerceIn(0f, 1f)
                } else 0f
                cell.bind(
                    text = formatCell(col, value),
                    primaryTone = col == OptionColumn.BID || col == OptionColumn.ASK || col == OptionColumn.LAST || col == OptionColumn.MID,
                    dimmed = value == null,
                    bgColor = putBg,
                    oiFraction = oiFrac,
                    oiBarColor = putOiBarColor,
                    alignOiRight = false,
                    wideSpreadDot = col == OptionColumn.SPREAD && putFig?.wideSpread == true
                )
            }

            holder.root
        }

        private fun createStrikeRowHolder(sig: String): StrikeRowHolder = with(host) {
            val outer = box(true)
            val rowH = d(40)
            val cells = box()

            val callColsList = when (effectiveSides) {
                ChainSides.CALLS -> visibleColumns
                ChainSides.BOTH -> visibleColumns.asReversed()
                ChainSides.PUTS -> emptyList()
            }
            val putColsList = when (effectiveSides) {
                ChainSides.PUTS, ChainSides.BOTH -> visibleColumns
                ChainSides.CALLS -> emptyList()
            }

            val callCols = callColsList.toTypedArray()
            val putCols = putColsList.toTypedArray()
            val callCells = Array(callCols.size) { OptionCellView(host) }
            val putCells = Array(putCols.size) { OptionCellView(host) }
            val strikeView = StrikeCellView(host)
            val emBar = View(host).apply { setBackgroundColor(colors.grid) }

            val holder = StrikeRowHolder(
                sig = sig,
                root = outer,
                emBar = emBar,
                strikeCell = strikeView,
                callCells = callCells,
                callCols = callCols,
                putCells = putCells,
                putCols = putCols
            )
            outer.tag = holder

            // Attach click listeners ONCE at holder creation (zero per-bind closure allocations).
            for (i in callCells.indices) {
                val col = callCols[i]
                callCells[i].setOnClickListener {
                    holder.boundRow?.call?.let { c -> handleContractCellTap(c, col) }
                }
            }
            for (i in putCells.indices) {
                val col = putCols[i]
                putCells[i].setOnClickListener {
                    holder.boundRow?.put?.let { p -> handleContractCellTap(p, col) }
                }
            }

            when (effectiveSides) {
                ChainSides.CALLS -> {
                    cells.addView(strikeView, LinearLayout.LayoutParams(strikeColWidthPx(), rowH))
                    for (i in callCells.indices) {
                        cells.addView(callCells[i], LinearLayout.LayoutParams(colWidthPx(callCols[i]), rowH))
                    }
                }
                ChainSides.PUTS -> {
                    cells.addView(strikeView, LinearLayout.LayoutParams(strikeColWidthPx(), rowH))
                    for (i in putCells.indices) {
                        cells.addView(putCells[i], LinearLayout.LayoutParams(colWidthPx(putCols[i]), rowH))
                    }
                }
                ChainSides.BOTH -> {
                    for (i in callCells.indices) {
                        cells.addView(callCells[i], LinearLayout.LayoutParams(colWidthPx(callCols[i]), rowH))
                    }
                    cells.addView(strikeView, LinearLayout.LayoutParams(strikeColWidthPx(), rowH))
                    for (i in putCells.indices) {
                        cells.addView(putCells[i], LinearLayout.LayoutParams(colWidthPx(putCols[i]), rowH))
                    }
                }
            }

            outer.append(cells)
            outer.addView(emBar, LinearLayout.LayoutParams(-1, 1))
            holder
        }
    }

    /** Lightweight Canvas cell rendering OI strength bar, wide-spread amber dot, and tabular text. */
    private class OptionCellView(context: Context) : View(context) {
        private val palette = context.palette
        private val density = context.dp
        private val bgPaint = Paint()
        private val barPaint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val dotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = palette.amber }
        private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            textSize = 12.5f * density
            typeface = context.inter(false)
            textAlign = Paint.Align.RIGHT
            fontFeatureSettings = "tnum"
        }
        private var text: String = "—"
        private var bgColor: Int = 0
        private var oiFraction: Float = 0f
        private var oiBarColor: Int = 0
        private var alignOiRight: Boolean = false
        private var wideSpreadDot: Boolean = false

        init {
            isClickable = true
            isFocusable = true
        }

        fun bind(
            text: String,
            primaryTone: Boolean,
            dimmed: Boolean,
            bgColor: Int,
            oiFraction: Float,
            oiBarColor: Int,
            alignOiRight: Boolean,
            wideSpreadDot: Boolean
        ) {
            val nextColor = if (dimmed || !primaryTone) palette.muted else palette.text
            if (this.text == text &&
                textPaint.color == nextColor &&
                this.bgColor == bgColor &&
                this.oiFraction == oiFraction &&
                this.oiBarColor == oiBarColor &&
                this.alignOiRight == alignOiRight &&
                this.wideSpreadDot == wideSpreadDot
            ) return
            this.text = text
            this.bgColor = bgColor
            this.oiFraction = oiFraction
            this.oiBarColor = oiBarColor
            this.alignOiRight = alignOiRight
            this.wideSpreadDot = wideSpreadDot
            textPaint.color = nextColor
            contentDescription = text
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            if (bgColor != 0) {
                bgPaint.color = bgColor
                canvas.drawRect(0f, 0f, w, h, bgPaint)
            }
            if (oiFraction > 0.01f && oiBarColor != 0) {
                barPaint.color = oiBarColor
                val pad = 3f * density
                val barW = (w - pad * 2f) * oiFraction
                val left = if (alignOiRight) w - pad - barW else pad
                canvas.drawRoundRect(left, pad * 1.4f, left + barW, h - pad * 1.4f, 2.5f * density, 2.5f * density, barPaint)
            }
            if (wideSpreadDot) {
                canvas.drawCircle(5.5f * density, h * 0.5f, 2.4f * density, dotPaint)
            }
            val fm = textPaint.fontMetrics
            val baseline = (h - fm.ascent - fm.descent) * 0.5f
            canvas.drawText(text, w - 6f * density, baseline, textPaint)
        }
    }

    /** Strike cell with neutral emphasis fill, `MP` Max Pain tag, and `B1`/`S1` leg badges. */
    private class StrikeCellView(context: Context) : View(context) {
        private val palette = context.palette
        private val density = context.dp
        private val bgPaint = Paint().apply { color = palette.fill }
        private val strikePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            textSize = 12.5f * density
            typeface = context.inter(true)
            color = palette.text
            textAlign = Paint.Align.CENTER
            fontFeatureSettings = "tnum"
        }
        private val mpPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            textSize = 8.5f * density
            typeface = context.inter(true)
            color = palette.muted
            textAlign = Paint.Align.RIGHT
        }
        private val badgeBg = Paint(Paint.ANTI_ALIAS_FLAG)
        private val badgeText = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            textSize = 8.5f * density
            typeface = context.inter(true)
            textAlign = Paint.Align.CENTER
            fontFeatureSettings = "tnum"
        }

        private var strikeText = ""
        private var isMaxPain = false
        private var callQty: Int? = null
        private var putQty: Int? = null
        private val mpLabel = context.getString(R.string.options_max_pain_badge)

        fun bind(strikeText: String, isMaxPain: Boolean, callLegQty: Int?, putLegQty: Int?) {
            if (this.strikeText == strikeText &&
                this.isMaxPain == isMaxPain &&
                this.callQty == callLegQty &&
                this.putQty == putLegQty
            ) return
            this.strikeText = strikeText
            this.isMaxPain = isMaxPain
            this.callQty = callLegQty
            this.putQty = putLegQty
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            val w = width.toFloat()
            val h = height.toFloat()
            canvas.drawRect(0f, 0f, w, h, bgPaint)

            val fm = strikePaint.fontMetrics
            val baseline = (h - fm.ascent - fm.descent) * 0.5f
            canvas.drawText(strikeText, w * 0.5f, baseline, strikePaint)

            if (isMaxPain) {
                canvas.drawText(mpLabel, w - 3f * density, 10f * density, mpPaint)
            }

            fun drawBadge(qty: Int, leftSide: Boolean) {
                val color = if (qty > 0) palette.positive else palette.negative
                val label = if (qty > 0) "B$qty" else "S${abs(qty)}"
                val bw = 18f * density
                val bh = 12f * density
                val cx = if (leftSide) 10f * density else w - 10f * density
                val cy = h - 7f * density
                badgeBg.color = ColorUtils.setAlphaComponent(color, 44)
                canvas.drawRoundRect(cx - bw * 0.5f, cy - bh * 0.5f, cx + bw * 0.5f, cy + bh * 0.5f, 3f * density, 3f * density, badgeBg)
                badgeText.color = color
                val bfm = badgeText.fontMetrics
                canvas.drawText(label, cx, cy - (bfm.ascent + bfm.descent) * 0.5f, badgeText)
            }

            callQty?.let { drawBadge(it, leftSide = true) }
            putQty?.let { drawBadge(it, leftSide = false) }
        }
    }

    private fun strikeColWidthPx(): Int = host.d(72)

    private fun colWidthPx(col: OptionColumn): Int = host.d(
        when (col) {
            OptionColumn.BID, OptionColumn.ASK, OptionColumn.MID, OptionColumn.LAST -> 58
            OptionColumn.IV, OptionColumn.CHANGE, OptionColumn.BREAK_EVEN -> 62
            OptionColumn.VOLUME, OptionColumn.OPEN_INTEREST -> 60
            OptionColumn.DELTA, OptionColumn.GAMMA, OptionColumn.THETA, OptionColumn.VEGA -> 56
            OptionColumn.SPREAD, OptionColumn.TIME_VALUE, OptionColumn.INTRINSIC -> 56
            OptionColumn.VOL_OI, OptionColumn.POP -> 54
        }
    )

    private fun columnTitle(col: OptionColumn): String = host.getString(
        when (col) {
            OptionColumn.BID -> R.string.options_col_bid
            OptionColumn.ASK -> R.string.options_col_ask
            OptionColumn.MID -> R.string.options_col_mid
            OptionColumn.LAST -> R.string.options_col_last
            OptionColumn.SPREAD -> R.string.options_col_spread
            OptionColumn.DELTA -> R.string.options_col_delta
            OptionColumn.IV -> R.string.options_col_iv
            OptionColumn.VOLUME -> R.string.options_col_vol
            OptionColumn.GAMMA -> R.string.options_col_gamma
            OptionColumn.TIME_VALUE -> R.string.options_col_tv
            OptionColumn.OPEN_INTEREST -> R.string.options_col_oi
            OptionColumn.VOL_OI -> R.string.options_col_vol_oi
            OptionColumn.THETA -> R.string.options_col_theta
            OptionColumn.VEGA -> R.string.options_col_vega
            OptionColumn.INTRINSIC -> R.string.options_col_intr
            OptionColumn.POP -> R.string.options_col_pop
            OptionColumn.CHANGE -> R.string.options_col_chg
            OptionColumn.BREAK_EVEN -> R.string.options_col_be
        }
    )

    private fun columnPresetTitle(preset: ColumnPreset): String = host.getString(
        when (preset) {
            ColumnPreset.STANDARD -> R.string.options_preset_standard
            ColumnPreset.GREEKS -> R.string.options_preset_greeks
            ColumnPreset.INCOME -> R.string.options_preset_income
            ColumnPreset.LIQUIDITY -> R.string.options_preset_liquidity
        }
    )

    private fun presetTitle(preset: StrategyPreset): String = host.getString(
        when (preset) {
            StrategyPreset.VERTICAL -> R.string.options_strat_vertical
            StrategyPreset.STRADDLE -> R.string.options_strat_straddle
            StrategyPreset.STRANGLE -> R.string.options_strat_strangle
            StrategyPreset.IRON_CONDOR -> R.string.options_strat_condor
            StrategyPreset.BUTTERFLY -> R.string.options_strat_butterfly
            StrategyPreset.CALENDAR -> R.string.options_strat_calendar
            StrategyPreset.RISK_REVERSAL -> R.string.options_strat_vertical
            StrategyPreset.CUSTOM -> R.string.options_builder
        }
    )

    private fun unsupportedMessage(u: OptionsFetchResult.Unsupported): String = when (u.reason) {
        UnsupportedReason.CRYPTO -> host.getString(R.string.options_unsupported_crypto)
        UnsupportedReason.FOREX -> host.getString(R.string.options_unsupported_forex)
        UnsupportedReason.FUTURES -> host.getString(R.string.options_unsupported_futures)
        UnsupportedReason.NON_US_OR_INDEX -> host.getString(R.string.options_unsupported_non_us)
        UnsupportedReason.NO_OPTIONS_LISTED -> host.getString(R.string.options_unsupported_none, u.symbol)
    }

    private fun errorMessage(kind: ErrorKind): String = host.getString(
        when (kind) {
            ErrorKind.NETWORK -> R.string.options_error_network
            ErrorKind.RATE_LIMITED -> R.string.options_error_rate
            ErrorKind.INVALID_SYMBOL -> R.string.options_error_invalid
            ErrorKind.PROVIDER -> R.string.options_error_provider
        }
    )

    private fun formatCell(col: OptionColumn, value: Double?): String {
        if (value == null || !value.isFinite()) return "—"
        return when (col) {
            OptionColumn.VOLUME, OptionColumn.OPEN_INTEREST -> when {
                value >= 1_000_000.0 -> String.format(Locale.US, "%.1fM", value / 1_000_000.0)
                value >= 1_000.0 -> String.format(Locale.US, "%.1fK", value / 1_000.0)
                else -> String.format(Locale.US, "%.0f", value)
            }
            OptionColumn.DELTA -> String.format(Locale.US, "%.2f", cleanZero(value, 0.005))
            OptionColumn.GAMMA, OptionColumn.THETA, OptionColumn.VEGA ->
                String.format(Locale.US, "%.3f", cleanZero(value, 0.0005))
            OptionColumn.IV -> String.format(Locale.US, "%.1f%%", value * 100.0)
            OptionColumn.POP -> String.format(Locale.US, "%.0f%%", value * 100.0)
            OptionColumn.VOL_OI -> String.format(Locale.US, "%.2f×", value)
            OptionColumn.CHANGE -> String.format(Locale.US, "%+.1f%%", value)
            else -> String.format(Locale.US, "%.2f", value)
        }
    }

    private fun formatMoney(v: Double): String =
        if (v < 0.0) String.format(Locale.US, "-$%.2f", abs(v))
        else String.format(Locale.US, "$%.2f", v)

    private fun formatWholeDollar(v: Double): String = when {
        abs(v) < 0.5 -> "$0"
        v < 0.0 -> String.format(Locale.US, "-$%.0f", abs(v))
        else -> String.format(Locale.US, "$%.0f", v)
    }

    private fun cleanZero(v: Double, threshold: Double): Double = if (abs(v) < threshold) 0.0 else v

    private companion object {
        const val AUTO_REFRESH_MS = 30_000L
        val EXPIRY_CHIP_FMT: DateTimeFormatter = DateTimeFormatter.ofPattern("MMM d", Locale.US)
    }
}
