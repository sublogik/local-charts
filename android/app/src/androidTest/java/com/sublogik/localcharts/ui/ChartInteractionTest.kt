package com.sublogik.localcharts.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Debug
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import android.widget.TextView
import androidx.core.view.descendants
import androidx.test.core.app.ActivityScenario
import androidx.test.filters.SdkSuppress
import com.sublogik.localcharts.MainActivity
import com.sublogik.localcharts.data.MobileState
import android.view.accessibility.AccessibilityNodeInfo
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.R
import com.sublogik.localcharts.model.*
import com.sublogik.localcharts.sync.IntervalChange
import com.sublogik.localcharts.sync.SyncedIntervals
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import kotlin.math.sin

class ChartInteractionTest {
    private val runner = InstrumentationRegistry.getInstrumentation()
    private val series = Series(Instrument("BINANCE", "TESTUSDT"), Interval.MINUTE)
    private val history = History(series, List(10_000) {
        val value = 100.0 + sin(it * .02)
        Candle(it * 60L, value, value + 1, value - 1, value + sin(it * .23), it.toDouble())
    }, 600_000)

    private fun chart() = ChartView(runner.targetContext).apply {
        layout(0, 0, 1080, 1500)
        setData(history)
    }

    @Test fun editingAnIntervalFavoriteDoesNotChangeTheChartOrRemoveItsLastShortcut() {
        val file = "qa-interval-" + java.util.UUID.randomUUID()
        val context = runner.targetContext
        try {
            runner.runOnMainSync {
                val store = MobileState(context, file)
                store.favoriteIntervals = listOf(Interval.MINUTE)
                var chosen: Interval? = null
                val picker = context.intervalChoices(store, series, 280) { chosen = it } as ViewGroup
                fun text(name: String) = picker.descendants.filterIsInstance<TextView>().single { it.text == name }
                val current = text("1m")
                val other = text("30m")
                assertTrue(current.isSelected)
                text(context.getString(R.string.sync_favorites)).performClick()
                assertFalse(current.isEnabled)
                assertTrue(other.performClick())
                assertNull(chosen)
                assertTrue(other.isSelected)
                assertTrue(current.isEnabled)
                assertEquals(listOf(Interval.MINUTE, Interval.THIRTY), MobileState(context, file).favoriteIntervals)
                text(context.getString(R.string.done)).performClick()
                assertTrue(current.isSelected)
                assertFalse(other.isSelected)
                other.performClick()
                assertEquals(Interval.THIRTY, chosen)
            }
        } finally {
            context.deleteSharedPreferences(file)
        }
    }

    @Test fun syncedIntervalChoicesBindVersionAllowOverEightAndLeaveLocalDefaultsUntouched() {
        val file = "qa-synced-interval-" + java.util.UUID.randomUUID()
        val context = runner.targetContext
        try {
            runner.runOnMainSync {
                val store = MobileState(context, file)
                val initialLocal = store.favoriteIntervals
                val linkedSeries = Series(Instrument("IBKR", "SPY"), Interval.MINUTE)
                // Nine desktop favorites (> 8) including IBKR-only intervals.
                var state = SyncedIntervals(
                    favorites = listOf(
                        Interval.MINUTE, Interval.TWO, Interval.THREE, Interval.FIVE,
                        Interval.TEN, Interval.FIFTEEN, Interval.THIRTY, Interval.HOUR, Interval.DAY
                    ),
                    favoritesTag = mapOf("seq" to 7L),
                    hiddenTag = mapOf("seq" to 8L),
                    draft = null
                )
                val edits = mutableListOf<IntervalChange>()
                var refresh: (() -> Unit)? = null
                val picker = context.intervalChoices(
                    store, linkedSeries, 360,
                    synced = { state },
                    editSynced = { change, done ->
                        edits += change
                        val next = if (change.favorite) (state.favorites + change.interval).distinct().sorted()
                        else state.favorites - change.interval
                        state = state.copy(favorites = next, draft = "draft-${edits.size}")
                        done()
                    },
                    onRefresh = { refresh = it }
                ) {} as ViewGroup
                fun text(name: String) = picker.descendants.filterIsInstance<TextView>().single { it.text == name }
                text(context.getString(R.string.sync_favorites)).performClick()
                // All nine favorites are selected and unstarred intervals remain enabled past 8.
                assertTrue(text("1D").isSelected)
                assertTrue(text("1W").isEnabled)
                assertFalse(text("1W").isSelected)
                // Star 1W -> bound to the exact seen SyncedIntervals snapshot.
                assertTrue(text("1W").performClick())
                assertEquals(IntervalChange(
                    SyncedIntervals(
                        listOf(
                            Interval.MINUTE, Interval.TWO, Interval.THREE, Interval.FIVE,
                            Interval.TEN, Interval.FIFTEEN, Interval.THIRTY, Interval.HOUR, Interval.DAY
                        ),
                        mapOf("seq" to 7L), mapOf("seq" to 8L), null
                    ),
                    Interval.WEEK, true
                ), edits.single())
                assertTrue(text("1W").isSelected)
                // External PC update refreshes the open picker immediately.
                state = state.copy(favorites = listOf(Interval.HOUR), favoritesTag = mapOf("seq" to 9L), draft = null)
                refresh?.invoke()
                assertTrue(text("1h").isSelected)
                assertFalse(text("1W").isSelected)
                // Even the last synced favorite can be unstarred cleanly.
                assertTrue(text("1h").isEnabled)
                assertTrue(text("1h").performClick())
                assertFalse(text("1h").isSelected)
                assertTrue(state.favorites.isEmpty())
                // Local phone preferences were never touched.
                assertEquals(initialLocal, MobileState(context, file).favoriteIntervals)
            }
        } finally {
            context.deleteSharedPreferences(file)
        }
    }

