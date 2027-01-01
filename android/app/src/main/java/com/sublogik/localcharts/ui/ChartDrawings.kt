package com.sublogik.localcharts.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Viewport
import com.sublogik.localcharts.sync.DrawingAnchor
import com.sublogik.localcharts.sync.Fields
import com.sublogik.localcharts.sync.PhoneDrawingTool
import com.sublogik.localcharts.sync.WorkspaceArtwork
import com.sublogik.localcharts.sync.WorkspaceDrawing
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToLong
import kotlin.math.sin

/** Pure time/price <-> screen coordinate conversion for chart drawings.
 * Works monotonically across gaps, weekends, zoom, pan, log and inverted scales. */
internal object ChartCoord {
    fun timeToBarIndex(timeMs: Long, bars: List<Candle>, intervalSeconds: Long): Double {
        if (bars.isEmpty()) return Double.NaN
        val sec = timeMs / 1000.0
        val step = intervalSeconds.coerceAtLeast(1L).toDouble()
        val first = bars.first().time.toDouble()
        if (sec <= first) return (sec - first) / step
        val last = bars.last().time.toDouble()
        if (sec >= last) return bars.lastIndex + (sec - last) / step
        var lo = 0
        var hi = bars.lastIndex
        while (lo + 1 < hi) {
            val mid = (lo + hi) ushr 1
            if (bars[mid].time.toDouble() <= sec) lo = mid else hi = mid
        }
        val t0 = bars[lo].time.toDouble()
        val t1 = bars[hi].time.toDouble()
        val span = (t1 - t0).coerceAtLeast(1e-6)
        return lo + ((sec - t0) / span).coerceIn(0.0, 1.0)
    }

    fun barIndexToTimeMs(index: Double, bars: List<Candle>, intervalSeconds: Long): Long {
        if (bars.isEmpty() || !index.isFinite()) return 0L
        val step = intervalSeconds.coerceAtLeast(1L).toDouble()
        if (index <= 0.0) return ((bars.first().time + index * step) * 1000.0).roundToLong()
        if (index >= bars.lastIndex) {
            return ((bars.last().time + (index - bars.lastIndex) * step) * 1000.0).roundToLong()
        }
        val i = floor(index).toInt().coerceIn(0, bars.lastIndex - 1)
        val frac = (index - i).coerceIn(0.0, 1.0)
        val sec = bars[i].time + frac * (bars[i + 1].time - bars[i].time)
        return (sec * 1000.0).roundToLong()
    }

    fun timeToX(timeMs: Long, history: History, viewport: Viewport, plotWidth: Float): Float {
        val idx = timeToBarIndex(timeMs, history.bars, history.series.interval.seconds)
        return if (idx.isFinite()) (viewport.x(idx) * plotWidth).toFloat() else Float.NaN
    }

    fun xToTimeMs(screenX: Float, history: History, viewport: Viewport, plotWidth: Float): Long {
        if (plotWidth <= 0f || history.bars.isEmpty()) return 0L
        val idx = viewport.indexAtExact((screenX / plotWidth).toDouble())
        return barIndexToTimeMs(idx, history.bars, history.series.interval.seconds)
    }

    fun priceToY(price: Double, viewport: Viewport, plotHeight: Float): Float {
        if (!price.isFinite() || (viewport.logarithmic && price <= 0.0)) return Float.NaN
        return (viewport.y(price) * plotHeight).toFloat()
    }

    fun yToPrice(screenY: Float, viewport: Viewport, plotHeight: Float): Double {
        if (plotHeight <= 0f) return Double.NaN
        return viewport.priceAt((screenY / plotHeight).toDouble())
    }
}

/** Renders synced desktop & phone drawings on ChartView in stacking order.
 * Keeps decoded Bitmaps bounded to the single active chart's image assets. */
