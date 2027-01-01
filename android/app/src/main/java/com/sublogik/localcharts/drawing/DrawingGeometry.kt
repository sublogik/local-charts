package com.sublogik.localcharts.drawing

import com.sublogik.localcharts.model.Candle
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.hypot
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sin
import kotlin.math.sqrt

/** Pure coordinate bridge between chart market space (UTC ms, price) and plot pixels. */
interface ChartCoords {
    val plotWidth: Float
    val plotHeight: Float
    val dp: Float
    val candles: List<Candle>
    val logarithmic: Boolean
    val intervalMs: Long

    fun timeToX(timeMs: Long): Float
    fun xToTime(x: Float): Long
    fun priceToY(price: Double): Float
    fun yToPrice(y: Float): Double
    fun barIndexAtTime(timeMs: Long): Double
    fun timeAtBarIndex(index: Double): Long
}

data class ScreenPoint(val x: Float, val y: Float)

data class ScreenSegment(
    val x1: Float, val y1: Float, val x2: Float, val y2: Float,
    val color: Int, val widthDp: Float = 1.5f, val dash: LineDash = LineDash.SOLID,
    val headStart: LineEnd = LineEnd.PLAIN, val headEnd: LineEnd = LineEnd.PLAIN
)

data class ScreenPolyline(
    val points: List<ScreenPoint>,
    val color: Int, val widthDp: Float = 2f, val dash: LineDash = LineDash.SOLID,
    val closed: Boolean = false, val fillColor: Int? = null
)

data class ScreenRect(
    val left: Float, val top: Float, val right: Float, val bottom: Float,
    val strokeColor: Int, val widthDp: Float = 1.5f, val dash: LineDash = LineDash.SOLID,
    val fillColor: Int? = null
)

data class ScreenCircle(
    val cx: Float, val cy: Float, val radius: Float,
    val strokeColor: Int, val widthDp: Float = 1.5f, val dash: LineDash = LineDash.SOLID,
    val fillColor: Int? = null
)

data class ScreenOval(
    val left: Float, val top: Float, val right: Float, val bottom: Float,
    val strokeColor: Int, val widthDp: Float = 1.5f, val dash: LineDash = LineDash.SOLID,
    val fillColor: Int? = null
)

data class ScreenArc(
    val left: Float, val top: Float, val right: Float, val bottom: Float,
    val startDeg: Float, val sweepDeg: Float,
    val strokeColor: Int, val widthDp: Float = 1.5f, val dash: LineDash = LineDash.SOLID,
    val fillColor: Int? = null, val useCenter: Boolean = false
)

data class ScreenLabel(
    val x: Float, val y: Float, val text: String,
    val color: Int, val backgroundColor: Int? = null, val sizeSp: Float = 12f,
    val bold: Boolean = false, val alignCenter: Boolean = true
)

data class ScreenImageBox(
    val left: Float, val top: Float, val right: Float, val bottom: Float,
    val image: ImageRef
)

data class ScreenHandle(val index: Int, val x: Float, val y: Float)

/** Pure projected screen geometry for one drawing (or draft preview). */
data class ProjectedDrawing(
    val segments: List<ScreenSegment> = emptyList(),
    val polylines: List<ScreenPolyline> = emptyList(),
    val rects: List<ScreenRect> = emptyList(),
    val circles: List<ScreenCircle> = emptyList(),
    val ovals: List<ScreenOval> = emptyList(),
    val arcs: List<ScreenArc> = emptyList(),
    val labels: List<ScreenLabel> = emptyList(),
    val images: List<ScreenImageBox> = emptyList(),
    val handles: List<ScreenHandle> = emptyList()
)

/**
 * Rolls back a sudden thumb roll-off spike within [WINDOW_MS] of finger lift (`UP`)
 * when the final move jumped more than [SPIKE_DP].
 */
class LiftoffFilter {
    private data class Sample(val x: Float, val y: Float, val timeMs: Long)
    private val ring = ArrayDeque<Sample>(8)

    fun reset() = ring.clear()

    fun record(x: Float, y: Float, timeMs: Long) {
        if (ring.size >= 8) ring.removeFirst()
        ring.addLast(Sample(x, y, timeMs))
    }

    fun resolveUp(upX: Float, upY: Float, upTimeMs: Long, dp: Float): ScreenPoint {
        if (ring.isEmpty()) return ScreenPoint(upX, upY)
        val thresholdPx = SPIKE_DP * dp
        // Find the most recent sample strictly before the 30 ms liftoff window
        val stable = ring.lastOrNull { upTimeMs - it.timeMs > WINDOW_MS } ?: ring.first()
        val last = ring.last()
        val jumpedAtLift = hypot((upX - stable.x).toDouble(), (upY - stable.y).toDouble()) > thresholdPx &&
            (upTimeMs - last.timeMs) <= WINDOW_MS
        val prevJump = if (ring.size >= 2) {
            val prev = ring[ring.size - 2]
            (upTimeMs - last.timeMs) <= WINDOW_MS &&
                hypot((last.x - prev.x).toDouble(), (last.y - prev.y).toDouble()) > thresholdPx
        } else false
        return when {
            prevJump -> ScreenPoint(ring[ring.size - 2].x, ring[ring.size - 2].y)
            jumpedAtLift -> ScreenPoint(stable.x, stable.y)
            else -> ScreenPoint(upX, upY)
        }
    }

    companion object {
        const val WINDOW_MS = 30L
        const val SPIKE_DP = 4f
    }
}

object DrawingGeometry {
    const val HANDLE_HIT_DP = 22f
    const val BODY_HIT_DP = 20f
    const val WEAK_MAGNET_DP = 20f
    private const val DEFAULT_TARGET_FRAC = 0.04
    private const val DEFAULT_STOP_FRAC = 0.02
    private const val DEFAULT_POS_BARS = 18

    /** Snaps a plot pixel coordinate to an [Anchor] using OHLC candle magnet rules. */
    fun snapAnchor(x: Float, y: Float, coords: ChartCoords, magnet: MagnetMode): Anchor {
        val rawTime = coords.xToTime(x)
        val rawPrice = coords.yToPrice(y)
        if (magnet == MagnetMode.OFF || coords.candles.isEmpty()) {
            return Anchor(rawTime, rawPrice)
        }
        val barIdx = coords.barIndexAtTime(rawTime).roundToInt().coerceIn(0, coords.candles.lastIndex)
        val bar = coords.candles[barIdx]
        val barTimeMs = bar.time * 1000L
        val barX = coords.timeToX(barTimeMs)
        val prices = doubleArrayOf(bar.open, bar.high, bar.low, bar.close)
        var bestPrice = rawPrice
        var bestDist = Double.MAX_VALUE
        for (p in prices) {
            val py = coords.priceToY(p)
            val dist = hypot((x - barX).toDouble(), (y - py).toDouble())
            if (dist < bestDist) {
                bestDist = dist
                bestPrice = p
            }
        }
        val maxDistPx = WEAK_MAGNET_DP * coords.dp
        return when (magnet) {
            MagnetMode.STRONG -> Anchor(barTimeMs, bestPrice)
            MagnetMode.WEAK -> if (bestDist <= maxDistPx) Anchor(barTimeMs, bestPrice) else Anchor(rawTime, rawPrice)
            MagnetMode.OFF -> Anchor(rawTime, rawPrice)
        }
    }

    /** Builds a valid persistent [ChartDrawing] for any of the 86 tools from placement anchors. */
    fun buildDrawing(
        tool: DrawingTool,
        id: Long,
        market: String,
        rawAnchors: List<Anchor>,
        z: Long,
        candles: List<Candle> = emptyList(),
        intervalMs: Long = 86_400_000L,
        closed: Boolean = false,
        text: String = "",
        image: ImageRef? = null,
        post: PostRef? = null,
        table: TableContent? = null,
        style: DrawingStyle = tool.defaultStyle()
    ): ChartDrawing? {
        if (tool.isTemporary || rawAnchors.isEmpty() || rawAnchors.size > ChartDrawing.MAX_POINTS) return null
        if (!rawAnchors.all(Anchor::isFinite)) return null
        val minPts = tool.placement.minPoints
        if (rawAnchors.size < minPts) return null

        val anchors: List<Anchor>
        var finalTable = table
        var finalImage = image
        var finalPost = post
        var finalBars: BarsCopy? = null
        var finalSeed = 0L
        var finalText = text

        when (tool) {
            DrawingTool.LONG_POSITION, DrawingTool.SHORT_POSITION -> {
                val entry = rawAnchors.first()
                val sign = if (tool == DrawingTool.LONG_POSITION) 1.0 else -1.0
                val unit = max(abs(entry.price) * DEFAULT_TARGET_FRAC, 1e-6)
                val targetPrice = entry.price + sign * unit
                val stopPrice = entry.price - sign * unit * (DEFAULT_STOP_FRAC / DEFAULT_TARGET_FRAC)
                val rightTime = entry.timeMs + max(intervalMs, 60_000L) * DEFAULT_POS_BARS
                anchors = if (rawAnchors.size >= 3) {
                    listOf(entry, rawAnchors[1], Anchor(rawAnchors[1].timeMs, rawAnchors[2].price))
                } else {
                    listOf(entry, Anchor(rightTime, targetPrice), Anchor(rightTime, stopPrice))
                }
            }
            DrawingTool.FLAT_CHANNEL -> {
                val a = rawAnchors[0]
                val b = rawAnchors[1]
                val c = rawAnchors[2]
                anchors = listOf(a, b, Anchor(midTime(a.timeMs, b.timeMs), c.price))
            }
            DrawingTool.DISJOINT_CHANNEL -> {
                val a = rawAnchors[0]
                val b = rawAnchors[1]
                val c = rawAnchors[2]
                val d = if (rawAnchors.size >= 4) rawAnchors[3] else Anchor(
                    c.timeMs + (b.timeMs - a.timeMs),
                    c.price + (b.price - a.price)
                )
                anchors = listOf(a, b, c, d)
            }
            DrawingTool.SIGNPOST -> {
                val a = rawAnchors[0]
                val b = rawAnchors[1]
                anchors = listOf(a, Anchor(a.timeMs, b.price))
            }
            DrawingTool.TIME_CYCLES -> {
                val a = rawAnchors[0]
                val b = rawAnchors[1]
                anchors = listOf(a, Anchor(b.timeMs, a.price))
            }
            DrawingTool.TABLE -> {
                anchors = listOf(rawAnchors.first())
                if (finalTable == null) finalTable = TableContent()
            }
            DrawingTool.IMAGE -> {
                anchors = listOf(rawAnchors.first())
                if (finalImage == null) {
                    finalImage = ImageRef.defaultFor("0".repeat(64), "image.png", 320, 240)
                }
            }
            DrawingTool.POST -> {
                anchors = listOf(rawAnchors.first())
                if (finalPost == null) {
                    finalPost = PostRef(postId = 1750000000000000000L, handle = "post", title = "X Post")
                }
            }
            DrawingTool.BARS_PATTERN -> {
                val from = rawAnchors[0]
                val to = rawAnchors[1]
                val drop = rawAnchors[2]
                anchors = listOf(drop)
                finalBars = captureBars(candles, from.timeMs, to.timeMs)
            }
            DrawingTool.GHOST_FEED -> {
                anchors = rawAnchors.take(2)
                finalSeed = ChartDrawing.ghostSeedFor(anchors[0])
            }
            DrawingTool.TEXT, DrawingTool.COMMENT, DrawingTool.NOTE, DrawingTool.CALLOUT -> {
                anchors = rawAnchors.take(tool.placement.requiredPoints ?: rawAnchors.size)
                if (finalText.isEmpty()) finalText = tool.defaultLabel
            }
            else -> {
                val req = tool.placement.requiredPoints
                anchors = if (req != null) rawAnchors.take(req) else rawAnchors.toList()
            }
        }

        // Enforce non-degenerate two-point shapes where needed
        if (tool.placement is PlacementMode.FixedPoints && tool.placement.count == 2 &&
            tool != DrawingTool.HORIZONTAL_LINE && tool != DrawingTool.VERTICAL_LINE &&
            anchors.size == 2 && anchors[0] == anchors[1]
        ) {
            return null
        }

        return ChartDrawing(
            id = id,
            market = market,
            tool = tool,
            anchors = alignFollowers(tool, anchors),
            style = style.sanitized(),
            text = finalText.take(tool.maxTextChars),
            z = z,
            closed = closed && tool == DrawingTool.POLYLINE && anchors.size >= 3,
            smooth = tool == DrawingTool.BRUSH || tool == DrawingTool.HIGHLIGHTER,
            table = finalTable,
            image = finalImage,
            post = finalPost,
            barsCopy = finalBars,
            ghostSeed = finalSeed
        )
    }

