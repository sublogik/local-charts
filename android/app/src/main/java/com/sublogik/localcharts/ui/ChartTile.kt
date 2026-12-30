package com.sublogik.localcharts.ui

import android.content.Context
import androidx.core.graphics.withClip
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.ChartOptions
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.LayoutSlot
import com.sublogik.localcharts.model.Studies
import com.sublogik.localcharts.model.changeReference
import com.sublogik.localcharts.model.changeSpan
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** The compact grid only draws recent candles that fit. Opening the chart
 * reuses its stream and provides the full chart controls. */
internal class MiniChart @JvmOverloads constructor(context: Context, private val options: ChartOptions = ChartOptions()) : View(context) {
    private val palette = context.palette
    private val pen = Paint(Paint.ANTI_ALIAS_FLAG)
    private val path = Path()
    private val dp = context.dp
    private val studies = Studies()
    private val guide = Paint().apply {
        strokeWidth = max(dp, 1f)
        pathEffect = android.graphics.DashPathEffect(floatArrayOf(3 * dp, 3 * dp), 0f)
    }
    var history: History? = null
        set(value) {
            if (field === value) return
            field = value
            studies.update(value?.bars.orEmpty(), options)
            postInvalidateOnAnimation()
        }

    override fun onDraw(canvas: Canvas) {
        val bars = history?.bars ?: return
        val count = min(bars.size, (width / (3.5f * dp)).roundToInt().coerceIn(20, 110))
        val first = bars.size - count
        var low = Double.POSITIVE_INFINITY
        var high = Double.NEGATIVE_INFINITY
        var peak = 0.0
        for (i in first..bars.lastIndex) {
            val bar = bars[i]
            low = min(low, if (options.candles) bar.low else bar.close)
            high = max(high, if (options.candles) bar.high else bar.close)
            if (!options.scalePriceOnly) {
                studies.ema.getOrNull(i)?.takeIf(Double::isFinite)?.let { low = min(low, it); high = max(high, it) }
                studies.sma.getOrNull(i)?.takeIf(Double::isFinite)?.let { low = min(low, it); high = max(high, it) }
            }
            peak = max(peak, bar.volume ?: 0.0)
        }
        val volume = if (options.volume && peak > 0) height * .19f else 0f
        val step = width.toFloat() / count
        val half = (step * .35f).coerceIn(.55f, dp * 6)
        val h = (height - volume - 10 * dp).coerceAtLeast(1f)
        val log = options.mode == com.sublogik.localcharts.model.PriceScaleMode.LOGARITHMIC && low > 0
        fun project(value: Double) = if (log) kotlin.math.ln(value) else value
        val top = project(high)
        val span = top - project(low)
        fun y(price: Double): Float {
            val distance = if (span <= 0) .5 else (top - project(price)) / span
            return dp * 4 + h * (if (options.inverted) 1 - distance else distance).toFloat()
        }
        path.rewind()
        pen.style = Paint.Style.FILL
        pen.strokeWidth = max(dp * palette.wick, 1f)
        for (i in first..bars.lastIndex) {
            val bar = bars[i]
            val x = step * (i - first + .5f)
            pen.color = if (bar.close >= bar.open) palette.positive else palette.negative
            val close = y(bar.close)
            if (options.candles) {
                canvas.drawLine(x, y(bar.high), x, y(bar.low), pen)
                val open = y(bar.open)
                if (palette.colorBlindSafe && bar.close > bar.open) {
                    pen.color = palette.base
                    canvas.drawRect(x - half, min(close, open), x + half, max(close, open), pen)
                    pen.color = palette.positive
                    pen.style = Paint.Style.STROKE
                }
                canvas.drawRect(x - half, min(open, close), x + half, max(min(open, close) + 1, max(open, close)), pen)
                pen.style = Paint.Style.FILL
            } else if (i == first) path.moveTo(x, close) else path.lineTo(x, close)
            if (volume > 0 && bar.volume != null) {
                pen.alpha = 133
                canvas.drawRect(x - half, height - (volume * bar.volume / peak).toFloat(), x + half, height.toFloat(), pen)
            }
        }
        if (!options.candles) {
            pen.color = if (bars.last().close >= bars[first].close) palette.positive else palette.negative
            pen.strokeWidth = 1.5f * dp
            pen.style = Paint.Style.STROKE
            if (count == 1) canvas.drawPoint(width / 2f, y(bars.last().close), pen) else canvas.drawPath(path, pen)
        }
        fun study(values: DoubleArray, color: Int) {
            if (values.isEmpty()) return
            pen.color = color
            pen.strokeWidth = max(1f, dp)
            pen.style = Paint.Style.STROKE
            path.rewind()
            var point = false
            for (i in first..bars.lastIndex) {
                if (!values[i].isFinite() || (log && values[i] <= 0)) {
                    point = false
                    continue
                }
                val x = step * (i - first + .5f)
                if (!point) path.moveTo(x, y(values[i])) else path.lineTo(x, y(values[i]))
                point = true
            }
            canvas.drawPath(path, pen)
        }
        canvas.withClip(0f, 0f, width.toFloat(), height - volume) {
            study(studies.ema, palette.amber)
            study(studies.sma, palette.orchid)
            val last = bars.last()
            guide.color = if (last.close >= last.open) palette.positive else palette.negative
            guide.alpha = 124
            val at = y(last.close)
            canvas.drawLine(0f, at, width.toFloat(), at, guide)
        }
    }
}

