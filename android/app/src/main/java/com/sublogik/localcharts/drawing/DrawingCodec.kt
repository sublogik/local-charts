package com.sublogik.localcharts.drawing

import org.json.JSONArray
import org.json.JSONObject
import java.math.BigInteger

/**
 * Lossless JSON codec matching the desktop `SyncedDrawing` schema (`src/model/drawings/synced.rs`,
 * `src/model/drawings/mod.rs`) AND Android's `WorkspaceDrawing.read` contract (`sync/WorkspaceDrawing.kt`).
 *
 * - Produces exact `SyncedDrawing` envelopes: `{"id", "scope", "market", "z", "drawing": {"Shape"|"Brush": {"id", "since": 5, ...}}}`.
 * - Explicitly refuses temporary [DrawingTool.RULER] so ruler measurements are never serialized or persisted.
 * - Preserves desktop-only fields via [ChartDrawing.rawExtras].
 */
object DrawingCodec {

    /** Produces a pure Map<String, Any?> document compatible with `WorkspaceDrawing.read("syncdrawing.$id", doc)`. */
    fun toWorkspaceDocument(drawing: ChartDrawing): Map<String, Any?> {
        require(!drawing.tool.isTemporary) { "Temporary ruler cannot be serialized" }
        val scope: Any = drawing.scopeLayout?.let { layout ->
            layout.toLongOrNull() ?: layout.toULongOrNull()?.let { BigInteger(layout) }
        }?.let { mapOf("layout" to it) } ?: "global"
        val body = linkedMapOf<String, Any?>()
        body.putAll(drawing.rawExtras)
        body["id"] = drawing.id
        body["since"] = ChartDrawing.FORMAT_VERSION
        body["locked"] = drawing.locked
        body["hidden"] = drawing.hidden
        body["style"] = encodeStyleMap(drawing.style)
        encodeVisibilityMap(drawing.visibility)?.let { body["visibility"] = it }

        val variant: Map<String, Any?> = if (drawing.tool == DrawingTool.BRUSH) {
            body["points"] = drawing.anchors.map(::encodeAnchorMap)
            body["width"] = drawing.style.strokeWidth.toDouble()
            if (drawing.smooth) body["smooth"] = true
            mapOf("Brush" to body)
        } else {
            body["geometry"] = encodeGeometryMap(drawing)
            body["text"] = drawing.text
            mapOf("Shape" to body)
        }

        return linkedMapOf(
            "id" to drawing.id,
            "scope" to scope,
            "market" to drawing.market,
            "z" to drawing.z,
            "drawing" to variant
        )
    }

    /** Decodes a `WorkspaceDrawing` / desktop `SyncedDrawing` document map into a [ChartDrawing]. */
    @Suppress("UNCHECKED_CAST")
    fun fromWorkspaceDocument(doc: Map<String, Any?>): ChartDrawing? {
        val id = (doc["id"] as? Number)?.toLong() ?: return null
        if (id !in ChartDrawing.FIRST_ID until ChartDrawing.END_ID) return null
        val market = doc["market"] as? String ?: return null
        if (market.indexOf(':') !in 1 until market.lastIndex) return null
        val z = (doc["z"] as? Number)?.toLong() ?: 0L
        val scopeLayout = when (val s = doc["scope"]) {
            "global", null -> null
            is Map<*, *> -> (s["layout"] as? Number)?.toString()
            else -> return null
        }
        val variant = doc["drawing"] as? Map<String, Any?> ?: return null
        val variantKey = variant.keys.singleOrNull() ?: return null
        if (variantKey == "Ruler") return null
        val body = variant[variantKey] as? Map<String, Any?> ?: return null
        val bodyId = (body["id"] as? Number)?.toLong() ?: return null
        if (bodyId != id) return null

        val locked = body["locked"] as? Boolean ?: false
        val hidden = body["hidden"] as? Boolean ?: false
        val visibility = decodeVisibilityMap(body["visibility"] as? Map<String, Any?>)

        val knownBodyKeys = setOf("id", "since", "locked", "hidden", "style", "visibility", "points", "width", "smooth", "geometry", "text")
        val extras = body.filterKeys { it !in knownBodyKeys }

        if (variantKey == "Brush") {
            val pts = decodeAnchorList(body["points"] as? List<*>) ?: return null
            if (pts.isEmpty()) return null
            val baseStyle = DrawingTool.BRUSH.defaultStyle()
            val width = (body["width"] as? Number)?.toFloat() ?: baseStyle.strokeWidth
            val style = decodeStyleMap(body["style"] as? Map<String, Any?>, baseStyle.copy(strokeWidth = width))
            return ChartDrawing(
                id = id, market = market, tool = DrawingTool.BRUSH, anchors = pts,
                style = style, z = z, locked = locked, hidden = hidden,
                smooth = body["smooth"] as? Boolean ?: false,
                visibility = visibility,
                scopeLayout = scopeLayout, rawExtras = extras
            )
        }

        if (variantKey != "Shape") return null
        val geo = body["geometry"] as? Map<String, Any?> ?: return null
        val decoded = decodeGeometryMap(geo) ?: return null
        val style = decodeStyleMap(body["style"] as? Map<String, Any?>, decoded.tool.defaultStyle())
        val text = (body["text"] as? String).orEmpty().take(decoded.tool.maxTextChars)

        return ChartDrawing(
            id = id, market = market, tool = decoded.tool, anchors = decoded.anchors,
            style = style, text = text, z = z, locked = locked, hidden = hidden,
            closed = decoded.closed, smooth = decoded.smooth,
            visibility = visibility,
            table = decoded.table, image = decoded.image, post = decoded.post,
            barsCopy = decoded.barsCopy, ghostSeed = decoded.ghostSeed,
            scopeLayout = scopeLayout, rawExtras = extras
        )
    }

