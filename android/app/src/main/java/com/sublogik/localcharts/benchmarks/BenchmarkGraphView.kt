package com.sublogik.localcharts.benchmarks

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Shader
import android.util.TypedValue
import android.view.MotionEvent
import android.view.View
import androidx.core.graphics.ColorUtils
import com.sublogik.localcharts.ui.dp
import com.sublogik.localcharts.ui.inter
import com.sublogik.localcharts.ui.palette
import com.sublogik.localcharts.ui.tick
import java.util.Locale
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToLong

/** Lightweight inline sparkline for benchmark table rows. Zero allocations during `onDraw`. */
internal class BenchmarkSparkView(context: Context) : View(context) {
    private val colors = context.palette
    private val density = context.dp
    private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.4f * density
        strokeJoin = Paint.Join.ROUND
        strokeCap = Paint.Cap.ROUND
    }
    private val curve = Path()
    private var values: List<Double> = emptyList()
    private var hasPath = false

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    fun setValues(points: List<Double>) {
        if (values == points) return
        values = points
        rebuildPath(width, height)
        invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        rebuildPath(w, h)
    }

    private fun rebuildPath(w: Int, h: Int) {
        curve.rewind()
        hasPath = false
        if (values.size < 2 || w < 8 || h < 6) return
        var minV = Double.POSITIVE_INFINITY
        var maxV = Double.NEGATIVE_INFINITY
        for (v in values) {
            if (v.isFinite()) {
                if (v < minV) minV = v
                if (v > maxV) maxV = v
            }
        }
        if (!minV.isFinite() || !maxV.isFinite()) return
        val first = values.first()
        val last = values.last()
        stroke.color = when {
            last > first + 1e-9 -> colors.positive
            last < first - 1e-9 -> colors.negative
            else -> colors.muted
        }
        val padX = 2f * density
        val padY = 3f * density
        val usableW = (w - 2f * padX).coerceAtLeast(1f)
        val usableH = (h - 2f * padY).coerceAtLeast(1f)
        val span = maxV - minV
        val denom = (values.size - 1).toFloat()
        for ((i, v) in values.withIndex()) {
            val fx = i / denom
            val fy = if (abs(span) < 1e-12) 0.5f else ((v - minV) / span).toFloat()
            val px = padX + fx * usableW
            val py = padY + (1f - fy) * usableH
            if (i == 0) curve.moveTo(px, py) else curve.lineTo(px, py)
        }
        hasPath = true
    }

    override fun onDraw(canvas: Canvas) {
        if (hasPath) canvas.drawPath(curve, stroke)
    }
}

/**
 * Interactive historical line/area chart for Benchmarks & Commodities, painted directly on
 * Android `Canvas` using `Palette.kt` (Dark/Light/Outdoor/color-blind safe, zero blue).
 *
 * Supports:
 * - Single-series raw value plot with subtle vertical alpha fill and directional color.
 * - Multi-series normalized `%` comparison overlay (primary + up to 3 overlays) with 0% baseline.
 * - Touch-scrub crosshair with exact date, value, and `%` change tooltip card.
 */
internal class BenchmarkGraphView(context: Context) : View(context) {
    internal data class OverlayData(
        val id: String,
        val shortCode: String,
        val points: List<DataPoint>,
        val color: Int
    )

    private val colors = context.palette
    private val density = context.dp
    private val locale: Locale get() = resources.configuration.locales[0] ?: Locale.getDefault()

