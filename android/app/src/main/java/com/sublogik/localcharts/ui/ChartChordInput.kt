package com.sublogik.localcharts.ui

import android.view.MotionEvent
import com.sublogik.localcharts.model.ChartChord
import com.sublogik.localcharts.model.ChartChord.Action

/** Follow pointer IDs rather than their order. A chord must translate as a unit:
 * an expanding pinch with a stationary center must never become a shortcut. */
internal class ChartChordInput(private val density: Float) {
    private val gesture = ChartChord()
    private val ids = IntArray(4)
    private val offsetsX = FloatArray(4)
    private val offsetsY = FloatArray(4)
    private val tapX = FloatArray(4)
    private val tapY = FloatArray(4)
    private var count = 0
    private var lifted = false
    private var owns = false
    private var last = Action.NONE
    var preview: (Action) -> Unit = {}
    var commit: (Action) -> Unit = {}

    private fun sample(event: MotionEvent, added: Boolean) {
        if (count !in 1..4 || lifted) return
        var x = 0f
        var y = 0f
        for (i in 0 until count) {
            val index = event.findPointerIndex(ids[i])
            if (index < 0) return gesture.cancel()
            x += event.getX(index)
            y += event.getY(index)
        }
        x /= count
        y /= count
        for (i in 0 until count) {
            val index = event.findPointerIndex(ids[i])
            val offsetX = event.getX(index) - x
            val offsetY = event.getY(index) - y
            if (added) {
                offsetsX[i] = offsetX
                offsetsY[i] = offsetY
                tapX[i] = event.getX(index)
                tapY[i] = event.getY(index)
            } else {
                val dx = (offsetX - offsetsX[i]) / density
                val dy = (offsetY - offsetsY[i]) / density
                val tolerance = if (count == 3) 18f else 8f
                if (dx * dx + dy * dy > tolerance * tolerance) return gesture.cancel()
            }
        }
        if (added) gesture.pointerDown(count, x / density, y / density, event.eventTime)
        else gesture.move(count, x / density, y / density, event.eventTime)
    }

    private fun show(action: Action) {
        if (last == action) return
        last = action
        preview(action)
    }

    fun cancel() {
        gesture.cancel()
        count = 0
        lifted = false
        owns = false
        show(Action.NONE)
    }

    fun handle(event: MotionEvent, enabled: Boolean): Boolean {
        // Track the four original contacts through the last release. A moving
        // center as fingers lift cannot distinguish a tap from a departing swipe.
        if (count == 4 && event.actionMasked != MotionEvent.ACTION_DOWN) {
            for (slot in ids.indices) {
                val index = event.findPointerIndex(ids[slot])
                if (index == -1) continue
                val dx = (event.getX(index) - tapX[slot]) / density
                val dy = (event.getY(index) - tapY[slot]) / density
                if (dx * dx + dy * dy > 64f) gesture.cancel()
            }
        }
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                cancel()
                if (!enabled || event.getToolType(0) != MotionEvent.TOOL_TYPE_FINGER) return false
                ids[0] = event.getPointerId(0)
                // A single contact is its own center, even if this pointer slot was
                // off-center in the previous pinch or swipe.
                offsetsX[0] = 0f
                offsetsY[0] = 0f
                count = 1
                gesture.begin(event.x / density, event.y / density, event.eventTime)
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                if (count == 0) return false
                sample(event, false)
                if (lifted || event.pointerCount != count + 1 || count == ids.size ||
                    event.getToolType(event.actionIndex) != MotionEvent.TOOL_TYPE_FINGER) {
                    gesture.cancel()
                } else {
                    ids[count++] = event.getPointerId(event.actionIndex)
                    sample(event, true)
                    owns = owns || gesture.captured
                }
                show(gesture.preview)
            }
            MotionEvent.ACTION_MOVE -> if (!lifted) {
                sample(event, false)
                show(gesture.preview)
            }
            MotionEvent.ACTION_POINTER_UP -> {
                // Preserve the preview selected by the complete group until the
                // last finger lifts. Later releases can only cancel that choice.
                if (!lifted) {
                    sample(event, false)
                    show(gesture.preview)
                }
                gesture.pointerUp(event.pointerCount, event.eventTime)
                lifted = true
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                val handled = owns
                val action = if (event.actionMasked == MotionEvent.ACTION_UP) gesture.finish(event.eventTime)
                    else Action.NONE
                if (handled && action != Action.NONE) commit(action)
                cancel()
                return handled
            }
        }
        return owns
    }
}
