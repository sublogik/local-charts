package com.sublogik.localcharts.ui

import android.app.Activity
import androidx.core.view.isGone
import android.content.res.ColorStateList
import android.text.TextUtils
import android.os.SystemClock
import android.view.Gravity
import com.sublogik.localcharts.model.ChartClock
import com.sublogik.localcharts.model.ChartOptions
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import com.sublogik.localcharts.model.HandPreference
import com.sublogik.localcharts.R
import com.sublogik.localcharts.alert.PriceAlert
import com.sublogik.localcharts.alert.PriceAlertStore
import com.sublogik.localcharts.alert.formatAlertPrice
import com.sublogik.localcharts.alert.showCrosshairQuickActions
import com.sublogik.localcharts.alert.showMarketAlertsSheet
import com.sublogik.localcharts.alert.showPriceAlertEditor
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.Quotes
import com.sublogik.localcharts.drawing.*
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.MarketEvent
import com.sublogik.localcharts.model.changeReference
import com.sublogik.localcharts.model.changeSpan
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.LayoutSlot
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.sync.DrawingAnchor
import com.sublogik.localcharts.sync.DrawingChange
import com.sublogik.localcharts.sync.IndicatorFavoriteChange
import com.sublogik.localcharts.sync.IntervalChange
import com.sublogik.localcharts.sync.PhoneDrawingTool
import com.sublogik.localcharts.sync.PreferenceChange
import com.sublogik.localcharts.sync.SyncedFavoriteIndicators
import com.sublogik.localcharts.sync.SyncedFavoriteTools
import com.sublogik.localcharts.sync.SyncedIntervals
import com.sublogik.localcharts.sync.SyncedPreferences
import com.sublogik.localcharts.sync.TemplateChange
import com.sublogik.localcharts.sync.ToolFavoriteChange
import com.sublogik.localcharts.sync.WorkspaceArtwork
import com.sublogik.localcharts.sync.WorkspaceDrawing
import com.sublogik.localcharts.sync.WorkspaceTemplate
import java.text.DateFormat
import java.util.Date
import kotlin.math.abs