    /** Applies desktop `Geometry::align_followers` invariants. */
    fun alignFollowers(tool: DrawingTool, anchors: List<Anchor>): List<Anchor> {
        if (anchors.isEmpty()) return anchors
        return when (tool) {
            DrawingTool.FLAT_CHANNEL -> if (anchors.size >= 3) {
                listOf(anchors[0], anchors[1], Anchor(midTime(anchors[0].timeMs, anchors[1].timeMs), anchors[2].price))
            } else anchors
            DrawingTool.SIGNPOST -> if (anchors.size >= 2) {
                listOf(anchors[0], Anchor(anchors[0].timeMs, anchors[1].price))
            } else anchors
            DrawingTool.LONG_POSITION, DrawingTool.SHORT_POSITION -> if (anchors.size >= 3) {
                listOf(anchors[0], anchors[1], Anchor(anchors[1].timeMs, anchors[2].price))
            } else anchors
            DrawingTool.TIME_CYCLES -> if (anchors.size >= 2) {
                listOf(anchors[0], Anchor(anchors[1].timeMs, anchors[0].price))
            } else anchors
            else -> anchors
        }
    }

    /** Moves a single handle with desktop `Geometry::constrain` rules. */
    fun moveHandle(drawing: ChartDrawing, handleIndex: Int, target: Anchor): ChartDrawing {
        if (drawing.locked || handleIndex !in drawing.anchors.indices || !target.isFinite()) return drawing
        val before = drawing.anchors[handleIndex]
        val constrained = when (drawing.tool) {
            DrawingTool.HORIZONTAL_LINE -> Anchor(before.timeMs, target.price)
            DrawingTool.VERTICAL_LINE -> Anchor(target.timeMs, before.price)
            DrawingTool.SIGNPOST -> if (handleIndex == 1) Anchor(drawing.anchors[0].timeMs, target.price) else target
            DrawingTool.LONG_POSITION, DrawingTool.SHORT_POSITION -> when (handleIndex) {
                2 -> Anchor(drawing.anchors[1].timeMs, target.price)
                else -> target
            }
            DrawingTool.TIME_CYCLES -> if (handleIndex == 1) Anchor(target.timeMs, drawing.anchors[0].price) else target
            else -> target
        }
        val next = drawing.anchors.toMutableList()
        next[handleIndex] = constrained
        return drawing.copy(anchors = alignFollowers(drawing.tool, next))
    }

    /** Translates the entire drawing by screen pixel delta `(dx, dy)` while preserving shape. */
    fun moveBody(drawing: ChartDrawing, dx: Float, dy: Float, coords: ChartCoords): ChartDrawing {
        if (drawing.locked || drawing.anchors.isEmpty()) return drawing
        val next = drawing.anchors.map { a ->
            val sx = coords.timeToX(a.timeMs) + dx
            val sy = coords.priceToY(a.price) + dy
            val newTime = if (drawing.tool == DrawingTool.HORIZONTAL_LINE) a.timeMs else coords.xToTime(sx)
            val newPrice = if (drawing.tool == DrawingTool.VERTICAL_LINE) a.price else coords.yToPrice(sy)
            if (newPrice.isFinite()) Anchor(newTime, newPrice) else a
        }
        return drawing.copy(anchors = alignFollowers(drawing.tool, next))
    }

    /** Computes measurement between two anchors for Ruler and Measure tools. */
    fun measure(a: Anchor, b: Anchor, coords: ChartCoords): RulerMeasurement {
        val idxA = coords.barIndexAtTime(a.timeMs)
        val idxB = coords.barIndexAtTime(b.timeMs)
        val vol = volumeOver(coords.candles, idxA, idxB)
        return RulerMeasurement.compute(a, b, idxA, idxB, vol)
    }

    fun volumeOver(candles: List<Candle>, firstIdx: Double, secondIdx: Double): Double? {
        if (candles.isEmpty() || !firstIdx.isFinite() || !secondIdx.isFinite()) return null
        val lo = min(firstIdx, secondIdx).roundToInt()
        val hi = max(firstIdx, secondIdx).roundToInt()
        if (hi < 0 || lo > candles.lastIndex) return null
        var sum = 0.0
        for (i in lo.coerceAtLeast(0)..hi.coerceAtMost(candles.lastIndex)) {
            val v = candles[i].volume ?: continue
            if (v.isFinite() && v > 0.0) sum += v
        }
        return sum.takeIf { it > 0.0 }
    }

