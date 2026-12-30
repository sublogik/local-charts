package com.sublogik.localcharts.model

import com.sublogik.localcharts.model.ChartGestureArbiter.*
import org.junit.Assert.*
import org.junit.Test

class ChartGestureArbiterTest {
    private val g = ChartGestureArbiter()

    @Test fun edgeRequiresClearVerticalIntentAndCannotRelock() {
        g.down(Zone.PRICE, 0f, 0f, 0, edge = true)
        g.move(10f, 12f, 20)
        assertEquals(Mode.BACK, g.mode)
        assertFalse(g.ownsSequence)
        g.move(10f, 50f, 40)
        assertEquals(Mode.BACK, g.mode)
        g.down(Zone.PRICE, 0f, 0f, 50, edge = true)
        g.move(10f, 13f, 60)
        assertEquals(Mode.SCALE_PRICE, g.mode)
        g.move(50f, 13f, 70)
        assertEquals(Mode.SCALE_PRICE, g.mode)
    }

    @Test fun pinchTakesOverWithoutReleasingIntoPanOrFling() {
        fun interrupt(expected: Mode) {
            assertEquals(expected, g.mode)
            g.pointerDown()
            assertEquals(Mode.PINCH, g.mode)
            g.pointerUp(2)
            assertEquals(Mode.PINCH, g.mode)
            g.pointerUp(1)
            g.move(120f, 120f, 500)
            g.pointerDown()
            assertEquals(Mode.PINCH_COOLDOWN, g.mode)
            assertEquals(Action.NONE, g.up(120f, 120f, 501, 1000f))
            assertEquals(Mode.IDLE, g.mode)
            assertEquals(Action.NONE, g.expire(800))
        }
        g.down(Zone.PLOT, 0f, 0f, 0)
        g.move(9f, 0f, 10)
        interrupt(Mode.PAN)
        g.down(Zone.PLOT, 0f, 0f, 0)
        g.up(30f, 0f, 100, -80f)
        interrupt(Mode.FLING)
        g.down(Zone.PLOT, 0f, 0f, 0)
        g.hold(280)
        interrupt(Mode.SCRUB)
        doubleDown()
        g.move(10f, 0f, 150)
        interrupt(Mode.ONE_HAND_ZOOM)
        assertFalse(ChartGestureArbiter.verticalPinch(true, 0f, 50f))
        assertFalse(ChartGestureArbiter.verticalPinch(false, 20f, 40f))
        assertTrue(ChartGestureArbiter.verticalPinch(false, 20f, 45f))
    }

    @Test fun aSlowPreciseDragStaysWithTheToolAndNeverOpensTheCrosshair() {
        g.down(Zone.PLOT, 0f, 0f, 0, drawing = Drawing.DRAFT)
        g.hold(500)
        g.move(40f, 10f, 900)
        assertTrue(g.mode != Mode.SCRUB && g.mode != Mode.PAN)
        g.up(40f, 10f, 910)
        assertEquals(Action.NONE, g.expire(1200))
        g.down(Zone.PLOT, 0f, 0f, 1300, drawing = Drawing.SELECTED, handleDistance = 10f)
        g.hold(1700)
        g.move(25f, 15f, 1800)
        assertEquals(Mode.DRAW_HANDLE, g.mode)
    }

    @Test fun pinchKeepsAnAnchorButCannotStealAFreehandStroke() {
        g.down(Zone.PLOT, 0f, 0f, 0, drawing = Drawing.DRAFT)
        g.pointerDown()
        assertTrue(g.draft)
        assertEquals(Mode.PINCH, g.mode)
        g.down(Zone.PLOT, 0f, 0f, 0, drawing = Drawing.FREEHAND)
        g.pointerDown()
        assertEquals(Mode.FREEHAND, g.mode)
    }

    @Test fun onlySelectedUnlockedObjectsClaimDragWithHandlesFirst() {
        fun drag(drawing: Drawing, handle: Float, body: Float): Mode {
            g.down(Zone.PLOT, 0f, 0f, 0, drawing = drawing, handleDistance = handle, bodyDistance = body)
            g.move(9f, 1f, 12)
            return g.mode
        }
        assertEquals(Mode.PAN, drag(Drawing.UNSELECTED, 0f, 0f))
        assertEquals(Mode.PAN, drag(Drawing.LOCKED, 0f, 0f))
        assertEquals(Mode.DRAW_HANDLE, drag(Drawing.SELECTED, 22f, 0f))
        assertEquals(Mode.DRAW_BODY, drag(Drawing.SELECTED, 23f, 20f))
        assertEquals(Mode.PAN, drag(Drawing.SELECTED, 23f, 21f))
    }

