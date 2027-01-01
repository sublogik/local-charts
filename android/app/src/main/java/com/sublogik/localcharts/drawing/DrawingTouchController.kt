package com.sublogik.localcharts.drawing

import android.graphics.Canvas
import com.sublogik.localcharts.model.ChartGestureArbiter
import com.sublogik.localcharts.model.ChartGestureArbiter.Drawing
import com.sublogik.localcharts.model.ChartGestureArbiter.Mode
import kotlin.math.hypot

/**
 * Encapsulates drawing-tool hit testing, placement, freehand strokes, handle drags, body drags,
 * anti-liftoff spike filtering, and vector Magnifier Loupe state for [ChartView].
 */
internal class DrawingTouchController(
    val engine: DrawingEngine,
    private val renderer: DrawingCanvas
) {
    private val liftoff = LiftoffFilter()
    private var activeHandleIndex = -1
    private var dragSnapshot: ChartDrawing? = null
    private var dragStartX = 0f
    private var dragStartY = 0f
    private var placementStartX = 0f
    private var placementStartY = 0f
    private var placementDragged = false
    private var speculativePointAdded = false
    private var freehandActive = false

    /** Current Magnifier Loupe focus point in plot coordinates, or null when loupe is hidden. */
    var loupeX: Float = Float.NaN
        private set
    var loupeY: Float = Float.NaN
        private set
    var readOnly: Boolean = false
    val loupeActive: Boolean get() = loupeX.isFinite() && loupeY.isFinite()
    val isBusy: Boolean get() = engine.activeTool != null || dragSnapshot != null || loupeActive || freehandActive

    data class DownInfo(
        val drawingState: Drawing,
        val handleDistanceDp: Float,
        val bodyDistanceDp: Float
    )

    /** Computes `ChartGestureArbiter.down(...)` drawing hit-test parameters without claiming unselected drags. */
    fun inspectDown(plotX: Float, plotY: Float, eventTimeMs: Long, coords: ChartCoords, intervalLabel: String?): DownInfo {
        liftoff.reset()
        liftoff.record(plotX, plotY, eventTimeMs)
        activeHandleIndex = -1
        dragSnapshot = null
        speculativePointAdded = false
        freehandActive = false
        clearLoupe()

        val tool = engine.activeTool
        if (tool != null) {
            if (readOnly && !tool.isTemporary) {
                engine.cancelDraft()
                return DownInfo(Drawing.NONE, Float.MAX_VALUE, Float.MAX_VALUE)
            }
            placementStartX = plotX
            placementStartY = plotY
            placementDragged = false
            return if (tool.placement == PlacementMode.Freehand) {
                DownInfo(Drawing.FREEHAND, Float.MAX_VALUE, Float.MAX_VALUE)
            } else {
                DownInfo(Drawing.DRAFT, Float.MAX_VALUE, Float.MAX_VALUE)
            }
        }

        val selected = engine.selectedDrawing
        if (selected != null && selected.isVisibleOn(intervalLabel)) {
            val proj = DrawingGeometry.project(selected, coords)
            val handleIdx = DrawingGeometry.hitTestHandle(proj, plotX, plotY, coords.dp)
            if (selected.locked || readOnly) {
                return DownInfo(Drawing.LOCKED, Float.MAX_VALUE, Float.MAX_VALUE)
            }
            if (handleIdx != null) {
                val h = proj.handles[handleIdx]
                val distDp = hypot((plotX - h.x).toDouble(), (plotY - h.y).toDouble()).toFloat() / coords.dp
                activeHandleIndex = handleIdx
                dragSnapshot = selected
                dragStartX = plotX
                dragStartY = plotY
                return DownInfo(Drawing.SELECTED, distDp, Float.MAX_VALUE)
            }
            val bodyDp = DrawingGeometry.bodyDistancePx(proj, plotX, plotY, coords.dp) / coords.dp
            if (bodyDp <= DrawingGeometry.BODY_HIT_DP) {
                dragSnapshot = selected
                dragStartX = plotX
                dragStartY = plotY
                return DownInfo(Drawing.SELECTED, Float.MAX_VALUE, bodyDp)
            }
            return DownInfo(Drawing.SELECTED, Float.MAX_VALUE, bodyDp)
        }

        // Unselected drawings never claim drag on touch-down (must tap first to select).
        return DownInfo(Drawing.UNSELECTED, Float.MAX_VALUE, Float.MAX_VALUE)
    }

    fun onDownCommitted(mode: Mode, plotX: Float, plotY: Float, coords: ChartCoords) {
        when (mode) {
            Mode.FREEHAND -> {
                freehandActive = true
                val anchor = DrawingGeometry.snapAnchor(plotX, plotY, coords, MagnetMode.OFF)
                engine.beginFreehand(anchor)
            }
            Mode.DRAW_PLACE -> {
                val anchor = DrawingGeometry.snapAnchor(plotX, plotY, coords, engine.magnetMode)
                engine.updatePreview(anchor, coords)
                setLoupe(plotX, plotY)
            }
            else -> Unit
        }
    }

    fun onMove(mode: Mode, plotX: Float, plotY: Float, eventTimeMs: Long, coords: ChartCoords): Boolean {
        liftoff.record(plotX, plotY, eventTimeMs)
        return when (mode) {
            Mode.FREEHAND -> {
                val anchor = DrawingGeometry.snapAnchor(plotX, plotY, coords, MagnetMode.OFF)
                engine.appendFreehand(anchor, coords)
                true
            }
            Mode.DRAW_PLACE -> {
                val dist = hypot((plotX - placementStartX).toDouble(), (plotY - placementStartY).toDouble()).toFloat()
                if (dist > 14f * coords.dp) {
                    if (!placementDragged && engine.draftAnchors.isEmpty()) {
                        // Single-stroke drag placement for 2-point tools & Ruler: drop point 1 at down.
                        val tool = engine.activeTool
                        if (tool != null && (tool == DrawingTool.RULER || tool.placement is PlacementMode.FixedPoints)) {
                            val first = DrawingGeometry.snapAnchor(placementStartX, placementStartY, coords, engine.magnetMode)
                            engine.placePoint(first, coords)
                            speculativePointAdded = true
                        }
                    }
                    placementDragged = true
                }
                val anchor = DrawingGeometry.snapAnchor(plotX, plotY, coords, engine.magnetMode)
                engine.updatePreview(anchor, coords)
                setLoupe(plotX, plotY)
                true
            }
            Mode.DRAW_HANDLE -> {
                val snap = dragSnapshot ?: return false
                if (activeHandleIndex < 0) return false
                val anchor = DrawingGeometry.snapAnchor(plotX, plotY, coords, engine.magnetMode)
                val updated = DrawingGeometry.moveHandle(snap, activeHandleIndex, anchor)
                engine.liveReplace(updated)
                setLoupe(plotX, plotY)
                true
            }
            Mode.DRAW_BODY -> {
                val snap = dragSnapshot ?: return false
                val updated = DrawingGeometry.moveBody(snap, plotX - dragStartX, plotY - dragStartY, coords)
                engine.liveReplace(updated)
                true
            }
            else -> false
        }
    }

    fun onUp(priorMode: Mode, plotX: Float, plotY: Float, eventTimeMs: Long, coords: ChartCoords) {
        clearLoupe()
        val clean = liftoff.resolveUp(plotX, plotY, eventTimeMs, coords.dp)
        when (priorMode) {
            Mode.FREEHAND -> {
                engine.finishFreehand(coords)
            }
            Mode.DRAW_PLACE -> {
                val anchor = DrawingGeometry.snapAnchor(clean.x, clean.y, coords, engine.magnetMode)
                engine.placePoint(anchor, coords)
            }
            Mode.DRAW_HANDLE, Mode.DRAW_BODY -> {
                val snap = dragSnapshot
                if (snap != null) {
                    if (priorMode == Mode.DRAW_HANDLE && activeHandleIndex >= 0) {
                        val anchor = DrawingGeometry.snapAnchor(clean.x, clean.y, coords, engine.magnetMode)
                        engine.liveReplace(DrawingGeometry.moveHandle(snap, activeHandleIndex, anchor))
                    }
                    engine.commitDrag(snap.id, snap)
                }
            }
            else -> Unit
        }
        activeHandleIndex = -1
        dragSnapshot = null
        speculativePointAdded = false
        freehandActive = false
    }

    fun onCancel() {
        clearLoupe()
        val snap = dragSnapshot
        if (snap != null) engine.liveReplace(snap)
        if (freehandActive) {
            engine.discardFreehandDraft()
            freehandActive = false
        }
        if (speculativePointAdded) {
            engine.undoDraftPoint()
            speculativePointAdded = false
        }
        engine.clearPreview()
        activeHandleIndex = -1
        dragSnapshot = null
    }

    fun invalidateAsset(hash: String) = renderer.invalidateAsset(hash)
    fun clearCache() = renderer.clearCache()

    /** Handles a single tap on the plot when no drawing tool is armed: selects or deselects drawings. */
    fun onSingleTap(plotX: Float, plotY: Float, coords: ChartCoords, intervalLabel: String?): Boolean {
        if (engine.activeTool != null) return false
        if (engine.ruler != null) {
            engine.dismissRuler()
            return true
        }
        val hit = DrawingGeometry.pickTopmost(engine.drawings, plotX, plotY, coords, intervalLabel)
        if (hit != null) {
            engine.select(hit.id)
            return true
        }
        if (engine.selectedId != null) {
            engine.clearSelection()
            return true
        }
        return false
    }

    /** Handles Android Back button priority: Ruler -> Active tool/draft -> Selection. */
    fun onBack(): Boolean {
        if (engine.dismissRuler()) return true
        if (engine.activeTool != null) {
            engine.cancelDraft()
            return true
        }
        if (engine.selectedId != null) {
            engine.clearSelection()
            return true
        }
        return false
    }

    fun draw(canvas: Canvas, coords: ChartCoords, intervalLabel: String?) {
        renderer.drawAll(canvas, engine, coords, intervalLabel)
    }

    fun drawLoupe(canvas: Canvas, plotWidth: Float, plotHeight: Float, drawScene: (Canvas) -> Unit) {
        if (!loupeActive) return
        renderer.drawLoupe(canvas, loupeX, loupeY, plotWidth, plotHeight, drawScene)
    }

    private fun setLoupe(x: Float, y: Float) {
        loupeX = x
        loupeY = y
    }

    private fun clearLoupe() {
        loupeX = Float.NaN
        loupeY = Float.NaN
    }
}