    /** Projects any persisted [ChartDrawing] into screen primitives for Canvas rendering & hit-testing. */
    fun project(drawing: ChartDrawing, coords: ChartCoords): ProjectedDrawing {
        val segs = mutableListOf<ScreenSegment>()
        val polys = mutableListOf<ScreenPolyline>()
        val rects = mutableListOf<ScreenRect>()
        val circles = mutableListOf<ScreenCircle>()
        val ovals = mutableListOf<ScreenOval>()
        val arcs = mutableListOf<ScreenArc>()
        val labels = mutableListOf<ScreenLabel>()
        val images = mutableListOf<ScreenImageBox>()
        val pts = drawing.anchors.map { ScreenPoint(coords.timeToX(it.timeMs), coords.priceToY(it.price)) }
        val handles = pts.mapIndexed { i, p -> ScreenHandle(i, p.x, p.y) }
        val st = drawing.style
        val fill = if (st.fillEnabled) st.fillColor else null
        val w = coords.plotWidth
        val h = coords.plotHeight

        if (pts.isEmpty()) return ProjectedDrawing()

        when (drawing.tool) {
            // ── Lines & Rays ────────────────────────────────────────────────────────────────
            DrawingTool.TREND_LINE, DrawingTool.RAY, DrawingTool.EXTENDED_LINE,
            DrawingTool.INFO_LINE, DrawingTool.TREND_ANGLE,
            DrawingTool.ARROW, DrawingTool.ARROW_MARKER -> {
                if (pts.size >= 2) {
                    val p0 = pts[0]
                    val p1 = pts[1]
                    val extL = st.extendLeft || drawing.tool == DrawingTool.EXTENDED_LINE
                    val extR = st.extendRight || drawing.tool == DrawingTool.RAY || drawing.tool == DrawingTool.EXTENDED_LINE
                    val (s0, s1) = clipLine(p0, p1, extL, extR, w, h)
                    val headEnd = if (drawing.tool == DrawingTool.ARROW || drawing.tool == DrawingTool.ARROW_MARKER)
                        LineEnd.ARROW else st.headEnd
                    val strokeW = if (drawing.tool == DrawingTool.ARROW_MARKER) max(st.strokeWidth, 4f) else st.strokeWidth
                    segs += ScreenSegment(s0.x, s0.y, s1.x, s1.y, st.strokeColor, strokeW, st.dash, st.headStart, headEnd)
                    if (drawing.tool == DrawingTool.TREND_ANGLE) {
                        val deg = -Math.toDegrees(atan2((p1.y - p0.y).toDouble(), (p1.x - p0.x).toDouble()))
                        segs += ScreenSegment(p0.x, p0.y, p0.x + 42f * coords.dp, p0.y, st.strokeColor, 1f, LineDash.DASHED)
                        labels += ScreenLabel(p0.x + 46f * coords.dp, p0.y - 6f * coords.dp, "%.1f°".format(deg), st.strokeColor)
                    }
                    if (drawing.tool == DrawingTool.INFO_LINE) {
                        val m = measure(drawing.anchors[0], drawing.anchors[1], coords)
                        val info = formatMeasureSummary(m)
                        labels += ScreenLabel((p0.x + p1.x) * 0.5f, (p0.y + p1.y) * 0.5f - 12f * coords.dp, info, st.strokeColor, 0xCC181B1A.toInt())
                    }
                    if (drawing.text.isNotBlank()) {
                        labels += ScreenLabel((p0.x + p1.x) * 0.5f, (p0.y + p1.y) * 0.5f - 10f * coords.dp, drawing.text, st.textColor)
                    }
                }
            }
            DrawingTool.HORIZONTAL_LINE -> {
                val p = pts[0]
                segs += ScreenSegment(0f, p.y, w, p.y, st.strokeColor, st.strokeWidth, st.dash)
                if (drawing.text.isNotBlank()) labels += ScreenLabel(w * 0.5f, p.y - 10f * coords.dp, drawing.text, st.textColor)
            }
            DrawingTool.HORIZONTAL_RAY -> {
                val p = pts[0]
                segs += ScreenSegment(p.x, p.y, w, p.y, st.strokeColor, st.strokeWidth, st.dash)
                if (drawing.text.isNotBlank()) labels += ScreenLabel((p.x + w) * 0.5f, p.y - 10f * coords.dp, drawing.text, st.textColor)
            }
            DrawingTool.VERTICAL_LINE -> {
                val p = pts[0]
                segs += ScreenSegment(p.x, 0f, p.x, h, st.strokeColor, st.strokeWidth, st.dash)
                if (drawing.text.isNotBlank()) labels += ScreenLabel(p.x + 8f * coords.dp, 20f * coords.dp, drawing.text, st.textColor, alignCenter = false)
            }
            DrawingTool.CROSSLINE -> {
                val p = pts[0]
                segs += ScreenSegment(0f, p.y, w, p.y, st.strokeColor, st.strokeWidth, st.dash)
                segs += ScreenSegment(p.x, 0f, p.x, h, st.strokeColor, st.strokeWidth, st.dash)
            }

            // ── Channels ────────────────────────────────────────────────────────────────────
            DrawingTool.PARALLEL_CHANNEL -> if (pts.size >= 3) {
                val p0 = pts[0]; val p1 = pts[1]; val p2 = pts[2]
                val dy = p2.y - interpolateY(p0, p1, p2.x)
                val q0 = ScreenPoint(p0.x, p0.y + dy)
                val q1 = ScreenPoint(p1.x, p1.y + dy)
                polys += ScreenPolyline(listOf(p0, p1, q1, q0), st.strokeColor, 0f, closed = true, fillColor = fill)
                addClipped(segs, p0, p1, st.extendLeft, st.extendRight, w, h, st.strokeColor, st.strokeWidth, st.dash)
                addClipped(segs, q0, q1, st.extendLeft, st.extendRight, w, h, st.strokeColor, st.strokeWidth, st.dash)
                val mid0 = ScreenPoint(p0.x, p0.y + dy * 0.5f)
                val mid1 = ScreenPoint(p1.x, p1.y + dy * 0.5f)
                addClipped(segs, mid0, mid1, st.extendLeft, st.extendRight, w, h, st.strokeColor, 1f, LineDash.DASHED)
            }
            DrawingTool.FLAT_CHANNEL -> if (pts.size >= 3) {
                val p0 = pts[0]; val p1 = pts[1]; val p2 = pts[2]
                val q0 = ScreenPoint(p0.x, p2.y)
                val q1 = ScreenPoint(p1.x, p2.y)
                polys += ScreenPolyline(listOf(p0, p1, q1, q0), st.strokeColor, 0f, closed = true, fillColor = fill)
                segs += ScreenSegment(p0.x, p0.y, p1.x, p1.y, st.strokeColor, st.strokeWidth, st.dash)
                segs += ScreenSegment(q0.x, q0.y, q1.x, q1.y, st.strokeColor, st.strokeWidth, st.dash)
            }
            DrawingTool.DISJOINT_CHANNEL -> if (pts.size >= 3) {
                val p0 = pts[0]; val p1 = pts[1]; val p2 = pts[2]
                val p3 = if (pts.size >= 4) pts[3] else ScreenPoint(p2.x + (p1.x - p0.x), p2.y + (p1.y - p0.y))
                polys += ScreenPolyline(listOf(p0, p1, p3, p2), st.strokeColor, 0f, closed = true, fillColor = fill)
                segs += ScreenSegment(p0.x, p0.y, p1.x, p1.y, st.strokeColor, st.strokeWidth, st.dash)
                segs += ScreenSegment(p2.x, p2.y, p3.x, p3.y, st.strokeColor, st.strokeWidth, st.dash)
            }
            DrawingTool.REGRESSION_TREND -> if (pts.size >= 2) {
                projectRegression(drawing, coords, segs, polys, labels, fill)
            }

            // ── Pitchforks ──────────────────────────────────────────────────────────────────
            DrawingTool.PITCHFORK, DrawingTool.SCHIFF_PITCHFORK,
            DrawingTool.MODIFIED_SCHIFF_PITCHFORK, DrawingTool.INSIDE_PITCHFORK -> if (pts.size >= 3) {
                projectPitchfork(drawing, pts, w, h, segs, polys, fill)
            }

            // ── Fibonacci ───────────────────────────────────────────────────────────────────
            DrawingTool.FIB_RETRACEMENT -> if (pts.size >= 2) {
                projectFibRetracement(drawing, coords, pts, segs, rects, labels)
            }
            DrawingTool.FIB_EXTENSION -> if (pts.size >= 3) {
                projectFibExtension(drawing, coords, pts, segs, labels)
            }
            DrawingTool.FIB_CHANNEL -> if (pts.size >= 3) {
                val ratios = st.fibRatios.ifEmpty { listOf(0.0, 0.382, 0.5, 0.618, 1.0, 1.618) }
                val p0 = pts[0]; val p1 = pts[1]; val p2 = pts[2]
                val dy = p2.y - interpolateY(p0, p1, p2.x)
                for (r in ratios) {
                    val o = (dy * r).toFloat()
                    addClipped(segs, ScreenPoint(p0.x, p0.y + o), ScreenPoint(p1.x, p1.y + o),
                        st.extendLeft, st.extendRight, w, h, st.strokeColor, 1.2f, if (r == 0.0 || r == 1.0) LineDash.SOLID else LineDash.DASHED)
                    labels += ScreenLabel(p1.x + 6f * coords.dp, p1.y + o, formatRatio(r), st.strokeColor, alignCenter = false)
                }
            }
            DrawingTool.FIB_TIME_ZONE -> if (pts.size >= 2) {
                val i0 = coords.barIndexAtTime(drawing.anchors[0].timeMs)
                val i1 = coords.barIndexAtTime(drawing.anchors[1].timeMs)
                val step = i1 - i0
                val ratios = st.fibRatios.ifEmpty { listOf(0.0, 1.0, 2.0, 3.0, 5.0, 8.0, 13.0, 21.0, 34.0) }
                for (r in ratios) {
                    val tx = coords.timeToX(coords.timeAtBarIndex(i0 + step * r))
                    if (tx in -w..w * 2f) {
                        segs += ScreenSegment(tx, 0f, tx, h, st.strokeColor, 1.2f, if (r <= 1.0) LineDash.SOLID else LineDash.DASHED)
                        labels += ScreenLabel(tx + 4f * coords.dp, 16f * coords.dp, formatRatio(r), st.strokeColor, alignCenter = false)
                    }
                }
            }
            DrawingTool.FIB_TREND_TIME -> if (pts.size >= 3) {
                val i0 = coords.barIndexAtTime(drawing.anchors[0].timeMs)
                val i1 = coords.barIndexAtTime(drawing.anchors[1].timeMs)
                val i2 = coords.barIndexAtTime(drawing.anchors[2].timeMs)
                val span = i1 - i0
                val ratios = st.fibRatios.ifEmpty { listOf(0.0, 0.382, 0.5, 0.618, 1.0, 1.618, 2.618) }
                segs += ScreenSegment(pts[0].x, pts[0].y, pts[1].x, pts[1].y, st.strokeColor, 1f, LineDash.DASHED)
                for (r in ratios) {
                    val tx = coords.timeToX(coords.timeAtBarIndex(i2 + span * r))
                    if (tx in -w..w * 2f) {
                        segs += ScreenSegment(tx, 0f, tx, h, st.strokeColor, 1.2f, LineDash.DASHED)
                        labels += ScreenLabel(tx + 4f * coords.dp, 16f * coords.dp, formatRatio(r), st.strokeColor, alignCenter = false)
                    }
                }
            }
            DrawingTool.FIB_SPEED_FAN -> if (pts.size >= 2) {
                val p0 = pts[0]; val p1 = pts[1]
                rects += ScreenRect(min(p0.x, p1.x), min(p0.y, p1.y), max(p0.x, p1.x), max(p0.y, p1.y), st.strokeColor, 1f, LineDash.DASHED, fill)
                val ratios = st.fibRatios.ifEmpty { listOf(0.25, 0.382, 0.5, 0.618, 0.75, 1.0) }
                for (r in ratios) {
                    addClipped(segs, p0, ScreenPoint(p1.x, p0.y + (p1.y - p0.y) * r.toFloat()), false, true, w, h, st.strokeColor, 1.2f, LineDash.SOLID)
                    addClipped(segs, p0, ScreenPoint(p0.x + (p1.x - p0.x) * r.toFloat(), p1.y), false, true, w, h, st.strokeColor, 1.2f, LineDash.DASHED)
                }
            }
            DrawingTool.FIB_CIRCLES -> if (pts.size >= 2) {
                val p0 = pts[0]; val p1 = pts[1]
                val rx = abs(p1.x - p0.x); val ry = abs(p1.y - p0.y)
                segs += ScreenSegment(p0.x, p0.y, p1.x, p1.y, st.strokeColor, 1f, LineDash.DASHED)
                val ratios = st.fibRatios.ifEmpty { listOf(0.236, 0.382, 0.5, 0.618, 1.0, 1.618) }
                for (r in ratios) {
                    val f = r.toFloat()
                    ovals += ScreenOval(p0.x - rx * f, p0.y - ry * f, p0.x + rx * f, p0.y + ry * f, st.strokeColor, 1.2f)
                }
            }
            DrawingTool.FIB_SPIRAL -> if (pts.size >= 2) {
                val p0 = pts[0]; val p1 = pts[1]
                val r0 = max(hypot((p1.x - p0.x).toDouble(), (p1.y - p0.y).toDouble()), 4.0)
                val a0 = atan2((p1.y - p0.y).toDouble(), (p1.x - p0.x).toDouble())
                val b = ln(1.61803398875) / (PI * 0.5)
                val curve = (0..120).map { step ->
                    val theta = step * 0.12
                    val rad = (r0 * 0.15) * exp(b * theta)
                    ScreenPoint((p0.x + rad * cos(a0 + theta)).toFloat(), (p0.y + rad * sin(a0 + theta)).toFloat())
                }
                polys += ScreenPolyline(curve, st.strokeColor, st.strokeWidth, st.dash)
            }
            DrawingTool.FIB_SPEED_ARCS -> if (pts.size >= 2) {
                val p0 = pts[0]; val p1 = pts[1]
                val rad = max(hypot((p1.x - p0.x).toDouble(), (p1.y - p0.y).toDouble()).toFloat(), 4f)
                segs += ScreenSegment(p0.x, p0.y, p1.x, p1.y, st.strokeColor, 1f, LineDash.DASHED)
                val ratios = st.fibRatios.ifEmpty { listOf(0.236, 0.382, 0.5, 0.618, 0.786, 1.0) }
                for (r in ratios) {
                    val rr = rad * r.toFloat()
                    arcs += ScreenArc(p1.x - rr, p1.y - rr, p1.x + rr, p1.y + rr, 180f, 180f, st.strokeColor, 1.2f)
                }
            }
            DrawingTool.FIB_WEDGE -> if (pts.size >= 3) {
                val apex = pts[0]; val arm1 = pts[1]; val arm2 = pts[2]
                segs += ScreenSegment(apex.x, apex.y, arm1.x, arm1.y, st.strokeColor, st.strokeWidth)
                segs += ScreenSegment(apex.x, apex.y, arm2.x, arm2.y, st.strokeColor, st.strokeWidth)
                val rad = max(hypot((arm1.x - apex.x).toDouble(), (arm1.y - apex.y).toDouble()).toFloat(), 4f)
                val a1 = Math.toDegrees(atan2((arm1.y - apex.y).toDouble(), (arm1.x - apex.x).toDouble())).toFloat()
                val a2 = Math.toDegrees(atan2((arm2.y - apex.y).toDouble(), (arm2.x - apex.x).toDouble())).toFloat()
                var sweep = a2 - a1
                if (sweep > 180f) sweep -= 360f
                if (sweep < -180f) sweep += 360f
                val ratios = st.fibRatios.ifEmpty { listOf(0.236, 0.382, 0.5, 0.618, 0.786, 1.0) }
                for (r in ratios) {
                    val rr = rad * r.toFloat()
                    arcs += ScreenArc(apex.x - rr, apex.y - rr, apex.x + rr, apex.y + rr, a1, sweep, st.strokeColor, 1.2f)
                }
            }
            DrawingTool.PITCHFAN -> if (pts.size >= 3) {
                val o = pts[0]; val a = pts[1]; val b = pts[2]
                segs += ScreenSegment(a.x, a.y, b.x, b.y, st.strokeColor, 1f, LineDash.DASHED)
                val ratios = st.fibRatios.ifEmpty { listOf(0.0, 0.25, 0.382, 0.5, 0.618, 0.75, 1.0) }
                for (r in ratios) {
                    val t = ScreenPoint(a.x + (b.x - a.x) * r.toFloat(), a.y + (b.y - a.y) * r.toFloat())
                    addClipped(segs, o, t, false, true, w, h, st.strokeColor, 1.2f, if (r == 0.5) LineDash.SOLID else LineDash.DASHED)
                }
            }

            // ── Gann ────────────────────────────────────────────────────────────────────────
            DrawingTool.GANN_BOX, DrawingTool.GANN_SQUARE, DrawingTool.GANN_SQUARE_FIXED -> if (pts.size >= 2) {
                val p0 = pts[0]
                val p1 = if (drawing.tool == DrawingTool.GANN_SQUARE_FIXED) {
                    val side = max(abs(pts[1].x - p0.x), abs(pts[1].y - p0.y))
                    ScreenPoint(p0.x + (if (pts[1].x >= p0.x) side else -side), p0.y + (if (pts[1].y >= p0.y) side else -side))
                } else pts[1]
                val left = min(p0.x, p1.x); val right = max(p0.x, p1.x)
                val top = min(p0.y, p1.y); val bottom = max(p0.y, p1.y)
                rects += ScreenRect(left, top, right, bottom, st.strokeColor, st.strokeWidth, fillColor = fill)
                val ratios = st.fibRatios.ifEmpty { listOf(0.25, 0.382, 0.5, 0.618, 0.75) }
                for (r in ratios) {
                    val f = r.toFloat()
                    val y = top + (bottom - top) * f
                    val x = left + (right - left) * f
                    segs += ScreenSegment(left, y, right, y, st.strokeColor, 1f, LineDash.DASHED)
                    segs += ScreenSegment(x, top, x, bottom, st.strokeColor, 1f, LineDash.DASHED)
                }
                segs += ScreenSegment(left, bottom, right, top, st.strokeColor, 1.2f)
                segs += ScreenSegment(left, top, right, bottom, st.strokeColor, 1.2f)
                if (drawing.tool != DrawingTool.GANN_BOX) {
                    val rad = hypot((right - left).toDouble(), (bottom - top).toDouble()).toFloat() * 0.5f
                    arcs += ScreenArc(left - rad, bottom - rad, left + rad, bottom + rad, -90f, 90f, st.strokeColor, 1f, LineDash.DOTTED)
                }
            }
            DrawingTool.GANN_FAN -> if (pts.size >= 2) {
                val p0 = pts[0]; val p1 = pts[1]
                val dx = p1.x - p0.x; val dy = p1.y - p0.y
                val ratios = st.fibRatios.ifEmpty { listOf(0.125, 0.25, 0.333, 0.5, 1.0, 2.0, 3.0, 4.0, 8.0) }
                for (r in ratios) {
                    val target = ScreenPoint(p0.x + dx, p0.y + (dy * r).toFloat())
                    addClipped(segs, p0, target, false, true, w, h, st.strokeColor, if (r == 1.0) 1.8f else 1.1f, LineDash.SOLID)
                    val tag = if (r >= 1.0) "${formatRatio(r)}x1" else "1x${formatRatio(1.0 / r)}"
                    labels += ScreenLabel(target.x + 4f * coords.dp, target.y, tag, st.strokeColor, alignCenter = false)
                }
            }

            // ── Patterns, Elliott Waves & Cycles ────────────────────────────────────────────
            DrawingTool.XABCD_PATTERN, DrawingTool.CYPHER_PATTERN, DrawingTool.HEAD_AND_SHOULDERS,
            DrawingTool.ABCD_PATTERN, DrawingTool.TRIANGLE_PATTERN, DrawingTool.THREE_DRIVES_PATTERN -> {
                projectPattern(drawing, pts, coords.dp, segs, polys, labels, fill)
            }
            DrawingTool.ELLIOTT_IMPULSE, DrawingTool.ELLIOTT_CORRECTION, DrawingTool.ELLIOTT_TRIANGLE,
            DrawingTool.ELLIOTT_DOUBLE_COMBO, DrawingTool.ELLIOTT_TRIPLE_COMBO -> {
                polys += ScreenPolyline(pts, st.strokeColor, st.strokeWidth, st.dash)
                val waveNames = elliottLabels(drawing.tool, st.waveDegree)
                for (i in pts.indices) {
                    val lbl = waveNames.getOrNull(i).orEmpty()
                    if (lbl.isNotEmpty()) {
                        val above = i == 0 || pts[i].y <= pts[i - 1].y
                        labels += ScreenLabel(pts[i].x, pts[i].y + (if (above) -12f else 14f) * coords.dp, lbl, st.strokeColor, bold = true)
                    }
                }
            }
            DrawingTool.CYCLIC_LINES -> if (pts.size >= 2) {
                val period = pts[1].x - pts[0].x
                if (abs(period) >= 4f) {
                    var k = 0
                    while (k < 120) {
                        val x = pts[0].x + period * k
                        if (period > 0 && x > w + 20f) break
                        if (period < 0 && x < -20f) break
                        if (x in -20f..(w + 20f)) segs += ScreenSegment(x, 0f, x, h, st.strokeColor, st.strokeWidth, st.dash)
                        k++
                    }
                }
            }
            DrawingTool.TIME_CYCLES -> if (pts.size >= 2) {
                val period = abs(pts[1].x - pts[0].x)
                val dir = if (pts[1].x >= pts[0].x) 1f else -1f
                if (period >= 6f) {
                    var k = 0
                    while (k < 60) {
                        val left = pts[0].x + dir * period * k
                        val right = left + dir * period
                        val l = min(left, right); val r = max(left, right)
                        if (dir > 0 && l > w) break
                        if (dir < 0 && r < 0f) break
                        arcs += ScreenArc(l, pts[0].y - period * 0.5f, r, pts[0].y + period * 0.5f, 180f, 180f, st.strokeColor, st.strokeWidth, st.dash, fill)
                        k++
                    }
                }
            }
            DrawingTool.SINE_LINE -> if (pts.size >= 2) {
                val halfPeriod = pts[1].x - pts[0].x
                val midY = (pts[0].y + pts[1].y) * 0.5f
                val amp = (pts[0].y - pts[1].y) * 0.5f
                if (abs(halfPeriod) >= 4f) {
                    val wavePts = mutableListOf<ScreenPoint>()
                    val stepPx = max(2f, coords.dp * 2f)
                    val xStart = 0f; val xEnd = w
                    var x = xStart
                    while (x <= xEnd) {
                        val phase = ((x - pts[0].x) / halfPeriod) * PI
                        wavePts += ScreenPoint(x, (midY + amp * cos(phase)).toFloat())
                        x += stepPx
                    }
                    polys += ScreenPolyline(wavePts, st.strokeColor, st.strokeWidth, st.dash)
                }
            }

            // ── Forecasting, Position, Volume & Measurers ───────────────────────────────────
            DrawingTool.LONG_POSITION, DrawingTool.SHORT_POSITION -> if (pts.size >= 3) {
                val entry = pts[0]; val target = pts[1]; val stop = pts[2]
                val left = min(entry.x, target.x); val right = max(entry.x, target.x).coerceAtLeast(left + 24f * coords.dp)
                val profitColor = 0xFF089981.toInt(); val lossColor = 0xFFF23645.toInt()
                rects += ScreenRect(left, min(entry.y, target.y), right, max(entry.y, target.y), profitColor, 1.2f, fillColor = 0x33089981)
                rects += ScreenRect(left, min(entry.y, stop.y), right, max(entry.y, stop.y), lossColor, 1.2f, fillColor = 0x33F23645)
                segs += ScreenSegment(left, entry.y, right, entry.y, st.strokeColor, 1.5f)
                val eP = drawing.anchors[0].price; val tP = drawing.anchors[1].price; val sP = drawing.anchors[2].price
                val risk = abs(eP - sP)
                val rr = if (risk > 0.0) abs(tP - eP) / risk else Double.NaN
                val tag = if (rr.isFinite()) "R:R %.2f".format(rr) else "Pos"
                labels += ScreenLabel((left + right) * 0.5f, entry.y - 10f * coords.dp, tag, 0xFFFFFFFF.toInt(), 0xCC1B1E1D.toInt(), bold = true)
            }
            DrawingTool.POSITION_FORECAST -> if (pts.size >= 2) {
                val p0 = pts[0]; val p1 = pts[1]
                segs += ScreenSegment(p0.x, p0.y, p1.x, p1.y, st.strokeColor, st.strokeWidth, LineDash.DASHED, headEnd = LineEnd.ARROW)
                val m = measure(drawing.anchors[0], drawing.anchors[1], coords)
                labels += ScreenLabel(p1.x, p1.y - 12f * coords.dp, formatMeasureSummary(m), 0xFFFFFFFF.toInt(), st.strokeColor)
            }
            DrawingTool.BARS_PATTERN -> {
                val copy = drawing.barsCopy
                if (copy != null && copy.bars.isNotEmpty()) {
                    val baseIdx = coords.barIndexAtTime(drawing.anchors[0].timeMs)
                    val basePrice = drawing.anchors[0].price
                    val n = copy.bars.size
                    for (i in 0 until n) {
                        val srcIdx = if (copy.flipped) n - 1 - i else i
                        val b = copy.bars[srcIdx]
                        val sign = if (copy.mirrored) -1.0 else 1.0
                        val bx = coords.timeToX(coords.timeAtBarIndex(baseIdx + i))
                        val oy = coords.priceToY(basePrice + sign * b[0])
                        val hy = coords.priceToY(basePrice + sign * b[1])
                        val ly = coords.priceToY(basePrice + sign * b[2])
                        val cy = coords.priceToY(basePrice + sign * b[3])
                        segs += ScreenSegment(bx, hy, bx, ly, st.strokeColor, 1.2f)
                        segs += ScreenSegment(bx - 2f * coords.dp, oy, bx, oy, st.strokeColor, 1.5f)
                        segs += ScreenSegment(bx, cy, bx + 2f * coords.dp, cy, st.strokeColor, 1.5f)
                    }
                } else {
                    rects += ScreenRect(pts[0].x, pts[0].y - 20f * coords.dp, pts[0].x + 60f * coords.dp, pts[0].y + 20f * coords.dp, st.strokeColor, 1.5f, LineDash.DASHED)
                }
            }
            DrawingTool.GHOST_FEED -> if (pts.size >= 2) {
                val p0 = pts[0]; val p1 = pts[1]
                val steps = 16
                var seed = drawing.ghostSeed.takeIf { it != 0L } ?: ChartDrawing.ghostSeedFor(drawing.anchors[0])
                val dx = (p1.x - p0.x) / steps
                val dy = (p1.y - p0.y) / steps
                var prevY = p0.y
                for (i in 0 until steps) {
                    seed = seed * 6364136223846793005L + 1442695040888963407L
                    val jitter = (((seed ushr 33).toInt() % 100) / 100f - 0.5f) * 18f * coords.dp
                    val cx = p0.x + dx * (i + 0.5f)
                    val nextY = p0.y + dy * (i + 1) + jitter
                    val col = if (nextY <= prevY) 0xAA089981.toInt() else 0xAAF23645.toInt()
                    segs += ScreenSegment(cx, min(prevY, nextY) - 4f * coords.dp, cx, max(prevY, nextY) + 4f * coords.dp, col, 1.2f)
                    rects += ScreenRect(cx - 2f * coords.dp, min(prevY, nextY), cx + 2f * coords.dp, max(prevY, nextY) + 1f, col, 1f, fillColor = col)
                    prevY = nextY
                }
            }
            DrawingTool.SECTOR -> if (pts.size >= 3) {
                val c = pts[0]; val rPt = pts[1]; val tip = pts[2]
                val rad = max(hypot((rPt.x - c.x).toDouble(), (rPt.y - c.y).toDouble()).toFloat(), 4f)
                val a1 = Math.toDegrees(atan2((rPt.y - c.y).toDouble(), (rPt.x - c.x).toDouble())).toFloat()
                val a2 = Math.toDegrees(atan2((tip.y - c.y).toDouble(), (tip.x - c.x).toDouble())).toFloat()
                var sweep = a2 - a1
                if (sweep > 180f) sweep -= 360f
                if (sweep < -180f) sweep += 360f
                arcs += ScreenArc(c.x - rad, c.y - rad, c.x + rad, c.y + rad, a1, sweep, st.strokeColor, st.strokeWidth, st.dash, fill, useCenter = true)
            }
            DrawingTool.ANCHORED_VWAP -> {
                projectVwap(drawing, coords, polys)
            }
            DrawingTool.FIXED_RANGE_VOLUME_PROFILE, DrawingTool.ANCHORED_VOLUME_PROFILE -> {
                projectVolumeProfile(drawing, coords, rects, segs, labels)
            }
            DrawingTool.PRICE_RANGE, DrawingTool.DATE_RANGE, DrawingTool.DATE_AND_PRICE_RANGE -> if (pts.size >= 2) {
                val p0 = pts[0]; val p1 = pts[1]
                val top = if (drawing.tool == DrawingTool.DATE_RANGE) 0f else min(p0.y, p1.y)
                val bottom = if (drawing.tool == DrawingTool.DATE_RANGE) h else max(p0.y, p1.y)
                val left = min(p0.x, p1.x); val right = max(p0.x, p1.x)
                rects += ScreenRect(left, top, right, bottom, st.strokeColor, 1.2f, fillColor = fill ?: 0x282962FF)
                val m = measure(drawing.anchors[0], drawing.anchors[1], coords)
                labels += ScreenLabel((left + right) * 0.5f, top - 12f * coords.dp, formatMeasureSummary(m), 0xFFFFFFFF.toInt(), st.strokeColor)
            }

            // ── Brushes, Arrows & Shapes ────────────────────────────────────────────────────
            DrawingTool.BRUSH, DrawingTool.HIGHLIGHTER -> {
                polys += ScreenPolyline(pts, st.strokeColor, st.strokeWidth, st.dash)
            }
            DrawingTool.ARROW_MARK_UP, DrawingTool.ARROW_MARK_DOWN -> {
                val p = pts[0]
                val dir = if (drawing.tool == DrawingTool.ARROW_MARK_UP) -1f else 1f
                val s = 10f * coords.dp
                polys += ScreenPolyline(
                    listOf(
                        ScreenPoint(p.x, p.y + dir * s),
                        ScreenPoint(p.x - s * 0.7f, p.y - dir * s * 0.4f),
                        ScreenPoint(p.x + s * 0.7f, p.y - dir * s * 0.4f)
                    ),
                    st.strokeColor, 1.5f, closed = true, fillColor = st.strokeColor
                )
                if (drawing.text.isNotBlank()) labels += ScreenLabel(p.x, p.y - dir * 18f * coords.dp, drawing.text, st.textColor)
            }
            DrawingTool.RECTANGLE -> if (pts.size >= 2) {
                val l = if (st.extendLeft) 0f else min(pts[0].x, pts[1].x)
                val r = if (st.extendRight) w else max(pts[0].x, pts[1].x)
                val t = min(pts[0].y, pts[1].y); val b = max(pts[0].y, pts[1].y)
                rects += ScreenRect(l, t, r, b, st.strokeColor, st.strokeWidth, st.dash, fill)
                if (st.middleLine) segs += ScreenSegment(l, (t + b) * 0.5f, r, (t + b) * 0.5f, st.strokeColor, 1f, LineDash.DASHED)
                if (drawing.text.isNotBlank()) labels += ScreenLabel((l + r) * 0.5f, (t + b) * 0.5f, drawing.text, st.textColor)
            }
            DrawingTool.ROTATED_RECTANGLE -> if (pts.size >= 3) {
                val a = pts[0]; val b = pts[1]; val c = pts[2]
                val ex = b.x - a.x; val ey = b.y - a.y
                val lenSq = ex * ex + ey * ey
                if (lenSq > 1e-3f) {
                    val t = ((c.x - a.x) * ex + (c.y - a.y) * ey) / lenSq
                    val px = a.x + t * ex; val py = a.y + t * ey
                    val nx = c.x - px; val ny = c.y - py
                    polys += ScreenPolyline(
                        listOf(a, b, ScreenPoint(b.x + nx, b.y + ny), ScreenPoint(a.x + nx, a.y + ny)),
                        st.strokeColor, st.strokeWidth, st.dash, closed = true, fillColor = fill
                    )
                }
            }
            DrawingTool.PATH -> {
                polys += ScreenPolyline(pts, st.strokeColor, st.strokeWidth, st.dash)
                if (pts.size >= 2) {
                    val a = pts[pts.size - 2]; val b = pts.last()
                    segs += ScreenSegment(a.x, a.y, b.x, b.y, st.strokeColor, st.strokeWidth, st.dash, headEnd = LineEnd.ARROW)
                }
            }
            DrawingTool.POLYLINE -> {
                polys += ScreenPolyline(pts, st.strokeColor, st.strokeWidth, st.dash, closed = drawing.closed, fillColor = if (drawing.closed) fill else null)
            }
            DrawingTool.CIRCLE -> if (pts.size >= 2) {
                val rad = hypot((pts[1].x - pts[0].x).toDouble(), (pts[1].y - pts[0].y).toDouble()).toFloat()
                circles += ScreenCircle(pts[0].x, pts[0].y, rad, st.strokeColor, st.strokeWidth, st.dash, fill)
                if (drawing.text.isNotBlank()) labels += ScreenLabel(pts[0].x, pts[0].y, drawing.text, st.textColor)
            }
            DrawingTool.ELLIPSE -> if (pts.size >= 2) {
                val l = min(pts[0].x, pts[1].x); val r = max(pts[0].x, pts[1].x)
                val t = min(pts[0].y, pts[1].y); val b = max(pts[0].y, pts[1].y)
                ovals += ScreenOval(l, t, r, b, st.strokeColor, st.strokeWidth, st.dash, fill)
                if (drawing.text.isNotBlank()) labels += ScreenLabel((l + r) * 0.5f, (t + b) * 0.5f, drawing.text, st.textColor)
            }
            DrawingTool.TRIANGLE -> if (pts.size >= 3) {
                polys += ScreenPolyline(pts.take(3), st.strokeColor, st.strokeWidth, st.dash, closed = true, fillColor = fill)
            }
            DrawingTool.ARC -> if (pts.size >= 3) {
                val sampled = sampleQuadBezier(pts[0], pts[2], pts[1], 32)
                polys += ScreenPolyline(sampled, st.strokeColor, st.strokeWidth, st.dash, closed = false, fillColor = fill)
            }
            DrawingTool.CURVE -> if (pts.size >= 3) {
                polys += ScreenPolyline(sampleQuadBezier(pts[0], pts[2], pts[1], 36), st.strokeColor, st.strokeWidth, st.dash)
            }
            DrawingTool.DOUBLE_CURVE -> if (pts.size >= 4) {
                polys += ScreenPolyline(sampleCubicBezier(pts[0], pts[2], pts[3], pts[1], 40), st.strokeColor, st.strokeWidth, st.dash)
            }

            // ── Annotations, Text, Notes, Tables & Content ──────────────────────────────────
            DrawingTool.TEXT -> {
                val lbl = drawing.text.ifBlank { "Text" }
                labels += ScreenLabel(pts[0].x, pts[0].y, lbl, st.textColor, if (st.fillEnabled) st.fillColor else null, st.textSize, st.textBold)
            }
            DrawingTool.COMMENT -> {
                val lbl = drawing.text.ifBlank { "Comment" }
                labels += ScreenLabel(pts[0].x, pts[0].y - 14f * coords.dp, lbl, 0xFFFFFFFF.toInt(), st.strokeColor, st.textSize, st.textBold)
            }
            DrawingTool.PRICE_LABEL -> {
                val lbl = "%.2f".format(drawing.anchors[0].price)
                labels += ScreenLabel(pts[0].x, pts[0].y - 12f * coords.dp, lbl, 0xFFFFFFFF.toInt(), st.strokeColor, 12f, bold = true)
            }
            DrawingTool.FLAG_MARK -> {
                val p = pts[0]; val s = 14f * coords.dp
                segs += ScreenSegment(p.x, p.y, p.x, p.y - s * 1.4f, st.strokeColor, 2f)
                polys += ScreenPolyline(
                    listOf(ScreenPoint(p.x, p.y - s * 1.4f), ScreenPoint(p.x + s, p.y - s), ScreenPoint(p.x, p.y - s * 0.6f)),
                    st.strokeColor, 1.2f, closed = true, fillColor = st.strokeColor
                )
            }
            DrawingTool.PIN -> {
                val p = pts[0]
                circles += ScreenCircle(p.x, p.y, 8f * coords.dp, st.strokeColor, 2f, fillColor = st.strokeColor)
                if (drawing.text.isNotBlank()) labels += ScreenLabel(p.x, p.y - 16f * coords.dp, drawing.text.take(36), 0xFFFFFFFF.toInt(), st.strokeColor)
            }
            DrawingTool.NOTE, DrawingTool.PRICE_NOTE, DrawingTool.CALLOUT -> if (pts.size >= 2) {
                val a = pts[0]; val b = pts[1]
                segs += ScreenSegment(a.x, a.y, b.x, b.y, st.strokeColor, 1.5f, if (drawing.tool == DrawingTool.NOTE) LineDash.DASHED else LineDash.SOLID)
                circles += ScreenCircle(a.x, a.y, 3.5f * coords.dp, st.strokeColor, 1.5f, fillColor = st.strokeColor)
                val prefix = if (drawing.tool == DrawingTool.PRICE_NOTE) "%.2f".format(drawing.anchors[0].price) else ""
                val lbl = listOf(prefix, drawing.text).filter { it.isNotBlank() }.joinToString(" · ").ifBlank { drawing.tool.defaultLabel }
                labels += ScreenLabel(b.x, b.y, lbl, 0xFFFFFFFF.toInt(), st.strokeColor, st.textSize)
            }
            DrawingTool.SIGNPOST -> if (pts.size >= 2) {
                val a = pts[0]; val b = pts[1]
                segs += ScreenSegment(a.x, a.y, a.x, b.y, st.strokeColor, 1.5f)
                val lbl = drawing.text.ifBlank { "★" }
                labels += ScreenLabel(a.x, b.y, lbl, 0xFFFFFFFF.toInt(), st.strokeColor, bold = true)
            }
            DrawingTool.TABLE -> {
                val tbl = drawing.table ?: TableContent()
                val cw = 64f * coords.dp; val rh = 24f * coords.dp
                val totalW = cw * tbl.columnCount; val totalH = rh * tbl.rowCount
                val x0 = pts[0].x; val y0 = pts[0].y
                rects += ScreenRect(x0, y0, x0 + totalW, y0 + totalH, st.strokeColor, 1.2f, fillColor = fill ?: 0xD81A1E1D.toInt())
                for (c in 1 until tbl.columnCount) segs += ScreenSegment(x0 + c * cw, y0, x0 + c * cw, y0 + totalH, st.strokeColor, 0.8f)
                for (r in 1 until tbl.rowCount) segs += ScreenSegment(x0, y0 + r * rh, x0 + totalW, y0 + r * rh, st.strokeColor, 0.8f)
                for (r in 0 until tbl.rowCount) for (c in 0 until tbl.columnCount) {
                    val v = tbl.cellAt(r, c)
                    if (v.isNotEmpty()) labels += ScreenLabel(x0 + (c + 0.5f) * cw, y0 + (r + 0.5f) * rh, v.take(12), 0xFFFFFFFF.toInt(), sizeSp = 11f)
                }
            }
            DrawingTool.IMAGE -> {
                val img = drawing.image ?: ImageRef.defaultFor("0".repeat(64), "Image", 200, 120)
                val wPx = (img.displayWidth * coords.dp * 0.5f).coerceIn(48f * coords.dp, w * 0.8f)
                val hPx = (img.displayHeight * coords.dp * 0.5f).coerceIn(36f * coords.dp, h * 0.6f)
                rects += ScreenRect(pts[0].x, pts[0].y, pts[0].x + wPx, pts[0].y + hPx, st.strokeColor, 1.2f, fillColor = 0x331F2322)
                images += ScreenImageBox(pts[0].x, pts[0].y, pts[0].x + wPx, pts[0].y + hPx, img)
            }
            DrawingTool.POST -> {
                val card = drawing.post
                val title = card?.headline ?: "X Post"
                val wPx = 156f * coords.dp; val hPx = 44f * coords.dp
                rects += ScreenRect(pts[0].x, pts[0].y, pts[0].x + wPx, pts[0].y + hPx, st.strokeColor, 1.2f, fillColor = 0xE61A1E1D.toInt())
                labels += ScreenLabel(pts[0].x + 10f * coords.dp, pts[0].y + 22f * coords.dp, title.take(26), 0xFFFFFFFF.toInt(), alignCenter = false)
            }
            DrawingTool.RULER -> Unit
        }

        return ProjectedDrawing(segs, polys, rects, circles, ovals, arcs, labels, images, handles)
    }

