package com.sublogik.localcharts.ui

import android.view.ViewGroup
import android.widget.ListView
import androidx.core.view.descendants
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.MainActivity
import com.sublogik.localcharts.OfflineApp
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.model.Instrument
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class WatchlistBackTest {
    @Test fun backFromASymbolReturnsToTheWatchlistThatOpenedIt() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        assumeTrue(context.applicationContext is OfflineApp)
        val store = MobileState(context)
        assumeTrue(store.current == null && store.workspace == null && store.favorites.isEmpty() &&
            File(context.noBackupFilesDir, "link").listFiles().isNullOrEmpty())
        val symbol = Instrument(Instrument.YAHOO, "DEMO")
        fun MainActivity.tab(id: Int) = (window.decorView as ViewGroup).descendants
            .first { it.isShown && it.contentDescription == getString(id) }
        var correctRow = false
        var opened = false
        var returned = false
        try {
            store.favorites = listOf(symbol)
            ActivityScenario.launch(MainActivity::class.java).use { app ->
                val ready = CountDownLatch(1)
                app.onActivity { host ->
                    host.tab(R.string.watchlist).performClick()
                    val root = host.window.decorView
                    root.postOnAnimation { root.postOnAnimation { ready.countDown() } }
                }
                assertTrue(ready.await(5, TimeUnit.SECONDS))
                app.onActivity { host ->
                    val list = (host.window.decorView as ViewGroup).descendants
                        .filterIsInstance<ListView>().single { it.isShown }
                    correctRow = (list.getChildAt(0) as? MarketRow)?.item == symbol
                    if (!correctRow) return@onActivity
                    val chart = host.tab(R.string.chart)
                    list.performItemClick(list.getChildAt(0), 0, list.getItemIdAtPosition(0))
                    opened = chart.isSelected && !list.isShown && store.current?.instrument == symbol
                    if (!host.useRail) {
                        assertFalse(chart.isShown)
                        assertTrue(host.tab(R.string.show_dock).performClick())
                        assertTrue(chart.isShown)
                        host.onBackPressedDispatcher.onBackPressed()
                        assertFalse(chart.isShown)
                        assertFalse(list.isShown)
                        assertTrue(host.tab(R.string.show_dock).isClickable)
                    }
                    host.onBackPressedDispatcher.onBackPressed()
                    returned = host.tab(R.string.watchlist).isSelected && list.isShown
                }
            }
        } finally {
            store.current = null
            store.favorites = emptyList()
            // Wait for queued writes before the instrumentation process can end.
            check(context.getSharedPreferences("display", 0).edit().commit())
        }
        assertTrue("Fixture favorite is missing", correctRow)
        assertTrue("Selecting the row should open the chosen symbol", opened)
        assertTrue("Back should return to the list that opened the chart", returned)
    }
}
