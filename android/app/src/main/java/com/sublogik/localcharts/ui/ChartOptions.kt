package com.sublogik.localcharts.ui

import android.app.Activity
import android.content.Context
import android.content.res.ColorStateList
import android.text.InputFilter
import android.view.Gravity
import android.widget.LinearLayout
import com.sublogik.localcharts.R
import com.sublogik.localcharts.model.ChartOptions
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.MarketEvent
import com.sublogik.localcharts.sync.IndicatorFavoriteChange
import com.sublogik.localcharts.sync.SyncedFavoriteIndicators
import java.text.DateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

internal fun Activity.showChartOptions(
    store: com.sublogik.localcharts.data.MobileState, actions: (BottomSheet) -> Unit,
    changed: (ChartOptions) -> Unit,
    onThemeChanged: (ThemeMode) -> Unit = {}
) {
    val panel = BottomSheet(this, getString(R.string.quick_settings))
    val body = panel.body
    var current = store.options
    fun update(value: ChartOptions) {
        current = value
        store.options = value
        changed(value)
    }
    actions(panel)
    body.append(gestureGuide { panel.reveal(it) })
    body.append(row(getString(R.string.theme), themeName(store.themeMode), R.drawable.lc_forward) {
        val sequence = listOf(ThemeMode.DARK, ThemeMode.LIGHT, ThemeMode.OUTDOOR)
        val index = if (store.themeMode == ThemeMode.SYSTEM) (if (palette.dark) 0 else 1)
            else sequence.indexOf(store.themeMode)
        val next = sequence[(index + 1) % sequence.size]
        store.themeMode = next
        onThemeChanged(next)
        panel.close()
        recreate()
    })
    body.append(section(getString(R.string.display)))
    body.append(segmented(listOf(getString(R.string.candle_chart), getString(R.string.line_chart)),
        if (current.candles) 0 else 1) { update(current.copy(candles = it == 0)) })
    fun checkbox(id: Int, value: Boolean, change: (Boolean) -> Unit) {
        body.append(toggle(getString(id), value, change).apply { pad(12) })
    }
    checkbox(R.string.volume, current.volume) { update(current.copy(volume = it)) }
    checkbox(R.string.grid, current.grid) { update(current.copy(grid = it)) }
    checkbox(R.string.countdown, current.countdown) { update(current.copy(countdown = it)) }
    checkbox(R.string.events, current.events) { update(current.copy(events = it)) }
    body.append(button(getString(R.string.restore)) {
        update(ChartOptions())
        panel.close()
    })
    panel.show()
}

/** The toolbar and the named row use the same controls, including on a compact chart. */
internal fun Activity.showStudies(
    store: com.sublogik.localcharts.data.MobileState,
    changed: (ChartOptions) -> Unit,
    favoriteIndicators: () -> SyncedFavoriteIndicators? = { null },
    onToggleIndicatorFavorite: ((IndicatorFavoriteChange, () -> Unit) -> Unit)? = null
) {
    val panel = BottomSheet(this, getString(R.string.indicators), fitContent = true)
    val body = panel.body
    fun update(value: ChartOptions) {
        store.options = value
        changed(value)
    }
    fun starButton(key: String, title: String): android.widget.ImageView? {
        val initial = favoriteIndicators() ?: return null
        val toggleFav = onToggleIndicatorFavorite ?: return null
        var starred = key in initial
        lateinit var star: android.widget.ImageView
        fun sync() {
            star.setImageResource(if (starred) R.drawable.lc_star_on else R.drawable.lc_star)
            val desc = getString(if (starred) R.string.favorite_indicator_remove else R.string.favorite_indicator_add, title)
            star.contentDescription = desc
            star.tooltipText = desc
            star.isSelected = starred
        }
        star = icon(R.drawable.lc_star, "") {
            val latest = favoriteIndicators() ?: return@icon
            val next = key !in latest
            star.isEnabled = false
            toggleFav(IndicatorFavoriteChange(latest, key, next)) {
                val updated = favoriteIndicators()
                starred = updated?.let { key in it } ?: next
                sync()
                star.isEnabled = true
            }
        }
        sync()
        return star
    }
    fun movingAverage(id: Int, color: Int, period: Int?, default: Int, favKey: String?, set: (Int?) -> Unit) {
        val count = field(getString(R.string.period), true).apply {
            gravity = Gravity.CENTER
            typeface = context.inter(strong = true)
            fontFeatureSettings = "tnum"
            textSize = 15f
            background = surface(palette.fill, 12)
            filters = arrayOf(InputFilter.LengthFilter(4))
            setText(String.format(Locale.getDefault(), "%d", period ?: default))
            setSelectAllOnFocus(true)
            contentDescription = getString(R.string.format_pair, getString(id), getString(R.string.period))
        }
        fun validate(on: Boolean) {
            val value = count.text.toString().toIntOrNull()
            val invalid = on && value !in 1..2000
            count.error = if (invalid) getString(R.string.invalid_period) else null
            if (!invalid) set(value.takeIf { on })
        }
        val show = toggle(getString(id), period != null, ::validate).apply {
            typeface = context.inter()
            buttonTintList = ColorStateList(arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf()),
                intArrayOf(color, palette.muted))
            setPaddingRelative(d(4), d(4), d(8), d(4))
        }
        count.changes { if (show.isChecked) validate(true) else show.isChecked = true }
        body.append(box().apply {
            pad(16, 8)
            append(show, 1f)
            addView(count, LinearLayout.LayoutParams(d(if (narrowActions) 84 else 94), -2))
            if (favKey != null) starButton(favKey, getString(id))?.let { append(it) }
        })
        body.line()
    }
    movingAverage(R.string.ema, palette.amber, store.options.ema, 20, SyncedFavoriteIndicators.KEY_EMA) {
        update(store.options.copy(ema = it))
    }
    movingAverage(R.string.sma, palette.orchid, store.options.sma, 50, null) {
        update(store.options.copy(sma = it))
    }
    body.append(box().apply {
        pad(16, 6)
        append(toggle(getString(R.string.volume), store.options.volume) {
            update(store.options.copy(volume = it))
        }.apply {
            typeface = context.inter()
            buttonTintList = ColorStateList.valueOf(palette.text)
            setPaddingRelative(d(4), d(8), d(8), d(8))
        }, 1f)
        starButton(SyncedFavoriteIndicators.KEY_VOLUME, getString(R.string.volume))?.let { append(it) }
    })
    val desktopOnly = favoriteIndicators()?.desktopOnly.orEmpty()
    if (desktopOnly.isNotEmpty()) {
        body.line()
        body.append(section(getString(R.string.favorites_desktop_indicators)))
        body.append(description(desktopOnly.joinToString(" · ", transform = SyncedFavoriteIndicators::displayName)))
        body.append(description(getString(R.string.favorites_desktop_note)))
    }
    panel.show()
}

