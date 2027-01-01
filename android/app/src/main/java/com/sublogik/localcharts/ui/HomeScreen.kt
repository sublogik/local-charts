package com.sublogik.localcharts.ui

import android.app.Activity
import android.graphics.Rect
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import androidx.core.graphics.ColorUtils
import androidx.core.view.isNotEmpty
import androidx.core.view.isVisible
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.MarketDay
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.sync.NamedList
import kotlin.math.abs

private fun yahoo(symbol: String) = Instrument(Instrument.YAHOO, symbol)
private val benchmarks = linkedMapOf(
    yahoo("^GSPC") to "S&P 500", yahoo("^IXIC") to "Nasdaq Composite", yahoo("^RUT") to "Russell 2000"
)
private val sectors = linkedMapOf(
    "XLK" to R.string.technology, "XLF" to R.string.financials, "XLE" to R.string.energy,
    "XLV" to R.string.health, "XLP" to R.string.staples, "XLI" to R.string.industrials, "XLU" to R.string.utilities,
    "XLB" to R.string.materials, "XLRE" to R.string.real_estate, "XLY" to R.string.discretionary,
    "XLC" to R.string.communications
).mapKeys { yahoo(it.key) }
private val stocks = listOf("AAPL", "AMD", "AMZN", "GOOGL", "META", "MSFT", "NVDA", "TSLA").map(::yahoo)
internal val homeSymbols get() = benchmarks.keys + sectors.keys + stocks
internal fun benchmark(symbol: String?) = benchmarks.keys.firstOrNull { it.symbol == symbol }

