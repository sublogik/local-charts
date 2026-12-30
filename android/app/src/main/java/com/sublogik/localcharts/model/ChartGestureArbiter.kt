package com.sublogik.localcharts.model

import kotlin.math.abs

/** All positions and distances are in dp, time is monotonic milliseconds.
 * The view supplies hit tests. A lock lasts through the entire pointer stream.
 * A draft belongs to its tool, so entering PINCH never commits or discards it. */
internal class ChartGestureArbiter {
    enum class Zone { PLOT, PRICE, TIME, CORNER, DIVIDER, OVERVIEW }
    enum class Mode {
        IDLE, WAIT, PAN, FLING, SCALE_PRICE, SCALE_TIME, ONE_HAND_ZOOM, PINCH, PINCH_COOLDOWN,
        SCRUB, BACK, RESIZE, DRAW_PLACE, DRAW_HANDLE, DRAW_BODY, FREEHAND, ALERT_DRAG, GRID_SCROLL, HELD
    }
    enum class Action { NONE, TAP, DOUBLE, DISMISS, SCALE_MENU, ALERT_EDIT, SELECT_TILE, OPEN_TILE }
    enum class Drawing { NONE, DRAFT, FREEHAND, UNSELECTED, LOCKED, SELECTED }

    var mode = Mode.IDLE
        private set
    var zone = Zone.PLOT
        private set
    var x = 0f
        private set
    var y = 0f
        private set
    var tapX = 0f
        private set
    var tapY = 0f
        private set
    var draft = false
        private set
    val ownsSequence get() = zone != Zone.OVERVIEW && mode != Mode.BACK
    private var pressed = 0L
    private var pending = false
    private var released = 0L
    private var second = false
    private var pinned = false
    private var flag = false
    private var edge = false
    private var edit = Mode.PAN
    val holdDelay get() = if (flag) 200L else 280L

    fun down(
        zone: Zone, x: Float, y: Float, now: Long, pinned: Boolean = false,
        edge: Boolean = false, flag: Boolean = false, drawing: Drawing = Drawing.NONE,
        handleDistance: Float = Float.MAX_VALUE, bodyDistance: Float = Float.MAX_VALUE
    ): Action {
        second = pending && this.zone == zone && now - released in 0..240 &&
            distanceSquared(tapX - x, tapY - y) <= 32 * 32
        val previous = pending && !second
        pending = false
        this.zone = zone
        this.x = x
        this.y = y
        pressed = now
        this.pinned = pinned
        this.flag = flag && zone == Zone.PRICE
        this.edge = edge
        draft = drawing == Drawing.DRAFT
        edit = when {
            drawing != Drawing.SELECTED -> Mode.PAN
            handleDistance <= 22f -> Mode.DRAW_HANDLE
            bodyDistance <= 20f -> Mode.DRAW_BODY
            else -> Mode.PAN
        }
        mode = when {
            zone != Zone.PLOT -> Mode.WAIT
            drawing == Drawing.FREEHAND -> Mode.FREEHAND
            draft -> Mode.DRAW_PLACE
            else -> Mode.WAIT
        }
        return if (previous) Action.TAP else Action.NONE
    }

    fun hold(now: Long): Action {
        if (mode != Mode.WAIT || second || edit != Mode.PAN || now - pressed < holdDelay) return Action.NONE
        mode = when {
            flag -> Mode.ALERT_DRAG
            zone == Zone.PRICE || zone == Zone.CORNER || zone == Zone.OVERVIEW -> Mode.HELD
            zone == Zone.PLOT -> Mode.SCRUB
            else -> return Action.NONE
        }
        return when (mode) {
            Mode.HELD -> if (zone == Zone.OVERVIEW) Action.SELECT_TILE else Action.SCALE_MENU
            else -> Action.NONE
        }
    }

    fun move(x: Float, y: Float, now: Long): Action {
        if (mode != Mode.WAIT) return Action.NONE
        val action = hold(now)
        val dx = abs(x - this.x)
        val dy = abs(y - this.y)
        if (mode != Mode.WAIT || distanceSquared(dx, dy) <= 8 * 8) return action
        mode = when {
            zone == Zone.OVERVIEW -> Mode.GRID_SCROLL
            zone == Zone.PRICE || zone == Zone.CORNER -> when {
                dy > dx * 1.2f -> Mode.SCALE_PRICE
                edge -> Mode.BACK
                else -> Mode.WAIT
            }
            zone == Zone.TIME -> Mode.SCALE_TIME
            pinned -> Mode.SCRUB
            edit != Mode.PAN -> edit
            second && zone == Zone.PLOT -> Mode.ONE_HAND_ZOOM
            zone == Zone.DIVIDER && dy > dx -> Mode.RESIZE
            else -> Mode.PAN
        }
        return action
    }

    fun pointerDown() {
        if (zone == Zone.OVERVIEW || mode == Mode.FREEHAND || mode == Mode.PINCH_COOLDOWN || mode == Mode.BACK) return
        mode = Mode.PINCH
        pending = false
        pinned = false
    }

    fun pointerUp(remaining: Int) {
        if (mode == Mode.PINCH && remaining < 2) mode = Mode.PINCH_COOLDOWN
    }

    fun up(x: Float, y: Float, now: Long, velocity: Float = 0f): Action {
        val action = move(x, y, now)
        val prior = mode
        mode = if (prior == Mode.PAN && abs(velocity) >= 80f) Mode.FLING else Mode.IDLE
        if (prior != Mode.WAIT) return action
        return when {
            distanceSquared(this.x - x, this.y - y) > 64f -> Action.NONE
            pinned -> Action.DISMISS
            flag -> Action.ALERT_EDIT
            zone == Zone.OVERVIEW -> Action.OPEN_TILE
            zone == Zone.CORNER -> Action.SCALE_MENU
            second -> if (now - pressed < 220) Action.DOUBLE else Action.NONE
            else -> {
                tapX = x
                tapY = y
                pending = true
                released = now
                Action.NONE
            }
        }
    }

    fun expire(now: Long): Action {
        if (!pending || now - released < 240) return Action.NONE
        pending = false
        return Action.TAP
    }

    fun cancel() {
        pending = false
        mode = Mode.IDLE
    }

    fun back(reading: Boolean): Action {
        if (!reading) return Action.NONE
        cancel()
        return Action.DISMISS
    }

    companion object {
        private fun distanceSquared(x: Float, y: Float) = x * x + y * y
        fun verticalPinch(auto: Boolean, dx: Float, dy: Float) =
            !auto && abs(dy) > abs(dx) * 2.144507f // tan(65°)
    }
}
