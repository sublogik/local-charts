package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.ChartOptions
import java.security.SecureRandom

internal sealed class TemplateChange {
    data class Create(val template: WorkspaceTemplate) : TemplateChange()
    data class Replace(val seen: WorkspaceTemplate, val next: WorkspaceTemplate?) : TemplateChange()
}

/** A complete appearance preset, independent of any open chart. Retain exact
 * desktop ids and style values when editing a name or applying the preset. */
internal data class WorkspaceTemplate(
    val name: String,
    val fields: Fields,
    val tag: Fields?,
    val draft: String?
) {
    val kind get() = name.substringBefore('.')
    val idString get() = name.substringAfter('.')
    val title get() = fields["name"] as String
    val isChart get() = kind == "chart_template"
    val isDrawing get() = kind == "drawing_template"
    val isAppTheme get() = kind == "app_theme"
    val isEditorTheme get() = kind == "editor_theme"
    val toolName: String? get() = fields["tool"] as? String
    val phoneTool: PhoneDrawingTool? get() = toolName?.let(PhoneDrawingTool::fromDesktopName)
    val themeBase: String? get() = fields["base"] as? String

    fun renamed(text: String, now: Long = System.currentTimeMillis()): WorkspaceTemplate {
        val label = cleanName(text)
        if (title == label) return this
        val modified = if (kind.endsWith("_theme")) "updatedAt" else "updated_at"
        return copy(fields = fields + mapOf("name" to label, modified to now))
    }

    /** Extract phone-supported display fields from a chart_template without
     * altering indicators, scale mode, or inversion. */
    fun applyToChartOptions(current: ChartOptions): ChartOptions {
        require(isChart)
        val appearance = ExactJson.obj(fields["appearance"])
        val style = appearance["style"] as? Map<*, *>
        val chartType = style?.get("chart_type") as? String ?: "candles"
        val candles = chartType !in LINE_CHART_TYPES
        val canvas = appearance["canvas"] as? Map<*, *>
        val vGrid = (canvas?.get("vertical_grid") as? Map<*, *>)?.get("visible") as? Boolean ?: true
        val hGrid = (canvas?.get("horizontal_grid") as? Map<*, *>)?.get("visible") as? Boolean ?: true
        val countdown = canvas?.get("bar_countdown") as? Boolean ?: true
        val scalePriceOnly = canvas?.get("scale_chart_only") as? Boolean ?: false
        val eventsMap = canvas?.get("events") as? Map<*, *>
        val events = if (eventsMap == null) true else {
            (eventsMap["dividends"] as? Boolean ?: true) ||
                (eventsMap["splits"] as? Boolean ?: true) ||
                (eventsMap["earnings"] as? Boolean ?: true)
        }
        return current.copy(
            candles = candles,
            grid = vGrid || hGrid,
            countdown = countdown,
            scalePriceOnly = scalePriceOnly,
            events = events
        )
    }

    /** Update only phone-supported fields in a chart_template, preserving every
     * desktop-only color, canvas, watermark, margin, and description field. */
    fun updatedChartOptions(options: ChartOptions, now: Long = System.currentTimeMillis()): WorkspaceTemplate {
        require(isChart)
        val nextAppearance = patchChartAppearance(ExactJson.obj(fields["appearance"]), options)
        return copy(fields = fields + mapOf("appearance" to nextAppearance, "updated_at" to now))
    }

    /** Apply a drawing_template's style (and optional text) to a matching drawing
     * while preserving coordinates, scope, visibility, and lock state. */
    fun applyToDrawing(drawing: WorkspaceDrawing): WorkspaceDrawing {
        require(isDrawing && drawing.desktopToolName == toolName)
        val style = ExactJson.obj(fields["style"])
        val text = fields["text"] as? String
        return drawing.withStyleAndText(style, text)
    }

    companion object {
        val kinds = setOf("chart_template", "drawing_template", "app_theme", "editor_theme")
        private val LINE_CHART_TYPES = setOf(
            "line", "line_with_markers", "step_line", "area", "hlc_area", "baseline"
        )
        private val random = SecureRandom()

        fun newId(): Long {
            val base = 1L shl 32
            val span = (1L shl 53) - base
            return base + ((random.nextLong() and Long.MAX_VALUE) % span)
        }

        fun cleanName(text: String): String {
            val label = text.trim()
            require(label.isNotEmpty() && label.codePointCount(0, label.length) <= 48 && label.none(Char::isISOControl))
            return label
        }

        fun createChartTemplate(
            title: String,
            options: ChartOptions,
            base: WorkspaceTemplate? = null,
            id: Long = newId(),
            now: Long = System.currentTimeMillis()
        ): WorkspaceTemplate {
            val label = cleanName(title)
            val baseAppearance = base?.takeIf { it.isChart }?.let { ExactJson.obj(it.fields["appearance"]) }
                ?: defaultChartAppearance()
            val appearance = patchChartAppearance(baseAppearance, options)
            val doc = linkedMapOf<String, Any?>(
                "id" to id,
                "name" to label,
                "description" to null,
                "appearance" to appearance,
                "created_at" to now,
                "updated_at" to now
            )
            return read("chart_template.$id", doc, null, null)
        }

        fun createDrawingTemplate(
            title: String,
            drawing: WorkspaceDrawing,
            id: Long = newId(),
            now: Long = System.currentTimeMillis()
        ): WorkspaceTemplate {
            val label = cleanName(title)
            val tool = requireNotNull(drawing.desktopToolName) { "Unsupported drawing tool" }
            require(!drawing.isBrush)
            val style = ExactJson.obj(drawing.shape["style"])
            val doc = linkedMapOf<String, Any?>(
                "id" to id,
                "name" to label,
                "tool" to tool,
                "style" to style
            )
            if (drawing.supportsText && drawing.text.isNotEmpty()) {
                doc["text"] = drawing.text
            }
            doc["created_at"] = now
            doc["updated_at"] = now
            return read("drawing_template.$id", doc, null, null)
        }

        private fun patchChartAppearance(base: Fields, options: ChartOptions): Fields {
            val appearance = base.toMutableMap()
            val style = ExactJson.obj(appearance["style"]).toMutableMap()
            val existingType = style["chart_type"] as? String ?: "candles"
            val wasLine = existingType in LINE_CHART_TYPES
            if (options.candles && wasLine) {
                style["chart_type"] = "candles"
            } else if (!options.candles && !wasLine) {
                style["chart_type"] = "line"
            }
            appearance["style"] = style

            val canvas = ExactJson.obj(appearance["canvas"]).toMutableMap()
            val vGrid = ExactJson.obj(canvas["vertical_grid"]).toMutableMap()
            vGrid["visible"] = options.grid
            canvas["vertical_grid"] = vGrid
            val hGrid = ExactJson.obj(canvas["horizontal_grid"]).toMutableMap()
            hGrid["visible"] = options.grid
            canvas["horizontal_grid"] = hGrid

            // Match desktop #[serde(skip_serializing_if = "is_on")] for bar_countdown
            if (options.countdown) canvas.remove("bar_countdown") else canvas["bar_countdown"] = false
            // Match desktop #[serde(skip_serializing_if = "is_off")] for scale_chart_only
            if (options.scalePriceOnly) canvas["scale_chart_only"] = true else canvas.remove("scale_chart_only")

            // Match desktop #[serde(skip_serializing_if = "is_default_events")] for events
            val baseEvents = (canvas["events"] as? Map<*, *>)?.let { ExactJson.obj(it) } ?: defaultEvents()
            val nextEvents = baseEvents.toMutableMap()
            nextEvents["dividends"] = options.events
            nextEvents["splits"] = options.events
            nextEvents["earnings"] = options.events
            if (nextEvents == defaultEvents()) {
                canvas.remove("events")
            } else {
                canvas["events"] = nextEvents
            }
            appearance["canvas"] = canvas
            return appearance
        }

        private fun defaultLine(dash: String = "solid", visible: Boolean = true): Fields = linkedMapOf(
            "visible" to visible, "color" to null, "dash" to dash, "width" to 1L
        )

        private fun defaultEvents(): Fields = linkedMapOf(
            "dividends" to true,
            "splits" to true,
            "earnings" to true,
            "economic" to true,
            "economic_on_stocks" to false,
            "economic_only_future" to true,
            "economic_breaks" to defaultLine("dashed", visible = false)
        )

        private fun defaultCandleSettings(): Fields = linkedMapOf(
            "body" to true, "border" to true, "wick" to true,
            "up_body" to null, "down_body" to null,
            "up_border" to null, "down_border" to null,
            "up_wick" to null, "down_wick" to null,
            "color_by_previous_close" to false
        )

        private fun defaultBarSettings(): Fields = linkedMapOf(
            "thin" to false, "ticks" to true,
            "up" to null, "down" to null,
            "color_by_previous_close" to false, "labels" to false
        )

        private fun defaultLineSettings(): Fields = linkedMapOf(
            "source" to "close", "color" to null,
            "width" to 2L, "dash" to "solid", "marker_size" to 3L
        )

        private fun defaultSizeRule(method: String = "atr", percent: Double = 1.0): Fields = linkedMapOf(
            "method" to method, "amount" to 1.0, "atr_length" to 14L, "percent" to percent
        )

        /** Matches Rust `serde_json::to_value(ChartAppearance::default())` exactly. */
        fun defaultChartAppearance(): Fields = linkedMapOf(
            "axis_decimals" to null,
            "axis_small_prices" to "zero_count",
            "style" to linkedMapOf(
                "chart_type" to "candles",
                "candles" to defaultCandleSettings(),
                "hollow" to defaultCandleSettings(),
                "bars" to defaultBarSettings(),
                "high_low" to defaultBarSettings(),
                "volume_candles" to defaultCandleSettings(),
                "heikin_ashi" to defaultCandleSettings(),
                "line" to defaultLineSettings(),
                "line_markers" to defaultLineSettings(),
                "step_line" to defaultLineSettings(),
                "area" to linkedMapOf(
                    "source" to "close", "line" to null, "width" to 2L, "top" to null, "bottom" to null
                ),
                "hlc_area" to linkedMapOf(
                    "high_line" to null, "low_line" to null, "close_line" to null,
                    "high_fill" to null, "low_fill" to null, "width" to 2L
                ),
                "baseline" to linkedMapOf(
                    "source" to "close", "level_percent" to 50.0,
                    "top_line" to null, "bottom_line" to null,
                    "top_fill" to null, "bottom_fill" to null, "width" to 2L
                ),
                "columns" to linkedMapOf(
                    "source" to "close", "up" to null, "down" to null, "color_by_previous_close" to true
                ),
                "renko" to linkedMapOf(
                    "size" to defaultSizeRule(), "source" to "close", "wicks" to false,
                    "candle" to defaultCandleSettings()
                ),
                "kagi" to linkedMapOf(
                    "size" to defaultSizeRule(), "source" to "close", "up" to null, "down" to null, "width" to 3L
                ),
                "line_break" to linkedMapOf(
                    "lines" to 3L, "candle" to defaultCandleSettings()
                ),
                "point_figure" to linkedMapOf(
                    "size" to defaultSizeRule(), "reversal" to 3L, "source" to "close",
                    "up" to null, "down" to null, "outlines" to false
                ),
                "range" to linkedMapOf(
                    "size" to defaultSizeRule("percent", 0.5), "look" to "candles",
                    "candle" to defaultCandleSettings(), "bars" to defaultBarSettings()
                )
            ),
            "canvas" to linkedMapOf(
                "background" to linkedMapOf("mode" to "solid", "solid" to null, "top" to null, "bottom" to null),
                "vertical_grid" to defaultLine("solid"),
                "horizontal_grid" to defaultLine("solid"),
                "pane_separator" to defaultLine("solid"),
                "crosshair" to defaultLine("dashed"),
                "watermark" to linkedMapOf("mode" to "hidden", "color" to null),
                "scales" to linkedMapOf("text_color" to null, "text_size" to "pt12", "line_color" to null),
                "buttons" to linkedMapOf("navigation" to "on_hover", "pane" to "on_hover"),
                "margins" to linkedMapOf("top" to 10L, "bottom" to 8L, "right" to 10L),
                "ohlc_readout" to true
            )
        )

        fun read(name: String, raw: Fields, tag: Fields?, draft: String?): WorkspaceTemplate {
            val id = (raw["id"] as Number).toString()
            val kind = name.substringBefore('.')
            require(name == "$kind.$id" && id.toULongOrNull() != null && (raw["name"] as String).isNotBlank())
            when (kind) {
                "chart_template" -> ExactJson.obj(raw["appearance"])
                "drawing_template" -> {
                    require(raw["tool"] is String)
                    ExactJson.obj(raw["style"])
                }
                "app_theme", "editor_theme" -> {
                    if (raw["version"] != 1L) throw WorkspaceFailure("newer")
                    require(raw["base"] is String)
                    ExactJson.obj(raw["overrides"])
                }
                else -> throw WorkspaceFailure("newer")
            }
            return WorkspaceTemplate(name, raw, tag, draft)
        }
    }
}

