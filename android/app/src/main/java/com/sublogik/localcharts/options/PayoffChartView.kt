package com.sublogik.localcharts.options

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.view.MotionEvent
import android.view.View
import androidx.core.graphics.ColorUtils
import com.sublogik.localcharts.R
import com.sublogik.localcharts.ui.dp
import com.sublogik.localcharts.ui.inter
import com.sublogik.localcharts.ui.palette
import java.util.Locale
import kotlin.math.abs
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.min

/** Immutable pre-sampled curve data for [PayoffChartView]. */
internal class PayoffPlotData private constructor(
    val legs: List<PayoffLeg>,
    private val preparedExpiry: PreparedPayoff?,
    val t0Legs: List<Triple<BsModel, Double, Int>>?,
    val netEntry: Double,
    val multiplier: Double,
    val spot: Double,
    val low: Double,
    val high: Double,
    val bottom: Double,
    val top: Double,
    val expPoints: List<Pair<Double, Double>>,
    val t0Points: List<Pair<Double, Double>>,
    val breakevens: List<Double>,
    private val t0Ys: DoubleArray,
    val topLabel: String,
    val bottomLabel: String,
    val lowLabel: String,
    val highLabel: String
) {
    /** Zero-allocation expiration P&L evaluation at [spotPrice]. */
    fun evalExpAt(spotPrice: Double): Double? {
        val pe = preparedExpiry
        return if (pe != null) {
            pe.eval(netEntry, multiplier, spotPrice)
        } else {
            OptionsMath.payoff(legs, netEntry, multiplier, spotPrice)
        }
    }

    /**
     * Zero-allocation O(1) T+0 P&L evaluation at [spotPrice] via linear interpolation on the
     * pre-sampled uniform curve (matching the drawn T+0 curve with zero Black-Scholes overhead).
     */
    fun evalT0At(spotPrice: Double): Double? {
        val n = t0Ys.size
        if (n < 2 || high <= low || !spotPrice.isFinite()) return null
        val frac = ((spotPrice - low) / (high - low)).coerceIn(0.0, 1.0)
        val pos = frac * (n - 1)
        val i = pos.toInt().coerceIn(0, n - 2)
        val rem = pos - i
        return t0Ys[i] + (t0Ys[i + 1] - t0Ys[i]) * rem
    }

    companion object {
        private const val T0_STEPS = 48

        fun build(
            basket: StrategyBasket,
            spot: Double,
            nowMs: Long,
            netEntry: Double
        ): PayoffPlotData? {
            if (basket.isEmpty || !spot.isFinite() || spot <= 0.0 || !netEntry.isFinite()) return null
            val legs = basket.payoffLegs(spot, nowMs) ?: return null
            val prepared = PreparedPayoff.fromPayoffLegs(legs) ?: return null
            val t0Legs = basket.t0Legs(spot, nowMs)
            val multiplier = basket.legs.first().contract.multiplier
            val breakevens = OptionsMath.payoffSummaryFast(prepared, netEntry, multiplier, spot)?.breakevens.orEmpty()
            return buildFromPrecomputed(legs, prepared, t0Legs, netEntry, multiplier, spot, breakevens)
        }

        internal fun buildFromPrecomputed(
            legs: List<PayoffLeg>,
            prepared: PreparedPayoff?,
            t0Legs: List<Triple<BsModel, Double, Int>>?,
            netEntry: Double,
            multiplier: Double,
            spot: Double,
            breakevens: List<Double>
        ): PayoffPlotData? {
            if (legs.isEmpty() || !spot.isFinite() || spot <= 0.0 || !netEntry.isFinite()) return null
            val resolvedPrepared = prepared ?: PreparedPayoff.fromPayoffLegs(legs) ?: return null

            var minK = spot
            var maxK = spot
            var totalQty = 0
            val hasDeferred = resolvedPrepared.hasDeferred
            for (i in legs.indices) {
                val leg = legs[i]
                minK = min(minK, leg.strike)
                maxK = max(maxK, leg.strike)
                totalQty += abs(leg.quantity)
            }
            val span = max(
                max(spot * 0.08, abs(netEntry) * 1.5 / max(1, totalQty).toDouble()),
                (maxK - minK) * 0.35
            ).coerceAtLeast(1.0)
            val low = max(0.0, minK - span)
            val high = maxK + span
            if (!high.isFinite() || high <= low) return null

            val xs = ArrayList<Double>(legs.size + if (hasDeferred) 66 else 2)
            xs.add(low)
            xs.add(high)
            for (i in legs.indices) xs.add(legs[i].strike)
            if (hasDeferred) {
                val step = (high - low) / 64.0
                for (i in 1 until 64) {
                    xs.add(low + i.toDouble() * step)
                }
            }
            val sortedXs = OptionsMath.sortAndDedup(xs, eps = 1e-6)
            val expPoints = ArrayList<Pair<Double, Double>>(sortedXs.size)
            var bottom = 0.0
            var top = 0.0
            for (i in sortedXs.indices) {
                val x = sortedXs[i]
                val logX = if (hasDeferred && x > 0.0) ln(x) else Double.NEGATIVE_INFINITY
                val y = resolvedPrepared.evalLogSpotUnboxed(netEntry, multiplier, x, logX)
                if (y.isNaN()) return null
                expPoints.add(x to y)
                if (y < bottom) bottom = y
                if (y > top) top = y
            }

            val preparedT0 = t0Legs?.let { PreparedPayoff.fromT0Legs(it) }
            val t0Points: List<Pair<Double, Double>>
            val t0Ys: DoubleArray
            if (preparedT0 != null) {
                val pts = ArrayList<Pair<Double, Double>>(T0_STEPS + 1)
                val ys = DoubleArray(T0_STEPS + 1)
                var validCount = 0
                val dx = (high - low) / T0_STEPS.toDouble()
                for (i in 0..T0_STEPS) {
                    val x = low + i.toDouble() * dx
                    val logX = if (x > 0.0) ln(x) else Double.NEGATIVE_INFINITY
                    val y = preparedT0.evalLogSpotUnboxed(netEntry, multiplier, x, logX)
                    if (!y.isNaN()) {
                        pts.add(x to y)
                        ys[i] = y
                        validCount++
                        if (y < bottom) bottom = y
                        if (y > top) top = y
                    }
                }
                t0Points = pts
                t0Ys = if (validCount == T0_STEPS + 1) ys else DoubleArray(0)
            } else {
                t0Points = emptyList()
                t0Ys = DoubleArray(0)
            }

            if (!(top - bottom).isFinite()) return null
            if (abs(top - bottom) < 1e-3) {
                top += 10.0
                bottom -= 10.0
            }

            return PayoffPlotData(
                legs = legs,
                preparedExpiry = resolvedPrepared,
                t0Legs = t0Legs,
                netEntry = netEntry,
                multiplier = multiplier,
                spot = spot,
                low = low,
                high = high,
                bottom = bottom,
                top = top,
                expPoints = expPoints,
                t0Points = t0Points,
                breakevens = breakevens,
                t0Ys = t0Ys,
                topLabel = formatCompactPnl(top),
                bottomLabel = formatCompactPnl(bottom),
                lowLabel = OccParser.strikeText(low),
                highLabel = OccParser.strikeText(high)
            )
        }

        private fun formatCompactPnl(v: Double): String {
            val sign = if (v > 0.0) "+" else if (v < 0.0) "-" else ""
            val a = abs(v)
            return when {
                a >= 1_000_000.0 -> {
                    val tenths = Math.round(a / 100_000.0)
                    "$sign$${tenths / 10}.${tenths % 10}M"
                }
                a >= 10_000.0 -> {
                    val tenths = Math.round(a / 100.0)
                    "$sign$${tenths / 10}.${tenths % 10}K"
                }
                else -> "$sign$${Math.round(a)}"
            }
        }
    }
}

