package com.sublogik.localcharts.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Shader
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import androidx.core.graphics.ColorUtils
import androidx.core.view.isVisible
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.MarketDay
import com.sublogik.localcharts.model.Series
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlin.math.max
import kotlin.math.min

internal fun Instrument.intraday() = Series(this, Interval.FIVE)

/** Miniatures cannot show a cached chart's full warning banner. Never silently
 * reuse it for a current price, a different market, or another session. */
internal fun QuoteState.previewHistory(): History? {
    if (!series.instrument.charted || !series.interval.offered(series.instrument)) return null
    if (problem != null || hours != null && hours != series.shown) return null
    val eligible = when (status) {
        QuoteState.Status.STREAMING -> if (series.instrument.linked) note?.say == Say.LIVE else note == null
        QuoteState.Status.DELAYED -> series.instrument.direct && note == null
        QuoteState.Status.LATE -> series.instrument.linked && note?.say == Say.DELAYED
        else -> false
    }
    return history?.takeIf { eligible && it.series == series && it.bars.last().time <= it.asOf }
}

/** Candles of the PC that are not kept current now, but of which it is known when they were. Only for a place
 * that says so beside them, with [summary]. */
internal fun QuoteState.datedHistory(): History? {
    if (!series.instrument.linked || status != QuoteState.Status.QUIET || note?.at == null) return null
    if (problem != null || hours != null && hours != series.shown) return null
    return history?.takeIf { it.series == series && it.bars.last().time <= it.asOf }
}

internal fun QuoteState.day(): MarketDay? = (previewHistory() ?: datedHistory())?.let(MarketDay::of)

internal fun Context.summary(state: QuoteState?): String = when {
    state == null -> getString(R.string.loading)
    state.hours != null && state.hours != state.series.shown -> getString(R.string.layout_pick_hours)
    state.note != null -> words(state.note)
    state.problem != null -> getString(state.errorLabel())
    state.status == QuoteState.Status.STREAMING -> getString(R.string.streaming)
    state.status == QuoteState.Status.DELAYED -> getString(R.string.delayed)
    state.status == QuoteState.Status.REFRESHING -> getString(R.string.refreshing)
    state.history != null -> getString(R.string.offline_preview)
    else -> getString(R.string.loading)
}

internal fun Context.date(day: MarketDay): String {
    val locale = resources.configuration.locales[0]
    val fields = if (day.date.year == java.time.LocalDate.now().year) "MMMd" else "yMMMd"
    val pattern = android.text.format.DateFormat.getBestDateTimePattern(locale, fields)
    return day.date.format(DateTimeFormatter.ofPattern(pattern, locale))
}

internal class Spark @JvmOverloads constructor(context: Context, private val detailed: Boolean = false) : View(context) {
    private var path: SparkPath? = null

    init { importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO }

    fun show(value: MarketDay?, exchange: String = "UTC") {
        if (value == null && path == null) return
        val chart = path ?: SparkPath(context, detailed).also { path = it }
        chart.show(value, width, height, exchange)
        invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        path?.resize(w, h)
    }

    override fun onDraw(canvas: Canvas) { path?.draw(canvas) }
}

/** The same prepared path draws in a single recycled list row and a larger chart.
 * No geometry, label formatting, or gradient allocation while scrolling. */