internal class ChartScreen(
    private val host: Activity, private val store: MobileState,
    private val change: (Series) -> Unit, private val retry: () -> Unit,
    private val older: () -> Unit, private val search: () -> Unit, private val addPc: () -> Unit,
    symbols: () -> List<Instrument>, feed: (String, String) -> Unit,
    private val alertStore: PriceAlertStore = PriceAlertStore(host.noBackupFilesDir),
    private val names: (Instrument) -> String?
) {
    val root = host.box(true).apply { isMotionEventSplittingEnabled = false }
    val chart = ChartView(host)
    private val combined = host.screenClass.combined
    private val rich = !combined && host.resources.configuration.run {
        screenHeightDp >= 768 && screenWidthDp >= 350 && fontScale <= 1.25f
    }
    var onNavigate: (Page) -> Unit = {}
    private val controls = ChartControlBar(host, store, symbols, search, feed, ::settings, change, {
        val next = store.options.copy(candles = !store.options.candles)
        store.options = next
        optionsChanged(next)
    }, { settings(showStudies = true) }, rich) { onNavigate(it) }
    var onPageDrag: (Float?) -> Unit
        get() = controls.root.onDrag
        set(value) { controls.root.onDrag = value }
    var syncedIntervals: () -> SyncedIntervals?
        get() = controls.syncedIntervals
        set(value) { controls.syncedIntervals = value }
    var editIntervals: ((IntervalChange, () -> Unit) -> Unit)?
        get() = controls.editIntervals
        set(value) { controls.editIntervals = value }
    var canEditDrawings: () -> Boolean = { false }
    var editDrawing: ((DrawingChange, () -> Unit) -> Unit)? = null
    var editDrawingResult: ((DrawingChange, (Boolean) -> Unit) -> Unit)? = null
    var stageDrawingPicture: ((ByteArray) -> Unit)? = null
    var syncedTemplates: () -> List<WorkspaceTemplate> = { emptyList() }
    var syncedPreferences: () -> SyncedPreferences? = { null }
    var syncedFavoriteTools: () -> SyncedFavoriteTools? = { null }
    var syncedFavoriteIndicators: () -> SyncedFavoriteIndicators? = { null }
    var editTemplate: ((TemplateChange, () -> Unit) -> Unit)? = null
    var editPreference: ((PreferenceChange, () -> Unit) -> Unit)? = null
    var editToolFavorite: ((ToolFavoriteChange, () -> Unit) -> Unit)? = null
    var editIndicatorFavorite: ((IndicatorFavoriteChange, () -> Unit) -> Unit)? = null
    var onThemeChanged: (ThemeMode) -> Unit = {}
    var activeLayoutId: String? = null
    private var layoutSlot: LayoutSlot? = null
    private var artwork = WorkspaceArtwork.ChartArtwork("", null, null, emptyList(), emptyMap())
    private var placementTool: PhoneDrawingTool? = null
    private var placementLayoutOnly = false
    private var placementFirst: DrawingAnchor? = null
    private var selectedDrawing: WorkspaceArtwork.Item? = null

    private val effectiveOptions: ChartOptions
        get() {
            val base = store.options
            val slot = layoutSlot ?: return base
            return base.copy(
                ema = slot.ema ?: base.ema,
                volume = slot.volume ?: base.volume,
                inverted = if (slot.scaleInverted) true else base.inverted
            )
        }

    fun applyLayoutSlot(slot: LayoutSlot?) {
        if (layoutSlot == slot) return
        layoutSlot = slot
        val options = effectiveOptions
        controls.style(options.candles)
        chart.setData(history, options)
        history?.let { updateStudies(selectedBar ?: it.bars.lastIndex) }
        updateCountdown()
    }

    fun setDrawings(next: WorkspaceArtwork.ChartArtwork) {
        artwork = next
        val activeSync = canEditDrawings() || next.items.isNotEmpty()
        syncedMode = activeSync
        syncReadOnlyState()
        if (!activeSync) {
            syncedPictures = emptyMap()
            syncedCoordinator.reset()
            drawingCanvas.setSyncedPictures(emptyMap())
            chart.setDrawings(emptyList(), emptyMap())
            series?.instrument?.key?.let { loadLocalDrawingsFor(it, force = true) }
            return
        }
        syncedPictures = next.pictures
        drawingCanvas.setSyncedPictures(next.pictures)
        val targetMarket = next.market.ifBlank { series?.instrument?.key.orEmpty() }
        val fallbackItems = if (targetMarket.isNotBlank()) {
            loadedDrawingMarket = targetMarket
            syncedCoordinator.onArtworkLoaded(targetMarket, next.items)
        } else {
            SyncedDrawingBridge.partition(next.items).fallbackItems
        }
        chart.setDrawings(fallbackItems, next.pictures)
    }

    fun openDrawings() {
        val prefs = syncedPreferences()
        val canSave = prefs?.sharingTemplates == true && editTemplate != null
        host.showDrawingsSheet(
            items = artwork.items,
            layoutId = activeLayoutId,
            canEdit = canEditDrawings(),
            place = ::beginPlacement,
            select = { item ->
                val syncId = item.drawing.name.removePrefix("syncdrawing.").toLongOrNull()
                    ?.takeIf { item.drawing.name.startsWith("syncdrawing.") && it in syncedCoordinator.itemsById }
                if (syncId != null) {
                    chart.selectDrawing(null)
                    drawingEngine.select(syncId)
                } else {
                    drawingEngine.clearSelection()
                    chart.selectDrawing(item.drawing.name)
                }
            },
            edit = ::commitDrawing,
            defaultGlobalScope = effectiveDrawingScopeGlobal(),
            onDefaultScopeChanged = if (canEditDrawings()) ::setDrawingScopeGlobal else null,
            favoriteTools = syncedFavoriteTools,
            onToggleToolFavorite = editToolFavorite,
            drawingTemplates = syncedTemplates(),
            canSaveTemplate = canSave,
            onSaveTemplate = if (canSave) { tpl -> editTemplate?.invoke(TemplateChange.Create(tpl)) {} } else null
        )
    }

    fun openTemplates() {
        host.showTemplatesSheet(
            store = store,
            templates = syncedTemplates(),
            preferences = syncedPreferences(),
            applyOptions = ::optionsChanged,
            editTemplate = editTemplate,
            editPreference = editPreference,
            onThemeChanged = onThemeChanged
        )
    }

    fun beginPlacement(tool: PhoneDrawingTool, layoutOnly: Boolean) {
        drawingEngine.cancelDraft()
        drawingEngine.clearSelection()
        placementTool = tool
        placementLayoutOnly = layoutOnly
        placementFirst = null
        chart.setPlacement(tool, null)
        updatePlacementBar()
    }

    fun cancelPlacement() {
        placementTool = null
        placementFirst = null
        chart.setPlacement(null, null)
        updatePlacementBar()
    }

    private fun commitDrawing(change: DrawingChange) {
        val withResult = editDrawingResult
        if (withResult != null) {
            withResult(change) {}
            return
        }
        val editor = editDrawing ?: return
        editor(change) {}
    }

    private fun finishPlacement(tool: PhoneDrawingTool, anchors: List<DrawingAnchor>) {
        val market = series?.instrument?.key ?: return
        val layoutScope = if (placementLayoutOnly) {
            activeLayoutId?.takeIf { it.toULongOrNull() != null }
        } else null
        if (placementLayoutOnly && layoutScope == null) {
            cancelPlacement()
            return
        }
        val z = (artwork.items.maxOfOrNull { it.drawing.z } ?: 0L) + 10L
        cancelPlacement()
        if (tool.needsText) {
            host.showDrawingTextPanel(host.toolLabel(tool), "", 2_000) { text ->
                val drawing = WorkspaceDrawing.create(tool, market, layoutScope, z, anchors, text)
                commitDrawing(DrawingChange.Add(drawing))
            }
        } else {
            val drawing = WorkspaceDrawing.create(tool, market, layoutScope, z, anchors)
            commitDrawing(DrawingChange.Add(drawing))
        }
    }

    private fun onPlacementAnchor(anchor: DrawingAnchor) {
        val tool = placementTool ?: return
        if (tool.points == 1) {
            finishPlacement(tool, listOf(anchor))
            return
        }
        val first = placementFirst
        if (first == null) {
            placementFirst = anchor
            chart.setPlacement(tool, anchor)
            updatePlacementBar()
        } else {
            finishPlacement(tool, listOf(first, anchor))
        }
    }

    fun refreshIntervals() = controls.refreshIntervals()
    private val left = store.handPreference == HandPreference.LEFT
    private val badge = host.mark("", 38)
    private val ticker = host.label(size = 18, strong = true).single()
    private val company = host.label(size = 12, color = host.palette.muted).single()
    private val currency = host.label(size = 12, color = host.palette.muted).single()
    private val pane = FrameLayout(host).apply { isMotionEventSplittingEnabled = false }
    private val header = host.box()
    private val exit = host.button(host.getString(R.string.exit_fullscreen)) { fullscreen(false) }
    var onFullscreen: (Boolean) -> Unit = {}
    val fullscreen get() = header.isGone

    fun coverControls(covered: Boolean) {
        if (!fullscreen) controls.root.visibility = if (covered) View.INVISIBLE else View.VISIBLE
    }

    fun fullscreen(enabled: Boolean) {
        quote.visibility = if (enabled || history == null) View.GONE else View.VISIBLE
        if (!combined) {
            controls.root.visibility = if (enabled) View.GONE else View.VISIBLE
            (chart.layoutParams as FrameLayout.LayoutParams).apply {
                topMargin = if (enabled) 0 else host.d(host.screenClass.glance)
            }
            chart.requestLayout()
        }
        header.visibility = if (enabled) View.GONE else View.VISIBLE
        exit.visibility = if (enabled) View.VISIBLE else View.GONE
        overlay.visibility = if (enabled || history == null) View.GONE else View.VISIBLE
        chart.legendHeight = if (enabled) 0 else overlay.height + host.d(13)
        onFullscreen(enabled)
    }

    private var series: Series? = null
    private var history: History? = null
    private var shown = Hours.REGULAR
    private val quote = host.box()
    private val last = host.label(size = if (rich) 36 else 21, strong = true)
    private val delta = host.label(size = 13, strong = true).apply { pad(4) }
    private val status = host.label(size = 12, color = host.palette.muted).apply {
        gravity = Gravity.END or Gravity.CENTER_VERTICAL
    }
    private val facts = BarFacts(host)
    private var selectedBar: Int? = null
    private val studyLabels = host.box()
    private val ema = host.label(size = 12, color = host.palette.amber)
    private val sma = host.label(size = 12, color = host.palette.orchid)
    private val smallQuote = !rich && host.resources.configuration.run {
        val space = screenWidthDp - host.screenClass.rail - if (combined) 280 else 0
        space / fontScale < 320
    }
    private var fullDelta = ""
    private val overlay = host.box(true)
    private val navigation = host.box()
    private val star = host.icon(R.drawable.lc_star, host.getString(R.string.add_watch)) {
        series?.let {
            val favorites = store.favorites
            if (it.instrument in favorites) store.favorites = favorites - it.instrument
            else if (!store.addFavorites(listOf(it.instrument))) {
                android.widget.Toast.makeText(host, R.string.sync_full, android.widget.Toast.LENGTH_LONG).show()
            }
            refreshStar()
        }
    }
    private val empty = host.label(size = 15, color = host.palette.muted).apply { gravity = Gravity.CENTER; pad(24, 8) }
    private val emptyAction = host.button(host.getString(R.string.retry)) { retry() }
    private val wait = android.widget.ProgressBar(host).apply {
        indeterminateTintList = ColorStateList.valueOf(host.palette.muted)
    }
    private val noChart = host.box(true).apply {
        gravity = Gravity.CENTER
        addView(wait, LinearLayout.LayoutParams(host.d(26), host.d(26)))
        append(empty)
        addView(emptyAction)
    }
    private val transient = host.label(size = 12, color = host.palette.amber).apply {
        gravity = Gravity.CENTER
        minimumHeight = host.d(48)
        pad(10, 6)
        visibility = View.GONE
    }
    private val auto = host.button(host.getString(R.string.auto)) { chart.setAuto(true) }
    private val go = host.icon(R.drawable.lc_latest, host.getString(R.string.latest)) { chart.reset() }
    private val placementText = host.label(size = 13, strong = true).single()
    private val placementBar = host.box().apply {
        visibility = View.GONE
        background = host.surface(host.palette.floating, 8)
        setPaddingRelative(host.d(12), 0, host.d(4), 0)
        append(placementText, 1f)
        append(host.button(host.getString(R.string.cancel)) { cancelPlacement() })
    }
    private val fallbackDrawingBar = host.box().apply {
        visibility = View.GONE
        background = host.surface(host.palette.floating, 8)
        setPaddingRelative(host.d(10), 0, host.d(4), 0)
    }
    private val alertBannerTitle = host.label(size = 13, color = host.palette.amber, strong = true).single()
    private val alertBannerDetail = host.label(size = 12, color = host.palette.muted).single()
    private var activeBannerAlert: PriceAlert? = null
    private val alertBanner = host.box().apply {
        visibility = View.GONE
        background = host.plate(host.palette.floating, 10, host.palette.amber)
        setPaddingRelative(host.d(12), host.d(6), host.d(6), host.d(6))
        append(host.box(true).apply {
            append(alertBannerTitle)
            append(alertBannerDetail)
        }, 1f)
        append(host.button(host.getString(R.string.alert_banner_edit)) {
            val alert = activeBannerAlert
            dismissAlertBanner()
            if (alert != null) openAlertEditor(alert)
        })
        append(host.button(host.getString(R.string.alert_banner_ok), primary = true) {
            dismissAlertBanner()
        })
    }
    private val format = QuoteText()
    private val dateFormat = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT)
    private val drawingStore = DrawingStore(host.noBackupFilesDir)
    internal val drawingEngine = DrawingEngine(
        initialMarket = "",
        initialMagnet = store.magnetMode,
        initialKeepDrawing = store.keepDrawing,
        initialFavorites = store.favoriteTools
    )
    private val drawingCanvas = DrawingCanvas(host, host.palette, drawingStore)
    private val drawingController = DrawingTouchController(drawingEngine, drawingCanvas)
    private val drawingOverlayBar = DrawingOverlayBar(
        host = host,
        engine = drawingEngine,
        onOpenToolbox = ::openDrawingToolbox,
        onOpenEditor = { d ->
            if (!isDrawingReadOnly) {
                host.showDrawingEditor(d.id, drawingEngine, drawingStore, ::onDrawingImageSaved, buildSyncScopeControl())
            }
        },
        onOpenList = {
            if (!isDrawingReadOnly) {
                host.showDrawingList(drawingEngine) { d ->
                    host.showDrawingEditor(d.id, drawingEngine, drawingStore, ::onDrawingImageSaved, buildSyncScopeControl())
                }
            }
        },
        onFinishDraft = { close -> drawingEngine.finishDraft(chart.drawingCoords, close = close) },
        onPrefsChanged = ::persistDrawingPrefs,
        isReadOnly = { isDrawingReadOnly }
    )
    private var loadedDrawingMarket: String? = null
    private var syncedMode = false
    private var syncedPictures: Map<String, ByteArray> = emptyMap()
    private var drawingScopeGlobalOverride: Boolean? = null
    private val isDrawingReadOnly: Boolean get() = syncedMode && !canEditDrawings()
    private fun effectiveDrawingScopeGlobal(): Boolean =
        drawingScopeGlobalOverride ?: (syncedPreferences()?.defaultDrawingScopeGlobal == true)

    private fun setDrawingScopeGlobal(global: Boolean) {
        drawingScopeGlobalOverride = global
        val prefs = syncedPreferences()
        val editor = editPreference
        if (prefs?.sharingPreferences == true && editor != null) {
            editor(PreferenceChange.SetDrawingScope(prefs.drawingPrefs, global)) {
                drawingScopeGlobalOverride = null
            }
        }
    }

    private fun buildSyncScopeControl(): DrawingSyncScopeControl? {
        if (!canEditDrawings()) return null
        return DrawingSyncScopeControl(
            isGlobal = ::effectiveDrawingScopeGlobal,
            hasActiveLayout = activeLayoutId?.toULongOrNull() != null,
            onChange = ::setDrawingScopeGlobal
        )
    }

    val isAwaitingDrawingsLoad: Boolean get() = syncedCoordinator.awaitingInitialLoad

    private val syncedCoordinator = SyncedDrawingCoordinator(
        engine = drawingEngine,
        defaultLayoutScope = {
            if (effectiveDrawingScopeGlobal()) null
            else activeLayoutId?.takeIf { it.toULongOrNull() != null }
        },
        commit = { change, onSettled ->
            if (!canEditDrawings()) {
                onSettled(false)
            } else {
                val withResult = editDrawingResult
                val editor = editDrawing
                when {
                    withResult != null -> withResult(change, onSettled)
                    editor != null -> editor(change) { onSettled(true) }
                    else -> onSettled(false)
                }
            }
        }
    )

    private fun syncReadOnlyState() {
        val ro = isDrawingReadOnly
        drawingController.readOnly = ro
        if (ro && drawingEngine.activeTool != null && drawingEngine.activeTool?.isTemporary != true) {
            drawingEngine.cancelDraft()
        }
        drawingOverlayBar.refresh()
    }

    private fun onDrawingImageSaved(hash: String, bytes: ByteArray) {
        drawingController.invalidateAsset(hash)
        if (syncedMode && canEditDrawings()) {
            syncedPictures = syncedPictures + (hash to bytes)
            drawingCanvas.setSyncedPictures(syncedPictures)
            stageDrawingPicture?.invoke(bytes)
        }
    }

    private fun persistDrawingPrefs() {
        store.magnetMode = drawingEngine.magnetMode
        store.keepDrawing = drawingEngine.keepDrawing
        store.favoriteTools = drawingEngine.favoriteTools
    }

    private fun openDrawingToolbox() {
        cancelPlacement()
        syncReadOnlyState()
        host.showDrawingToolbox(
            drawingEngine,
            ::persistDrawingPrefs,
            {
                host.showDrawingList(drawingEngine) { d ->
                    host.showDrawingEditor(d.id, drawingEngine, drawingStore, ::onDrawingImageSaved, buildSyncScopeControl())
                }
            },
            readOnly = isDrawingReadOnly,
            syncScope = buildSyncScopeControl()
        )
    }

    private fun refreshAlertsForCurrentMarket() {
        val market = series?.instrument?.key
        chart.setAlerts(if (market != null) alertStore.forMarket(market) else emptyList())
    }

    private fun dismissAlertBanner() {
        activeBannerAlert = null
        alertBanner.visibility = View.GONE
    }

    private fun showTriggeredAlertBanner(alert: PriceAlert) {
        activeBannerAlert = alert
        val priceText = formatAlertPrice(alert.price, history?.decimals, history?.currency.orEmpty())
        alertBannerTitle.text = host.getString(R.string.alert_triggered_banner, alert.symbol, priceText)
        alertBannerDetail.text = alert.note
        alertBannerDetail.visibility = if (alert.note.isNotBlank()) View.VISIBLE else View.GONE
        alertBanner.visibility = View.VISIBLE
        chart.performHapticFeedback(android.view.HapticFeedbackConstants.LONG_PRESS)
    }

    private fun openAlertEditor(existing: PriceAlert) {
        val lastClose = history?.bars?.lastOrNull()?.close
        host.showPriceAlertEditor(
            market = existing.market,
            symbol = existing.symbol,
            initialPrice = existing.price,
            lastClose = lastClose,
            decimals = history?.decimals,
            existing = existing,
            onSave = { updated ->
                alertStore.update(updated)
                refreshAlertsForCurrentMarket()
            },
            onDelete = { doomed ->
                alertStore.delete(doomed.id)
                if (activeBannerAlert?.id == doomed.id) dismissAlertBanner()
                refreshAlertsForCurrentMarket()
            }
        )
    }

    private fun openAlertsSheet() {
        val currentSeries = series ?: return
        host.showMarketAlertsSheet(
            market = currentSeries.instrument.key,
            symbol = currentSeries.instrument.ticker,
            lastClose = history?.bars?.lastOrNull()?.close,
            decimals = history?.decimals,
            currency = history?.currency.orEmpty(),
            store = alertStore,
            onAlertsChanged = ::refreshAlertsForCurrentMarket
        )
    }

    private fun onCrosshairPlusTapped(price: Double, timeMs: Long) {
        val currentSeries = series ?: return
        val market = currentSeries.instrument.key
        val ticker = currentSeries.instrument.ticker
        val lastClose = history?.bars?.lastOrNull()?.close
        val decimals = history?.decimals
        val currency = history?.currency.orEmpty()
        syncReadOnlyState()
        val canDraw = !isDrawingReadOnly

        host.showCrosshairQuickActions(
            ticker = ticker,
            price = price,
            decimals = decimals,
            currency = currency,
            canDraw = canDraw,
            onAddAlert = {
                host.showPriceAlertEditor(
                    market = market,
                    symbol = ticker,
                    initialPrice = price,
                    lastClose = lastClose,
                    decimals = decimals,
                    onSave = { created ->
                        if (alertStore.add(created).isFailure) {
                            android.widget.Toast.makeText(host, R.string.alert_limit_reached, android.widget.Toast.LENGTH_LONG).show()
                        }
                        refreshAlertsForCurrentMarket()
                    }
                )
            },
            onDrawHorizontalLine = {
                if (isDrawingReadOnly) return@showCrosshairQuickActions
                chart.stopReading()
                cancelPlacement()
                drawingEngine.selectTool(DrawingTool.HORIZONTAL_LINE)
                drawingEngine.placePoint(Anchor(timeMs, price), chart.drawingCoords)
            },
            onDrawTrendLine = {
                if (isDrawingReadOnly) return@showCrosshairQuickActions
                chart.stopReading()
                cancelPlacement()
                drawingEngine.selectTool(DrawingTool.TREND_LINE)
                drawingEngine.placePoint(Anchor(timeMs, price), chart.drawingCoords)
            },
            onDrawHorizontalRay = {
                if (isDrawingReadOnly) return@showCrosshairQuickActions
                chart.stopReading()
                cancelPlacement()
                drawingEngine.selectTool(DrawingTool.HORIZONTAL_RAY)
                drawingEngine.placePoint(Anchor(timeMs, price), chart.drawingCoords)
            },
            onDrawPriceNote = {
                if (isDrawingReadOnly) return@showCrosshairQuickActions
                chart.stopReading()
                cancelPlacement()
                drawingEngine.selectTool(DrawingTool.PRICE_LABEL)
                drawingEngine.placePoint(Anchor(timeMs, price), chart.drawingCoords)
            },
            onMoreDrawingTools = {
                chart.stopReading()
                openDrawingToolbox()
            }
        )
    }

    private fun loadLocalDrawingsFor(market: String, force: Boolean = false) {
        val needsSyncTransition = !syncedMode && canEditDrawings()
        if (!force && !needsSyncTransition && loadedDrawingMarket == market) return
        loadedDrawingMarket = market
        if (syncedMode || canEditDrawings()) {
            syncedMode = true
            syncReadOnlyState()
            if (drawingEngine.market != market || syncedCoordinator.activeMarket != market) {
                syncedCoordinator.reset(market, awaitingInitialLoad = true)
                drawingEngine.loadMarket(market, emptyList())
            }
            return
        }
        val loaded = drawingStore.load(market).getOrDefault(emptyList())
        drawingEngine.loadMarket(market, loaded)
    }

    init {
        with(host) {
            root.setBackgroundColor(palette.base)
            chart.chords.preview = controls::previewShortcut
            chart.chords.commit = { action ->
                if (action == com.sublogik.localcharts.model.ChartChord.Action.FULLSCREEN) {
                    if (history != null) {
                        chart.tick()
                        fullscreen(!fullscreen)
                    }
                } else controls.commitShortcut(action)
            }
            chart.scaleLeft = left
            quote.pad(if (rich) 16 else 6)
            controls.style(store.options.candles)
            if (rich) {
                header.setPaddingRelative(d(16), 0, d(6), 0)
                header.append(badge)
                header.append(box(true).apply {
                    pad(9)
                    append(ticker)
                    append(company)
                    action(getString(R.string.search), click = search)
                }, 1f)
                header.append(star)
                header.append(icon(R.drawable.lc_expand, getString(R.string.fullscreen)) { fullscreen(true) })
                header.append(icon(R.drawable.lc_sliders, getString(R.string.quick_settings)) { settings() })
                root.addView(header, LinearLayout.LayoutParams(-1, d(48)))
                last.letterSpacing = -.04f
            }
            for ((field, size) in listOf(last to (if (rich) 36 else 21), delta to 14, status to 12)) {
                field.maxLines = if (field == status) 2 else 1
                field.ellipsize = TextUtils.TruncateAt.END
                field.setAutoSizeTextTypeUniformWithConfiguration(10, size, 1, android.util.TypedValue.COMPLEX_UNIT_SP)
            }
            if (rich || smallQuote) {
                quote.append(box().apply {
                    append(last.apply { maxWidth = d(if (rich) 136 else 120) })
                    if (rich) append(currency.apply { maxWidth = d(55); pad(4) })
                }, 1f, fill = true)
                quote.append(box(true).apply {
                    gravity = Gravity.CENTER_VERTICAL
                    addView(delta.apply { gravity = Gravity.END or Gravity.CENTER_VERTICAL; pad(0) },
                        LinearLayout.LayoutParams(-1, 0, 1f))
                    addView(status.apply { maxLines = 1 }, LinearLayout.LayoutParams(-1, 0, 1f))
                }, if (rich) 1f else 1.45f, fill = true)
            } else {
                quote.append(last, 1f, fill = true)
                quote.append(delta, 1.35f, fill = true)
                quote.append(status, 1.2f, fill = true)
            }
            quote.action(getString(R.string.chart_info)) { details() }
            if (combined) {
                root.addView(header.apply {
                    addView(controls.root, LinearLayout.LayoutParams(d(280), -1))
                    append(icon(R.drawable.lc_draw, getString(R.string.draw_tools), ::openDrawingToolbox).apply {
                        setOnLongClickListener {
                            cancelPlacement()
                            syncReadOnlyState()
                            drawingEngine.selectTool(if (isDrawingReadOnly) DrawingTool.RULER else drawingEngine.lastUsedTool)
                            true
                        }
                    })
                    append(quote, 1f, fill = true)
                }, LinearLayout.LayoutParams(-1, d(48)))
            }
            root.append(transient)
            root.append(pane, 1f)
            // Let the glance strip's touch area extend into the chart's top margin.
            val inset = if (combined) 0 else d(screenClass.glance)
            pane.addView(chart, FrameLayout.LayoutParams(-1, -1).apply { topMargin = inset })
            pane.addView(scroll(noChart).apply { isFillViewport = true }, FrameLayout.LayoutParams(-1, -1).apply {
                topMargin = inset
            })
            overlay.append(facts)
            for (study in listOf(ema, sma)) {
                study.setPaddingRelative(0, d(5), d(6), 0)
                studyLabels.append(study, 1f)
            }
            overlay.append(studyLabels)
            overlay.addOnLayoutChangeListener { _, _, top, _, bottom, _, _, _, _ ->
                if (!fullscreen) chart.legendHeight = bottom - top + d(13)
            }
            pane.addView(overlay, FrameLayout.LayoutParams(-1, -2).apply {
                topMargin = inset + d(6)
                leftMargin = d(if (left) 74 else if (rich) 16 else 6)
                rightMargin = d(if (left) 6 else 74)
            })
            if (!combined) pane.addView(quote, FrameLayout.LayoutParams(-1, d(48)))
            exit.visibility = View.GONE
            exit.background = surface(palette.floating, 8)
            pane.addView(exit, FrameLayout.LayoutParams(-2, -2, Gravity.TOP or Gravity.START))
            auto.background = surface(palette.fill, 8)
            go.background = surface(palette.fill, 8)
            navigation.append(auto)
            navigation.append(go)
            // The thumb side is physical, even in RTL.
            val rtl = resources.configuration.layoutDirection == View.LAYOUT_DIRECTION_RTL
            val side = if (left != rtl) Gravity.START else Gravity.END
            pane.addView(navigation, FrameLayout.LayoutParams(-2, -2, Gravity.BOTTOM or side).apply {
                bottomMargin = d(36)
                leftMargin = d(6)
                rightMargin = d(6)
            })
            val edge = if (combined) Gravity.TOP else Gravity.BOTTOM
            pane.addView(controls.preview, FrameLayout.LayoutParams(-2, -2, edge or side).apply {
                setMargins(d(16), d(12), d(16), d(48))
            })
            pane.addView(placementBar, FrameLayout.LayoutParams(-1, -2, Gravity.TOP).apply {
                topMargin = inset + d(6)
                leftMargin = d(8)
                rightMargin = d(8)
            })
            pane.addView(alertBanner, FrameLayout.LayoutParams(-1, -2, Gravity.TOP).apply {
                topMargin = inset + d(6)
                leftMargin = d(8)
                rightMargin = d(8)
            })
            pane.addView(fallbackDrawingBar, FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM).apply {
                bottomMargin = d(36)
                leftMargin = d(8)
                rightMargin = d(8)
            })
            if (!combined) {
                root.addView(drawingOverlayBar.root, LinearLayout.LayoutParams(-1, -2))
                root.addView(controls.root, LinearLayout.LayoutParams(-1, d(48)))
            } else {
                root.addView(drawingOverlayBar.root, LinearLayout.LayoutParams(-1, -2))
            }
            controls.attachDrawAction(rich, ::openDrawingToolbox) {
                cancelPlacement()
                syncReadOnlyState()
                drawingEngine.selectTool(if (isDrawingReadOnly) DrawingTool.RULER else drawingEngine.lastUsedTool)
            }
            chart.drawingController = drawingController
            drawingEngine.onChanged = {
                drawingController.readOnly = isDrawingReadOnly
                drawingOverlayBar.refresh()
                controls.setDrawingActive(drawingEngine.activeTool != null || drawingEngine.selectedId != null || drawingEngine.ruler != null)
                chart.postInvalidateOnAnimation()
            }
            drawingEngine.onPersistNeeded = { market, items ->
                if (syncedMode || canEditDrawings()) {
                    syncedMode = true
                    if (canEditDrawings() && (editDrawingResult != null || editDrawing != null)) {
                        syncedCoordinator.onLocalMutation(market, items)
                    }
                } else if (drawingStore.save(market, items).isFailure) {
                    android.widget.Toast.makeText(host, R.string.draw_save_failed, android.widget.Toast.LENGTH_LONG).show()
                }
            }
            chart.scaleMenu = ::scale
            chart.readout = ::showBar
            chart.navigation = ::updateNavigation
            chart.requestHistory = older
            chart.eventTapped = ::details
            chart.onCrosshairPlusTapped = ::onCrosshairPlusTapped
            chart.onAlertTapped = ::openAlertEditor
            chart.onAlertMoved = { alert, newPrice ->
                alertStore.movePrice(alert.id, newPrice)
                refreshAlertsForCurrentMarket()
            }
            chart.onPlacementAnchor = ::onPlacementAnchor
            chart.onPlacementCancelled = ::cancelPlacement
            chart.onDrawingSelected = ::updateDrawingBar
            chart.onDrawingMoved = { seen, moved ->
                if (canEditDrawings()) commitDrawing(DrawingChange.Replace(seen, moved))
            }
            updateNavigation(true, false)
        }
    }

    private fun updatePlacementBar() {
        val tool = placementTool
        if (tool == null) {
            placementBar.visibility = View.GONE
            return
        }
        val name = host.toolLabel(tool)
        placementText.text = host.getString(
            if (placementFirst == null) R.string.drawing_tap_place else R.string.drawing_tap_second,
            name
        )
        placementBar.visibility = View.VISIBLE
    }

    private fun updateDrawingBar(item: WorkspaceArtwork.Item?) = with(host) {
        selectedDrawing = item
        fallbackDrawingBar.removeAllViews()
        if (item == null || !canEditDrawings()) {
            fallbackDrawingBar.visibility = View.GONE
            return@with
        }
        val d = item.drawing
        fallbackDrawingBar.append(label(drawingTitle(d), 13, strong = true).single(), 1f)
        if (d.supportsText) {
            fallbackDrawingBar.append(button(getString(R.string.drawing_edit_text)) {
                showDrawingTextPanel(getString(R.string.drawing_edit_text), d.text, d.textLimit) { text ->
                    commitDrawing(DrawingChange.Replace(item, d.withText(text)))
                }
            })
        }
        fallbackDrawingBar.append(button(getString(if (d.locked) R.string.drawing_unlock else R.string.drawing_lock)) {
            commitDrawing(DrawingChange.Replace(item, d.withLocked(!d.locked)))
        })
        fallbackDrawingBar.append(button(getString(R.string.drawing_hide)) {
            commitDrawing(DrawingChange.Replace(item, d.withHidden(true)))
        })
        fallbackDrawingBar.append(icon(R.drawable.lc_remove, getString(R.string.drawing_delete)) {
            commitDrawing(DrawingChange.Replace(item, null))
        })
        fallbackDrawingBar.append(icon(R.drawable.lc_close, getString(R.string.done)) {
            chart.selectDrawing(null)
        })
        fallbackDrawingBar.visibility = View.VISIBLE
    }

    private fun details(events: List<MarketEvent>? = null) {
        history?.let { host.showDetails(it, shown, events, selectedBar) }
    }

    private fun scale() = host.scaleSheet(store, chart, ::optionsChanged)

    private fun optionsChanged(options: ChartOptions) {
        layoutSlot = null
        controls.style(options.candles)
        chart.setData(history, options)
        updateCountdown()
    }

    fun settings(showStudies: Boolean = false) {
        if (showStudies) return host.showStudies(
            store, ::optionsChanged, syncedFavoriteIndicators, editIndicatorFavorite
        )
        host.showChartOptions(store, { sheet ->
            val item = series
            if (item != null && root.isShown) {
                sheet.body.append(host.row(item.instrument.ticker, names(item.instrument) ?: feedLabel(item.instrument.feed)))
                sheet.body.append(host.box().apply {
                    val toggle = host.icon(R.drawable.lc_star, star.contentDescription.toString()) {
                        star.performClick()
                        sheet.close()
                    }
                    toggle.setImageResource(if (star.isSelected) R.drawable.lc_star_on else R.drawable.lc_star)
                    append(toggle, 1f)
                    append(host.icon(R.drawable.lc_search, host.getString(R.string.search)) {
                        sheet.close()
                        search()
                    }, 1f)
                    if (history != null) append(host.icon(R.drawable.lc_info, host.getString(R.string.chart_info)) {
                        sheet.close()
                        details()
                    }, 1f)
                    append(host.icon(R.drawable.lc_refresh, host.getString(R.string.refresh)) {
                        sheet.close()
                        retry()
                    }, 1f)
                })
                if (history != null) sheet.body.append(host.row(host.getString(R.string.fullscreen)) {
                    sheet.close()
                    fullscreen(true)
                })
                sheet.body.line()
            }
            sheet.body.append(host.row(host.getString(R.string.draw_tools), image = R.drawable.lc_forward) {
                sheet.close()
                openDrawingToolbox()
            })
            if (item != null) {
                val activeAlerts = alertStore.activeCount(item.instrument.key)
                val alertCount = activeAlerts.takeIf { it > 0 }?.toString()
                sheet.body.append(host.row(host.getString(R.string.alerts_title), alertCount, R.drawable.lc_forward) {
                    sheet.close()
                    openAlertsSheet()
                })
            }
            sheet.body.append(host.row(host.getString(R.string.indicators), image = R.drawable.lc_forward) {
                sheet.close()
                host.showStudies(store, ::optionsChanged, syncedFavoriteIndicators, editIndicatorFavorite)
            })
            if (canEditDrawings() || artwork.items.isNotEmpty()) {
                val countDetail = artwork.items.size.takeIf { it > 0 }?.toString()
                sheet.body.append(host.row(host.getString(R.string.sync_drawings), countDetail, R.drawable.lc_forward) {
                    sheet.close()
                    openDrawings()
                })
            }
            val currentTemplates = syncedTemplates()
            val prefs = syncedPreferences()
            if (prefs?.sharingTemplates == true || currentTemplates.isNotEmpty()) {
                val countDetail = currentTemplates.size.takeIf { it > 0 }?.toString()
                sheet.body.append(host.row(host.getString(R.string.sync_templates), countDetail, R.drawable.lc_forward) {
                    sheet.close()
                    openTemplates()
                })
            }
            sheet.body.append(host.row(host.getString(R.string.price_scale), image = R.drawable.lc_forward) {
                sheet.close()
                scale()
            })
        }, ::optionsChanged, onThemeChanged)
    }

    fun refreshStar() {
        controls.updateSymbol()
        val on = series?.instrument in store.favorites
        star.setImageResource(if (on) R.drawable.lc_star_on else R.drawable.lc_star)
        star.contentDescription = host.getString(if (on) R.string.remove_watch else R.string.add_watch)
        star.tooltipText = star.contentDescription
        star.isSelected = on
    }

    private fun updateStudies(index: Int) = with(host) {
        val options = effectiveOptions
        fun display(field: android.widget.TextView, name: String, length: Int?, value: Double?) {
            field.isGone = length == null
            if (length == null) return
            val title = getString(R.string.format_study, name, length)
            field.text = if (value == null || smallQuote) title else "$title ${format.price(value)}"
        }
        display(ema, "EMA", options.ema, chart.emaAt(index))
        display(sma, "SMA", options.sma, chart.smaAt(index))
        studyLabels.isGone = options.ema == null && options.sma == null
    }

    fun bind(next: Series, keep: Boolean = false) = with(host) {
        val preserve = (keep || series == next) && history?.series == next
        if (series?.instrument != next.instrument) {
            cancelPlacement()
            chart.selectDrawing(null)
            dismissAlertBanner()
        }
        series = next
        if (rich) {
            badge.setMark(next.instrument.ticker)
            ticker.text = next.instrument.ticker
            if (!preserve) company.text = names(next.instrument) ?: feedLabel(next.instrument.feed)
        }
        if (!preserve) shown = next.shown
        loadLocalDrawingsFor(next.instrument.key)
        refreshAlertsForCurrentMarket()
        val options = effectiveOptions
        controls.bind(next, shown)
        controls.style(options.candles)
        refreshStar()
        if (!preserve) {
            chart.setData(null, options)
            history = null
        }
        render(QuoteState(next, history, if (preserve) QuoteState.Status.SAVED else QuoteState.Status.LOADING,
            hours = shown))
    }

    private fun updateNavigation(autoOn: Boolean, away: Boolean) {
        auto.visibility = if (autoOn) View.GONE else View.VISIBLE
        auto.contentDescription = host.getString(R.string.auto_off_hint)
        go.visibility = if (away) View.VISIBLE else View.GONE
    }

    private val clock = ChartClock()
    private var pending: QuoteState? = null
    private var live = false
    private val flush = Runnable {
        pending?.let { state ->
            pending = null
            clock.delay(SystemClock.uptimeMillis(), false)
            present(state)
        }
    }
    private val second = Runnable { updateCountdown() }

    fun pause() {
        chart.cancelGesture()
        root.removeCallbacks(flush)
        root.removeCallbacks(second)
        pending = null
        live = false
        chart.countdown("")
    }

    private fun updateCountdown() {
        root.removeCallbacks(second)
        val seconds = history?.let { clock.remaining(it, System.currentTimeMillis() / 1000, live && store.options.countdown) }
        if (seconds == null) {
            chart.countdown("")
        } else {
            chart.countdown(android.text.format.DateUtils.formatElapsedTime(seconds))
            root.postDelayed(second, 1000 - System.currentTimeMillis() % 1000)
        }
    }

    private val QuoteState.isLive get() = status == QuoteState.Status.STREAMING && problem == null &&
        (note == null || note.say == Say.LIVE)

    fun render(state: QuoteState) {
        if (state.series != series) return
        val revision = live && state.isLive &&
            !state.older && state.pagingError == null && state.history != null &&
            state.history.bars.last().time == history?.bars?.last()?.time &&
            state.history.bars.first().time == history?.bars?.first()?.time
        val wait = clock.delay(SystemClock.uptimeMillis(), revision)
        if (wait > 0) {
            if (pending == null) root.postDelayed(flush, wait)
            pending = state
            return
        }
        root.removeCallbacks(flush)
        pending = null
        present(state)
    }

    private fun present(state: QuoteState) {
        live = state.isLive
        val snapshot = state.history?.takeIf { it.series.key == state.series.key }
        val visible = snapshot != null
        (noChart.parent as View).visibility = if (visible) View.GONE else View.VISIBLE
        chart.visibility = if (visible) View.VISIBLE else View.GONE
        controls.snapshot = state.previewHistory()
        quote.visibility = if (fullscreen) View.GONE else chart.visibility
        navigation.visibility = chart.visibility
        overlay.visibility = if (fullscreen) View.GONE else chart.visibility
        val failed = state.problem
        val message = state.errorLabel()
        val note = state.note
        // The PC can answer with another session than the one asked for, and says which.
        val lastHours = shown
        shown = state.hours ?: state.series.shown
        controls.bind(state.series, shown)
        if (snapshot == null) {
            pause()
            if (history != null) chart.setData(null, effectiveOptions)
            history = null
            selectedBar = null
            if (fullscreen && (failed != null || note != null || state.status != QuoteState.Status.LOADING))
                fullscreen(false)
            status.text = ""
            transient.visibility = View.GONE
            if (note != null) return explain(note)
            empty.setTextColor(host.palette.muted)
            empty.setText(message)
            wait.visibility = if (failed == null) View.VISIBLE else View.GONE
            emptyAction.visibility = if (failed == null) View.GONE else View.VISIBLE
            if (failed == Quotes.Failure.UNSUPPORTED || failed == Quotes.Failure.SYMBOL ||
                    failed == Quotes.Failure.DENIED) {
                emptyAction.setText(R.string.open_another)
                emptyAction.setOnClickListener { search() }
            } else {
                emptyAction.setText(R.string.retry)
                emptyAction.setOnClickListener { retry() }
            }
            return
        }
        if (note != null) {
            status.text = if (note.brief) host.words(note) else ""
            status.setTextColor(host.palette.color(note))
        } else {
            status.text = when (state.status) {
                QuoteState.Status.SAVED, QuoteState.Status.LOADING ->
                    host.getString(R.string.saved, dateFormat.format(Date(snapshot.asOf * 1000)))
                QuoteState.Status.REFRESHING -> host.getString(R.string.refreshing)
                QuoteState.Status.STREAMING -> host.getString(R.string.streaming)
                QuoteState.Status.DELAYED -> host.getString(R.string.delayed)
                QuoteState.Status.OFFLINE -> host.getString(R.string.offline, dateFormat.format(Date(snapshot.asOf * 1000)))
                // Only the PC's charts, which have a note.
                QuoteState.Status.QUIET, QuoteState.Status.LATE -> ""
            }
            status.setTextColor(when (state.status) {
                QuoteState.Status.OFFLINE, QuoteState.Status.SAVED -> host.palette.amber
                QuoteState.Status.STREAMING -> host.palette.success
                else -> host.palette.muted
            })
        }
        val banner = when {
            note != null && !note.brief -> host.words(note)
            failed != null -> host.getString(message)
            state.pagingError != null -> host.getString(R.string.more_failed)
            state.older -> host.getString(R.string.loading_older)
            else -> null
        }
        transient.setTextColor(note?.let(host.palette::color) ?: host.palette.amber)
        if (transient.text.toString() != banner.orEmpty()) transient.text = banner.orEmpty()
        transient.visibility = if (banner != null) View.VISIBLE else View.GONE
        val way = note?.takeIf { !it.brief }?.way ?: Way.NONE
        if (way == Way.NONE) transient.setOnClickListener(null) else transient.setOnClickListener { act(way) }
        transient.isClickable = way != Way.NONE
        if (rich && snapshot !== history) {
            currency.text = snapshot.currency
            company.text = listOfNotNull(snapshot.name ?: names(state.series.instrument),
                snapshot.venue.takeIf { it.isNotBlank() }).distinct().joinToString(" · ")
        }
        if (snapshot !== history) {
            history = snapshot
            chart.setData(snapshot, effectiveOptions)
            val latestClose = snapshot.bars.lastOrNull()?.close
            if (latestClose != null && latestClose.isFinite() &&
                state.status.isFreshForAlertEvaluation() && state.problem == null) {
                val fired = alertStore.evaluate(state.series.instrument.key, latestClose)
                if (fired.isNotEmpty()) {
                    refreshAlertsForCurrentMarket()
                    showTriggeredAlertBanner(fired.first())
                }
            }
        } else if (lastHours != shown) {
            showBar(snapshot, selectedBar)
        }
        quote.contentDescription = listOf(last.text, currency.text, fullDelta, status.text).filter { it.isNotBlank() }.joinToString(", ")
        if (combined || rich) {
            exit.text = listOf(state.series.instrument.ticker, format.price(snapshot.bars.last().close), status.text,
                host.getString(R.string.exit_fullscreen)).joinToString(" · ")
        }
        updateCountdown()
        // The phone's own feeds wait out a pause by themselves. What the PC asks IBKR for is counted.
        if (state.pagingError != null && note != null) chart.moreFailed()
        else if (state.pagingError != null || state.status == QuoteState.Status.SAVED) chart.moreAvailable()
    }

    /** What to show where IBKR has no such night. The exchanges' own night can still be there. */
    private val shorter get() = if (series?.shown == Hours.ALL) Hours.EXCHANGES else Hours.EXTENDED

    /** In place of a chart that has no candles yet. */
    private fun explain(note: Note) {
        empty.text = host.words(note)
        empty.setTextColor(if (note.waits) host.palette.muted else host.palette.color(note))
        wait.visibility = if (note.waits) View.VISIBLE else View.GONE
        val way = note.way
        emptyAction.visibility = if (way == Way.NONE) View.GONE else View.VISIBLE
        emptyAction.setText(when (way) {
            Way.ADD -> R.string.link_add
            Way.SHORTER -> if (shorter == Hours.EXCHANGES) R.string.say_use_most else R.string.say_use_extended
            Way.OTHER -> R.string.search
            else -> R.string.retry
        })
        emptyAction.setOnClickListener { act(way) }
    }

    private fun act(way: Way) {
        when (way) {
            Way.ADD -> addPc()
            Way.SHORTER -> series?.let { change(it.copy(hours = shorter)) }
            Way.OTHER -> search()
            Way.RETRY -> retry()
            Way.NONE -> {}
        }
    }

    private fun showBar(data: History, selected: Int?) {
        val i = selected ?: data.bars.lastIndex
        val bar = data.bars[i]
        format.decimals = data.decimals
        val previous = data.changeReference(selected, shown)
        last.text = format.price(bar.close)
        val diff = previous?.let { bar.close - it }
        if (previous != null && diff != null && (diff / abs(previous) * 100).isFinite()) {
            val percent = format.percent(diff / abs(previous) * 100)
            val span = data.changeSpan(selected)
            fullDelta = listOfNotNull(span, host.getString(R.string.format_change, format.price(diff, true), percent)).joinToString(" ")
            delta.text = if (!smallQuote) fullDelta else
                listOfNotNull(span, host.getString(R.string.format_percent, percent)).joinToString(" ")
            delta.setTextColor(host.palette.movement(diff))
        } else {
            fullDelta = ""
            delta.text = ""
        }
        updateStudies(i)
        quote.contentDescription = listOf(last.text, currency.text, fullDelta, status.text).filter { it.isNotBlank() }.joinToString(", ")
        selectedBar = selected
        facts.update(bar, effectiveOptions.volume, data.decimals)
    }
}

internal fun QuoteState.Status.isFreshForAlertEvaluation(): Boolean =
    this != QuoteState.Status.SAVED &&
        this != QuoteState.Status.OFFLINE &&
        this != QuoteState.Status.LOADING

internal fun QuoteState.errorLabel(): Int = when (problem) {
    Quotes.Failure.NETWORK -> R.string.no_network
    Quotes.Failure.SYMBOL -> R.string.missing_symbol
    Quotes.Failure.DENIED -> R.string.denied
    Quotes.Failure.RATE -> R.string.throttled
    Quotes.Failure.OLDEST, Quotes.Failure.EMPTY -> R.string.no_data
    Quotes.Failure.UNSUPPORTED -> R.string.feed_unavailable
    Quotes.Failure.PROVIDER -> R.string.provider_error
    null -> R.string.loading
}
