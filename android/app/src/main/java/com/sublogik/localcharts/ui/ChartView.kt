package com.sublogik.localcharts.ui

import android.content.Context
import android.graphics.Canvas
import androidx.core.graphics.withClip
import androidx.core.graphics.withTranslation
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Rect
import android.os.Build
import android.os.SystemClock
import android.view.VelocityTracker
import com.sublogik.localcharts.model.ChartGestureArbiter
import com.sublogik.localcharts.model.ChartGestureArbiter.Action
import com.sublogik.localcharts.model.ChartGestureArbiter.Mode
import com.sublogik.localcharts.model.ChartGestureArbiter.Zone
import com.sublogik.localcharts.model.PriceScaleMode
import android.view.MotionEvent
import android.view.View
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.OverScroller
import com.sublogik.localcharts.R
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.ChartOptions
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.MarketEvent
import com.sublogik.localcharts.model.Scale
import com.sublogik.localcharts.model.Studies
import com.sublogik.localcharts.model.Viewport
import java.text.DecimalFormat
import java.util.Locale
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.exp
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.ln
import kotlin.math.min
import kotlin.math.roundToInt

internal class ChartView(context: Context) : View(context) {
    private val palette = context.palette
    var scaleLeft = false
    private val origin get() = if (scaleLeft) priceAxis else 0f
    private val axisX get() = if (scaleLeft) -priceAxis else plotWidth
    private val dp = context.dp
    val chords = ChartChordInput(dp)
    private val typeScale = (resources.configuration.fontScale).coerceIn(1f, 1.55f)
    private val font = (if (palette.outdoor) 12f else 11f) * dp * typeScale
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = context.inter()
        isFakeBoldText = palette.outdoor
        textSize = font
        fontFeatureSettings = "tnum"
    }
    private val block = Paint()
    private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeJoin = Paint.Join.ROUND
    }
    private val dash = DashPathEffect(floatArrayOf(3 * dp, 3 * dp), 0f)
    private val path = Path()
    private val bounds = RectF()
    private val timeLabels = TimeLabels(Locale.getDefault()) { pattern ->
        android.text.format.DateFormat.getBestDateTimePattern(Locale.getDefault(), pattern)
    }
    private val priceFormat = DecimalFormat("0.00")
    private val labels = arrayOfNulls<String>(32)
    private var labelCount = 0
    private var tick = 0.0
    private var firstPrice = 0.0
    private var plotWidth = 1f
    private var plotHeight = 1f
    private var axisBottom = 1f
    private var volumeTop = 1f
    private var priceAxis = 0f
    private val studies = Studies()
    fun emaAt(index: Int) = studies.ema.getOrNull(index)?.takeIf(Double::isFinite)
    fun smaAt(index: Int) = studies.sma.getOrNull(index)?.takeIf(Double::isFinite)
    var legendHeight = 0
        set(value) {
            if (value == field) return
            field = value
            refit()
        }
    private var data: History? = null
    private var options = ChartOptions()
    private var visibleEvents: List<Pair<Int, MarketEvent>> = emptyList()
    private var latest = ""
    private var cursor = -1
    var readingChanged: (Boolean) -> Unit = {}
    var reading = false
        private set(value) {
            if (value == field) return
            field = value
            readingChanged(value)
        }
    private val gestures = ChartGestureArbiter()
    private var tap = false
    private var hover = false
    private var volumeFraction = .18f
    var scaleMenu: () -> Unit = {}
    private var requestedBefore: Long? = null
    private var missed = false
    private val scroller = OverScroller(context)
    private var scrollX0 = 0
    private var selectedTime = ""
    private var selectedPrice = ""
    private var previousAuto = true
    private var away = false
    var viewport = Viewport()
        private set
    var readout: (History, Int?) -> Unit = { _, _ -> }
    var navigation: (Boolean, Boolean) -> Unit = { _, _ -> }
    var eventTapped: (List<MarketEvent>) -> Unit = {}
    var requestHistory: () -> Unit = {}

    private var previousX = 0f
    private var previousY = 0f
    private var spreadX = 0f
    private var spreadY = 0f
    private val velocity = VelocityTracker.obtain()
    private val hold = Runnable {
        dispatch(gestures.hold(SystemClock.uptimeMillis()))
        if (gestures.mode == Mode.SCRUB && !reading) scrub(gestures.x * dp)
    }
    private val single = Runnable { dispatch(gestures.expire(SystemClock.uptimeMillis())) }

    private fun zone(x: Float, y: Float): Zone {
        val axis = if (scaleLeft) x < priceAxis else x >= plotWidth
        val time = y >= min(axisBottom, height - 36 * dp)
        return when {
            axis && time -> Zone.CORNER
            axis -> Zone.PRICE
            time -> Zone.TIME
            volumeTop < axisBottom && abs(y - volumeTop) <= 16 * dp -> Zone.DIVIDER
            else -> Zone.PLOT
        }
    }

    private fun dispatch(action: Action) {
        when (action) {
            Action.TAP -> {
                tap = true
                try { performClick() } finally { tap = false }
            }
            Action.DOUBLE -> {
                when (gestures.zone) {
                    Zone.PRICE -> viewport.setAuto(true)
                    Zone.TIME -> viewport.resetTime()
                    Zone.DIVIDER -> volumeFraction = .18f
                    else -> viewport.doubleTapPlot()
                }
                refit()
            }
            Action.SCALE_MENU -> scaleMenu()
            Action.DISMISS -> stopReading()
            else -> Unit
        }
    }

    private fun scrub(at: Float) {
        if (!reading) performHapticFeedback(android.view.HapticFeedbackConstants.LONG_PRESS)
        reading = true
        inspect(at - origin)
    }

    private fun pinch(event: MotionEvent, begin: Boolean) {
        val midX = (event.x + event.getX(1)) * .5f
        val midY = (event.y + event.getY(1)) * .5f
        val dx = abs(event.x - event.getX(1))
        val dy = abs(event.y - event.getY(1))
        if (!begin) {
            if (ChartGestureArbiter.verticalPinch(viewport.auto, dx, dy)) {
                if (dy > dp * 8 && spreadY > dp * 8) {
                    viewport.scalePrice(spreadY.toDouble() / dy, previousY.toDouble() / plotHeight)
                }
            } else if (!ChartGestureArbiter.verticalPinch(false, dx, dy) && dx > dp * 8 && spreadX > dp * 8) {
                viewport.zoom(dx.toDouble() / spreadX, (previousX - origin).toDouble() / plotWidth)
            }
            viewport.pan((midX - previousX).toDouble() / plotWidth, (midY - previousY).toDouble() / plotHeight)
            refit()
        }
        spreadX = dx
        spreadY = dy
        previousX = midX
        previousY = midY
    }

    private fun drag(event: MotionEvent) {
        val before = gestures.mode
        dispatch(gestures.move(event.x / dp, event.y / dp, event.eventTime))
        val dx = event.x - previousX
        val dy = event.y - previousY
        when (gestures.mode) {
            Mode.WAIT -> return
            Mode.BACK -> {
                parent?.requestDisallowInterceptTouchEvent(false)
                return
            }
            Mode.SCRUB -> return scrub(event.x)
            Mode.PAN -> viewport.pan(dx.toDouble() / plotWidth, dy.toDouble() / plotHeight)
            Mode.SCALE_PRICE -> viewport.scalePrice(exp(-dy * 1.8 / plotHeight), gestures.y * dp.toDouble() / plotHeight)
            Mode.SCALE_TIME -> viewport.zoomTimeAxis(exp(dx * 2.2 / plotWidth))
            Mode.ONE_HAND_ZOOM -> {
                if (before != Mode.ONE_HAND_ZOOM) tick()
                val distance = if (abs(dx) > abs(dy)) dx else -dy
                viewport.zoom(exp(distance * 2.2 / plotWidth), (gestures.x * dp - origin).toDouble() / plotWidth)
            }
            Mode.RESIZE -> volumeFraction = ((axisBottom - event.y) / axisBottom).coerceIn(.05f, .8f)
            else -> return
        }
        previousX = event.x
        previousY = event.y
        refit()
    }

    init {
        isFocusable = true
        isClickable = true
        setBackgroundColor(palette.base)
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
        contentDescription = context.getString(R.string.chart_gestures)
    }

    // Single taps call performClick in dispatch after the double-tap window.
    @android.annotation.SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (data == null) return false
        if (chords.handle(event, event.actionMasked == MotionEvent.ACTION_DOWN &&
                !reading && zone(event.x, event.y) == Zone.PLOT)) {
            removeCallbacks(hold)
            removeCallbacks(single)
            gestures.cancel()
            if (event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL)
                parent?.requestDisallowInterceptTouchEvent(false)
            return true
        }
        if (event.actionMasked == MotionEvent.ACTION_DOWN) velocity.clear()
        velocity.addMovement(event)
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                moved()
                if (hover) stopReading()
                scroller.forceFinished(true)
                previousX = event.x
                previousY = event.y
                removeCallbacks(single)
                dispatch(gestures.down(zone(event.x, event.y), event.x / dp, event.y / dp, event.eventTime,
                    pinned = reading, edge = (if (scaleLeft) event.x else width - event.x) <= 24 * dp))
                parent?.requestDisallowInterceptTouchEvent(gestures.ownsSequence)
                postDelayed(hold, gestures.holdDelay)
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                removeCallbacks(hold)
                gestures.pointerDown()
                if (gestures.mode == Mode.PINCH) {
                    stopReading()
                    pinch(event, true)
                }
            }
            MotionEvent.ACTION_POINTER_UP -> {
                gestures.pointerUp(event.pointerCount - 1)
                if (gestures.mode == Mode.PINCH) spreadX = -1f
            }
            MotionEvent.ACTION_MOVE -> {
                if (gestures.mode == Mode.PINCH && event.pointerCount >= 2) pinch(event, spreadX < 0)
                else drag(event)
            }
            MotionEvent.ACTION_UP -> {
                removeCallbacks(hold)
                if (gestures.mode == Mode.WAIT) drag(event)
                velocity.computeCurrentVelocity(1000)
                val speed = velocity.xVelocity
                dispatch(gestures.up(event.x / dp, event.y / dp, event.eventTime, speed / dp))
                if (gestures.mode == Mode.FLING) {
                    scrollX0 = 0
                    scroller.fling(0, 0, speed.toInt(), 0, -width * 5, width * 5, 0, 0)
                    postInvalidateOnAnimation()
                }
                postDelayed(single, 240)
                parent?.requestDisallowInterceptTouchEvent(false)
            }
            MotionEvent.ACTION_CANCEL -> cancelGesture()
        }
        return gestures.ownsSequence
    }

    fun cancelGesture() {
        chords.cancel()
        removeCallbacks(hold)
        removeCallbacks(single)
        gestures.cancel()
        scroller.forceFinished(true)
        parent?.requestDisallowInterceptTouchEvent(false)
    }

    override fun onDetachedFromWindow() {
        cancelGesture()
        super.onDetachedFromWindow()
    }

    override fun onHoverEvent(event: MotionEvent): Boolean {
        if (data == null || event.getToolType(0) != MotionEvent.TOOL_TYPE_STYLUS) return super.onHoverEvent(event)
        if (event.actionMasked == MotionEvent.ACTION_HOVER_EXIT) {
            if (hover) stopReading()
        } else if (!reading || hover) {
            hover = true
            reading = true
            inspect(event.x - origin)
        }
        return true
    }

    override fun performClick(): Boolean {
        super.performClick()
        if (reading) {
            stopReading()
        } else if (!tap && data != null) {
            reading = true
            inspect(x(viewport.end.coerceIn(0, data!!.bars.lastIndex)))
        } else if (tap && options.events && abs(gestures.tapY * dp - eventY) < 22f * dp) {
            val hits = visibleEvents.filter { (i, _) -> abs(x(i) + origin - gestures.tapX * dp) <= 22f * dp }
            if (hits.isNotEmpty()) eventTapped(hits.map { it.second })
        }
        return true
    }

    override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        info.isScrollable = data != null
        if (data != null) {
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_FORWARD)
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_BACKWARD)
            for (id in intArrayOf(R.string.zoom_in, R.string.zoom_out, R.string.auto, R.string.latest, R.string.price_scale)) {
                info.addAction(AccessibilityNodeInfo.AccessibilityAction(id, context.getString(id)))
            }
        }
    }

    override fun performAccessibilityAction(action: Int, arguments: android.os.Bundle?): Boolean {
        if (data != null && (action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD ||
                action == AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD)) {
            moved()
            val delta = if (action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD) 1 else -1
            val index = ((if (cursor < 0) viewport.end else cursor) + delta)
                .coerceIn(0, data!!.bars.lastIndex)
            if (viewport.x(index) !in 0.02..0.98) {
                viewport.pan(.5 - viewport.x(index), 0.0)
                refit()
            }
            reading = true
            inspect(x(index))
            sendAccessibilityEvent(android.view.accessibility.AccessibilityEvent.TYPE_VIEW_SCROLLED)
            return true
        }
        if (data != null) {
            when (action) {
                R.string.zoom_in -> viewport.zoom(1.4, .5)
                R.string.zoom_out -> viewport.zoom(1 / 1.4, .5)
                R.string.auto -> viewport.setAuto(true)
                R.string.latest -> reset()
                R.string.price_scale -> scaleMenu()
                else -> return super.performAccessibilityAction(action, arguments)
            }
            refit()
            return true
        }
        return super.performAccessibilityAction(action, arguments)
    }

    override fun computeScroll() {
        if (scroller.computeScrollOffset()) {
            val offset = scroller.currX
            val before = viewport.back
            viewport.pan((offset - scrollX0).toDouble() / plotWidth, 0.0)
            scrollX0 = offset
            if (before == viewport.back) scroller.forceFinished(true)
            refit()
        }
    }

    fun reset() {
        scroller.forceFinished(true)
        stopReading()
        viewport.reset()
        refit()
    }

    fun restore(saved: Viewport) {
        viewport = saved
        previousAuto = !saved.auto
        refit()
    }

    fun setAuto(enabled: Boolean) {
        viewport.setAuto(enabled)
        refit()
    }

    fun moreAvailable() {
        requestedBefore = null
    }

    /** Older candles could not be loaded. They are asked for again when the user next moves the chart, not whenever a
     * price redraws it. */
    fun moreFailed() { missed = true }

    private fun moved() {
        if (missed) requestedBefore = null
        missed = false
    }

    private fun inspect(at: Float) {
        val history = data ?: return
        val selected = viewport.indexAt((at / plotWidth).toDouble())
        if (selected < 0 || cursor == selected) return
        cursor = selected
        updateReadout(history)
        postInvalidateOnAnimation()
    }

    private fun updateReadout(history: History) {
        val selected = cursor.takeIf { it >= 0 }
        val bar = history.bars[selected ?: history.bars.lastIndex]
        selectedTime = timeLabels.full(bar.time)
        selectedPrice = axisLabel(bar.close)
        readout(history, selected)
        contentDescription = context.getString(R.string.candle_accessibility,
            history.series.instrument.ticker, selectedTime, priceFormat.format(bar.open),
            priceFormat.format(bar.high), priceFormat.format(bar.low), priceFormat.format(bar.close))
    }

    fun back(): Boolean {
        if (gestures.back(reading) != Action.DISMISS) return false
        cancelGesture()
        return stopReading()
    }

    fun stopReading(): Boolean {
        hover = false
        if (!reading) return false
        reading = false
        cursor = -1
        data?.let(::updateReadout)
        postInvalidateOnAnimation()
        return true
    }

    fun setData(snapshot: History?, preferences: ChartOptions = options) {
        val prior = data
        val sameChart = snapshot != null && prior?.series == snapshot.series
        val selected = if (sameChart && cursor >= 0) prior?.bars?.getOrNull(cursor)?.time else null
        if (!sameChart) {
            cancelGesture()
            requestedBefore = null
            missed = false
            if (prior != null) viewport = Viewport()
            reading = false
            cursor = -1
        }
        val unseenTick = prior != null && snapshot != null && options == preferences &&
            viewport.end < snapshot.bars.lastIndex && viewport.end >= 0 &&
            History.sameClosedBars(snapshot.bars, prior.bars) && prior.events === snapshot.events &&
            prior.decimals == snapshot.decimals && prior.zone == snapshot.zone
        data = snapshot
        if (options.countdown != preferences.countdown) priceAxis = 0f
        options = preferences
        if (snapshot == null) {
            visibleEvents = emptyList()
            contentDescription = context.getString(R.string.chart_gestures)
            navigation(true, false)
            invalidate()
            return
        }
        val bars = snapshot.bars
        if (selected != null && prior?.bars !== bars) {
            cursor = bars.binarySearchBy(selected) { it.time }.coerceAtLeast(-1)
            reading = cursor >= 0
        }
        studies.update(bars, options)
        timeLabels.configure(snapshot.zone, snapshot.series.interval.intraday)
        if (!sameChart || prior?.bars?.first()?.time != bars.first().time ||
            prior?.events !== snapshot.events || prior.bars.last().time != bars.last().time) {
            visibleEvents = snapshot.events.mapNotNull { event ->
                Scale.nearestBar(bars, event.time, snapshot.series.interval)?.let { it to event }
            }
        }
        if (!unseenTick) refit()
        updateReadout(snapshot)
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        priceAxis = 0f
        refit()
    }

    private fun refit() {
        val history = data ?: return
        viewport.mode = options.mode
        viewport.inverted = options.inverted
        viewport.scalePriceOnly = options.scalePriceOnly
        viewport.fit(history.bars, studies, legendHeight / plotHeight.toDouble())
        if (height > 0 && width > 0) {
            axisBottom = max(1f, height - max(28 * dp, font * 2.1f))
            volumeTop = if (options.volume && viewport.peakVolume > 0 && axisBottom > 179 * dp)
                axisBottom - (axisBottom * volumeFraction).coerceIn(56 * dp, axisBottom - 123 * dp)
                else axisBottom
            val nextHeight = max(1f, volumeTop - if (volumeTop < axisBottom) 3 * dp else 0f)
            if (plotHeight != nextHeight) {
                plotHeight = nextHeight
                if (legendHeight > 0) viewport.fit(history.bars, studies, legendHeight / plotHeight.toDouble())
            }
            updateScale(history.bars.last())
            plotWidth = max(1f, width - priceAxis)
            updateDates(history.bars)
            if (Build.VERSION.SDK_INT >= 29 && (exclusionWidth != priceAxis || exclusionHeight != height || exclusionViewWidth != width)) {
                exclusionWidth = priceAxis
                exclusionHeight = height
                exclusionViewWidth = width
                val band = min(context.d(200), axisBottom.toInt())
                val top = (axisBottom.toInt() - band) / 2
                val left = if (scaleLeft) 0 else plotWidth.toInt()
                systemGestureExclusionRects = listOf(Rect(left, top, if (scaleLeft) priceAxis.toInt() else width, top + band))
            }
            if (viewport.start < 20 && history.bars.size < History.MAX_BARS &&
                    requestedBefore != history.bars.first().time) {
                requestedBefore = history.bars.first().time
                requestHistory()
            }
        }
        val awayNow = viewport.away
        if (away != awayNow || viewport.auto != previousAuto) {
            away = awayNow
            previousAuto = viewport.auto
            navigation(previousAuto, away)
        }
        postInvalidateOnAnimation()
    }

    private val dates = Array(64) { "" }
    private val timeX = FloatArray(dates.size)
    private val dateX = FloatArray(dates.size)
    private val dateHalf = FloatArray(dates.size)
    private var dateCount = 0
    private val prices = DoubleArray(labels.size)
    private val relative = DecimalFormat("0.00")
    private var priorMode = PriceScaleMode.REGULAR
    private var priorReference = 0.0
    private var countdown = ""
    private val countdownWidth = text.measureText("00:00:00")

    fun countdown(value: String) {
        if (value == countdown) return
        countdown = value
        if (data?.bars?.lastIndex == viewport.end) postInvalidateOnAnimation()
    }

    private fun axisLabel(price: Double): String {
        val value = viewport.axisValue(price)
        return when (viewport.effectiveMode) {
            PriceScaleMode.PERCENT -> (if (value > 0) "+" else "") + relative.format(value) + "%"
            PriceScaleMode.INDEXED_100 -> relative.format(value)
            else -> priceFormat.format(price)
        }
    }

    private var exclusionWidth = 0f
    private var exclusionHeight = 0
    private var exclusionViewWidth = 0
    private var previousClose = Double.NaN
    private var priorHeight = -1f
    private var digits = 0

    private fun updateScale(last: Candle) {
        val mode = viewport.effectiveMode
        val log = viewport.logarithmic
        val low = if (log) ln(viewport.bottom) else viewport.axisValue(viewport.bottom)
        val high = if (log) ln(viewport.top) else viewport.axisValue(viewport.top)
        val countTarget = (plotHeight / max(font * 3f, 42 * dp)).toInt()
        val nextStep = Scale.step(high - low, countTarget)
        val basePrice = ceil(low / nextStep) * nextStep
        val count = (floor((high - basePrice) / nextStep).toInt() + 1).coerceIn(0, labels.size)
        val step = if (log) viewport.bottom * Math.expm1(nextStep) else nextStep
        val places = max(data?.decimals ?: 0, Scale.digits(last.close, step))
        val reference = if (mode == PriceScaleMode.PERCENT || mode == PriceScaleMode.INDEXED_100)
            viewport.referencePrice else 0.0
        if (basePrice == firstPrice && nextStep == tick && last.close == previousClose && mode == priorMode &&
            priorReference == reference && priorHeight == plotHeight && count == labelCount &&
            priceAxis > 0 && places == digits) return
        priorMode = mode
        priorReference = reference
        digits = places
        priceFormat.maximumFractionDigits = places
        priceFormat.minimumFractionDigits = places
        relative.maximumFractionDigits = Scale.digits(100.0, nextStep)
        previousClose = last.close
        priorHeight = plotHeight
        latest = axisLabel(last.close)
        tick = nextStep
        firstPrice = basePrice
        labelCount = count
        var widest = max(text.measureText(latest), if (options.countdown) countdownWidth else 0f)
        for (i in 0 until count) {
            val value = basePrice + tick * i
            val price = if (log) exp(value) else viewport.axisPrice(if (abs(value) < tick * 1e-9) 0.0 else value)
            prices[i] = price
            val label = axisLabel(price)
            labels[i] = label
            widest = max(widest, text.measureText(label))
        }
        priceAxis = min(width * .45f, max(widest + 14 * dp, 56 * dp))
        if (reading && cursor >= 0) selectedPrice = axisLabel(requireNotNull(data).bars[cursor].close)
    }

    private fun x(index: Int): Float = (viewport.x(index) * plotWidth).toFloat()
    private fun y(price: Double): Float = (viewport.y(price) * plotHeight).toFloat()
    private val eventY: Float get() = volumeTop - 13 * dp

    // Viewport caps the span at 2,500. Two more candles can straddle the edges.
    private val upWicks = FloatArray((Viewport.MAX_SPAN + 2) * 4)
    private val downWicks = FloatArray((Viewport.MAX_SPAN + 2) * 4)

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val history = data ?: return
        if (viewport.end < 0 || plotHeight < 2) return
        canvas.withTranslation(origin, 0f) { drawChart(canvas, history) }
    }

    private fun drawChart(canvas: Canvas, history: History) {
        val bars = history.bars
        val start = viewport.start
        val end = viewport.end
        val last = bars.last()
        val lastY = if (end == bars.lastIndex) y(last.close) else Float.NaN
        val lastColor = if (last.close >= last.open) palette.positive else palette.negative
        drawAxes(canvas, bars, start, end, lastY)
        val space = (plotWidth / viewport.span).toFloat()
        val half = max(.55f, (space * .72f).roundToInt() * .5f)
        canvas.withClip(0f, 0f, plotWidth, plotHeight) {
            if (options.candles) {
                block.strokeWidth = max(1f, dp * palette.wick)
                var up = 0
                var down = 0
                for (i in start..end) {
                    val bar = bars[i]
                    val rising = bar.close >= bar.open
                    val buffer = if (rising) upWicks else downWicks
                    val offset = if (rising) up else down
                    val center = x(i).roundToInt().toFloat()
                    buffer[offset] = center
                    buffer[offset + 1] = y(bar.high)
                    buffer[offset + 2] = center
                    buffer[offset + 3] = y(bar.low)
                    if (rising) up += 4 else down += 4
                }
                block.color = palette.positive
                canvas.drawLines(upWicks, 0, up, block)
                block.color = palette.negative
                canvas.drawLines(downWicks, 0, down, block)
                if (space > 1.25f) for (i in start..end) {
                    val bar = bars[i]
                    val center = x(i).roundToInt().toFloat()
                    val open = y(bar.open)
                    val close = y(bar.close)
                    val top = min(open, close)
                    val bottom = max(top + 1, max(open, close))
                    if (palette.colorBlindSafe && bar.close > bar.open) {
                        block.color = palette.base
                        canvas.drawRect(center - half, top, center + half, bottom, block)
                        block.style = Paint.Style.STROKE
                    }
                    block.color = if (bar.close >= bar.open) palette.positive else palette.negative
                    canvas.drawRect(center - half, top, center + half, bottom, block)
                    block.style = Paint.Style.FILL
                }
            } else {
                path.rewind()
                for (i in start..end) {
                    if (i == start) path.moveTo(x(i), y(bars[i].close)) else path.lineTo(x(i), y(bars[i].close))
                }
                stroke.color = palette.text
                stroke.strokeWidth = dp * 1.6f
                canvas.drawPath(path, stroke)
            }
            study(canvas, studies.ema, palette.amber, start, end)
            study(canvas, studies.sma, palette.orchid, start, end)
            if (lastY in 0f..plotHeight) {
                stroke.strokeWidth = max(1f, dp * .5f)
                stroke.color = lastColor
                stroke.pathEffect = dash
                canvas.drawLine(0f, lastY, plotWidth, lastY, stroke)
                stroke.pathEffect = null
            }
            if (options.events) drawEvents(canvas, start, end)
        }
        if (volumeTop < axisBottom) {
            canvas.withClip(0f, volumeTop, plotWidth, axisBottom) {
                for (i in start..end) {
                    val bar = bars[i]
                    val volume = bar.volume ?: continue
                    if (volume <= 0.0) continue
                    val at = x(i).roundToInt().toFloat()
                    block.color = if (bar.close >= bar.open) palette.positive else palette.negative
                    block.alpha = 142
                    val size = (volume / viewport.peakVolume).toFloat() * (axisBottom - volumeTop - 3 * dp)
                    canvas.drawRect(at - half, axisBottom - size, at + half, axisBottom, block)
                }
            }
        }
        val selectionY = if (reading && cursor in start..end) y(bars[cursor].close) else Float.NaN
        val gap = font * (if (countdown.isEmpty()) 1.8f else 2.4f)
        if (lastY in 0f..plotHeight && (selectionY !in 0f..plotHeight || abs(selectionY - lastY) > gap)) {
            axisPrice(canvas, lastY, latest, lastColor, countdown)
        }
        if (reading && cursor in start..end) drawCrosshair(canvas, bars[cursor])
    }

    private fun drawAxes(c: Canvas, bars: List<Candle>, start: Int, end: Int, lastY: Float) {
        block.color = palette.line
        block.strokeWidth = 1f
        val boundary = if (scaleLeft) 0f else plotWidth
        c.drawLine(boundary, 0f, boundary, axisBottom, block)
        c.drawLine(-origin, axisBottom, width - origin, axisBottom, block)
        if (volumeTop < axisBottom) c.drawLine(0f, volumeTop, plotWidth, volumeTop, block)
        text.color = palette.muted
        text.textAlign = Paint.Align.CENTER
        val middle = axisX + priceAxis * .5f
        val latestVisible = lastY in 0f..plotHeight
        val cursorY = if (reading && cursor in start..end) y(bars[cursor].close) else Float.NaN
        block.color = palette.grid
        for (i in 0 until labelCount) {
            val y = y(prices[i])
            if (options.grid) c.drawLine(0f, y, plotWidth, y, block)
            if (y < font * .65f || y > plotHeight - font * .65f ||
                (latestVisible && abs(y - lastY) < font * (if (countdown.isEmpty()) 1.65f else 2.3f)) ||
                (cursorY in 0f..plotHeight && abs(y - cursorY) < font * 1.65f)) continue
            c.drawText(labels[i] ?: continue, middle, y + font * .35f, text)
        }
        c.drawText(when (viewport.effectiveMode) {
            PriceScaleMode.REGULAR -> "REG"
            PriceScaleMode.LOGARITHMIC -> "LOG"
            PriceScaleMode.PERCENT -> "%"
            PriceScaleMode.INDEXED_100 -> "100"
        }, middle, (axisBottom + height) / 2 + font * .35f, text)
        val margin = if (reading) text.measureText(selectedTime) * .5f + 8 * dp else 0f
        val crossX = if (reading && cursor >= 0)
            x(cursor).coerceIn(margin, max(margin, plotWidth - margin)) else -plotWidth
        for (i in 0 until dateCount) {
            if (options.grid) c.drawLine(timeX[i], 0f, timeX[i], axisBottom, block)
            if (abs(crossX - dateX[i]) > margin + dateHalf[i] + dp) {
                c.drawText(dates[i], dateX[i], (axisBottom + height) / 2 + font * .35f, text)
            }
        }
    }

    // Resolve locale and session boundaries once when the viewport changes.
    private fun updateDates(bars: List<Candle>) {
        val start = viewport.start
        val end = viewport.end
        dateCount = 0
        val count = (plotWidth / (font * 4.7f)).toInt().coerceIn(2, dates.size - 1)
        val step = max(1, ceil(viewport.span / count).toInt())
        var i = start + (bars.lastIndex - start) % step
        var rightEdge = 0f
        var previous: Long? = null
        while (i <= end && dateCount < dates.size) {
            val x = x(i)
            val time = timeLabels.short(bars[i].time, bars[start].time, bars[end].time, previous)
            val half = text.measureText(time) * .5f
            val position = x.coerceIn(half, max(half, plotWidth - half))
            if (x in 0f..plotWidth && position - half >= rightEdge) {
                timeX[dateCount] = x
                dateX[dateCount] = position
                dates[dateCount] = time
                dateHalf[dateCount++] = half
                previous = bars[i].time
                rightEdge = position + half + 12 * dp
            }
            i += step
        }
    }

    private fun study(c: Canvas, values: DoubleArray, color: Int, start: Int, end: Int) {
        if (values.isEmpty()) return
        var any = false
        path.rewind()
        for (i in start..end) {
            val price = values[i]
            if (!price.isFinite() || viewport.logarithmic && price <= 0) continue
            if (any) path.lineTo(x(i), y(price)) else path.moveTo(x(i), y(price))
            any = true
        }
        stroke.strokeWidth = dp * 1.35f
        stroke.color = color
        c.drawPath(path, stroke)
    }

    private fun drawEvents(c: Canvas, start: Int, end: Int) {
        var prior = -100f * dp
        val radius = 8 * dp
        stroke.strokeWidth = max(1f, .78f * dp)
        for (j in visibleEvents.indices) {
            val (index, event) = visibleEvents[j]
            if (index < start) continue
            if (index > end) break
            val at = x(index)
            if (at - prior < dp * 19) continue
            prior = at
            val (mark, color) = when (event.kind) {
                MarketEvent.Kind.DIVIDEND -> dividend
                MarketEvent.Kind.SPLIT -> split
                MarketEvent.Kind.EARNINGS -> earnings
            }
            block.color = palette.base
            stroke.color = color
            text.color = color
            if (event.kind == MarketEvent.Kind.EARNINGS) {
                bounds.set(at - radius, eventY - radius, at + radius, eventY + radius)
                c.drawRoundRect(bounds, 3 * dp, 3 * dp, block)
                c.drawRoundRect(bounds, 3 * dp, 3 * dp, stroke)
            } else {
                c.drawCircle(at, eventY, radius, block)
                c.drawCircle(at, eventY, radius, stroke)
            }
            c.drawText(mark, at, eventY + font * .35f, text)
        }
    }

    private val dividend = "D" to palette.orchid
    private val split = "S" to palette.amber
    private val earnings = "E" to palette.positive

    private fun axisPrice(canvas: Canvas, y: Float, value: String, color: Int, second: String = "") {
        val extra = if (second.isEmpty()) 0f else font * .58f
        val half = min(plotHeight * .5f, font * .84f + extra)
        val center = y.coerceIn(half, max(half, plotHeight - half))
        bounds.set(axisX + dp, center - half, axisX + priceAxis - dp, center + half)
        block.color = color
        text.color = palette.inverseText
        text.textAlign = Paint.Align.CENTER
        canvas.drawRoundRect(bounds, 3 * dp, 3 * dp, block)
        val available = bounds.width() - 4 * dp
        text.textScaleX = (available / text.measureText(value)).coerceIn(.1f, 1f)
        canvas.drawText(value, bounds.centerX(), center + font * .35f - extra, text)
        text.textScaleX = 1f
        if (second.isNotEmpty()) {
            text.textScaleX = (available / countdownWidth).coerceIn(.1f, 1f)
            canvas.drawText(second, bounds.centerX(), center + font * .35f + extra, text)
            text.textScaleX = 1f
        }
    }

    private fun drawCrosshair(c: Canvas, bar: Candle) {
        val x = x(cursor)
        val y = y(bar.close)
        stroke.color = palette.muted
        stroke.strokeWidth = max(dp * .65f, 1f)
        stroke.pathEffect = dash
        c.drawLine(x, 0f, x, axisBottom, stroke)
        if (y in 0f..plotHeight) c.drawLine(0f, y, plotWidth, y, stroke)
        stroke.pathEffect = null
        if (y in 0f..plotHeight) {
            block.color = palette.text
            c.drawCircle(x, y, 3.5f * dp, block)
            axisPrice(c, y, selectedPrice, palette.text)
        }
        val half = min(plotWidth * .5f, text.measureText(selectedTime) / 2 + 8 * dp)
        val center = x.coerceIn(half, max(half, plotWidth - half))
        bounds.set(center - half, axisBottom + dp, center + half, height - dp)
        block.color = palette.text
        c.drawRoundRect(bounds, 4 * dp, 4 * dp, block)
        text.color = palette.inverseText
        c.drawText(selectedTime, center, bounds.centerY() + font * .35f, text)
    }
}