internal class ChartTile(
    private val host: Context, val slot: LayoutSlot, options: ChartOptions,
    click: () -> Unit, longPress: () -> Unit
) {
    private val palette = host.palette
    private val format = QuoteText()
    private val label = host.label(slot.instrument.ticker, 16, strong = true)
    private val venue = host.label(size = 12, color = palette.muted)
    private var shown = slot.series?.shown ?: slot.hours
    private val plot = MiniChart(host, options)
    private val quote = host.label(size = 15, strong = true)
    private val delta = host.label(size = 13)
    private val progress = host.label(size = 12, color = palette.muted).apply {
        maxLines = 2
        ellipsize = TextUtils.TruncateAt.END
    }
    private val message = host.label(size = 14, color = palette.muted)
    private val mark = host.label(size = 16, strong = true)
    val root = host.box(true)

    private fun showHours(hours: Hours?) {
        shown = hours
        val session = if (!slot.supportsSession) "" else hours?.let(host::label) ?: slot.session
        venue.text = listOf(feedLabel(slot.instrument.feed), slot.period, session).filter(String::isNotBlank)
            .joinToString(" · ")
    }

    init {
        with(host) {
            showHours(shown)
            venue.setPadding(0, d(3), 0, d(6))
            listOf(label, venue, quote, delta).forEach {
                it.setSingleLine()
                it.ellipsize = TextUtils.TruncateAt.END
            }
            root.pad(10, 9)
            root.append(box().apply { append(label, 1f); append(mark) })
            root.append(venue)
            root.append(box().apply {
                append(quote, 1f)
                append(delta.apply { setPadding(d(3), 0, 0, 0) })
            })
            root.addView(FrameLayout(host).apply {
                addView(plot, FrameLayout.LayoutParams(-1, -1))
                message.gravity = Gravity.CENTER
                addView(message, FrameLayout.LayoutParams(-1, -1))
            }, LinearLayout.LayoutParams(-1, d(78), 1f))
            progress.setPadding(0, d(4), 0, 0)
            root.append(progress)
            message.setText(when {
                !slot.instrument.charted -> R.string.open_another
                slot.interval?.offered(slot.instrument) != true -> R.string.layout_pick_time
                slot.series == null -> R.string.layout_pick_hours
                else -> R.string.loading
            })
            root.action(click = click)
            root.setOnLongClickListener { longPress(); true }
        }
    }

    fun selection(selecting: Boolean, selected: Boolean) {
        root.isSelected = selected
        mark.visibility = if (selecting) View.VISIBLE else View.GONE
        mark.setCompoundDrawablesWithIntrinsicBounds(0, 0,
            if (selected) R.drawable.lc_check else R.drawable.lc_unchecked, 0)
        mark.compoundDrawableTintList = android.content.res.ColorStateList.valueOf(if (selected) palette.text else palette.muted)
        (root.parent as? View)?.setBackgroundColor(if (selected) palette.fill else palette.base)
    }

    fun update(state: QuoteState) {
        if (slot.series?.key != state.series.key) return
        val hours = state.hours ?: state.series.shown
        if (hours != shown) showHours(hours)
        val history = state.history?.takeIf { it.series.key == state.series.key }
        val note = state.note
        if (history == null) {
            message.text = if (note == null) host.getString(state.errorLabel()) else host.words(note)
            message.setTextColor(if (note == null || note.waits) palette.muted else host.palette.color(note))
            quote.text = ""
            delta.text = ""
            plot.history = null
            progress.text = ""
            message.visibility = View.VISIBLE
            return
        }
        format.decimals = history.decimals
        message.visibility = View.GONE
        plot.history = history
        val last = history.bars.last()
        val percent = history.changeReference(hours = hours)?.let { (last.close - it) / kotlin.math.abs(it) * 100 }
            ?.takeIf(Double::isFinite)
        quote.text = format.price(last.close)
        delta.text = percent?.let {
            listOfNotNull(history.changeSpan(), host.getString(R.string.format_percent, format.percent(it))).joinToString(" ")
        }.orEmpty()
        delta.setTextColor(palette.movement(percent))
        if (note != null) {
            progress.text = host.words(note)
            progress.setTextColor(host.palette.color(note))
            return
        }
        progress.setText(when (state.status) {
            QuoteState.Status.STREAMING -> R.string.streaming
            QuoteState.Status.DELAYED -> R.string.delayed
            QuoteState.Status.OFFLINE -> R.string.offline_preview
            else -> R.string.refreshing
        })
        progress.setTextColor(when (state.status) {
            QuoteState.Status.OFFLINE, QuoteState.Status.SAVED -> palette.amber
            QuoteState.Status.STREAMING -> palette.success
            else -> palette.muted
        })
    }
}