    /** Returns the closest handle index within [HANDLE_HIT_DP] * dp, or null. */
    fun hitTestHandle(projected: ProjectedDrawing, x: Float, y: Float, dp: Float): Int? {
        val tol = HANDLE_HIT_DP * dp
        var bestIdx: Int? = null
        var bestDist = tol
        for (h in projected.handles) {
            val d = hypot((x - h.x).toDouble(), (y - h.y).toDouble()).toFloat()
            if (d <= bestDist) {
                bestDist = d
                bestIdx = h.index
            }
        }
        return bestIdx
    }

    /** Minimum pixel distance from `(x, y)` to any primitive in [projected]. */
    fun bodyDistancePx(projected: ProjectedDrawing, x: Float, y: Float, dp: Float): Float {
        var best = Float.MAX_VALUE
        for (h in projected.handles) {
            best = min(best, hypot((x - h.x).toDouble(), (y - h.y).toDouble()).toFloat())
        }
        for (s in projected.segments) {
            best = min(best, distToSegment(x, y, s.x1, s.y1, s.x2, s.y2))
        }
        for (p in projected.polylines) {
            if (p.points.size == 1) {
                best = min(best, hypot((x - p.points[0].x).toDouble(), (y - p.points[0].y).toDouble()).toFloat())
            } else {
                for (i in 1 until p.points.size) {
                    val a = p.points[i - 1]; val b = p.points[i]
                    best = min(best, distToSegment(x, y, a.x, a.y, b.x, b.y))
                }
                if (p.closed && p.points.size >= 3) {
                    val a = p.points.last(); val b = p.points.first()
                    best = min(best, distToSegment(x, y, a.x, a.y, b.x, b.y))
                    if (p.fillColor != null && pointInPolygon(x, y, p.points)) return 0f
                }
            }
        }
        for (r in projected.rects) {
            if (r.fillColor != null && x in r.left..r.right && y in r.top..r.bottom) return 0f
            best = min(best, distToRectEdge(x, y, r.left, r.top, r.right, r.bottom))
        }
        for (c in projected.circles) {
            val d = hypot((x - c.cx).toDouble(), (y - c.cy).toDouble()).toFloat()
            if (c.fillColor != null && d <= c.radius) return 0f
            best = min(best, abs(d - c.radius))
        }
        for (o in projected.ovals) {
            val cx = (o.left + o.right) * 0.5f; val cy = (o.top + o.bottom) * 0.5f
            val rx = max((o.right - o.left) * 0.5f, 1f); val ry = max((o.bottom - o.top) * 0.5f, 1f)
            val norm = hypot(((x - cx) / rx).toDouble(), ((y - cy) / ry).toDouble()).toFloat()
            if (o.fillColor != null && norm <= 1f) return 0f
            best = min(best, abs(norm - 1f) * min(rx, ry))
        }
        for (a in projected.arcs) {
            val cx = (a.left + a.right) * 0.5f; val cy = (a.top + a.bottom) * 0.5f
            val rx = max((a.right - a.left) * 0.5f, 1f)
            val d = hypot((x - cx).toDouble(), (y - cy).toDouble()).toFloat()
            if (a.fillColor != null && d <= rx) return 0f
            best = min(best, abs(d - rx))
        }
        for (l in projected.labels) {
            val halfW = max(l.text.length * 4f * dp, 24f * dp)
            val halfH = 12f * dp
            if (x in (l.x - halfW)..(l.x + halfW) && y in (l.y - halfH)..(l.y + halfH)) return 0f
        }
        return best
    }

