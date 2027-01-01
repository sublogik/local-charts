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
import com.sublogik.localcharts.benchmarks.BenchmarkSession
import com.sublogik.localcharts.benchmarks.BenchmarksScreen
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.ProviderLimits
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.sync.NamedList
import java.util.Locale

internal enum class ScreenerUniverse { STOCKS, COMMODITIES }

/** Retained across rotation and chart visits. No Views or callbacks live here. */
internal class ScanSession {
    var origin = Page.HOME
    var universe = ScreenerUniverse.STOCKS
    val scan = WatchScan()
    var target: ScanTarget = ScanTarget.Watchlist(null)
        private set
    val listId: String? get() = (target as? ScanTarget.Watchlist)?.id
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

    fun choose(id: String?) = chooseTarget(ScanTarget.Watchlist(id))

    fun chooseTarget(next: ScanTarget) {
        if (next == target) return
        target = next
        reset()
    }
}

internal class ScreenerView(
    private val host: Activity, private val session: ScanSession, private val store: MobileState,
    private val open: (Instrument) -> Unit, private val back: () -> Unit,
    private val request: (Boolean) -> Unit,
    private val pc: PcCharts? = null, private val online: () -> Boolean = { true },
    private val openLink: () -> Unit = {},
    private val benchmarks: BenchmarkSession? = null
) {
    private val scan = session.scan
    private var lists = emptyList<NamedList>()
    private var names = emptyMap<String, String>()
    private val selected get() = lists.firstOrNull { it.id == session.listId }
    private val favorites = host.getString(R.string.sync_favorites)
    private val numbers = ScanFilterText(host.resources.configuration.locales[0] ?: Locale.getDefault())
    private var appearance = store.watchAppearance.copy(last = true, change = true)
    private var matches = emptyList<QuoteState>()
    private val adapter = Results()

    private fun availability() = FeedAvailability(
        networkAvailable = online(),
        yahooBlockedMs = ProviderLimits.shared.remaining(Instrument.YAHOO),
        binanceBlockedMs = ProviderLimits.shared.remaining(Instrument.BINANCE),
        link = pc?.view ?: com.sublogik.localcharts.link.LinkView(
            phase = com.sublogik.localcharts.link.Phase.UNPAIRED, paired = false
        )
    )

    private fun ibkrPool(): List<Instrument> = buildList {
        addAll(store.favorites.filter { it.linked })
        for (entry in lists) addAll(entry.symbols.filter { it.linked })
        addAll(store.recent.filter { it.linked })
        for (found in pc?.names?.all().orEmpty()) {
            if (Instrument.valid(Instrument.IBKR, found.symbol)) add(Instrument(Instrument.IBKR, found.symbol))
        }
    }

    private fun resolved(avail: FeedAvailability = availability()): ResolvedUniverse =
        ScanCatalog.resolve(session.target, store.favorites, lists, ibkrPool(), avail)

    private fun targetLabel(target: ScanTarget): String = when (target) {
        is ScanTarget.Watchlist -> lists.firstOrNull { it.id == target.id }?.title ?: favorites
        is ScanTarget.Preset -> when (target.kind) {
            PresetKind.YAHOO_US_LARGE -> host.getString(R.string.screener_preset_us_large)
            PresetKind.YAHOO_US_SECTORS -> host.getString(R.string.screener_preset_us_sectors)
            PresetKind.BINANCE_USDT -> host.getString(R.string.screener_preset_binance_usdt)
            PresetKind.IBKR_DESKTOP -> host.getString(R.string.screener_preset_ibkr_desktop)
        }
    }

    private fun refusalMessage(reason: UnsuitableReason): String = host.getString(when (reason) {
        UnsuitableReason.NO_NETWORK -> R.string.screener_refused_offline
        UnsuitableReason.FEED_RATE_LIMITED -> R.string.screener_refused_rate
        UnsuitableReason.DESKTOP_NOT_PAIRED -> R.string.screener_refused_no_pc
        UnsuitableReason.DESKTOP_OFFLINE -> R.string.screener_refused_pc_offline
        UnsuitableReason.GATEWAY_CLOSED -> R.string.screener_refused_gateway_closed
        UnsuitableReason.GATEWAY_SIGNED_OUT -> R.string.screener_refused_gateway_signed_out
        UnsuitableReason.NO_SYMBOLS -> if (session.target == ScanTarget.Preset(PresetKind.IBKR_DESKTOP)) {
            R.string.screener_refused_no_ibkr
        } else {
            R.string.screener_empty
        }
    })

    private val run = host.button("") {
        if (scan.running) {
            stop()
            render()
            request(false)
        } else {
            val universe = resolved()
            if (universe.eligibility !is ScanEligibility.Ready) {
                render()
                return@button
            }
            pause()
            session.reset()
            val entries = universe.runnableSymbols.toList()
            session.scanned = entries
            scan.run(entries, session.filters)
            render(restore = true)
            request(true)
        }
    }.fit(11, 15).apply { maxWidth = host.resources.displayMetrics.widthPixels / 3 }
    private val picker = control(R.drawable.lc_down, ::pickUniverse)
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
    private val coverage = host.label(size = 13, color = host.palette.muted).apply {
        setLineSpacing(2f * host.dp, 1f)
        pad(16, 6)
    }
    private val refusal = host.label(size = 13, color = host.palette.amber, strong = true).apply {
        setLineSpacing(2f * host.dp, 1f)
        pad(16, 6)
    }
    private val openPcAction = host.button(host.getString(R.string.screener_open_pc_link)) { openLink() }.apply {
        pad(16, 4)
    }
    private val progress = host.label(size = 13, color = host.palette.muted).apply { pad(16, 6) }
    private val info = host.label(size = 13, color = host.palette.muted).apply {
        setLineSpacing(2f * host.dp, 1f)
        pad(16, 6)
    }
    private val hint = host.label(size = 15).apply { pad(16, 14) }
    private val footerDisclosure = host.label(size = 12, color = host.palette.muted).apply {
        setLineSpacing(3f * host.dp, 1f)
        pad(16, 12)
    }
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
            append(coverage)
            append(refusal)
            append(openPcAction)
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
    private val commoditiesScreen: BenchmarksScreen? = benchmarks?.let {
        BenchmarksScreen(host, it, it.screenerCommoditiesUi, commoditiesOnly = true, onBack = null, onOpenChart = open)
    }
    private val universeBar = host.box().apply { pad(12, 4) }
    private val stocksBody = host.box(true).apply {
        append(host.box().apply {
            append(picker, 1.1f)
            append(filters, 1f)
        })
        line()
        append(progress)
        append(list, 1f)
        line()
        append(footerDisclosure)
    }
    val root = host.box(true).apply {
        append(host.box().apply {
            append(host.icon(R.drawable.lc_back, host.getString(R.string.back), back))
            append(host.label(host.getString(R.string.screener_title), 21, strong = true).fit(14, 21), 1f)
            append(run)
        })
        if (commoditiesScreen != null) {
            append(universeBar)
            line()
        }
        append(stocksBody, 1f)
        if (commoditiesScreen != null) {
            append(commoditiesScreen.root.apply { isVisible = false }, 1f)
        }
    }

    private fun renderUniverseTabs() {
        val comm = commoditiesScreen ?: return
        universeBar.removeAllViews()
        val strip = host.box().apply {
            background = host.plate(host.palette.panel, 8, host.palette.line)
            pad(2, 2)
        }
        fun tab(target: ScreenerUniverse, titleRes: Int) {
            val active = session.universe == target
            val cell = host.label(
                host.getString(titleRes), 13,
                if (active) host.palette.inverseText else host.palette.muted, active
            ).apply {
                gravity = Gravity.CENTER
                pad(14, 6)
                minimumHeight = host.d(32)
                background = if (active) host.surface(host.palette.text, 6) else null
                setOnClickListener {
                    if (session.universe == target) return@setOnClickListener
                    if (session.universe == ScreenerUniverse.COMMODITIES) comm.pause()
                    else pause()
                    session.universe = target
                    applyUniverseVisibility()
                    if (target == ScreenerUniverse.COMMODITIES) {
                        request(false)
                    } else {
                        render(restore = true)
                        request(false)
                    }
                }
            }
            strip.addView(cell, android.widget.LinearLayout.LayoutParams(-2, -2))
        }
        tab(ScreenerUniverse.STOCKS, R.string.screener_tab_stocks)
        tab(ScreenerUniverse.COMMODITIES, R.string.bench_commodities)
        universeBar.addView(strip)
    }

    private fun applyUniverseVisibility() {
        val isCommodities = commoditiesScreen != null && session.universe == ScreenerUniverse.COMMODITIES
        run.isVisible = !isCommodities
        stocksBody.isVisible = !isCommodities
        commoditiesScreen?.root?.isVisible = isCommodities
        renderUniverseTabs()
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

    private fun pickUniverse() {
        val avail = availability()
        val sheet = BottomSheet(host, host.getString(R.string.screener_title), .86f, fitContent = true)
        sheet.body.append(host.section(host.getString(R.string.screener_watchlists)))
        fun watchlistOption(id: String?, label: String) {
            val target = ScanTarget.Watchlist(id)
            sheet.body.append(host.choiceRow(label, target == session.target) {
                sheet.close()
                if (session.target != target) {
                    session.chooseTarget(target)
                    changed()
                }
            })
        }
        watchlistOption(null, favorites)
        for (entry in lists) watchlistOption(entry.id, entry.title)

        sheet.body.line()
        sheet.body.append(host.section(host.getString(R.string.screener_presets)))
        val pool = ibkrPool()
        for (kind in PresetKind.entries) {
            val target = ScanTarget.Preset(kind)
            val universe = ScanCatalog.resolve(target, store.favorites, lists, pool, avail)
            val baseDetail = when (kind) {
                PresetKind.YAHOO_US_LARGE -> host.getString(R.string.screener_preset_us_large_detail)
                PresetKind.YAHOO_US_SECTORS -> host.getString(R.string.screener_preset_us_sectors_detail)
                PresetKind.BINANCE_USDT -> host.getString(R.string.screener_preset_binance_usdt_detail)
                PresetKind.IBKR_DESKTOP -> host.getString(R.string.screener_preset_ibkr_detail, ScanCatalog.MAX_IBKR_SCAN)
            }
            val detail = when (val elig = universe.eligibility) {
                ScanEligibility.Ready -> baseDetail
                is ScanEligibility.Refused -> host.getString(R.string.screener_preset_unavailable, refusalMessage(elig.reason))
            }
            sheet.body.append(host.choiceRow(targetLabel(target), target == session.target, detail) {
                sheet.close()
                if (session.target != target) {
                    session.chooseTarget(target)
                    changed()
                }
            })
        }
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
        applyUniverseVisibility()
        if (commoditiesScreen != null && session.universe == ScreenerUniverse.COMMODITIES) {
            return
        }
        val old = scan.batchId
        if (session.target is ScanTarget.Watchlist && session.listId != null && selected == null) {
            session.choose(null)
        }
        val universe = resolved()
        if (session.scanned?.let { it != universe.symbols } == true) session.reset()
        if (old != scan.batchId) changed() else render(restore)
    }

    fun linkUpdated() {
        render()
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
        val avail = availability()
        val universe = resolved(avail)
        val disclosure = ScanCatalog.disclosure(universe, scan, avail)
        val started = session.scanned != null
        val partial = !scan.running && scan.checked < scan.total
        matches = scan.results(session.sort, session.descending)
        val eligible = universe.eligibility is ScanEligibility.Ready
        run.setText(if (scan.running) R.string.screener_stop else R.string.screener_run)
        run.isEnabled = scan.running || eligible
        run.setTextColor(if (run.isEnabled) host.palette.text else host.palette.muted)
        picker.text = targetLabel(session.target)
        filters.text = host.getString(R.string.screener_filters, session.filters.count)
        bounds.text = criteria()
        bounds.isVisible = bounds.text.isNotEmpty()
        progress.isVisible = started
        progress.text = host.getString(R.string.screener_progress, matches.size, scan.checked, scan.total)

        val name = targetLabel(session.target)
        coverage.text = when {
            universe.truncatedCount > 0 ->
                host.getString(R.string.screener_coverage_capped, name, universe.symbols.size, universe.totalAvailable)
            session.target is ScanTarget.Preset && session.target != ScanTarget.Preset(PresetKind.IBKR_DESKTOP) ->
                host.getString(R.string.screener_coverage_sample, name, universe.symbols.size)
            else ->
                host.getString(R.string.screener_coverage_watchlist, name, universe.symbols.size)
        }

        val refused = universe.eligibility as? ScanEligibility.Refused
        val needsPcButton = refused?.reason in setOf(
            UnsuitableReason.DESKTOP_NOT_PAIRED,
            UnsuitableReason.DESKTOP_OFFLINE,
            UnsuitableReason.GATEWAY_CLOSED,
            UnsuitableReason.GATEWAY_SIGNED_OUT
        )
        refusal.isVisible = refused != null && refused.reason != UnsuitableReason.NO_SYMBOLS
        if (refusal.isVisible) refusal.text = refusalMessage(refused!!.reason)
        openPcAction.isVisible = needsPcButton

        info.text = listOfNotNull(
            if (partial) host.getString(R.string.screener_partial) else null,
            if (scan.skipped > 0) host.getString(R.string.screener_skipped, scan.skipped) else null,
            if (universe.requiresDesktopForIbkr && !disclosure.desktopReady && eligible)
                host.getString(R.string.screener_ibkr_skipped_note, universe.ibkrCount) else null
        ).joinToString("\n")
        info.isVisible = info.text.isNotEmpty()

        val delayLine = when (disclosure.delayKind) {
            DelayKind.REAL_TIME -> host.getString(R.string.screener_delay_realtime)
            DelayKind.END_OF_DAY -> host.getString(R.string.screener_delay_eod)
            DelayKind.MIXED -> host.getString(R.string.screener_delay_mixed)
            DelayKind.DELAYED -> if (disclosure.maxDelayMinutes > 0) {
                host.getString(R.string.screener_delay_delayed_min, disclosure.maxDelayMinutes)
            } else {
                host.getString(R.string.screener_delay_delayed)
            }
        }
        footerDisclosure.text = listOfNotNull(
            delayLine,
            host.getString(R.string.screener_currency_note),
            if (universe.requiresDesktopForIbkr) host.getString(R.string.screener_ibkr_desktop_note) else null
        ).joinToString("\n")

        val message = when {
            refused?.reason == UnsuitableReason.NO_SYMBOLS ->
                if (session.target == ScanTarget.Preset(PresetKind.IBKR_DESKTOP)) R.string.screener_refused_no_ibkr
                else R.string.screener_empty
            refused != null -> null
            !started -> R.string.screener_start_universe
            !scan.running && !partial && matches.isEmpty() && scan.skipped < scan.total -> R.string.screener_none
            else -> null
        }
        hint.isVisible = message != null
        if (message != null) hint.setText(message)
        headings.isVisible = started && (scan.running || matches.isNotEmpty())
        for (key in ScanSort.entries) {
            val heading = headings.getChildAt(key.ordinal) as TextView
            val colName = host.getString(columns[key.ordinal])
            val order = if (session.descending) R.string.screener_descending else R.string.screener_ascending
            heading.isSelected = session.sort == key
            heading.setTextColor(if (heading.isSelected) host.palette.text else host.palette.muted)
            heading.text = if (!heading.isSelected) colName else colName + if (session.descending) " ↓" else " ↑"
            heading.contentDescription = if (!heading.isSelected) colName else host.getString(order, colName)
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
        if (commoditiesScreen != null && session.universe == ScreenerUniverse.COMMODITIES) {
            commoditiesScreen.start()
            return emptyList()
        }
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
        commoditiesScreen?.pause()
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
            val displayName = (selected?.names ?: names)[item.key]
                ?: if (item.linked) pc?.names?.get(item.symbol)?.name else null
            return (convertView as? MarketRow ?: MarketRow(host)).apply {
                bind(item, displayName, quote, appearance = appearance, snapshot = true)
            }
        }
    }
}
