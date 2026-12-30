package com.sublogik.localcharts.ui

import android.content.Context
import android.view.Gravity
import android.view.MotionEvent
import android.view.ViewConfiguration
import android.widget.LinearLayout
import kotlin.math.abs

/** Decide once, at the first deliberate movement. The child keeps taps, holds and vertical scrubs.
 * Dispatch here so even a short fling with no intermediate MOVE can cancel the original press. */
internal class ChartToolbar(host: Context, private val navigate: (Page) -> Unit) : LinearLayout(host) {
    val canTurnPages = !host.useRail
    /** Signed physical pixels from the original press. Null means abandon the preview. */
    var onDrag: (Float?) -> Unit = {}
    private val slop = ViewConfiguration.get(host).scaledTouchSlop
    private enum class Touch { UNDECIDED, CHILD, SLIDE, CANCELLED }
    private var touch = Touch.CANCELLED
    private var startX = 0f
    private var startY = 0f

    init {
        isMotionEventSplittingEnabled = false
        layoutDirection = LAYOUT_DIRECTION_LTR // Physical thumb side, independent of language.
        gravity = Gravity.CENTER_VERTICAL
        setBackgroundColor(host.palette.base)
        pad(6)
    }

    private fun cancelChild(event: MotionEvent) {
        val cancel = MotionEvent.obtain(event)
        cancel.action = MotionEvent.ACTION_CANCEL
        try { super.dispatchTouchEvent(cancel) } finally { cancel.recycle() }
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (!canTurnPages) return super.dispatchTouchEvent(event)
        val action = event.actionMasked
        if (action == MotionEvent.ACTION_DOWN) {
            touch = Touch.UNDECIDED
            startX = event.rawX
            startY = event.rawY
        }
        if (touch == Touch.CANCELLED) return true
        if (action == MotionEvent.ACTION_CANCEL || event.pointerCount > 1) {
            if (touch == Touch.SLIDE) onDrag(null) else cancelChild(event)
            touch = Touch.CANCELLED
            return true
        }
        val dx = event.rawX - startX
        val dy = event.rawY - startY
        if (touch == Touch.UNDECIDED && maxOf(abs(dx), abs(dy)) > slop) {
            if (abs(dx) > abs(dy)) {
                cancelChild(event)
                touch = Touch.SLIDE
            } else {
                touch = Touch.CHILD
            }
        }
        if (touch != Touch.SLIDE) {
            super.dispatchTouchEvent(event)
        } else if (action == MotionEvent.ACTION_UP) {
            val distance = abs(dx) / context.dp
            val elapsed = (event.eventTime - event.downTime).coerceAtLeast(1)
            if (distance >= 32f || (distance >= 16f && distance * 1000 / elapsed >= 400f)) {
                onDrag(dx)
                tick()
                navigate(if (dx < 0) Page.WATCHLIST else Page.HOME)
            } else onDrag(null)
        } else onDrag(dx)
        if (action == MotionEvent.ACTION_UP) touch = Touch.CANCELLED
        // Keep the stream even if it began on the bar's padding.
        return true
    }
}