    /** Picks the topmost visible drawing hit within [BODY_HIT_DP] * dp. */
    fun pickTopmost(
        drawings: List<ChartDrawing>,
        x: Float,
        y: Float,
        coords: ChartCoords,
        intervalLabel: String? = null
    ): ChartDrawing? {
        val tol = BODY_HIT_DP * coords.dp
        val ordered = drawings.sortedByDescending { it.z }
        for (d in ordered) {
            if (!d.isVisibleOn(intervalLabel)) continue
            val proj = project(d, coords)
            if (hitTestHandle(proj, x, y, coords.dp) != null || bodyDistancePx(proj, x, y, coords.dp) <= tol) {
                return d
            }
        }
        return null
    }

    fun formatMeasureSummary(m: RulerMeasurement): String {
        val sign = if (m.priceDelta >= 0) "+" else ""
        val deltaStr = "$sign${"%.2f".format(m.priceDelta)}"
        val pct = m.percentDelta?.let {
            val pSign = if (it >= 0) "+" else ""
            " ($pSign${"%.2f".format(it)}%)"
        }.orEmpty()
        val bars = "${m.barCount}b"
        val dur = formatDuration(m.durationMs)
        return "$deltaStr$pct · $bars · $dur"
    }

    fun formatDuration(ms: Long): String {
        val sec = abs(ms) / 1000L
        return when {
            sec < 60 -> "${sec}s"
            sec < 3600 -> "${sec / 60}m"
            sec < 86400 -> "${sec / 3600}h ${(sec % 3600) / 60}m"
            else -> "${sec / 86400}d ${(sec % 86400) / 3600}h"
        }
    }

