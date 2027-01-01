package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.Interval
import java.math.BigInteger
import java.security.SecureRandom

internal data class DrawingAnchor(val timeMs: Long, val price: Double) {
    init {
        require(price.isFinite())
    }

    fun toFields(): Fields = mapOf("time_ms" to timeMs, "price" to price)

    companion object {
        fun from(value: Any?): DrawingAnchor? {
            val map = value as? Map<*, *> ?: return null
            val timeMs = (map["time_ms"] as? Number)?.toLong() ?: return null
            val price = (map["price"] as? Number)?.toDouble() ?: return null
            if (!price.isFinite()) return null
            return DrawingAnchor(timeMs, price)
        }
    }
}

internal enum class PhoneDrawingTool(val points: Int, val needsText: Boolean, val desktopName: String) {
    HORIZONTAL_LINE(1, false, "HorizontalLine"),
    TREND_LINE(2, false, "TrendLine"),
    RECTANGLE(2, false, "Rectangle"),
    NOTE(2, true, "Note"),
    TEXT(1, true, "Text"),
    PRICE_LABEL(1, false, "PriceLabel");

    companion object {
        fun fromDesktopName(name: String): PhoneDrawingTool? =
            entries.firstOrNull { it.desktopName == name }
    }
}

/**
 * A stored desktop drawing with exact ids and millisecond anchors. Keep the
 * complete typed drawing while displaying or changing one of its attributes.
 * Market visibility is independent of the active timeframe or current tab.
 */
