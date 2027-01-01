package com.sublogik.localcharts

import android.app.Application
import android.net.ConnectivityManager
import android.net.Network
import android.os.Handler
import android.os.Looper
import com.sublogik.localcharts.data.Quotes
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.ViewModelProvider
import com.sublogik.localcharts.data.LayoutLibrary
import com.sublogik.localcharts.data.SeriesPool
import com.sublogik.localcharts.data.Timing
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.ChartLayout
import android.os.Bundle
import android.view.View
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import androidx.core.view.isNotEmpty
import com.sublogik.localcharts.alert.PriceAlertStore
import com.sublogik.localcharts.benchmarks.BenchmarkSession
import com.sublogik.localcharts.benchmarks.BenchmarksScreen
import com.sublogik.localcharts.calendar.CalendarScreen
import com.sublogik.localcharts.calendar.CalendarSession
import com.sublogik.localcharts.data.ChartSession
import com.sublogik.localcharts.data.LayoutChartRef
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.PreviewCache
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.model.Viewport
import com.sublogik.localcharts.options.OptionsScreen
import com.sublogik.localcharts.options.OptionsSession
import com.sublogik.localcharts.ui.*
import com.sublogik.localcharts.sync.DeviceSync
import com.sublogik.localcharts.sync.PreferenceChange
import com.sublogik.localcharts.sync.WorkspaceSetting
import com.sublogik.localcharts.update.UpdateManager
import okhttp3.OkHttpClient
import java.io.File
import java.util.concurrent.TimeUnit

/** The zoom and price range the user set, together with the chart they belong
 * to. On any other symbol or interval they could leave the chart blank. */
internal class SavedView {
    private var series: Series? = null
    private var viewport: Viewport? = null

    fun keep(series: Series?, viewport: Viewport) {
        this.series = series
        this.viewport = viewport
    }

    fun of(series: Series?): Viewport? = viewport.takeIf { series != null && series == this.series }
}

class MainActivity : ComponentActivity() {
    private lateinit var workspace: Workspace
    private lateinit var store: MobileState
    private lateinit var feed: SeriesPool
    private var chartOrigin = Page.HOME
    /** Lives across rotation. Holds no Activity, View or window. */
    internal class Workspace(app: Application) : AndroidViewModel(app) {
        private val previews = PreviewCache(File(app.cacheDir, "candles"))
        val pc = PcCharts(app)
        private val previewsClock = Timing()
        val client by lazy { (app as? MarketClient)?.http ?: sharedMarketClient }
        val feed = SeriesPool(pc, { ChartSession(previews, client, previewsClock) }) { ChartSession(previews, client) }
        val library = LayoutLibrary(app)
        val sync = DeviceSync(app, MobileState(app), pc)
        val updater = UpdateManager(app, sync.state)
        val view = SavedView()
        val scans = ScanSession()
        val calendar = CalendarSession(app, client)
        val options = OptionsSession()
        val benchmarks = BenchmarkSession(app, client)
        val alerts = PriceAlertStore(app.noBackupFilesDir)
        var selection: WatchlistView.Selection? = null
        override fun onCleared() {
            calendar.close()
            benchmarks.close()
            updater.close()
            sync.close()
            feed.close()
            previewsClock.worker.shutdown()
            pc.close()
        }
    }