    // ── Internal math helpers ───────────────────────────────────────────────────────────────

    private fun midTime(a: Long, b: Long): Long = a / 2L + b / 2L + (a % 2L + b % 2L) / 2L

    private fun interpolateY(a: ScreenPoint, b: ScreenPoint, x: Float): Float {
        val dx = b.x - a.x
        return if (abs(dx) < 1e-4f) a.y else a.y + (b.y - a.y) * ((x - a.x) / dx)
    }

    private fun clipLine(
        a: ScreenPoint, b: ScreenPoint, extL: Boolean, extR: Boolean, w: Float, h: Float
    ): Pair<ScreenPoint, ScreenPoint> {
        if (!extL && !extR) return a to b
        val dx = b.x - a.x; val dy = b.y - a.y
        val len = hypot(dx.toDouble(), dy.toDouble()).toFloat()
        if (len < 1e-4f) return a to b
        val span = hypot(w.toDouble(), h.toDouble()).toFloat() * 2f + 100f
        val ux = dx / len; val uy = dy / len
        val start = if (extL) ScreenPoint(a.x - ux * span, a.y - uy * span) else a
        val end = if (extR) ScreenPoint(b.x + ux * span, b.y + uy * span) else b
        return start to end
    }

    private fun addClipped(
        segs: MutableList<ScreenSegment>, a: ScreenPoint, b: ScreenPoint,
        extL: Boolean, extR: Boolean, w: Float, h: Float,
        color: Int, widthDp: Float, dash: LineDash
    ) {
        val (s, e) = clipLine(a, b, extL, extR, w, h)
        segs += ScreenSegment(s.x, s.y, e.x, e.y, color, widthDp, dash)
    }