    fun encodeListToJson(drawings: List<ChartDrawing>): String {
        val arr = JSONArray()
        for (d in drawings) {
            if (!d.tool.isTemporary) {
                arr.put(toJsonValue(toWorkspaceDocument(d)))
            }
        }
        return JSONObject().apply {
            put("version", ChartDrawing.FORMAT_VERSION)
            put("drawings", arr)
        }.toString()
    }

    fun decodeListFromJson(raw: String): List<ChartDrawing> {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return emptyList()
        val arr = if (trimmed.startsWith("[")) JSONArray(trimmed)
        else JSONObject(trimmed).optJSONArray("drawings") ?: return emptyList()
        val out = mutableListOf<ChartDrawing>()
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            val map = fromJsonObject(obj)
            fromWorkspaceDocument(map)?.let(out::add)
        }
        return out.sortedWith(compareBy({ it.z }, { it.id }))
    }

    // ── Geometry mapping (1-for-1 with Rust `enum Geometry` in src/model/drawings/mod.rs) ───

    private data class DecodedGeo(
        val tool: DrawingTool,
        val anchors: List<Anchor>,
        val closed: Boolean = false,
        val smooth: Boolean = false,
        val table: TableContent? = null,
        val image: ImageRef? = null,
        val post: PostRef? = null,
        val barsCopy: BarsCopy? = null,
        val ghostSeed: Long = 0L
    )

    private fun encodeGeometryMap(d: ChartDrawing): Map<String, Any?> {
        val a = d.anchors
        fun pt(i: Int) = encodeAnchorMap(a[i.coerceIn(0, a.lastIndex)])
        return when (d.tool) {
            DrawingTool.TREND_LINE -> mapOf("trend_line" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.RAY -> mapOf("ray" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.INFO_LINE -> mapOf("info_line" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.EXTENDED_LINE -> mapOf("extended_line" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.TREND_ANGLE -> mapOf("trend_angle" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.HORIZONTAL_LINE -> mapOf("horizontal_line" to mapOf("at" to pt(0)))
            DrawingTool.HORIZONTAL_RAY -> mapOf("horizontal_ray" to mapOf("at" to pt(0)))
            DrawingTool.VERTICAL_LINE -> mapOf("vertical_line" to mapOf("at" to pt(0)))
            DrawingTool.CROSSLINE -> mapOf("crossline" to mapOf("at" to pt(0)))
            DrawingTool.PARALLEL_CHANNEL -> mapOf("parallel_channel" to mapOf("a" to pt(0), "b" to pt(1), "c" to pt(2)))
            DrawingTool.REGRESSION_TREND -> mapOf("regression" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.FLAT_CHANNEL -> mapOf("flat_channel" to mapOf("a" to pt(0), "b" to pt(1), "c" to pt(2)))
            DrawingTool.DISJOINT_CHANNEL -> mapOf("disjoint_channel" to mapOf("a" to pt(0), "b" to pt(1), "c" to pt(2), "d" to pt(3)))

            DrawingTool.PITCHFORK -> mapOf("pitchfork" to mapOf("variant" to "standard", "p1" to pt(0), "p2" to pt(1), "p3" to pt(2)))
            DrawingTool.SCHIFF_PITCHFORK -> mapOf("pitchfork" to mapOf("variant" to "schiff", "p1" to pt(0), "p2" to pt(1), "p3" to pt(2)))
            DrawingTool.MODIFIED_SCHIFF_PITCHFORK -> mapOf("pitchfork" to mapOf("variant" to "modified_schiff", "p1" to pt(0), "p2" to pt(1), "p3" to pt(2)))
            DrawingTool.INSIDE_PITCHFORK -> mapOf("pitchfork" to mapOf("variant" to "inside", "p1" to pt(0), "p2" to pt(1), "p3" to pt(2)))

            DrawingTool.FIB_RETRACEMENT -> fibMap("retracement", a)
            DrawingTool.FIB_EXTENSION -> fibMap("extension", a)
            DrawingTool.FIB_CHANNEL -> fibMap("channel", a)
            DrawingTool.FIB_TIME_ZONE -> fibMap("time_zone", a)
            DrawingTool.FIB_SPEED_FAN -> fibMap("speed_fan", a)
            DrawingTool.FIB_TREND_TIME -> fibMap("trend_time", a)
            DrawingTool.FIB_CIRCLES -> fibMap("circles", a)
            DrawingTool.FIB_SPIRAL -> fibMap("spiral", a)
            DrawingTool.FIB_SPEED_ARCS -> fibMap("speed_arcs", a)
            DrawingTool.FIB_WEDGE -> fibMap("wedge", a)
            DrawingTool.PITCHFAN -> fibMap("pitchfan", a)

            DrawingTool.GANN_BOX -> mapOf("gann" to mapOf("kind" to "box", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.GANN_SQUARE_FIXED -> mapOf("gann" to mapOf("kind" to "square_fixed", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.GANN_SQUARE -> mapOf("gann" to mapOf("kind" to "square", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.GANN_FAN -> mapOf("gann" to mapOf("kind" to "fan", "points" to a.map(::encodeAnchorMap)))

            DrawingTool.XABCD_PATTERN -> mapOf("pattern" to mapOf("kind" to "xabcd", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.CYPHER_PATTERN -> mapOf("pattern" to mapOf("kind" to "cypher", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.HEAD_AND_SHOULDERS -> mapOf("pattern" to mapOf("kind" to "head_and_shoulders", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.ABCD_PATTERN -> mapOf("pattern" to mapOf("kind" to "abcd", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.TRIANGLE_PATTERN -> mapOf("pattern" to mapOf("kind" to "triangle", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.THREE_DRIVES_PATTERN -> mapOf("pattern" to mapOf("kind" to "three_drives", "points" to a.map(::encodeAnchorMap)))

            DrawingTool.ELLIOTT_IMPULSE -> mapOf("wave" to mapOf("kind" to "impulse", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.ELLIOTT_CORRECTION -> mapOf("wave" to mapOf("kind" to "correction", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.ELLIOTT_TRIANGLE -> mapOf("wave" to mapOf("kind" to "triangle", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.ELLIOTT_DOUBLE_COMBO -> mapOf("wave" to mapOf("kind" to "double_combo", "points" to a.map(::encodeAnchorMap)))
            DrawingTool.ELLIOTT_TRIPLE_COMBO -> mapOf("wave" to mapOf("kind" to "triple_combo", "points" to a.map(::encodeAnchorMap)))

            DrawingTool.CYCLIC_LINES -> mapOf("cycle" to mapOf("kind" to "cyclic_lines", "a" to pt(0), "b" to pt(1)))
            DrawingTool.TIME_CYCLES -> mapOf("cycle" to mapOf("kind" to "time_cycles", "a" to pt(0), "b" to pt(1)))
            DrawingTool.SINE_LINE -> mapOf("cycle" to mapOf("kind" to "sine_line", "a" to pt(0), "b" to pt(1)))

            DrawingTool.LONG_POSITION -> mapOf("position" to mapOf("side" to "long", "entry" to pt(0), "target" to pt(1), "stop" to pt(2)))
            DrawingTool.SHORT_POSITION -> mapOf("position" to mapOf("side" to "short", "entry" to pt(0), "target" to pt(1), "stop" to pt(2)))
            DrawingTool.POSITION_FORECAST -> mapOf("forecast" to mapOf("source" to pt(0), "target" to pt(1)))
            DrawingTool.BARS_PATTERN -> {
                val b = d.barsCopy ?: BarsCopy(a[0].timeMs, a[0].timeMs, listOf(doubleArrayOf(0.0, 1.0, -1.0, 0.5)))
                mapOf("bars" to mapOf(
                    "at" to pt(0), "from_ms" to b.fromMs, "to_ms" to b.toMs,
                    "bars" to b.bars.map { it.toList() }, "mode" to b.mode,
                    "mirrored" to b.mirrored, "flipped" to b.flipped
                ))
            }
            DrawingTool.GHOST_FEED -> mapOf("ghost" to mapOf("start" to pt(0), "end" to pt(1), "seed" to unsignedLong(d.ghostSeed)))
            DrawingTool.SECTOR -> mapOf("sector" to mapOf("center" to pt(0), "radius" to pt(1), "tip" to pt(2)))
            DrawingTool.ANCHORED_VWAP -> mapOf("vwap" to mapOf("at" to pt(0)))
            DrawingTool.FIXED_RANGE_VOLUME_PROFILE -> mapOf("fixed_profile" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.ANCHORED_VOLUME_PROFILE -> mapOf("anchored_profile" to mapOf("at" to pt(0)))
            DrawingTool.PRICE_RANGE -> mapOf("measure" to mapOf("kind" to "price", "a" to pt(0), "b" to pt(1)))
            DrawingTool.DATE_RANGE -> mapOf("measure" to mapOf("kind" to "date", "a" to pt(0), "b" to pt(1)))
            DrawingTool.DATE_AND_PRICE_RANGE -> mapOf("measure" to mapOf("kind" to "date_and_price", "a" to pt(0), "b" to pt(1)))

            DrawingTool.HIGHLIGHTER -> mapOf("highlighter" to mapOf("points" to a.map(::encodeAnchorMap), "smooth" to d.smooth))
            DrawingTool.ARROW_MARKER -> mapOf("arrow_marker" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.ARROW -> mapOf("arrow" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.ARROW_MARK_UP -> mapOf("arrow_mark" to mapOf("at" to pt(0), "direction" to "up"))
            DrawingTool.ARROW_MARK_DOWN -> mapOf("arrow_mark" to mapOf("at" to pt(0), "direction" to "down"))
            DrawingTool.RECTANGLE -> mapOf("rectangle" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.ROTATED_RECTANGLE -> mapOf("rotated_rectangle" to mapOf("a" to pt(0), "b" to pt(1), "width" to pt(2)))
            DrawingTool.PATH -> mapOf("path" to mapOf("points" to a.map(::encodeAnchorMap)))
            DrawingTool.CIRCLE -> mapOf("circle" to mapOf("center" to pt(0), "edge" to pt(1)))
            DrawingTool.ELLIPSE -> mapOf("ellipse" to mapOf("a" to pt(0), "b" to pt(1)))
            DrawingTool.POLYLINE -> mapOf("polyline" to mapOf("points" to a.map(::encodeAnchorMap), "closed" to d.closed))
            DrawingTool.TRIANGLE -> mapOf("triangle" to mapOf("points" to a.take(3).map(::encodeAnchorMap)))
            DrawingTool.ARC -> mapOf("arc" to mapOf("start" to pt(0), "end" to pt(1), "through" to pt(2)))
            DrawingTool.CURVE -> mapOf("curve" to mapOf("a" to pt(0), "b" to pt(1), "control" to pt(2)))
            DrawingTool.DOUBLE_CURVE -> mapOf("double_curve" to mapOf("a" to pt(0), "b" to pt(1), "c1" to pt(2), "c2" to pt(3)))

            DrawingTool.TEXT -> mapOf("annotation" to mapOf("kind" to "text", "at" to pt(0)))
            DrawingTool.COMMENT -> mapOf("annotation" to mapOf("kind" to "comment", "at" to pt(0)))
            DrawingTool.PRICE_LABEL -> mapOf("annotation" to mapOf("kind" to "price_label", "at" to pt(0)))
            DrawingTool.FLAG_MARK -> mapOf("annotation" to mapOf("kind" to "flag_mark", "at" to pt(0)))
            DrawingTool.PIN -> mapOf("annotation" to mapOf("kind" to "pin", "at" to pt(0)))
            DrawingTool.NOTE -> mapOf("leader" to mapOf("kind" to "note", "at" to pt(0), "label" to pt(1)))
            DrawingTool.PRICE_NOTE -> mapOf("leader" to mapOf("kind" to "price_note", "at" to pt(0), "label" to pt(1)))
            DrawingTool.CALLOUT -> mapOf("leader" to mapOf("kind" to "callout", "at" to pt(0), "label" to pt(1)))
            DrawingTool.SIGNPOST -> mapOf("signpost" to mapOf("anchor" to pt(0), "label" to pt(1)))
            DrawingTool.TABLE -> {
                val t = d.table ?: TableContent()
                val m = linkedMapOf<String, Any?>(
                    "at" to pt(0), "columns" to t.columns.map(Float::toDouble),
                    "rows" to t.rows.map(Float::toDouble), "cells" to t.cells
                )
                if (t.spreadsheet) m["spreadsheet"] = true
                if (t.screenX != null && t.screenY != null) m["screen"] = mapOf("x" to t.screenX.toDouble(), "y" to t.screenY.toDouble())
                mapOf("table" to m)
            }
            DrawingTool.IMAGE -> {
                val img = d.image ?: ImageRef.defaultFor("0".repeat(64), "image.png", 320, 240)
                val m = linkedMapOf<String, Any?>(
                    "at" to pt(0),
                    "size" to listOf(img.displayWidth.toDouble(), img.displayHeight.toDouble()),
                    "asset" to img.asset,
                    "name" to img.name,
                    "pixels" to listOf(img.widthPx.toLong(), img.heightPx.toLong())
                )
                if (img.opacity != 1f) m["opacity"] = img.opacity.toDouble()
                if (!img.keepAspect) m["keep_aspect"] = false
                mapOf("image" to m)
            }
            DrawingTool.POST -> {
                val p = d.post ?: PostRef(1750000000000000000L, "post")
                val linkMap = linkedMapOf<String, Any?>("id" to p.postId, "handle" to p.handle)
                val cardMap = linkedMapOf<String, Any?>(
                    "link" to linkMap,
                    "size" to listOf(p.sizeWidth.toDouble(), p.sizeHeight.toDouble())
                )
                if (p.title.isNotEmpty() || p.author.isNotEmpty() || p.excerpt.isNotEmpty() ||
                    p.fetchedAtMs != 0L || p.avatar != null
                ) {
                    val metaMap = linkedMapOf<String, Any?>(
                        "title" to p.title,
                        "author" to p.author,
                        "excerpt" to p.excerpt,
                        "fetched_at_ms" to p.fetchedAtMs
                    )
                    if (p.avatar != null) metaMap["avatar"] = p.avatar
                    cardMap["meta"] = metaMap
                }
                if (p.collapsed) cardMap["collapsed"] = true
                if (p.localText != null) cardMap["local_text"] = p.localText
                mapOf("card" to mapOf("anchor" to pt(0), "card" to cardMap))
            }
            DrawingTool.BRUSH, DrawingTool.RULER -> error("Handled separately")
        }
    }

    @Suppress("UNCHECKED_CAST")
    private fun decodeGeometryMap(geo: Map<String, Any?>): DecodedGeo? {
        val key = geo.keys.singleOrNull() ?: return null
        val body = geo[key] as? Map<String, Any?> ?: return null
        fun anchor(field: String) = decodeAnchorMap(body[field] as? Map<String, Any?>)
        fun pair(f1: String = "a", f2: String = "b"): List<Anchor>? {
            val a = anchor(f1) ?: return null; val b = anchor(f2) ?: return null; return listOf(a, b)
        }
        fun triple(f1: String, f2: String, f3: String): List<Anchor>? {
            val a = anchor(f1) ?: return null; val b = anchor(f2) ?: return null; val c = anchor(f3) ?: return null
            return listOf(a, b, c)
        }
        return when (key) {
            "trend_line" -> DecodedGeo(DrawingTool.TREND_LINE, pair() ?: return null)
            "ray" -> DecodedGeo(DrawingTool.RAY, pair() ?: return null)
            "info_line" -> DecodedGeo(DrawingTool.INFO_LINE, pair() ?: return null)
            "extended_line" -> DecodedGeo(DrawingTool.EXTENDED_LINE, pair() ?: return null)
            "trend_angle" -> DecodedGeo(DrawingTool.TREND_ANGLE, pair() ?: return null)
            "horizontal_line" -> DecodedGeo(DrawingTool.HORIZONTAL_LINE, listOf(anchor("at") ?: return null))
            "horizontal_ray" -> DecodedGeo(DrawingTool.HORIZONTAL_RAY, listOf(anchor("at") ?: return null))
            "vertical_line" -> DecodedGeo(DrawingTool.VERTICAL_LINE, listOf(anchor("at") ?: return null))
            "crossline" -> DecodedGeo(DrawingTool.CROSSLINE, listOf(anchor("at") ?: return null))
            "parallel_channel" -> DecodedGeo(DrawingTool.PARALLEL_CHANNEL, triple("a", "b", "c") ?: return null)
            "regression" -> DecodedGeo(DrawingTool.REGRESSION_TREND, pair() ?: return null)
            "flat_channel" -> DecodedGeo(DrawingTool.FLAT_CHANNEL, triple("a", "b", "c") ?: return null)
            "disjoint_channel" -> {
                val a = anchor("a") ?: return null; val b = anchor("b") ?: return null
                val c = anchor("c") ?: return null; val d = anchor("d") ?: return null
                DecodedGeo(DrawingTool.DISJOINT_CHANNEL, listOf(a, b, c, d))
            }
            "pitchfork" -> {
                val tool = when (body["variant"] as? String) {
                    "standard" -> DrawingTool.PITCHFORK
                    "schiff" -> DrawingTool.SCHIFF_PITCHFORK
                    "modified_schiff" -> DrawingTool.MODIFIED_SCHIFF_PITCHFORK
                    "inside" -> DrawingTool.INSIDE_PITCHFORK
                    else -> return null
                }
                DecodedGeo(tool, triple("p1", "p2", "p3") ?: return null)
            }
            "fib" -> {
                val tool = when (body["kind"] as? String) {
                    "retracement" -> DrawingTool.FIB_RETRACEMENT
                    "extension" -> DrawingTool.FIB_EXTENSION
                    "channel" -> DrawingTool.FIB_CHANNEL
                    "time_zone" -> DrawingTool.FIB_TIME_ZONE
                    "speed_fan" -> DrawingTool.FIB_SPEED_FAN
                    "trend_time" -> DrawingTool.FIB_TREND_TIME
                    "circles" -> DrawingTool.FIB_CIRCLES
                    "spiral" -> DrawingTool.FIB_SPIRAL
                    "speed_arcs" -> DrawingTool.FIB_SPEED_ARCS
                    "wedge" -> DrawingTool.FIB_WEDGE
                    "pitchfan" -> DrawingTool.PITCHFAN
                    else -> return null
                }
                DecodedGeo(tool, decodeAnchorList(body["points"] as? List<*>) ?: return null)
            }
            "gann" -> {
                val tool = when (body["kind"] as? String) {
                    "box" -> DrawingTool.GANN_BOX
                    "square_fixed" -> DrawingTool.GANN_SQUARE_FIXED
                    "square" -> DrawingTool.GANN_SQUARE
                    "fan" -> DrawingTool.GANN_FAN
                    else -> return null
                }
                DecodedGeo(tool, decodeAnchorList(body["points"] as? List<*>) ?: return null)
            }
            "pattern" -> {
                val tool = when (body["kind"] as? String) {
                    "xabcd" -> DrawingTool.XABCD_PATTERN
                    "cypher" -> DrawingTool.CYPHER_PATTERN
                    "head_and_shoulders" -> DrawingTool.HEAD_AND_SHOULDERS
                    "abcd" -> DrawingTool.ABCD_PATTERN
                    "triangle" -> DrawingTool.TRIANGLE_PATTERN
                    "three_drives" -> DrawingTool.THREE_DRIVES_PATTERN
                    else -> return null
                }
                DecodedGeo(tool, decodeAnchorList(body["points"] as? List<*>) ?: return null)
            }
            "wave" -> {
                val tool = when (body["kind"] as? String) {
                    "impulse" -> DrawingTool.ELLIOTT_IMPULSE
                    "correction" -> DrawingTool.ELLIOTT_CORRECTION
                    "triangle" -> DrawingTool.ELLIOTT_TRIANGLE
                    "double_combo" -> DrawingTool.ELLIOTT_DOUBLE_COMBO
                    "triple_combo" -> DrawingTool.ELLIOTT_TRIPLE_COMBO
                    else -> return null
                }
                DecodedGeo(tool, decodeAnchorList(body["points"] as? List<*>) ?: return null)
            }
            "cycle" -> {
                val tool = when (body["kind"] as? String) {
                    "cyclic_lines" -> DrawingTool.CYCLIC_LINES
                    "time_cycles" -> DrawingTool.TIME_CYCLES
                    "sine_line" -> DrawingTool.SINE_LINE
                    else -> return null
                }
                DecodedGeo(tool, pair() ?: return null)
            }
            "position" -> {
                val tool = when (body["side"] as? String) {
                    "long" -> DrawingTool.LONG_POSITION
                    "short" -> DrawingTool.SHORT_POSITION
                    else -> return null
                }
                DecodedGeo(tool, triple("entry", "target", "stop") ?: return null)
            }
            "forecast" -> DecodedGeo(DrawingTool.POSITION_FORECAST, pair("source", "target") ?: return null)
            "bars" -> {
                val at = anchor("at") ?: return null
                val rawBars = (body["bars"] as? List<*>)?.mapNotNull { row ->
                    val list = row as? List<*> ?: return@mapNotNull null
                    if (list.size != 4) return@mapNotNull null
                    DoubleArray(4) { (list[it] as? Number)?.toDouble() ?: return@mapNotNull null }
                } ?: return null
                val copy = BarsCopy(
                    fromMs = (body["from_ms"] as? Number)?.toLong() ?: at.timeMs,
                    toMs = (body["to_ms"] as? Number)?.toLong() ?: at.timeMs,
                    bars = rawBars,
                    mode = body["mode"] as? String ?: "bars",
                    mirrored = body["mirrored"] as? Boolean ?: false,
                    flipped = body["flipped"] as? Boolean ?: false
                )
                DecodedGeo(DrawingTool.BARS_PATTERN, listOf(at), barsCopy = copy)
            }
            "ghost" -> DecodedGeo(
                DrawingTool.GHOST_FEED, pair("start", "end") ?: return null,
                ghostSeed = (body["seed"] as? Number)?.toLong() ?: 0L
            )
            "sector" -> DecodedGeo(DrawingTool.SECTOR, triple("center", "radius", "tip") ?: return null)
            "vwap" -> DecodedGeo(DrawingTool.ANCHORED_VWAP, listOf(anchor("at") ?: return null))
            "fixed_profile" -> DecodedGeo(DrawingTool.FIXED_RANGE_VOLUME_PROFILE, pair() ?: return null)
            "anchored_profile" -> DecodedGeo(DrawingTool.ANCHORED_VOLUME_PROFILE, listOf(anchor("at") ?: return null))
            "measure" -> {
                val tool = when (body["kind"] as? String) {
                    "price" -> DrawingTool.PRICE_RANGE
                    "date" -> DrawingTool.DATE_RANGE
                    "date_and_price" -> DrawingTool.DATE_AND_PRICE_RANGE
                    else -> return null
                }
                DecodedGeo(tool, pair() ?: return null)
            }
            "highlighter" -> DecodedGeo(
                DrawingTool.HIGHLIGHTER, decodeAnchorList(body["points"] as? List<*>) ?: return null,
                smooth = body["smooth"] as? Boolean ?: false
            )
            "arrow_marker" -> DecodedGeo(DrawingTool.ARROW_MARKER, pair() ?: return null)
            "arrow" -> DecodedGeo(DrawingTool.ARROW, pair() ?: return null)
            "arrow_mark" -> {
                val tool = when (body["direction"] as? String) {
                    "up" -> DrawingTool.ARROW_MARK_UP
                    "down" -> DrawingTool.ARROW_MARK_DOWN
                    else -> return null
                }
                DecodedGeo(tool, listOf(anchor("at") ?: return null))
            }
            "rectangle" -> DecodedGeo(DrawingTool.RECTANGLE, pair() ?: return null)
            "rotated_rectangle" -> DecodedGeo(DrawingTool.ROTATED_RECTANGLE, triple("a", "b", "width") ?: return null)
            "path" -> DecodedGeo(DrawingTool.PATH, decodeAnchorList(body["points"] as? List<*>) ?: return null)
            "circle" -> DecodedGeo(DrawingTool.CIRCLE, pair("center", "edge") ?: return null)
            "ellipse" -> DecodedGeo(DrawingTool.ELLIPSE, pair() ?: return null)
            "polyline" -> DecodedGeo(
                DrawingTool.POLYLINE, decodeAnchorList(body["points"] as? List<*>) ?: return null,
                closed = body["closed"] as? Boolean ?: false
            )
            "triangle" -> DecodedGeo(DrawingTool.TRIANGLE, decodeAnchorList(body["points"] as? List<*>) ?: return null)
            "arc" -> DecodedGeo(DrawingTool.ARC, triple("start", "end", "through") ?: return null)
            "curve" -> DecodedGeo(DrawingTool.CURVE, triple("a", "b", "control") ?: return null)
            "double_curve" -> {
                val a = anchor("a") ?: return null; val b = anchor("b") ?: return null
                val c1 = anchor("c1") ?: return null; val c2 = anchor("c2") ?: return null
                DecodedGeo(DrawingTool.DOUBLE_CURVE, listOf(a, b, c1, c2))
            }
            "annotation" -> {
                val tool = when (body["kind"] as? String) {
                    "text" -> DrawingTool.TEXT
                    "comment" -> DrawingTool.COMMENT
                    "price_label" -> DrawingTool.PRICE_LABEL
                    "flag_mark" -> DrawingTool.FLAG_MARK
                    "pin" -> DrawingTool.PIN
                    else -> return null
                }
                DecodedGeo(tool, listOf(anchor("at") ?: return null))
            }
            "leader" -> {
                val tool = when (body["kind"] as? String) {
                    "note" -> DrawingTool.NOTE
                    "price_note" -> DrawingTool.PRICE_NOTE
                    "callout" -> DrawingTool.CALLOUT
                    else -> return null
                }
                DecodedGeo(tool, pair("at", "label") ?: return null)
            }
            "signpost" -> DecodedGeo(DrawingTool.SIGNPOST, pair("anchor", "label") ?: return null)
            "table" -> {
                val at = anchor("at") ?: return null
                val cols = (body["columns"] as? List<*>)?.mapNotNull { (it as? Number)?.toFloat() } ?: listOf(96f, 96f, 96f)
                val rows = (body["rows"] as? List<*>)?.mapNotNull { (it as? Number)?.toFloat() } ?: listOf(30f, 30f, 30f)
                val cells = (body["cells"] as? List<*>)?.map { it as? String ?: "" } ?: List(cols.size * rows.size) { "" }
                val screen = body["screen"] as? Map<String, Any?>
                DecodedGeo(DrawingTool.TABLE, listOf(at), table = TableContent(
                    columns = cols, rows = rows, cells = cells,
                    spreadsheet = body["spreadsheet"] as? Boolean ?: false,
                    screenX = (screen?.get("x") as? Number)?.toFloat(),
                    screenY = (screen?.get("y") as? Number)?.toFloat()
                ))
            }
            "image" -> {
                val at = anchor("at") ?: return null
                val asset = body["asset"] as? String ?: return null
                val name = body["name"] as? String ?: "image.png"
                val size = body["size"] as? List<*>
                val pixels = body["pixels"] as? List<*>
                val img = ImageRef(
                    asset = asset, name = name,
                    widthPx = (pixels?.getOrNull(0) as? Number)?.toInt() ?: 320,
                    heightPx = (pixels?.getOrNull(1) as? Number)?.toInt() ?: 240,
                    displayWidth = (size?.getOrNull(0) as? Number)?.toFloat() ?: 320f,
                    displayHeight = (size?.getOrNull(1) as? Number)?.toFloat() ?: 240f,
                    opacity = (body["opacity"] as? Number)?.toFloat() ?: 1f,
                    keepAspect = body["keep_aspect"] as? Boolean ?: true
                )
                DecodedGeo(DrawingTool.IMAGE, listOf(at), image = img)
            }
            "card" -> {
                val at = anchor("anchor") ?: return null
                val card = body["card"] as? Map<String, Any?> ?: return null
                val link = card["link"] as? Map<String, Any?> ?: return null
                val postId = (link["id"] as? Number)?.toLong() ?: return null
                val size = card["size"] as? List<*>
                val meta = card["meta"] as? Map<String, Any?>
                DecodedGeo(DrawingTool.POST, listOf(at), post = PostRef(
                    postId = postId,
                    handle = link["handle"] as? String,
                    sizeWidth = (size?.getOrNull(0) as? Number)?.toFloat() ?: PostRef.DEFAULT_WIDTH,
                    sizeHeight = (size?.getOrNull(1) as? Number)?.toFloat() ?: PostRef.DEFAULT_HEIGHT,
                    title = meta?.get("title") as? String ?: "",
                    author = meta?.get("author") as? String ?: "",
                    excerpt = meta?.get("excerpt") as? String ?: "",
                    fetchedAtMs = (meta?.get("fetched_at_ms") as? Number)?.toLong() ?: 0L,
                    avatar = meta?.get("avatar") as? String,
                    collapsed = card["collapsed"] as? Boolean ?: false,
                    localText = card["local_text"] as? String
                ))
            }
            else -> null
        }
    }

    private fun unsignedLong(value: Long): Number =
        if (value >= 0L) value else BigInteger.valueOf(value).add(BigInteger.ONE.shiftLeft(64))

    private fun fibMap(kind: String, anchors: List<Anchor>) =
        mapOf("fib" to mapOf("kind" to kind, "points" to anchors.map(::encodeAnchorMap)))

    private fun encodeAnchorMap(a: Anchor): Map<String, Any?> =
        linkedMapOf("time_ms" to a.timeMs, "price" to a.price)

    private fun decodeAnchorMap(map: Map<String, Any?>?): Anchor? {
        if (map == null) return null
        val t = (map["time_ms"] as? Number)?.toLong() ?: return null
        val p = (map["price"] as? Number)?.toDouble() ?: return null
        return if (p.isFinite()) Anchor(t, p) else null
    }

    private fun decodeAnchorList(list: List<*>?): List<Anchor>? {
        if (list == null) return null
        val out = ArrayList<Anchor>(list.size)
        for (item in list) {
            @Suppress("UNCHECKED_CAST")
            val a = decodeAnchorMap(item as? Map<String, Any?>) ?: return null
            out += a
        }
        return out
    }

    private fun encodeVisibilityMap(v: DrawingVisibility): Map<String, Any?>? {
        if (v.hiddenIntervals.isEmpty() && v.mask == null && v.rawExtras.isEmpty()) return null
        val out = linkedMapOf<String, Any?>()
        out.putAll(v.rawExtras)
        if (v.mask != null) out["mask"] = v.mask.toLong()
        if (v.hiddenIntervals.isNotEmpty()) out["hidden_intervals"] = v.hiddenIntervals.sorted()
        return out
    }

    private fun decodeVisibilityMap(map: Map<String, Any?>?): DrawingVisibility {
        if (map == null) return DrawingVisibility()
        val hiddenIntervals = (map["hidden_intervals"] as? List<*>)
            ?.mapNotNull { it as? String }?.toSet() ?: emptySet()
        val mask = (map["mask"] as? Number)?.toInt()
        val extras = map.filterKeys { it != "hidden_intervals" && it != "mask" }
        return DrawingVisibility(hiddenIntervals = hiddenIntervals, mask = mask, rawExtras = extras)
    }

    @Suppress("UNCHECKED_CAST")
    private fun deepMergeMaps(base: Map<String, Any?>, overlay: Map<String, Any?>): Map<String, Any?> {
        if (base.isEmpty()) return overlay
        val out = linkedMapOf<String, Any?>()
        out.putAll(base)
        for ((k, v) in overlay) {
            val prev = out[k]
            out[k] = if (prev is Map<*, *> && v is Map<*, *>) {
                deepMergeMaps(prev as Map<String, Any?>, v as Map<String, Any?>)
            } else {
                v
            }
        }
        return out
    }

    private fun encodeStyleMap(s: DrawingStyle): Map<String, Any?> {
        val m = linkedMapOf<String, Any?>(
            "stroke" to mapOf(
                "color" to DrawingStyle.rgbaArray(s.strokeColor),
                "width" to s.strokeWidth.toDouble(),
                "dash" to s.dash.wire
            ),
            "fill" to mapOf(
                "enabled" to s.fillEnabled,
                "color" to DrawingStyle.rgbaArray(s.fillColor)
            ),
            "text" to mapOf(
                "color" to DrawingStyle.rgbaArray(s.textColor),
                "size" to s.textSize.toDouble(),
                "bold" to s.textBold,
                "italic" to s.textItalic
            ),
            "extend_left" to s.extendLeft,
            "extend_right" to s.extendRight,
            "middle_line" to mapOf("enabled" to s.middleLine),
            "head_start" to s.headStart.wire,
            "head_end" to s.headEnd.wire,
            "show_prices" to s.showPrices,
            "show_labels" to s.showLabels,
            "show_ratios" to s.showRatios,
            "reverse" to s.reverse,
            "log_levels" to s.logLevels,
            "wave_degree" to s.waveDegree
        )
        if (s.fibRatios.isNotEmpty()) m["fib_ratios"] = s.fibRatios
        return deepMergeMaps(s.rawExtras, m)
    }

    @Suppress("UNCHECKED_CAST")
    private fun decodeStyleMap(map: Map<String, Any?>?, base: DrawingStyle): DrawingStyle {
        if (map == null) return base
        val stroke = map["stroke"] as? Map<String, Any?>
        val fill = map["fill"] as? Map<String, Any?>
        val text = map["text"] as? Map<String, Any?>
        val middle = map["middle_line"] as? Map<String, Any?>
        val ratios = (map["fib_ratios"] as? List<*>)?.mapNotNull { (it as? Number)?.toDouble() }
        return base.copy(
            strokeColor = DrawingStyle.fromRgba(stroke?.get("color") as? List<*>, base.strokeColor),
            strokeWidth = (stroke?.get("width") as? Number)?.toFloat() ?: base.strokeWidth,
            dash = LineDash.parse(stroke?.get("dash") as? String ?: base.dash.wire),
            fillEnabled = fill?.get("enabled") as? Boolean ?: base.fillEnabled,
            fillColor = DrawingStyle.fromRgba(fill?.get("color") as? List<*>, base.fillColor),
            textColor = DrawingStyle.fromRgba(text?.get("color") as? List<*>, base.textColor),
            textSize = (text?.get("size") as? Number)?.toFloat() ?: base.textSize,
            textBold = text?.get("bold") as? Boolean ?: base.textBold,
            textItalic = text?.get("italic") as? Boolean ?: base.textItalic,
            extendLeft = map["extend_left"] as? Boolean ?: base.extendLeft,
            extendRight = map["extend_right"] as? Boolean ?: base.extendRight,
            middleLine = middle?.get("enabled") as? Boolean ?: base.middleLine,
            headStart = LineEnd.parse(map["head_start"] as? String ?: base.headStart.wire),
            headEnd = LineEnd.parse(map["head_end"] as? String ?: base.headEnd.wire),
            showPrices = map["show_prices"] as? Boolean ?: base.showPrices,
            showLabels = map["show_labels"] as? Boolean ?: base.showLabels,
            showRatios = map["show_ratios"] as? Boolean ?: base.showRatios,
            reverse = map["reverse"] as? Boolean ?: base.reverse,
            logLevels = map["log_levels"] as? Boolean ?: base.logLevels,
            waveDegree = map["wave_degree"] as? String ?: base.waveDegree,
            fibRatios = ratios ?: base.fibRatios,
            rawExtras = map
        ).sanitized()
    }

    private fun toJsonValue(value: Any?): Any = when (value) {
        null -> JSONObject.NULL
        is Map<*, *> -> JSONObject().apply {
            for ((k, v) in value) put(k as String, toJsonValue(v))
        }
        is List<*> -> JSONArray().apply {
            for (item in value) put(toJsonValue(item))
        }
        else -> value
    }

    private fun fromJsonObject(obj: JSONObject): Map<String, Any?> {
        val map = linkedMapOf<String, Any?>()
        val keys = obj.keys()
        while (keys.hasNext()) {
            val k = keys.next()
            map[k] = fromJsonAny(obj.get(k))
        }
        return map
    }

    private fun fromJsonAny(value: Any?): Any? = when (value) {
        null, JSONObject.NULL -> null
        is JSONObject -> fromJsonObject(value)
        is JSONArray -> List(value.length()) { fromJsonAny(value.get(it)) }
        is Int -> value.toLong()
        else -> value
    }
}