internal fun Context.fact(title: String, value: String): LinearLayout = box(true).apply {
    pad(8, 9)
    append(label(title, 12, palette.muted))
    append(label(value.ifBlank { "—" }, 15, strong = true).apply {
        setPadding(0, d(5), 0, 0)
        setTextIsSelectable(true)
    })
}

internal fun Activity.showDetails(history: History, shown: Hours, events: List<MarketEvent>?, selected: Int?) {
    val series = history.series
    val panel = BottomSheet(this, getString(if (events == null) R.string.chart_info else R.string.events))
    val body = panel.body
    val locale = Locale.getDefault()
    val zone = TimeZone.getTimeZone(history.zone)
    val day = DateFormat.getDateInstance(DateFormat.MEDIUM, locale).apply { timeZone = zone }
    val clock = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT, locale).apply { timeZone = zone }
    body.append(label(series.instrument.ticker, 24, strong = true).apply { pad(16, 14) })
    if (events == null) {
        fun pair(id1: Int, a: String, id2: Int, b: String) {
            body.append(box().apply {
                gravity = Gravity.TOP
                pad(8)
                append(fact(getString(id1), a), 1f)
                append(fact(getString(id2), b), 1f)
            })
        }
        pair(R.string.feed_name, feedLabel(series.instrument.feed), R.string.exchange, history.venue)
        pair(R.string.quote_currency, history.currency, R.string.interval, series.interval.label)
        if (series.supportsSession) {
            body.append(box().apply { pad(8); append(fact(getString(R.string.session), name(shown)), 1f) })
        }
        val bar = selected?.let { history.bars.getOrNull(it) } ?: history.bars.last()
        val format = QuoteText().apply { decimals = history.decimals }
        val dated = if (series.interval.intraday || !series.instrument.linked) clock else day
        pair(if (selected != null) R.string.selected_candle else R.string.last_bar,
            dated.format(Date(bar.time * 1000)), R.string.updated, clock.format(Date(history.asOf * 1000)))
        pair(R.string.open_label, format.price(bar.open), R.string.max_label, format.price(bar.high))
        pair(R.string.min_label, format.price(bar.low), R.string.close_label, format.price(bar.close))
        body.append(box().apply { pad(8); append(fact(getString(R.string.volume), format.volume(bar.volume)), 1f) })
        // The PC's days have no time of day, and so no time zone.
        if (history.zone.isNotBlank() && (series.interval.intraday || !series.instrument.linked)) {
            body.append(box().apply { pad(8); append(fact(getString(R.string.time_zone), history.zone), 1f) })
        }
    }
    val rows = events ?: history.events.takeLast(30)
    if (rows.isNotEmpty()) {
        body.line()
        if (events == null) body.append(section(getString(R.string.events)))
        for (event in rows.asReversed()) {
            val title = when (event.kind) {
                MarketEvent.Kind.DIVIDEND -> R.string.event_dividend
                MarketEvent.Kind.SPLIT -> R.string.event_split
                MarketEvent.Kind.EARNINGS -> R.string.event_earnings
            }
            val value = if (event.kind == MarketEvent.Kind.DIVIDEND && history.currency.isNotBlank())
                getString(R.string.format_pair, event.value, history.currency) else event.value
            body.append(box().apply {
                pad(16, 10)
                append(label(getString(title), 14, strong = true), 1f)
                append(label(getString(R.string.event_detail, day.format(Date(event.time * 1000)), value), 13, palette.muted))
            })
        }
    }
    panel.show()
}