    private fun projectPitchfork(
        drawing: ChartDrawing, pts: List<ScreenPoint>, w: Float, h: Float,
        segs: MutableList<ScreenSegment>, polys: MutableList<ScreenPolyline>, fill: Int?
    ) {
        val p1 = pts[0]; val p2 = pts[1]; val p3 = pts[2]
        val mid23 = ScreenPoint((p2.x + p3.x) * 0.5f, (p2.y + p3.y) * 0.5f)
        val origin: ScreenPoint
        val through: ScreenPoint
        val spanA: ScreenPoint
        val spanB: ScreenPoint
        when (drawing.tool) {
            DrawingTool.SCHIFF_PITCHFORK -> {
                origin = ScreenPoint(p1.x, (p1.y + p2.y) * 0.5f)
                through = mid23; spanA = p2; spanB = p3
            }
            DrawingTool.MODIFIED_SCHIFF_PITCHFORK -> {
                origin = ScreenPoint((p1.x + p2.x) * 0.5f, (p1.y + p2.y) * 0.5f)
                through = mid23; spanA = p2; spanB = p3
            }
            DrawingTool.INSIDE_PITCHFORK -> {
                origin = ScreenPoint((p1.x + p2.x) * 0.5f, (p1.y + p2.y) * 0.5f)
                through = p3; spanA = p1; spanB = p2
            }
            else -> {
                origin = p1; through = mid23; spanA = p2; spanB = p3
            }
        }
        val st = drawing.style
        segs += ScreenSegment(spanA.x, spanA.y, spanB.x, spanB.y, st.strokeColor, 1f, LineDash.DASHED)
        addClipped(segs, origin, through, st.extendLeft, true, w, h, st.strokeColor, st.strokeWidth, st.dash)
        val halfDx = (spanB.x - spanA.x) * 0.5f; val halfDy = (spanB.y - spanA.y) * 0.5f
        val dirX = through.x - origin.x; val dirY = through.y - origin.y
        val ratios = st.fibRatios.ifEmpty { listOf(0.5, 1.0) }
        for (r in ratios) {
            val f = r.toFloat()
            val u0 = ScreenPoint(through.x + halfDx * f, through.y + halfDy * f)
            val l0 = ScreenPoint(through.x - halfDx * f, through.y - halfDy * f)
            val u1 = ScreenPoint(u0.x + dirX, u0.y + dirY)
            val l1 = ScreenPoint(l0.x + dirX, l0.y + dirY)
            addClipped(segs, u0, u1, st.extendLeft, true, w, h, st.strokeColor, if (r == 1.0) st.strokeWidth else 1f, if (r == 1.0) st.dash else LineDash.DASHED)
            addClipped(segs, l0, l1, st.extendLeft, true, w, h, st.strokeColor, if (r == 1.0) st.strokeWidth else 1f, if (r == 1.0) st.dash else LineDash.DASHED)
            if (r == 1.0 && fill != null) {
                polys += ScreenPolyline(listOf(u0, u1, l1, l0), st.strokeColor, 0f, closed = true, fillColor = fill)
            }
        }
    }

    private fun projectFibRetracement(
        drawing: ChartDrawing, coords: ChartCoords, pts: List<ScreenPoint>,
        segs: MutableList<ScreenSegment>, rects: MutableList<ScreenRect>, labels: MutableList<ScreenLabel>
    ) {
        val st = drawing.style
        val a0 = drawing.anchors[0]; val a1 = drawing.anchors[1]
        val left = if (st.extendLeft) 0f else min(pts[0].x, pts[1].x)
        val right = if (st.extendRight) coords.plotWidth else max(pts[0].x, pts[1].x)
        segs += ScreenSegment(pts[0].x, pts[0].y, pts[1].x, pts[1].y, st.strokeColor, 1f, LineDash.DASHED)
        val ratios = st.fibRatios.ifEmpty { listOf(0.0, 0.236, 0.382, 0.5, 0.618, 0.786, 1.0) }
        val log = st.logLevels && a0.price > 0 && a1.price > 0
        var prevY: Float? = null
        for (r in ratios) {
            val from = if (st.reverse) a0.price else a1.price
            val to = if (st.reverse) a1.price else a0.price
            val price = if (log) exp(ln(from) + (ln(to) - ln(from)) * r) else from + (to - from) * r
            if (!price.isFinite()) continue
            val y = coords.priceToY(price)
            if (prevY != null && st.fillEnabled) {
                rects += ScreenRect(left, min(prevY, y), right, max(prevY, y), 0, 0f, fillColor = st.fillColor)
            }
            segs += ScreenSegment(left, y, right, y, st.strokeColor, if (r == 0.0 || r == 1.0 || r == 0.618) 1.5f else 1.1f)
            val txt = if (st.showPrices) "${formatRatio(r)} (%.2f)".format(price) else formatRatio(r)
            labels += ScreenLabel(left + 6f * coords.dp, y - 5f * coords.dp, txt, st.strokeColor, sizeSp = 11f, alignCenter = false)
            prevY = y
        }
    }

    private fun projectFibExtension(
        drawing: ChartDrawing, coords: ChartCoords, pts: List<ScreenPoint>,
        segs: MutableList<ScreenSegment>, labels: MutableList<ScreenLabel>
    ) {
        val st = drawing.style
        val p1 = drawing.anchors[0].price; val p2 = drawing.anchors[1].price; val p3 = drawing.anchors[2].price
        segs += ScreenSegment(pts[0].x, pts[0].y, pts[1].x, pts[1].y, st.strokeColor, 1f, LineDash.DASHED)
        segs += ScreenSegment(pts[1].x, pts[1].y, pts[2].x, pts[2].y, st.strokeColor, 1f, LineDash.DASHED)
        val left = if (st.extendLeft) 0f else pts[2].x
        val right = if (st.extendRight) coords.plotWidth else max(pts[2].x + 80f * coords.dp, max(pts[0].x, pts[1].x))
        val ratios = st.fibRatios.ifEmpty { listOf(0.0, 0.382, 0.618, 1.0, 1.618, 2.618) }
        val log = st.logLevels && p1 > 0 && p2 > 0 && p3 > 0
        for (r in ratios) {
            val price = if (log) exp(ln(p3) + (ln(p2) - ln(p1)) * r) else p3 + (p2 - p1) * r
            if (!price.isFinite()) continue
            val y = coords.priceToY(price)
            segs += ScreenSegment(left, y, right, y, st.strokeColor, 1.2f)
            labels += ScreenLabel(left + 6f * coords.dp, y - 5f * coords.dp, "${formatRatio(r)} (%.2f)".format(price), st.strokeColor, sizeSp = 11f, alignCenter = false)
        }
    }

    private fun projectRegression(
        drawing: ChartDrawing, coords: ChartCoords,
        segs: MutableList<ScreenSegment>, polys: MutableList<ScreenPolyline>,
        labels: MutableList<ScreenLabel>, fill: Int?
    ) {
        val candles = coords.candles
        if (candles.isEmpty()) return
        val i0 = coords.barIndexAtTime(drawing.anchors[0].timeMs).roundToInt().coerceIn(0, candles.lastIndex)
        val i1 = coords.barIndexAtTime(drawing.anchors[1].timeMs).roundToInt().coerceIn(0, candles.lastIndex)
        val lo = min(i0, i1); val hi = max(i0, i1)
        val n = hi - lo + 1
        if (n < 2) return
        var sumX = 0.0; var sumY = 0.0; var sumXX = 0.0; var sumXY = 0.0; var sumYY = 0.0
        for (k in 0 until n) {
            val x = k.toDouble(); val y = candles[lo + k].close
            sumX += x; sumY += y; sumXX += x * x; sumXY += x * y; sumYY += y * y
        }
        val denom = n * sumXX - sumX * sumX
        if (abs(denom) < 1e-12) return
        val slope = (n * sumXY - sumX * sumY) / denom
        val intercept = (sumY - slope * sumX) / n
        var sse = 0.0
        for (k in 0 until n) {
            val err = candles[lo + k].close - (intercept + slope * k)
            sse += err * err
        }
        val sigma = sqrt(sse / n)
        val yStart = intercept; val yEnd = intercept + slope * (n - 1)
        val xStart = coords.timeToX(candles[lo].time * 1000L)
        val xEnd = coords.timeToX(candles[hi].time * 1000L)
        val st = drawing.style
        val base0 = ScreenPoint(xStart, coords.priceToY(yStart))
        val base1 = ScreenPoint(xEnd, coords.priceToY(yEnd))
        val up0 = ScreenPoint(xStart, coords.priceToY(yStart + 2.0 * sigma))
        val up1 = ScreenPoint(xEnd, coords.priceToY(yEnd + 2.0 * sigma))
        val dn0 = ScreenPoint(xStart, coords.priceToY(yStart - 2.0 * sigma))
        val dn1 = ScreenPoint(xEnd, coords.priceToY(yEnd - 2.0 * sigma))
        polys += ScreenPolyline(listOf(up0, up1, dn1, dn0), st.strokeColor, 0f, closed = true, fillColor = fill)
        addClipped(segs, base0, base1, st.extendLeft, st.extendRight, coords.plotWidth, coords.plotHeight, 0xFFF23645.toInt(), 1.2f, LineDash.DASHED)
        addClipped(segs, up0, up1, st.extendLeft, st.extendRight, coords.plotWidth, coords.plotHeight, st.strokeColor, 1.5f, LineDash.SOLID)
        addClipped(segs, dn0, dn1, st.extendLeft, st.extendRight, coords.plotWidth, coords.plotHeight, st.strokeColor, 1.5f, LineDash.SOLID)
        val rDen = sqrt(max(0.0, denom * (n * sumYY - sumY * sumY)))
        if (rDen > 0.0) {
            val r = (n * sumXY - sumX * sumY) / rDen
            labels += ScreenLabel(xEnd, up1.y - 10f * coords.dp, "R=%.3f".format(r), st.strokeColor, sizeSp = 11f)
        }
    }

