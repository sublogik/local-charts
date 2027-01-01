package com.sublogik.localcharts.drawing

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import com.sublogik.localcharts.ui.Palette
import com.sublogik.localcharts.ui.dp
import com.sublogik.localcharts.ui.inter
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin

/**
 * High-performance Android Canvas renderer for all 86 drawing tools, active drafts,
 * selection handles, temporary Ruler HUD, and the 2.2× vector Magnifier Loupe.
 * Reuses paints/paths to keep per-frame allocations near zero.
 */
internal class DrawingCanvas(
    context: Context,
    private val palette: Palette,
    private val store: DrawingStore?
) {
    private val dp = context.dp
    private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = context.inter()
        fontFeatureSettings = "tnum"
    }
    private val boldTextPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = context.inter(strong = true)
        fontFeatureSettings = "tnum"
    }
    private val dashed = DashPathEffect(floatArrayOf(6f * dp, 4f * dp), 0f)
    private val dotted = DashPathEffect(floatArrayOf(2f * dp, 3.5f * dp), 0f)
    private val path = Path()
    private val rect = RectF()
    private val clipPath = Path()
    private val bitmapCache = object : LinkedHashMap<String, Bitmap>(8, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Bitmap>?): Boolean = size > 12
    }
    private val missingAssets = HashSet<String>()
    private var syncedPictures: Map<String, ByteArray> = emptyMap()

    fun setSyncedPictures(pictures: Map<String, ByteArray>) {
        if (syncedPictures === pictures) return
        syncedPictures = pictures
        for (hash in pictures.keys) missingAssets.remove(hash)
    }

    fun invalidateAsset(assetHash: String) {
        missingAssets.remove(assetHash)
        bitmapCache.remove(assetHash)
    }

    fun clearCache() {
        bitmapCache.clear()
        missingAssets.clear()
    }

    /** Draws all visible persisted drawings, active draft, selection handles, and temporary ruler. */
    fun drawAll(
        canvas: Canvas,
        engine: DrawingEngine,
        coords: ChartCoords,
        intervalLabel: String?
    ) {
        // 1. Persisted drawings bottom-to-top by stacking order z
        for (drawing in engine.drawings) {
            if (!drawing.isVisibleOn(intervalLabel)) continue
            val projected = DrawingGeometry.project(drawing, coords)
            drawProjected(canvas, projected, alpha = 255)
            if (drawing.id == engine.selectedId) {
                drawHandles(canvas, projected.handles, drawing.locked)
            }
        }

        // 2. Active multi-point / freehand draft preview
        val preview = engine.previewDrawing(coords)
        if (preview != null) {
            val proj = DrawingGeometry.project(preview, coords)
            drawProjected(canvas, proj, alpha = 215)
            drawHandles(canvas, proj.handles, locked = false)
        } else if (engine.draftAnchors.isNotEmpty() && engine.activeTool != DrawingTool.RULER) {
            val draftHandles = engine.draftAnchors.mapIndexed { idx, a ->
                ScreenHandle(idx, coords.timeToX(a.timeMs), coords.priceToY(a.price))
            }
            drawHandles(canvas, draftHandles, locked = false)
        }

        // 3. Temporary Ruler (never persisted / synced)
        val ruler = engine.ruler
        if (ruler != null) {
            drawRuler(canvas, ruler, coords)
        } else if (engine.activeTool == DrawingTool.RULER && engine.draftAnchors.size == 1) {
            val a = engine.draftAnchors[0]
            drawHandles(canvas, listOf(ScreenHandle(0, coords.timeToX(a.timeMs), coords.priceToY(a.price))), false)
        }
    }

    /** Draws a 2.2× vector magnifier loupe centered on `(focusX, focusY)` using zero bitmap allocation. */
    fun drawLoupe(
        canvas: Canvas,
        focusX: Float,
        focusY: Float,
        plotWidth: Float,
        plotHeight: Float,
        drawScene: (Canvas) -> Unit
    ) {
        val radius = 48f * dp
        val margin = 12f * dp
        val centerX = if (focusX < plotWidth * 0.45f) plotWidth - radius - margin else radius + margin
        val centerY = min(plotHeight - radius - margin, radius + margin + 28f * dp)

        canvas.save()
        clipPath.rewind()
        clipPath.addCircle(centerX, centerY, radius, Path.Direction.CW)
        canvas.clipPath(clipPath)
        fillPaint.color = palette.plot
        canvas.drawCircle(centerX, centerY, radius, fillPaint)
        canvas.translate(centerX, centerY)
        canvas.scale(2.2f, 2.2f)
        canvas.translate(-focusX, -focusY)
        drawScene(canvas)
        canvas.restore()

        // Crosshair reticle inside loupe
        strokePaint.pathEffect = null
        strokePaint.color = palette.muted
        strokePaint.strokeWidth = 1f * dp
        canvas.drawLine(centerX - 10f * dp, centerY, centerX + 10f * dp, centerY, strokePaint)
        canvas.drawLine(centerX, centerY - 10f * dp, centerX, centerY + 10f * dp, strokePaint)

        // Neutral flat border ring
        strokePaint.color = palette.edge
        strokePaint.strokeWidth = 1.5f * dp
        canvas.drawCircle(centerX, centerY, radius, strokePaint)
    }

    private fun drawProjected(canvas: Canvas, p: ProjectedDrawing, alpha: Int) {
        // Filled rects & polygons first
        for (r in p.rects) {
            if (r.fillColor != null) {
                fillPaint.color = scaleAlpha(r.fillColor, alpha)
                canvas.drawRect(r.left, r.top, r.right, r.bottom, fillPaint)
            }
            if (r.widthDp > 0f && r.strokeColor != 0) {
                applyStroke(r.strokeColor, r.widthDp, r.dash, alpha)
                canvas.drawRect(r.left, r.top, r.right, r.bottom, strokePaint)
            }
        }
        for (imgBox in p.images) {
            drawImageBox(canvas, imgBox)
        }
        for (poly in p.polylines) {
            if (poly.points.size < 2) continue
            path.rewind()
            path.moveTo(poly.points[0].x, poly.points[0].y)
            for (i in 1 until poly.points.size) path.lineTo(poly.points[i].x, poly.points[i].y)
            if (poly.closed) path.close()
            if (poly.fillColor != null) {
                fillPaint.color = scaleAlpha(poly.fillColor, alpha)
                canvas.drawPath(path, fillPaint)
            }
            if (poly.widthDp > 0f) {
                applyStroke(poly.color, poly.widthDp, poly.dash, alpha)
                canvas.drawPath(path, strokePaint)
            }
        }
        for (c in p.circles) {
            if (c.fillColor != null) {
                fillPaint.color = scaleAlpha(c.fillColor, alpha)
                canvas.drawCircle(c.cx, c.cy, c.radius, fillPaint)
            }
            applyStroke(c.strokeColor, c.widthDp, c.dash, alpha)
            canvas.drawCircle(c.cx, c.cy, c.radius, strokePaint)
        }
        for (o in p.ovals) {
            rect.set(o.left, o.top, o.right, o.bottom)
            if (o.fillColor != null) {
                fillPaint.color = scaleAlpha(o.fillColor, alpha)
                canvas.drawOval(rect, fillPaint)
            }
            applyStroke(o.strokeColor, o.widthDp, o.dash, alpha)
            canvas.drawOval(rect, strokePaint)
        }
        for (a in p.arcs) {
            rect.set(a.left, a.top, a.right, a.bottom)
            if (a.fillColor != null) {
                fillPaint.color = scaleAlpha(a.fillColor, alpha)
                canvas.drawArc(rect, a.startDeg, a.sweepDeg, a.useCenter, fillPaint)
            }
            applyStroke(a.strokeColor, a.widthDp, a.dash, alpha)
            canvas.drawArc(rect, a.startDeg, a.sweepDeg, a.useCenter, strokePaint)
        }
        for (s in p.segments) {
            applyStroke(s.color, s.widthDp, s.dash, alpha)
            canvas.drawLine(s.x1, s.y1, s.x2, s.y2, strokePaint)
            if (s.headEnd == LineEnd.ARROW) drawArrowHead(canvas, s.x1, s.y1, s.x2, s.y2, s.color, s.widthDp, alpha)
            if (s.headStart == LineEnd.ARROW) drawArrowHead(canvas, s.x2, s.y2, s.x1, s.y1, s.color, s.widthDp, alpha)
        }
        for (l in p.labels) {
            drawLabel(canvas, l)
        }
        strokePaint.pathEffect = null
    }

    private fun drawImageBox(canvas: Canvas, box: ScreenImageBox) {
        val bmp = loadBitmap(box.image.asset)
        rect.set(box.left, box.top, box.right, box.bottom)
        if (bmp != null) {
            fillPaint.alpha = (box.image.opacity.coerceIn(0.05f, 1f) * 255f).toInt()
            canvas.drawBitmap(bmp, null, rect, fillPaint)
            fillPaint.alpha = 255
        } else {
            drawLabel(canvas, ScreenLabel((box.left + box.right) * 0.5f, (box.top + box.bottom) * 0.5f, box.image.name.take(20), palette.muted))
        }
    }

    private fun loadBitmap(assetHash: String): Bitmap? {
        bitmapCache[assetHash]?.let { return it }
        if (assetHash in missingAssets) return null
        val bytes = syncedPictures[assetHash] ?: store?.loadImageAsset(assetHash)
        if (bytes == null) {
            missingAssets.add(assetHash)
            return null
        }
        val bmp = runCatching { BitmapFactory.decodeByteArray(bytes, 0, bytes.size) }.getOrNull()
        if (bmp == null) {
            missingAssets.add(assetHash)
            return null
        }
        bitmapCache[assetHash] = bmp
        return bmp
    }

    private fun drawArrowHead(
        canvas: Canvas, fromX: Float, fromY: Float, tipX: Float, tipY: Float,
        color: Int, widthDp: Float, alpha: Int
    ) {
        val angle = atan2((tipY - fromY).toDouble(), (tipX - fromX).toDouble())
        val len = max(10f, widthDp * 3.2f) * dp
        val spread = 0.42
        val xA = tipX - (len * cos(angle - spread)).toFloat()
        val yA = tipY - (len * sin(angle - spread)).toFloat()
        val xB = tipX - (len * cos(angle + spread)).toFloat()
        val yB = tipY - (len * sin(angle + spread)).toFloat()
        path.rewind()
        path.moveTo(tipX, tipY)
        path.lineTo(xA, yA)
        path.lineTo(xB, yB)
        path.close()
        fillPaint.color = scaleAlpha(color, alpha)
        canvas.drawPath(path, fillPaint)
    }

    private fun drawLabel(canvas: Canvas, l: ScreenLabel) {
        val paint = if (l.bold) boldTextPaint else textPaint
        paint.textSize = l.sizeSp * dp
        paint.textAlign = if (l.alignCenter) Paint.Align.CENTER else Paint.Align.LEFT
        val width = paint.measureText(l.text)
        val padX = 6f * dp
        val padY = 4f * dp
        if (l.backgroundColor != null) {
            val left = if (l.alignCenter) l.x - width * 0.5f - padX else l.x - padX
            val right = left + width + padX * 2f
            val top = l.y - paint.textSize - padY * 0.4f
            val bottom = l.y + padY * 1.4f
            rect.set(left, top, right, bottom)
            fillPaint.color = l.backgroundColor
            canvas.drawRoundRect(rect, 4f * dp, 4f * dp, fillPaint)
        }
        paint.color = l.color
        canvas.drawText(l.text, l.x, l.y, paint)
    }

    private fun drawHandles(canvas: Canvas, handles: List<ScreenHandle>, locked: Boolean) {
        val outerR = 6.5f * dp
        val innerR = 3.5f * dp
        strokePaint.pathEffect = null
        strokePaint.strokeWidth = 1.6f * dp
        for (h in handles) {
            fillPaint.color = palette.base
            canvas.drawCircle(h.x, h.y, outerR, fillPaint)
            strokePaint.color = if (locked) palette.muted else palette.text
            canvas.drawCircle(h.x, h.y, outerR, strokePaint)
            fillPaint.color = if (locked) palette.amber else palette.text
            canvas.drawCircle(h.x, h.y, innerR, fillPaint)
        }
    }

    private fun drawRuler(canvas: Canvas, m: RulerMeasurement, coords: ChartCoords) {
        val x1 = coords.timeToX(m.a.timeMs)
        val y1 = coords.priceToY(m.a.price)
        val x2 = coords.timeToX(m.b.timeMs)
        val y2 = coords.priceToY(m.b.price)
        val rising = m.priceDelta >= 0.0
        val accent = if (rising) palette.positive else palette.negative
        val left = min(x1, x2); val right = max(x1, x2)
        val top = min(y1, y2); val bottom = max(y1, y2)

        fillPaint.color = (accent and 0x00FFFFFF) or 0x26000000
        canvas.drawRect(left, top, right, bottom, fillPaint)
        applyStroke(accent, 1.3f, LineDash.DASHED, 255)
        canvas.drawRect(left, top, right, bottom, strokePaint)
        canvas.drawLine(x1, y1, x2, y2, strokePaint)
        strokePaint.pathEffect = null

        val summary = DrawingGeometry.formatMeasureSummary(m)
        val hudY = if (top > 36f * dp) top - 10f * dp else bottom + 22f * dp
        val hudX = ((left + right) * 0.5f).coerceIn(72f * dp, max(72f * dp, coords.plotWidth - 72f * dp))
        drawLabel(canvas, ScreenLabel(hudX, hudY, summary, palette.inverseText, accent, sizeSp = 12f, bold = true))
    }

    private fun applyStroke(color: Int, widthDp: Float, dash: LineDash, alpha: Int) {
        strokePaint.color = scaleAlpha(color, alpha)
        strokePaint.strokeWidth = max(1f, widthDp * dp)
        strokePaint.pathEffect = when (dash) {
            LineDash.SOLID -> null
            LineDash.DASHED -> dashed
            LineDash.DOTTED -> dotted
        }
    }

    private fun scaleAlpha(argb: Int, alpha: Int): Int {
        if (alpha >= 255) return argb
        val a = (((argb ushr 24) and 0xFF) * alpha) / 255
        return (argb and 0x00FFFFFF) or (a shl 24)
    }
}
