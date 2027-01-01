package com.sublogik.localcharts.ui

import com.sublogik.localcharts.drawing.*
import com.sublogik.localcharts.sync.DrawingAnchor
import com.sublogik.localcharts.sync.DrawingChange
import com.sublogik.localcharts.sync.ExactJson
import com.sublogik.localcharts.sync.Fields
import com.sublogik.localcharts.sync.WorkspaceArtwork
import com.sublogik.localcharts.sync.WorkspaceDrawing
import java.math.BigInteger

/**
 * Bridges [DrawingEngine]'s 86-tool [ChartDrawing] model with Direct Device Sync's
 * [WorkspaceArtwork.Item] / [WorkspaceDrawing] records while preserving exact canonical
 * desktop Rust `SyncedDrawing` serialization (`record == project(record)`).
 */
internal object SyncedDrawingBridge {

    data class Partition(
        val drawings: List<ChartDrawing>,
        val itemsById: Map<Long, WorkspaceArtwork.Item>,
        val decodedById: Map<Long, ChartDrawing>,
        val fallbackItems: List<WorkspaceArtwork.Item>
    )

    /**
     * Splits synced artwork into drawings editable by [DrawingEngine] (`syncdrawing.<id>`)
     * and any legacy/unknown items (such as `layoutdrawing` rows with desktop ids `< 2^32`)
     * rendered via [ChartDrawingRenderer].
     */
    fun partition(items: List<WorkspaceArtwork.Item>): Partition {
        val drawings = mutableListOf<ChartDrawing>()
        val itemsById = linkedMapOf<Long, WorkspaceArtwork.Item>()
        val decodedById = linkedMapOf<Long, ChartDrawing>()
        val fallback = mutableListOf<WorkspaceArtwork.Item>()
        for (item in items) {
            val decoded = toChartDrawing(item)
            if (decoded != null && item.drawing.name == decoded.syncName) {
                drawings += decoded
                itemsById[decoded.id] = item
                decodedById[decoded.id] = decoded
            } else {
                fallback += item
            }
        }
        return Partition(drawings, itemsById, decodedById, fallback)
    }

    /** Decodes a synced `syncdrawing.<id>` item into a [ChartDrawing], or null if legacy/unreadable. */
    fun toChartDrawing(item: WorkspaceArtwork.Item): ChartDrawing? {
        if (!item.drawing.name.startsWith("syncdrawing.")) return null
        return runCatching { DrawingCodec.fromWorkspaceDocument(item.drawing.document) }.getOrNull()
    }

    /**
     * Computes minimal [DrawingChange] operations to sync [next] back to [WorkspaceArtwork],
     * preserving existing canonical Rust documents for edits and creating canonical Rust
     * `SyncedDrawing` documents for newly placed drawings.
     */
    fun diffChanges(
        previousItems: Map<Long, WorkspaceArtwork.Item>,
        previousDecoded: Map<Long, ChartDrawing>,
        next: List<ChartDrawing>,
        defaultLayoutScope: String?
    ): List<DrawingChange> {
        val changes = mutableListOf<DrawingChange>()
        val nextById = next.filter { !it.tool.isTemporary }.associateBy { it.id }

        // 1. Deleted drawings
        for ((id, seen) in previousItems) {
            if (id !in nextById) {
                changes += DrawingChange.Replace(seen, null)
            }
        }

        // 2. Added or modified drawings
        for (drawing in next) {
            if (drawing.tool.isTemporary) continue
            val seen = previousItems[drawing.id]
            if (seen == null) {
                val scoped = if (drawing.scopeLayout == null && defaultLayoutScope != null) {
                    drawing.copy(scopeLayout = defaultLayoutScope)
                } else {
                    drawing
                }
                val ws = toWorkspaceDrawing(scoped, existing = null)
                changes += DrawingChange.Add(ws)
            } else {
                val prev = previousDecoded[drawing.id]
                if (prev == null || !semanticallyEqual(prev, drawing)) {
                    val ws = toWorkspaceDrawing(drawing, existing = seen)
                    changes += DrawingChange.Replace(seen, ws)
                }
            }
        }
        return changes
    }