    private fun projectPattern(
        drawing: ChartDrawing, pts: List<ScreenPoint>, dp: Float,
        segs: MutableList<ScreenSegment>, polys: MutableList<ScreenPolyline>,
        labels: MutableList<ScreenLabel>, fill: Int?
    ) {
        val st = drawing.style
        polys += ScreenPolyline(pts, st.strokeColor, st.strokeWidth, st.dash)
        if (fill != null && pts.size >= 4) {
            if (drawing.tool == DrawingTool.XABCD_PATTERN || drawing.tool == DrawingTool.CYPHER_PATTERN) {
                if (pts.size >= 3) polys += ScreenPolyline(listOf(pts[0], pts[1], pts[2]), st.strokeColor, 0f, closed = true, fillColor = fill)
                if (pts.size >= 5) polys += ScreenPolyline(listOf(pts[2], pts[3], pts[4]), st.strokeColor, 0f, closed = true, fillColor = fill)
            } else if (drawing.tool == DrawingTool.TRIANGLE_PATTERN) {
                polys += ScreenPolyline(pts, st.strokeColor, 0f, closed = true, fillColor = fill)
            }
        }
        if (drawing.tool == DrawingTool.HEAD_AND_SHOULDERS && pts.size >= 5) {
            segs += ScreenSegment(pts[2].x, pts[2].y, pts[4].x, pts[4].y, st.strokeColor, 1.4f, LineDash.DASHED)
        }
        val names = when (drawing.tool) {
            DrawingTool.XABCD_PATTERN, DrawingTool.CYPHER_PATTERN -> listOf("X", "A", "B", "C", "D")
            DrawingTool.ABCD_PATTERN, DrawingTool.TRIANGLE_PATTERN -> listOf("A", "B", "C", "D")
            DrawingTool.HEAD_AND_SHOULDERS -> listOf("", "LS", "", "Head", "", "RS", "")
            DrawingTool.THREE_DRIVES_PATTERN -> listOf("", "1", "A", "2", "C", "3")
            else -> emptyList()
        }
        for (i in pts.indices) {
            val name = names.getOrNull(i).orEmpty()
            if (name.isNotEmpty()) {
                val above = i == 0 || pts[i].y <= pts[i - 1].y
                labels += ScreenLabel(pts[i].x, pts[i].y + (if (above) -12f else 14f) * dp, name, st.strokeColor, bold = true)
            }
        }
        // Harmonic Fibonacci leg ratios
        if (st.showRatios && drawing.anchors.size >= 4) {
            fun addRatio(n0: Int, n1: Int, d0: Int, d1: Int, from: Int, to: Int) {
                if (maxOf(n0, n1, d0, d1, from, to) >= drawing.anchors.size) return
                val num = abs(drawing.anchors[n1].price - drawing.anchors[n0].price)
                val den = abs(drawing.anchors[d1].price - drawing.anchors[d0].price)
                if (den > 0.0) {
                    val r = num / den
                    if (r.isFinite() && r <= 1000.0) {
                        segs += ScreenSegment(pts[from].x, pts[from].y, pts[to].x, pts[to].y, st.strokeColor, 0.9f, LineDash.DOTTED)
                        labels += ScreenLabel((pts[from].x + pts[to].x) * 0.5f, (pts[from].y + pts[to].y) * 0.5f, formatRatio(r), st.strokeColor, sizeSp = 10f)
                    }
                }
            }
            when (drawing.tool) {
                DrawingTool.XABCD_PATTERN -> {
                    addRatio(1, 2, 0, 1, 0, 2); addRatio(2, 3, 1, 2, 1, 3)
                    addRatio(3, 4, 2, 3, 2, 4); addRatio(1, 4, 0, 1, 0, 4)
                }
                DrawingTool.CYPHER_PATTERN -> {
                    addRatio(1, 2, 0, 1, 0, 2); addRatio(0, 3, 0, 1, 0, 3); addRatio(3, 4, 0, 3, 0, 4)
                }
                DrawingTool.ABCD_PATTERN -> {
                    addRatio(1, 2, 0, 1, 0, 2); addRatio(2, 3, 1, 2, 1, 3)
                }
                DrawingTool.THREE_DRIVES_PATTERN -> {
                    addRatio(1, 2, 0, 1, 0, 2); addRatio(2, 3, 1, 2, 1, 3)
                    addRatio(3, 4, 2, 3, 2, 4); addRatio(4, 5, 3, 4, 3, 5)
                }
                else -> Unit
            }
        }
    }

    private fun projectVwap(drawing: ChartDrawing, coords: ChartCoords, polys: MutableList<ScreenPolyline>) {
        val candles = coords.candles
        if (candles.isEmpty()) return
        val start = coords.barIndexAtTime(drawing.anchors[0].timeMs).roundToInt().coerceIn(0, candles.lastIndex)
        var cumPV = 0.0; var cumV = 0.0
        val pts = mutableListOf<ScreenPoint>()
        for (i in start..candles.lastIndex) {
            val c = candles[i]
            val typ = (c.high + c.low + c.close) / 3.0
            val vol = (c.volume ?: 1.0).coerceAtLeast(1e-9)
            cumPV += typ * vol; cumV += vol
            val vwap = cumPV / cumV
            pts += ScreenPoint(coords.timeToX(c.time * 1000L), coords.priceToY(vwap))
        }
        if (pts.size >= 2) polys += ScreenPolyline(pts, drawing.style.strokeColor, drawing.style.strokeWidth, drawing.style.dash)
    }

    private fun projectVolumeProfile(
        drawing: ChartDrawing, coords: ChartCoords,
        rects: MutableList<ScreenRect>, segs: MutableList<ScreenSegment>, labels: MutableList<ScreenLabel>
    ) {
        val candles = coords.candles
        if (candles.isEmpty()) return
        val start = coords.barIndexAtTime(drawing.anchors[0].timeMs).roundToInt().coerceIn(0, candles.lastIndex)
        val end = if (drawing.tool == DrawingTool.FIXED_RANGE_VOLUME_PROFILE && drawing.anchors.size >= 2) {
            coords.barIndexAtTime(drawing.anchors[1].timeMs).roundToInt().coerceIn(0, candles.lastIndex)
        } else candles.lastIndex
        val loIdx = min(start, end); val hiIdx = max(start, end)
        var minP = Double.MAX_VALUE; var maxP = -Double.MAX_VALUE
        for (i in loIdx..hiIdx) {
            minP = min(minP, candles[i].low); maxP = max(maxP, candles[i].high)
        }
        if (!minP.isFinite() || !maxP.isFinite() || maxP <= minP) return
        val rows = 20
        val buckets = DoubleArray(rows)
        val step = (maxP - minP) / rows
        for (i in loIdx..hiIdx) {
            val c = candles[i]
            val v = (c.volume ?: 1.0).coerceAtLeast(0.0)
            val b = (((c.close - minP) / step).toInt()).coerceIn(0, rows - 1)
            buckets[b] += v
        }
        val peak = buckets.maxOrNull()?.takeIf { it > 0.0 } ?: return
        val leftX = coords.timeToX(candles[loIdx].time * 1000L)
        val rightX = coords.timeToX(candles[hiIdx].time * 1000L)
        val maxBarW = max(abs(rightX - leftX) * 0.4f, 36f * coords.dp)
        val baseX = min(leftX, rightX)
        var pocRow = 0
        for (r in 0 until rows) {
            if (buckets[r] > buckets[pocRow]) pocRow = r
            val yBot = coords.priceToY(minP + r * step)
            val yTop = coords.priceToY(minP + (r + 1) * step)
            val barW = ((buckets[r] / peak) * maxBarW).toFloat()
            val col = (drawing.style.strokeColor and 0x00FFFFFF) or 0x66000000
            rects += ScreenRect(baseX, min(yTop, yBot), baseX + barW, max(yTop, yBot), 0, 0f, fillColor = col)
        }
        val pocPrice = minP + (pocRow + 0.5) * step
        val pocY = coords.priceToY(pocPrice)
        segs += ScreenSegment(baseX, pocY, max(rightX, baseX + maxBarW), pocY, 0xFFF23645.toInt(), 1.5f)
        labels += ScreenLabel(baseX + 6f * coords.dp, pocY - 6f * coords.dp, "POC %.2f".format(pocPrice), 0xFFF23645.toInt(), sizeSp = 10f, alignCenter = false)
    }

    private fun elliottLabels(tool: DrawingTool, degree: String): List<String> {
        val raw = when (tool) {
            DrawingTool.ELLIOTT_IMPULSE -> listOf("", "1", "2", "3", "4", "5")
            DrawingTool.ELLIOTT_CORRECTION -> listOf("", "A", "B", "C")
            DrawingTool.ELLIOTT_TRIANGLE -> listOf("", "A", "B", "C", "D", "E")
            DrawingTool.ELLIOTT_DOUBLE_COMBO -> listOf("", "W", "X", "Y")
            DrawingTool.ELLIOTT_TRIPLE_COMBO -> listOf("", "W", "X", "Y", "X", "Z")
            else -> emptyList()
        }
        val brackets = when (degree) {
            "grand_supercycle", "primary", "minute" -> "((" to "))"
            "supercycle", "intermediate", "minuette" -> "(" to ")"
            else -> "" to ""
        }
        return raw.map { if (it.isEmpty()) "" else "${brackets.first}$it${brackets.second}" }
    }

    private fun captureBars(candles: List<Candle>, fromMs: Long, toMs: Long): BarsCopy {
        if (candles.isEmpty()) {
            return BarsCopy(fromMs, toMs, listOf(doubleArrayOf(0.0, 1.0, -1.0, 0.5)))
        }
        val lo = min(fromMs, toMs) / 1000L; val hi = max(fromMs, toMs) / 1000L
        val slice = candles.filter { it.time in lo..hi }.take(BarsCopy.MAX_BARS)
            .ifEmpty { listOf(candles.last()) }
        val base = slice.first().close
        val rel = slice.map { doubleArrayOf(it.open - base, it.high - base, it.low - base, it.close - base) }
        return BarsCopy(slice.first().time * 1000L, slice.last().time * 1000L, rel)
    }

    private fun sampleQuadBezier(p0: ScreenPoint, c: ScreenPoint, p1: ScreenPoint, steps: Int): List<ScreenPoint> =
        (0..steps).map { i ->
            val t = i.toFloat() / steps; val u = 1f - t
            ScreenPoint(u * u * p0.x + 2 * u * t * c.x + t * t * p1.x, u * u * p0.y + 2 * u * t * c.y + t * t * p1.y)
        }

    private fun sampleCubicBezier(p0: ScreenPoint, c1: ScreenPoint, c2: ScreenPoint, p1: ScreenPoint, steps: Int): List<ScreenPoint> =
        (0..steps).map { i ->
            val t = i.toFloat() / steps; val u = 1f - t
            val x = u.pow(3) * p0.x + 3 * u * u * t * c1.x + 3 * u * t * t * c2.x + t.pow(3) * p1.x
            val y = u.pow(3) * p0.y + 3 * u * u * t * c1.y + 3 * u * t * t * c2.y + t.pow(3) * p1.y
            ScreenPoint(x, y)
        }

    private fun formatRatio(v: Double): String {
        val text = "%.3f".format(v)
        return text.trimEnd('0').trimEnd('.')
    }

    private fun distToSegment(px: Float, py: Float, x1: Float, y1: Float, x2: Float, y2: Float): Float {
        val dx = x2 - x1; val dy = y2 - y1
        val lenSq = dx * dx + dy * dy
        if (lenSq < 1e-6f) return hypot((px - x1).toDouble(), (py - y1).toDouble()).toFloat()
        val t = (((px - x1) * dx + (py - y1) * dy) / lenSq).coerceIn(0f, 1f)
        return hypot((px - (x1 + t * dx)).toDouble(), (py - (y1 + t * dy)).toDouble()).toFloat()
    }

    private fun distToRectEdge(px: Float, py: Float, l: Float, t: Float, r: Float, b: Float): Float = minOf(
        distToSegment(px, py, l, t, r, t),
        distToSegment(px, py, r, t, r, b),
        distToSegment(px, py, r, b, l, b),
        distToSegment(px, py, l, b, l, t)
    )

    private fun pointInPolygon(px: Float, py: Float, poly: List<ScreenPoint>): Boolean {
        var inside = false
        var j = poly.lastIndex
        for (i in poly.indices) {
            val xi = poly[i].x; val yi = poly[i].y
            val xj = poly[j].x; val yj = poly[j].y
            if (((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / ((yj - yi).takeIf { abs(it) > 1e-6f } ?: 1e-6f) + xi)) {
                inside = !inside
            }
            j = i
        }
        return inside
    }
}