    @Test fun dividerOnlyWinsOnVerticalMotion() {
        g.down(Zone.DIVIDER, 0f, 0f, 0)
        g.move(12f, 12f, 50)
        assertEquals(Mode.PAN, g.mode)
        g.down(Zone.DIVIDER, 0f, 0f, 0)
        g.move(12f, 13f, 50)
        assertEquals(Mode.RESIZE, g.mode)
        g.down(Zone.TIME, 0f, 0f, 0)
        g.move(20f, 0f, 40)
        assertEquals(Mode.SCALE_TIME, g.mode)
    }

    @Test fun axisFlagIsProtectedUntilHeld() {
        fun touch() = g.down(Zone.PRICE, 0f, 0f, 0, flag = true)
        touch()
        assertEquals(Action.ALERT_EDIT, g.up(0f, 0f, 199))
        touch()
        g.move(0f, 9f, 199)
        g.hold(200)
        assertEquals(Mode.SCALE_PRICE, g.mode)
        touch()
        g.hold(200)
        g.move(0f, 9f, 210)
        assertEquals(Mode.ALERT_DRAG, g.mode)
        g.down(Zone.PRICE, 0f, 0f, 0)
        assertEquals(Action.SCALE_MENU, g.hold(280))
    }

    private fun doubleDown() {
        g.down(Zone.PLOT, 0f, 0f, 0)
        g.up(0f, 0f, 10)
        g.down(Zone.PLOT, 0f, 0f, 100)
    }

    @Test fun resetsOnlyAfterAQuickSecondReleaseWithoutTravel() {
        doubleDown()
        g.move(8f, 0f, 130)
        assertEquals(Action.DOUBLE, g.up(8f, 0f, 319))
        doubleDown()
        assertEquals(Action.NONE, g.up(0f, 0f, 320))
        doubleDown()
        g.move(9f, 0f, 110)
        assertEquals(Mode.ONE_HAND_ZOOM, g.mode)
        assertEquals(Action.NONE, g.up(0f, 0f, 120))
        assertEquals(Action.NONE, g.expire(500))
        g.down(Zone.PLOT, 0f, 0f, 0)
        g.up(0f, 0f, 10)
        assertEquals(Action.NONE, g.expire(249))
        assertEquals(Action.TAP, g.expire(250))
        assertEquals(Action.NONE, g.expire(251))
        g.down(Zone.PLOT, 0f, 0f, 0)
        g.up(0f, 0f, 10)
        assertEquals(Action.TAP, g.down(Zone.PLOT, 33f, 0f, 100))
        g.cancel()
        assertEquals(Action.NONE, g.expire(800))
    }

    @Test fun holdAndSlopRaceLocksExactlyOnce() {
        g.down(Zone.PLOT, 0f, 0f, 0)
        g.move(8f, 0f, 279)
        assertEquals(Mode.WAIT, g.mode)
        g.hold(280)
        g.move(60f, 0f, 300)
        assertEquals(Mode.SCRUB, g.mode)
        g.down(Zone.PLOT, 0f, 0f, 0)
        g.move(8.1f, 0f, 279)
        g.hold(281)
        assertEquals(Mode.PAN, g.mode)
    }

    @Test fun pinnedScrubsButTapPinchAndBackDismiss() {
        fun touch() = g.down(Zone.PLOT, 0f, 0f, 0, pinned = true)
        touch()
        g.move(10f, 0f, 50)
        assertEquals(Mode.SCRUB, g.mode)
        touch()
        assertEquals(Action.DISMISS, g.up(1f, 1f, 100))
        touch()
        g.pointerDown()
        assertEquals(Mode.PINCH, g.mode)
        touch()
        assertEquals(Action.DISMISS, g.back(true))
        assertEquals(Mode.IDLE, g.mode)
        assertEquals(Action.NONE, g.back(false))
    }

    @Test fun interactiveChartsOwnTheStreamWhileOverviewLeavesScrollToGrid() {
        g.down(Zone.PLOT, 0f, 0f, 0)
        assertTrue(g.ownsSequence)
        g.down(Zone.OVERVIEW, 0f, 0f, 0)
        assertFalse(g.ownsSequence)
        g.move(0f, 12f, 100)
        assertEquals(Mode.GRID_SCROLL, g.mode)
        assertEquals(Action.NONE, g.up(0f, 12f, 110))
        g.down(Zone.OVERVIEW, 0f, 0f, 0)
        assertEquals(Action.OPEN_TILE, g.up(0f, 0f, 10))
        g.down(Zone.OVERVIEW, 0f, 0f, 0)
        assertEquals(Action.SELECT_TILE, g.hold(280))
        assertEquals(Action.NONE, g.up(0f, 0f, 300))
    }
}