    internal fun semanticallyEqual(stored: ChartDrawing, local: ChartDrawing): Boolean =
        stored.id == local.id &&
            stored.market == local.market &&
            stored.tool == local.tool &&
            stored.anchors == local.anchors &&
            stored.text == local.text &&
            stored.z == local.z &&
            stored.locked == local.locked &&
            stored.hidden == local.hidden &&
            stored.closed == local.closed &&
            stored.smooth == local.smooth &&
            (stored.visibility.mask ?: 255) == (local.visibility.mask ?: 255) &&
            stored.table == local.table &&
            stored.image == local.image &&
            stored.post == local.post &&
            stored.barsCopy == local.barsCopy &&
            stored.ghostSeed == local.ghostSeed &&
            (local.scopeLayout == null || stored.scopeLayout == local.scopeLayout) &&
            stored.style.copy(rawExtras = emptyMap()) == local.style.copy(rawExtras = emptyMap())

    /**
     * Builds a canonical Rust-compatible [WorkspaceDrawing] from a [ChartDrawing].
     * When [existing] is provided, mutates only canonical Rust fields inside [existing.drawing.document]
     * so desktop-only fields (`stats`, `fib`, `position`, `border`, `filing`, `since`, etc.) survive
     * untouched and pass Rust's strict `record == project(record)` check.
     */
    fun toWorkspaceDrawing(
        drawing: ChartDrawing,
        existing: WorkspaceArtwork.Item?
    ): WorkspaceDrawing {
        require(!drawing.tool.isTemporary) { "Temporary ruler cannot be synced" }
        if (existing != null) {
            return patchExisting(existing.drawing, drawing)
        }
        return createCanonical(drawing)
    }

    private fun patchExisting(base: WorkspaceDrawing, next: ChartDrawing): WorkspaceDrawing {
        val prev = runCatching { DrawingCodec.fromWorkspaceDocument(base.document) }.getOrNull()
        val sameVariant = (base.isBrush && next.tool == DrawingTool.BRUSH) ||
            (!base.isBrush && next.tool != DrawingTool.BRUSH)

        val doc = base.document.toMutableMap()
        doc["z"] = next.z

        val variantKey = if (next.tool == DrawingTool.BRUSH) "Brush" else "Shape"
        val currentVariant = ExactJson.obj(doc["drawing"])
        val currentShape = if (sameVariant) {
            ExactJson.obj(currentVariant[variantKey]).toMutableMap()
        } else {
            return createCanonical(next.copy(scopeLayout = base.layout))
        }

        currentShape["locked"] = next.locked
        currentShape["hidden"] = next.hidden

        val filing = currentShape["filing"] as? Map<*, *>
        if (next.tool == DrawingTool.BRUSH) {
            currentShape["points"] = next.anchors.map { DrawingAnchor(it.timeMs, it.price).toFields() }
            currentShape["width"] = next.style.strokeWidth.toDouble()
            if (next.smooth) currentShape["smooth"] = true else currentShape.remove("smooth")
            val existingStyle = (currentShape["style"] as? Map<*, *>)?.let(ExactJson::obj)
            currentShape["style"] = patchCanonicalStyle(existingStyle, next.style)
            currentShape["since"] = canonicalSince(next, filing)
        } else {
            val prevText = prev?.text
            if (base.supportsText && next.text != prevText) {
                currentShape["text"] = next.text
            }
            val existingStyle = (currentShape["style"] as? Map<*, *>)?.let(ExactJson::obj)
            if (prev == null || prev.style != next.style) {
                currentShape["style"] = patchCanonicalStyle(existingStyle, next.style)
            }
            val geometryChanged = prev == null || prev.tool != next.tool || prev.anchors != next.anchors ||
                prev.table != next.table || prev.image != next.image ||
                prev.post != next.post || prev.barsCopy != next.barsCopy ||
                prev.closed != next.closed || prev.smooth != next.smooth ||
                prev.ghostSeed != next.ghostSeed
            if (geometryChanged) {
                currentShape["geometry"] = canonicalGeometryMap(next)
            }
            currentShape["since"] = canonicalSince(next, filing)
        }

        doc["drawing"] = mapOf(variantKey to currentShape)
        return WorkspaceDrawing.read(base.name, doc)
    }

