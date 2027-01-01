package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.Interval
import org.junit.Assert.*
import org.junit.Test

class TimeframeDeltaTest {
    @Test fun togglingOneFavoritePreservesCustomDesktopOnlyAndOverEightEntries() {
        val desktop = listOf(
            "30s", "1m", "2m", "3m", "5m", "10m", "22m", "30m",
            "1h", "4h", "6h", "1D", "1Y"
        )
        val hidden = listOf("15m", "12h")
        var delta = TimeframeDelta()
        // Star a hidden preset and unstar one visible preset.
        delta = delta.toggle(Interval.FIFTEEN, true, desktop, hidden, inFlight = false)
        delta = delta.toggle(Interval.FIVE, false, desktop, hidden, inFlight = false)

        val mergedFavs = delta.applyFavorites(desktop)
        assertEquals(
            listOf("30s", "1m", "2m", "3m", "10m", "22m", "30m", "1h", "4h", "6h", "1D", "1Y", "15m"),
            mergedFavs
        )
        // Hidden preset returns when explicitly starred; unrelated hidden preset stays hidden.
        assertEquals(listOf("12h"), delta.applyHidden(hidden))
        // Phone displays all known intervals without truncating at 8.
        assertEquals(
            listOf(
                Interval.MINUTE, Interval.TWO, Interval.THREE, Interval.TEN, Interval.FIFTEEN,
                Interval.THIRTY, Interval.HOUR, Interval.FOUR_HOURS, Interval.DAY
            ),
            delta.displayed(desktop)
        )
    }

    @Test fun cleanUndoClearsDeltaAndPreservesHiddenPresetWhenNotInFlight() {
        val desktop = listOf("5m", "22m")
        val hidden = listOf("15m", "4h")
        var delta = TimeframeDelta()
        delta = delta.toggle(Interval.FIFTEEN, true, desktop, hidden, inFlight = false)
        assertFalse(delta.isEmpty)
        assertEquals(listOf("4h"), delta.applyHidden(hidden))

        // Toggling back off offline cancels the draft cleanly without touching hidden.
        delta = delta.toggle(Interval.FIFTEEN, false, desktop, hidden, inFlight = false)
        assertTrue(delta.isEmpty)
        assertEquals(desktop, delta.applyFavorites(desktop))
        assertEquals(hidden, delta.applyHidden(hidden))

        // Unstarring then re-starring an existing favorite also cancels cleanly.
        delta = delta.toggle(Interval.FIVE, false, desktop, hidden, inFlight = false)
        assertFalse(delta.isEmpty)
        delta = delta.toggle(Interval.FIVE, true, desktop, hidden, inFlight = false)
        assertTrue(delta.isEmpty)
    }

    @Test fun concurrentOfflineEditsMergeWithoutDroppingEitherDevicesChanges() {
        val initial = listOf("5m", "22m", "1D")
        val initialHidden = listOf("15m", "4h")

        // Phone edits offline: star hidden 15m, unstar 5m.
        var phone = TimeframeDelta()
        phone = phone.toggle(Interval.FIFTEEN, true, initial, initialHidden, inFlight = false)
        phone = phone.toggle(Interval.FIVE, false, initial, initialHidden, inFlight = false)

        // PC concurrently edits offline: star 1h and custom 45m, unstar 1D, hide 30m.
        val pcFavorites = listOf("5m", "22m", "45m", "1h")
        val pcHidden = listOf("15m", "4h", "30m")

        assertEquals(listOf("22m", "45m", "1h", "15m"), phone.applyFavorites(pcFavorites))
        assertEquals(listOf("4h", "30m"), phone.applyHidden(pcHidden))
    }

    @Test fun lostReplyWithNewerEditAndUndoRebasesWithoutResurrectingOldState() {
        val base = listOf("5m", "22m")
        // Phone stars 15m and sends it, then reply is lost (PC did commit 15m).
        val sent = TimeframeDelta().toggle(Interval.FIFTEEN, true, base, emptyList(), inFlight = false)

        // Case 1: Phone stars 1h while sent is still in flight; PC also later unstars 15m.
        val withExtra = sent.toggle(Interval.HOUR, true, base, emptyList(), inFlight = true)
        val remainingExtra = withExtra.afterCommit(sent)
        assertEquals(TimeframeDelta(add = listOf("1h")), remainingExtra)
        // Applying remaining delta to a PC that unstarred 15m does not resurrect 15m.
        assertEquals(listOf("5m", "22m", "1h"), remainingExtra.applyFavorites(listOf("5m", "22m")))

        // Case 2: Phone unstars 15m while sent is still in flight -> must keep remove="15m".
        val undoneWhileInFlight = sent.toggle(Interval.FIFTEEN, false, base, emptyList(), inFlight = true)
        assertEquals(TimeframeDelta(remove = listOf("15m")), undoneWhileInFlight)
        val remainingUndo = undoneWhileInFlight.afterCommit(sent)
        assertEquals(TimeframeDelta(remove = listOf("15m")), remainingUndo)
        assertEquals(listOf("5m", "22m"), remainingUndo.applyFavorites(listOf("5m", "22m", "15m")))

        // Case 3: Phone unstars then re-stars 15m while in flight -> after commit, nothing remains.
        val restarred = undoneWhileInFlight.toggle(Interval.FIFTEEN, true, base, emptyList(), inFlight = true)
        assertTrue(restarred.afterCommit(sent).isEmpty)
    }

    @Test fun starringFromEmptyDesktopNeverInjectsPhoneDefaults() {
        val delta = TimeframeDelta().toggle(Interval.FIFTEEN, true, emptyList(), emptyList(), inFlight = false)
        assertEquals(listOf("15m"), delta.applyFavorites(emptyList()))
        assertEquals(listOf(Interval.FIFTEEN), delta.displayed(emptyList()))
    }
}