    private fun sp(v: Float) = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, v, resources.displayMetrics)

    private val gridPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = colors.grid
        strokeWidth = max(1f, 0.8f * density)
    }
    private val zeroPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = ColorUtils.setAlphaComponent(colors.muted, 170)
        strokeWidth = max(1f, 1.0f * density)
        pathEffect = DashPathEffect(floatArrayOf(4f * density, 4f * density), 0f)
    }
    private val axisText = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = context.inter(false)
        color = colors.muted
        textSize = sp(10.5f)
        fontFeatureSettings = "tnum"
    }
    private val primaryStroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.9f * density
        strokeJoin = Paint.Join.ROUND
        strokeCap = Paint.Cap.ROUND
    }
    private val overlayStroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.6f * density
        strokeJoin = Paint.Join.ROUND
        strokeCap = Paint.Cap.ROUND
    }
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val crossPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = ColorUtils.setAlphaComponent(colors.muted, 150)
        strokeWidth = max(1f, 0.9f * density)
        pathEffect = DashPathEffect(floatArrayOf(3f * density, 3f * density), 0f)
    }
    private val dotFill = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val dotRing = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.6f * density
        color = colors.base
    }
    private val tipFill = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = colors.floating
    }
    private val tipEdge = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = max(1f, 1.0f * density)
        color = colors.edge
    }
    private val tipDate = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = context.inter(false)
        color = colors.muted
        textSize = sp(11f)
        fontFeatureSettings = "tnum"
    }
    private val tipLine = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = context.inter(true)
        color = colors.text
        textSize = sp(11.5f)
        fontFeatureSettings = "tnum"
    }

    private var series: BenchmarkSeries? = null
    private var primaryPoints: List<DataPoint> = emptyList()
    private var overlays: List<OverlayData> = emptyList()
    private var normalizedMode: Boolean = false

    private var minDay: Long = 0L
    private var maxDay: Long = 1L
    private var yLo: Double = 0.0
    private var yHi: Double = 1.0
    private var primaryColor: Int = colors.text

    private val plotRect = RectF()
    private val primaryPath = Path()
    private val areaPath = Path()
    private val overlayPaths = ArrayList<Pair<Path, Int>>()
    private val tipRect = RectF()

    private var touchX: Float = Float.NaN
    private var lastCrossDay: Long = Long.MIN_VALUE
    private var dragging: Boolean = false
    private var downX: Float = 0f
    private var downY: Float = 0f
    private var hadCrosshairAtDown: Boolean = false

    fun overlayColor(index: Int): Int = when (index) {
        0 -> colors.text
        1 -> colors.positive
        2 -> colors.amber
        else -> colors.orchid
    }

    fun bind(
        target: BenchmarkSeries?,
        history: SeriesHistory?,
        horizon: Horizon,
        overlayInputs: List<Pair<BenchmarkSeries, SeriesHistory>>
    ) {
        series = target
        val activeOverlays = ArrayList<OverlayData>()
        if (target != null && history != null && history.points.size >= 2) {
            for ((idx, pair) in overlayInputs.withIndex()) {
                val (ovSeries, ovHist) = pair
                val norm = BenchmarkMath.normalizeToPct(ovSeries.id, ovSeries.shortCode, ovHist, horizon)
                if (norm != null && norm.points.size >= 2) {
                    activeOverlays.add(OverlayData(ovSeries.id, ovSeries.shortCode, norm.points, overlayColor(idx + 1)))
                }
            }
            normalizedMode = activeOverlays.isNotEmpty()
            primaryPoints = if (normalizedMode) {
                BenchmarkMath.normalizeToPct(target.id, target.shortCode, history, horizon)?.points.orEmpty()
            } else {
                BenchmarkMath.sliceForHorizon(history, horizon)
            }
        } else {
            normalizedMode = false
            primaryPoints = emptyList()
        }
        overlays = activeOverlays
        touchX = Float.NaN
        lastCrossDay = Long.MIN_VALUE
        recomputeGeometry(width, height)
        invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        recomputeGeometry(w, h)
    }

    private fun recomputeGeometry(w: Int, h: Int) {
        primaryPath.rewind()
        areaPath.rewind()
        overlayPaths.clear()
        if (w <= 0 || h <= 0 || primaryPoints.size < 2) return

        val yAxisW = 66f * density
        val xAxisH = 24f * density
        val padLeft = 10f * density
        val padTop = 10f * density
        plotRect.set(
            padLeft,
            padTop,
            (w - yAxisW).coerceAtLeast(padLeft + 40f),
            (h - xAxisH).coerceAtLeast(padTop + 40f)
        )

        var loDay = primaryPoints.first().day
        var hiDay = primaryPoints.last().day
        var minY = Double.POSITIVE_INFINITY
        var maxY = Double.NEGATIVE_INFINITY
        for (p in primaryPoints) {
            if (p.value < minY) minY = p.value
            if (p.value > maxY) maxY = p.value
        }
        for (ov in overlays) {
            if (ov.points.isNotEmpty()) {
                loDay = min(loDay, ov.points.first().day)
                hiDay = max(hiDay, ov.points.last().day)
                for (p in ov.points) {
                    if (p.value < minY) minY = p.value
                    if (p.value > maxY) maxY = p.value
                }
            }
        }
        if (!minY.isFinite() || !maxY.isFinite()) return
        if (normalizedMode) {
            minY = min(minY, 0.0)
            maxY = max(maxY, 0.0)
        }
        val padY = max(abs(maxY - minY) * 0.08, 1e-4)
        minDay = loDay
        maxDay = max(hiDay, loDay + 1L)
        yLo = minY - padY
        yHi = maxY + padY

        primaryColor = if (normalizedMode) {
            overlayColor(0)
        } else {
            val rising = primaryPoints.last().value >= primaryPoints.first().value
            if (rising) colors.positive else colors.negative
        }
        primaryStroke.color = primaryColor

        var firstX = plotRect.left
        var lastX = plotRect.left
        for ((i, p) in primaryPoints.withIndex()) {
            val px = dayToX(p.day)
            val py = valToY(p.value)
            if (i == 0) {
                firstX = px
                primaryPath.moveTo(px, py)
            } else {
                primaryPath.lineTo(px, py)
            }
            lastX = px
        }
        if (!normalizedMode) {
            areaPath.set(primaryPath)
            areaPath.lineTo(lastX, plotRect.bottom)
            areaPath.lineTo(firstX, plotRect.bottom)
            areaPath.close()
            fillPaint.shader = LinearGradient(
                0f, plotRect.top, 0f, plotRect.bottom,
                ColorUtils.setAlphaComponent(primaryColor, if (colors.dark) 44 else 34),
                ColorUtils.setAlphaComponent(primaryColor, 3),
                Shader.TileMode.CLAMP
            )
        }

        for (ov in overlays) {
            if (ov.points.size < 2) continue
            val path = Path()
            for ((i, p) in ov.points.withIndex()) {
                val px = dayToX(p.day)
                val py = valToY(p.value)
                if (i == 0) path.moveTo(px, py) else path.lineTo(px, py)
            }
            overlayPaths.add(path to ov.color)
        }
    }

    private fun dayToX(day: Long): Float {
        val span = (maxDay - minDay).coerceAtLeast(1L).toDouble()
        val frac = ((day - minDay).toDouble() / span).coerceIn(0.0, 1.0).toFloat()
        return plotRect.left + frac * plotRect.width()
    }

    private fun valToY(value: Double): Float {
        val span = (yHi - yLo).coerceAtLeast(1e-6)
        val frac = ((value - yLo) / span).coerceIn(0.0, 1.0).toFloat()
        return plotRect.bottom - frac * plotRect.height()
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (primaryPoints.size < 2 || plotRect.width() <= 0f) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downX = event.x
                downY = event.y
                dragging = false
                hadCrosshairAtDown = touchX.isFinite()
                parent?.requestDisallowInterceptTouchEvent(true)
                updateCrosshair(event.x)
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                if (abs(event.x - downX) > 4f * density || abs(event.y - downY) > 4f * density) {
                    dragging = true
                }
                updateCrosshair(event.x)
                return true
            }
            MotionEvent.ACTION_UP -> {
                parent?.requestDisallowInterceptTouchEvent(false)
                if (!dragging && hadCrosshairAtDown) {
                    // Single tap when crosshair already locked dismisses it cleanly.
                    touchX = Float.NaN
                    lastCrossDay = Long.MIN_VALUE
                    invalidate()
                }
                return true
            }
            MotionEvent.ACTION_CANCEL -> {
                parent?.requestDisallowInterceptTouchEvent(false)
                return true
            }
        }
        return super.onTouchEvent(event)
    }

    private fun updateCrosshair(x: Float) {
        val clamped = x.coerceIn(plotRect.left, plotRect.right)
        touchX = clamped
        val frac = ((clamped - plotRect.left) / plotRect.width().coerceAtLeast(1f)).toDouble()
        val hoverDay = minDay + (frac * (maxDay - minDay)).roundToLong()
        val nearest = BenchmarkMath.nearestPoint(primaryPoints, hoverDay)
        if (nearest != null && nearest.day != lastCrossDay) {
            lastCrossDay = nearest.day
            tick()
        }
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        val s = series ?: return
        if (primaryPoints.size < 2 || plotRect.width() <= 0f) return

        // 1. Horizontal Y-axis gridlines & right-edge labels
        val gridTicks = 4
        val ySpan = yHi - yLo
        for (i in 0..gridTicks) {
            val frac = i.toDouble() / gridTicks.toDouble()
            val value = yLo + frac * ySpan
            val py = plotRect.bottom - frac.toFloat() * plotRect.height()
            canvas.drawLine(plotRect.left, py, plotRect.right, py, gridPaint)
            val label = if (normalizedMode) BenchmarkMath.formatPct(value) else s.formatValue(value)
            val baseline = py + (axisText.textSize * 0.35f)
            canvas.drawText(label, plotRect.right + 6f * density, baseline, axisText)
        }

        // 2. Zero baseline in normalized % mode
        if (normalizedMode) {
            val zy = valToY(0.0)
            if (zy in plotRect.top..plotRect.bottom) {
                canvas.drawLine(plotRect.left, zy, plotRect.right, zy, zeroPaint)
            }
        }

        // 3. X-axis date labels
        val xTicks = (plotRect.width() / (92f * density)).toInt().coerceIn(2, 5)
        val daySpan = (maxDay - minDay).coerceAtLeast(1L).toDouble()
        val xTextY = plotRect.bottom + axisText.textSize + 5f * density
        for (i in 0..xTicks) {
            val frac = i.toDouble() / xTicks.toDouble()
            val day = minDay + (frac * daySpan).roundToLong()
            val px = plotRect.left + frac.toFloat() * plotRect.width()
            val text = formatAxisDay(day, maxDay - minDay)
            val tw = axisText.measureText(text)
            val tx = (px - tw * 0.5f).coerceIn(plotRect.left, (plotRect.right - tw).coerceAtLeast(plotRect.left))
            canvas.drawText(text, tx, xTextY, axisText)
        }

        // 4. Primary series fill & curve + overlays
        if (!normalizedMode) {
            canvas.drawPath(areaPath, fillPaint)
        }
        canvas.drawPath(primaryPath, primaryStroke)
        for ((path, color) in overlayPaths) {
            overlayStroke.color = color
            canvas.drawPath(path, overlayStroke)
        }

        // 5. Interactive touch crosshair & floating tooltip card
        if (touchX.isFinite()) {
            val frac = ((touchX - plotRect.left) / plotRect.width().coerceAtLeast(1f)).toDouble().coerceIn(0.0, 1.0)
            val hoverDay = minDay + (frac * daySpan).roundToLong()
            val pt = BenchmarkMath.nearestPoint(primaryPoints, hoverDay) ?: return
            val sx = dayToX(pt.day)
            val sy = valToY(pt.value)

            canvas.drawLine(sx, plotRect.top, sx, plotRect.bottom, crossPaint)
            canvas.drawLine(plotRect.left, sy, plotRect.right, sy, crossPaint)
            dotFill.color = primaryColor
            canvas.drawCircle(sx, sy, 4.2f * density, dotFill)
            canvas.drawCircle(sx, sy, 4.2f * density, dotRing)

            drawTooltip(canvas, s, pt, sx, sy)
        }
    }

    private fun formatAxisDay(day: Long, spanDays: Long): String {
        val (y, m, d) = BenchmarkMath.civilFromDays(day)
        return when {
            spanDays > 365L * 3 -> String.format(Locale.US, "%04d-%02d", y, m)
            else -> String.format(Locale.US, "%04d-%02d-%02d", y, m, d)
        }
    }

    private fun drawTooltip(canvas: Canvas, s: BenchmarkSeries, pt: DataPoint, sx: Float, sy: Float) {
        val rows = ArrayList<Pair<String, Int>>(5)
        rows.add(BenchmarkMath.formatShortDay(pt.day, locale) to colors.muted)
        if (normalizedMode) {
            rows.add("${s.shortCode}  ${BenchmarkMath.formatPct(pt.value)}" to overlayColor(0))
            for (ov in overlays) {
                val opt = BenchmarkMath.nearestPoint(ov.points, pt.day)
                if (opt != null) {
                    rows.add("${ov.shortCode}  ${BenchmarkMath.formatPct(opt.value)}" to ov.color)
                }
            }
        } else {
            val startVal = primaryPoints.first().value
            val pct = BenchmarkMath.pctChange(startVal, pt.value)
            val suffix = s.displayUnitSuffix()
            val valText = if (suffix.isEmpty()) s.formatValue(pt.value) else "${s.formatValue(pt.value)} $suffix"
            rows.add("$valText  (${BenchmarkMath.formatPct(pct)})" to colors.text)
        }

        val padH = 9f * density
        val padV = 7f * density
        val lineGap = 4f * density
        var maxW = 0f
        var totalH = 0f
        for ((idx, pair) in rows.withIndex()) {
            val paint = if (idx == 0) tipDate else tipLine
            maxW = max(maxW, paint.measureText(pair.first))
            totalH += paint.textSize + if (idx > 0) lineGap else 0f
        }
        val boxW = maxW + padH * 2f
        val boxH = totalH + padV * 2f

        var left = sx + 12f * density
        if (left + boxW > plotRect.right - 4f * density) {
            left = (sx - boxW - 12f * density).coerceAtLeast(plotRect.left + 4f * density)
        }
        val top = (sy - boxH * 0.5f).coerceIn(
            plotRect.top + 4f * density,
            (plotRect.bottom - boxH - 4f * density).coerceAtLeast(plotRect.top + 4f * density)
        )
        tipRect.set(left, top, left + boxW, top + boxH)
        val r = 7f * density
        canvas.drawRoundRect(tipRect, r, r, tipFill)
        canvas.drawRoundRect(tipRect, r, r, tipEdge)

        var baseline = top + padV
        for ((idx, pair) in rows.withIndex()) {
            val paint = if (idx == 0) tipDate else tipLine
            paint.color = pair.second
            baseline += paint.textSize
            canvas.drawText(pair.first, left + padH, baseline - paint.descent() * 0.3f, paint)
            baseline += lineGap
        }
    }
}