internal class SparkPath(private val context: Context, private val detailed: Boolean = false) {
    private var width = 0
    private var height = 0
    private val colors = context.palette
    private val dp = context.dp
    private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = (if (detailed) 1.8f else 1.5f) * dp
        strokeJoin = Paint.Join.ROUND
    }
    private val fill = Paint()
    private val guide = Paint().apply {
        color = colors.line
        strokeWidth = max(1f, dp * .7f)
    }
    private val volume = Paint(guide).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2.5f * dp
    }
    private val baseline = Paint().apply {
        color = ColorUtils.setAlphaComponent(colors.muted, 130)
        pathEffect = DashPathEffect(floatArrayOf(dp * 3, dp * 4), 0f)
    }
    private val label = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = context.inter()
        color = colors.muted
        textSize = android.util.TypedValue.applyDimension(android.util.TypedValue.COMPLEX_UNIT_SP,
            11f, context.resources.displayMetrics)
        fontFeatureSettings = "tnum"
    }
    private val curve = Path()
    private val shade = Path()
    private val volumes = Path()
    private var day: MarketDay? = null
    private var zone = "UTC"
    private var lastX = 0f
    private var lastY = 0f
    private var floor = 0f
    private var reference = Float.NaN
    private val ticks = ArrayList<Pair<Float, String>>(4)

    fun show(value: MarketDay?, w: Int, h: Int, exchange: String = "UTC") {
        if (value === day && zone == exchange && width == w && height == h) return
        day = value
        zone = exchange
        resize(w, h)
    }

    fun resize(w: Int, h: Int) {
        width = w
        height = h
        prepare()
    }

    private fun prepare() {
        val sample = day ?: return
        if (width == 0 || height == 0) return
        val bars = sample.bars
        val inset = if (detailed) dp * 9 else dp * 2
        val width = width - 2 * inset
        floor = height - if (detailed) label.textSize + dp * 8 else 0f
        val low = bars.minOf { it.close }
        val high = bars.maxOf { it.close }
        val span = high - low
        fun y(price: Double) = if (span == 0.0) floor / 2 else
            inset + ((high - price) / span).toFloat() * (floor - 2 * inset)
        val start = bars.first().time
        val elapsed = (bars.last().time - start).coerceAtLeast(1L)
        fun x(time: Long) = inset + width * ((time - start).toDouble() / elapsed).toFloat()
        reference = sample.previous?.takeIf { it in low..high }?.let(::y) ?: Float.NaN
        val ink = colors.movement(sample.change)
        line.color = ink
        fill.shader = LinearGradient(0f, 0f, 0f, floor.coerceAtLeast(1f),
            ColorUtils.setAlphaComponent(ink, if (detailed) 90 else 65), ink and 0xffffff, Shader.TileMode.CLAMP)
        curve.rewind()
        volumes.rewind()
        val peak = if (detailed) bars.maxOf { it.volume ?: 0.0 } else 0.0
        for ((i, bar) in bars.withIndex()) {
            lastX = x(bar.time)
            lastY = y(bar.close)
            if (i == 0) curve.moveTo(lastX, lastY) else curve.lineTo(lastX, lastY)
            if (peak > 0 && bar.volume != null) {
                volumes.moveTo(lastX, floor)
                volumes.lineTo(lastX, floor * (1 - .18f * (bar.volume / peak).toFloat()))
            }
        }
        shade.set(curve)
        shade.lineTo(lastX, floor)
        shade.lineTo(inset, floor)
        shade.close()
        ticks.clear()
        if (!detailed) return
        val clock = DateTimeFormatter.ofPattern("HH:mm", context.resources.configuration.locales[0]).withZone(ZoneId.of(zone))
        val count = min(4, min(bars.size, (width / (label.measureText("00:00") + 12 * dp)).toInt()))
        for (i in 0 until count) {
            val at = bars[i * bars.size / count].time
            val text = clock.format(Instant.ofEpochSecond(at))
            val pos = x(at)
            if (pos + label.measureText(text) <= this.width &&
                (ticks.isEmpty() || pos - ticks.last().first > label.measureText(text) + 8 * dp)) ticks.add(pos to text)
        }
    }

    fun draw(canvas: Canvas) {
        val sample = day ?: return
        if (detailed) {
            for (i in ticks.indices) {
                val (x, text) = ticks[i]
                canvas.drawLine(x, 0f, x, floor, guide)
                canvas.drawText(text, x, height - label.descent(), label)
            }
            canvas.drawPath(volumes, volume)
            if (reference.isFinite()) canvas.drawLine(0f, reference, width.toFloat(), reference, baseline)
        }
        canvas.drawPath(shade, fill)
        canvas.drawPath(curve, line)
        if (detailed || sample.bars.size == 1) {
            line.style = Paint.Style.FILL
            line.alpha = 55
            canvas.drawCircle(lastX, lastY, 8 * dp, line)
            line.alpha = 255
            canvas.drawCircle(lastX, lastY, 3.5f * dp, line)
            line.style = Paint.Style.STROKE
        }
    }
}

/** The larger intraday plot is shared by Home and the best search result. */
internal class Overview @JvmOverloads constructor(context: Context, compact: Boolean = false) : LinearLayout(context) {
    private val colors = context.palette
    private val format by lazy { QuoteText() }
    private val size = if (compact) 28 else 36
    private val price = context.label(size = size).apply {
        typeface = context.inter(strong = true)
        letterSpacing = -.04f
        gravity = Gravity.START or Gravity.CENTER_VERTICAL
        fit(13, size)
    }
    private val change = context.label(size = 14, strong = true).fit(10, 14)
    private val plot = Spark(context, detailed = true)
    private val detail = context.label(size = 12, color = colors.muted)
    private val empty = context.label(size = 14, color = colors.muted).apply {
        gravity = Gravity.CENTER
        // Keep the scroll position stable as the first price arrives.
        minimumHeight = context.d(if (compact) 165 else 197)
        pad(6, 8)
    }

    init {
        orientation = VERTICAL
        append(context.box().apply {
            addView(price, LayoutParams(0, context.d(size + 11), 1f))
            addView(change, LayoutParams(0, context.d(size + 11), 1f))
        })
        addView(plot, LayoutParams(-1, context.d(if (compact) 104 else 128)))
        append(empty)
        append(detail.apply { pad(0, 4) })
        bind(null)
    }

    fun bind(state: QuoteState?) {
        val day = state?.day()
        val history = state?.history
        val hasData = day != null && history != null
        (price.parent as View).isVisible = hasData
        plot.isVisible = hasData
        empty.isVisible = !hasData
        detail.isVisible = hasData
        if (day == null || history == null) {
            plot.show(null)
            empty.text = if (history != null && state?.note == null && state?.problem == null)
                context.getString(R.string.no_data) else context.summary(state)
            return
        }
        format.decimals = history.decimals
        price.text = format.price(day.last)
        change.text = if (day.change != null && day.percent != null)
            context.getString(R.string.format_change, format.price(day.change, true), format.percent(day.percent)) else ""
        change.setTextColor(colors.movement(day.change))
        plot.show(day, history.zone)
        detail.text = listOf(history.currency, context.date(day), context.summary(state)).filter { it.isNotBlank() }.joinToString(" · ")
    }
}
