package com.sublogik.localcharts.data

import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.model.Instrument
import org.junit.Assert.assertEquals
import org.junit.Test
import java.util.UUID
import kotlin.system.measureNanoTime

class WatchlistPerfTest {
    /** Timings are diagnostic. Only behaviour decides pass/fail. */
    @Test fun frequentMembershipChecksSeeChangesFromAnotherScreen() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val name = "qa-perf-" + UUID.randomUUID()
        try {
            val state = MobileState(context, name)
            val items = List(5000) { Instrument("YAHOO", "S$it") }
            val other = MobileState(context, name)
            other.favorites = items
            assertEquals(items, state.favorites)
            var found = 0
            for (count in 1..3) {
                val elapsed = measureNanoTime {
                    repeat(50) { if (items.last() in state.favorites) found++ }
                }
                runner.sendStatus(2, android.os.Bundle().apply {
                    putLong("watchlistChecksMicros", elapsed / 1000)
                })
            }
            assertEquals(150, found)
            other.favorites = items.dropLast(1)
            assertEquals(items.dropLast(1), state.favorites)
            other.favorites = emptyList()
            assertEquals(emptyList<Instrument>(), state.favorites)
        } finally {
            context.deleteSharedPreferences(name)
        }
    }
}
