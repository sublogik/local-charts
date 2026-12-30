package com.sublogik.localcharts.model

import com.sublogik.localcharts.model.ChartChord.Action
import org.junit.Assert.*
import org.junit.Test

class ChartChordTest {
    private val chord = ChartChord()

    private fun three(now: Long = 60) {
        chord.begin(10f, 20f, 0)
        chord.pointerDown(2, 90f, 70f, 30)
        chord.pointerDown(3, 200f, 120f, now)
    }

    private fun four(now: Long = 90) {
        three()
        chord.pointerDown(4, 260f, 180f, now)
    }

    private fun slide(dx: Float, dy: Float, now: Long = 100) =
        chord.move(3, 200f + dx, 120f + dy, now)

    private fun release(count: Int, now: Long = 150, end: Long = now + 40): Action {
        for (n in count downTo 2) chord.pointerUp(n, now)
        return chord.finish(end)
    }

    @Test fun directionalSwipesPreviewAndCommitJustOnce() {
        fun swipe(dx: Float, dy: Float, expected: Action) {
            three()
            assertTrue(chord.captured)
            assertEquals(Action.NONE, chord.preview)
            slide(dx, dy)
            assertEquals(expected, chord.preview)
            assertEquals(expected, release(3))
            assertFalse(chord.captured)
            assertEquals(Action.NONE, chord.preview)
            assertEquals(Action.NONE, chord.finish(200))
        }
        swipe(-80f, 9f, Action.NEXT_SYMBOL)
        swipe(45f, -12f, Action.PREVIOUS_SYMBOL)
        swipe(6f, -60f, Action.LONGER)
        swipe(-4f, 50f, Action.SHORTER)
    }

    @Test fun aChangeInTheGroupNeverCountsAsMotion() {
        chord.begin(10f, 20f, 0)
        assertFalse(chord.captured)
        chord.pointerDown(2, 90f, 70f, 30)
        assertFalse(chord.captured)
        chord.pointerDown(3, 200f, 120f, 60)
        slide(0f, 0f)
        assertEquals(Action.NONE, release(3))

        three()
        slide(-54f, 0f)
        chord.pointerUp(3, 120)
        assertTrue(chord.captured)
        assertEquals(Action.NONE, chord.preview)
        chord.move(2, 400f, 20f, 130)
        chord.pointerUp(2, 140)
        chord.move(1, 500f, 60f, 150)
        assertTrue(chord.captured)
        assertEquals(Action.NEXT_SYMBOL, chord.finish(160))
    }

    @Test fun quietFourFingerTapSurvivesStaggeredLandingAndLift() {
        chord.begin(10f, 20f, 0)
        chord.move(1, 13f, 24f, 10)
        chord.pointerDown(2, 90f, 70f, 30)
        chord.move(2, 86f, 70f, 40)
        chord.pointerDown(3, 200f, 120f, 60)
        slide(8f, 0f)
        chord.pointerDown(4, 260f, 180f, 140)
        chord.move(4, 262f, 181f, 170)
        assertEquals(Action.NONE, chord.preview)
        chord.pointerUp(4, 200)
        chord.move(3, 100f, 80f, 220)
        assertEquals(Action.NONE, chord.preview)
        assertEquals(Action.FULLSCREEN, release(3, 250, 300))
        assertEquals(Action.NONE, chord.finish(310))
    }

    @Test fun aLateFourthFingerAHoldOrTravelIsNotATap() {
        four(141)
        assertEquals(Action.NONE, release(4))
        four()
        assertEquals(Action.NONE, release(4, 200, 301))
        four()
        chord.move(4, 269f, 180f, 100)
        chord.move(4, 260f, 180f, 120)
        assertEquals(Action.NONE, release(4))
        four()
        chord.pointerDown(5, 290f, 200f, 110)
        assertTrue(chord.captured)
        assertEquals(Action.NONE, release(5))
    }

    @Test fun aPanPinchOrLateJoinCannotBecomeASwipe() {
        for (count in 1..2) {
            chord.begin(10f, 20f, 0)
            if (count == 1) chord.move(1, 20f, 20f, 10)
            chord.pointerDown(2, 90f, 70f, 30)
            if (count == 2) chord.move(2, 97f, 77f, 40)
            chord.pointerDown(3, 200f, 120f, 60)
            slide(60f, 0f)
            assertTrue(chord.captured)
            assertEquals(Action.NONE, chord.preview)
            assertEquals(Action.NONE, release(3))
        }
        three(181)
        slide(60f, 0f, 200)
        assertEquals(Action.NONE, release(3, 250))
    }

    @Test fun diagonalsTurnsReversalsAndAFourthFingerCannotSwitchActions() {
        three()
        slide(70f, 60f)
        slide(100f, 0f, 120)
        assertEquals(Action.NONE, release(3))
        for ((x, y) in listOf(-70f to 0f, 0f to 70f, 6f to 1f)) {
            three()
            slide(60f, 0f)
            slide(x, y, 120)
            assertEquals(Action.NONE, chord.preview)
            assertEquals(Action.NONE, release(3))
        }
        for (dx in listOf(18f, 80f)) {
            three()
            slide(dx, 0f)
            chord.pointerDown(4, 260f, 180f, 110)
            assertEquals(Action.NONE, chord.preview)
            assertEquals(Action.NONE, release(4))
        }
    }

    @Test fun fingersCanSettleAfterPassingTheThreshold() {
        three()
        slide(36f, 0f)
        assertEquals(Action.NONE, chord.preview)
        slide(37f, 0f, 110)
        slide(34f, 0f, 120)
        assertEquals(Action.PREVIOUS_SYMBOL, release(3))
    }

    @Test fun anIncompleteSlowOrReplacedReleaseCannotCommit() {
        three()
        slide(60f, 0f)
        assertEquals(Action.NONE, chord.finish(200))
        three()
        slide(60f, 0f)
        assertEquals(Action.NONE, release(3, 150, 331))
        three()
        slide(60f, 0f)
        chord.pointerUp(3, 110)
        chord.pointerDown(3, 140f, 100f, 120)
        assertEquals(Action.NONE, release(3))
    }

    @Test fun cancellationAndBrokenEventSequencesNeverLeakAChoice() {
        three()
        slide(60f, 0f)
        chord.cancel()
        assertFalse(chord.captured)
        assertEquals(Action.NONE, chord.preview)
        assertEquals(Action.NONE, release(3))
        three()
        slide(60f, 0f)
        assertEquals(Action.NONE, release(2))
        three()
        slide(60f, 0f)
        assertEquals(Action.NONE, release(3, 99))
        three()
        slide(Float.NaN, 0f)
        assertEquals(Action.NONE, release(3))
        four()
        assertEquals(Action.FULLSCREEN, release(4))
    }
}