    @SdkSuppress(minSdkVersion = 29)
    @Test fun talkBackIdentifiesTheActivePriceScaleWhenTheSheetReopens() {
        val file = "qa-price-scale-" + java.util.UUID.randomUUID()
        val store = MobileState(runner.targetContext, file)
        fun option(host: MainActivity, title: Int): View {
            val label = WindowInspector.getGlobalWindowViews().filterIsInstance<ViewGroup>()
                .flatMap { it.descendants.toList() }.filterIsInstance<TextView>()
                .first { it.isShown && it.text == host.getString(title) }
            return generateSequence(label as View) { it.parent as? View }.first { it.isClickable }
        }
        try {
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                scenario.onActivity { host -> host.scaleSheet(store, ChartView(host)) {} }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    assertTrue(option(host, R.string.scale_percent).performClick())
                }
                runner.waitForIdleSync()
                scenario.onActivity { host -> host.scaleSheet(store, ChartView(host)) {} }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    assertEquals(PriceScaleMode.PERCENT, store.options.mode)
                    assertTrue("The active scale must be announced as selected",
                        option(host, R.string.scale_percent).createAccessibilityNodeInfo().isSelected)
                    assertFalse(option(host, R.string.scale_regular).createAccessibilityNodeInfo().isSelected)
                }
            }
        } finally {
            runner.targetContext.deleteSharedPreferences(file)
        }
    }

    @Test fun talkBackCanInspectNavigateZoomFitAndOpenScaleSettings() = runner.runOnMainSync {
        val view = chart()
        var selected: Int? = null
        var opened = false
        view.readout = { _, index -> selected = index }
        view.scaleMenu = { opened = true }
        val info = view.createAccessibilityNodeInfo()
        fun press(id: Int) {
            assertTrue(info.actionList.any { it.id == id })
            assertTrue(view.performAccessibilityAction(id, null))
        }
        press(AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD)
        assertEquals(9998, selected)
        press(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD)
        assertEquals(9999, selected)
        val before = view.viewport.span
        press(R.string.zoom_in)
        assertTrue(view.viewport.span < before)
        press(R.string.zoom_out)
        assertEquals(before, view.viewport.span, .001)
        view.setAuto(false)
        press(R.string.auto)
        assertTrue(view.viewport.auto)
        press(R.string.price_scale)
        assertTrue(opened)
        view.viewport.pan(.8, 0.0)
        press(R.string.latest)
        assertFalse(view.viewport.away)
        assertFalse(view.reading)
    }

    @Test fun stylusHoverIsTemporaryAndAxisExclusionIsBounded() = runner.runOnMainSync {
        val view = chart()
        val pointer = MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_STYLUS }
        val point = MotionEvent.PointerCoords().apply { x = 440f; y = 500f }
        fun hover(action: Int) {
            val event = MotionEvent.obtain(0, 10, action, 1, arrayOf(pointer), arrayOf(point), 0, 0,
                1f, 1f, 0, 0, android.view.InputDevice.SOURCE_STYLUS, 0)
            try { assertTrue(view.onHoverEvent(event)) } finally { event.recycle() }
        }
        hover(MotionEvent.ACTION_HOVER_MOVE)
        assertTrue(view.reading)
        hover(MotionEvent.ACTION_HOVER_EXIT)
        assertFalse(view.reading)
        if (android.os.Build.VERSION.SDK_INT >= 29) {
            val rect = view.systemGestureExclusionRects.single()
            assertTrue(rect.height() <= view.context.d(200))
            assertTrue(rect.left > 0 && rect.top > 0)
        }
    }

    /** On a physical device with -e performance 1. Keep each main-thread task
     * short and measure only the gesture, refit and draw, excluding queue time. */
    @Test fun tenThousandBarsPanAndZoom() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("performance") == "1")
        lateinit var view: ChartView
        val bitmap = Bitmap.createBitmap(1080, 1500, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        val samples = LongArray(1200)
        val start = SystemClock.uptimeMillis()
        fun send(action: Int, x: Float, y: Float, time: Long) {
            val event = MotionEvent.obtain(start, time, action, x, y, 0)
            try { view.onTouchEvent(event) } finally { event.recycle() }
        }
        fun frame(i: Int) {
            val local = i % 120
            val y = if (i % 240 < 120) 700f else 1490f
            val x = if (y < 1000) 140f + local * 5 else 480f + 215f * sin(local * .053f)
            val time = start + i * 9L
            if (local == 0) send(MotionEvent.ACTION_DOWN, x, y, time)
            else send(MotionEvent.ACTION_MOVE, x, y, time)
            view.draw(canvas)
            if (local == 119) send(MotionEvent.ACTION_CANCEL, x, y, time)
        }
        runner.runOnMainSync {
            view = chart()
            repeat(240, ::frame)
        }
        val before = Debug.getRuntimeStat("art.gc.blocking-gc-count")
        val beginning = SystemClock.uptimeMillis()
        repeat(120) { batch ->
            runner.runOnMainSync {
                repeat(10) { j ->
                    val i = batch * 10 + j
                    val cpu = Debug.threadCpuTimeNanos()
                    frame(i + 240)
                    samples[i] = Debug.threadCpuTimeNanos() - cpu
                }
            }
            val remaining = beginning + (batch + 1) * 10_000 / 120 - SystemClock.uptimeMillis()
            if (remaining > 0) SystemClock.sleep(remaining)
        }
        val after = Debug.getRuntimeStat("art.gc.blocking-gc-count")
        bitmap.recycle()
        samples.sort()
        assertTrue("Median ${samples[600]} ns", samples[600] in 1 until 4_000_000L)
        assertNotNull(before)
        assertEquals("Blocking collections", before, after)
    }
}
