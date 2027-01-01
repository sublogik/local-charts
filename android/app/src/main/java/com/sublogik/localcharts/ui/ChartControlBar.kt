package com.sublogik.localcharts.ui

import android.app.Activity
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.widget.LinearLayout
import androidx.core.view.isNotEmpty
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.model.*
import com.sublogik.localcharts.model.ChartChord.Action
import com.sublogik.localcharts.sync.IntervalChange
import com.sublogik.localcharts.sync.SyncedIntervals
import kotlin.math.abs

/** Swipes preview locally. Only a release can change the requested series. */
internal class ChartControlBar(
    private val host: Activity, private val store: MobileState, private val symbols: () -> List<Instrument>,
    private val search: () -> Unit, private val feed: (String, String) -> Unit, private val more: () -> Unit,
    private val change: (Series) -> Unit, private val switchType: () -> Unit,
    private val indicators: () -> Unit, headerSettings: Boolean, navigate: (Page) -> Unit
) {
    val root = ChartToolbar(host, navigate)
    var syncedIntervals: () -> SyncedIntervals? = { null }
    var editIntervals: ((IntervalChange, () -> Unit) -> Unit)? = null
    private var refreshSheet: (() -> Unit)? = null
    private var series: Series? = null
    private var pending: Pair<Action, Series>? = null

    fun refreshIntervals() {
        refreshSheet?.invoke()
    }

    private fun favoriteIntervals(instrument: Instrument): List<Interval> =
        (syncedIntervals()?.favorites ?: store.favoriteIntervals)
            .filter { it.offered(instrument) }
            .ifEmpty { IntervalScrub.defaults }

    fun previewShortcut(action: Action) {
        pending = null
        preview.visibility = View.GONE
        val current = series ?: return
        val next = when (action) {
            Action.PREVIOUS_SYMBOL, Action.NEXT_SYMBOL -> {
                val instrument = SymbolCarousel.adjacent(symbols(), current.instrument,
                    action == Action.NEXT_SYMBOL) ?: return
                current.copy(instrument = instrument, interval = current.interval.nearest(instrument))
            }
            Action.LONGER, Action.SHORTER -> {
                val choices = favoriteIntervals(current.instrument)
                val target = IntervalScrub.step(choices, current.interval,
                    if (action == Action.LONGER) 1 else -1) ?: return
                current.copy(interval = target)
            }
            else -> return
        }
        if (next == current) return
        pending = action to next
        preview.text = if (next.instrument != current.instrument) next.instrument.ticker else next.interval.label
        preview.visibility = View.VISIBLE
        preview.tick()
    }

    fun commitShortcut(action: Action) {
        val choice = pending
        previewShortcut(Action.NONE)
        if (choice?.first == action) change(choice.second)
    }
    private var hours = Hours.REGULAR
    var snapshot: History? = null
    private val type = host.icon(R.drawable.lc_trend, host.getString(R.string.line_chart), switchType)
    private var drawButton: android.widget.ImageView? = null

    /** Attaches a 48×48 dp Draw trigger when the toolbar has width headroom without squeezing the ticker. */
    fun attachDrawAction(headerSettings: Boolean, click: () -> Unit, longClick: () -> Unit) {
        if (drawButton != null) return
        val available = if (host.screenClass.combined) 280 else host.resources.configuration.screenWidthDp - host.screenClass.rail
        if (!headerSettings && available < 368) return
        if (host.screenClass.combined) return
        val btn = host.icon(R.drawable.lc_draw, host.getString(R.string.draw_tools), click).apply {
            setOnLongClickListener { longClick(); true }
        }
        drawButton = btn
        root.addView(btn, LinearLayout.LayoutParams(host.d(48), host.d(48)))
    }

    fun setDrawingActive(active: Boolean) {
        drawButton?.imageTintList = android.content.res.ColorStateList.valueOf(
            if (active) host.palette.amber else host.palette.text
        )
    }
    val preview = host.label(size = 16, strong = true).apply {
        pad(14, 8)
        background = host.surface(host.palette.floating, 8)
        visibility = View.GONE
        setSingleLine()
        ellipsize = android.text.TextUtils.TruncateAt.END
    }
    private val symbol = Selector(host, host.palette.muted, search)
    private val interval = Selector(host, host.palette.orchid) {
        series?.let {
            host.intervalSheet(store, it, hours, snapshot, syncedIntervals, editIntervals,
                onRefresh = { refresh -> refreshSheet = refresh }, choose = change)
        }
    }

    /** One focus and gesture target. The small chevron stays beside the label,
     * even when the rest of the row gives the symbol extra space. */
    private class Selector(host: Activity, detailColor: Int, click: () -> Unit) : LinearLayout(host) {
        private val title = host.label(size = 15, strong = true).apply {
            val down = host.getDrawable(R.drawable.lc_down)?.mutate()?.apply {
                setTint(host.palette.muted)
                setBounds(0, 0, host.d(16), host.d(16))
            }
            setCompoundDrawablesRelative(null, null, down, null)
            compoundDrawablePadding = host.d(1)
        }
        private val detail = host.label(size = 11, color = detailColor)
        // Measure at the requested font scale, independent of the previous layout's auto-sizing.
        private val titlePaint = android.text.TextPaint(title.paint)
        private val detailPaint = android.text.TextPaint(detail.paint)
        private val gap = host.d(5)

        init {
            gravity = Gravity.CENTER
            action(click = click)
            for (label in listOf(title, detail)) {
                label.importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
                label.fit(10, if (label === title) 15 else 11)
                addView(label, LayoutParams(-2, -2))
            }
        }

        override fun getAccessibilityClassName(): CharSequence = android.widget.Button::class.java.name

        fun bind(value: String, extra: String, description: String) {
            title.text = value
            detail.text = extra
            detail.visibility = if (extra.isEmpty()) GONE else VISIBLE
            contentDescription = description
        }

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            val needed = titlePaint.measureText(title.text.toString()) + title.compoundPaddingEnd +
                gap + detailPaint.measureText(detail.text.toString())
            val stack = detail.visibility == VISIBLE && needed > MeasureSpec.getSize(widthMeasureSpec)
            orientation = if (stack) VERTICAL else HORIZONTAL
            detail.setPadding(if (stack) 0 else gap, 0, 0, 0)
            super.onMeasure(widthMeasureSpec, heightMeasureSpec)
        }
    }

    init {
        with(host) {
            val order = controlOrder(store.handPreference)
            val available = if (screenClass.combined) 280 else resources.configuration.screenWidthDp - screenClass.rail
            val handle = if (useRail) null else ChartDockHandle(host, navigate)
            val extras = buildList {
                if (available >= 320) add(icon(R.drawable.lc_indicators, getString(R.string.indicators), indicators))
                if (available >= 372) add(type)
                if (handle != null) {
                    if (order.first() == Control.MORE) add(handle) else add(0, handle)
                }
            }
            fun addExtras() {
                for (button in extras) {
                    root.addView(button, LinearLayout.LayoutParams(d(48), d(48)))
                }
            }
            for (control in order) {
                // The tall header already has Settings. Keep the only copy on shorter phones.
                if (control == Control.MORE && handle != null && headerSettings) {
                    addExtras()
                    continue
                }
                if (control == Control.MORE && root.isNotEmpty()) addExtras()
                val button = when (control) {
                    Control.SYMBOL -> symbol
                    Control.INTERVAL -> interval
                    Control.MORE -> icon(R.drawable.lc_sliders, getString(R.string.quick_settings), more)
                }
                val params = when (control) {
                    Control.SYMBOL -> LinearLayout.LayoutParams(0, d(48), 1f)
                    Control.INTERVAL -> LinearLayout.LayoutParams(d(76), d(48))
                    Control.MORE -> LinearLayout.LayoutParams(d(48), d(48))
                }
                root.addView(button, params)
                if (control == Control.MORE && order.first() == control) addExtras()
            }
            symbol.setOnLongClickListener {
                val current = series?.instrument ?: return@setOnLongClickListener false
                val sheet = BottomSheet(host, current.ticker)
                for (provider in feeds + Instrument.IBKR) {
                    sheet.body.append(choiceRow(feedLabel(provider), provider == current.feed) {
                        sheet.close()
                        feed(current.ticker, provider)
                    })
                }
                sheet.show()
                true
            }
            swipe(symbol, true)
            swipe(interval, false)
        }
    }

    fun style(candles: Boolean) {
        type.setImageResource(if (candles) R.drawable.lc_trend else R.drawable.lc_nav_candles)
        type.contentDescription = host.getString(if (candles) R.string.line_chart else R.string.candle_chart)
        type.tooltipText = type.contentDescription
    }

    fun bind(current: Series, shown: Hours = current.shown) {
        if (series == current && hours == shown) return
        if (pending != null) previewShortcut(Action.NONE)
        series = current
        hours = shown
        updateSymbol()
        val tag = when (shown) {
            Hours.REGULAR -> ""
            Hours.EXTENDED -> "E"
            Hours.EXTENDED_DAYS -> "ED"
            Hours.ALL -> "24h"
            Hours.EXCHANGES -> "23h"
        }
        val description = listOfNotNull(host.getString(R.string.interval), current.interval.label,
            if (current.supportsSession) host.name(shown) else null).joinToString(", ")
        interval.bind(current.interval.label, tag, description)
    }

    fun updateSymbol() {
        val item = series?.instrument ?: return
        symbol.bind(item.ticker, item.feed, host.getString(R.string.chart_header, item.ticker, feedLabel(item.feed)))
    }

    @android.annotation.SuppressLint("ClickableViewAccessibility")
    private fun swipe(view: View, isSymbol: Boolean) {
        var x = 0f
        var y = 0f
        var cancelled = false
        var dragged = false
        var target: Series? = null
        var choices = emptyList<Interval>()
        var list = emptyList<Instrument>()
        val hold = Runnable {
            if (!view.isShown) return@Runnable
            cancelled = true
            dragged = true
            view.isPressed = false
            view.performLongClick()
        }
        view.setOnTouchListener { _, event ->
            val current = series ?: return@setOnTouchListener false
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    x = event.x
                    y = event.y
                    target = null
                    cancelled = false
                    dragged = false
                    view.isPressed = true
                    if (isSymbol) {
                        list = symbols()
                        view.postDelayed(hold, 350)
                    } else choices = favoriteIntervals(current.instrument)
                }
                MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP -> {
                    if (cancelled) return@setOnTouchListener true
                    val dx = (event.x - x) / host.dp
                    val dy = (event.y - y) / host.dp
                    if (abs(dx) > 8 || abs(dy) > 8) {
                        dragged = true
                        view.removeCallbacks(hold)
                    }
                    // The bottom bar owns horizontal travel. A side rail leaves both axes free.
                    val travel = if (root.canTurnPages) dy else dx
                    val next = if (isSymbol) {
                        SymbolCarousel.next(list, current.instrument, travel)?.let {
                            current.copy(instrument = it, interval = current.interval.nearest(it))
                        }
                    } else IntervalScrub.preview(choices, current.interval, travel, dy)?.let { current.copy(interval = it) }
                    if (event.actionMasked == MotionEvent.ACTION_UP) {
                        view.removeCallbacks(hold)
                        preview.visibility = View.GONE
                        view.isPressed = false
                        cancelled = true
                        target = null
                        if (!dragged) view.performClick()
                        else next?.takeUnless { it == current }?.let(change)
                    } else if (next != target) {
                        target = next
                        if (next != null) {
                            view.tick()
                            preview.text = if (isSymbol) next.instrument.ticker else next.interval.label
                        }
                        preview.visibility = if (next == null) View.GONE else View.VISIBLE
                    }
                }
                MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_POINTER_DOWN -> {
                    view.removeCallbacks(hold)
                    preview.visibility = View.GONE
                    view.isPressed = false
                    target = null
                    cancelled = true
                }
            }
            true
        }
    }
}