/**
 * Interactive dual-curve Expiration (solid green/coral) + T+0 (dashed muted) payoff Canvas view.
 * Strictly flat monochrome + semantic positive/negative palette (zero blue).
 */
internal class PayoffChartView(context: Context) : View(context) {
    private val colors = context.palette
    private val density = context.dp

    private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = colors.plot
    }
    private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = if (colors.outdoor) density else 1f
        color = colors.line
    }
    private val axisPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = max(1f, 0.9f * density)
        color = colors.line
    }
    private val spotLinePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = max(1f, 0.9f * density)
        color = colors.edge
        pathEffect = DashPathEffect(floatArrayOf(3f * density, 3f * density), 0f)
    }
    private val beTickPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.5f * density
        color = colors.muted
    }
    private val t0Paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.35f * density
        strokeCap = Paint.Cap.ROUND
        color = ColorUtils.setAlphaComponent(colors.muted, 195)
        pathEffect = DashPathEffect(floatArrayOf(5f * density, 4f * density), 0f)
    }
    private val expUpPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2.0f * density
        strokeCap = Paint.Cap.ROUND
        color = colors.positive
    }
    private val expDownPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2.0f * density
        strokeCap = Paint.Cap.ROUND
        color = colors.negative
    }
    private val cursorLinePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = max(1f, 1.0f * density)
        color = colors.muted
    }
    private val dotExpPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = colors.text
    }
    private val dotT0Paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = colors.muted
    }
    private val labelPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 10.5f * density
        color = colors.muted
        typeface = context.inter(false)
        fontFeatureSettings = "tnum"
    }
    private val scrubTextPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 11f * density
        color = colors.text
        typeface = context.inter(true)
        fontFeatureSettings = "tnum"
    }
    private val t0Path = Path()
    private val expUpPath = Path()
    private val expDownPath = Path()
    private val titleCaption = context.getString(R.string.options_payoff_title)

    private var plot: PayoffPlotData? = null
    private var scrubSpot: Double? = null
    private var scrubExpY: Double? = null
    private var scrubT0Y: Double? = null
    private var scrubCaption: String = titleCaption
    private var chartLeft = 0f
    private var chartRight = 0f
    private var chartTop = 0f
    private var chartBottom = 0f
    private var cachedPathPlot: PayoffPlotData? = null
    private var cachedPathW = 0f
    private var cachedPathH = 0f

    fun setPlot(data: PayoffPlotData?) {
        if (plot === data) return
        plot = data
        cachedPathPlot = null
        scrubSpot = null
        scrubExpY = null
        scrubT0Y = null
        scrubCaption = titleCaption
        invalidate()
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        val data = plot ?: return false
        val widthPx = chartRight - chartLeft
        if (widthPx <= 1f) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE -> {
                parent?.requestDisallowInterceptTouchEvent(true)
                val frac = ((event.x - chartLeft) / widthPx).coerceIn(0f, 1f).toDouble()
                val spotAt = data.low + (data.high - data.low) * frac
                scrubSpot = spotAt
                val expY = data.evalExpAt(spotAt)
                val t0Y = data.evalT0At(spotAt)
                scrubExpY = expY
                scrubT0Y = t0Y
                scrubCaption = if (expY != null && t0Y != null) {
                    context.getString(
                        R.string.options_payoff_scrub,
                        formatDollar(spotAt),
                        formatSignedDollar(expY),
                        formatSignedDollar(t0Y)
                    )
                } else if (expY != null) {
                    context.getString(
                        R.string.options_payoff_scrub_exp,
                        formatDollar(spotAt),
                        formatSignedDollar(expY)
                    )
                } else {
                    titleCaption
                }
                invalidate()
                return true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                parent?.requestDisallowInterceptTouchEvent(false)
                scrubSpot = null
                scrubExpY = null
                scrubT0Y = null
                scrubCaption = titleCaption
                invalidate()
                return true
            }
        }
        return super.onTouchEvent(event)
    }

    private fun rebuildCachedPaths(data: PayoffPlotData, w: Float, h: Float, zeroY: Float) {
        val cw = chartRight - chartLeft
        val ch = chartBottom - chartTop
        val invX = 1.0 / (data.high - data.low)
        val invY = 1.0 / max(0.01, data.top - data.bottom)

        t0Path.rewind()
        if (data.t0Points.size >= 2) {
            for (i in data.t0Points.indices) {
                val pt = data.t0Points[i]
                val px = chartLeft + cw * ((pt.first - data.low) * invX).toFloat()
                val py = (chartBottom - ch * ((pt.second - data.bottom) * invY).toFloat()).coerceIn(chartTop, chartBottom)
                if (i == 0) t0Path.moveTo(px, py) else t0Path.lineTo(px, py)
            }
        }

        expUpPath.rewind()
        expDownPath.rewind()
        for (i in 0 until data.expPoints.size - 1) {
            val p1 = data.expPoints[i]
            val p2 = data.expPoints[i + 1]
            val x1 = p1.first
            val y1 = p1.second
            val x2 = p2.first
            val y2 = p2.second
            val ax = chartLeft + cw * ((x1 - data.low) * invX).toFloat()
            val ay = (chartBottom - ch * ((y1 - data.bottom) * invY).toFloat()).coerceIn(chartTop, chartBottom)
            val bx = chartLeft + cw * ((x2 - data.low) * invX).toFloat()
            val by = (chartBottom - ch * ((y2 - data.bottom) * invY).toFloat()).coerceIn(chartTop, chartBottom)
            if (y1 * y2 < 0.0) {
                val crossX = x1 + (x2 - x1) * (-y1) / (y2 - y1)
                val cx = chartLeft + cw * ((crossX - data.low) * invX).toFloat()
                val firstPath = if (y1 >= 0.0) expUpPath else expDownPath
                val secondPath = if (y2 >= 0.0) expUpPath else expDownPath
                firstPath.moveTo(ax, ay)
                firstPath.lineTo(cx, zeroY)
                secondPath.moveTo(cx, zeroY)
                secondPath.lineTo(bx, by)
            } else {
                val path = if (y1 + y2 >= 0.0) expUpPath else expDownPath
                path.moveTo(ax, ay)
                path.lineTo(bx, by)
            }
        }

        cachedPathPlot = data
        cachedPathW = w
        cachedPathH = h
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        if (w <= 0f || h <= 0f) return

        val radius = 10f * density
        canvas.drawRoundRect(0.5f, 0.5f, w - 0.5f, h - 0.5f, radius, radius, bgPaint)
        canvas.drawRoundRect(0.5f, 0.5f, w - 0.5f, h - 0.5f, radius, radius, borderPaint)

        val data = plot ?: return
        val topHeader = 22f * density
        val leftAxis = 52f * density
        val padRight = 10f * density
        val padBottom = 18f * density

        chartLeft = leftAxis
        chartRight = max(leftAxis + 16f, w - padRight)
        chartTop = topHeader
        chartBottom = max(topHeader + 16f, h - padBottom)
        val cw = chartRight - chartLeft
        val ch = chartBottom - chartTop
        val invX = 1.0 / (data.high - data.low)
        val invY = 1.0 / max(0.01, data.top - data.bottom)

        fun mapX(x: Double): Float = chartLeft + cw * ((x - data.low) * invX).toFloat()
        fun mapY(y: Double): Float = chartBottom - ch * ((y - data.bottom) * invY).toFloat()

        val zeroY = mapY(0.0).coerceIn(chartTop, chartBottom)
        if (cachedPathPlot !== data || cachedPathW != w || cachedPathH != h) {
            rebuildCachedPaths(data, w, h, zeroY)
        }

        // Top header: pre-formatted caption (zero allocations in onDraw).
        val scrubbed = scrubSpot
        canvas.drawText(
            if (scrubbed != null) scrubCaption else titleCaption,
            10f * density,
            15f * density,
            if (scrubbed != null) scrubTextPaint else labelPaint
        )

        // Y-axis max, zero, min labels (pre-formatted in PayoffPlotData).
        labelPaint.textAlign = Paint.Align.RIGHT
        val labelX = chartLeft - 6f * density
        canvas.drawText(data.topLabel, labelX, chartTop + 9f * density, labelPaint)
        canvas.drawText(data.bottomLabel, labelX, chartBottom, labelPaint)

        if (abs(zeroY - chartTop) > 14f * density && abs(zeroY - chartBottom) > 14f * density) {
            canvas.drawText("0", labelX, zeroY + 3.5f * density, labelPaint)
        }
        labelPaint.textAlign = Paint.Align.LEFT

        // X-axis low / high labels (pre-formatted in PayoffPlotData).
        val xLabelY = h - 4f * density
        canvas.drawText(data.lowLabel, chartLeft, xLabelY, labelPaint)
        labelPaint.textAlign = Paint.Align.RIGHT
        canvas.drawText(data.highLabel, chartRight, xLabelY, labelPaint)
        labelPaint.textAlign = Paint.Align.LEFT

        // Zero horizontal line & Spot vertical hairline.
        canvas.drawLine(chartLeft, zeroY, chartRight, zeroY, axisPaint)
        val spotX = mapX(data.spot).coerceIn(chartLeft, chartRight)
        canvas.drawLine(spotX, chartTop, spotX, chartBottom, spotLinePaint)

        // Breakeven vertical ticks on zero line.
        for (i in data.breakevens.indices) {
            val be = data.breakevens[i]
            if (be in data.low..data.high) {
                val bx = mapX(be)
                canvas.drawLine(
                    bx,
                    max(chartTop, zeroY - 4f * density),
                    bx,
                    min(chartBottom, zeroY + 4f * density),
                    beTickPaint
                )
            }
        }

        // Pre-built dashed T+0 curve & solid Expiration curves (zero allocation on scrub).
        if (!t0Path.isEmpty) {
            canvas.drawPath(t0Path, t0Paint)
        }
        if (!expUpPath.isEmpty) {
            canvas.drawPath(expUpPath, expUpPaint)
        }
        if (!expDownPath.isEmpty) {
            canvas.drawPath(expDownPath, expDownPaint)
        }

        // Interactive scrub crosshair & dots (reusing cached scrubExpY / scrubT0Y).
        if (scrubbed != null) {
            val sx = mapX(scrubbed).coerceIn(chartLeft, chartRight)
            canvas.drawLine(sx, chartTop, sx, chartBottom, cursorLinePaint)
            scrubExpY?.let { expY ->
                canvas.drawCircle(sx, mapY(expY).coerceIn(chartTop, chartBottom), 3.5f * density, dotExpPaint)
            }
            scrubT0Y?.let { t0Y ->
                canvas.drawCircle(sx, mapY(t0Y).coerceIn(chartTop, chartBottom), 2.8f * density, dotT0Paint)
            }
        }
    }

    private fun formatDollar(v: Double): String = String.format(Locale.US, "$%.2f", v)

    private fun formatSignedDollar(v: Double): String =
        if (v >= 0.0) String.format(Locale.US, "+$%.0f", v)
        else String.format(Locale.US, "-$%.0f", abs(v))
}
