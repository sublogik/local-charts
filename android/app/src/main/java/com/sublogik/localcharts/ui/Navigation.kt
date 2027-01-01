package com.sublogik.localcharts.ui

import android.animation.ValueAnimator
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.drawable.RippleDrawable
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.animation.PathInterpolator
import android.widget.ImageView
import android.widget.LinearLayout
import com.sublogik.localcharts.R
import kotlin.math.abs

internal val navigationEase = PathInterpolator(.2f, .72f, .25f, 1f)

internal enum class Page { HOME, CHART, WATCHLIST, LAYOUTS, OPTIONS, CALENDAR, BENCHMARKS, SETTINGS, SCREENER }

/** The screen class decides whether the same destinations form a rail or a floating tray. */
internal class Navigation(
    private val host: Context, private val go: (Page) -> Unit, search: () -> Unit,
    private val more: () -> Unit = {}
) {
    private val side = host.useRail
    private val compact = host.screenClass == ScreenClass.COMPACT || host.screenClass == ScreenClass.COVER
    private val diameter = if (side) host.screenClass.rail - 4 else if (compact) 48 else 52
    private val inset = (diameter - 48) / 2
    private val tray = DockTrack(host, side)
    // The tray and Search share a single gesture, even when a second finger lands.
    private val bar = host.box(side).apply { isMotionEventSplittingEnabled = false }
    private var selected: Page? = null
    private var expanded = false
    var onCover: (Boolean) -> Unit = {}
    val height get() = host.d(diameter)
    val root: View
    private class Tab(val page: Page?, val row: LinearLayout, val glyph: ImageView)
    private val items = mutableListOf<Tab>()

    init {
        with(host) {
            tray.apply {
                gravity = Gravity.CENTER
                background = plate(palette.tray, 34, if (side) palette.edge else palette.dockEdge)
                pad(if (side) 0 else inset, if (side) inset else 0)
            }
            fun tab(page: Page?, title: Int, image: Int, click: (() -> Unit)? = null) {
                val name = getString(title)
                val glyph = ImageView(host).apply {
                    setImageResource(image)
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                }
                val row = box().apply {
                    gravity = Gravity.CENTER
                    action(name) {
                        when {
                            click != null -> { dismiss(); click() }
                            page != null && page != selected -> go(page)
                            else -> dismiss()
                        }
                    }
                    addView(glyph, LinearLayout.LayoutParams(d(22), d(22)))
                    background = RippleDrawable(ColorStateList.valueOf(palette.ripple), null, surface(-1, 30))
                }
                items.add(Tab(page, row, glyph))
                tray.addView(row, LinearLayout.LayoutParams(if (side) d(48) else 0, d(48), if (side) 0f else 1f))
            }
            tab(Page.HOME, R.string.home, R.drawable.lc_nav_home)
            tab(Page.CHART, R.string.chart, R.drawable.lc_nav_candles)
            tab(Page.WATCHLIST, R.string.watchlist, R.drawable.lc_nav_bookmark)
            tab(Page.LAYOUTS, R.string.layouts, R.drawable.lc_nav_layouts)
            if (side) {
                tab(Page.OPTIONS, R.string.options_chain, R.drawable.lc_nav_options)
                tab(Page.CALENDAR, R.string.calendar_title, R.drawable.lc_nav_calendar)
                tab(Page.BENCHMARKS, R.string.bench_title, R.drawable.lc_trend)
            } else {
                tab(null, R.string.nav_more, R.drawable.lc_options, more)
            }
            val finder = icon(R.drawable.lc_search, getString(R.string.search)) {
                dismiss()
                search()
            }.apply {
                val face = if (side) plate(palette.finder, 34, palette.edge)
                    else plate(palette.tray, 34, palette.dockEdge)
                background = RippleDrawable(ColorStateList.valueOf(palette.ripple), face, surface(-1, 34))
            }
            val size = d(diameter)
            if (side) {
                bar.gravity = Gravity.CENTER_HORIZONTAL
                bar.pad(2, 8)
                bar.addView(tray, LinearLayout.LayoutParams(size, -2))
                bar.addView(finder, LinearLayout.LayoutParams(size, size).apply { topMargin = d(8) })
                root = scroll(bar).apply { isFillViewport = true }
                bar.gravity = Gravity.CENTER
            } else {
                bar.gravity = Gravity.CENTER
                val margin = if (resources.configuration.screenWidthDp >= 350) 16 else 8
                fun holder(content: View) = lift(content, dock = true).apply {
                    background.alpha = if (palette.outdoor) 28 else if (palette.dark) 126 else 52
                }
                val trayHolder = holder(tray)
                tray.layoutParams.height = size
                val searchHolder = holder(finder)
                finder.layoutParams.height = size
                // The shadow nine-patch has a taller intrinsic size than its content.
                // Reserve only lift's margins so it cannot push tabs across date labels.
                val liftedHeight = size + d(8) + d(16)
                bar.addView(trayHolder, LinearLayout.LayoutParams(0, liftedHeight, 1f).apply {
                    marginStart = d(margin - 12)
                    marginEnd = -d(if (compact) 16 else 14)
                })
                bar.addView(searchHolder, LinearLayout.LayoutParams(size + d(24), liftedHeight).apply {
                    marginEnd = d(margin - 12)
                })
                root = bar
            }
        }
    }

    fun reveal() {
        if (side || selected != Page.CHART || expanded) return
        expanded = true
        onCover(true)
        root.visibility = View.VISIBLE
        if (ValueAnimator.areAnimatorsEnabled()) {
            root.translationY = host.d(7).toFloat()
            root.alpha = .6f
            root.animate().translationY(0f).alpha(1f).setDuration(140).setInterpolator(navigationEase).start()
        }
    }

    fun dismiss(): Boolean {
        if (!expanded) return false
        expanded = false
        root.animate().cancel()
        root.translationY = 0f
        root.alpha = 1f
        root.visibility = View.GONE
        onCover(false)
        return true
    }

    fun dismissOutside(y: Float) {
        if (!expanded) return
        val origin = IntArray(2)
        root.getLocationOnScreen(origin)
        if (y < origin[1] + host.d(8)) dismiss()
    }

    fun fullscreen(enabled: Boolean) {
        dismiss()
        root.visibility = if (enabled || (!side && selected == Page.CHART)) View.GONE else View.VISIBLE
    }

    fun select(page: Page) = with(host) {
        val next: Page? = when (page) {
            Page.SETTINGS -> Page.HOME
            Page.SCREENER -> Page.WATCHLIST
            Page.OPTIONS, Page.CALENDAR, Page.BENCHMARKS -> if (side) page else null
            else -> page
        }
        if (page == selected) return@with
        dismiss()
        selected = page
        fullscreen(false)
        for (tab in items) {
            val on = tab.page == next
            tab.row.isSelected = on
            tab.glyph.imageTintList = ColorStateList.valueOf(if (on) palette.text else palette.muted)
            if (on) tray.select(tab.row)
        }
    }
}