    private fun createCanonical(drawing: ChartDrawing): WorkspaceDrawing {
        val scope: Any = drawing.scopeLayout?.let { layout ->
            mapOf("layout" to (layout.toLongOrNull() ?: BigInteger(layout)))
        } ?: "global"
        val mask = (drawing.visibility.mask ?: 255).toLong()
        val style = patchCanonicalStyle(null, drawing.style)
        val filing = drawing.rawExtras["filing"] as? Map<*, *>

        val variant: Map<String, Any?> = if (drawing.tool == DrawingTool.BRUSH) {
            val body = linkedMapOf<String, Any?>(
                "id" to drawing.id,
                "points" to drawing.anchors.map { DrawingAnchor(it.timeMs, it.price).toFields() },
                "width" to drawing.style.strokeWidth.toDouble(),
                "locked" to drawing.locked,
                "style" to style,
                "hidden" to drawing.hidden,
                "visibility" to mapOf("mask" to mask),
                "since" to canonicalSince(drawing, filing)
            )
            if (drawing.smooth) body["smooth"] = true
            mapOf("Brush" to body)
        } else {
            val body = linkedMapOf<String, Any?>(
                "id" to drawing.id,
                "geometry" to canonicalGeometryMap(drawing),
                "style" to style,
                "text" to drawing.text,
                "locked" to drawing.locked,
                "hidden" to drawing.hidden,
                "visibility" to mapOf("mask" to mask),
                "since" to canonicalSince(drawing, filing)
            )
            mapOf("Shape" to body)
        }

        val doc = linkedMapOf<String, Any?>(
            "id" to drawing.id,
            "scope" to scope,
            "market" to drawing.market,
            "z" to drawing.z,
            "drawing" to variant
        )
        return WorkspaceDrawing.read(drawing.syncName, doc)
    }

    /** Matches Rust `market::versioned` (`src/model/drawings/market.rs:155-169`) and `LinkCard::body()`. */
    internal fun canonicalSince(drawing: ChartDrawing, filing: Map<*, *>?): Long {
        val longPost = drawing.post?.let { p ->
            val body = p.localText ?: p.excerpt
            p.collapsed || p.localText != null || body.codePointCount(0, body.length) > 800
        } == true
        val spreadsheet = drawing.table?.spreadsheet == true
        val hasPane = filing?.get("pane") is Number
        val isFiled = filing != null && (
            (filing["name"] as? String)?.isNotEmpty() == true ||
                filing["group"] != null ||
                (filing["z"] as? Number)?.toLong()?.let { it != 0L } == true
            )
        return when {
            longPost || spreadsheet -> 5L
            hasPane -> 4L
            isFiled -> 3L
            else -> 2L
        }
    }

    private fun rgbaLong(argb: Int): List<Long> = listOf(
        ((argb ushr 16) and 0xFF).toLong(),
        ((argb ushr 8) and 0xFF).toLong(),
        (argb and 0xFF).toLong(),
        ((argb ushr 24) and 0xFF).toLong()
    )

    private fun patchCanonicalStyle(existing: Fields?, s: DrawingStyle): Fields {
        val strokeColor = rgbaLong(s.strokeColor)
        val fillColor = rgbaLong(s.fillColor)
        val textColor = rgbaLong(s.textColor)

        val out = existing?.toMutableMap() ?: linkedMapOf<String, Any?>(
            "stroke" to linkedMapOf<String, Any?>(),
            "fill" to linkedMapOf<String, Any?>(),
            "text" to linkedMapOf<String, Any?>(
                "align" to "center",
                "valign" to "middle"
            ),
            "extend_left" to false,
            "extend_right" to false,
            "middle_line" to linkedMapOf<String, Any?>(
                "enabled" to false,
                "color" to strokeColor,
                "width" to 1.0,
                "dash" to "dashed"
            ),
            "head_start" to "plain",
            "head_end" to "plain",
            "middle_point" to false,
            "price_labels" to false,
            "stats" to linkedMapOf<String, Any?>(
                "price_range" to false, "percent" to false, "bars" to false, "time" to false,
                "distance" to false, "angle" to false, "position" to "center", "always_show" to false
            )
        )

        val strokeMap: MutableMap<String, Any?> =
            (out["stroke"] as? Map<*, *>)?.let { ExactJson.obj(it).toMutableMap() } ?: linkedMapOf()
        strokeMap["color"] = strokeColor
        strokeMap["width"] = s.strokeWidth.toDouble()
        strokeMap["dash"] = s.dash.wire

        val fillMap: MutableMap<String, Any?> =
            (out["fill"] as? Map<*, *>)?.let { ExactJson.obj(it).toMutableMap() } ?: linkedMapOf()
        fillMap["enabled"] = s.fillEnabled
        fillMap["color"] = fillColor

        val textMap: MutableMap<String, Any?> =
            (out["text"] as? Map<*, *>)?.let { ExactJson.obj(it).toMutableMap() } ?: linkedMapOf(
                "align" to "center",
                "valign" to "middle"
            )
        textMap["color"] = textColor
        textMap["size"] = s.textSize.toDouble()
        textMap["bold"] = s.textBold
        textMap["italic"] = s.textItalic

        val middleMap: MutableMap<String, Any?> =
            (out["middle_line"] as? Map<*, *>)?.let { ExactJson.obj(it).toMutableMap() } ?: linkedMapOf(
                "color" to strokeColor,
                "width" to 1.0,
                "dash" to "dashed"
            )
        middleMap["enabled"] = s.middleLine

        out["stroke"] = strokeMap
        out["fill"] = fillMap
        out["text"] = textMap
        out["extend_left"] = s.extendLeft
        out["extend_right"] = s.extendRight
        out["middle_line"] = middleMap
        out["head_start"] = s.headStart.wire
        out["head_end"] = s.headEnd.wire
        return out
    }