    private val back = object : OnBackPressedCallback(false) {
        override fun handleOnBackPressed() {
            if (nav.dismiss()) return
            if (page == Page.SCREENER) return showPage(workspace.scans.origin)
            if (page == Page.WATCHLIST && watchlist.cancelSelection()) return
            if (page == Page.LAYOUTS && layouts.back()) return
            if (page == Page.CALENDAR && calendarScreen.back()) return
            if (page == Page.CHART && screen.chart.back()) return
            if (page == Page.CHART && screen.fullscreen) return screen.fullscreen(false)
            showPage(if (page == Page.CHART) chartOrigin else Page.HOME)
        }
    }
    private lateinit var deviceSync: DeviceSync
    private lateinit var pc: PcCharts
    private var pairing: DevicePanel? = null
    private var appliedThemeMode = ThemeMode.DARK
    internal lateinit var colors: Palette
        private set
    private lateinit var content: FrameLayout
    private lateinit var nav: Navigation
    private var page = Page.HOME
    private lateinit var restoring: Bundle
    private var searchPreview: SearchDemand? = null
    private val mounted = mutableMapOf<Page, View>()
    private var chartSlide: ChartPageSlide? = null
    private var foreground = false
    private val refreshPage = Runnable { refresh() }
    private var connected = true
    private val networks by lazy { getSystemService(ConnectivityManager::class.java) }
    private val connectivity = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = changed()
        override fun onLost(network: Network) = changed()
        private fun changed() {
            if (!foreground) return
            val available = networks.activeNetwork != null
            if (connected == available) return
            connected = available
            refresh()
        }
    }
    private var active: Series? = null
    private var activeLayout: LayoutChartRef? = null
    private val artworkGate = ArtworkLoadGate<LayoutChartRef>()
    private var bound: Series? = null
    private var viewed: Series? = null
    private var recordAfterLoad: Instrument? = null
    private val home: HomeScreen by lazy {
        HomeScreen(this, { openSeries(it, null) }, { showPage(Page.SETTINGS) }, { id ->
            watchlist.choose(id)
            showPage(Page.WATCHLIST)
        }, ::setup) { if (page == Page.HOME) refresh(it) }.apply {
            screenList = { showScreener(Page.HOME, null) }
            openOptions = { showPage(Page.OPTIONS) }
            openCalendar = { showPage(Page.CALENDAR) }
            openBenchmarks = { showPage(Page.BENCHMARKS) }
            if (!restoring.isEmpty) restore(restoring)
        }
    }

    private fun showSyncError(problem: DeviceSync.Problem) {
        val text = when (problem) {
            DeviceSync.Problem.FULL -> R.string.sync_space
            DeviceSync.Problem.STORAGE -> R.string.sync_store
            DeviceSync.Problem.REVIEW -> R.string.sync_conflict
            else -> R.string.sync_blocked
        }
        android.widget.Toast.makeText(applicationContext, text, android.widget.Toast.LENGTH_LONG).show()
    }

    private fun syncAppTheme(mode: ThemeMode) {
        val desktopName = WorkspaceSetting.desktopThemeName(mode) ?: return
        val prefs = deviceSync.preferences ?: return
        if (!deviceSync.paired || !prefs.sharingPreferences) return
        deviceSync.editPreference(
            PreferenceChange.SetAppTheme(prefs.appTheme, desktopName),
            failed = ::showSyncError
        )
    }

    private val screen: ChartScreen by lazy {
        ChartScreen(this, store, { next ->
            val keepScope = activeLayout?.takeIf { next.instrument == active?.instrument }
            openSeries(next, keepScope)
        }, { refresh(force = true) },
            { active?.let { feed.older(it) } }, ::search, ::showLink,
            {
                if (chartOrigin == Page.SCREENER) workspace.scans.carousel()
                else watchlist.carousel(deviceSync.lists)
            }, { ticker, provider ->
                showSearch(store, pc, initial = ticker, startFeed = provider, addPc = ::showLink, picked = ::openInstrument)
            }, workspace.alerts) { item ->
            val name = deviceSync.names[item.key] ?: if (item.linked)
                pc.names[item.symbol]?.name?.takeIf { it.isNotBlank() && it != item.ticker } else null
            val exchange = if (item.linked) pc.names[item.symbol]?.exchange ?: item.contract?.exchange else null
            listOfNotNull(name ?: feedLabel(item.feed), exchange).joinToString(" · ")
        }.apply {
            syncedIntervals = { deviceSync.intervals }
            editIntervals = { edit, done -> deviceSync.editIntervals(edit, done, ::showSyncError) }
            canEditDrawings = {
                deviceSync.paired && deviceSync.issue != DeviceSync.Problem.REVIEW &&
                    deviceSync.issue != DeviceSync.Problem.CHANGED
            }
            editDrawing = { change, done -> deviceSync.editDrawing(change, done, ::showSyncError) }
            editDrawingResult = { change, settled ->
                var settledOnce = false
                fun finish(ok: Boolean) {
                    if (settledOnce) return
                    settledOnce = true
                    settled(ok)
                }
                deviceSync.editDrawing(change, { finish(true) }) { problem ->
                    showSyncError(problem)
                    finish(false)
                }
            }
            stageDrawingPicture = { bytes ->
                deviceSync.addDrawingPicture(bytes) { problem -> showSyncError(problem) }
            }
            syncedTemplates = { deviceSync.templates }
            syncedPreferences = { deviceSync.preferences }
            syncedFavoriteTools = { deviceSync.favoriteTools }
            syncedFavoriteIndicators = { deviceSync.favoriteIndicators }
            editTemplate = { change, done -> deviceSync.editTemplate(change, done, ::showSyncError) }
            editPreference = { change, done -> deviceSync.editPreference(change, done, ::showSyncError) }
            editToolFavorite = { change, done -> deviceSync.editToolFavorite(change, done, ::showSyncError) }
            editIndicatorFavorite = { change, done -> deviceSync.editIndicatorFavorite(change, done, ::showSyncError) }
            onThemeChanged = ::syncAppTheme
            onFullscreen = nav::fullscreen
            if (!useRail) {
                val slide = ChartPageSlide(root, nav.root, ::mount) { selectPage(it, animate = false) }
                chartSlide = slide
                onPageDrag = { distance ->
                    if (foreground && page == Page.CHART) {
                        if (distance == null) slide.cancel() else slide.drag(distance)
                    }
                }
                onNavigate = { target ->
                    if (target == Page.CHART) nav.reveal()
                    else if (foreground && page == Page.CHART) slide.commit(target)
                }
            }
            workspace.view.of(active)?.let(chart::restore)
        }
    }

    private val watchlist: WatchlistView by lazy {
        WatchlistView(this, store, pc, ::showLink, ::openInstrument).apply {
            screenList = { showScreener(Page.WATCHLIST, it) }
            val app = applicationContext
            editList = { edit ->
                deviceSync.editList(edit) { problem ->
                    val text = when (problem) {
                        DeviceSync.Problem.FULL -> R.string.watch_full
                        DeviceSync.Problem.STORAGE -> R.string.sync_store
                        DeviceSync.Problem.REVIEW -> R.string.sync_conflict
                        else -> R.string.watch_changed
                    }
                    android.widget.Toast.makeText(app, text, android.widget.Toast.LENGTH_LONG).show()
                }
            }
            restore(restoring, deviceSync.lists, deviceSync.names, workspace.selection)
            workspace.selection = null
            demand = { if (page == Page.WATCHLIST) this@MainActivity.refresh() }
            compare = { symbols ->
                val preview = ChartLayout.fromWatchlist(symbols, active?.interval ?: Interval.DAY,
                    getString(R.string.watchlist))
                layouts.replace(preview) {
                    cancelSelection()
                    showPage(Page.LAYOUTS)
                }
            }
        }
    }

    private fun showScreener(origin: Page, listId: String?) {
        workspace.scans.origin = origin
        if (origin == Page.WATCHLIST) workspace.scans.choose(listId)
        showPage(Page.SCREENER)
    }

    private val screener: ScreenerView by lazy {
        ScreenerView(this, workspace.scans, store, ::openInstrument,
            back = { showPage(workspace.scans.origin) },
            request = { fresh ->
                if (page == Page.SCREENER && foreground && searchPreview == null) {
                    if (fresh) feed.rest()
                    refresh(fresh)
                }
            },
            pc = pc, online = { connected }, openLink = ::showLink,
            benchmarks = workspace.benchmarks)
    }

    private val optionsScreen: OptionsScreen by lazy {
        OptionsScreen(this, workspace.options, workspace.client, { store.favorites }, ::openInstrument)
    }

    private val calendarScreen: CalendarScreen by lazy {
        CalendarScreen(this, workspace.calendar) { connected }.apply {
            if (!restoring.isEmpty) restore(restoring)
        }
    }

    private val benchmarksScreen: BenchmarksScreen by lazy {
        BenchmarksScreen(this, workspace.benchmarks, workspace.benchmarks.mainUi,
            commoditiesOnly = false, onBack = { showPage(Page.HOME) }, onOpenChart = ::openInstrument)
    }

    private val layouts: LayoutScreen by lazy {
        LayoutScreen(this, store, workspace.library, pc, ::showLink, { showPairing() }, {
            showPage(Page.WATCHLIST)
            watchlist.beginSelection()
        }, ::openSeries, { if (page == Page.LAYOUTS) refresh() }).apply {
            layoutVersions = { deviceSync.layoutVersions }
            editLayout = { change, done -> deviceSync.editLayout(change, done, ::showSyncError) }
        }
    }

    private val settings: SettingsView by lazy {
        SettingsView(this, store, pc, workspace.updater, { screen.settings() }, { showPairing() }, ::showLink, ::syncStatus,
            restoring.getBoolean("gestureGuide"), ::syncAppTheme)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        workspace = ViewModelProvider(this)[Workspace::class.java]
        deviceSync = workspace.sync
        store = deviceSync.state
        val night = resources.configuration.uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK ==
            android.content.res.Configuration.UI_MODE_NIGHT_YES
        appliedThemeMode = store.themeMode
        colors = Palette(appliedThemeMode, night, store.colorBlindSafe)
        setTheme(panelTheme)
        val systemBars = if (colors.dark) SystemBarStyle.dark(0) else SystemBarStyle.light(0, colors.base)
        enableEdgeToEdge(statusBarStyle = systemBars, navigationBarStyle = systemBars)
        onBackPressedDispatcher.addCallback(this, back)
        pc = workspace.pc
        val side = useRail
        val shell = box(!side).apply {
            setBackgroundColor(palette.base)
            isMotionEventSplittingEnabled = false
            fitSystemBars()
        }
        content = FrameLayout(this).apply { isMotionEventSplittingEnabled = false }
        nav = Navigation(this, ::showPage, ::search, ::showMoreSheet)
        feed = workspace.feed
        restoring = savedInstanceState?.getBundle("pages") ?: Bundle()
        chartOrigin = when (savedInstanceState?.getString("chartOrigin")) {
            Page.WATCHLIST.name -> Page.WATCHLIST
            Page.SCREENER.name -> Page.SCREENER
            Page.LAYOUTS.name -> Page.LAYOUTS
            Page.OPTIONS.name -> Page.OPTIONS
            Page.BENCHMARKS.name -> Page.BENCHMARKS
            else -> if (savedInstanceState?.getBoolean("fromLayout") == true && workspace.library.current != null)
                Page.LAYOUTS else Page.HOME
        }
        active = store.current ?: benchmark(savedInstanceState?.getString("benchmark"))?.intraday()
        activeLayout = store.activeLayout
        viewed = active
        if (side) {
            shell.addView(nav.root, LinearLayout.LayoutParams(d(screenClass.rail), -1))
            shell.append(content, 1f, fill = true)
        } else {
            // The dock temporarily covers the chart controls without resizing the plot.
            nav.onCover = { screen.coverControls(it) }
            shell.append(FrameLayout(this).apply {
                isMotionEventSplittingEnabled = false
                addView(content, FrameLayout.LayoutParams(-1, -1))
                addView(nav.root, FrameLayout.LayoutParams(-1, -2, android.view.Gravity.BOTTOM).apply {
                    bottomMargin = -d(16)
                })
            }, 1f, fill = true)
        }
        setContentView(shell)
        val destination = savedInstanceState?.getString("destination")
        showPage(Page.entries.firstOrNull { it.name == destination } ?: Page.HOME)
        if (savedInstanceState?.getBoolean("syncPanelOpen") == true) showPairing()
        if (savedInstanceState?.getBoolean("linkPanel") == true) showLink()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        // A lazy page can go through several rotations before the user reopens it.
        val pages = Bundle(restoring)
        if (mounted.containsKey(Page.WATCHLIST)) {
            watchlist.save(pages)
            workspace.selection = watchlist.selection
        }
        if (mounted.containsKey(Page.HOME)) home.save(pages)
        if (mounted.containsKey(Page.CALENDAR)) calendarScreen.save(pages)
        if (mounted.containsKey(Page.SETTINGS)) pages.putBoolean("gestureGuide", settings.guideOpen)
        outState.putBundle("pages", pages)
        if (store.current == null) outState.putString("benchmark", active?.instrument?.symbol)
        outState.putString("destination", page.name)
        outState.putString("chartOrigin", chartOrigin.name)
        outState.putBoolean("syncPanelOpen", pairing != null)
        outState.putBoolean("linkPanel", linkPanel != null)
        super.onSaveInstanceState(outState)
    }

    override fun onStart() {
        super.onStart()
        foreground = true
        if (application !is MarketClient) {
            connected = networks.activeNetwork != null
            networks.registerDefaultNetworkCallback(connectivity, Handler(Looper.getMainLooper()))
        }
        deviceSync.start(onStatus = {
            pairing?.render()
            if (page == Page.SETTINGS) settings.refresh()
        }) {
            if (page == Page.HOME) home.lists(store.favorites, deviceSync.lists)
            if (page == Page.WATCHLIST) watchlist.showLists(deviceSync.lists, deviceSync.names)
            if (page == Page.SCREENER) screener.show(deviceSync.lists, deviceSync.names)
            if (page == Page.CHART) {
                applyActiveLayoutScope()
                loadChartDrawings()
                screen.refreshStar()
                screen.refreshIntervals()
            }
            if (page == Page.LAYOUTS) layouts.syncChanged(deviceSync.layouts, deviceSync.paired)
            if (page == Page.SETTINGS) settings.refresh()
            if (store.themeMode != appliedThemeMode && pairing == null && linkPanel == null &&
                !isFinishing && !isDestroyed) {
                recreate()
            }
        }
        pc.watch(linkChanged)
        workspace.updater.watch(updateChanged)
        pc.show()
        if (application !is MarketClient) workspace.updater.maybeAutoCheck(connected)
        refresh()
    }

    override fun dispatchTouchEvent(event: android.view.MotionEvent): Boolean {
        if (event.actionMasked == android.view.MotionEvent.ACTION_DOWN && ::nav.isInitialized) {
            chartSlide?.finish()
            nav.dismissOutside(event.rawY)
        }
        return super.dispatchTouchEvent(event)
    }

    override fun onStop() {
        chartSlide?.finish()
        nav.dismiss()
        foreground = false
        mounted[page]?.finishEntrance()
        content.removeCallbacks(refreshPage)
        bound = null
        if (application !is MarketClient) networks.unregisterNetworkCallback(connectivity)
        pausePage()
        if (mounted.containsKey(Page.CHART)) workspace.view.keep(viewed, screen.chart.viewport)
        deviceSync.stop(leaving = !isChangingConfigurations)
        feed.detach()
        pc.unwatch(linkChanged)
        workspace.updater.unwatch(updateChanged)
        if (!isChangingConfigurations) {
            feed.rest()
            pc.hide()
        }
        super.onStop()
    }

    override fun onDestroy() {
        if (mounted.containsKey(Page.OPTIONS)) optionsScreen.close()
        moreSheet?.close()
        moreSheet = null
        pairing?.close()
        linkPanel?.close()
        super.onDestroy()
    }

    /** No direct miniature requests while disconnected. A full chart still opens
     * from the local cache and its normal reconnect path. */
    private fun display(requested: List<Series>, force: Boolean, small: Boolean, deliver: (QuoteState) -> Unit) {
        if (connected || !small) return feed.display(requested, force, small, deliver)
        feed.display(requested.filter { it.instrument.linked }, force, small, deliver)
        for (item in requested) if (item.instrument.direct) {
            deliver(QuoteState(item, status = QuoteState.Status.OFFLINE, problem = Quotes.Failure.NETWORK))
        }
    }

    private fun refresh(force: Boolean = false) {
        if (!foreground) return
        content.removeCallbacks(refreshPage)
        val preview = searchPreview
        if (preview != null) {
            display(preview.series, force, small = true, deliver = preview.render)
            return
        }
        val wanted = active?.takeIf { page == Page.CHART }
        if (wanted != null && (wanted != bound || force)) {
            applyActiveLayoutScope()
            screen.bind(wanted)
            loadChartDrawings()
        }
        if (wanted != null && wanted != viewed) {
            // The chart replaces the view of candles it has drawn, but not one
            // restored for a series whose candles never arrived.
            screen.chart.restore(Viewport())
            viewed = wanted
        }
        bound = wanted
        val requested = when (page) {
            Page.HOME -> home.sources()
            Page.WATCHLIST -> watchlist.sources()
            Page.SCREENER -> screener.sources()
            Page.LAYOUTS -> layouts.sources()
            Page.CHART -> listOfNotNull(wanted)
            Page.OPTIONS -> {
                optionsScreen.active()
                emptyList()
            }
            Page.CALENDAR -> {
                calendarScreen.onVisible(connected)
                emptyList()
            }
            Page.BENCHMARKS -> {
                benchmarksScreen.start()
                emptyList()
            }
            Page.SETTINGS -> emptyList()
        }
        val small = page == Page.HOME || page == Page.WATCHLIST || page == Page.SCREENER ||
            (page == Page.LAYOUTS && workspace.library.current == null)
        display(requested, force, small) { state ->
            if (!foreground || searchPreview != null) return@display
            if (page == Page.HOME) home.data(state)
            if (page == Page.WATCHLIST) watchlist.data(state)
            if (page == Page.SCREENER) screener.data(state)
            if (page == Page.LAYOUTS) layouts.data(state)
            if (page == Page.CHART && active == state.series) {
                if (state.history != null && state.series.instrument == recordAfterLoad) {
                    store.remember(state.series.instrument)
                    recordAfterLoad = null
                }
                screen.render(state)
            }
        }
    }

    internal class SearchDemand(val series: List<Series>, val render: (QuoteState) -> Unit)

    internal fun preview(next: SearchDemand?) {
        if (isDestroyed || isFinishing) return
        if (next != null && searchPreview == null) {
            pausePage()
            bound = null
        }
        searchPreview = next
        if (next == null) {
            if (page == Page.HOME) home.lists(store.favorites, deviceSync.lists)
            if (page == Page.WATCHLIST) watchlist.refresh()
            if (page == Page.SCREENER) screener.show(deviceSync.lists, deviceSync.names)
            if (page == Page.CHART) {
                applyActiveLayoutScope()
                loadChartDrawings()
                screen.refreshStar()
                screen.refreshIntervals()
            }
        }
        refresh()
    }

    private fun pausePage() {
        when (page) {
            Page.HOME -> home.pause()
            Page.WATCHLIST -> watchlist.pause()
            Page.SCREENER -> screener.pause()
            Page.CHART -> screen.pause()
            Page.LAYOUTS -> layouts.pause()
            Page.OPTIONS -> optionsScreen.pause()
            Page.CALENDAR -> calendarScreen.pause()
            Page.BENCHMARKS -> benchmarksScreen.pause()
            Page.SETTINGS -> Unit
        }
    }

    private fun View.finishEntrance() {
        animate().cancel()
        translationX = 0f
        translationY = 0f
    }

    private fun mount(target: Page): View = mounted.getOrPut(target) {
        val root = when (target) {
            Page.HOME -> home.root
            Page.CHART -> screen.root
            Page.WATCHLIST -> watchlist.root
            Page.SCREENER -> screener.root
            Page.LAYOUTS -> layouts.root
            Page.OPTIONS -> optionsScreen.root
            Page.CALENDAR -> calendarScreen.root
            Page.BENCHMARKS -> benchmarksScreen.root
            Page.SETTINGS -> settings.root
        }
        // Each page owns its dock space. Revealing a neighbour must never resize the chart.
        content.addView(root, FrameLayout.LayoutParams(-1, -1).apply {
            if (!useRail && target != Page.CHART) bottomMargin = nav.height
        })
        root
    }

    private fun showPage(destination: Page) {
        chartSlide?.finish()
        selectPage(destination, animate = true)
    }

    private fun selectPage(destination: Page, animate: Boolean) {
        val previous = page
        val leaving = mounted[previous]?.takeIf { previous != destination }
        if (leaving != null) {
            leaving.finishEntrance()
            pausePage()
            // Opening a match suspends the batch. Back resumes only the
            // unanswered listings. Explicitly leaving the scan keeps a partial list.
            if (previous == Page.SCREENER && destination != Page.CHART) screener.stop()
        }
        page = destination
        if (page != Page.CHART) chartOrigin = Page.HOME
        back.isEnabled = page != Page.HOME
        if (page == Page.CHART && active == null) active = home.featured
        val view = mount(page)
        for (i in 0 until content.childCount) {
            val child = content.getChildAt(i)
            child.visibility = if (child == view) View.VISIBLE else View.GONE
        }
        nav.select(page)
        // Direct tab changes use a small entrance. A drag already controls both pages.
        if (animate && leaving != null && foreground && content.isLaidOut && android.animation.ValueAnimator.areAnimatorsEnabled()) {
            val direction = if (destination.ordinal > previous.ordinal) 1 else -1
            val distance = direction * d(6).toFloat()
            if (useRail) view.translationY = distance
            else view.translationX = if (content.layoutDirection == View.LAYOUT_DIRECTION_RTL) -distance else distance
            view.animate().translationX(0f).translationY(0f).setInterpolator(navigationEase).setDuration(165).start()
        }
        when (page) {
            Page.HOME -> home.lists(store.favorites, deviceSync.lists)
            Page.CHART -> screen.refreshStar()
            Page.WATCHLIST -> watchlist.showLists(deviceSync.lists, deviceSync.names)
            Page.SCREENER -> screener.show(deviceSync.lists, deviceSync.names, restore = true)
            Page.LAYOUTS -> {
                layouts.syncChanged(deviceSync.layouts, deviceSync.paired)
                layouts.ensureRendered()
            }
            Page.OPTIONS -> optionsScreen.seedFromChart(active?.instrument)
            Page.CALENDAR, Page.BENCHMARKS -> Unit
            Page.SETTINGS -> settings.refresh()
        }
        if (!foreground) return
        if (page == Page.CHART) {
            refresh()
        } else {
            // A rapid trip through Home to Settings should not start and tear down
            // subscriptions for a page that never reached the display. Disconnect
            // its listener now and resolve demand once before the next draw.
            bound = null
            feed.detach()
            content.removeCallbacks(refreshPage)
            content.postOnAnimation(refreshPage)
        }
    }

    private fun applyActiveLayoutScope() {
        val ref = activeLayout
        if (ref == null || !deviceSync.paired) {
            if (!deviceSync.paired && ref != null) {
                activeLayout = null
                store.activeLayout = null
            }
            screen.activeLayoutId = null
            screen.applyLayoutSlot(null)
            return
        }
        val layout = deviceSync.layouts.find { it.id == "layout.${ref.layoutId}" }
        if (layout == null) {
            if (deviceSync.layouts.isNotEmpty() || deviceSync.lastSync > 0L) {
                activeLayout = null
                store.activeLayout = null
                screen.activeLayoutId = null
                screen.applyLayoutSlot(null)
            } else {
                screen.activeLayoutId = ref.layoutId
            }
            return
        }
        screen.activeLayoutId = ref.layoutId
        val series = active
        val slot = layout.slots.firstOrNull { ref.chartId != null && it.chartId == ref.chartId }
            ?: series?.let { s -> layout.slots.firstOrNull { it.instrument == s.instrument } }
        screen.applyLayoutSlot(slot?.takeIf { series == null || it.instrument == series.instrument })
    }

    private fun loadChartDrawings() {
        if (page != Page.CHART) return
        val series = active ?: return
        val scope = activeLayout
        val version = deviceSync.artworkVersion
        val key = Triple(series.instrument.key, scope, version)
        if (screen.isAwaitingDrawingsLoad) artworkGate.invalidate()
        if (!artworkGate.tryBegin(key)) return
        deviceSync.loadDrawings(series.instrument.key, scope?.layoutId, scope?.chartId) { loaded ->
            val stillOnChart = page == Page.CHART && active?.instrument?.key == loaded.market &&
                activeLayout?.layoutId == loaded.layout && activeLayout?.chartId == loaded.chart
            val currentVersion = deviceSync.artworkVersion == version
            artworkGate.finish(key, accepted = stillOnChart && currentVersion)
            if (stillOnChart) {
                if (currentVersion) {
                    screen.setDrawings(loaded)
                } else {
                    loadChartDrawings()
                }
            }
        }
    }

    private fun openSeries(next: Series, layoutRef: LayoutChartRef? = null) {
        // Replacing the symbol or interval within Chart keeps the original route.
        if (page != Page.CHART) chartOrigin = when (page) {
            Page.LAYOUTS, Page.WATCHLIST, Page.SCREENER, Page.OPTIONS, Page.BENCHMARKS -> page
            else -> Page.HOME
        }
        store.current = next
        activeLayout = layoutRef
        store.activeLayout = layoutRef
        recordAfterLoad = next.instrument.takeIf { it.charted }
        val wasEmpty = active == null
        active = next
        if (page != Page.CHART || wasEmpty) showPage(Page.CHART) else refresh()
    }

    private fun openInstrument(instrument: Instrument) {
        val interval = active?.interval ?: if (instrument.feed == Instrument.BINANCE) Interval.FIFTEEN else Interval.DAY
        openSeries(Series(instrument, interval.nearest(instrument), active?.hours ?: Hours.REGULAR))
    }

    private fun searchPc() = showSearch(store, pc, startFeed = Instrument.IBKR, addPc = ::showLink, picked = ::openInstrument)

    private fun search() {
        val item = active?.instrument?.takeIf { page == Page.CHART }
        val suggested = item?.ticker?.takeIf { !item.charted }.orEmpty()
        showSearch(store, pc, initial = suggested, startFeed = if (item?.linked == true) Instrument.IBKR else null,
            addPc = ::showLink, picked = ::openInstrument)
    }

    private fun setup(): View = setupChoices(
        publicFeed = { feed ->
            store.preferred = feed
            showSearch(store, pc, startFeed = feed, addPc = ::showLink, picked = ::openInstrument)
        },
        computer = { if (pc.view.paired) searchPc() else showLink() },
        sync = { showPairing() }
    )

    private var moreSheet: BottomSheet? = null
    private var linkPanel: LinkPanel? = null

    private fun showMoreSheet() {
        if (moreSheet != null || isFinishing || isDestroyed) return
        val sheet = BottomSheet(this, getString(R.string.nav_more), fitContent = true)
        val group = box(true).apply { background = plate(palette.panel, 17) }
        fun item(iconRes: Int, title: String, detail: String?, target: Page, click: () -> Unit) {
            if (group.isNotEmpty()) group.append(box(true).apply {
                setPaddingRelative(d(50), 0, d(14), 0)
                line()
            })
            val selected = page == target
            group.append(box().apply {
                minimumHeight = d(58)
                setPaddingRelative(d(14), d(10), d(10), d(10))
                addView(ImageView(this@MainActivity).apply {
                    setImageResource(iconRes)
                    setColorFilter(palette.text)
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                }, LinearLayout.LayoutParams(d(22), d(22)))
                append(box(true).apply {
                    pad(12)
                    append(label(title, 16, strong = true))
                    if (!detail.isNullOrEmpty()) append(label(detail, 13, palette.muted).apply {
                        setPadding(0, d(2), 0, 0)
                        single()
                    })
                }, 1f)
                addView(ImageView(this@MainActivity).apply {
                    setImageResource(if (selected) R.drawable.lc_check else R.drawable.lc_forward)
                    setColorFilter(if (selected) palette.text else palette.muted)
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                }, LinearLayout.LayoutParams(d(20), d(20)))
                action(if (detail.isNullOrEmpty()) title else getString(R.string.format_details, title, detail)) {
                    sheet.close()
                    if (!selected) click()
                }
            })
        }
        val screenerDetail = getString(R.string.screener_tab_stocks) + " · " + getString(R.string.bench_commodities)
        item(R.drawable.lc_nav_options, getString(R.string.options_chain), getString(R.string.options_builder_title), Page.OPTIONS) {
            showPage(Page.OPTIONS)
        }
        item(R.drawable.lc_nav_calendar, getString(R.string.calendar_title), getString(R.string.calendar_bls_badge), Page.CALENDAR) {
            showPage(Page.CALENDAR)
        }
        item(R.drawable.lc_trend, getString(R.string.bench_home_title), getString(R.string.bench_home_subtitle), Page.BENCHMARKS) {
            showPage(Page.BENCHMARKS)
        }
        item(R.drawable.lc_screener, getString(R.string.screener_title), screenerDetail, Page.SCREENER) {
            if (page != Page.SCREENER) workspace.scans.origin = page
            showPage(Page.SCREENER)
        }
        item(R.drawable.lc_settings, getString(R.string.settings), null, Page.SETTINGS) {
            showPage(Page.SETTINGS)
        }
        sheet.body.append(box(true).apply {
            setPadding(d(14), d(6), d(14), d(18))
            append(group)
        })
        sheet.onClose { moreSheet = null }
        moreSheet = sheet
        sheet.show()
    }
    private val linkChanged: () -> Unit = {
        if (page == Page.SETTINGS) settings.refresh()
        if (page == Page.WATCHLIST) watchlist.refresh()
        if (page == Page.SCREENER) screener.linkUpdated()
    }
    private val updateChanged: () -> Unit = {
        if (page == Page.SETTINGS) settings.refresh()
    }

    private var cameraAsked: ((Boolean) -> Unit)? = null
    private val camera = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        cameraAsked?.invoke(it)
        cameraAsked = null
    }

    private fun askCamera(answer: (Boolean) -> Unit) {
        if (checkSelfPermission(android.Manifest.permission.CAMERA) == android.content.pm.PackageManager.PERMISSION_GRANTED) {
            return answer(true)
        }
        cameraAsked = answer
        camera.launch(android.Manifest.permission.CAMERA)
    }

    private fun showLink() {
        if (linkPanel != null) return
        linkPanel = LinkPanel(this, pc, ::askCamera) { linkPanel = null }
        linkPanel?.show()
    }

    private fun syncStatus() = getString(when {
        deviceSync.busy -> R.string.sync_progress
        deviceSync.paired && deviceSync.paused -> R.string.sync_paused
        deviceSync.issue != null -> R.string.sync_problem
        !deviceSync.paired -> R.string.sync_detail
        deviceSync.lastSync == 0L -> R.string.sync_wait
        else -> R.string.sync_ready
    })

    private fun showPairing() {
        if (pairing != null) return
        pairing = DevicePanel(this, deviceSync, ::showLink) { pairing = null }
        pairing?.show()
    }

    private companion object {
        val sharedMarketClient by lazy {
            OkHttpClient.Builder()
                .connectTimeout(9, TimeUnit.SECONDS)
                .readTimeout(12, TimeUnit.SECONDS)
                .callTimeout(21, TimeUnit.SECONDS)
                .pingInterval(20, TimeUnit.SECONDS)
                .followSslRedirects(false)
                .followRedirects(false)
                .build()
        }
    }
}


/** Instrumented applications can supply a fully offline transport before the first view starts. */
internal interface MarketClient {
    val http: OkHttpClient
}
