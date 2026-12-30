package com.sublogik.localcharts.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.text.TextPaint
import android.text.TextUtils
import android.util.TypedValue
import android.view.View
import android.view.accessibility.AccessibilityNodeInfo
import androidx.core.graphics.ColorUtils
import androidx.core.graphics.withTranslation
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.WatchAppearance
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.MarketDay
import kotlin.math.max
import kotlin.math.roundToInt

private val defaultAppearance = WatchAppearance()

/** One recycled view and one TalkBack target per listing. Measure and format on a
 * binding or width change. Scrolling itself only paints the prepared fields. */
internal class MarketRow(context: Context) : View(context) {
    private val colors = context.palette
    private val dp = context.dp
    private val scale = resources.configuration.fontScale
    private val format by lazy { QuoteText() }
    private var plot: SparkPath? = null
    private val badge = Paint(Paint.ANTI_ALIAS_FLAG)
    private val check = Path()
    private val box = RectF()
    private val pill = RectF()
    private fun sp(size: Int) = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP,
        size.toFloat(), resources.displayMetrics)
    private fun ink(size: Int, color: Int, bold: Boolean = false) = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = sp(size)
        this.color = color
        typeface = context.inter(bold)
        fontFeatureSettings = "tnum"
    }
    private val letter = ink(18, colors.markInk, bold = true).apply {
        textAlign = Paint.Align.CENTER
        textSize = textSize.coerceAtMost(23 * dp)
    }
    private val title = ink(16, colors.text, true)
    private val detail = ink(12, colors.muted)
    private val clock = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = colors.muted
        strokeWidth = (.78f * dp).coerceAtLeast(1f)
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
    }
    private var delayed = false
    private var clockX = 0f
    private val price = ink(16, colors.text, true).apply { textAlign = Paint.Align.RIGHT }
    private val change = ink(14, colors.muted, true).apply { textAlign = Paint.Align.CENTER }
    private var appearance = defaultAppearance
    private val centerX = 33 * dp
    private val column get() = if (choosing || appearance.logos) 59 * dp else 16 * dp
    private val gap = 3 * dp
    private val titleHeight = title.descent() - title.ascent()
    private val detailHeight = detail.descent() - detail.ascent()
    private val stackPillHeight = 26 * dp
    private val stackGap = 2 * dp
    private val stackPriceHeight get() = if (appearance.names) max(stackPillHeight, titleHeight) else titleHeight
    private fun narrow(w: Int) = scale > 1.14f || w < 370 * dp
    private fun stacked(w: Int) = appearance.last && appearance.change && narrow(w)
    private var priceX = 0f
    private var priceY = 0f
    private var traceX = 0f
    private var traceWidth = 0
    private val traceHeight = context.d(32)
    private var initial = ""
    private var ticker = ""
    private var subtitle = ""
    private var caption = ""
    private var noticeWidth = 0f
    private var last = ""
    private var delta = ""
    private var day: MarketDay? = null
    private var choosing = false
    private var checked = false
    private var mark = 0
    private var tint = 0
    var item: Instrument? = null
        private set

    init { importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val w = MeasureSpec.getSize(widthMeasureSpec)
        // A date or warning can still need two lines in compact mode. Neither the
        // arrival of a quote nor a missing previous close may resize a recycled row.
        val labels = titleHeight + gap + detailHeight
        val identity = if (appearance.names) max(61 * dp, labels + 13 * dp)
            else max(48 * dp, labels + 6 * dp)
        val figures = if (stacked(w)) stackPriceHeight + stackGap + stackPillHeight + 6 * dp else 0f
        setMeasuredDimension(w, resolveSize(max(identity, figures).roundToInt(), heightMeasureSpec))
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) = prepare(w, h)

    fun bind(
        symbol: Instrument, name: String?, state: QuoteState?, fallback: String = feedLabel(symbol.feed),
        selecting: Boolean = false, selected: Boolean = false, appearance: WatchAppearance = defaultAppearance,
        snapshot: Boolean = false
    ) {
        item = symbol
        if (this.appearance != appearance) {
            this.appearance = appearance
            requestLayout()
        }
        choosing = selecting
        checked = selected
        if (appearance.logos && !choosing) {
            mark = colors.markColor(symbol.ticker)
            initial = monogram(symbol.ticker)
        }
        val match = state?.takeIf { it.series.instrument == symbol && it.series.interval == com.sublogik.localcharts.model.Interval.FIVE }
        val history = match?.history?.takeIf { it.series == match.series }
        val value = match?.day()
        day = value
        // A completed scan is a snapshot even if the provider streamed that candle.
        val stamp = if (snapshot && value != null && history != null)
            moment(history.bars.last().time * 1000L) else null
        val why = if (stamp != null && match?.status == QuoteState.Status.STREAMING)
            context.getString(R.string.say_last, stamp) else match?.let { context.summary(it) }
        delayed = value != null && (match.status == QuoteState.Status.DELAYED || match.status == QuoteState.Status.LATE)
        val notice = when {
            !symbol.charted -> context.getString(R.string.symbol_unavailable)
            stamp != null -> listOfNotNull(history?.currency?.takeIf { it.isNotBlank() }, stamp).joinToString(" · ")
            value != null && match.datedHistory() != null -> why
            value?.earlier == true -> context.date(value)
            match?.note != null && match.note.say != Say.LIVE -> why
            value == null && match != null && (match.problem != null || match.history != null ||
                match.hours != null || match.status != QuoteState.Status.LOADING) -> why
            else -> null
        }
        // Keep the full description for TalkBack even when ordinary names are hidden.
        val description = notice ?: if (why != null && (value == null || match.note != null)) why
            else name ?: history?.name ?: fallback
        caption = if (appearance.names) description else notice.orEmpty()
        noticeWidth = if (notice != null) detail.measureText(notice) else 0f
        if (value != null) format.decimals = history?.decimals
        last = if (value == null) "" else format.price(value.last)
        delta = value?.percent?.let { context.getString(R.string.format_percent, format.percent(it)) }.orEmpty()
        change.color = colors.movement(value?.percent)
        tint = ColorUtils.blendARGB(colors.base, change.color, .13f)
        contentDescription = buildString {
            append(symbol.ticker)
            append(", ")
            append(description)
            if (description != fallback) append(", ").append(fallback)
            if (value != null) {
                append(", ").append(last)
                if (!history?.currency.isNullOrEmpty()) append(" ").append(history?.currency)
                if (delta.isNotEmpty()) append(", ").append(delta)
                if (why != null && why != description) append(", ").append(why)
            }
        }
        prepare(width, height)
        invalidate()
    }

    private fun fit(pen: Paint, text: String, maximum: Float, size: Int) {
        pen.textSize = sp(size)
        val need = pen.measureText(text)
        if (need > maximum) pen.textSize *= (maximum / need).coerceAtLeast(.01f)
    }

    private fun prepare(w: Int, h: Int) {
        val symbol = item ?: return
        if (w == 0 || h == 0) return
        val middle = h * .5f
        val right = w - 16 * dp
        val captionGap = 7 * dp
        val clockSpace = if (delayed) 16 * dp else 0f
        val sample = day
        val tight = narrow(w)
        val vertical = stacked(w)
        // Slots depend on the settings, never on the digits or whether the previous
        // close has arrived. When both are stacked the price sits above the pill.
        val room = (right - column - captionGap - 48 * dp).coerceAtLeast(0f)
        val priceWidth = if (!appearance.last) 0f else if (tight) minOf(100 * dp, room) else 76 * dp
        val deltaWidth = if (!appearance.change) 0f else if (tight) minOf(94 * dp, room) else 70 * dp
        val between = if (!tight && appearance.change) 8 * dp else 0f
        priceX = if (vertical || !appearance.change) right else right - deltaWidth - between
        priceY = if (vertical) middle - (stackPillHeight + stackGap) * .5f else middle
        val bottom = if (vertical) middle + (stackPriceHeight + stackGap) * .5f else middle
        val half = if (tight) stackPillHeight * .5f else 15 * dp
        pill.set(right - deltaWidth, bottom - half, right, bottom + half)
        if (appearance.last && last.isNotEmpty()) fit(price, last, priceWidth - 4 * dp, 16)
        if (appearance.change && delta.isNotEmpty()) {
            fit(change, delta, deltaWidth - 8 * dp, 14)
            change.textSize = change.textSize.coerceAtMost(19 * dp)
        }
        var end = right - if (vertical) max(priceWidth, deltaWidth) else priceWidth + deltaWidth + between
        traceWidth = 0
        if (appearance.sparks && !choosing && sample != null) {
            // Give a stale date or a warning priority over the optional miniature.
            val identity = max(title.measureText(symbol.ticker) + clockSpace, noticeWidth) + captionGap
            val space = end - column - max(84 * dp, identity)
            if (space >= 50 * dp) {
                traceWidth = space.toInt().coerceAtMost(context.d(66))
                traceX = end - traceWidth
                end = traceX
                val chart = plot ?: SparkPath(context).also { plot = it }
                chart.show(sample, traceWidth, traceHeight)
            }
        }
        if (traceWidth == 0) plot?.show(null, 0, 0)
        val available = (end - column - captionGap).coerceAtLeast(0f)
        fun short(text: String, paint: TextPaint, room: Float = available) = if (paint.measureText(text) <= room) text
            else TextUtils.ellipsize(text, paint, room, TextUtils.TruncateAt.END).toString()
        ticker = short(symbol.ticker, title, (available - clockSpace).coerceAtLeast(0f))
        if (delayed) clockX = column + title.measureText(ticker) + 10 * dp
        // A row without a quote can use the empty number columns to explain why.
        subtitle = short(caption, detail, if (sample == null) (right - column).coerceAtLeast(0f) else available)
        if (choosing) {
            box.set(centerX - 10 * dp, middle - 10 * dp, centerX + 10 * dp, middle + 10 * dp)
            check.rewind()
            check.moveTo(centerX - 6 * dp, middle)
            check.lineTo(centerX - 2 * dp, middle + 4 * dp)
            check.lineTo(centerX + 6 * dp, middle - 5 * dp)
        }
    }

    override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        info.isSelected = checked
        if (choosing) {
            info.className = android.widget.CheckBox::class.java.name
            info.isCheckable = true
            @Suppress("DEPRECATION") // The three-state accessibility API starts at API 36.
            info.isChecked = checked
        }
    }

    private fun Paint.baseline(middle: Float) = middle - (ascent() + descent()) * .5f

    override fun onDraw(canvas: Canvas) {
        val middle = height * .5f
        if (checked) canvas.drawColor(colors.fill)
        if (choosing) {
            badge.style = Paint.Style.STROKE
            badge.strokeWidth = 1.25f * dp
            badge.color = if (checked) colors.text else colors.muted
            canvas.drawRoundRect(box, 4 * dp, 4 * dp, badge)
            if (checked) canvas.drawPath(check, badge)
        } else if (appearance.logos) {
            badge.style = Paint.Style.FILL
            badge.color = mark
            canvas.drawCircle(centerX, middle, 17 * dp, badge)
            canvas.drawText(initial, centerX, letter.baseline(middle), letter)
        }
        val y = if (subtitle.isEmpty()) middle else middle - (gap + detailHeight) * .5f
        canvas.drawText(ticker, column, title.baseline(y), title)
        if (delayed) {
            canvas.drawCircle(clockX, y, 5 * dp, clock)
            canvas.drawLine(clockX, y, clockX, y - 3 * dp, clock)
            canvas.drawLine(clockX, y, clockX + 2 * dp, y + dp, clock)
        }
        if (subtitle.isNotEmpty()) {
            val line = middle + (titleHeight + gap) * .5f
            canvas.drawText(subtitle, column, detail.baseline(line), detail)
        }
        if (day == null) return
        if (traceWidth > 0) {
            canvas.withTranslation(traceX, middle - traceHeight * .5f) { plot?.draw(canvas) }
        }
        if (appearance.last) canvas.drawText(last, priceX, price.baseline(priceY), price)
        if (appearance.change && delta.isNotEmpty()) {
            badge.style = Paint.Style.FILL
            badge.color = tint
            canvas.drawRoundRect(pill, 7 * dp, 7 * dp, badge)
            canvas.drawText(delta, pill.centerX(), change.baseline(pill.centerY()), change)
        }
    }
}
