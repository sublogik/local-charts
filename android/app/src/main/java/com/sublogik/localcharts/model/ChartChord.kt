package com.sublogik.localcharts.model

import kotlin.math.abs

/** Feed one complete touch sequence in dp and monotonic milliseconds. The caller checks
 * individual finger motion and pinch span, which cannot be recovered from a center. */
internal class ChartChord {
    enum class Action { NONE, PREVIOUS_SYMBOL, NEXT_SYMBOL, SHORTER, LONGER, FULLSCREEN }

    private var fingers = 0
    private var peak = 0
    private var started = 0L
    private var last = 0L
    private var firstLift = -1L
    private var originX = 0f
    private var originY = 0f
    private var moved = false
    private var rejected = false
    private var choice = Action.NONE

    // Even a rejected chord owns its remaining releases. Never hand them back to pan or pinch.
    val captured: Boolean get() = peak >= 3
    val preview: Action get() = if (!rejected && fingers == 3 && firstLift < 0) choice else Action.NONE

    fun begin(x: Float, y: Float, now: Long) {
        fingers = 1
        peak = 1
        started = now
        last = now
        firstLift = -1L
        originX = x
        originY = y
        moved = false
        rejected = now < 0 || !x.isFinite() || !y.isFinite()
        choice = Action.NONE
    }

    fun pointerDown(count: Int, centerX: Float, centerY: Float, now: Long) {
        if (fingers == 0) return
        peak = maxOf(peak, count)
        if (!accept(now)) return
        if (firstLift >= 0 || count != fingers + 1 || count !in 2..4 ||
            !centerX.isFinite() || !centerY.isFinite() || moved ||
            now - started > if (count == 4) TAP_JOIN_MS else SWIPE_JOIN_MS
        ) return reject()
        // Adding a finger moves the center even when every finger is stationary.
        fingers = count
        originX = centerX
        originY = centerY
    }

    fun move(count: Int, centerX: Float, centerY: Float, now: Long) {
        if (!accept(now)) return
        if (count != fingers || !centerX.isFinite() || !centerY.isFinite()) return reject()
        if (firstLift >= 0) return
        val dx = centerX - originX
        val dy = centerY - originY
        if (dx * dx + dy * dy > SLOP * SLOP) moved = true
        if (count != 3) {
            if (moved) reject()
            return
        }

        // A little hysteresis lets the fingers settle after the preview appears.
        val threshold = if (choice == Action.NONE) SWIPE else RETAIN
        if (maxOf(abs(dx), abs(dy)) <= threshold) {
            if (choice != Action.NONE) reject()
            return
        }
        val next = when {
            abs(dx) >= 1.5f * abs(dy) -> if (dx < 0) Action.NEXT_SYMBOL else Action.PREVIOUS_SYMBOL
            abs(dy) >= 1.5f * abs(dx) -> if (dy < 0) Action.LONGER else Action.SHORTER
            else -> return reject()
        }
        if (choice != Action.NONE && next != choice) return reject()
        choice = next
    }

    fun pointerUp(countBefore: Int, now: Long) {
        if (!accept(now)) return
        if (countBefore != fingers || fingers < 2) return reject()
        if (firstLift < 0) {
            // Freeze the decision before a changing center could turn a tap into a swipe.
            if (fingers == 4) choice = Action.FULLSCREEN
            if (choice == Action.NONE) return reject()
            firstLift = now
        }
        fingers--
    }

    fun finish(now: Long): Action {
        val result = if (accept(now) && fingers == 1 && firstLift >= 0) choice else Action.NONE
        cancel()
        return result
    }

    fun cancel() {
        fingers = 0
        peak = 0
        choice = Action.NONE
    }

    private fun reject() {
        rejected = true
    }

    private fun accept(now: Long): Boolean {
        if (fingers == 0 || rejected) return false
        if (now < last || peak == 4 && now - started > TAP_MS ||
            firstLift >= 0 && now - firstLift > RELEASE_MS
        ) {
            reject()
            return false
        }
        last = now
        return true
    }

    private companion object {
        const val SWIPE_JOIN_MS = 180L
        const val TAP_JOIN_MS = 140L
        const val TAP_MS = 300L
        const val RELEASE_MS = 180L
        const val SLOP = 8f
        const val SWIPE = 36f
        const val RETAIN = 28f
    }
}