internal class ChartDrawingRenderer(context: Context) {
    private val dp = context.dp
    private val palette = context.palette
    private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val label = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = context.inter()
        fontFeatureSettings = "tnum"
    }
    private val bitmapPaint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    private val path = Path()
    private val rect = RectF()
    private val dashed = DashPathEffect(floatArrayOf(6 * dp, 4 * dp), 0f)
    private val dotted = DashPathEffect(floatArrayOf(2 * dp, 3 * dp), 0f)
    private val bitmaps = linkedMapOf<String, Bitmap>()
    private val priceFormat = QuoteText()

    fun setPictures(raw: Map<String, ByteArray>) {
        val removed = bitmaps.keys - raw.keys
        for (id in removed) {
            bitmaps.remove(id)?.recycle()
        }
        for ((id, bytes) in raw) {
            if (id in bitmaps) continue
            runCatching { BitmapFactory.decodeByteArray(bytes, 0, bytes.size) }
                .getOrNull()?.let { bitmaps[id] = it }
        }
    }

    fun clearPictures() {
        for (bmp in bitmaps.values) bmp.recycle()
        bitmaps.clear()
    }

    fun visible(items: List<WorkspaceArtwork.Item>, history: History): List<WorkspaceArtwork.Item> {
        val interval = history.series.interval
        return items.filter { item ->
            val d = item.drawing
            !d.hidden && d.pane == null && d.visibleOn(interval)
        }
    }

    fun drawPlot(
        canvas: Canvas,
        visibleItems: List<WorkspaceArtwork.Item>,
        history: History,
        viewport: Viewport,
        plotWidth: Float,
        plotHeight: Float,
        selectedName: String?,
        draftOverride: WorkspaceDrawing?,
        placementTool: PhoneDrawingTool?,
        placementFirst: DrawingAnchor?
    ) {
        priceFormat.decimals = history.decimals
        for (item in visibleItems) {
            val drawing = if (draftOverride != null && draftOverride.name == item.drawing.name) draftOverride else item.drawing
            drawOne(canvas, drawing, history, viewport, plotWidth, plotHeight, drawing.name == selectedName)
        }
        if (placementTool != null && placementFirst != null) {
            val px = ChartCoord.timeToX(placementFirst.timeMs, history, viewport, plotWidth)
            val py = ChartCoord.priceToY(placementFirst.price, viewport, plotHeight)
            if (px.isFinite() && py.isFinite()) {
                fill.color = palette.text
                canvas.drawCircle(px, py, 5 * dp, fill)
                stroke.color = palette.base
                stroke.strokeWidth = 1.5f * dp
                stroke.pathEffect = null
                canvas.drawCircle(px, py, 5 * dp, stroke)
            }
        }
    }

    /** Draw axis price tags for horizontal lines with price_labels enabled. */
    fun drawAxisTags(
        visibleItems: List<WorkspaceArtwork.Item>,
        history: History,
        viewport: Viewport,
        plotHeight: Float,
        draftOverride: WorkspaceDrawing?,
        drawTag: (Float, String, Int) -> Unit
    ) {
        priceFormat.decimals = history.decimals
        for (item in visibleItems) {
            val drawing = if (draftOverride != null && draftOverride.name == item.drawing.name) draftOverride else item.drawing
            if (drawing.geometryKind != "horizontal_line") continue
            val style = drawing.shape["style"] as? Map<*, *>
            if (style?.get("price_labels") != true) continue
            val anchor = drawing.anchors().firstOrNull() ?: continue
            val y = ChartCoord.priceToY(anchor.price, viewport, plotHeight)
            if (y in 0f..plotHeight) {
                val color = strokeColor(style)
                drawTag(y, priceFormat.price(anchor.price), color)
            }
        }
    }

    private fun rgba(raw: Any?, fallback: Int): Int {
        val list = raw as? List<*> ?: return fallback
        if (list.size < 4) return fallback
        val r = (list[0] as? Number)?.toInt()?.coerceIn(0, 255) ?: return fallback
        val g = (list[1] as? Number)?.toInt()?.coerceIn(0, 255) ?: return fallback
        val b = (list[2] as? Number)?.toInt()?.coerceIn(0, 255) ?: return fallback
        val a = (list[3] as? Number)?.toInt()?.coerceIn(0, 255) ?: return fallback
        return Color.argb(a, r, g, b)
    }

    private fun strokeColor(style: Map<*, *>?): Int =
        rgba((style?.get("stroke") as? Map<*, *>)?.get("color"), Color.rgb(41, 98, 255))

    private fun applyStroke(style: Map<*, *>?, defaultWidth: Float = 1.5f) {
        val s = style?.get("stroke") as? Map<*, *>
        stroke.color = rgba(s?.get("color"), Color.rgb(41, 98, 255))
        val width = ((s?.get("width") as? Number)?.toFloat() ?: defaultWidth).coerceIn(0.8f, 20f)
        stroke.strokeWidth = width * dp
        stroke.pathEffect = when (s?.get("dash") as? String) {
            "dashed" -> dashed
            "dotted" -> dotted
            else -> null
        }
    }

    private fun applyFill(style: Map<*, *>?): Boolean {
        val f = style?.get("fill") as? Map<*, *> ?: return false
        if (f["enabled"] != true) return false
        fill.color = rgba(f["color"], Color.argb(51, 41, 98, 255))
        return true
    }

    private fun applyText(style: Map<*, *>?, fallbackColor: Int) {
        val t = style?.get("text") as? Map<*, *>
        label.color = rgba(t?.get("color"), fallbackColor)
        val sz = ((t?.get("size") as? Number)?.toFloat() ?: 13f).coerceIn(9f, 28f)
        label.textSize = sz * dp
        val bold = t?.get("bold") == true
        val italic = t?.get("italic") == true
        label.typeface = when {
            bold && italic -> Typeface.create(label.typeface, Typeface.BOLD_ITALIC)
            bold -> Typeface.create(label.typeface, Typeface.BOLD)
            italic -> Typeface.create(label.typeface, Typeface.ITALIC)
            else -> Typeface.create(label.typeface, Typeface.NORMAL)
        }
        label.textAlign = Paint.Align.LEFT
    }

    private fun drawOne(
        canvas: Canvas,
        drawing: WorkspaceDrawing,
        history: History,
        viewport: Viewport,
        plotWidth: Float,
        plotHeight: Float,
        selected: Boolean
    ) {
        val style = drawing.shape["style"] as? Map<*, *>
        val anchors = drawing.anchors()
        if (anchors.isEmpty()) return
        val pts = anchors.map {
            ChartCoord.timeToX(it.timeMs, history, viewport, plotWidth) to
                ChartCoord.priceToY(it.price, viewport, plotHeight)
        }
        if (pts.any { !it.first.isFinite() || !it.second.isFinite() }) return

        applyStroke(style)
        val kind = drawing.geometryKind
        val hideText = style?.get("hide_text") == true
        val text = if (hideText) "" else drawing.text

        when (kind) {
            "horizontal_line" -> {
                val y = pts[0].second
                canvas.drawLine(0f, y, plotWidth, y, stroke)
                if (text.isNotEmpty()) {
                    applyText(style, stroke.color)
                    canvas.drawText(text, 8 * dp, y - 5 * dp, label)
                }
            }
            "horizontal_ray" -> {
                val (x0, y) = pts[0]
                canvas.drawLine(x0, y, plotWidth, y, stroke)
                if (text.isNotEmpty()) {
                    applyText(style, stroke.color)
                    canvas.drawText(text, max(4 * dp, x0 + 6 * dp), y - 5 * dp, label)
                }
            }
            "vertical_line" -> {
                val x = pts[0].first
                canvas.drawLine(x, 0f, x, plotHeight, stroke)
                if (text.isNotEmpty()) {
                    applyText(style, stroke.color)
                    canvas.drawText(text, x + 5 * dp, 18 * dp, label)
                }
            }
            "crossline" -> {
                val (x, y) = pts[0]
                canvas.drawLine(0f, y, plotWidth, y, stroke)
                canvas.drawLine(x, 0f, x, plotHeight, stroke)
            }
            "trend_line", "ray", "info_line", "extended_line", "trend_angle", "arrow", "arrow_marker" -> {
                val (x0, y0) = pts[0]
                val (x1, y1) = pts[1]
                val extLeft = kind == "extended_line" || style?.get("extend_left") == true
                val extRight = kind == "extended_line" || kind == "ray" || style?.get("extend_right") == true
                val (sx, sy, ex, ey) = extendedSegment(x0, y0, x1, y1, extLeft, extRight, plotWidth, plotHeight)
                if (kind == "arrow_marker") stroke.strokeWidth = max(stroke.strokeWidth, 4 * dp)
                canvas.drawLine(sx, sy, ex, ey, stroke)
                if (kind == "arrow" || kind == "arrow_marker" || style?.get("head_end") == "arrow") {
                    drawArrowHead(canvas, x0, y0, x1, y1, stroke.color)
                }
                if (style?.get("head_start") == "arrow") {
                    drawArrowHead(canvas, x1, y1, x0, y0, stroke.color)
                }
                if (style?.get("middle_point") == true) {
                    fill.color = stroke.color
                    canvas.drawCircle((x0 + x1) * .5f, (y0 + y1) * .5f, 3 * dp, fill)
                }
                if (text.isNotEmpty()) {
                    applyText(style, stroke.color)
                    canvas.drawText(text, (x0 + x1) * .5f, (y0 + y1) * .5f - 6 * dp, label)
                }
            }
            "arrow_mark" -> {
                val (x, y) = pts[0]
                val up = drawing.subKind != "down"
                val size = 8 * dp
                path.rewind()
                if (up) {
                    path.moveTo(x, y - size)
                    path.lineTo(x - size * .8f, y + size * .6f)
                    path.lineTo(x + size * .8f, y + size * .6f)
                } else {
                    path.moveTo(x, y + size)
                    path.lineTo(x - size * .8f, y - size * .6f)
                    path.lineTo(x + size * .8f, y - size * .6f)
                }
                path.close()
                fill.color = stroke.color
                canvas.drawPath(path, fill)
                if (text.isNotEmpty()) {
                    applyText(style, stroke.color)
                    canvas.drawText(text, x + size + 3 * dp, y + 4 * dp, label)
                }
            }
            "rectangle" -> {
                val left = min(pts[0].first, pts[1].first)
                val right = max(pts[0].first, pts[1].first)
                val top = min(pts[0].second, pts[1].second)
                val bottom = max(pts[0].second, pts[1].second)
                rect.set(left, top, right, bottom)
                if (applyFill(style)) canvas.drawRect(rect, fill)
                canvas.drawRect(rect, stroke)
                val mid = style?.get("middle_line") as? Map<*, *>
                if (mid?.get("enabled") == true) {
                    stroke.color = rgba(mid["color"], stroke.color)
                    stroke.pathEffect = dashed
                    val my = (top + bottom) * .5f
                    canvas.drawLine(left, my, right, my, stroke)
                    stroke.pathEffect = null
                }
                if (text.isNotEmpty()) {
                    applyText(style, stroke.color)
                    canvas.drawText(text, left + 6 * dp, top + label.textSize + 4 * dp, label)
                }
            }
            "ellipse" -> {
                rect.set(
                    min(pts[0].first, pts[1].first), min(pts[0].second, pts[1].second),
                    max(pts[0].first, pts[1].first), max(pts[0].second, pts[1].second)
                )
                if (applyFill(style)) canvas.drawOval(rect, fill)
                canvas.drawOval(rect, stroke)
            }
            "circle" -> {
                val r = hypot(pts[1].first - pts[0].first, pts[1].second - pts[0].second)
                if (applyFill(style)) canvas.drawCircle(pts[0].first, pts[0].second, r, fill)
                canvas.drawCircle(pts[0].first, pts[0].second, r, stroke)
            }
            "triangle" -> {
                if (pts.size >= 3) {
                    path.rewind()
                    path.moveTo(pts[0].first, pts[0].second)
                    path.lineTo(pts[1].first, pts[1].second)
                    path.lineTo(pts[2].first, pts[2].second)
                    path.close()
                    if (applyFill(style)) canvas.drawPath(path, fill)
                    canvas.drawPath(path, stroke)
                }
            }
            "parallel_channel", "flat_channel" -> {
                if (pts.size >= 3) {
                    val (x0, y0) = pts[0]
                    val (x1, y1) = pts[1]
                    val (x2, y2) = pts[2]
                    val dy = if (kind == "parallel_channel") {
                        val t = if (abs(x1 - x0) > 1e-3f) (x2 - x0) / (x1 - x0) else 0f
                        y2 - (y0 + t * (y1 - y0))
                    } else 0f
                    val y2a = if (kind == "parallel_channel") y0 + dy else y2
                    val y2b = if (kind == "parallel_channel") y1 + dy else y2
                    path.rewind()
                    path.moveTo(x0, y0)
                    path.lineTo(x1, y1)
                    path.lineTo(x1, y2b)
                    path.lineTo(x0, y2a)
                    path.close()
                    if (applyFill(style)) canvas.drawPath(path, fill)
                    canvas.drawLine(x0, y0, x1, y1, stroke)
                    canvas.drawLine(x0, y2a, x1, y2b, stroke)
                }
            }
            "brush", "highlighter", "path", "polyline", "curve", "double_curve", "arc", "pattern", "wave" -> {
                if (pts.size >= 2) {
                    if (kind == "brush") {
                        val w = ((drawing.shape["width"] as? Number)?.toFloat() ?: 2f).coerceIn(1f, 24f)
                        stroke.strokeWidth = w * dp
                    }
                    path.rewind()
                    path.moveTo(pts[0].first, pts[0].second)
                    for (i in 1 until pts.size) path.lineTo(pts[i].first, pts[i].second)
                    if (kind == "polyline" && drawing.geometryBody?.get("closed") == true) {
                        path.close()
                        if (applyFill(style)) canvas.drawPath(path, fill)
                    }
                    canvas.drawPath(path, stroke)
                }
            }
            "annotation" -> {
                val (x, y) = pts[0]
                val sub = drawing.subKind ?: "text"
                val shown = when (sub) {
                    "price_label" -> buildString {
                        append(priceFormat.price(anchors[0].price))
                        if (text.isNotEmpty()) append(" ").append(text)
                    }
                    "flag_mark" -> text.ifEmpty { "⚑" }
                    "pin" -> text.ifEmpty { "•" }
                    else -> text.ifEmpty { "Text" }
                }
                if (sub == "pin") {
                    fill.color = stroke.color
                    canvas.drawCircle(x, y, 6 * dp, fill)
                    if (selected && text.isNotEmpty()) drawBox(canvas, x + 8 * dp, y - 16 * dp, text, style)
                } else if (sub == "flag_mark") {
                    canvas.drawLine(x, y, x, y - 18 * dp, stroke)
                    fill.color = stroke.color
                    canvas.drawRect(x, y - 18 * dp, x + 12 * dp, y - 10 * dp, fill)
                } else {
                    drawBox(canvas, x, y, shown, style, forceBg = sub != "text")
                }
            }
            "leader" -> {
                val (ax, ay) = pts[0]
                val (lx, ly) = pts[1]
                canvas.drawLine(ax, ay, lx, ly, stroke)
                fill.color = stroke.color
                canvas.drawCircle(ax, ay, 3.5f * dp, fill)
                val bodyText = when (drawing.subKind) {
                    "price_note" -> listOf(priceFormat.price(anchors[0].price), text)
                        .filter { it.isNotEmpty() }.joinToString("\n")
                    else -> text.ifEmpty { "Note" }
                }
                drawBox(canvas, lx, ly, bodyText, style, centered = true, forceBg = true)
            }
            "signpost" -> {
                val (ax, ay) = pts[0]
                val ly = pts[1].second
                canvas.drawLine(ax, ay, ax, ly, stroke)
                fill.color = stroke.color
                canvas.drawCircle(ax, ay, 4 * dp, fill)
                drawBox(canvas, ax, ly, text.ifEmpty { "★" }, style, centered = true, forceBg = true)
            }
            "image" -> {
                val (x, y) = pts[0]
                val body = drawing.geometryBody
                val sizeList = body?.get("size") as? List<*>
                val w = (((sizeList?.getOrNull(0) as? Number)?.toFloat() ?: 120f) * dp).coerceIn(16 * dp, plotWidth)
                val h = (((sizeList?.getOrNull(1) as? Number)?.toFloat() ?: 80f) * dp).coerceIn(16 * dp, plotHeight)
                val opacity = ((body?.get("opacity") as? Number)?.toFloat() ?: 1f).coerceIn(0.05f, 1f)
                rect.set(x, y, x + w, y + h)
                val bmp = drawing.assetId?.let(bitmaps::get)
                if (bmp != null && !bmp.isRecycled) {
                    bitmapPaint.alpha = (opacity * 255).toInt().coerceIn(12, 255)
                    canvas.drawBitmap(bmp, null, rect, bitmapPaint)
                } else {
                    fill.color = palette.fill
                    canvas.drawRect(rect, fill)
                    canvas.drawRect(rect, stroke)
                }
                if (selected) {
                    stroke.color = palette.text
                    stroke.strokeWidth = 1.5f * dp
                    stroke.pathEffect = null
                    canvas.drawRect(rect, stroke)
                }
            }
            "position" -> {
                if (pts.size >= 3) {
                    val (ex, ey) = pts[0]
                    val (tx, ty) = pts[1]
                    val (_, sy) = pts[2]
                    val left = min(ex, tx)
                    val right = max(ex, tx)
                    fill.color = Color.argb(56, 8, 153, 129)
                    canvas.drawRect(left, min(ey, ty), right, max(ey, ty), fill)
                    fill.color = Color.argb(56, 242, 54, 69)
                    canvas.drawRect(left, min(ey, sy), right, max(ey, sy), fill)
                    stroke.color = palette.text
                    stroke.strokeWidth = 1.2f * dp
                    canvas.drawLine(left, ey, right, ey, stroke)
                }
            }
            "fib", "gann" -> {
                if (pts.size >= 2) {
                    val left = min(pts[0].first, pts[1].first)
                    val right = max(pts[0].first, pts[1].first)
                    val p0 = anchors[0].price
                    val p1 = anchors[1].price
                    stroke.pathEffect = dashed
                    canvas.drawLine(pts[0].first, pts[0].second, pts[1].first, pts[1].second, stroke)
                    stroke.pathEffect = null
                    for (ratio in listOf(0.0, 0.236, 0.382, 0.5, 0.618, 0.786, 1.0)) {
                        val py = ChartCoord.priceToY(p1 + (p0 - p1) * ratio, viewport, plotHeight)
                        if (py.isFinite()) canvas.drawLine(left, py, right, py, stroke)
                    }
                }
            }
            "pitchfork" -> {
                if (pts.size >= 3) {
                    val mx = (pts[1].first + pts[2].first) * .5f
                    val my = (pts[1].second + pts[2].second) * .5f
                    val (_, _, ex, ey) = extendedSegment(pts[0].first, pts[0].second, mx, my, false, true, plotWidth, plotHeight)
                    canvas.drawLine(pts[0].first, pts[0].second, ex, ey, stroke)
                    val dx = ex - pts[0].first
                    val dy = ey - pts[0].second
                    canvas.drawLine(pts[1].first, pts[1].second, pts[1].first + dx, pts[1].second + dy, stroke)
                    canvas.drawLine(pts[2].first, pts[2].second, pts[2].first + dx, pts[2].second + dy, stroke)
                }
            }
            else -> {
                if (pts.size == 1) {
                    fill.color = stroke.color
                    canvas.drawCircle(pts[0].first, pts[0].second, 4 * dp, fill)
                } else {
                    path.rewind()
                    path.moveTo(pts[0].first, pts[0].second)
                    for (i in 1 until pts.size) path.lineTo(pts[i].first, pts[i].second)
                    canvas.drawPath(path, stroke)
                }
            }
        }

        if (selected) {
            stroke.pathEffect = null
            val handleRadius = if (drawing.locked) 4 * dp else 5.5f * dp
            val handlePoints = if (pts.size > 8) listOf(pts.first(), pts.last()) else pts
            for ((hx, hy) in handlePoints) {
                fill.color = palette.base
                canvas.drawCircle(hx, hy, handleRadius, fill)
                stroke.color = if (drawing.locked) palette.muted else palette.text
                stroke.strokeWidth = 2 * dp
                canvas.drawCircle(hx, hy, handleRadius, stroke)
            }
        }
    }

    private fun drawBox(
        canvas: Canvas,
        x: Float,
        y: Float,
        text: String,
        style: Map<*, *>?,
        centered: Boolean = false,
        forceBg: Boolean = false
    ) {
        val lines = text.split('\n').take(8)
        applyText(style, palette.text)
        val padH = 7 * dp
        val padV = 5 * dp
        val lineH = label.textSize * 1.25f
        val maxW = lines.maxOfOrNull { label.measureText(it) } ?: 0f
        val boxW = maxW + padH * 2
        val boxH = lines.size * lineH + padV * 2
        val left = if (centered) x - boxW * .5f else x
        val top = if (centered) y - boxH * .5f else y
        rect.set(left, top, left + boxW, top + boxH)
        val fillApplied = applyFill(style)
        if (fillApplied || forceBg) {
            if (!fillApplied) fill.color = palette.floating
            canvas.drawRoundRect(rect, 6 * dp, 6 * dp, fill)
        }
        val border = style?.get("border") as? Map<*, *>
        if (border?.get("enabled") == true || forceBg) {
            stroke.color = rgba(border?.get("color"), palette.line)
            stroke.strokeWidth = max(1f, ((border?.get("width") as? Number)?.toFloat() ?: 1f) * dp)
            stroke.pathEffect = null
            canvas.drawRoundRect(rect, 6 * dp, 6 * dp, stroke)
        }
        var ty = top + padV + label.textSize * .9f
        for (line in lines) {
            canvas.drawText(line, left + padH, ty, label)
            ty += lineH
        }
    }

    private fun drawArrowHead(canvas: Canvas, x0: Float, y0: Float, x1: Float, y1: Float, color: Int) {
        val angle = atan2((y1 - y0).toDouble(), (x1 - x0).toDouble())
        val len = 10 * dp
        val spread = 0.45
        stroke.color = color
        stroke.pathEffect = null
        canvas.drawLine(x1, y1, (x1 - len * cos(angle - spread)).toFloat(), (y1 - len * sin(angle - spread)).toFloat(), stroke)
        canvas.drawLine(x1, y1, (x1 - len * cos(angle + spread)).toFloat(), (y1 - len * sin(angle + spread)).toFloat(), stroke)
    }

    private fun extendedSegment(
        x0: Float, y0: Float, x1: Float, y1: Float,
        left: Boolean, right: Boolean, w: Float, h: Float
    ): FloatArray {
        val dx = x1 - x0
        val dy = y1 - y0
        val dist = hypot(dx, dy)
        if (dist < 1e-3f) return floatArrayOf(x0, y0, x1, y1)
        val scale = max(w, h) * 4f / dist
        val sx = if (left) x0 - dx * scale else x0
        val sy = if (left) y0 - dy * scale else y0
        val ex = if (right) x1 + dx * scale else x1
        val ey = if (right) y1 + dy * scale else y1
        return floatArrayOf(sx, sy, ex, ey)
    }

    fun hitHandle(
        tapX: Float, tapY: Float,
        drawing: WorkspaceDrawing,
        history: History, viewport: Viewport, plotWidth: Float, plotHeight: Float
    ): Int? {
        if (drawing.locked || drawing.isBrush) return null
        val anchors = drawing.anchors()
        if (anchors.size > 8) return null
        val radius = 24 * dp
        var best = -1
        var bestDist = radius
        for (i in anchors.indices) {
            val px = ChartCoord.timeToX(anchors[i].timeMs, history, viewport, plotWidth)
            val py = ChartCoord.priceToY(anchors[i].price, viewport, plotHeight)
            if (!px.isFinite() || !py.isFinite()) continue
            val d = hypot(tapX - px, tapY - py)
            if (d <= bestDist) {
                bestDist = d
                best = i
            }
        }
        return best.takeIf { it >= 0 }
    }

    fun hitDrawing(
        tapX: Float, tapY: Float,
        visibleItems: List<WorkspaceArtwork.Item>,
        history: History, viewport: Viewport, plotWidth: Float, plotHeight: Float
    ): WorkspaceArtwork.Item? {
        val tol = 22 * dp
        for (item in visibleItems.asReversed()) {
            if (hitOne(tapX, tapY, item.drawing, history, viewport, plotWidth, plotHeight, tol)) {
                return item
            }
        }
        return null
    }

    private fun hitOne(
        tapX: Float, tapY: Float,
        drawing: WorkspaceDrawing,
        history: History, viewport: Viewport, plotWidth: Float, plotHeight: Float, tol: Float
    ): Boolean {
        val anchors = drawing.anchors()
        if (anchors.isEmpty()) return false
        val pts = anchors.map {
            ChartCoord.timeToX(it.timeMs, history, viewport, plotWidth) to
                ChartCoord.priceToY(it.price, viewport, plotHeight)
        }
        if (pts.any { !it.first.isFinite() || !it.second.isFinite() }) return false
        return when (drawing.geometryKind) {
            "horizontal_line" -> abs(tapY - pts[0].second) <= tol
            "horizontal_ray" -> tapX >= pts[0].first - tol && abs(tapY - pts[0].second) <= tol
            "vertical_line" -> abs(tapX - pts[0].first) <= tol
            "crossline" -> abs(tapX - pts[0].first) <= tol || abs(tapY - pts[0].second) <= tol
            "rectangle", "ellipse" -> {
                val left = min(pts[0].first, pts[1].first) - tol * .5f
                val right = max(pts[0].first, pts[1].first) + tol * .5f
                val top = min(pts[0].second, pts[1].second) - tol * .5f
                val bottom = max(pts[0].second, pts[1].second) + tol * .5f
                tapX in left..right && tapY in top..bottom
            }
            "image" -> {
                val sizeList = drawing.geometryBody?.get("size") as? List<*>
                val w = (((sizeList?.getOrNull(0) as? Number)?.toFloat() ?: 120f) * dp).coerceIn(16 * dp, plotWidth)
                val h = (((sizeList?.getOrNull(1) as? Number)?.toFloat() ?: 80f) * dp).coerceIn(16 * dp, plotHeight)
                tapX in (pts[0].first - tol * .5f)..(pts[0].first + w + tol * .5f) &&
                    tapY in (pts[0].second - tol * .5f)..(pts[0].second + h + tol * .5f)
            }
            "annotation", "leader", "signpost" -> {
                pts.any { hypot(tapX - it.first, tapY - it.second) <= tol * 1.4f } ||
                    (pts.size >= 2 && distToSegment(tapX, tapY, pts[0].first, pts[0].second, pts[1].first, pts[1].second) <= tol)
            }
            else -> {
                if (pts.size == 1) hypot(tapX - pts[0].first, tapY - pts[0].second) <= tol
                else pts.zipWithNext().any { (a, b) -> distToSegment(tapX, tapY, a.first, a.second, b.first, b.second) <= tol }
            }
        }
    }

    private fun distToSegment(px: Float, py: Float, x0: Float, y0: Float, x1: Float, y1: Float): Float {
        val dx = x1 - x0
        val dy = y1 - y0
        val len2 = dx * dx + dy * dy
        if (len2 < 1e-4f) return hypot(px - x0, py - y0)
        val t = (((px - x0) * dx + (py - y0) * dy) / len2).coerceIn(0f, 1f)
        return hypot(px - (x0 + t * dx), py - (y0 + t * dy))
    }
}