@ConsistentCopyVisibility
internal data class WorkspaceDrawing private constructor(
    val name: String,
    val market: String,
    val layout: String?,
    val chart: String?,
    val z: Long,
    val document: Fields
) {
    private val variant get() = ExactJson.obj(document["drawing"])
    val isBrush get() = variant.keys.single() == "Brush"
    val shape get() = ExactJson.obj(variant.values.single())
    val text get() = shape["text"] as? String ?: ""
    val hidden get() = shape["hidden"] == true
    val locked get() = shape["locked"] == true
    val visibilityMask: Int
        get() = ((shape["visibility"] as? Map<*, *>)?.get("mask") as? Number)?.toInt()?.and(255) ?: 255
    val pane: Long?
        get() = ((shape["filing"] as? Map<*, *>)?.get("pane") as? Number)?.toLong()
    val filingName: String
        get() = ((shape["filing"] as? Map<*, *>)?.get("name") as? String).orEmpty()

    val geometry: Fields?
        get() = if (isBrush) null else ExactJson.obj(shape["geometry"])

    val geometryKind: String
        get() = if (isBrush) "brush" else geometry!!.keys.single()

    val geometryBody: Fields?
        get() = geometry?.values?.singleOrNull()?.let { if (it is Map<*, *>) ExactJson.obj(it) else null }

    val subKind: String?
        get() = geometryBody?.let {
            (it["kind"] ?: it["side"] ?: it["direction"] ?: it["variant"]) as? String
        }

    val assetId: String?
        get() = if (geometryKind == "image") geometryBody?.get("asset") as? String else null

    val desktopToolName: String?
        get() = when {
            isBrush -> "Brush"
            geometryKind == "horizontal_line" -> "HorizontalLine"
            geometryKind == "trend_line" -> "TrendLine"
            geometryKind == "rectangle" -> "Rectangle"
            geometryKind == "leader" && subKind == "note" -> "Note"
            geometryKind == "annotation" && subKind == "text" -> "Text"
            geometryKind == "annotation" && subKind == "price_label" -> "PriceLabel"
            else -> null
        }

    val textLimit: Int
        get() = when {
            isBrush -> 0
            geometryKind in setOf("annotation", "leader") && subKind in setOf("text", "pin", "note", "callout") -> 2_000
            else -> 500
        }

    val supportsText: Boolean
        get() = !isBrush && geometryKind !in setOf("image", "table", "card", "bars", "ghost", "vwap", "fixed_profile", "anchored_profile")

    fun visibleOn(interval: Interval): Boolean {
        val mask = visibilityMask
        var rows = mask and 0b0111_1111
        if ((mask and 0b1000_0000) == 0 && (rows and 1) != 0) rows = rows or (1 shl 6)
        if (rows == 0) rows = 0b0111_1111
        val bit = when (interval) {
            Interval.MINUTE, Interval.TWO, Interval.THREE, Interval.FIVE,
            Interval.TEN, Interval.FIFTEEN, Interval.THIRTY -> 1 shl 6
            Interval.HOUR, Interval.TWO_HOURS, Interval.THREE_HOURS, Interval.FOUR_HOURS -> 1 shl 0
            Interval.DAY -> 1 shl 1
            Interval.WEEK -> 1 shl 2
            Interval.MONTH -> 1 shl 3
        }
        return (rows and bit) != 0
    }

    /** Anchors in canonical editable order. Returns empty for fixed/non-anchorable shapes. */
    fun anchors(): List<DrawingAnchor> {
        if (isBrush) {
            return (shape["points"] as? List<*>).orEmpty().mapNotNull(DrawingAnchor::from)
        }
        val body = geometryBody ?: return emptyList()
        return when (geometryKind) {
            "horizontal_line", "horizontal_ray", "vertical_line", "crossline",
            "arrow_mark", "annotation", "image", "vwap", "anchored_profile" ->
                listOfNotNull(DrawingAnchor.from(body["at"]))
            "trend_line", "ray", "info_line", "extended_line", "trend_angle",
            "arrow", "arrow_marker", "rectangle", "ellipse", "regression",
            "cycle", "fixed_profile", "measure" ->
                listOfNotNull(DrawingAnchor.from(body["a"]), DrawingAnchor.from(body["b"]))
            "rotated_rectangle" ->
                listOfNotNull(DrawingAnchor.from(body["a"]), DrawingAnchor.from(body["b"]), DrawingAnchor.from(body["width"]))
            "parallel_channel", "flat_channel" ->
                listOfNotNull(DrawingAnchor.from(body["a"]), DrawingAnchor.from(body["b"]), DrawingAnchor.from(body["c"]))
            "disjoint_channel" ->
                listOfNotNull(
                    DrawingAnchor.from(body["a"]), DrawingAnchor.from(body["b"]),
                    DrawingAnchor.from(body["c"]), DrawingAnchor.from(body["d"])
                )
            "circle" ->
                listOfNotNull(DrawingAnchor.from(body["center"]), DrawingAnchor.from(body["edge"]))
            "sector" ->
                listOfNotNull(DrawingAnchor.from(body["center"]), DrawingAnchor.from(body["radius"]), DrawingAnchor.from(body["tip"]))
            "arc" ->
                listOfNotNull(DrawingAnchor.from(body["start"]), DrawingAnchor.from(body["end"]), DrawingAnchor.from(body["through"]))
            "curve" ->
                listOfNotNull(DrawingAnchor.from(body["a"]), DrawingAnchor.from(body["b"]), DrawingAnchor.from(body["control"]))
            "double_curve" ->
                listOfNotNull(
                    DrawingAnchor.from(body["a"]), DrawingAnchor.from(body["b"]),
                    DrawingAnchor.from(body["c1"]), DrawingAnchor.from(body["c2"])
                )
            "pitchfork" ->
                listOfNotNull(DrawingAnchor.from(body["p1"]), DrawingAnchor.from(body["p2"]), DrawingAnchor.from(body["p3"]))
            "leader" ->
                listOfNotNull(DrawingAnchor.from(body["at"]), DrawingAnchor.from(body["label"]))
            "signpost" ->
                listOfNotNull(DrawingAnchor.from(body["anchor"]), DrawingAnchor.from(body["label"]))
            "card" ->
                listOfNotNull(DrawingAnchor.from(body["anchor"]))
            "position" ->
                listOfNotNull(DrawingAnchor.from(body["entry"]), DrawingAnchor.from(body["target"]), DrawingAnchor.from(body["stop"]))
            "forecast" ->
                listOfNotNull(DrawingAnchor.from(body["source"]), DrawingAnchor.from(body["target"]))
            "ghost" ->
                listOfNotNull(DrawingAnchor.from(body["start"]), DrawingAnchor.from(body["end"]))
            "bars" ->
                listOfNotNull(DrawingAnchor.from(body["at"]))
            "table" ->
                listOfNotNull(
                    DrawingAnchor.from(body["at"] ?: (body["anchor"] as? Map<*, *>)?.get("at"))
                )
            "highlighter", "path", "polyline", "triangle", "fib", "gann", "pattern", "wave" ->
                (body["points"] as? List<*>).orEmpty().mapNotNull(DrawingAnchor::from)
            else -> emptyList()
        }
    }

    private fun replaceShape(nextShape: Fields): WorkspaceDrawing {
        val kind = variant.keys.single()
        return read(name, document + ("drawing" to mapOf(kind to nextShape)))
    }

    fun withText(text: String): WorkspaceDrawing {
        require(!isBrush)
        require(text.codePointCount(0, text.length) <= textLimit)
        return replaceShape(shape + ("text" to text))
    }

    fun withStyleAndText(style: Fields, text: String?): WorkspaceDrawing {
        require(!isBrush)
        val updated = shape.toMutableMap()
        updated["style"] = style
        if (text != null && supportsText) {
            require(text.codePointCount(0, text.length) <= textLimit)
            updated["text"] = text
        }
        return replaceShape(updated)
    }

    fun withLocked(locked: Boolean): WorkspaceDrawing =
        replaceShape(shape + ("locked" to locked))

    fun withHidden(hidden: Boolean): WorkspaceDrawing =
        replaceShape(shape + ("hidden" to hidden))

    fun withMovedAnchor(index: Int, next: DrawingAnchor): WorkspaceDrawing {
        require(!locked)
        val current = anchors()
        require(index in current.indices)
        val updated = current.toMutableList()
        updated[index] = next
        // Keep desktop Position invariant: target and stop share the right-edge time.
        if (geometryKind == "position" && updated.size == 3) {
            if (index == 1) updated[2] = updated[2].copy(timeMs = next.timeMs)
            else if (index == 2) updated[1] = updated[1].copy(timeMs = next.timeMs)
        }
        return withAnchors(updated)
    }

    fun withTranslated(deltaTimeMs: Long, deltaPrice: Double): WorkspaceDrawing {
        require(!locked && deltaPrice.isFinite())
        val current = anchors()
        require(current.isNotEmpty())
        val moved = current.map { DrawingAnchor(it.timeMs + deltaTimeMs, it.price + deltaPrice) }
        return withAnchors(moved)
    }

    private fun withAnchors(updated: List<DrawingAnchor>): WorkspaceDrawing {
        if (isBrush) {
            return replaceShape(shape + ("points" to updated.map(DrawingAnchor::toFields)))
        }
        val kind = geometryKind
        val body = geometryBody ?: throw IllegalArgumentException("Unsupported geometry")
        val nextBody: Fields = when (kind) {
            "horizontal_line", "horizontal_ray", "vertical_line", "crossline",
            "arrow_mark", "annotation", "image", "vwap", "anchored_profile", "bars" -> {
                require(updated.size == 1)
                body + ("at" to updated[0].toFields())
            }
            "trend_line", "ray", "info_line", "extended_line", "trend_angle",
            "arrow", "arrow_marker", "rectangle", "ellipse", "regression",
            "cycle", "fixed_profile", "measure" -> {
                require(updated.size == 2)
                body + mapOf("a" to updated[0].toFields(), "b" to updated[1].toFields())
            }
            "rotated_rectangle" -> {
                require(updated.size == 3)
                body + mapOf("a" to updated[0].toFields(), "b" to updated[1].toFields(), "width" to updated[2].toFields())
            }
            "parallel_channel", "flat_channel" -> {
                require(updated.size == 3)
                body + mapOf("a" to updated[0].toFields(), "b" to updated[1].toFields(), "c" to updated[2].toFields())
            }
            "disjoint_channel" -> {
                require(updated.size == 4)
                body + mapOf(
                    "a" to updated[0].toFields(), "b" to updated[1].toFields(),
                    "c" to updated[2].toFields(), "d" to updated[3].toFields()
                )
            }
            "circle" -> {
                require(updated.size == 2)
                body + mapOf("center" to updated[0].toFields(), "edge" to updated[1].toFields())
            }
            "sector" -> {
                require(updated.size == 3)
                body + mapOf("center" to updated[0].toFields(), "radius" to updated[1].toFields(), "tip" to updated[2].toFields())
            }
            "arc" -> {
                require(updated.size == 3)
                body + mapOf("start" to updated[0].toFields(), "end" to updated[1].toFields(), "through" to updated[2].toFields())
            }
            "curve" -> {
                require(updated.size == 3)
                body + mapOf("a" to updated[0].toFields(), "b" to updated[1].toFields(), "control" to updated[2].toFields())
            }
            "double_curve" -> {
                require(updated.size == 4)
                body + mapOf(
                    "a" to updated[0].toFields(), "b" to updated[1].toFields(),
                    "c1" to updated[2].toFields(), "c2" to updated[3].toFields()
                )
            }
            "pitchfork" -> {
                require(updated.size == 3)
                body + mapOf("p1" to updated[0].toFields(), "p2" to updated[1].toFields(), "p3" to updated[2].toFields())
            }
            "leader" -> {
                require(updated.size == 2)
                body + mapOf("at" to updated[0].toFields(), "label" to updated[1].toFields())
            }
            "signpost" -> {
                require(updated.size == 2)
                body + mapOf("anchor" to updated[0].toFields(), "label" to updated[1].toFields())
            }
            "card" -> {
                require(updated.size == 1)
                body + ("anchor" to updated[0].toFields())
            }
            "position" -> {
                require(updated.size == 3)
                body + mapOf(
                    "entry" to updated[0].toFields(),
                    "target" to updated[1].toFields(),
                    "stop" to updated[2].toFields()
                )
            }
            "forecast" -> {
                require(updated.size == 2)
                body + mapOf("source" to updated[0].toFields(), "target" to updated[1].toFields())
            }
            "ghost" -> {
                require(updated.size == 2)
                body + mapOf("start" to updated[0].toFields(), "end" to updated[1].toFields())
            }
            "highlighter", "path", "polyline", "triangle", "fib", "gann", "pattern", "wave" -> {
                body + ("points" to updated.map(DrawingAnchor::toFields))
            }
            else -> throw IllegalArgumentException("Cannot move $kind")
        }
        return replaceShape(shape + ("geometry" to mapOf(kind to nextBody)))
    }

    fun on(market: String, layout: String?, chart: String?): Boolean =
        this.market == market && (this.layout == null || this.layout == layout) &&
            (this.chart == null || this.chart == chart)

    companion object {
        private val id = Regex("0|[1-9][0-9]{0,19}")
        private val random = SecureRandom()
        private fun valid(text: String) = id.matches(text) && text.toULongOrNull() != null

        fun newId(): Long {
            val base = 1L shl 32
            val span = (1L shl 53) - base
            return base + ((random.nextLong() and Long.MAX_VALUE) % span)
        }

        private fun rgba(r: Long, g: Long, b: Long, a: Long) = listOf(r, g, b, a)

        private fun styleFields(
            strokeColor: List<Long>,
            strokeWidth: Double = 2.0,
            fillEnabled: Boolean = false,
            fillColor: List<Long> = listOf(strokeColor[0], strokeColor[1], strokeColor[2], 51L),
            textColor: List<Long> = strokeColor,
            valign: String = "middle",
            priceLabels: Boolean = false,
            border: Fields? = null
        ): Fields = linkedMapOf<String, Any?>(
            "stroke" to linkedMapOf("color" to strokeColor, "width" to strokeWidth, "dash" to "solid"),
            "fill" to linkedMapOf("enabled" to fillEnabled, "color" to fillColor),
            "text" to linkedMapOf(
                "color" to textColor, "size" to 14.0, "bold" to false, "italic" to false,
                "align" to "center", "valign" to valign
            ),
            "extend_left" to false,
            "extend_right" to false,
            "middle_line" to linkedMapOf(
                "enabled" to false,
                "color" to strokeColor,
                "width" to 1.0,
                "dash" to "dashed"
            ),
            "head_start" to "plain",
            "head_end" to "plain",
            "middle_point" to false,
            "price_labels" to priceLabels,
            "stats" to linkedMapOf(
                "price_range" to false, "percent" to false, "bars" to false, "time" to false,
                "distance" to false, "angle" to false, "position" to "center", "always_show" to false
            )
        ).apply {
            if (border != null) put("border", border)
        }

        /** Create a canonical synced drawing matching Rust's SyncedDrawing projection byte-for-byte. */
        fun create(
            tool: PhoneDrawingTool,
            market: String,
            layoutId: String?,
            z: Long,
            anchors: List<DrawingAnchor>,
            text: String = "",
            id: Long = newId()
        ): WorkspaceDrawing {
            require(anchors.size == tool.points)
            if (layoutId != null) require(valid(layoutId))
            val blue = rgba(41L, 98L, 255L, 255L)
            val trendBlue = rgba(10L, 132L, 255L, 255L)
            val purple = rgba(156L, 39L, 176L, 255L)
            val white = rgba(255L, 255L, 255L, 255L)
            val noteFill = rgba(34L, 43L, 58L, 235L)
            val noteBorder = rgba(96L, 114L, 140L, 255L)
            val geometry: Fields
            val style: Fields
            when (tool) {
                PhoneDrawingTool.HORIZONTAL_LINE -> {
                    geometry = mapOf("horizontal_line" to mapOf("at" to anchors[0].toFields()))
                    style = styleFields(strokeColor = blue, valign = "bottom", priceLabels = true)
                }
                PhoneDrawingTool.TREND_LINE -> {
                    geometry = mapOf("trend_line" to mapOf("a" to anchors[0].toFields(), "b" to anchors[1].toFields()))
                    style = styleFields(
                        strokeColor = trendBlue, strokeWidth = 1.5,
                        fillColor = rgba(41L, 98L, 255L, 51L), valign = "bottom"
                    ).let {
                        val copy = it.toMutableMap()
                        copy["middle_line"] = linkedMapOf(
                            "enabled" to false, "color" to blue, "width" to 1.0, "dash" to "dashed"
                        )
                        copy
                    }
                }
                PhoneDrawingTool.RECTANGLE -> {
                    geometry = mapOf("rectangle" to mapOf("a" to anchors[0].toFields(), "b" to anchors[1].toFields()))
                    style = styleFields(strokeColor = purple, fillEnabled = true, fillColor = rgba(156L, 39L, 176L, 51L))
                }
                PhoneDrawingTool.NOTE -> {
                    geometry = mapOf("leader" to mapOf("kind" to "note", "at" to anchors[0].toFields(), "label" to anchors[1].toFields()))
                    style = styleFields(
                        strokeColor = noteFill, fillEnabled = true, fillColor = noteFill, textColor = white,
                        border = linkedMapOf("enabled" to true, "color" to noteBorder, "width" to 1.0, "dash" to "solid")
                    )
                }
                PhoneDrawingTool.TEXT -> {
                    geometry = mapOf("annotation" to mapOf("kind" to "text", "at" to anchors[0].toFields()))
                    style = styleFields(strokeColor = blue, textColor = white)
                }
                PhoneDrawingTool.PRICE_LABEL -> {
                    geometry = mapOf("annotation" to mapOf("kind" to "price_label", "at" to anchors[0].toFields()))
                    style = styleFields(strokeColor = blue, fillEnabled = true, fillColor = blue, textColor = white)
                }
            }
            val limit = if (tool == PhoneDrawingTool.NOTE || tool == PhoneDrawingTool.TEXT) 2_000 else 500
            require(text.codePointCount(0, text.length) <= limit)
            val shape = linkedMapOf<String, Any?>(
                "id" to id,
                "geometry" to geometry,
                "style" to style,
                "text" to text,
                "locked" to false,
                "hidden" to false,
                "visibility" to mapOf("mask" to 255L),
                "since" to 2L
            )
            val scope: Any = if (layoutId == null) "global" else {
                mapOf("layout" to (layoutId.toLongOrNull() ?: BigInteger(layoutId)))
            }
            val doc = linkedMapOf<String, Any?>(
                "id" to id,
                "scope" to scope,
                "market" to market,
                "z" to z,
                "drawing" to mapOf("Shape" to shape)
            )
            return read("syncdrawing.$id", doc)
        }

        fun read(name: String, document: Fields): WorkspaceDrawing {
            val parts = name.split('.')
            require(parts.drop(1).all(::valid))
            val variant = ExactJson.obj(document["drawing"])
            val kind = variant.keys.single()
            if (kind != "Shape" && kind != "Brush") throw WorkspaceFailure("newer")
            val shape = ExactJson.obj(variant[kind])
            val since = shape["since"] as Long
            if (since !in 1L..5L) throw WorkspaceFailure("newer")
            val number = shape["id"] as Number
            require(number.toString() == parts.last())
            val layout: String?
            val chart: String?
            val market: String
            val z: Long
            when (parts[0]) {
                "syncdrawing" -> {
                    require(parts.size == 2 && number is Long && number == document["id"]
                        && number in (1L shl 32) until (1L shl 53))
                    val scope = document["scope"]
                    layout = if (scope == "global") null else {
                        val owner = ExactJson.obj(scope)
                        require(owner.keys == setOf("layout"))
                        (owner["layout"] as Number).toString().also { require(valid(it)) }
                    }
                    chart = null
                    market = document["market"] as String
                    z = document["z"] as Long
                }
                "layoutdrawing" -> {
                    require(parts.size == 4)
                    layout = parts[1]
                    chart = parts[2]
                    market = shape["market"] as String
                    z = ((shape["filing"] as? Map<*, *>)?.get("z") as? Number)?.toLong() ?: 0L
                }
                else -> throw WorkspaceFailure("newer")
            }
            require(market.indexOf(':') in 1 until market.lastIndex && market.none(Char::isISOControl))
            return WorkspaceDrawing(name, market, layout, chart, z, document)
        }
    }
}