/** Each section asks for its own visible listings. No market-wide rank or breadth is inferred. */
internal class HomeScreen(
    private val host: Activity, private val open: (Series) -> Unit, private val settings: () -> Unit,
    private val watchlist: (String?) -> Unit, private val setup: () -> View, private val refresh: (Boolean) -> Unit
) {
    private val content = host.box(true)
    var screenList: () -> Unit = {}
    var openOptions: () -> Unit = {}
    var openCalendar: () -> Unit = {}
    var openBenchmarks: () -> Unit = {}
    val root = host.scroll(content).apply { id = R.id.home_scroll; isVerticalScrollBarEnabled = false }
    private val card = host.box(true)
    private val chart = Overview(host)
    private val index = host.label(size = 17, strong = true)
    private val status = host.label(size = 12, color = host.palette.muted)
    private val small = host.box()
    private val sectorBox = host.box(true)
    private val map = host.box(true)
    private val breadth = host.box(true)
    private val listBox = host.box(true)
    private val leaders = host.box(true)
    private val rows = host.box(true)
    private val prices = mutableMapOf<Instrument, QuoteState>()
    private val funds = linkedMapOf<Instrument, (MarketDay?) -> Unit>()
    private val others = mutableMapOf<Instrument, (QuoteState?) -> Unit>()
    private val format by lazy { QuoteText() }
    private val durationFormat by lazy {
        android.icu.text.MeasureFormat.getInstance(host.resources.configuration.locales[0],
            android.icu.text.MeasureFormat.FormatWidth.SHORT)
    }
    private val sessionMark = host.surface(host.palette.muted, 5).apply {
        setBounds(0, 0, host.d(7), host.d(7))
    }
    private val marketDetail = host.label(size = 12, color = host.palette.muted)
    private val names = host.box()
    private val bar = host.box()
    private val leaderDetail = host.label(host.getString(R.string.loading), 13, host.palette.muted)
    private val retry = host.icon(R.drawable.lc_refresh, host.getString(R.string.market_retry)) { refresh(true) }
    private val leaderRows = mutableListOf<MarketRow>()
    private var listsKey: Pair<List<Instrument>, List<NamedList>>? = null
    private val setupHeading = heading(host.getString(R.string.setup)).apply { pad(18) }
    private var setupReady = false
    private var expanded = false
    private var focus = benchmarks.keys.first()
    val featured get() = focus.intraday()
    private val bounds = Rect()
    private var visible = emptyList<Series>()
    private var active = false
    private val check = Runnable { if (active && visible != requested()) refresh(false) }
    private var mapChanged = false
    private var moversChanged = false
    private val redraw = Runnable {
        if (mapChanged) updateMap()
        if (moversChanged) updateLeaders()
    }
    private val clock: Runnable = Runnable { updateStatus() }

    init {
        with(host) {
            content.append(box().apply {
                setPaddingRelative(d(18), 0, d(6), 0)
                addView(ImageView(host).apply {
                    setImageResource(R.drawable.lc_brand)
                    if (!palette.dark) setColorFilter(palette.text)
                }, LinearLayout.LayoutParams(d(26), d(26)))
                append(pageTitle(getString(R.string.app_name)).apply {
                    textSize = 22f
                    setPaddingRelative(d(9), 0, 0, 0)
                }, 1f)
                append(icon(R.drawable.lc_refresh, getString(R.string.market_retry)) { refresh(true) })
                append(icon(R.drawable.lc_settings, getString(R.string.settings), settings))
            })
            card.background = plate(palette.panel, 17)
            card.append(box().apply {
                pad(14, 1)
                append(box().apply { append(index.apply {
                    action(getString(R.string.choose_index)) { chooseIndex() }
                    setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.lc_down, 0)
                    compoundDrawableTintList = android.content.res.ColorStateList.valueOf(palette.text)
                    compoundDrawablePadding = d(3)
                }) }, 1f)
                append(status.apply {
                    gravity = Gravity.END
                    setCompoundDrawablesRelative(sessionMark, null, null, null)
                    compoundDrawablePadding = d(5)
                    maxWidth = d((resources.configuration.screenWidthDp * .41).toInt())
                })
            })
            chart.action { open(featured) }
            chart.pad(14)
            card.append(chart)
            card.line()
            card.append(small)
            content.append(lift(card).apply { setPadding(d(4), 0, d(4), 0) })
            showIndex()
            content.append(buildQuickTools())
            sectorBox.append(box().apply {
                pad(18)
                append(heading(getString(R.string.sector_map)), 1f)
                append(button(getString(R.string.all_sectors)) {
                    expanded = !expanded
                    rebuildMap()
                    refresh(false)
                }.apply { id = R.id.sector_toggle; pad(4) })
            })
            sectorBox.append(map.apply { pad(14) })
            breadth.append(marketDetail)
            for ((color, align) in listOf(palette.positive to Gravity.START, palette.muted to Gravity.CENTER,
                palette.negative to Gravity.END)) {
                names.append(label(size = 12, color = color, strong = true).apply { gravity = align; pad(0, 6) }, 1f)
                bar.addView(View(host).apply { background = surface(color, 2) },
                    LinearLayout.LayoutParams(0, d(6)).apply { marginEnd = 1 })
            }
            breadth.append(names)
            breadth.append(bar)
            sectorBox.append(breadth.apply { pad(18, 10) })
            content.append(sectorBox)
            rebuildMap()
            content.append(listBox)
            leaders.append(box().apply {
                pad(18)
                append(heading(getString(R.string.movers)).fit(13, 18), 1f)
                append(label(getString(R.string.screener_title), 14, strong = true).apply {
                    action { screenList() }
                    setCompoundDrawablesRelativeWithIntrinsicBounds(R.drawable.lc_screener, 0, 0, 0)
                    compoundDrawableTintList = android.content.res.ColorStateList.valueOf(palette.text)
                    compoundDrawablePadding = d(6)
                    maxWidth = resources.displayMetrics.widthPixels / 2
                    fit(11, 14)
                })
            })
            leaders.append(box(true).apply {
                pad(14)
                append(box(true).apply {
                    background = plate(palette.panel, 17)
                    append(box().apply {
                        setPaddingRelative(d(14), 0, d(4), 0)
                        append(box(true).apply {
                            setPaddingRelative(0, d(12), d(4), d(12))
                            append(label(getString(R.string.stock_sample), 15, strong = true))
                            append(leaderDetail.apply { setPadding(0, d(4), 0, 0) })
                        }, 1f)
                        append(retry.apply { isVisible = false })
                        append(icon(R.drawable.lc_info, getString(R.string.stock_sample)) { showStocks() })
                    })
                    append(rows)
                })
            })
            content.append(leaders)
            content.append(setupHeading)
            content.setPadding(0, 0, 0, d(16))
            root.setOnScrollChangeListener { _, _, _, _, _ -> schedule() }
            content.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> schedule() }
        }
    }

    private fun buildQuickTools(): View = with(host) {
        val availWidth = resources.configuration.screenWidthDp - screenClass.rail
        val columns = if (availWidth >= 600 && resources.configuration.fontScale <= 1.25f) 4 else 2
        val entries = listOf(
            Triple(R.drawable.lc_screener, R.string.screener_title) { screenList() },
            Triple(R.drawable.lc_nav_options, R.string.options_chain) { openOptions() },
            Triple(R.drawable.lc_nav_calendar, R.string.calendar_title) { openCalendar() },
            Triple(R.drawable.lc_trend, R.string.bench_title) { openBenchmarks() }
        )
        box(true).apply {
            setPadding(d(14), d(2), d(14), d(6))
            for ((r, rowEntries) in entries.chunked(columns).withIndex()) {
                val row = box().apply { if (r > 0) setPadding(0, d(8), 0, 0) }
                for ((c, entry) in rowEntries.withIndex()) {
                    val (iconRes, titleRes, click) = entry
                    val title = getString(titleRes)
                    val tile = box().apply {
                        minimumHeight = d(54)
                        setPaddingRelative(d(12), d(10), d(10), d(10))
                        addView(ImageView(host).apply {
                            setImageResource(iconRes)
                            setColorFilter(palette.text)
                            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                        }, LinearLayout.LayoutParams(d(20), d(20)))
                        append(label(title, 14, strong = true).apply {
                            setPaddingRelative(d(10), 0, 0, 0)
                            maxLines = 2
                            ellipsize = android.text.TextUtils.TruncateAt.END
                            setAutoSizeTextTypeUniformWithConfiguration(
                                11, 14, 1, android.util.TypedValue.COMPLEX_UNIT_SP
                            )
                        }, 1f)
                        action(title) { click() }
                        background = android.graphics.drawable.RippleDrawable(
                            android.content.res.ColorStateList.valueOf(palette.ripple),
                            plate(palette.panel, 15),
                            surface(-1, 15)
                        )
                    }
                    row.addView(tile, LinearLayout.LayoutParams(0, -1, 1f).apply {
                        if (c > 0) marginStart = d(8)
                    })
                }
                append(row)
            }
        }
    }

    private fun heading(text: String) = host.label(text, 19).apply {
        typeface = context.inter(strong = true)
        letterSpacing = -.025f
        minimumHeight = host.d(48)
        androidx.core.view.ViewCompat.setAccessibilityHeading(this, true)
    }

    private fun schedule() {
        // The setup forms are several screens down. Build them as the heading
        // approaches the viewport, or immediately when restoring a scroll.
        if (!setupReady && setupHeading.top > 0 && setupHeading.top <= root.scrollY + root.height * 2) {
            // A child added from the content layout callback can stay unmeasured
            // until another quote arrives. Offline there may be no such update.
            content.post { addSetup() }
        }
        root.removeCallbacks(check)
        if (active) root.postDelayed(check, 100)
    }

    private fun addSetup() {
        if (setupReady) return
        setupReady = true
        content.append(setup())
    }

    fun lists(favorites: List<Instrument>, other: List<NamedList>) = with(host) {
        val key = favorites to other
        if (listsKey == key) return@with
        listsKey = key
        listBox.removeAllViews()
        listBox.append(heading(getString(R.string.my_lists)).apply { pad(18) })
        val group = box(true).apply { background = plate(palette.panel, 17) }
        listBox.append(box(true).apply { pad(14); append(group) })
        fun entry(name: String, items: List<Instrument>, listId: String?) {
            val preview = items.take(4).joinToString(" · ") { it.ticker }
            val detail = if (listId == null && items.isEmpty()) getString(R.string.empty_watchlist) else preview
            if (group.isNotEmpty()) group.append(box(true).apply {
                setPaddingRelative(d(50), 0, d(14), 0)
                line()
            })
            group.append(box().apply {
                minimumHeight = d(60)
                setPaddingRelative(d(14), d(12), d(10), d(12))
                append(ImageView(host).apply {
                    setImageResource(when {
                        listId != null -> R.drawable.lc_list
                        items.isEmpty() -> R.drawable.lc_star
                        else -> R.drawable.lc_star_on
                    })
                    setColorFilter(palette.text)
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                })
                append(box(true).apply {
                    pad(12)
                    append(label(name, 16, strong = true))
                    if (detail.isNotEmpty()) append(label(detail, 13, palette.muted).apply {
                        setPadding(0, d(4), 0, 0)
                        if (items.isNotEmpty()) single()
                    })
                }, 1f)
                if (items.isNotEmpty()) append(label(String.format(resources.configuration.locales[0],
                    "%d", items.size), 14, palette.muted, true).apply { pad(4) })
                append(ImageView(host).apply {
                    setImageResource(R.drawable.lc_forward)
                    setColorFilter(palette.muted)
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                })
                val title = getString(R.string.list_title_count, name, items.size)
                action(if (detail.isEmpty()) title else getString(R.string.format_details, title, detail)) {
                    watchlist(listId)
                }
            })
        }
        entry(getString(R.string.sync_favorites), favorites, null)
        for (list in other.take(3)) entry(list.title, list.symbols, list.id)
        if (other.size > 3) listBox.append(button(getString(R.string.sync_lists)) { watchlist(null) })
    }

    fun restore(state: android.os.Bundle?) {
        if (state?.getBoolean("setupReady") == true) addSetup()
        val offset = state?.getInt("homeOffset") ?: 0
        if (offset > 0) root.post { root.scrollTo(0, offset) }
        val selected = benchmark(state?.getString("index"))
        if (selected != null && selected != focus) {
            focus = selected
            showIndex()
        }
        if (state?.getBoolean("sectors") == true) {
            expanded = true
            rebuildMap()
        }
    }

    fun save(state: android.os.Bundle) {
        state.putInt("homeOffset", root.scrollY)
        state.putBoolean("setupReady", setupReady)
        state.putString("index", focus.symbol)
        state.putBoolean("sectors", expanded)
    }

    private fun requested(): List<Series> {
        fun View.inView() = isShown && getLocalVisibleRect(bounds)
        return buildList {
            if (card.inView() || root.height == 0) addAll(benchmarks.keys)
            if (sectorBox.inView()) addAll(funds.keys)
            if (leaders.inView()) addAll(stocks)
        }.map { it.intraday() }
    }

    fun sources(): List<Series> {
        val next = requested()
        val old = if (active) prices.keys - next.map { it.instrument }.toSet() else prices.keys.toSet()
        active = true
        visible = next
        if (old.isNotEmpty()) {
            prices.keys.removeAll(old)
            if (focus in old) chart.bind(null)
            for (item in old) others[item]?.invoke(null)
            if (old.any { it in sectors }) updateMap()
            if (old.any { it in stocks }) updateLeaders()
        }
        updateStatus()
        return next
    }

    fun pause() {
        active = false
        root.removeCallbacks(check)
        root.removeCallbacks(clock)
        root.removeCallbacks(redraw)
        visible = emptyList()
    }

    fun data(state: QuoteState) {
        if (state.series !in visible) return
        val item = state.series.instrument
        if (prices.put(item, state) === state) return
        when (item) {
            focus -> {
                chart.bind(state)
                updateStatus()
            }
            in others -> others[item]?.invoke(state)
            else -> {
                if (!mapChanged && !moversChanged) root.postOnAnimation(redraw)
                if (item in sectors) mapChanged = true else moversChanged = true
            }
        }
    }

    private fun chooseIndex() {
        val sheet = BottomSheet(host, host.getString(R.string.choose_index))
        for ((item, title) in benchmarks) sheet.body.append(host.choiceRow(title, item == focus, item.ticker) {
            focus = item
            showIndex()
            sheet.close()
        })
        sheet.show()
    }

    private fun showIndex() = with(host) {
        index.text = benchmarks[focus]
        index.contentDescription = getString(R.string.format_details, benchmarks[focus], getString(R.string.choose_index))
        chart.bind(prices[focus])
        updateStatus()
        others.clear()
        small.removeAllViews()
        small.orientation = if (resources.configuration.fontScale > 1.25f) LinearLayout.VERTICAL else LinearLayout.HORIZONTAL
        for ((item, name) in benchmarks) {
            if (item == focus) continue
            val trace = Spark(host)
            val title = label(name, 12, palette.muted)
            val last = label(size = 17, strong = true).fit(10, 17)
            val change = label(size = 13, strong = true).fit(10, 13)
            val cell = box().apply {
                minimumHeight = d(85)
                pad(12, 8)
                append(box(true).apply {
                    append(title)
                    addView(last, LinearLayout.LayoutParams(-1, d(26)))
                    addView(change, LinearLayout.LayoutParams(-1, d(21)))
                }, 1f)
                addView(trace, LinearLayout.LayoutParams(d(54), d(36)))
                action { open(item.intraday()) }
            }
            if (small.isNotEmpty()) small.addView(View(host).apply { setBackgroundColor(palette.line) },
                if (small.orientation == LinearLayout.HORIZONTAL) LinearLayout.LayoutParams(1, -1) else LinearLayout.LayoutParams(-1, 1))
            small.append(cell, if (small.orientation == LinearLayout.HORIZONTAL) 1f else 0f)
            others[item] = { state ->
                val sample = state?.day()
                if (sample != null) format.decimals = state.history?.decimals
                title.text = if (sample?.earlier == true) getString(R.string.format_details, name, date(sample)) else name
                last.text = if (sample == null) "" else format.price(sample.last)
                change.text = sample?.percent?.let { getString(R.string.format_percent, format.percent(it)) }.orEmpty()
                change.setTextColor(palette.movement(sample?.change))
                trace.show(sample)
                trace.isVisible = sample != null && resources.configuration.screenWidthDp >= 355
                cell.contentDescription = listOf(title.text, last.text, change.text, summary(state)).joinToString(", ")
            }
            others[item]?.invoke(prices[item])
        }
    }

    private fun updateStatus() = with(host) {
        root.removeCallbacks(clock)
        val state = prices[focus]
        val now = System.currentTimeMillis() / 1000
        val session = state?.history?.tradingDay?.status(now)?.takeIf { state.day() != null }
        status.isVisible = session != null
        if (session == null || !active) return@with
        val next = session.next
        val label = getString(if (session.open) R.string.market_open else R.string.market_closed)
        status.text = if (next == null) label else {
            val minutes = ((next - now + 59) / 60).toInt()
            val units = durationFormat
            val duration = if (minutes < 60) units.format(android.icu.util.Measure(minutes, android.icu.util.MeasureUnit.MINUTE))
                else units.formatMeasures(android.icu.util.Measure(minutes / 60, android.icu.util.MeasureUnit.HOUR),
                    android.icu.util.Measure(minutes % 60, android.icu.util.MeasureUnit.MINUTE))
            label + "\n" + getString(if (session.open) R.string.closes_in else R.string.opens_in, duration)
        }
        sessionMark.setColor(if (session.open) palette.success else palette.muted)
        root.postDelayed(clock, 60_000 - System.currentTimeMillis() % 60_000)
    }

    private fun rebuildMap() = with(host) {
        sectorBox.findViewById<android.widget.TextView>(R.id.sector_toggle)
            .setText(if (expanded) R.string.less_sectors else R.string.all_sectors)
        map.removeAllViews()
        funds.clear()
        val scale = resources.configuration.fontScale
        val width = resources.configuration.screenWidthDp - screenClass.rail
        val columns = ((width - 28) / (84 * scale.coerceAtLeast(1f))).toInt().coerceIn(1, 4)
        val shown = sectors.entries.take(if (expanded) sectors.size else 7)
        val groups = if (columns == 4) listOf(shown.take(3)) + shown.drop(3).chunked(4) else shown.chunked(columns)
        for ((r, group) in groups.withIndex()) {
            val line = box()
            for ((c, entry) in group.withIndex()) {
                val item = entry.key
                val title = getString(entry.value)
                val name = label(title, 12, strong = true).apply {
                    gravity = Gravity.CENTER
                    maxLines = 2
                    setAutoSizeTextTypeUniformWithConfiguration(10, 13, 1, android.util.TypedValue.COMPLEX_UNIT_SP)
                }
                val move = label(size = 14, strong = true).fit(10, 14).apply { gravity = Gravity.CENTER }
                val cell = box(true).apply {
                    gravity = Gravity.CENTER
                    pad(3, 4)
                    minimumHeight = d(maxOf(84, (68 * scale).toInt()))
                    addView(name, LinearLayout.LayoutParams(-1, -2))
                    addView(move, LinearLayout.LayoutParams(-1, d((25 * scale).toInt())))
                    action { open(item.intraday()) }
                }
                val shape = surface(palette.panel, 5)
                val corner = dp * 15
                val inner = dp * 4
                val radii = floatArrayOf(if (r == 0 && c == 0) corner else inner,
                    if (r == 0 && c == group.lastIndex) corner else inner,
                    if (r == groups.lastIndex && c == group.lastIndex) corner else inner,
                    if (r == groups.lastIndex && c == 0) corner else inner)
                shape.cornerRadii = FloatArray(8) { radii[it / 2] }
                cell.background = shape
                line.addView(cell, LinearLayout.LayoutParams(0, -1, 1f).apply { setMargins(d(1), d(1), d(1), d(1)) })
                funds[item] = { day ->
                    val value = day?.percent
                    val ink = palette.movement(value)
                    val amount = if (value == null) 0f else .18f + minOf(.32f, abs(value).toFloat() * .17f)
                    shape.setColor(ColorUtils.blendARGB(palette.panel, ink, if (palette.dark) amount else amount * .7f))
                    move.text = if (value == null) "" else getString(R.string.format_percent, format.percent(value))
                    cell.contentDescription = listOf(title, item.symbol, move.text, summary(prices[item])).joinToString(", ")
                }
            }
            map.append(line)
        }
        updateMap()
    }

    private fun updateMap() = with(host) {
        mapChanged = false
        val days = funds.keys.associateWith { prices[it]?.day() }
        val latest = days.values.mapNotNull { it?.date }.maxOrNull()
        val shown = days.mapValues { (_, value) -> value?.takeIf { it.date == latest } }
        for ((item, show) in funds) show(shown[item])
        val values = shown.values.mapNotNull { it?.percent }
        val first = shown.entries.firstOrNull { it.value != null }
        val detail = first?.value?.let { date(it) } ?: summary(prices[funds.keys.first()])
        marketDetail.text = listOfNotNull(getString(R.string.sector_etfs), detail,
            first?.let { summary(prices[it.key]) }).joinToString(" · ")
        // Once there, they keep their height: what is below would move under the finger.
        for (part in listOf(names, bar)) {
            if (values.isNotEmpty()) part.visibility = View.VISIBLE
            else if (part.isVisible) part.visibility = View.INVISIBLE
        }
        if (values.isEmpty()) return@with
        fun count(index: Int, n: Int, text: Int) {
            (names.getChildAt(index) as android.widget.TextView).text = getString(text, n)
            val segment = bar.getChildAt(index)
            segment.isVisible = n > 0
            val size = segment.layoutParams as LinearLayout.LayoutParams
            if (size.weight != n.toFloat()) {
                size.weight = n.toFloat()
                segment.layoutParams = size
            }
        }
        count(0, values.count { it > 0 }, R.string.advancing)
        count(1, values.count { it == 0.0 }, R.string.unchanged)
        count(2, values.count { it < 0 }, R.string.declining)
    }

    private fun showStocks() = with(host) {
        val sheet = BottomSheet(host, getString(R.string.stock_sample))
        for (stock in stocks) sheet.body.append(box().apply {
            pad(16, 6)
            append(mark(stock.ticker, 30))
            append(label(stock.ticker, 15, strong = true).apply { pad(12) }, 1f)
            append(ImageView(host).apply {
                setImageResource(R.drawable.lc_forward)
                setColorFilter(palette.muted)
            })
            action(stock.ticker) {
                sheet.close()
                open(stock.intraday())
            }
        })
        sheet.show()
    }

    private fun updateLeaders() = with(host) {
        moversChanged = false
        val samples = stocks.mapNotNull { item ->
            val state = prices[item] ?: return@mapNotNull null
            val day = state.day() ?: return@mapNotNull null
            Triple(item, state, day)
        }
        val latest = samples.maxOfOrNull { it.third.date }
        val top = samples.filter { it.third.date == latest && it.third.percent != null }
            .sortedByDescending { abs(it.third.percent!!) }.take(4)
        val first = top.firstOrNull()
        retry.isVisible = first == null && prices[stocks.first()]?.problem != null
        leaderDetail.text = if (first == null) summary(prices[stocks.first()])
            else getString(R.string.format_details, getString(R.string.session_date, date(first.third)), summary(first.second))
        while (leaderRows.size < top.size) {
            rows.line()
            val row = MarketRow(host).apply { action { item?.let { open(it.intraday()) } } }
            rows.append(row)
            leaderRows.add(row)
        }
        for ((i, row) in leaderRows.withIndex()) {
            // A partial response still ranks the latest session, even if fewer quotes return.
            val result = top.getOrNull(i)
            rows.getChildAt(2 * i).isVisible = result != null
            if (result != null) {
                row.bind(result.first, null, result.second)
                row.visibility = View.VISIBLE
            } else if (row.isVisible) {
                row.item?.let { row.bind(it, null, null) }
                row.visibility = View.GONE
            }
        }
    }
}
