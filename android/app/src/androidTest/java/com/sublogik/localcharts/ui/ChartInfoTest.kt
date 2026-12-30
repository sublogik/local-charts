package com.sublogik.localcharts.ui

import android.view.ViewGroup
import android.view.inspector.WindowInspector
import android.widget.TextView
import androidx.core.view.descendants
import androidx.test.core.app.ActivityScenario
import androidx.test.filters.SdkSuppress
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.MainActivity
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.*
import java.util.UUID
import org.junit.Assert.*
import org.junit.Test

@SdkSuppress(minSdkVersion = 29)
class ChartInfoTest {
    @Test fun indicatorShortcutOpensStudiesDirectlyAndLeavesPriceSettingsAlone() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val file = "qa-indicators-" + UUID.randomUUID()
        try {
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                scenario.onActivity { host ->
                    val store = MobileState(host, file)
                    store.options = ChartOptions(candles = false, grid = false, sma = 50)
                    val screen = ChartScreen(host, store, {}, {}, {}, {}, {}, { emptyList() }, { _, _ -> }) { null }
                    host.addContentView(screen.root, ViewGroup.LayoutParams(-1, -1))
                    screen.settings(showStudies = true)
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    val store = MobileState(host, file)
                    val sheet = WindowInspector.getGlobalWindowViews().filterIsInstance<ViewGroup>().single { root ->
                        root.descendants.filterIsInstance<TextView>().any { it.text == host.getString(R.string.indicators) }
                    }
                    val items = sheet.descendants.filterIsInstance<TextView>().toList()
                    assertFalse("The indicator shortcut opened unrelated chart settings",
                        items.any { it.text == host.getString(R.string.grid) })
                    val ema = items.filterIsInstance<android.widget.EditText>().single {
                        it.contentDescription?.contains(host.getString(R.string.ema)) == true
                    }
                    ema.setText("12")
                    assertEquals(12, store.options.ema)
                    ema.setText("0")
                    assertNotNull(ema.error)
                    assertEquals(12, store.options.ema)
                    items.single { it.text == host.getString(R.string.volume) }.performClick()
                    assertEquals(ChartOptions(candles = false, grid = false, ema = 12, sma = 50, volume = false), store.options)
                }
            }
        } finally {
            runner.targetContext.deleteSharedPreferences(file)
        }
    }

    @Test fun quoteDetailsUseTheSessionActuallyProvided() = checkInfo(false)

    @Test fun quickSettingsDetailsUseTheSessionActuallyProvided() = checkInfo(true)

    private fun checkInfo(throughSettings: Boolean) {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val file = "qa-chart-info-" + UUID.randomUUID()
        val request = Series(Instrument(Instrument.IBKR, "TEST"), Interval.FIVE, Hours.ALL)
        val bar = Candle(300, 105.0, 106.0, 104.0, 105.0, null)
        val history = History(request, listOf(bar), 300)
        val answer = QuoteState(request, history, QuoteState.Status.SAVED, hours = Hours.EXCHANGES)
        fun windows() = WindowInspector.getGlobalWindowViews().filterIsInstance<ViewGroup>()
            .flatMap { it.descendants.toList() }.filter { it.isShown }
        try {
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                scenario.onActivity { host ->
                    val store = MobileState(host, file)
                    val screen = ChartScreen(host, store, {}, {}, {}, {}, {}, { emptyList() }, { _, _ -> }) { null }
                    host.addContentView(screen.root, ViewGroup.LayoutParams(-1, -1))
                    screen.bind(request)
                    screen.render(answer)
                    assertTrue(screen.root.descendants.any {
                        it.contentDescription?.toString()?.endsWith(host.name(Hours.EXCHANGES)) == true
                    })
                    if (throughSettings) screen.settings()
                    else assertTrue(screen.root.descendants.first {
                        it !== screen.chart && it.isClickable && it.contentDescription?.contains(QuoteText().price(105.0)) == true
                    }.performClick())
                }
                if (throughSettings) {
                    runner.waitForIdleSync()
                    scenario.onActivity { host ->
                        assertTrue(windows().first { it.contentDescription == host.getString(R.string.chart_info) }
                            .performClick())
                    }
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    val labels = windows().filterIsInstance<TextView>().map { it.text.toString() }
                    assertTrue(host.getString(R.string.session) in labels)
                    assertTrue("Detail session should be ${host.name(Hours.EXCHANGES)}, requested " +
                        "${host.name(request.shown)} present = ${host.name(request.shown) in labels}",
                        host.name(Hours.EXCHANGES) in labels)
                    assertFalse(host.name(request.shown) in labels)
                }
            }
        } finally {
            context.deleteSharedPreferences(file)
        }
    }
}