/** The lens travels behind the controls. Neither the hit areas nor the icons move. */
private class DockTrack(host: Context, private val side: Boolean) : LinearLayout(host) {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG)
    private val lens = android.graphics.Path()
    private val palette = host.palette
    private val density = host.dp
    private var position = 0f
    private var travel: ValueAnimator? = null
    private var destination: View? = null
    private val slop = ViewConfiguration.get(host).scaledTouchSlop
    private var start = 0f
    private var tracking = false
    private var candidate: View? = null

    init {
        orientation = if (side) VERTICAL else HORIZONTAL
        setWillNotDraw(false)
    }

    private fun center(row: View) =
        if (side) (row.top + row.bottom) / 2f else (row.left + row.right) / 2f

    private fun along(event: MotionEvent) = if (side) event.y else event.x

    // Children still handle ordinary taps, keyboard activation and accessibility.
    // Sliding only previews a destination. It never starts a chart or a subscription.
    override fun onInterceptTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                start = along(event)
                tracking = false
                candidate = destination
            }
            MotionEvent.ACTION_MOVE -> if (abs(along(event) - start) > slop) {
                travel?.cancel()
                tracking = true
                parent?.requestDisallowInterceptTouchEvent(true)
                preview(event)
                return true
            }
            MotionEvent.ACTION_POINTER_DOWN -> return true
        }
        return false
    }

    private fun preview(event: MotionEvent) {
        val next = (0 until childCount).firstNotNullOfOrNull { index ->
            getChildAt(index).takeIf {
                event.x >= it.left && event.x < it.right && event.y >= it.top && event.y < it.bottom
            }
        }
        if (next != null && next != candidate) tick()
        candidate = next
        val first = center(getChildAt(0))
        val last = center(getChildAt(childCount - 1))
        position = if (next == null) destination?.let(::center) ?: position
            else along(event).coerceIn(minOf(first, last), maxOf(first, last))
        invalidate()
    }

    @android.annotation.SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (!tracking) return true
        when (event.actionMasked) {
            MotionEvent.ACTION_MOVE -> preview(event)
            MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_UP -> {
                val commit = event.actionMasked == MotionEvent.ACTION_UP
                if (commit) preview(event)
                tracking = false
                parent?.requestDisallowInterceptTouchEvent(false)
                val next = candidate
                candidate = null
                if (commit && next != null) next.performClick()
                if (travel?.isRunning != true) destination?.let(::select)
            }
        }
        return true
    }

    fun select(row: View) {
        val animate = destination != null && isLaidOut && isShown && ValueAnimator.areAnimatorsEnabled()
        destination = row
        travel?.cancel()
        if (!animate) {
            position = center(row)
            invalidate()
            return
        }
        travel = ValueAnimator.ofFloat(position, center(row)).apply {
            duration = 210
            interpolator = navigationEase
            addUpdateListener {
                position = it.animatedValue as Float
                invalidate()
            }
            start()
        }
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        super.onLayout(changed, l, t, r, b)
        val row = destination ?: return
        if (travel?.isRunning != true || changed) {
            travel?.cancel()
            position = center(row)
        }
    }

    override fun onDetachedFromWindow() {
        tracking = false
        candidate = null
        travel?.cancel()
        super.onDetachedFromWindow()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val row = destination ?: return
        val x = if (side) width / 2f else position
        val y = if (side) position else height / 2f
        val rx = minOf(row.width / 2f - 3f * density, 31f * density, width / 2f - 4f * density)
        val ry = minOf(21f * density, height / 2f - 4f * density)
        ink.style = Paint.Style.FILL
        ink.color = if (palette.outdoor) palette.fill else palette.text
        if (!palette.outdoor) ink.alpha = if (palette.dark) 31 else 17
        canvas.drawRoundRect(x - rx, y - ry, x + rx, y + ry, ry, ry, ink)
        // A second translucent pane across the lens keeps the glyph in high contrast.
        if (!palette.outdoor) {
            lens.rewind()
            lens.addRoundRect(x - rx, y - ry, x + rx, y + ry, ry, ry, android.graphics.Path.Direction.CW)
            val saved = canvas.save()
            canvas.clipPath(lens)
            ink.alpha = if (palette.dark) 14 else 9
            canvas.drawOval(x - 1.6f * rx, y - 2.2f * ry, x + .65f * rx, y + .20f * ry, ink)
            canvas.drawOval(x - .55f * rx, y + .55f * ry, x + 1.4f * rx, y + 1.9f * ry, ink)
            canvas.restoreToCount(saved)
        }
        ink.style = Paint.Style.STROKE
        ink.strokeWidth = if (palette.outdoor) density else maxOf(1f, .7f * density)
        ink.color = if (palette.outdoor) palette.edge else palette.text
        if (!palette.outdoor) ink.alpha = if (palette.dark) 75 else 43
        canvas.drawRoundRect(x - rx, y - ry, x + rx, y + ry, ry, ry, ink)
    }
}
