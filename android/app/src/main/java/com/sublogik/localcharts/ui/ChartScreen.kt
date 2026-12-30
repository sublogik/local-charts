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
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.Quotes
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.MarketEvent
import com.sublogik.localcharts.model.changeReference
import com.sublogik.localcharts.model.changeSpan
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Series
import java.text.DateFormat
import java.util.Date
import kotlin.math.abs

internal class ChartScreen(
    private val host: Activity, private val store: MobileState,
    private val change: (Series) -> Unit, private val retry: () -> Unit,
    private val older: () -> Unit, private val search: () -> Unit, private val addPc: () -> Unit,
    symbols: () -> List<Instrument>, feed: (String, String) -> Unit,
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
    private val format = QuoteText()
    private val dateFormat = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT)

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
            if (!combined) root.addView(controls.root, LinearLayout.LayoutParams(-1, d(48)))
            chart.scaleMenu = ::scale
            chart.readout = ::showBar
            chart.navigation = ::updateNavigation
            chart.requestHistory = older
            chart.eventTapped = ::details
            updateNavigation(true, false)
        }
    }

    private fun details(events: List<MarketEvent>? = null) {
        history?.let { host.showDetails(it, shown, events, selectedBar) }
    }

    private fun scale() = host.scaleSheet(store, chart, ::optionsChanged)

    private fun optionsChanged(options: ChartOptions) {
        controls.style(options.candles)
        chart.setData(history, options)
        updateCountdown()
    }

    fun settings(showStudies: Boolean = false) {
        if (showStudies) return host.showStudies(store, ::optionsChanged)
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
            sheet.body.append(host.row(host.getString(R.string.indicators), image = R.drawable.lc_forward) {
                sheet.close()
                host.showStudies(store, ::optionsChanged)
            })
            sheet.body.append(host.row(host.getString(R.string.price_scale), image = R.drawable.lc_forward) {
                sheet.close()
                scale()
            })
        }, ::optionsChanged)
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
        val options = store.options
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
        series = next
        if (rich) {
            badge.setMark(next.instrument.ticker)
            ticker.text = next.instrument.ticker
            if (!preserve) company.text = names(next.instrument) ?: feedLabel(next.instrument.feed)
        }
        if (!preserve) shown = next.shown
        controls.bind(next, shown)
        controls.style(store.options.candles)
        refreshStar()
        if (!preserve) {
            chart.setData(null, store.options)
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
            if (history != null) chart.setData(null, store.options)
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
            chart.setData(snapshot, store.options)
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
        facts.update(bar, store.options.volume, data.decimals)
    }
}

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
