package com.sublogik.localcharts.data

import android.os.SystemClock
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import org.junit.Assert.assertEquals
import org.junit.Assume
import org.junit.Test

class TickPerfTest {
    @Test fun changesToTheCurrentCandleAtFullHistory() {
        Assume.assumeTrue(InstrumentationRegistry.getArguments().getString("performance") == "1")
        val series = Series(Instrument("BINANCE", "ETHUSDT"), Interval.FIVE)
        val initial = History(series, List(History.MAX_BARS) {
            Candle(1_790_000_000L + it * 300L, 5.0, 9.0, 4.0, 6.0, 1.0)
        }, 1_800_000_000L)
        val tick = initial.bars.last()
        var current = initial
        repeat(4) { run ->
            val start = SystemClock.elapsedRealtimeNanos()
            repeat(120) { i ->
                current = current.tick(tick.copy(volume = (i + 2).toDouble()), initial.asOf + i)
            }
            val elapsed = (SystemClock.elapsedRealtimeNanos() - start) / 1000
            InstrumentationRegistry.getInstrumentation().sendStatus(0, android.os.Bundle().apply {
                putString("tickChecksMicros", "120 updates, n=30000, run=$run, us=$elapsed")
            })
            assertEquals(121.0, current.bars.last().volume!!, 0.0)
            assertEquals(1.0, initial.bars.last().volume!!, 0.0)
        }
    }
}