internal class WorkspaceTemplates(private val db: WorkspaceDb) {
    fun snapshot(): List<WorkspaceTemplate> {
        val rows = mutableListOf<WorkspaceTemplate>()
        val changed = db.keys("template:").toHashSet()
        db.templates { name, bytes, tag ->
            if ("template:$name" !in changed) rows += WorkspaceTemplate.read(name, ExactJson.read(bytes), tag, null)
        }
        for (key in changed) {
            val draft = requireNotNull(db.get(key))
            val doc = draft["record"] ?: continue
            rows += WorkspaceTemplate.read(key.removePrefix("template:"), ExactJson.obj(doc),
                draft["expected"]?.let(WorkspaceWire::tag), draft["id"] as String)
        }
        return rows.sortedWith(compareBy({ it.kind }, { it.title }, { it.name }))
    }

    private fun ensureWritable() {
        val page = db.get("page")
        if (db.get("accepted") == null || page?.get("review") != false) throw WorkspaceFailure("review")
        if ("templates" !in (page["sharing"] as? List<*>).orEmpty()) throw WorkspaceFailure("paused")
    }

    fun apply(change: TemplateChange) {
        ensureWritable()
        when (change) {
            is TemplateChange.Create -> add(change.template.name, change.template.fields)
            is TemplateChange.Replace -> replace(change.seen, change.next)
        }
    }

    fun add(name: String, document: Fields) {
        val item = WorkspaceTemplate.read(name, document, null, null)
        if (db.record(name) != null || db.get("template:$name") != null) throw WorkspaceFailure("conflict")
        WorkspaceBatch.stage(db, name, null, item.fields)
    }

    fun replace(seen: WorkspaceTemplate, changed: WorkspaceTemplate?) {
        if (changed != null) {
            require(changed.name == seen.name)
            WorkspaceTemplate.read(changed.name, changed.fields, seen.tag, seen.draft)
        }
        WorkspaceBatch.replace(db, seen.name, seen.tag, seen.draft, seen.fields, changed?.fields)
    }
}
