package com.sublogik.localcharts.drawing

import com.sublogik.localcharts.model.Candle
import kotlin.math.abs

/** Structured prompt for the multi-point placement bar. */
data class PlacementPrompt(
    val tool: DrawingTool,
    val placedCount: Int,
    val requiredCount: Int?,
    val stepText: String,
    val canUndoPoint: Boolean,
    val canFinish: Boolean,
    val canClose: Boolean
)

/**
 * Pure Kotlin state machine for phone chart drawing editing:
 * - Supports all 86 desktop drawing tools + temporary [DrawingTool.RULER]
 * - Multi-point placement with live preview, Undo point, Finish, Close (Polyline), and Cancel
 * - Repeat drawing mode (`keepDrawing`)
 * - OHLC magnet snapping mode (`magnetMode`)
 * - Tool favorites (ordered star/unstar)
 * - Lock, visibility, duplicate, delete, stacking order (`z`), style/text/table/image/post editing
 * - 50-step Undo / Redo stack (temporary ruler & selection changes never enter undo history)
 */
class DrawingEngine(
    initialMarket: String = "YAHOO:SPY",
    initialMagnet: MagnetMode = MagnetMode.WEAK,
    initialKeepDrawing: Boolean = false,
    initialFavorites: List<DrawingTool> = DrawingTool.DEFAULT_FAVORITES
) {
    var market: String = initialMarket
        private set
    private val items = mutableListOf<ChartDrawing>()
    val drawings: List<ChartDrawing> get() = items.toList()

    var activeTool: DrawingTool? = null
        private set
    var lastUsedTool: DrawingTool = DrawingTool.TREND_LINE
        private set
    private val draft = mutableListOf<Anchor>()
    val draftAnchors: List<Anchor> get() = draft.toList()
    var draftPreview: Anchor? = null
        private set
    var selectedId: Long? = null
        private set
    /** Temporary ruler measurement: NEVER persisted, NEVER synced, NEVER enters undo stack. */
    var ruler: RulerMeasurement? = null
        private set
    var magnetMode: MagnetMode = initialMagnet
    var keepDrawing: Boolean = initialKeepDrawing
    private val favs = initialFavorites.filter { !it.isTemporary }.distinct().toMutableList()
    val favoriteTools: List<DrawingTool> get() = favs.toList()

    private val undoStack = ArrayDeque<List<ChartDrawing>>(MAX_UNDO)
    private val redoStack = ArrayDeque<List<ChartDrawing>>(MAX_UNDO)
    val canUndo: Boolean get() = undoStack.isNotEmpty()
    val canRedo: Boolean get() = redoStack.isNotEmpty()
    val selectedDrawing: ChartDrawing? get() = selectedId?.let { id -> items.firstOrNull { it.id == id } }
    val hasDraft: Boolean get() = draft.isNotEmpty()

    var onChanged: (() -> Unit)? = null
    var onPersistNeeded: ((String, List<ChartDrawing>) -> Unit)? = null

    fun loadMarket(nextMarket: String, loaded: List<ChartDrawing>) {
        market = nextMarket
        items.clear()
        items.addAll(loaded.filter { !it.tool.isTemporary }.sortedWith(compareBy({ it.z }, { it.id })))
        draft.clear()
        draftPreview = null
        selectedId = null
        ruler = null
        undoStack.clear()
        redoStack.clear()
        onChanged?.invoke()
    }

    /**
     * Synchronizes engine state from an external source (such as Direct Device Sync).
     * When [nextMarket] matches the active market and the drawing list matches what the engine
     * already holds (e.g. after our own local edit lands in WorkspaceDb), selection, active tool,
     * and undo/redo history stay intact.
     */
    fun syncFromExternal(nextMarket: String, external: List<ChartDrawing>) {
        val sorted = external.filter { !it.tool.isTemporary }.sortedWith(compareBy({ it.z }, { it.id }))
        if (nextMarket != market) {
            loadMarket(nextMarket, sorted)
            return
        }
        if (items == sorted) return
        if (items.size == sorted.size && items.indices.all { sameSyncedContent(items[it], sorted[it]) }) {
            // Hydrate canonical desktop metadata (rawExtras, visibility.mask, scopeLayout) without
            // disturbing selection, active tool, or undo/redo history.
            items.clear()
            items.addAll(sorted)
            return
        }
        items.clear()
        items.addAll(sorted)
        val sel = selectedId?.let { id -> items.firstOrNull { it.id == id } }
        if (selectedId != null && (sel == null || sel.hidden)) selectedId = null
        undoStack.clear()
        redoStack.clear()
        onChanged?.invoke()
    }

    private fun sameSyncedContent(local: ChartDrawing, external: ChartDrawing): Boolean =
        local.id == external.id &&
            local.market == external.market &&
            local.tool == external.tool &&
            local.anchors == external.anchors &&
            local.text == external.text &&
            local.z == external.z &&
            local.locked == external.locked &&
            local.hidden == external.hidden &&
            local.closed == external.closed &&
            local.smooth == external.smooth &&
            (local.visibility.mask ?: 255) == (external.visibility.mask ?: 255) &&
            local.table == external.table &&
            local.image == external.image &&
            local.post == external.post &&
            local.barsCopy == external.barsCopy &&
            local.ghostSeed == external.ghostSeed &&
            (local.scopeLayout == null || local.scopeLayout == external.scopeLayout) &&
            local.style.copy(rawExtras = emptyMap()) == external.style.copy(rawExtras = emptyMap())

    /**
     * Remaps a drawing's ID across live items, selection, and undo/redo snapshots without triggering
     * a redundant persistence callback. Used when Undo/Redo restores a drawing whose prior synced ID
     * was already deleted/tombstoned on the PC hub.
     */
    fun remapId(oldId: Long, newId: Long): Boolean {
        if (oldId == newId) return false
        var changed = false
        for (i in items.indices) {
            if (items[i].id == oldId) {
                items[i] = items[i].copy(id = newId)
                changed = true
            }
        }
        if (selectedId == oldId) selectedId = newId
        fun rewriteStack(stack: ArrayDeque<List<ChartDrawing>>) {
            if (stack.isEmpty()) return
            val updated = stack.map { snapshot ->
                snapshot.map { if (it.id == oldId) it.copy(id = newId) else it }
            }
            stack.clear()
            stack.addAll(updated)
        }
        rewriteStack(undoStack)
        rewriteStack(redoStack)
        return changed
    }

    fun selectTool(tool: DrawingTool?) {
        if (tool != null && !tool.isTemporary) lastUsedTool = tool
        activeTool = tool
        draft.clear()
        draftPreview = null
        if (tool != null) {
            selectedId = null
            if (tool != DrawingTool.RULER) ruler = null
        } else {
            ruler = null
        }
        onChanged?.invoke()
    }

    fun toggleFavorite(tool: DrawingTool): Boolean {
        if (tool.isTemporary) return false
        val added = if (tool in favs) {
            favs.remove(tool); false
        } else {
            favs.add(tool); true
        }
        onChanged?.invoke()
        return added
    }

    fun isFavorite(tool: DrawingTool): Boolean = tool in favs

    fun cycleMagnet(): MagnetMode {
        magnetMode = magnetMode.next()
        onChanged?.invoke()
        return magnetMode
    }

    fun toggleKeepDrawing(): Boolean {
        keepDrawing = !keepDrawing
        onChanged?.invoke()
        return keepDrawing
    }

    fun select(id: Long?) {
        selectedId = id?.takeIf { target -> items.any { it.id == target } }
        if (selectedId != null) {
            activeTool = null
            draft.clear()
            draftPreview = null
            ruler = null
        }
        onChanged?.invoke()
    }

    fun clearSelection() {
        val had = selectedId != null || ruler != null
        selectedId = null
        ruler = null
        if (had) onChanged?.invoke()
    }

    fun dismissRuler(): Boolean {
        if (ruler == null && activeTool != DrawingTool.RULER) return false
        ruler = null
        draft.clear()
        draftPreview = null
        if (activeTool == DrawingTool.RULER) activeTool = null
        onChanged?.invoke()
        return true
    }

    /** Multi-point prompt info when a drawing tool is armed. */
    fun placementPrompt(): PlacementPrompt? {
        val tool = activeTool ?: return null
        val mode = tool.placement
        val placed = draft.size
        val canFinish = when (mode) {
            is PlacementMode.Open -> placed >= 2
            PlacementMode.Freehand -> placed >= 1
            else -> false
        }
        val canClose = mode is PlacementMode.Open && mode.closable && placed >= 3
        return PlacementPrompt(
            tool = tool,
            placedCount = placed,
            requiredCount = mode.requiredPoints,
            stepText = tool.stepPrompt(placed),
            canUndoPoint = placed > 0,
            canFinish = canFinish,
            canClose = canClose
        )
    }

    /** Updates the live preview anchor while moving/dragging before committing the next point. */
    fun updatePreview(anchor: Anchor, coords: ChartCoords) {
        if (!anchor.isFinite()) return
        val tool = activeTool ?: return
        draftPreview = anchor
        if (tool == DrawingTool.RULER && draft.size == 1) {
            ruler = DrawingGeometry.measure(draft[0], anchor, coords)
        }
        onChanged?.invoke()
    }

    /**
     * Places one point for the currently armed tool.
     * Returns the newly committed [ChartDrawing] when placement completes, or null if more points
     * are needed (or when the temporary Ruler completes).
     */
    fun placePoint(
        anchor: Anchor,
        coords: ChartCoords,
        text: String = "",
        image: ImageRef? = null,
        post: PostRef? = null,
        table: TableContent? = null
    ): ChartDrawing? {
        val tool = activeTool ?: return null
        if (!anchor.isFinite()) return null

        if (tool == DrawingTool.RULER) {
            if (draft.isEmpty()) {
                draft.add(anchor)
                draftPreview = anchor
                ruler = null
            } else {
                ruler = DrawingGeometry.measure(draft[0], anchor, coords)
                draft.clear()
                draftPreview = null
                if (!keepDrawing) activeTool = null
            }
            onChanged?.invoke()
            return null
        }

        return when (val mode = tool.placement) {
            PlacementMode.Single -> commitNew(tool, listOf(anchor), coords, text = text, image = image, post = post, table = table)
            is PlacementMode.FixedPoints -> {
                if (draft.isNotEmpty() && draft.last() == anchor && mode.count == 2) return null
                draft.add(anchor)
                draftPreview = anchor
                if (draft.size >= mode.count) {
                    val pts = draft.toList()
                    commitNew(tool, pts, coords, text = text, image = image, post = post, table = table)
                } else {
                    onChanged?.invoke()
                    null
                }
            }
            is PlacementMode.Open -> {
                // Closing polyline by tapping close to first vertex
                if (mode.closable && draft.size >= 3) {
                    val fx = coords.timeToX(draft[0].timeMs)
                    val fy = coords.priceToY(draft[0].price)
                    val cx = coords.timeToX(anchor.timeMs)
                    val cy = coords.priceToY(anchor.price)
                    if (kotlin.math.hypot((cx - fx).toDouble(), (cy - fy).toDouble()) <= 20.0 * coords.dp) {
                        return finishDraft(coords, close = true)
                    }
                }
                if (draft.size < ChartDrawing.MAX_POINTS) {
                    draft.add(anchor)
                    draftPreview = anchor
                    onChanged?.invoke()
                }
                null
            }
            PlacementMode.Freehand -> {
                draft.add(anchor)
                draftPreview = anchor
                onChanged?.invoke()
                null
            }
        }
    }

    fun beginFreehand(anchor: Anchor) {
        val tool = activeTool ?: return
        if (tool.placement != PlacementMode.Freehand || !anchor.isFinite()) return
        draft.clear()
        draft.add(anchor)
        draftPreview = anchor
        onChanged?.invoke()
    }

    fun appendFreehand(anchor: Anchor, coords: ChartCoords) {
        val tool = activeTool ?: return
        if (tool.placement != PlacementMode.Freehand || !anchor.isFinite()) return
        if (draft.size >= ChartDrawing.MAX_POINTS) return
        val prev = draft.lastOrNull()
        if (prev != null) {
            val dx = coords.timeToX(anchor.timeMs) - coords.timeToX(prev.timeMs)
            val dy = coords.priceToY(anchor.price) - coords.priceToY(prev.price)
            if (dx * dx + dy * dy < (2.5f * coords.dp) * (2.5f * coords.dp)) return
        }
        draft.add(anchor)
        draftPreview = anchor
        onChanged?.invoke()
    }

    fun finishFreehand(coords: ChartCoords): ChartDrawing? {
        val tool = activeTool ?: return null
        if (tool.placement != PlacementMode.Freehand || draft.isEmpty()) return null
        return commitNew(tool, draft.toList(), coords)
    }

    fun undoDraftPoint(): Boolean {
        if (draft.isEmpty()) return false
        draft.removeAt(draft.lastIndex)
        if (draft.isEmpty()) {
            draftPreview = null
            ruler = null
        }
        onChanged?.invoke()
        return true
    }

    fun finishDraft(coords: ChartCoords, close: Boolean = false): ChartDrawing? {
        val tool = activeTool ?: return null
        if (tool.isTemporary) {
            cancelDraft()
            return null
        }
        if (draft.size < tool.placement.minPoints) return null
        return commitNew(tool, draft.toList(), coords, closed = close)
    }

    fun cancelDraft() {
        draft.clear()
        draftPreview = null
        ruler = null
        activeTool = null
        onChanged?.invoke()
    }

    /** Clears only the live rubber-band preview (and transient ruler preview), keeping placed draft points intact. */
    fun clearPreview() {
        val hadPreview = draftPreview != null
        val hadTransientRuler = activeTool == DrawingTool.RULER && draft.isNotEmpty() && ruler != null
        draftPreview = null
        if (hadTransientRuler) ruler = null
        if (hadPreview || hadTransientRuler) onChanged?.invoke()
    }

    /** Discards an unfinished freehand stroke without disarming the freehand tool. */
    fun discardFreehandDraft() {
        if (activeTool?.placement != PlacementMode.Freehand) return
        if (draft.isEmpty() && draftPreview == null) return
        draft.clear()
        draftPreview = null
        onChanged?.invoke()
    }

    /** Builds a transient preview [ChartDrawing] representing the in-progress draft for rendering. */
    fun previewDrawing(coords: ChartCoords): ChartDrawing? {
        val tool = activeTool ?: return null
        if (tool.isTemporary || draft.isEmpty()) return null
        val previewPts = if (draftPreview != null && draftPreview != draft.last()) draft + draftPreview!! else draft.toList()
        if (previewPts.isEmpty()) return null
        val filled = when (val m = tool.placement) {
            is PlacementMode.FixedPoints -> {
                val last = previewPts.last()
                List(m.count) { i -> previewPts.getOrElse(i) { last } }
            }
            else -> previewPts
        }
        return DrawingGeometry.buildDrawing(
            tool = tool,
            id = ChartDrawing.FIRST_ID,
            market = market,
            rawAnchors = filled,
            z = nextZ(),
            candles = coords.candles,
            intervalMs = coords.intervalMs
        )
    }

    private fun commitNew(
        tool: DrawingTool,
        anchors: List<Anchor>,
        coords: ChartCoords,
        closed: Boolean = false,
        text: String = "",
        image: ImageRef? = null,
        post: PostRef? = null,
        table: TableContent? = null
    ): ChartDrawing? {
        val existingIds = items.mapTo(HashSet()) { it.id }
        val built = DrawingGeometry.buildDrawing(
            tool = tool,
            id = ChartDrawing.newId(existingIds),
            market = market,
            rawAnchors = anchors,
            z = nextZ(),
            candles = coords.candles,
            intervalMs = coords.intervalMs,
            closed = closed,
            text = text,
            image = image,
            post = post,
            table = table
        ) ?: return null
        pushUndo()
        items.add(built)
        draft.clear()
        draftPreview = null
        if (!keepDrawing) {
            activeTool = null
            selectedId = built.id
        } else {
            selectedId = null
        }
        notifyMutated()
        return built
    }

    // ── Editing operations (all undoable + persisted) ───────────────────────────────────────

    fun toggleLock(id: Long): Boolean {
        return mutateById(id) { it.copy(locked = !it.locked) }
    }

    fun toggleHidden(id: Long): Boolean {
        val changed = mutateById(id) { it.copy(hidden = !it.hidden) }
        if (changed && selectedDrawing?.hidden == true) selectedId = null
        return changed
    }

    fun duplicate(id: Long, timeOffsetMs: Long = 0L, priceOffset: Double = 0.0): ChartDrawing? {
        val src = items.firstOrNull { it.id == id } ?: return null
        val existingIds = items.mapTo(HashSet()) { it.id }
        val shifted = src.anchors.map { a ->
            val p = if (priceOffset != 0.0) a.price + priceOffset else a.price * 1.005 + (if (a.price == 0.0) 1.0 else 0.0)
            Anchor(a.timeMs + timeOffsetMs, p)
        }
        val copy = src.copy(
            id = ChartDrawing.newId(existingIds),
            anchors = DrawingGeometry.alignFollowers(src.tool, shifted),
            z = nextZ(),
            locked = false,
            hidden = false
        )
        pushUndo()
        items.add(copy)
        selectedId = copy.id
        notifyMutated()
        return copy
    }

    fun delete(id: Long): Boolean {
        val idx = items.indexOfFirst { it.id == id }
        if (idx < 0) return false
        pushUndo()
        items.removeAt(idx)
        if (selectedId == id) selectedId = null
        notifyMutated()
        return true
    }

    fun clearAll(): Boolean {
        if (items.isEmpty()) return false
        pushUndo()
        items.clear()
        selectedId = null
        notifyMutated()
        return true
    }

    fun bringForward(id: Long): Boolean = restack(id, +1)
    fun sendBackward(id: Long): Boolean = restack(id, -1)

    fun bringToFront(id: Long): Boolean {
        val idx = items.indexOfFirst { it.id == id }
        if (idx < 0 || idx == items.lastIndex) return false
        pushUndo()
        val item = items.removeAt(idx).copy(z = nextZ())
        items.add(item)
        notifyMutated()
        return true
    }

    fun sendToBack(id: Long): Boolean {
        val idx = items.indexOfFirst { it.id == id }
        if (idx <= 0) return false
        pushUndo()
        val minZ = items.first().z
        val item = items.removeAt(idx).copy(z = minZ - ChartDrawing.Z_STEP)
        items.add(0, item)
        notifyMutated()
        return true
    }

    private fun restack(id: Long, delta: Int): Boolean {
        val idx = items.indexOfFirst { it.id == id }
        val target = idx + delta
        if (idx < 0 || target !in items.indices) return false
        pushUndo()
        val a = items[idx]
        val b = items[target]
        items[idx] = b.copy(z = a.z)
        items[target] = a.copy(z = b.z)
        items.sortWith(compareBy({ it.z }, { it.id }))
        notifyMutated()
        return true
    }

    fun updateStyle(id: Long, transform: (DrawingStyle) -> DrawingStyle): Boolean =
        mutateById(id) { it.copy(style = transform(it.style).sanitized()) }

    fun updateText(id: Long, text: String): Boolean =
        mutateById(id) { it.copy(text = text.take(it.tool.maxTextChars)) }

    fun updateTable(id: Long, table: TableContent): Boolean =
        mutateById(id) { if (table.isValid()) it.copy(table = table) else it }

    fun updateImage(id: Long, image: ImageRef): Boolean =
        mutateById(id) { if (image.isValid()) it.copy(image = image) else it }

    fun updatePost(id: Long, post: PostRef): Boolean =
        mutateById(id) { it.copy(post = post) }

    fun reversePosition(id: Long): Boolean = mutateById(id) { d ->
        if (d.tool != DrawingTool.LONG_POSITION && d.tool != DrawingTool.SHORT_POSITION) return@mutateById d
        if (d.anchors.size < 3) return@mutateById d
        val nextTool = if (d.tool == DrawingTool.LONG_POSITION) DrawingTool.SHORT_POSITION else DrawingTool.LONG_POSITION
        d.copy(tool = nextTool, anchors = listOf(d.anchors[0], d.anchors[2], d.anchors[1]))
    }

    /** Live-updates anchors during an active drag without creating an undo entry per frame. */
    fun liveReplace(updated: ChartDrawing) {
        val idx = items.indexOfFirst { it.id == updated.id }
        if (idx < 0) return
        items[idx] = updated
        onChanged?.invoke()
    }

    /** Commits a completed handle or body drag as a single undoable step. */
    fun commitDrag(id: Long, snapshotBeforeDrag: ChartDrawing): Boolean {
        val idx = items.indexOfFirst { it.id == id }
        if (idx < 0) return false
        val current = items[idx]
        if (current == snapshotBeforeDrag) return false
        val beforeList = items.toMutableList().apply { this[idx] = snapshotBeforeDrag }
        pushUndoSnapshot(beforeList)
        notifyMutated()
        return true
    }

    fun undo(): Boolean {
        if (undoStack.isEmpty()) return false
        redoStack.addLast(items.toList())
        if (redoStack.size > MAX_UNDO) redoStack.removeFirst()
        val prev = undoStack.removeLast()
        items.clear()
        items.addAll(prev)
        if (selectedId != null && items.none { it.id == selectedId }) selectedId = null
        notifyMutated()
        return true
    }

    fun redo(): Boolean {
        if (redoStack.isEmpty()) return false
        undoStack.addLast(items.toList())
        if (undoStack.size > MAX_UNDO) undoStack.removeFirst()
        val next = redoStack.removeLast()
        items.clear()
        items.addAll(next)
        if (selectedId != null && items.none { it.id == selectedId }) selectedId = null
        notifyMutated()
        return true
    }

    private fun mutateById(id: Long, transform: (ChartDrawing) -> ChartDrawing): Boolean {
        val idx = items.indexOfFirst { it.id == id }
        if (idx < 0) return false
        val before = items[idx]
        val after = transform(before)
        if (after == before) return false
        pushUndo()
        items[idx] = after
        notifyMutated()
        return true
    }

    private fun pushUndo() = pushUndoSnapshot(items.toList())

    private fun pushUndoSnapshot(snapshot: List<ChartDrawing>) {
        undoStack.addLast(snapshot)
        if (undoStack.size > MAX_UNDO) undoStack.removeFirst()
        redoStack.clear()
    }

    private fun notifyMutated() {
        onChanged?.invoke()
        onPersistNeeded?.invoke(market, items.toList())
    }

    private fun nextZ(): Long = (items.maxOfOrNull { it.z } ?: 0L) + ChartDrawing.Z_STEP

    companion object {
        const val MAX_UNDO = 50
    }
}
