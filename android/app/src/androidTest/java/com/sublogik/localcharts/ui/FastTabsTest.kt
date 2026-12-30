package com.sublogik.localcharts.ui

import android.content.pm.ActivityInfo
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.view.doOnPreDraw
import androidx.core.view.descendants
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.MainActivity
import com.sublogik.localcharts.OfflineApp
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.model.*
import java.util.UUID
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File

class FastTabsTest {
    @Test fun chartDragPreviewsTheNeighbourAndOnlyCommitsTheReleasedPage() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val store = MobileState(context)
        assumeTrue(context.applicationContext is OfflineApp && !context.useRail &&
            store.current == null && store.workspace == null &&
            File(context.noBackupFilesDir, "link").listFiles().isNullOrEmpty())
        fun MainActivity.tab(id: Int) = (window.decorView as ViewGroup).descendants
            .first { it.contentDescription == getString(id) && it.isClickable }
        ActivityScenario.launch(MainActivity::class.java).use { app ->
            for (target in listOf(R.string.watchlist, R.string.home)) {
                val ready = java.util.concurrent.CountDownLatch(1)
                app.onActivity { host ->
                    val tab = host.tab(R.string.chart)
                    if (!tab.isSelected) tab.performClick()
                    host.window.decorView.doOnPreDraw { ready.countDown() }
                    host.window.decorView.invalidate()
                }
                assertTrue(ready.await(5, java.util.concurrent.TimeUnit.SECONDS))
                app.onActivity { host ->
                    val chart = host.tab(R.string.chart)
                    val toolbar = host.tab(R.string.show_dock).parent as View
                    val source = toolbar.parent as View
                    val content = source.parent as ViewGroup
                    val pos = IntArray(2)
                    toolbar.getLocationInWindow(pos)
                    val x = pos[0] + toolbar.width * .5f
                    val y = pos[1] + toolbar.height * .5f
                    val dx = (if (target == R.string.watchlist) -1 else 1) * host.d(64)
                    val start = android.os.SystemClock.uptimeMillis()
                    fun send(action: Int, delta: Int, elapsed: Long) {
                        val e = MotionEvent.obtain(start, start + elapsed, action, x + delta, y, 0)
                        try { assertTrue(host.dispatchTouchEvent(e)) } finally { e.recycle() }
                    }
                    fun drag() {
                        send(MotionEvent.ACTION_DOWN, 0, 0)
                        send(MotionEvent.ACTION_MOVE, dx, 95)
                        assertTrue("Do not switch feeds during a preview", chart.isSelected)
                        assertTrue("The neighbouring page should appear before lift",
                            (0 until content.childCount).any { content.getChildAt(it).let { v -> v !== source && v.isShown } })
                        assertTrue(source.translationX * dx > 0)
                    }
                    drag()
                    send(MotionEvent.ACTION_CANCEL, dx, 124)
                    assertTrue(chart.isSelected)
                    // A new touch during snap-back must not be routed into the preview.
                    drag()
                    send(MotionEvent.ACTION_MOVE, 0, 152)
                    send(MotionEvent.ACTION_UP, 0, 170)
                    assertTrue(chart.isSelected)
                    drag()
                    send(MotionEvent.ACTION_UP, dx, 140)
                    assertTrue(host.tab(target).isSelected)
                    assertNull(store.current)
                }
            }
        }
    }

    @Test fun legacySettingsAndWatchlistSurviveAppearanceAndScaleChanges() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val file = "qa-legacy-" + UUID.randomUUID()
        val prefs = context.getSharedPreferences(file, android.content.Context.MODE_PRIVATE)
        try {
            val favorites = """["YAHOO:TEST","OTHER:TEST"]"""
            prefs.edit().putString("symbol", "YAHOO:TEST").putString("interval", "5m")
                .putBoolean("extended", true).putInt("ema", 15).putBoolean("grid", false)
                .putString("stars", favorites).putString("recent", favorites).apply()
            val store = MobileState(context, file)
            val legacy = Series(Instrument("YAHOO", "TEST"), Interval.FIVE, Hours.EXTENDED)
            assertEquals(legacy, store.current)
            assertEquals(ChartOptions(grid = false, ema = 15), store.options)
            assertEquals(ThemeMode.DARK, store.themeMode)
            store.themeMode = ThemeMode.OUTDOOR
            store.handPreference = HandPreference.LEFT
            store.options = store.options.copy(mode = PriceScaleMode.PERCENT, inverted = true)
            val reopened = MobileState(context, file)
            assertEquals(legacy, reopened.current)
            assertEquals(HandPreference.LEFT, reopened.handPreference)
            assertEquals(ThemeMode.OUTDOOR, reopened.themeMode)
            assertEquals(ChartOptions(grid = false, ema = 15, mode = PriceScaleMode.PERCENT, inverted = true), reopened.options)
            assertEquals(listOf(legacy.instrument, Instrument("OTHER", "TEST")), reopened.favorites)
            assertEquals(favorites, prefs.getString("stars", null))
            assertEquals(favorites, prefs.getString("recent", null))
        } finally {
            context.deleteSharedPreferences(file)
        }
    }

    @Test fun mountedTabsAndRestoredScrollAcrossThemeAndRotation() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val store = MobileState(context)
        // Only run on an unpaired, empty test profile.
        assumeTrue(store.current == null && store.workspace == null &&
            File(context.noBackupFilesDir, "link").listFiles().isNullOrEmpty())
        val original = store.themeMode
        var elapsed = Long.MAX_VALUE
        fun MainActivity.tab(id: Int) = (window.decorView as ViewGroup).descendants
            .first { it.isShown && it.contentDescription == getString(id) }
        fun MainActivity.guide() = findViewById<ScrollView>(R.id.settings_scroll)
            .descendants.filterIsInstance<TextView>().first { it.text == getString(R.string.gesture_guide) }
        fun awaitRestoredLayout(scenario: ActivityScenario<MainActivity>) {
            val drawn = java.util.concurrent.CountDownLatch(1)
            scenario.onActivity { host ->
                val scroll = host.findViewById<ScrollView>(R.id.settings_scroll)
                scroll.doOnPreDraw { drawn.countDown() }
                scroll.invalidate()
            }
            assertTrue(drawn.await(5, java.util.concurrent.TimeUnit.SECONDS))
        }
        try {
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                scenario.onActivity { it.tab(R.string.settings).performClick() }
                runner.waitForIdleSync()
                scenario.onActivity {
                    val scroll = it.findViewById<ScrollView>(R.id.settings_scroll)
                    scroll.scrollTo(0, 60)
                    assertTrue(scroll.scrollY > 0)
                    val chart = it.tab(R.string.chart)
                    chart.performClick()
                    assertFalse(scroll.isShown)
                    if (!it.useRail) {
                        assertFalse(chart.isShown)
                        assertTrue(it.tab(R.string.show_dock).performClick())
                    }
                    assertTrue(chart.isShown && chart.isSelected)
                    it.tab(R.string.home).performClick()
                    val settings = it.tab(R.string.settings)
                    val start = System.nanoTime()
                    settings.performClick()
                    elapsed = System.nanoTime() - start
                    runner.sendStatus(2, android.os.Bundle().apply { putLong("mountedSettingsUs", elapsed / 1000) })
                    assertTrue(scroll.isShown)
                    assertSame(scroll, it.findViewById<View>(R.id.settings_scroll))
                    assertEquals(60, scroll.scrollY)
                    it.guide().performClick()
                    assertTrue(it.guide().isSelected)
                    store.themeMode = if (it.colors.dark) ThemeMode.OUTDOOR else ThemeMode.DARK
                }
                scenario.recreate()
                awaitRestoredLayout(scenario)
                scenario.onActivity {
                    assertTrue(it.guide().isSelected)
                    assertEquals(store.themeMode == ThemeMode.OUTDOOR, it.colors.outdoor)
                    assertEquals(60, it.findViewById<ScrollView>(R.id.settings_scroll).scrollY)
                    it.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
                }
                runner.waitForIdleSync()
                awaitRestoredLayout(scenario)
                scenario.onActivity {
                    val scroll = it.findViewById<ScrollView>(R.id.settings_scroll)
                    assertTrue(it.guide().isSelected)
                    assertTrue(scroll.isShown)
                    assertEquals(60, scroll.scrollY)
                }
            }
            // Run the restoration checks even when a slow device misses a frame.
            assertTrue("Mounted Settings took $elapsed ns", elapsed < 16_000_000)
        } finally {
            store.themeMode = original
        }
    }
}