    @Suppress("UNCHECKED_CAST")
    private fun canonicalGeometryMap(drawing: ChartDrawing): Map<String, Any?> {
        val doc = DrawingCodec.toWorkspaceDocument(drawing)
        val shape = (doc["drawing"] as Map<String, Any?>)["Shape"] as Map<String, Any?>
        val geo = shape["geometry"] as Map<String, Any?>
        // Match Rust skip_serializing_if on Highlighter.smooth == false
        val hl = geo["highlighter"] as? Map<String, Any?>
        if (hl != null && hl["smooth"] == false) {
            return mapOf("highlighter" to hl.filterKeys { it != "smooth" })
        }
        return geo
    }
}

/**
 * Serializes asynchronous Direct Device Sync drawing edits for [DrawingEngine] so that:
 * 1. Rapid edits (e.g. Add -> Edit or Add -> Undo before async reload returns) queue cleanly
 *    and apply against the fresh [WorkspaceArtwork.Item] tag/draft instead of dropping or racing.
 * 2. Restoring a deleted drawing via Undo/Redo allocates a fresh [ChartDrawing] ID instead of
 *    re-creating a tombstoned `syncdrawing.<id>` (which the PC hub rejects with `Fault::Forbidden`).
 */
internal class SyncedDrawingCoordinator(
    private val engine: DrawingEngine,
    private val defaultLayoutScope: () -> String?,
    private val commit: (DrawingChange, onSettled: (Boolean) -> Unit) -> Unit
) {
    var itemsById: Map<Long, WorkspaceArtwork.Item> = emptyMap()
        private set
    private var decodedById: Map<Long, ChartDrawing> = emptyMap()
    private val retiredIds = HashSet<Long>()
    private var desired: List<ChartDrawing>? = null
    private var inFlight = false
    private var inFlightSettled = false
    var awaitingInitialLoad = false
        private set
    private var preLoadDrawings: List<ChartDrawing> = emptyList()
    var activeMarket: String = ""
        private set

    fun reset(market: String = "", awaitingInitialLoad: Boolean = false) {
        activeMarket = market
        itemsById = emptyMap()
        decodedById = emptyMap()
        desired = null
        inFlight = false
        inFlightSettled = false
        this.awaitingInitialLoad = awaitingInitialLoad && market.isNotEmpty()
        preLoadDrawings = emptyList()
    }

    /** Called when fresh artwork arrives from [WorkspaceArtwork]. Returns legacy fallback items. */
    fun onArtworkLoaded(market: String, items: List<WorkspaceArtwork.Item>): List<WorkspaceArtwork.Item> {
        val marketChanged = activeMarket.isNotEmpty() && market != activeMarket
        activeMarket = market
        val part = SyncedDrawingBridge.partition(items)

        // Ignore a stale read that arrived while our own edit is still in flight on the worker.
        if (!marketChanged && inFlight && !inFlightSettled) {
            return part.fallbackItems
        }

        // Any previously-synced ID that is no longer present is retired (tombstoned/deleted).
        for (oldId in itemsById.keys) {
            if (oldId !in part.itemsById) retiredIds += oldId
        }
        itemsById = part.itemsById
        decodedById = part.decodedById

        if (marketChanged) {
            desired = null
            inFlight = false
            inFlightSettled = false
            awaitingInitialLoad = false
            preLoadDrawings = emptyList()
            engine.syncFromExternal(market, part.drawings)
            return part.fallbackItems
        }

        if (awaitingInitialLoad) {
            awaitingInitialLoad = false
            val queued = preLoadDrawings
            preLoadDrawings = emptyList()
            if (queued.isNotEmpty()) {
                val used = HashSet<Long>(retiredIds.size + itemsById.size + queued.size).apply {
                    addAll(retiredIds)
                    addAll(itemsById.keys)
                }
                val mergedAdditions = queued.map { d ->
                    if (d.id in used) {
                        val freshId = ChartDrawing.newId(used)
                        used += freshId
                        engine.remapId(d.id, freshId)
                        d.copy(id = freshId)
                    } else {
                        used += d.id
                        d
                    }
                }
                val merged = part.drawings + mergedAdditions
                desired = merged
                engine.syncFromExternal(market, merged)
                if (!flushNext()) desired = null
                return part.fallbackItems
            }
        }

        val pending = desired
        if (pending != null) {
            if (inFlight) {
                // Current change landed in WorkspaceDb; advance to next queued diff if any.
                inFlight = false
                inFlightSettled = false
            }
            if (flushNext()) {
                return part.fallbackItems
            }
            // All desired changes converged with WorkspaceDb!
            desired = null
        }

        engine.syncFromExternal(market, part.drawings)
        return part.fallbackItems
    }

    /** Called when [DrawingEngine.onPersistNeeded] fires in paired writable mode. */
    fun onLocalMutation(market: String, next: List<ChartDrawing>) {
        if (activeMarket.isEmpty()) {
            activeMarket = market
            awaitingInitialLoad = true
            preLoadDrawings = next.filter { !it.tool.isTemporary }
            return
        }
        if (market != activeMarket) return
        if (awaitingInitialLoad) {
            // Hold drawings placed before the initial async WorkspaceDb load completes so we
            // merge them with existing synced drawings instead of overwriting or losing them.
            preLoadDrawings = next.filter { !it.tool.isTemporary }
            return
        }
        // Never attempt to re-create a previously deleted/tombstoned synced drawing ID.
        val used = HashSet<Long>(retiredIds.size + itemsById.size + next.size).apply {
            addAll(retiredIds)
            addAll(itemsById.keys)
            for (d in next) add(d.id)
        }
        var remapped = false
        for (d in next) {
            if (d.tool.isTemporary) continue
            if (d.id !in itemsById && d.id in retiredIds) {
                val freshId = ChartDrawing.newId(used)
                used += freshId
                if (engine.remapId(d.id, freshId)) remapped = true
            }
        }
        desired = if (remapped) engine.drawings else next
        if (!inFlight) flushNext()
    }

    private fun flushNext(): Boolean {
        val target = desired ?: return false
        val changes = SyncedDrawingBridge.diffChanges(
            previousItems = itemsById,
            previousDecoded = decodedById,
            next = target,
            defaultLayoutScope = defaultLayoutScope()
        )
        if (changes.isEmpty()) {
            desired = null
            return false
        }
        val first = changes.first()
        if (first is DrawingChange.Replace && first.next == null) {
            first.seen.drawing.name.removePrefix("syncdrawing.").toLongOrNull()?.let { retiredIds += it }
        }
        inFlight = true
        inFlightSettled = false
        commit(first) { ok ->
            if (!ok) {
                // Storage/sync rejected the edit: drop queued desire and resync engine to last known DB state.
                inFlight = false
                inFlightSettled = false
                desired = null
                if (activeMarket.isNotEmpty()) {
                    engine.syncFromExternal(activeMarket, decodedById.values.toList())
                }
            } else if (inFlight) {
                inFlightSettled = true
            }
        }
        return true
    }
}

/**
 * Tracks in-flight and completed chart artwork loads so switching `A (loaded) -> B (in-flight) -> A`
 * invalidates `A`'s stale completed key immediately and never leaves `A` stuck awaiting its load.
 */
internal class ArtworkLoadGate<K> {
    var loadedKey: Triple<String, K?, Long>? = null
        private set
    var loadingKey: Triple<String, K?, Long>? = null
        private set

    fun tryBegin(key: Triple<String, K?, Long>): Boolean {
        if (key == loadedKey || key == loadingKey) return false
        val prior = loadedKey
        if (prior != null && (prior.first != key.first || prior.second != key.second)) {
            loadedKey = null
        }
        loadingKey = key
        return true
    }

    fun finish(key: Triple<String, K?, Long>, accepted: Boolean) {
        if (loadingKey == key) loadingKey = null
        if (accepted) loadedKey = key
    }

    fun invalidate() {
        loadedKey = null
    }
}
